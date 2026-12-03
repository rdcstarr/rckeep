//! Things that happen at the same time: a log out in the middle of a sync, a transfer queued while a change arrives, two flows at once.

use std::time::Duration;

use rckeep_lib::account::provider::Provider;
use rckeep_lib::account::sync::Outcome;
use serde_json::json;
use tempfile::TempDir;
use zeroize::Zeroizing;

use super::common::{noise, request};
use super::fake::Fake;
use super::harness::{EMAIL, MADE, Mac, PASSWORD, Pair, connection, pair, storage_id};
use super::signin::create;

/// Wraps a secret as the commands take it.
fn secret(text: &str) -> Zeroizing<String> {
    Zeroizing::new(text.to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_log_out_while_the_account_is_being_asked_leaves_nothing_of_the_account() {
    let Pair {
        fake,
        harness: _harness,
        owner,
        a,
        b,
    } = pair().await;
    // The account holds a newer version, which the sync of the second Mac has already been told when it is stopped.
    let mut rotated = connection(&_harness.address, "shelf");
    rotated["region"] = json!("garage");
    let mut items = fake.vault(EMAIL);
    let at = items
        .iter()
        .position(|item| item.kind == "storage")
        .unwrap();
    items[at] = owner.seal(storage_id(&fake), MADE + 1, &rotated, &owner.words);
    fake.restore_vault(EMAIL, items);
    let gate = fake.gate("get-vault");
    let syncing = tokio::spawn({
        let backend = b.backend.clone();
        async move { backend.sync_account().await }
    });
    gate.reached().await;

    // This Mac logs out while the answer is on its way.
    let out = b.backend.account_log_out().await.unwrap();
    gate.open();

    assert_eq!(syncing.await.unwrap().unwrap(), Outcome::Nothing);
    // Nothing of the account or of the newer version the late answer carried is brought back.
    assert!(
        b.item().get("account").is_none(),
        "the account was brought back"
    );
    assert!(b.storages().is_empty());
    assert!(!b.state().signed_in);
    assert!(out.session_ended);
    // The other Mac was never in the way.
    a.backend.sync_account().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_transfer_queued_while_the_account_is_being_asked_makes_the_change_wait_and_it_is_applied_after()
 {
    let Pair {
        fake,
        harness,
        owner,
        b,
        ..
    } = pair().await;
    let mut rotated = connection(&harness.address, "shelf");
    rotated["region"] = json!("garage");
    let mut items = fake.vault(EMAIL);
    let at = items
        .iter()
        .position(|item| item.kind == "storage")
        .unwrap();
    items[at] = owner.seal(storage_id(&fake), MADE + 1, &rotated, &owner.words);
    fake.restore_vault(EMAIL, items);
    let client = b.backend.engine().await.unwrap().client().clone();
    client
        .call("core/bwlimit", json!({ "rate": "1M" }))
        .await
        .unwrap();

    let gate = fake.gate("get-vault");
    let syncing = tokio::spawn({
        let backend = b.backend.clone();
        async move { backend.sync_account().await }
    });
    gate.reached().await;
    // A transfer is queued after the answer was made and before this Mac has it.
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("big.bin"), noise(1_500_000, 6)).unwrap();
    let transfer = b
        .backend
        .start_upload(request(folder.path(), "docs", false, false))
        .await
        .unwrap();
    gate.open();

    assert_eq!(syncing.await.unwrap().unwrap(), Outcome::Deferred);
    assert_eq!(b.storages()[0]["connection"]["region"], "us-east-1");
    super::common::ended(&b.log, &transfer).await;
    b.until("applied after the transfer", |mac| {
        mac.storages()[0]["revision"] == MADE + 1
    })
    .await;
    assert_eq!(b.storages()[0]["connection"]["region"], "garage");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_flows_started_at_once_leave_exactly_one_and_the_older_is_told_it_is_over() {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "Mac").await;
    let gate = fake.gate("post-auth-register-start");
    let first = tokio::spawn({
        let backend = mac.backend.clone();
        async move {
            backend
                .account_register("first@example.test".into(), secret(PASSWORD))
                .await
        }
    });
    gate.reached().await;
    // A second one starts and gets as far as its code while the first is still waiting for the service.
    mac.backend
        .account_register("second@example.test".into(), secret(PASSWORD))
        .await
        .unwrap();
    gate.open();

    assert_eq!(first.await.unwrap().unwrap_err().code, "code_expired");
    // What follows belongs to the second one alone.
    let words = mac
        .backend
        .account_submit_code(fake.code("second@example.test", "register"))
        .await
        .unwrap();
    assert!(matches!(
        words,
        rckeep_lib::account::state::AccountStep::Words { .. }
    ));
    let first_code = fake.code("first@example.test", "register");
    mac.backend.account_cancel();
    assert_eq!(
        mac.backend
            .account_submit_code(first_code)
            .await
            .unwrap_err()
            .code,
        "code_expired"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_that_finishes_after_the_owner_left_changes_nothing_and_ends_its_session() {
    let fake = Fake::start().await;
    create(&fake, &Mac::new(&fake, "First").await).await;
    let second = Mac::new(&fake, "Second").await;
    second
        .backend
        .account_sign_in(EMAIL.into(), secret(PASSWORD))
        .await
        .unwrap();
    let sessions = fake.sessions(EMAIL);
    let gate = fake.gate("post-auth-login-verify");
    let finishing = tokio::spawn({
        let backend = second.backend.clone();
        let code = fake.code(EMAIL, "login");
        async move { backend.account_submit_code(code).await }
    });
    gate.reached().await;
    second.backend.account_cancel();
    gate.open();

    assert_eq!(finishing.await.unwrap().unwrap_err().code, "code_expired");
    assert!(second.holds_nothing());
    // The session the service made for it was ended again.
    for _ in 0..100 {
        if fake.sessions(EMAIL) == sessions {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(fake.sessions(EMAIL), sessions);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_macs_saving_at_the_same_moment_keep_the_one_the_service_took_first() {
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
            rckeep_lib::connection::TestResult::Passed
        ));
    }
    // The first Mac's request is taken by the service, and its answer is on the way, when the second Mac's request arrives.
    let gate = fake.gate("put-vault-items-uuid");
    let first = tokio::spawn({
        let backend = a.backend.clone();
        let input = input.clone();
        async move { backend.save_connection(input, false).await }
    });
    gate.reached().await;
    let second = b.backend.save_connection(input, false).await;
    gate.open();

    assert_eq!(second.unwrap_err(), "conflict");
    first.await.unwrap().unwrap();
    // One version is in the account, and both Macs hold it.
    let stored = fake
        .vault(EMAIL)
        .into_iter()
        .find(|item| item.kind == "storage")
        .unwrap();
    assert_eq!(stored.revision, MADE + 1);
    assert_eq!(a.storages()[0]["revision"], MADE + 1);
    assert_eq!(b.storages()[0]["revision"], MADE + 1);
    assert_eq!(a.storages()[0]["hash"], b.storages()[0]["hash"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_fetched_with_a_session_that_is_gone_is_not_merged_into_the_next_one() {
    let Pair {
        fake,
        harness: _harness,
        owner,
        b,
        ..
    } = pair().await;
    // The account was asked with this Mac's session, and the answer holds the storage.
    let gate = fake.gate("get-vault");
    let syncing = tokio::spawn({
        let backend = b.backend.clone();
        async move { backend.sync_account().await }
    });
    gate.reached().await;
    // Meanwhile this Mac logs out and another session of the account is opened here, with nothing of the storage.
    b.backend.account_log_out().await.unwrap();
    b.sign_in_as(&fake, &owner);
    gate.open();

    assert_eq!(syncing.await.unwrap().unwrap(), Outcome::Nothing);
    assert!(
        b.storages().is_empty(),
        "the answer of the old session was merged"
    );
}

/// A signed-in Mac of an account whose owner connected Google, and a new Mac that waits to be approved on it.
async fn google_pair(fake: &Fake) -> (Mac, Mac, Vec<String>, super::harness::Owner) {
    let owner = fake.open_account(EMAIL).await;
    fake.connect_google(EMAIL, "sub-1");
    let approver = Mac::new(fake, "Signed In").await;
    approver.sign_in_as(fake, &owner);
    fake.google_identity("code-1", "sub-1", EMAIL, true);
    let new = Mac::new(fake, "New Mac").await;
    let (started, _) = tokio::join!(
        new.backend.account_oauth_start(Provider::Google),
        new.browser_returns("code-1")
    );
    let rckeep_lib::account::state::AccountStep::Approval { words, .. } = started.unwrap() else {
        panic!("not an approval");
    };
    (approver, new, words, owner)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_cancelled_while_it_fetches_the_vault_leaves_no_session_and_no_keychain() {
    let fake = Fake::start().await;
    create(&fake, &Mac::new(&fake, "First").await).await;
    let second = Mac::new(&fake, "Second").await;
    second
        .backend
        .account_sign_in(EMAIL.into(), secret(PASSWORD))
        .await
        .unwrap();
    let sessions = fake.sessions(EMAIL);
    let code = fake.code(EMAIL, "login");
    // The code is right, and the service is asked for the account's items before anything is written.
    let gate = fake.gate("get-vault");
    let finishing = tokio::spawn({
        let backend = second.backend.clone();
        async move { backend.account_submit_code(code).await }
    });
    gate.reached().await;
    second.backend.account_cancel();
    gate.open();

    assert_eq!(finishing.await.unwrap().unwrap_err().code, "code_expired");
    assert!(second.holds_nothing());
    assert!(second.emitted("account://changed").is_empty());
    second
        .until("its session is ended", |_| fake.sessions(EMAIL) == sessions)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approval_cancelled_while_the_vault_is_fetched_leaves_no_session_and_says_nothing() {
    let fake = Fake::start().await;
    let (approver, new, words, _) = google_pair(&fake).await;
    let sessions = fake.sessions(EMAIL);
    let id = approver.backend.account_approvals().await.unwrap()[0]
        .id
        .clone();
    let gate = fake.gate("get-vault");
    approver
        .backend
        .account_approve(&id, secret(&words.join(" ")))
        .await
        .unwrap();
    // The new Mac was approved and now asks for the account's items.
    gate.reached().await;
    new.backend.account_cancel();
    gate.open();

    new.until("its session is ended", |_| fake.sessions(EMAIL) == sessions)
        .await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(new.holds_nothing());
    assert!(new.emitted("account://google").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_24_words_cancelled_while_the_service_answers_leave_no_session_and_no_keychain() {
    let fake = Fake::start().await;
    let (_, new, _, owner) = google_pair(&fake).await;
    let sessions = fake.sessions(EMAIL);
    let gate = fake.gate("post-auth-google-recover");
    let using = tokio::spawn({
        let backend = new.backend.clone();
        let words = secret(&owner.words);
        async move { backend.account_oauth_use_words(words).await }
    });
    gate.reached().await;
    new.backend.account_cancel();
    gate.open();

    assert_eq!(using.await.unwrap().unwrap_err().code, "code_expired");
    assert!(new.holds_nothing());
    new.until("its session is ended", |_| fake.sessions(EMAIL) == sessions)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_password_cancelled_while_it_is_sent_and_an_account_cancelled_while_it_is_made_leave_no_session_behind()
 {
    let fake = Fake::start().await;
    // Creating: the three words are right, the account is made, and the owner leaves while the service answers.
    let mac = Mac::new(&fake, "Mac").await;
    mac.backend
        .account_register(EMAIL.into(), secret(PASSWORD))
        .await
        .unwrap();
    let step = mac
        .backend
        .account_submit_code(fake.code(EMAIL, "register"))
        .await
        .unwrap();
    let gate = fake.gate("post-auth-register");
    let answers = super::harness::answers(&step);
    let creating = tokio::spawn({
        let backend = mac.backend.clone();
        async move { backend.account_confirm_words(answers).await }
    });
    gate.reached().await;
    mac.backend.account_cancel();
    gate.open();
    assert_eq!(creating.await.unwrap().unwrap_err().code, "code_expired");
    assert!(mac.holds_nothing());
    mac.until("its session is ended", |_| fake.sessions(EMAIL) == 0)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_password_cancelled_while_it_is_sent_leaves_no_session_and_no_keychain() {
    let fake = Fake::start().await;
    let words = create(&fake, &Mac::new(&fake, "First").await).await;
    let lost = Mac::new(&fake, "Lost").await;
    lost.backend
        .account_recover(EMAIL.into(), secret(&words))
        .await
        .unwrap();
    lost.backend
        .account_submit_code(fake.code(EMAIL, "recover"))
        .await
        .unwrap();
    let gate = fake.gate("put-account-password");
    let finishing = tokio::spawn({
        let backend = lost.backend.clone();
        async move { backend.account_finish_recovery(secret(PASSWORD)).await }
    });
    gate.reached().await;
    lost.backend.account_cancel();
    gate.open();

    assert_eq!(finishing.await.unwrap().unwrap_err().code, "code_expired");
    assert!(lost.holds_nothing());
    // The password was changed, which ended every session, and the one made for this Mac was ended too.
    lost.until("no session is left", |_| fake.sessions(EMAIL) == 0)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_log_out_while_a_new_password_is_sent_is_not_undone_by_the_answer() {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "Mac").await;
    let words = create(&fake, &mac).await;
    // The signed-in Mac sets a new password, which is the Forgot password flow, and logs out while it is sent.
    mac.backend
        .account_recover(EMAIL.into(), secret(&words))
        .await
        .unwrap();
    mac.backend
        .account_submit_code(fake.code(EMAIL, "recover"))
        .await
        .unwrap();
    let gate = fake.gate("put-account-password");
    let finishing = tokio::spawn({
        let backend = mac.backend.clone();
        async move { backend.account_finish_recovery(secret(PASSWORD)).await }
    });
    gate.reached().await;
    mac.backend.account_log_out().await.unwrap();
    gate.open();

    assert_eq!(finishing.await.unwrap().unwrap_err().code, "code_expired");
    assert!(mac.holds_nothing(), "the account was put back");
    assert!(!mac.state().signed_in);
    mac.until("no session is left", |_| fake.sessions(EMAIL) == 0)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn leaving_at_every_step_of_signing_in_and_recovering_ends_the_flow_and_writes_nothing() {
    let fake = Fake::start().await;
    let words = create(&fake, &Mac::new(&fake, "First").await).await;
    let sessions = fake.sessions(EMAIL);

    // The password is sent, and the code is asked for again, and the code is checked: leaving at each.
    let mac = Mac::new(&fake, "Mac").await;
    let gate = fake.gate("post-auth-login");
    let starting = tokio::spawn({
        let backend = mac.backend.clone();
        async move {
            backend
                .account_sign_in(EMAIL.into(), secret(PASSWORD))
                .await
        }
    });
    gate.reached().await;
    mac.backend.account_cancel();
    gate.open();
    assert_eq!(starting.await.unwrap().unwrap_err().code, "code_expired");

    mac.backend
        .account_sign_in(EMAIL.into(), secret(PASSWORD))
        .await
        .unwrap();
    let gate = fake.gate("post-auth-login");
    let again = tokio::spawn({
        let backend = mac.backend.clone();
        async move { backend.account_resend_code().await }
    });
    gate.reached().await;
    mac.backend.account_cancel();
    gate.open();
    assert_eq!(again.await.unwrap().unwrap_err().code, "code_expired");

    // Recovering: the words are sent, the code is checked.
    let gate = fake.gate("post-auth-recover");
    let recovering = tokio::spawn({
        let backend = mac.backend.clone();
        let words = secret(&words);
        async move { backend.account_recover(EMAIL.into(), words).await }
    });
    gate.reached().await;
    mac.backend.account_cancel();
    gate.open();
    assert_eq!(recovering.await.unwrap().unwrap_err().code, "code_expired");
    mac.backend
        .account_recover(EMAIL.into(), secret(&words))
        .await
        .unwrap();
    let code = fake.code(EMAIL, "recover");
    let gate = fake.gate("post-auth-recover-verify");
    let checking = tokio::spawn({
        let backend = mac.backend.clone();
        async move { backend.account_submit_code(code).await }
    });
    gate.reached().await;
    mac.backend.account_cancel();
    gate.open();
    assert_eq!(checking.await.unwrap().unwrap_err().code, "code_expired");

    assert!(mac.holds_nothing());
    assert_eq!(fake.sessions(EMAIL), sessions);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_google_sign_up_left_while_the_account_is_made_writes_nothing_and_ends_its_session() {
    let fake = Fake::start().await;
    fake.google_identity("code-1", "new-sub", "new@gmail.example", true);
    let mac = Mac::new(&fake, "Mac").await;
    let (started, _) = tokio::join!(
        mac.backend.account_oauth_start(Provider::Google),
        mac.browser_returns("code-1")
    );
    let step = started.unwrap();
    let answers = super::harness::answers(&step);
    let gate = fake.gate("post-auth-register");
    let creating = tokio::spawn({
        let backend = mac.backend.clone();
        async move { backend.account_confirm_words(answers).await }
    });
    gate.reached().await;
    mac.backend.account_cancel();
    gate.open();

    assert_eq!(creating.await.unwrap().unwrap_err().code, "code_expired");
    assert!(mac.holds_nothing());
    mac.until("no session is left", |_| {
        fake.sessions("new@gmail.example") == 0
    })
    .await;
}
