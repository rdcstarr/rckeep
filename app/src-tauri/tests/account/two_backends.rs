//! The whole story with two backends, each with its own Keychain item: create, sign in, sync, key change, log out others, change password, recover, approval, and a restored service.

use rckeep_lib::account::hub::OAUTH_EVENT;
use rckeep_lib::account::provider::Provider;
use rckeep_lib::account::state::NoticeKind;
use rckeep_lib::vault::Stage;
use serde_json::json;
use tempfile::TempDir;
use zeroize::Zeroizing;

use super::common::{S3Harness, ended, request};
use super::fake::Fake;
use super::harness::{EMAIL, MADE, Mac, OTHER_PASSWORD, PASSWORD, is_done};
use super::signin::{create, sign_in};

/// Wraps a secret as the commands take it.
fn secret(text: &str) -> Zeroizing<String> {
    Zeroizing::new(text.to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn two_macs_live_the_whole_account_story_against_one_service_and_one_bucket() {
    let fake = Fake::start().await;
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");

    // 1. The first Mac creates the account and adds the first storage with the account's words.
    let one = Mac::new(&fake, "One").await;
    let words = create(&fake, &one).await;
    one.add_storage(&harness, "shelf").await;
    assert_eq!(one.storages()[0]["recovery"], words);
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("a.txt"), "alpha").unwrap();
    let id = one
        .backend
        .start_upload(request(folder.path(), "docs", false, false))
        .await
        .unwrap();
    ended(&one.log, &id).await;

    // 2. The second Mac signs in with the password and the mailed code and sees the same archive.
    let two = Mac::new(&fake, "Two").await;
    let step = sign_in(&fake, &two).await;
    assert!(is_done(&step, Stage::Ready));
    let listed = two.backend.list_archives().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "docs");

    // 3. A change of keys on the first Mac reaches the second when its window comes to the front.
    let input = harness.input("shelf");
    one.backend.test_connection(input.clone()).await.unwrap();
    one.backend.save_connection(input, false).await.unwrap();
    assert_eq!(one.storages()[0]["revision"], MADE + 1);
    two.backend.set_in_front(true).await;
    assert_eq!(two.storages()[0]["revision"], MADE + 1);
    assert_eq!(two.storages()[0]["hash"], one.storages()[0]["hash"]);

    // 4. The service is restored from a backup that holds the first version only: the first Mac warns and saves its copy again.
    let current = fake.vault(EMAIL);
    let mut older = current.clone();
    let owner_item = older
        .iter_mut()
        .find(|item| item.kind == "storage")
        .unwrap();
    owner_item.revision = 1;
    fake.restore_vault(EMAIL, older);
    one.backend.sync_account().await.unwrap();
    let notice = one
        .state()
        .notices
        .into_iter()
        .find(|notice| notice.can_save_again)
        .expect("the restore is noticed");
    assert!(matches!(
        notice.kind,
        NoticeKind::OldData | NoticeKind::ConflictingData
    ));
    one.backend.account_save_again(&notice.id).await.unwrap();
    assert!(one.storages()[0]["revision"].as_u64().unwrap() >= 3);
    two.backend.sync_account().await.unwrap();
    assert_eq!(two.storages()[0]["hash"], one.storages()[0]["hash"]);

    // 5. The first Mac logs out the others; the second keeps its archive and signs in again.
    one.backend.account_log_out_others().await.unwrap();
    two.backend.sync_account().await.unwrap_err();
    assert!(two.state().sign_in_again);
    assert_eq!(two.backend.list_archives().await.unwrap().len(), 1);
    let step = sign_in(&fake, &two).await;
    assert!(is_done(&step, Stage::Ready));

    // 6. The first Mac changes the password; the second is signed out and signs in with the new one.
    one.backend
        .account_change_password(secret(PASSWORD), secret(OTHER_PASSWORD))
        .await
        .unwrap();
    two.backend.sync_account().await.unwrap_err();
    assert!(two.state().sign_in_again);

    // 7. A Mac that lost the password recovers with the 24 words and the mailed code.
    let three = Mac::new(&fake, "Three").await;
    three
        .backend
        .account_recover(EMAIL.into(), secret(&words))
        .await
        .unwrap();
    three
        .backend
        .account_submit_code(fake.code(EMAIL, "recover"))
        .await
        .unwrap();
    let step = three
        .backend
        .account_finish_recovery(secret(PASSWORD))
        .await
        .unwrap();
    assert!(is_done(&step, Stage::Ready));
    assert_eq!(three.backend.list_archives().await.unwrap().len(), 1);
    one.backend.sync_account().await.unwrap_err();
    assert!(one.state().sign_in_again);
    // Signed in again with the new password, so the first Mac keeps its storage and is in the account.
    one.backend
        .account_sign_in(EMAIL.into(), secret(PASSWORD))
        .await
        .unwrap();
    one.backend
        .account_submit_code(fake.code(EMAIL, "login"))
        .await
        .unwrap();
    assert!(!one.state().sign_in_again);

    // 8. Google is connected, and a fourth Mac is approved by a signed-in one.
    fake.google_identity("code-1", "sub-1", EMAIL, true);
    one.opened.lock().unwrap().clear();
    let (connected, _) = tokio::join!(
        one.backend
            .account_oauth_connect(Provider::Google, secret(PASSWORD)),
        one.browser_returns("code-1")
    );
    assert!(connected.unwrap().google_connected);
    fake.google_identity("code-2", "sub-1", EMAIL, true);
    let four = Mac::new(&fake, "Four").await;
    let (started, _) = tokio::join!(
        four.backend.account_oauth_start(Provider::Google),
        four.browser_returns("code-2")
    );
    let rckeep_lib::account::state::AccountStep::Approval { words: six, .. } = started.unwrap()
    else {
        panic!("not an approval");
    };
    let waiting = one.backend.account_approvals().await.unwrap();
    assert_eq!(waiting[0].name, "Four");
    one.backend
        .account_approve(&waiting[0].id, secret(&six.join(" ")))
        .await
        .unwrap();
    four.until("the fourth Mac is in", |mac| {
        mac.emitted(OAUTH_EVENT)
            .contains(&json!({ "step": "done", "stage": "ready" }))
    })
    .await;
    assert_eq!(four.backend.list_archives().await.unwrap().len(), 1);
    assert_eq!(four.account()["words"], words);

    // Nothing the service was ever sent could be read: not a word of the account, not a key.
    for request in fake.mock.seen() {
        let body = String::from_utf8_lossy(&request.raw_body);
        assert!(!body.contains(&words) && !body.contains(PASSWORD) && !body.contains("shelf"));
    }
}
