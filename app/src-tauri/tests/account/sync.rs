//! What the account's storages do on a Mac: they arrive, change, wait, conflict and are never rolled back or lost.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rckeep_lib::account::state::NoticeKind;
use rckeep_lib::connection::TestResult;
use rckeep_lib::storages::content_hash;
use rckeep_lib::vault::Stage;
use serde_json::json;
use tempfile::TempDir;

use super::common::{KEY_ID, RawKeychain, S3Harness, SECRET, noise, request};
use super::fake::Fake;
use super::harness::{
    EMAIL, MADE, Mac, Owner, Pair, connection, fresh_words, pair, seed_bare_storage, storage_id,
};

/// Whether `haystack` holds `needle` anywhere.
fn holds(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_storage_of_an_account_is_made_with_its_words_and_the_service_reads_none_of_it() {
    let Pair {
        fake,
        harness,
        owner,
        a,
        ..
    } = pair().await;
    let storage = &a.storages()[0];
    // The archive was made with the account's 24 words, and no new words were ever asked for.
    assert_eq!(storage["recovery"], owner.words);
    // It is in the account as stored with the words, and read back.
    assert_eq!(storage["revision"], MADE);
    let items = fake.vault(EMAIL);
    let stored = items.iter().find(|item| item.kind == "storage").unwrap();
    let sealed = URL_SAFE_NO_PAD.decode(&stored.ciphertext).unwrap();
    assert_eq!(storage["hash"], content_hash(&sealed));
    for secret in [
        harness.address.as_str(),
        "shelf",
        KEY_ID,
        SECRET,
        owner.words.as_str(),
        "us-east-1",
    ] {
        assert!(!holds(&sealed, secret), "{secret} is readable");
        assert!(!stored.ciphertext.contains(secret));
    }
    assert!(a.state().notices.is_empty());
    assert_eq!(a.backend.stage().await.unwrap(), Stage::Ready);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_mac_gets_the_storage_with_its_words_and_opens_the_archive_without_asking() {
    let Pair {
        b,
        harness: _harness,
        ..
    } = pair().await;
    let storage = &b.storages()[0];
    assert_eq!(storage["connection"]["bucket"], "shelf");
    assert_eq!(storage["revision"], MADE);
    assert_eq!(b.backend.stage().await.unwrap(), Stage::Ready);
    assert!(b.backend.list_archives().await.unwrap().is_empty());
    // The same words open the bucket with nothing of Rckeep: the check file reads back through a plain crypt remote.
    let client = b.backend.engine().await.unwrap().client().clone();
    assert!(rckeep_lib::vault::opens(&client).await.unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rotated_key_reaches_the_other_mac_when_its_window_comes_to_the_front() {
    let Pair {
        fake,
        harness,
        owner,
        a,
        b,
    } = pair().await;
    // Another Mac saved a new secret key: the account holds the next version with it.
    let mut rotated = connection(&harness.address, "shelf");
    rotated["secretKey"] = json!("rotated-secret");
    let mut items = fake.vault(EMAIL);
    let id = storage_id(&fake);
    let at = items
        .iter()
        .position(|item| item.kind == "storage")
        .unwrap();
    items[at] = owner.seal(id, MADE + 1, &rotated, &owner.words);
    fake.restore_vault(EMAIL, items);

    assert_eq!(b.storages()[0]["connection"]["secretKey"], SECRET);
    b.backend.set_in_front(true).await;
    assert_eq!(b.storages()[0]["connection"]["secretKey"], "rotated-secret");
    assert_eq!(b.storages()[0]["revision"], MADE + 1);
    b.backend.set_in_front(false).await;
    // The Mac that made the change had nothing to wait for.
    assert_eq!(a.storages()[0]["revision"], MADE);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_arrives_during_a_transfer_waits_for_it_and_is_applied_after() {
    let Pair {
        fake,
        harness,
        owner,
        b,
        ..
    } = pair().await;
    let client = b.backend.engine().await.unwrap().client().clone();
    client
        .call("core/bwlimit", json!({ "rate": "1M" }))
        .await
        .unwrap();
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("big.bin"), noise(1_500_000, 4)).unwrap();
    let transfer = b
        .backend
        .start_upload(request(folder.path(), "docs", false, false))
        .await
        .unwrap();

    let mut rotated = connection(&harness.address, "shelf");
    rotated["region"] = json!("garage");
    let mut items = fake.vault(EMAIL);
    let at = items
        .iter()
        .position(|item| item.kind == "storage")
        .unwrap();
    items[at] = owner.seal(storage_id(&fake), MADE + 1, &rotated, &owner.words);
    fake.restore_vault(EMAIL, items);

    // The transfer finishes with the old values: nothing of the Keychain moved while it ran.
    b.backend.sync_account().await.unwrap();
    assert_eq!(b.storages()[0]["connection"]["region"], "us-east-1");
    assert_eq!(b.storages()[0]["revision"], MADE);
    super::common::ended(&b.log, &transfer).await;
    b.until("the change is applied after the transfer", |mac| {
        mac.storages()[0]["revision"] == MADE + 1
    })
    .await;
    assert_eq!(b.storages()[0]["connection"]["region"], "garage");
    // The archive still lists with the redefined remotes.
    client
        .call("core/bwlimit", json!({ "rate": "off" }))
        .await
        .unwrap();
    assert_eq!(b.backend.list_archives().await.unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_new_keys_goes_to_the_account_first_and_a_transfer_makes_it_wait() {
    let Pair {
        fake, harness, a, ..
    } = pair().await;
    let client = a.backend.engine().await.unwrap().client().clone();
    client
        .call("core/bwlimit", json!({ "rate": "1M" }))
        .await
        .unwrap();
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("big.bin"), noise(1_500_000, 4)).unwrap();
    let transfer = a
        .backend
        .start_upload(request(folder.path(), "docs", false, false))
        .await
        .unwrap();
    let input = harness.input("shelf");
    assert!(matches!(
        a.backend.test_connection(input.clone()).await.unwrap(),
        TestResult::Passed
    ));
    let before = a.item();
    let puts = fake.taken("put-vault-items-uuid");
    assert_eq!(
        a.backend
            .save_connection(input.clone(), false)
            .await
            .unwrap_err(),
        "busy"
    );
    assert_eq!(a.item(), before);
    assert_eq!(fake.taken("put-vault-items-uuid"), puts);
    super::common::ended(&a.log, &transfer).await;

    // Idle, it is the account that takes the change first, then this Mac.
    assert_eq!(
        a.backend.save_connection(input, false).await.unwrap(),
        Stage::Ready
    );
    assert_eq!(fake.taken("put-vault-items-uuid"), puts + 1);
    assert_eq!(a.storages()[0]["revision"], MADE + 1);
    assert_eq!(
        fake.vault(EMAIL)
            .iter()
            .find(|item| item.kind == "storage")
            .unwrap()
            .revision,
        MADE + 1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn two_macs_saving_from_one_version_keep_the_first_and_tell_the_second() {
    let Pair {
        fake,
        harness,
        a,
        b,
        ..
    } = pair().await;
    let input = harness.input("shelf");
    for mac in [&a, &b] {
        assert!(matches!(
            mac.backend.test_connection(input.clone()).await.unwrap(),
            TestResult::Passed
        ));
    }
    a.backend
        .save_connection(input.clone(), false)
        .await
        .unwrap();
    // The second Mac still holds the version it made; the account is one above.
    assert_eq!(b.storages()[0]["revision"], MADE);
    assert_eq!(
        b.backend.save_connection(input, false).await.unwrap_err(),
        "conflict"
    );
    // It now shows the account's current values, and the account is as the first Mac left it.
    assert_eq!(b.storages()[0]["revision"], MADE + 1);
    assert_eq!(b.storages()[0]["hash"], a.storages()[0]["hash"]);
    assert_eq!(
        fake.vault(EMAIL)
            .iter()
            .find(|item| item.kind == "storage")
            .unwrap()
            .revision,
        MADE + 1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_older_version_is_refused_and_this_macs_copy_can_be_saved_again_above_both() {
    let Pair {
        harness: _harness,
        fake,
        owner,
        b,
        ..
    } = pair().await;
    // The account is at version 3, which this Mac takes.
    let id = storage_id(&fake);
    let mut v3 = connection(
        b.storages()[0]["connection"]["address"].as_str().unwrap(),
        "shelf",
    );
    v3["secretKey"] = json!("third");
    let snapshot = fake.vault(EMAIL);
    let mut items = snapshot.clone();
    let at = items
        .iter()
        .position(|item| item.kind == "storage")
        .unwrap();
    items[at] = owner.seal(id, 3, &v3, &owner.words);
    fake.restore_vault(EMAIL, items);
    b.backend.sync_account().await.unwrap();
    assert_eq!(b.storages()[0]["revision"], 3);

    // The service is restored from a backup that holds the version this Mac made only.
    fake.restore_vault(EMAIL, snapshot);
    b.backend.sync_account().await.unwrap();
    assert_eq!(b.storages()[0]["revision"], 3);
    assert_eq!(b.storages()[0]["connection"]["secretKey"], "third");
    let notice = b.state().notices.into_iter().next().unwrap();
    assert_eq!(notice.kind, NoticeKind::OldData);
    assert!(notice.can_save_again);

    // On the owner's word the copy is saved above both, and the storage can be edited again.
    b.backend.account_save_again(&notice.id).await.unwrap();
    assert_eq!(b.storages()[0]["revision"], 4);
    assert_eq!(
        fake.vault(EMAIL)
            .iter()
            .find(|item| item.kind == "storage")
            .unwrap()
            .revision,
        4
    );
    assert!(b.state().notices.is_empty());
    b.backend.sync_account().await.unwrap();
    assert!(b.state().notices.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn other_content_for_the_version_this_mac_has_is_refused_and_warned() {
    let Pair {
        fake,
        owner,
        b,
        harness: _harness,
        ..
    } = pair().await;
    let id = storage_id(&fake);
    let mut other = b.storages()[0]["connection"].clone();
    other["secretKey"] = json!("forged");
    let mut items = fake.vault(EMAIL);
    let at = items
        .iter()
        .position(|item| item.kind == "storage")
        .unwrap();
    items[at] = owner.seal(id, MADE, &other, &owner.words);
    fake.restore_vault(EMAIL, items);
    b.backend.sync_account().await.unwrap();
    assert_eq!(b.storages()[0]["connection"]["secretKey"], SECRET);
    let notice = b.state().notices.into_iter().next().unwrap();
    assert_eq!(notice.kind, NoticeKind::ConflictingData);
    assert!(notice.can_save_again);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_storage_missing_from_the_account_stays_in_use_and_is_noted() {
    let Pair {
        harness: _harness,
        fake,
        b,
        ..
    } = pair().await;
    let phrase: Vec<_> = fake
        .vault(EMAIL)
        .into_iter()
        .filter(|item| item.kind == "phrase")
        .collect();
    fake.restore_vault(EMAIL, phrase);
    b.backend.sync_account().await.unwrap();
    assert_eq!(b.storages().len(), 1);
    assert_eq!(b.backend.stage().await.unwrap(), Stage::Ready);
    assert!(
        b.state()
            .notices
            .iter()
            .any(|notice| notice.kind == NoticeKind::Missing && notice.can_save_again)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_item_that_does_not_decrypt_never_replaces_the_copy() {
    let Pair {
        harness: _harness,
        fake,
        owner,
        b,
        ..
    } = pair().await;
    let id = storage_id(&fake);
    let mut items = fake.vault(EMAIL);
    let at = items
        .iter()
        .position(|item| item.kind == "storage")
        .unwrap();
    // Newer, and sealed for another account.
    let stranger = Owner {
        email: "x@example.test".into(),
        account_id: rckeep_lib::storages::new_id(),
        key: [9; 32],
        words: owner.words.clone(),
    };
    items[at] = stranger.seal(
        id,
        MADE + 1,
        &connection("http://elsewhere", "bad"),
        "words",
    );
    fake.restore_vault(EMAIL, items);
    b.backend.sync_account().await.unwrap();
    assert_eq!(b.storages()[0]["connection"]["bucket"], "shelf");
    assert_eq!(b.storages()[0]["revision"], MADE);
    assert!(
        b.state()
            .notices
            .iter()
            .any(|notice| notice.kind == NoticeKind::Unreadable)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn only_an_authenticated_removal_drops_a_storage() {
    let Pair {
        harness: _harness,
        fake,
        owner,
        b,
        ..
    } = pair().await;
    let id = storage_id(&fake);
    let kept = fake.vault(EMAIL);
    // A removal the service made up: flagged, but not sealed under the account's key.
    let mut forged = kept.clone();
    let at = forged
        .iter()
        .position(|item| item.kind == "storage")
        .unwrap();
    forged[at].deleted = true;
    forged[at].revision = 2;
    fake.restore_vault(EMAIL, forged);
    b.backend.sync_account().await.unwrap();
    assert_eq!(b.storages().len(), 1);

    // A removal sealed by a Mac of the account.
    let mut removed = kept;
    removed[at] = owner.seal_removal(id, 3);
    fake.restore_vault(EMAIL, removed);
    b.backend.sync_account().await.unwrap();
    assert!(b.storages().is_empty());
    assert_eq!(b.item()["removed"][0]["revision"], 3);
    assert_eq!(b.backend.stage().await.unwrap(), Stage::Connect);
    // And what an older copy of the removed storage says is not taken back.
    let mut older = fake.vault(EMAIL);
    older[at] = owner.seal(id, 2, &connection("http://x", "old"), &owner.words);
    fake.restore_vault(EMAIL, older);
    b.backend.sync_account().await.unwrap();
    assert!(b.storages().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn words_given_on_one_mac_reach_the_account_and_the_other_mac_opens_without_asking() {
    let Pair {
        harness: _harness,
        fake,
        a,
        b,
        ..
    } = pair().await;
    // The bucket's archive was recreated with other words; the right ones are typed on the first Mac.
    let client = a.backend.engine().await.unwrap().client().clone();
    let other = fresh_words();
    rckeep_lib::vault::define(&client, "shelf", &other)
        .await
        .unwrap();
    rckeep_lib::vault::initialise(&client, "shelf")
        .await
        .unwrap();
    rckeep_lib::vault::define(
        &client,
        "shelf",
        a.storages()[0]["recovery"].as_str().unwrap(),
    )
    .await
    .unwrap();
    assert!(a.backend.join_archive("not words".into()).await.is_ok());
    let joined = a.backend.join_archive(other.clone()).await.unwrap();
    assert_eq!(joined, rckeep_lib::vault::JoinResult::Joined);
    assert_eq!(a.storages()[0]["recovery"], other);
    assert_eq!(a.storages()[0]["revision"], MADE + 1);
    assert_eq!(
        fake.vault(EMAIL)
            .iter()
            .find(|item| item.kind == "storage")
            .unwrap()
            .revision,
        MADE + 1
    );
    b.backend.sync_account().await.unwrap();
    assert_eq!(b.storages()[0]["recovery"], other);
    assert_eq!(b.backend.stage().await.unwrap(), Stage::Ready);
    assert!(b.backend.list_archives().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dismissed_notice_stays_dismissed_until_it_changes() {
    let Pair {
        harness: _harness,
        fake,
        owner,
        b,
        ..
    } = pair().await;
    let id = storage_id(&fake);
    let mut items = fake.vault(EMAIL);
    let at = items
        .iter()
        .position(|item| item.kind == "storage")
        .unwrap();
    let held = items[at].clone();
    // The service shows version 0... a version below the one this Mac has: two stand-ins, one after the other.
    let mut old = b.storages()[0]["connection"].clone();
    old["secretKey"] = json!("old");
    let mut next = owner.seal(id, 5, &old, &owner.words);
    next.revision = 5;
    items[at] = next;
    fake.restore_vault(EMAIL, items.clone());
    b.backend.sync_account().await.unwrap();
    assert_eq!(b.storages()[0]["revision"], 5);
    // A restore to the version this Mac made: warned.
    let mut restored = items.clone();
    restored[at] = held.clone();
    fake.restore_vault(EMAIL, restored.clone());
    b.backend.sync_account().await.unwrap();
    let notice = b.state().notices.into_iter().next().unwrap();
    b.backend.account_dismiss_notice(&notice.id).unwrap();
    assert!(b.state().notices.is_empty());
    b.backend.sync_account().await.unwrap();
    assert!(b.state().notices.is_empty(), "still dismissed");
    // Another version served is another condition: it speaks again.
    let mut again = restored;
    again[at] = owner.seal(id, MADE + 1, &old, &owner.words);
    fake.restore_vault(EMAIL, again);
    b.backend.sync_account().await.unwrap();
    assert_eq!(b.state().notices.len(), 1);
    assert_ne!(b.state().notices[0].id, notice.id);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mac_that_does_not_know_the_address_takes_it_and_the_ways_in_from_every_listing() {
    let fake = Fake::start().await;
    let owner = fake.open_account(EMAIL).await;
    fake.connect_google(EMAIL, "sub-1");
    let mac = Mac::new(&fake, "Mac").await;
    // It came in through Google, so it was told nothing of the address or of a password.
    let token = fake.open_session(EMAIL, "Mac");
    let mut part = owner.account_part(&fake, &token);
    part["email"] = json!("");
    part["googleConnected"] = json!(false);
    mac.seed(&part, None);
    assert_eq!(mac.state().email, None);

    mac.backend.sync_account().await.unwrap();

    let state = mac.state();
    assert_eq!(state.email.as_deref(), Some(EMAIL));
    assert!(state.google_connected && !state.has_password);
    let said = mac.emitted("account://changed");
    assert_eq!(said.last().unwrap()["email"], EMAIL);
    // A password set on another Mac arrives with the next listing, and is said once.
    fake.give_password(EMAIL);
    mac.backend.sync_account().await.unwrap();
    mac.backend.sync_account().await.unwrap();
    assert!(mac.state().has_password);
    let count = mac.emitted("account://changed").len();
    assert_eq!(
        mac.emitted("account://changed").last().unwrap()["hasPassword"],
        true
    );
    mac.backend.sync_account().await.unwrap();
    assert_eq!(mac.emitted("account://changed").len(), count);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_address_the_service_names_later_for_a_known_account_is_ignored_and_never_shown() {
    let fake = Fake::start().await;
    let owner = fake.open_account(EMAIL).await;
    let mac = Mac::new(&fake, "Mac").await;
    mac.sign_in_as(&fake, &owner);
    mac.backend.sync_account().await.unwrap();
    let before = mac.item();
    let said = mac.emitted("account://changed").len();

    fake.rename_account(EMAIL, "someone-else@example.test");
    mac.backend.sync_account().await.unwrap();

    assert_eq!(mac.item(), before);
    assert_eq!(mac.state().email.as_deref(), Some(EMAIL));
    assert_eq!(mac.emitted("account://changed").len(), said);
    assert!(!mac.keychain.text().unwrap().contains("someone-else"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_listing_that_does_not_say_whose_account_it_is_is_not_understood_and_changes_nothing() {
    let fake = Fake::start().await;
    let owner = fake.open_account(EMAIL).await;
    let mac = Mac::new(&fake, "Mac").await;
    mac.sign_in_as(&fake, &owner);
    let before = mac.item();
    fake.mock.arm(
        "get-vault",
        super::mock::Reply::json(200, r#"{"items":[]}"#),
    );

    let refused = mac.backend.sync_account().await.unwrap_err();

    assert_eq!(refused.code, "incompatible_server");
    assert_eq!(mac.item(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn whether_the_service_has_google_is_learnt_at_launch_and_on_focus_and_a_failure_leaves_what_was_known()
 {
    let fake = Fake::start().await;
    // A Mac that was never told where the service is asks the hosted one, which the connector sends to the stand-in.
    let real = fake.connect();
    let base = fake.base();
    let connect: rckeep_lib::account::hub::Connect =
        std::sync::Arc::new(move |_hosted| real(base.clone()));
    let keychain = RawKeychain::default();
    let backend = rckeep_lib::backend::Backend::new(
        super::common::rclone(),
        keychain.secrets(),
        std::sync::Arc::new(|_| {}),
        rckeep_lib::awake::Awake::none(),
    )
    .with_account_connect(connect);
    assert_eq!(backend.account_state().unwrap().google_available, None);

    // At launch, signed in or not.
    backend.account_refresh().await;
    assert_eq!(
        backend.account_state().unwrap().google_available,
        Some(true)
    );

    // On focus, when the service no longer has Google.
    fake.without_google();
    backend.set_in_front(true).await;
    assert_eq!(
        backend.account_state().unwrap().google_available,
        Some(false)
    );

    // A service that cannot be reached leaves what was known.
    fake.mock.close().await;
    backend.set_in_front(true).await;
    backend.account_refresh().await;
    assert_eq!(
        backend.account_state().unwrap().google_available,
        Some(false)
    );
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_signed_in_mac_learns_it_on_focus_too_and_a_new_address_forgets_what_the_old_one_said() {
    let fake = Fake::start().await;
    let owner = fake.open_account(EMAIL).await;
    let mac = Mac::new(&fake, "Mac").await;
    assert_eq!(mac.state().google_available, Some(true));
    mac.sign_in_as(&fake, &owner);
    fake.without_google();
    mac.backend.set_in_front(true).await;
    assert_eq!(mac.state().google_available, Some(false));

    // Another service is another answer: its own, and nothing is carried over when it says nothing.
    let other = Fake::start().await;
    let signed_out = Mac::new(&other, "Other").await;
    assert_eq!(signed_out.state().google_available, Some(true));
    other.without_google();
    signed_out.backend.account_refresh().await;
    assert_eq!(signed_out.state().google_available, Some(false));
    let third = Fake::start().await;
    third.mock.arm(
        "get-auth-google",
        super::mock::Reply::json(500, r#"{"error":"server_error"}"#),
    );
    signed_out
        .backend
        .account_set_server(Some(third.base()))
        .await
        .unwrap();
    assert_eq!(signed_out.state().google_available, None);
}

/// A Mac of `owner`'s account holding `bucket` of `harness` as the account serves it: stored there as the first version, and with no words yet.
async fn mac_with_a_bare_storage(
    fake: &Fake,
    harness: &S3Harness,
    owner: &Owner,
    bucket: &str,
    keychain: RawKeychain,
) -> Mac {
    seed_bare_storage(
        fake,
        owner,
        &keychain,
        &connection(&harness.address, bucket),
    );
    Mac::over(fake, "Mac", keychain).await
}

#[tokio::test(flavor = "multi_thread")]
async fn making_the_archive_again_after_a_failure_is_the_same_storage_with_the_same_words() {
    let fake = Fake::start().await;
    // The bucket refuses to be written, so the archive cannot be made.
    let harness = S3Harness::start(true).await;
    harness.create_bucket("shelf");
    let owner = fake.open_account(EMAIL).await;
    let mac =
        mac_with_a_bare_storage(&fake, &harness, &owner, "shelf", RawKeychain::default()).await;

    let first = mac.backend.create_archive().await.unwrap_err();
    let second = mac.backend.create_archive().await.unwrap_err();

    // Trying again is told what it was told, and not that the archive is already made.
    for failure in [&first, &second] {
        let rckeep_lib::backend::SaveFailure::Storage(text) = failure else {
            panic!("{failure:?}");
        };
        assert!(
            text.contains("PutObject") && !text.contains("already"),
            "{text}"
        );
    }
    assert!(mac.storages()[0].get("recovery").is_none());
    assert_eq!(mac.storages().len(), 1);
    assert_eq!(mac.account()["words"], owner.words);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_archive_whose_words_were_not_saved_is_taken_up_again_by_making_it_again() {
    let fake = Fake::start().await;
    let harness = S3Harness::start(false).await;
    // The served buckets are listed once, so both exist before anybody looks.
    harness.create_bucket("shelf");
    harness.create_bucket("other");
    let keychain = RawKeychain::default();
    let owner = fake.open_account(EMAIL).await;
    let mac = mac_with_a_bare_storage(&fake, &harness, &owner, "shelf", keychain.clone()).await;
    // The account does not take the words once the archive is in the bucket.
    fake.mock
        .arm("put-vault-items-uuid", super::mock::Reply::json(500, "{}"));
    assert!(mac.backend.create_archive().await.is_err());
    assert!(mac.storages()[0].get("recovery").is_none());
    mac.backend.shutdown();

    // The next launch finds an archive that the account's words open, and makes it the storage's.
    let again = Mac::over(&fake, "Again", keychain.clone()).await;
    assert_eq!(again.backend.stage().await.unwrap(), Stage::Create);
    again.backend.create_archive().await.unwrap();
    assert_eq!(again.storages()[0]["recovery"], owner.words);
    assert_eq!(again.backend.stage().await.unwrap(), Stage::Ready);
    assert!(again.backend.list_archives().await.unwrap().is_empty());
    // And it is the same storage, now stored in the account.
    assert_eq!(again.storages().len(), 1);
    assert_eq!(
        again.storages()[0]["id"],
        "a1a1a1a1-a1a1-4a1a-8a1a-a1a1a1a1a1a1"
    );
    assert_eq!(again.storages()[0]["revision"], MADE);

    // An archive of other words is never taken for the account's.
    let stranger = fake.open_account("stranger@example.test").await;
    let maker = Mac::new(&fake, "Stranger").await;
    maker.sign_in_as(&fake, &stranger);
    maker.add_storage(&harness, "other").await;
    maker.backend.shutdown();
    let foreign =
        mac_with_a_bare_storage(&fake, &harness, &owner, "other", RawKeychain::default()).await;
    assert_eq!(foreign.backend.stage().await.unwrap(), Stage::Join);
    let refused = foreign.backend.create_archive().await.unwrap_err();
    assert!(matches!(
        refused,
        rckeep_lib::backend::SaveFailure::Storage(_)
    ));
    assert!(foreign.storages()[0].get("recovery").is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn adding_another_bucket_when_the_account_has_one_is_refused_as_a_conflict_and_the_account_s_storage_comes_in()
 {
    let Pair {
        fake,
        harness,
        owner,
        a,
        ..
    } = pair().await;
    // A second Mac of the account has no storage yet, and its owner is on the Add storage screen.
    let c = Mac::new(&fake, "C").await;
    c.sign_in_as(&fake, &owner);
    assert!(c.storages().is_empty());
    let input = harness.input("elsewhere");
    assert!(matches!(
        c.backend.test_connection(input.clone()).await.unwrap(),
        TestResult::Passed
    ));

    let refused = c.backend.save_connection(input, false).await.unwrap_err();

    // The account's storage is what this Mac has now, and nothing of the other bucket was kept.
    assert_eq!(
        refused,
        rckeep_lib::backend::SaveFailure::Account(rckeep_lib::account::AccountError::new(
            "conflict"
        ))
    );
    assert_eq!(c.storages().len(), 1);
    assert_eq!(c.storages()[0]["connection"]["bucket"], "shelf");
    // And the screens were told that the account changed under them.
    assert!(!c.emitted("account://changed").is_empty());
    assert_eq!(c.backend.stage().await.unwrap(), Stage::Ready);
    drop(a);
}

#[tokio::test(flavor = "multi_thread")]
async fn adding_the_accounts_own_bucket_is_not_a_conflict() {
    let Pair {
        fake,
        harness,
        owner,
        a,
        ..
    } = pair().await;
    let c = Mac::new(&fake, "C").await;
    c.sign_in_as(&fake, &owner);
    let input = harness.input("shelf");
    c.backend.test_connection(input.clone()).await.unwrap();
    assert_eq!(
        c.backend.save_connection(input, false).await.unwrap(),
        Stage::Ready
    );
    assert_eq!(c.storages()[0]["revision"], MADE + 1);
    drop(a);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sync_that_brings_the_first_storage_in_says_that_the_account_changed() {
    let Pair {
        fake,
        harness: _harness,
        owner,
        ..
    } = pair().await;
    let c = Mac::new(&fake, "C").await;
    c.sign_in_as(&fake, &owner);
    c.backend.sync_account().await.unwrap();
    assert_eq!(c.storages().len(), 1);
    let said = c.emitted("account://changed").len();
    assert!(said >= 1);
    // The same again changes nothing and says nothing.
    c.backend.sync_account().await.unwrap();
    assert_eq!(c.emitted("account://changed").len(), said);
}

/// One round: the engine starts while a sync that applies version 2 begins `delay` later; says what region the `store` remote ended with.
async fn the_remote_after_a_round(delay: Duration) -> String {
    let fake = Fake::start().await;
    let owner = fake.open_account(EMAIL).await;
    let id = rckeep_lib::storages::new_id();
    let old = connection("http://127.0.0.1:9", "shelf");
    let mut new = old.clone();
    new["region"] = json!("garage");
    let first = owner.seal(id, 1, &old, &owner.words);
    let hash = content_hash(&URL_SAFE_NO_PAD.decode(&first.ciphertext).unwrap());
    let mut items = fake.vault(EMAIL);
    items.push(owner.seal(id, 2, &new, &owner.words));
    fake.restore_vault(EMAIL, items);
    let mac = Mac::new(&fake, "Mac").await;
    let token = fake.open_session(EMAIL, "Mac");
    mac.seed(
        &owner.account_part(&fake, &token),
        Some(vec![json!({
            "id": id.to_string(), "revision": 1, "hash": hash,
            "connection": old, "recovery": owner.words,
        })]),
    );
    let (synced, started) = tokio::join!(
        async {
            tokio::time::sleep(delay).await;
            mac.backend.sync_account().await
        },
        async { mac.backend.engine().await.map(|_| ()) }
    );
    synced.unwrap();
    started.unwrap();
    assert_eq!(mac.storages()[0]["revision"], 2);
    let client = mac.backend.engine().await.unwrap().client().clone();
    let store = client
        .call("config/get", json!({ "name": "store" }))
        .await
        .unwrap();
    mac.backend.shutdown();
    store["region"].as_str().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_applied_while_rclone_starts_leaves_the_remotes_defined_for_the_new_connection() {
    // The sync begins at every moment of the engine's start-up, a few milliseconds apart.
    for round in 0..40u64 {
        let delay = Duration::from_millis(round * 4);
        assert_eq!(the_remote_after_a_round(delay).await, "garage", "{delay:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "the long sweep: 320 rounds over the start of rclone"]
async fn a_long_sweep_over_the_start_of_rclone_keeps_the_new_connection_every_time() {
    for round in 0..320u64 {
        let delay = Duration::from_micros(round * 1_500);
        assert_eq!(the_remote_after_a_round(delay).await, "garage", "{delay:?}");
    }
}
