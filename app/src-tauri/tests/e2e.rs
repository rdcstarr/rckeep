//! Two real backends, each with its own Keychain item and its own storage, against a real account service.
//!
//! Every test is ignored: it needs a running service, which the environment names.
//!
//! - `RCKEEP_E2E_URL`: the service's https address.
//! - `RCKEEP_E2E_CA`: the PEM of its certificate authority, for a service whose certificate no public authority vouches for.
//! - `RCKEEP_E2E_MAIL_CMD`: a command given an address as `$1` and an RFC 3339 time as `$2`, which prints the newest
//!   eight-digit code mailed to the address after that time.
//! - `RCKEEP_E2E_EMAIL_PATTERN`: an address with `%s` where the run's id goes.
//! - `RCKEEP_E2E_DELETE_CMD`: a command given an address, which deletes that address's account and succeeds when there is none.
//! - `RCKEEP_E2E_LEDGER`: a file that names each address before it is first used and drops it once its account is deleted; a
//!   deletion that fails fails the test and leaves the address there, and `app/scripts/e2e/sweep.sh` deletes what it still names.
//! - `RCKEEP_E2E_RUN`: the run id that makes every address (random for each test when unset), so that a service that lets only
//!   listed addresses register can be given them first: `app/scripts/e2e/addresses.sh <id>` prints them.
//! - `RCKEEP_E2E_DB_CMD`: a command that runs the SQL on its input on the service's database.
//! - `RCKEEP_E2E_GOOGLE`: `1` to run the Google flows against the composed service's stand-in, `off` to check a service
//!   that has no Google client, `0` or nothing to leave Google out.
//! - `RCKEEP_E2E_ALLOW_SKIP`: what the run may leave out on purpose, comma separated: `rollback` (without a database command),
//!   `google` and `google-off`. A test that would be left out and is not named here fails: a test that is not run proves nothing.
//!
//! `app/scripts/e2e/composed.sh` starts a service and sets all of them. A failure says what the app or the service
//! answered by its code, never a password, words, a token, a key or a code.

// The test of a rolled back service exists on Linux only: what nothing else uses is unused elsewhere.
#![cfg_attr(not(target_os = "linux"), allow(unused_imports, dead_code))]

#[path = "common/mod.rs"]
mod common;
#[path = "e2e/env.rs"]
mod env;
#[path = "e2e/google.rs"]
mod google;
#[path = "e2e/mac.rs"]
mod mac;
#[path = "e2e/run.rs"]
mod run;
#[path = "e2e/storage.rs"]
mod storage;

use rckeep_lib::account::hub::{ACCOUNT_EVENT, OAUTH_EVENT};
use rckeep_lib::account::provider::Provider;
use rckeep_lib::account::state::{AccountStep, ApprovalRequest, Confirmed, NoticeKind};
use rckeep_lib::account::wire::ApprovalState;
use rckeep_lib::keys::{ApprovalWords, RecoveryPhrase};
use rckeep_lib::vault::Stage;
use serde_json::json;
use tempfile::TempDir;

use common::{ended, request};
use env::{Env, Google};
use google::Identity;
use mac::{
    Mac, answers, assert_at, code_of, done, kind, password, patient, same, secret, words_of,
};
use run::Run;
use storage::Storage;

/// A run against the service the environment names.
fn start() -> Run {
    Run::new(Env::load())
}

/// Puts a folder with one small file in `docs` on `mac` and waits for the upload to end.
async fn upload_docs(mac: &Mac) {
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("a.txt"), "alpha").unwrap();
    let id = mac
        .backend
        .start_upload(request(folder.path(), "docs", false, false))
        .await
        .unwrap();
    let events = ended(&mac.log, &id).await;
    assert!(
        events
            .iter()
            .any(|event| event.step == rckeep_lib::transfers::Step::Done),
        "the upload did not finish"
    );
}

/// The names of the archives `mac` lists.
async fn archives(mac: &Mac) -> Vec<String> {
    mac.backend
        .list_archives()
        .await
        .unwrap()
        .into_iter()
        .map(|archive| archive.name)
        .collect()
}

/// An account with one storage and an archive, made on a first Mac.
struct Shelf {
    /// The run, whose accounts are deleted when it ends.
    run: Run,
    /// The account's address.
    email: String,
    /// The account's password.
    password: String,
    /// The account's 24 words.
    words: String,
    /// The storage, which stops being served when this ends.
    storage: Storage,
    /// The Mac that made the account.
    one: Mac,
}

/// Creates an account on a first Mac, adds a storage and uploads one small folder.
async fn shelf(label: &str) -> Shelf {
    let run = start();
    let email = run.address(label);
    let password = password();
    let one = Mac::new(&run.env, "One").await;
    let words = one.create_account(&run, &email, &password).await;
    let storage = Storage::start("shelf").await;
    one.add_storage(&storage, "shelf").await;
    upload_docs(&one).await;
    Shelf {
        run,
        email,
        password,
        words,
        storage,
        one,
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running account service: see the top of this file"]
async fn an_account_is_created_with_the_mailed_code_and_a_second_mac_signs_in_to_its_archive() {
    let run = start();
    let email = run.address("create");
    let password = password();
    let one = Mac::new(&run.env, "One").await;

    // Signed out: nothing saved and nothing asked.
    assert!(one.holds_nothing());
    assert!(!one.state().signed_in);

    let words = one.create_account(&run, &email, &password).await;
    assert_eq!(words.split(' ').count(), 24);
    let account = one.account();
    assert_eq!(account["email"], email);
    same("the account's words", &account["words"], &words);
    assert!(account["token"].is_string());
    assert!(one.state().signed_in);
    assert_eq!(one.session().await, "ok");

    // The first storage is encrypted with the account's words, and the service holds it.
    let storage = Storage::start("shelf").await;
    one.add_storage(&storage, "shelf").await;
    same(
        "the account's words",
        &one.storages()[0]["recovery"],
        &words,
    );
    assert!(one.items_on_the_service().await.1);
    upload_docs(&one).await;

    // A second Mac with nothing saved signs in with the password and the code, and opens the same archive.
    let two = Mac::new(&run.env, "Two").await;
    let step = two.sign_in(&run, &email, &password).await;
    assert_at(&step, Stage::Ready);
    assert_eq!(archives(&two).await, ["docs"]);
    same("the account's words", &two.account()["words"], &words);
    assert_eq!(two.session().await, "ok");
    assert_eq!(one.session().await, "ok");

    // Nothing about the account is kept anywhere but the Keychain item.
    assert_eq!(two.storages()[0]["hash"], one.storages()[0]["hash"]);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running account service: see the top of this file"]
async fn a_storage_and_then_a_key_changed_on_one_mac_arrive_on_the_other_and_are_used() {
    let run = start();
    let email = run.address("share");
    let password = password();
    let one = Mac::new(&run.env, "One").await;
    one.create_account(&run, &email, &password).await;

    // The second Mac signs in while the account has no storage: it is asked to add one.
    let two = Mac::new(&run.env, "Two").await;
    let step = two.sign_in(&run, &email, &password).await;
    assert_at(&step, Stage::Connect);
    assert!(two.storages().is_empty());

    // The first Mac adds the storage; the second takes it in when its window comes to the front.
    let mut storage = Storage::start("shelf").await;
    one.add_storage(&storage, "shelf").await;
    upload_docs(&one).await;
    two.backend.set_in_front(true).await;
    two.until("the storage arrived", |mac| mac.storages().len() == 1)
        .await;
    assert_eq!(two.storages()[0]["hash"], one.storages()[0]["hash"]);
    assert_eq!(two.backend.stage().await.unwrap(), Stage::Ready);
    assert_eq!(archives(&two).await, ["docs"]);

    // The owner makes a new key at his provider and puts it into the first Mac.
    storage.add_key().await;
    let input = storage.input("shelf", 1);
    one.backend.test_connection(input.clone()).await.unwrap();
    one.backend.save_connection(input, false).await.unwrap();
    assert_eq!(one.storages()[0]["revision"], 3);
    same(
        "the saved access key",
        &one.storages()[0]["connection"]["accessKeyId"],
        &storage.keys[1].id,
    );

    // It arrives on the second Mac as the same copy.
    two.backend.set_in_front(true).await;
    two.until("the new key arrived", |mac| {
        mac.storages()[0]["revision"] == 3
    })
    .await;
    assert_eq!(two.storages()[0]["hash"], one.storages()[0]["hash"]);
    same(
        "the saved access key",
        &two.storages()[0]["connection"]["accessKeyId"],
        &storage.keys[1].id,
    );

    // The old key is deleted at the provider: only a Mac that uses the new one still reaches the storage.
    storage.revoke_first_key().await;
    assert_eq!(archives(&two).await, ["docs"]);
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("b.txt"), "beta").unwrap();
    let id = two
        .backend
        .start_upload(request(folder.path(), "more", false, false))
        .await
        .unwrap();
    let events = ended(&two.log, &id).await;
    assert!(
        events
            .iter()
            .any(|event| event.step == rckeep_lib::transfers::Step::Done)
    );
    assert_eq!(archives(&one).await.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running account service: see the top of this file"]
async fn logging_out_the_other_macs_ends_their_session_and_keeps_their_archive() {
    let Shelf {
        run,
        email,
        password,
        one,
        storage: _storage,
        ..
    } = shelf("others").await;
    let two = Mac::new(&run.env, "Two").await;
    two.sign_in(&run, &email, &password).await;
    assert_eq!(two.session().await, "ok");

    done(
        "log out other Macs",
        one.backend.account_log_out_others().await,
    );

    // The service refuses the other Mac's session and not this one's; the other Mac says so and keeps working from its copy.
    assert_eq!(two.session().await, "session_ended");
    assert_eq!(one.session().await, "ok");
    assert_eq!(code_of(two.backend.sync_account().await), "session_ended");
    assert!(two.state().sign_in_again);
    assert_eq!(archives(&two).await, ["docs"]);
    assert_eq!(two.storages().len(), 1);

    // It signs in again with the password and a new code, and is in sync again.
    let step = two.sign_in(&run, &email, &password).await;
    assert_at(&step, Stage::Ready);
    assert!(!two.state().sign_in_again);
    assert_eq!(two.session().await, "ok");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running account service: see the top of this file"]
async fn changing_the_password_refuses_the_old_one_and_signs_the_other_macs_out() {
    let Shelf {
        run,
        email,
        password: old,
        one,
        storage: _storage,
        ..
    } = shelf("password").await;
    let two = Mac::new(&run.env, "Two").await;
    two.sign_in(&run, &email, &old).await;
    let new = mac::password();

    // The wrong current password changes nothing.
    let wrong = one
        .backend
        .account_change_password(secret("not the password at all"), secret(&new))
        .await;
    assert_eq!(code_of(wrong), "wrong_credentials");
    assert_eq!(two.session().await, "ok");

    done(
        "changing the password",
        patient(|| {
            one.backend
                .account_change_password(secret(&old), secret(&new))
        })
        .await,
    );

    // This Mac stays signed in; the other one is asked to sign in again.
    assert_eq!(one.session().await, "ok");
    assert!(one.state().signed_in && !one.state().sign_in_again);
    assert_eq!(two.session().await, "session_ended");
    assert!(two.backend.sync_account().await.is_err());
    assert!(two.state().sign_in_again);

    // The old password is refused for the account and the new one opens it.
    let three = Mac::new(&run.env, "Three").await;
    let refused = three
        .backend
        .account_sign_in(email.clone(), secret(&old))
        .await;
    assert_eq!(code_of(refused), "wrong_credentials");
    assert!(three.holds_nothing());
    let step = three.sign_in(&run, &email, &new).await;
    assert_at(&step, Stage::Ready);
    assert_eq!(archives(&three).await, ["docs"]);
    let step = two.sign_in(&run, &email, &new).await;
    assert_at(&step, Stage::Ready);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running account service: see the top of this file"]
async fn recovering_with_the_words_and_a_mailed_code_sets_a_new_password_and_signs_the_others_out()
{
    let Shelf {
        run,
        email,
        password: old,
        words,
        one,
        storage: _storage,
        ..
    } = shelf("recover").await;
    let new = mac::password();

    // A Mac that lost the password opens the account with the 24 words and the code.
    let two = Mac::new(&run.env, "Two").await;
    let step = two.recover(&run, &email, &words, &new).await;
    assert_at(&step, Stage::Ready);
    assert_eq!(archives(&two).await, ["docs"]);
    same("the account's words", &two.account()["words"], &words);
    assert_eq!(two.session().await, "ok");

    // Every other Mac is signed out, the old password no longer opens the account, the new one does.
    assert_eq!(one.session().await, "session_ended");
    let three = Mac::new(&run.env, "Three").await;
    let refused = three
        .backend
        .account_sign_in(email.clone(), secret(&old))
        .await;
    assert_eq!(code_of(refused), "wrong_credentials");
    let step = three.sign_in(&run, &email, &new).await;
    assert_at(&step, Stage::Ready);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running account service: see the top of this file"]
async fn a_wrong_password_a_wrong_code_and_wrong_words_are_refused_and_change_nothing() {
    let run = start();
    let email = run.address("wrong");
    let password = password();
    let one = Mac::new(&run.env, "One").await;
    let words = one.create_account(&run, &email, &password).await;

    // A weak password is refused before anything is sent.
    let stranger = Mac::new(&run.env, "Stranger").await;
    let weak = stranger
        .backend
        .account_register(run.address("weak"), secret("short"))
        .await;
    assert_eq!(code_of(weak), "password_too_short");

    // The address or the password is wrong: the same answer for both, and no code.
    let wrong = stranger
        .backend
        .account_sign_in(email.clone(), secret("a-very-wrong-password-4821"))
        .await;
    assert_eq!(code_of(wrong), "wrong_credentials");
    let nobody = stranger
        .backend
        .account_sign_in(run.address("nobody"), secret(&password))
        .await;
    assert_eq!(code_of(nobody), "wrong_credentials");

    // The password is right and the code is wrong: nothing of the account reaches the Mac, and the right code still works.
    let since = Run::now();
    done(
        "the password",
        patient(|| {
            stranger
                .backend
                .account_sign_in(email.clone(), secret(&password))
        })
        .await,
    );
    let wrong = stranger
        .backend
        .account_submit_code("00000000".to_string())
        .await;
    assert_eq!(code_of(wrong), "invalid_code");
    assert!(stranger.holds_nothing());
    let code = run.code(&email, &since).await;
    let step = done(
        "the right code",
        patient(|| stranger.backend.account_submit_code(code.clone())).await,
    );
    assert!(matches!(step, AccountStep::Done { .. }), "{}", kind(&step));
    assert!(stranger.state().signed_in);

    // Words that are not the account's: refused, nothing changed, and this Mac is not asked for a code.
    let other = Mac::new(&run.env, "Other").await;
    let not_this = RecoveryPhrase::generate().unwrap().text().to_string();
    let refused = other
        .backend
        .account_recover(email.clone(), secret(&not_this))
        .await;
    assert_eq!(code_of(refused), "wrong_words");
    let refused = other
        .backend
        .account_recover(email.clone(), secret("one two three"))
        .await;
    assert_eq!(code_of(refused), "invalid_words");
    assert!(other.holds_nothing());
    assert_eq!(one.session().await, "ok");
    same("the account's words", &one.account()["words"], &words);
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running account service: see the top of this file"]
async fn a_service_restored_to_older_data_is_noticed_and_the_newer_copy_can_be_saved_again() {
    let run = start();
    let email = run.address("rollback");
    if run.env.db_cmd.is_none() {
        run.env.skipped("rollback", "RCKEEP_E2E_DB_CMD is not set");
        return;
    }
    let password = password();
    let one = Mac::new(&run.env, "One").await;
    one.create_account(&run, &email, &password).await;
    let mut storage = Storage::start("shelf").await;
    one.add_storage(&storage, "shelf").await;
    let two = Mac::new(&run.env, "Two").await;
    two.sign_in(&run, &email, &password).await;

    // The service's copy at revision 2 (added at 1, its words stored at 2), as a backup taken now would hold it.
    let storage_row = format!(
        "kind = 'storage' AND NOT deleted AND account_id = (SELECT id FROM accounts WHERE email = '{email}')"
    );
    let backup = run
        .sql(&format!(
            "SELECT revision || ':' || ciphertext FROM vault_items WHERE {storage_row};"
        ))
        .unwrap();
    let (revision, ciphertext) = backup.split_once(':').expect("one row came back");
    assert_eq!(revision, "2");

    // The owner changes the key on the first Mac, which is revision 3 on the service and on the second Mac.
    storage.add_key().await;
    let input = storage.input("shelf", 1);
    one.backend.test_connection(input.clone()).await.unwrap();
    one.backend.save_connection(input, false).await.unwrap();
    two.backend.set_in_front(true).await;
    two.until("revision 3 arrived", |mac| {
        mac.storages()[0]["revision"] == 3
    })
    .await;

    // The service goes back to its backup.
    run.sql(&format!(
        "UPDATE vault_items SET revision = {revision}, ciphertext = '{ciphertext}' WHERE {storage_row};"
    ))
    .unwrap();
    let _ = one.backend.sync_account().await;

    // The Mac says the service returned older data, keeps its newer copy, and offers to save it again.
    let notice = one
        .state()
        .notices
        .into_iter()
        .find(|notice| notice.kind == NoticeKind::OldData)
        .expect("the old data is noticed");
    assert!(notice.can_save_again);
    assert_eq!(one.storages()[0]["revision"], 3);
    same(
        "the saved access key",
        &one.storages()[0]["connection"]["accessKeyId"],
        &storage.keys[1].id,
    );
    assert!(
        one.emitted(ACCOUNT_EVENT)
            .iter()
            .any(|state| state["notices"][0]["kind"] == "old_data")
    );

    // Saving it again puts the Mac's copy above what the service had, and the other Mac takes it.
    done(
        "saving again",
        one.backend.account_save_again(&notice.id).await,
    );
    assert!(one.storages()[0]["revision"].as_u64().unwrap() >= 4);
    assert!(
        one.state()
            .notices
            .iter()
            .all(|notice| notice.kind != NoticeKind::OldData)
    );
    two.backend.set_in_front(true).await;
    two.until("the saved copy arrived", |mac| {
        mac.storages()[0]["revision"].as_u64().unwrap() >= 4
    })
    .await;
    assert_eq!(two.storages()[0]["hash"], one.storages()[0]["hash"]);
    same(
        "the saved access key",
        &two.storages()[0]["connection"]["accessKeyId"],
        &storage.keys[1].id,
    );
}

/// The Google flows run only against the composed service, whose stand-in answers for Google.
fn google_run() -> Option<Run> {
    let run = start();
    if run.env.google == Google::On {
        return Some(run);
    }
    run.env.skipped("google", "RCKEEP_E2E_GOOGLE is not 1");
    None
}

/// Creates an account through Continue with Google on `mac`, confirms its words, and returns them.
async fn google_account(mac: &Mac, who: &Identity) -> String {
    let step = done("Continue with Google", google::start(mac, who).await);
    let words = words_of(&step);
    // Nothing exists until the words are confirmed.
    assert!(mac.holds_nothing());
    let confirmed = done(
        "the retyped words",
        mac.backend.account_confirm_words(answers(&step)).await,
    );
    let Confirmed::Yes(next) = confirmed else {
        panic!("the retyped words were refused");
    };
    assert_at(&next, Stage::Connect);
    words
}

/// Presses Continue with Google as an owner whose account exists, and says the six words the new Mac shows.
async fn asks_to_be_approved(mac: &Mac, who: &Identity) -> Vec<String> {
    let step = done("Continue with Google", google::start(mac, who).await);
    let AccountStep::Approval {
        words,
        expires_in_seconds,
    } = step
    else {
        panic!("expected an approval step, got {}", kind(&step));
    };
    assert_eq!((words.len(), expires_in_seconds), (6, 600));
    assert!(
        mac.holds_nothing(),
        "nothing of the account may reach the new Mac yet"
    );
    words
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running account service: see the top of this file"]
async fn google_creates_an_account_and_a_second_mac_is_approved_after_two_wrong_typings() {
    let Some(run) = google_run() else { return };
    let (email, sub) = run.google_identity("approve");
    let who = Identity {
        sub,
        email: email.clone(),
    };
    let one = Mac::new(&run.env, "One").await;

    let words = google_account(&one, &who).await;
    let account = one.account();
    assert_eq!(
        (
            account["email"].as_str(),
            account["googleConnected"].as_bool()
        ),
        (Some(email.as_str()), Some(true))
    );
    same("the account's words", &account["words"], &words);
    assert!(!one.state().has_password);
    let storage = Storage::start("shelf").await;
    one.add_storage(&storage, "shelf").await;
    upload_docs(&one).await;

    // A second Mac asks; the first one shows who asks and is typed the six words.
    let two = Mac::new(&run.env, "Two").await;
    let six = asks_to_be_approved(&two, &who).await;
    let id = google::request_of(&one, "Two").await;
    assert!(!one.backend.account_approvals().await.unwrap()[0].mismatch);

    // Wrong words twice: the new Mac is not signed in, says they did not match, and the signed-in Mac sees it too.
    let wrong = ApprovalWords::generate().unwrap().text().to_string();
    let mismatch = json!({ "code": "words_mismatch" });
    for tries in 1..=2 {
        done(
            "typing the words",
            one.backend.account_approve(&id, secret(&wrong)).await,
        );
        // The signed-in Mac lists the typing as the tries-th failed one only once the new Mac has proved it did not match.
        google::shows_mismatch(&one, tries).await;
        if tries == 1 {
            google::tells(&two, mismatch.clone()).await;
        }
        assert!(two.holds_nothing());
    }
    // The new Mac says it once and goes on waiting, however many times the words are typed wrong, so its event count cannot follow the tries.
    assert_eq!(google::times(&two, &mismatch), 1);

    // The right words open the account on the new Mac, with its storage.
    done(
        "typing the right words",
        one.backend
            .account_approve(&id, secret(&six.join(" ")))
            .await,
    );
    google::tells(&two, json!({ "step": "done", "stage": "ready" })).await;
    same("the account's words", &two.account()["words"], &words);
    assert_eq!(two.account()["email"], email);
    assert_eq!(archives(&two).await, ["docs"]);
    assert_eq!(two.session().await, "ok");
    // The approving Mac is told that the new one is in, and that the answer was its own; the new Mac, that it was not.
    let told = |mac: &'static str, list: Vec<ApprovalRequest>, own: bool| {
        assert_eq!(list.len(), 1, "{mac}");
        assert_eq!(list[0].state, ApprovalState::Taken, "{mac}");
        assert_eq!(
            (list[0].failed_tries, list[0].mismatch),
            (2, false),
            "{mac}"
        );
        assert_eq!(list[0].answered_here, own, "{mac}");
    };
    told("one", one.backend.account_approvals().await.unwrap(), true);
    told("two", two.backend.account_approvals().await.unwrap(), false);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running account service: see the top of this file"]
async fn google_denied_answered_on_two_macs_at_once_and_opened_with_the_24_words() {
    let Some(run) = google_run() else { return };
    let (email, sub) = run.google_identity("answers");
    let who = Identity { sub, email };
    let one = Mac::new(&run.env, "One").await;
    let words = google_account(&one, &who).await;
    let storage = Storage::start("shelf").await;
    one.add_storage(&storage, "shelf").await;

    // A second Mac is approved, so that two Macs are signed in.
    let two = Mac::new(&run.env, "Two").await;
    let six = asks_to_be_approved(&two, &who).await;
    let id = google::request_of(&one, "Two").await;
    done(
        "approving",
        one.backend
            .account_approve(&id, secret(&six.join(" ")))
            .await,
    );
    google::tells(&two, json!({ "step": "done", "stage": "ready" })).await;

    // Denied: the new Mac says so and nothing of the account reached it; answering it later is told it is over.
    let denied = Mac::new(&run.env, "Denied").await;
    asks_to_be_approved(&denied, &who).await;
    let id = google::request_of(&one, "Denied").await;
    done("denying", one.backend.account_deny(&id).await);
    google::tells(&denied, json!({ "code": "approval_ended" })).await;
    assert!(denied.holds_nothing());
    let late = one
        .backend
        .account_approve(&id, secret(&six.join(" ")))
        .await;
    assert!(matches!(
        code_of(late),
        "approval_ended" | "already_answered"
    ));

    // Two signed-in Macs answer at once: the first counts, the other is told, and the new Mac opens once.
    let racing = Mac::new(&run.env, "Racing").await;
    let six = asks_to_be_approved(&racing, &who).await;
    let id = google::request_of(&one, "Racing").await;
    assert_eq!(google::request_of(&two, "Racing").await, id);
    let typed = six.join(" ");
    let (first, second) = tokio::join!(
        one.backend.account_approve(&id, secret(&typed)),
        two.backend.account_approve(&id, secret(&typed))
    );
    let outcomes = [first, second];
    assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 1);
    let late = outcomes
        .iter()
        .find_map(|outcome| outcome.as_ref().err())
        .unwrap();
    assert!(matches!(late.code, "already_answered" | "approval_ended"));
    google::tells(&racing, json!({ "step": "done", "stage": "ready" })).await;
    assert_eq!(racing.emitted(OAUTH_EVENT).len(), 1);

    // The 24 words open the account on a new Mac without an approval and without a mailed code.
    let last = Mac::new(&run.env, "Last").await;
    asks_to_be_approved(&last, &who).await;
    let invalid = last
        .backend
        .account_oauth_use_words(secret("one two"))
        .await;
    assert_eq!(code_of(invalid), "invalid_words");
    let other = RecoveryPhrase::generate().unwrap().text().to_string();
    let wrong = last.backend.account_oauth_use_words(secret(&other)).await;
    assert_eq!(code_of(wrong), "wrong_words");
    assert!(last.holds_nothing());
    let step = done(
        "the 24 words",
        last.backend.account_oauth_use_words(secret(&words)).await,
    );
    assert_at(&step, Stage::Ready);
    same("the account's words", &last.account()["words"], &words);
    assert_eq!(last.session().await, "ok");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running account service: see the top of this file"]
async fn google_is_connected_and_disconnected_in_settings_with_the_password() {
    let Some(run) = google_run() else { return };
    // A Gmail address, which Google vouches for: its mail still goes to the composed catcher.
    let (email, sub) = run.google_identity("settings");
    let who = Identity {
        sub,
        email: email.clone(),
    };
    let password = password();
    let one = Mac::new(&run.env, "One").await;
    one.create_account(&run, &email, &password).await;
    assert!(!one.state().google_connected);

    // The wrong password connects nothing.
    let wrong = google::connect(&one, "not the password at all", &who).await;
    assert_eq!(code_of(wrong), "wrong_credentials");
    assert!(!one.state().google_connected);

    // The right one does, and that Google account then signs in to this account: a new Mac is asked to be approved.
    let state = done(
        "connecting Google",
        google::connect(&one, &password, &who).await,
    );
    assert!(state.google_connected);
    assert_eq!(one.account()["googleConnected"], true);
    let two = Mac::new(&run.env, "Two").await;
    asks_to_be_approved(&two, &who).await;
    two.backend.account_cancel();

    // Disconnecting asks for the password too; after it Google signs nobody in to this account.
    let none = one
        .backend
        .account_oauth_disconnect(Provider::Google, secret("not the password at all"))
        .await;
    assert_eq!(code_of(none), "wrong_credentials");
    assert!(one.state().google_connected);
    let state = done(
        "disconnecting Google",
        one.backend
            .account_oauth_disconnect(Provider::Google, secret(&password))
            .await,
    );
    assert!(!state.google_connected);
    assert!(one.account().get("googleConnected").is_none());
    let three = Mac::new(&run.env, "Three").await;
    let refused = google::start(&three, &who).await;
    assert_eq!(code_of(refused), "address_has_account");
    assert!(three.holds_nothing());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a running account service: see the top of this file"]
async fn google_is_not_offered_by_a_service_that_has_no_client() {
    let run = start();
    if run.env.google != Google::NotSetUp {
        run.env
            .skipped("google-off", "RCKEEP_E2E_GOOGLE is not off");
        return;
    }
    let mac = Mac::new(&run.env, "Mac").await;
    let state = mac.backend.account_sync_now().await.unwrap();
    assert_eq!(state.google_available, Some(false));
    let none = mac.backend.account_oauth_start(Provider::Google).await;
    assert_eq!(code_of(none), "oauth_not_configured");
    assert!(
        mac.opened.lock().unwrap().is_empty(),
        "the browser must not be opened"
    );
    assert!(mac.holds_nothing());
}
