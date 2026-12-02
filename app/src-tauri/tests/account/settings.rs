//! What the owner does to an open account: logging out, ending the other Macs, changing the password, and a session that ends.

use rckeep_lib::backend::PLAIN_HTTP;
use rckeep_lib::connection::{ConnectionInput, TestResult};
use rckeep_lib::vault::Stage;
use tempfile::TempDir;
use zeroize::Zeroizing;

use super::common::{S3Harness, noise, request};
use super::fake::Fake;
use super::harness::{EMAIL, Mac, OTHER_PASSWORD, PASSWORD, Pair, is_done, pair};
use super::signin::{create, sign_in};

/// Wraps a secret as the commands take it.
fn secret(text: &str) -> Zeroizing<String> {
    Zeroizing::new(text.to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn logging_out_forgets_the_account_and_its_storage_on_this_mac_and_changes_nothing_elsewhere()
{
    let Pair {
        fake,
        harness: _harness,
        a,
        b,
        ..
    } = pair().await;
    let kept = fake.vault(EMAIL).len();
    let sessions = fake.sessions(EMAIL);
    let bucket_before = std::fs::read_dir(_harness.create_bucket("shelf"))
        .unwrap()
        .count();

    let out = a.backend.account_log_out().await.unwrap();

    assert!(out.session_ended);
    assert_eq!(out.stage, Stage::Connect);
    assert!(a.holds_nothing());
    assert!(!a.state().signed_in);
    // Only this Mac's session ended; the account and the other Mac are as they were.
    assert_eq!(fake.sessions(EMAIL), sessions - 1);
    assert_eq!(fake.vault(EMAIL).len(), kept);
    assert_eq!(
        std::fs::read_dir(_harness.create_bucket("shelf"))
            .unwrap()
            .count(),
        bucket_before
    );
    b.backend.sync_account().await.unwrap();
    assert_eq!(b.storages().len(), 1);
    // And this Mac is at Sign in with no S3 values to ask for, ready to connect to anything.
    assert_eq!(a.backend.stage().await.unwrap(), Stage::Connect);
    assert!(a.backend.saved_connection().unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn logging_out_without_the_service_still_forgets_this_mac_and_says_the_session_lives_on() {
    let Pair {
        fake,
        harness: _harness,
        a,
        ..
    } = pair().await;
    let sessions = fake.sessions(EMAIL);
    fake.mock.close().await;

    let out = a.backend.account_log_out().await.unwrap();

    assert!(!out.session_ended);
    assert!(a.holds_nothing());
    // The service was never told, so the session still stands until Log out other Macs or a password change.
    fake.mock.reopen().await;
    assert_eq!(fake.sessions(EMAIL), sessions);
}

#[tokio::test(flavor = "multi_thread")]
async fn logging_out_is_refused_while_a_transfer_runs_and_the_service_is_not_told() {
    let Pair {
        fake,
        harness: _harness,
        a,
        ..
    } = pair().await;
    let client = a.backend.engine().await.unwrap().client().clone();
    client
        .call("core/bwlimit", serde_json::json!({ "rate": "1M" }))
        .await
        .unwrap();
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("big.bin"), noise(1_500_000, 8)).unwrap();
    let transfer = a
        .backend
        .start_upload(request(folder.path(), "docs", false, false))
        .await
        .unwrap();
    let before = a.item();

    assert_eq!(a.backend.account_log_out().await.unwrap_err().code, "busy");

    assert_eq!(a.item(), before);
    assert_eq!(fake.taken("post-auth-logout"), 0);
    super::common::ended(&a.log, &transfer).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn logging_out_the_others_ends_their_sessions_and_their_archive_keeps_working() {
    let Pair {
        fake,
        harness: _harness,
        a,
        b,
        ..
    } = pair().await;
    a.backend.account_log_out_others().await.unwrap();
    assert_eq!(fake.sessions(EMAIL), 1);

    // The other Mac is refused, drops only its token, and goes on from what it has.
    b.backend.sync_account().await.unwrap_err();
    let state = b.state();
    assert!(state.sign_in_again && state.signed_in);
    assert!(b.account()["token"].is_null());
    // Everything but the token is kept whole.
    assert_eq!(b.account()["ak"].as_str().unwrap().len(), 64);
    assert_eq!(
        b.account()["words"].as_str().unwrap().split(' ').count(),
        24
    );
    assert!(b.account()["accountId"].is_string() && b.account()["server"].is_string());
    assert_eq!(b.storages().len(), 1);
    assert_eq!(b.backend.stage().await.unwrap(), Stage::Ready);
    assert!(b.backend.list_archives().await.unwrap().is_empty());
    // Nothing is asked of the service until the owner signs in again.
    let asked = fake.mock.seen().len();
    assert_eq!(
        b.backend.sync_account().await.unwrap(),
        rckeep_lib::account::sync::Outcome::Nothing
    );
    assert_eq!(fake.mock.seen().len(), asked);
    // This Mac is still in.
    a.backend.sync_account().await.unwrap();
    assert!(!a.state().sign_in_again);
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_in_again_after_the_session_ended_brings_the_token_back_and_keeps_the_storage() {
    let fake = Fake::start().await;
    let first = Mac::new(&fake, "First").await;
    create(&fake, &first).await;
    let second = Mac::new(&fake, "Second").await;
    sign_in(&fake, &second).await;
    first.backend.account_log_out_others().await.unwrap();
    second.backend.sync_account().await.unwrap_err();
    assert!(second.state().sign_in_again);
    let account_before = second.account();

    // Another address is not the account this Mac holds.
    let refused = second
        .backend
        .account_sign_in("someone@example.test".into(), secret(PASSWORD))
        .await;
    assert_eq!(refused.unwrap_err().code, "other");
    assert!(second.state().sign_in_again);

    second
        .backend
        .account_sign_in(EMAIL.into(), secret(PASSWORD))
        .await
        .unwrap();
    let step = second
        .backend
        .account_submit_code(fake.code(EMAIL, "login"))
        .await
        .unwrap();
    assert!(is_done(&step, Stage::Connect));
    assert!(!second.state().sign_in_again);
    assert_eq!(second.account()["accountId"], account_before["accountId"]);
    assert_eq!(second.account()["ak"], account_before["ak"]);
    assert!(second.account()["token"].is_string());
}

#[tokio::test(flavor = "multi_thread")]
async fn changing_the_password_keeps_this_mac_in_and_signs_the_others_out() {
    let fake = Fake::start().await;
    let first = Mac::new(&fake, "First").await;
    create(&fake, &first).await;
    let second = Mac::new(&fake, "Second").await;
    sign_in(&fake, &second).await;
    assert_eq!(fake.sessions(EMAIL), 2);

    // A wrong current password and a weak new one change nothing.
    let wrong = first
        .backend
        .account_change_password(
            secret(OTHER_PASSWORD),
            secret("another-long-passphrase-8123"),
        )
        .await;
    assert_eq!(wrong.unwrap_err().code, "wrong_credentials");
    let weak = first
        .backend
        .account_change_password(secret(PASSWORD), secret("short"))
        .await;
    assert_eq!(weak.unwrap_err().code, "password_too_short");
    assert_eq!(fake.sessions(EMAIL), 2);

    let state = first
        .backend
        .account_change_password(secret(PASSWORD), secret(OTHER_PASSWORD))
        .await
        .unwrap();
    assert!(state.signed_in && !state.sign_in_again);
    assert_eq!(fake.sessions(EMAIL), 1);
    first.backend.sync_account().await.unwrap();
    second.backend.sync_account().await.unwrap_err();
    assert!(second.state().sign_in_again);

    // The old password no longer opens the account and the new one does.
    let third = Mac::new(&fake, "Third").await;
    assert_eq!(
        third
            .backend
            .account_sign_in(EMAIL.into(), secret(PASSWORD))
            .await
            .unwrap_err()
            .code,
        "wrong_credentials"
    );
    third
        .backend
        .account_sign_in(EMAIL.into(), secret(OTHER_PASSWORD))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn changing_the_password_ends_the_google_connection_on_this_mac_at_once() {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "First").await;
    create(&fake, &mac).await;
    fake.connect_google(EMAIL, "google-sub-1");
    mac.backend.sync_account().await.unwrap();
    assert!(mac.state().google_connected);

    let state = mac
        .backend
        .account_change_password(secret(PASSWORD), secret(OTHER_PASSWORD))
        .await
        .unwrap();

    // Said by the answer and by the Keychain item, before any sync could say it.
    assert!(!state.google_connected);
    assert!(mac.account().get("googleConnected").is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_password_is_not_changed_when_the_service_cannot_be_reached_and_a_lost_answer_is_not_called_a_failure()
 {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "First").await;
    create(&fake, &mac).await;

    fake.mock.close().await;
    let down = mac
        .backend
        .account_change_password(secret(PASSWORD), secret(OTHER_PASSWORD))
        .await;
    assert_eq!(down.unwrap_err().code, "unreachable");
    fake.mock.reopen().await;
    // The old password still opens the account.
    let other = Mac::new(&fake, "Other").await;
    other
        .backend
        .account_sign_in(EMAIL.into(), secret(PASSWORD))
        .await
        .unwrap();
    other.backend.account_cancel();

    // The change is sent and no answer comes back: the Mac says it could not confirm, and the new password is the account's.
    fake.mock
        .arm("put-account-password", super::mock::Reply::Drop);
    let lost = mac
        .backend
        .account_change_password(secret(PASSWORD), secret(OTHER_PASSWORD))
        .await;
    assert_eq!(lost.unwrap_err().code, "no_answer");
    // Whether it applied is not known to this Mac, which still holds its old session; the service did not apply it here.
    assert_eq!(
        fake.mock.seen_for("put-account-password").len(),
        1,
        "the change is sent once and never repeated"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_service_down_the_archive_works_and_edits_say_they_need_it() {
    let Pair {
        fake, harness, a, ..
    } = pair().await;
    fake.mock.close().await;
    assert_eq!(a.backend.stage().await.unwrap(), Stage::Ready);
    assert!(a.backend.list_archives().await.unwrap().is_empty());
    a.backend.sync_account().await.unwrap_err();
    assert!(a.state().offline && !a.state().sign_in_again);

    let input = harness.input("shelf");
    assert!(matches!(
        a.backend.test_connection(input.clone()).await.unwrap(),
        rckeep_lib::connection::TestResult::Passed
    ));
    let before = a.item();
    // The account is what could not be reached, so it is an account failure and not text.
    assert_eq!(
        a.backend.save_connection(input, false).await.unwrap_err(),
        rckeep_lib::backend::SaveFailure::Account(rckeep_lib::account::AccountError::new(
            "unreachable"
        ))
    );
    assert_eq!(a.item(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn plain_http_inside_an_account_is_saved_only_with_the_owners_yes_and_the_account_is_not_asked_before()
 {
    let fake = Fake::start().await;
    let owner = fake.open_account(EMAIL).await;
    let mac = Mac::new(&fake, "Home Mac").await;
    mac.sign_in_as(&fake, &owner);
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");
    // `0.0.0.0` is neither `127.0.0.0/8`, `::1` nor `localhost`, and it reaches the harness all the same.
    let input = ConnectionInput {
        address: harness.address.replace("127.0.0.1", "0.0.0.0"),
        ..harness.input("shelf")
    };
    assert!(matches!(
        mac.backend.test_connection(input.clone()).await.unwrap(),
        TestResult::Passed
    ));
    let before = mac.item();
    let asked = fake.mock.seen().len();

    let refused = mac.backend.save_connection(input.clone(), false).await;

    assert_eq!(refused.unwrap_err(), PLAIN_HTTP);
    assert_eq!(mac.item(), before);
    assert_eq!(fake.mock.seen().len(), asked);
    assert!(mac.backend.saved_connection().unwrap().is_none());

    assert_eq!(
        mac.backend
            .save_connection(input.clone(), true)
            .await
            .unwrap(),
        Stage::Create
    );
    assert!(mac.backend.saved_connection().unwrap().unwrap().plain_http);

    // The saved address is the remembered answer.
    assert_eq!(
        mac.backend.save_connection(input, false).await.unwrap(),
        Stage::Create
    );
}
