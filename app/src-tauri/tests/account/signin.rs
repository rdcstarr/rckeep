//! Creating an account, signing in on another Mac and recovering, against a service that remembers.

use std::sync::{Arc, Mutex};

use rckeep_lib::account::state::{AccountStep, Confirmed, Purpose};
use rckeep_lib::awake::Awake;
use rckeep_lib::backend::Backend;
use rckeep_lib::keys::RecoveryPhrase;
use rckeep_lib::vault::{Stage, WordAnswer};
use zeroize::Zeroizing;

use super::common::RawKeychain;
use super::fake::Fake;
use super::harness::{EMAIL, Mac, OTHER_PASSWORD, PASSWORD, answers, fresh_words, is_done};

/// Wraps a secret as the commands take it.
fn secret(text: &str) -> Zeroizing<String> {
    Zeroizing::new(text.to_string())
}

/// Creates the account of `EMAIL` on `mac` from the first press to the last, and returns the words.
pub async fn create(fake: &Fake, mac: &Mac) -> String {
    let (words, stage) = create_at(fake, mac).await;
    assert_eq!(stage, Stage::Connect);
    words
}

/// Creates the account like `create`, and says where the app goes next.
pub async fn create_at(fake: &Fake, mac: &Mac) -> (String, Stage) {
    mac.backend
        .account_register(EMAIL.into(), secret(PASSWORD))
        .await
        .unwrap();
    let words = mac
        .backend
        .account_submit_code(fake.code(EMAIL, "register"))
        .await
        .unwrap();
    let asked = answers(&words);
    let AccountStep::Words { words, .. } = &words else {
        unreachable!()
    };
    let words = words.join(" ");
    let confirmed = mac.backend.account_confirm_words(asked).await.unwrap();
    let Confirmed::Yes(AccountStep::Done { stage }) = confirmed else {
        panic!("{confirmed:?}");
    };
    (words, stage)
}

/// Signs `EMAIL` in on `mac` with the password and the mailed code.
pub async fn sign_in(fake: &Fake, mac: &Mac) -> AccountStep {
    mac.backend
        .account_sign_in(EMAIL.into(), secret(PASSWORD))
        .await
        .unwrap();
    mac.backend
        .account_submit_code(fake.code(EMAIL, "login"))
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_on_the_owners_server_never_reaches_the_hosted_one() {
    let fake = Fake::start().await;
    let reached: Arc<Mutex<Vec<String>>> = Arc::default();
    let backend = |keychain: &RawKeychain| {
        let (real, reached) = (fake.connect(), reached.clone());
        Backend::new(
            super::common::rclone(),
            keychain.secrets(),
            Arc::new(|_| {}),
            Awake::none(),
        )
        .with_account_connect(Arc::new(move |address| {
            reached.lock().unwrap().push(address.clone());
            real(address)
        }))
    };
    let creator = Mac::new(&fake, "Home Mac").await;
    create(&fake, &creator).await;

    let mut mac = Mac::new(&fake, "Other Mac").await;
    mac.backend = backend(&mac.keychain);
    mac.backend
        .account_set_server(Some(fake.base()))
        .await
        .unwrap();
    assert_eq!(mac.item()["server"], fake.base());
    sign_in(&fake, &mac).await;
    mac.backend.sync_account().await.unwrap();
    // The account names its server, and a choice for the next sign-in is not kept beside it.
    assert!(mac.item().get("server").is_none());

    // Opened again, nobody tells it the address: it is the account that remembers it.
    mac.backend.shutdown();
    mac.backend = backend(&mac.keychain);
    let before = reached.lock().unwrap().len();
    assert!(mac.state().signed_in && !mac.state().hosted_server);
    mac.backend.account_refresh().await;
    mac.backend.account_sync_now().await.unwrap();

    let reached = reached.lock().unwrap().clone();
    assert!(before > 0 && reached.len() > before);
    assert!(
        reached.iter().all(|address| *address == fake.base()),
        "{reached:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn first_launch_shows_sign_in_and_nothing_asks_for_s3_values() {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "Home Mac").await;
    let asked = fake.mock.seen().len();
    assert_eq!(mac.backend.stage().await.unwrap(), Stage::Connect);
    let state = mac.state();
    assert!(!state.signed_in && !state.sign_in_again && state.email.is_none());
    assert!(state.notices.is_empty());
    assert!(mac.holds_nothing());
    assert_eq!(fake.mock.seen().len(), asked);
    fake.mock.finish();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_code_is_asked_for_every_address_and_mailed_only_to_one_that_may_register() {
    let fake = Fake::start().await;
    fake.allow_only(&[EMAIL]);
    let mac = Mac::new(&fake, "Home Mac").await;
    let step = mac
        .backend
        .account_register("stranger@example.test".into(), secret(PASSWORD))
        .await
        .unwrap();
    assert_eq!(
        step,
        AccountStep::Code {
            email: "stranger@example.test".into(),
            server: fake.base(),
            purpose: Purpose::Register,
            can_resend: true
        }
    );
    assert!(fake.mail().is_empty());
    let step = mac
        .backend
        .account_register(EMAIL.into(), secret(PASSWORD))
        .await
        .unwrap();
    assert_eq!(
        step,
        AccountStep::Code {
            email: EMAIL.into(),
            server: fake.base(),
            purpose: Purpose::Register,
            can_resend: true
        }
    );
    assert_eq!(fake.mail().len(), 1);
    fake.mock.finish();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_or_old_code_makes_no_words_and_another_can_be_asked_for() {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "Home Mac").await;
    mac.backend
        .account_register(EMAIL.into(), secret(PASSWORD))
        .await
        .unwrap();
    let first = fake.code(EMAIL, "register");
    let wrong = mac.backend.account_submit_code("00000000".into()).await;
    assert_eq!(wrong.unwrap_err().code, "invalid_code");
    // The step is still there, so another code can be asked for and the old one no longer works.
    let again = mac.backend.account_resend_code().await.unwrap();
    assert!(matches!(again, AccountStep::Code { server, .. } if server == fake.base()));
    assert_ne!(fake.code(EMAIL, "register"), first);
    let old = mac.backend.account_submit_code(first).await;
    assert_eq!(old.unwrap_err().code, "invalid_code");
    let step = mac
        .backend
        .account_submit_code(fake.code(EMAIL, "register"))
        .await
        .unwrap();
    assert!(matches!(step, AccountStep::Words { .. }));
    assert!(mac.holds_nothing());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_address_that_already_has_an_account_gets_the_same_answer_and_no_mail() {
    let fake = Fake::start().await;
    fake.open_account(EMAIL).await;
    let before = fake.mail().len();
    let mac = Mac::new(&fake, "Home Mac").await;
    let step = mac
        .backend
        .account_register(EMAIL.into(), secret(PASSWORD))
        .await
        .unwrap();
    assert!(matches!(
        step,
        AccountStep::Code {
            purpose: Purpose::Register,
            ..
        }
    ));
    assert_eq!(fake.mail().len(), before);
    let refused = mac.backend.account_submit_code("12345678".into()).await;
    assert_eq!(refused.unwrap_err().code, "invalid_code");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_weak_password_creates_nothing_and_a_generated_passphrase_passes() {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "Home Mac").await;
    let asked = fake.mock.seen().len();
    let short = mac
        .backend
        .account_register(EMAIL.into(), secret("short"))
        .await;
    assert_eq!(short.unwrap_err().code, "password_too_short");
    let guessable = mac
        .backend
        .account_register(EMAIL.into(), secret("passwordpassword"))
        .await;
    assert_eq!(guessable.unwrap_err().code, "password_too_guessable");
    // Not a single request was made.
    assert_eq!(fake.mock.seen().len(), asked);
    assert_eq!(
        mac.backend.account_check_password("short", EMAIL),
        Some("password_too_short")
    );
    let passphrase = mac.backend.account_generate_passphrase(EMAIL).unwrap();
    assert_eq!(mac.backend.account_check_password(&passphrase, EMAIL), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_recovery_key_is_confirmed_and_the_account_opens_on_this_mac() {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "Home Mac").await;
    mac.backend
        .account_register(EMAIL.into(), secret(PASSWORD))
        .await
        .unwrap();
    let step = mac
        .backend
        .account_submit_code(fake.code(EMAIL, "register"))
        .await
        .unwrap();
    let AccountStep::Words { words } = &step else {
        panic!("{step:?}");
    };
    assert_eq!(words.len(), 24);
    // Nothing exists until the words were retyped.
    assert!(fake.account_id(EMAIL).is_none());

    let mut wrong = answers(&step);
    wrong[1].word = "zoo".into();
    let typed_wrong = wrong[1].index;
    let refused = mac.backend.account_confirm_words(wrong).await.unwrap();
    assert_eq!(refused, Confirmed::Wrong(vec![typed_wrong]));
    assert!(fake.account_id(EMAIL).is_none());
    // Fewer than three different words is not an answer, and neither is a word that is not there.
    let few: Vec<WordAnswer> = [3, 3, 4]
        .into_iter()
        .map(|index| WordAnswer {
            index,
            word: words[index].clone(),
        })
        .collect();
    assert_eq!(
        mac.backend
            .account_confirm_words(few)
            .await
            .unwrap_err()
            .code,
        "other"
    );
    let beyond: Vec<WordAnswer> = [1, 2, 99]
        .into_iter()
        .map(|index| WordAnswer {
            index,
            word: words.get(index).cloned().unwrap_or_default(),
        })
        .collect();
    assert_eq!(
        mac.backend.account_confirm_words(beyond).await.unwrap(),
        Confirmed::Wrong(vec![99])
    );
    assert!(fake.account_id(EMAIL).is_none());

    let confirmed = mac
        .backend
        .account_confirm_words(answers(&step))
        .await
        .unwrap();
    assert!(matches!(confirmed, Confirmed::Yes(ref next) if is_done(next, Stage::Connect)));
    let account = mac.account();
    assert_eq!(account["email"], EMAIL);
    assert_eq!(account["server"], fake.base());
    assert_eq!(account["words"], words.join(" "));
    assert_eq!(account["accountId"], fake.account_id(EMAIL).unwrap());
    assert!(account["token"].as_str().is_some() && account["ak"].as_str().unwrap().len() == 64);
    assert!(mac.state().signed_in && mac.state().has_password);
    // The words that were shown open the account's recovery slot.
    assert!(RecoveryPhrase::parse(account["words"].as_str().unwrap()).is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_answer_was_lost_and_pressing_again_sends_the_same_account() {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "Home Mac").await;
    mac.backend
        .account_register(EMAIL.into(), secret(PASSWORD))
        .await
        .unwrap();
    let step = mac
        .backend
        .account_submit_code(fake.code(EMAIL, "register"))
        .await
        .unwrap();
    // The request is taken and never answered, twice (the library repeats it once itself).
    fake.mock
        .arm("post-auth-register", super::mock::Reply::Drop);
    fake.mock
        .arm("post-auth-register", super::mock::Reply::Drop);
    let lost = mac.backend.account_confirm_words(answers(&step)).await;
    assert_eq!(lost.unwrap_err().code, "no_answer");
    assert!(mac.holds_nothing());

    let confirmed = mac
        .backend
        .account_confirm_words(answers(&step))
        .await
        .unwrap();
    assert!(matches!(confirmed, Confirmed::Yes(_)));
    let sent = fake.mock.seen_for("post-auth-register");
    assert_eq!(sent.len(), 3);
    assert!(
        sent.iter()
            .all(|request| request.raw_body == sent[0].raw_body)
    );
    assert_eq!(mac.account()["accountId"], fake.account_id(EMAIL).unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn leaving_the_words_loses_them_and_nothing_was_created() {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "Home Mac").await;
    mac.backend
        .account_register(EMAIL.into(), secret(PASSWORD))
        .await
        .unwrap();
    let step = mac
        .backend
        .account_submit_code(fake.code(EMAIL, "register"))
        .await
        .unwrap();
    mac.backend.account_cancel();
    let gone = mac.backend.account_confirm_words(answers(&step)).await;
    assert_eq!(gone.unwrap_err().code, "code_expired");
    assert!(fake.account_id(EMAIL).is_none() && mac.holds_nothing());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_mac_signs_in_with_the_password_and_the_code_and_a_wrong_code_gives_it_nothing() {
    let fake = Fake::start().await;
    let words = create(&fake, &Mac::new(&fake, "First Mac").await).await;
    let second = Mac::new(&fake, "Second Mac").await;
    let step = second
        .backend
        .account_sign_in(EMAIL.into(), secret(PASSWORD))
        .await
        .unwrap();
    assert!(matches!(
        step,
        AccountStep::Code {
            purpose: Purpose::Login,
            ..
        }
    ));
    let refused = second.backend.account_submit_code("00000000".into()).await;
    assert_eq!(refused.unwrap_err().code, "invalid_code");
    assert!(second.holds_nothing());
    // Another code may be asked for, and the right one then opens the account.
    let again = second.backend.account_resend_code().await.unwrap();
    assert!(matches!(again, AccountStep::Code { server, .. } if server == fake.base()));
    let step = second
        .backend
        .account_submit_code(fake.code(EMAIL, "login"))
        .await
        .unwrap();
    assert!(is_done(&step, Stage::Connect));
    assert_eq!(second.account()["email"], EMAIL);
    assert_eq!(second.account()["words"], words);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_email_or_password_is_one_answer_and_no_code_is_sent() {
    let fake = Fake::start().await;
    create(&fake, &Mac::new(&fake, "First Mac").await).await;
    let mails = fake.mail().len();
    let mac = Mac::new(&fake, "Second Mac").await;
    let wrong_password = mac
        .backend
        .account_sign_in(EMAIL.into(), secret(OTHER_PASSWORD))
        .await;
    let wrong_email = mac
        .backend
        .account_sign_in("nobody@example.test".into(), secret(PASSWORD))
        .await;
    assert_eq!(wrong_password.unwrap_err(), wrong_email.unwrap_err());
    assert_eq!(fake.mail().len(), mails);
    assert!(mac.holds_nothing());
}

#[tokio::test(flavor = "multi_thread")]
async fn recovering_with_the_words_and_the_code_sets_a_password_and_signs_the_others_out() {
    let fake = Fake::start().await;
    let first = Mac::new(&fake, "First Mac").await;
    let words = create(&fake, &first).await;
    let lost = Mac::new(&fake, "Lost Mac").await;

    // Words that are valid but not the account's, such as a storage's.
    let storage_words = fresh_words();
    let refused = lost
        .backend
        .account_recover(EMAIL.into(), secret(&storage_words))
        .await;
    assert_eq!(refused.unwrap_err().code, "wrong_words");
    let invalid = lost
        .backend
        .account_recover(EMAIL.into(), secret("not words at all"))
        .await;
    assert_eq!(invalid.unwrap_err().code, "invalid_words");
    assert!(fake.mail().iter().all(|mail| mail.purpose == "register"));

    let step = lost
        .backend
        .account_recover(EMAIL.into(), secret(&words))
        .await
        .unwrap();
    assert!(matches!(
        step,
        AccountStep::Code {
            purpose: Purpose::Recover,
            ..
        }
    ));
    let step = lost
        .backend
        .account_submit_code(fake.code(EMAIL, "recover"))
        .await
        .unwrap();
    assert_eq!(step, AccountStep::NewPassword);
    // A weak password leaves the step where it was.
    let weak = lost.backend.account_finish_recovery(secret("short")).await;
    assert_eq!(weak.unwrap_err().code, "password_too_short");
    let done = lost
        .backend
        .account_finish_recovery(secret(OTHER_PASSWORD))
        .await
        .unwrap();
    assert!(is_done(&done, Stage::Connect));
    assert_eq!(lost.account()["words"], words);
    assert_eq!(fake.sessions(EMAIL), 1);

    // The Mac that was signed in is told so the next time it asks, and keeps what it has.
    first.backend.sync_account().await.unwrap_err();
    assert!(first.state().sign_in_again);
    assert!(first.account()["token"].is_null());
    assert!(first.account()["ak"].as_str().is_some());
    // The new password opens the account.
    let again = Mac::new(&fake, "Another Mac").await;
    again
        .backend
        .account_sign_in(EMAIL.into(), secret(OTHER_PASSWORD))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn quitting_before_the_first_storage_opens_on_adding_one_and_the_bucket_is_made_with_the_accounts_words()
 {
    let fake = Fake::start().await;
    let harness = super::common::S3Harness::start(false).await;
    let mac = Mac::new(&fake, "Home Mac").await;
    let words = create(&fake, &mac).await;

    // The app is quit and opened again: the account is there, no storage is, and Log out is available.
    let again = mac.restarted(&fake, "Home Mac").await;
    assert!(again.state().signed_in);
    assert_eq!(again.backend.stage().await.unwrap(), Stage::Connect);

    // The first empty bucket is encrypted with the account's words, and no new ones are shown.
    again.add_storage(&harness, "shelf").await;
    assert_eq!(again.storages()[0]["recovery"], words);
    assert_eq!(again.backend.stage().await.unwrap(), Stage::Ready);
    // Signing in on another Mac then opens straight to it.
    let other = Mac::new(&fake, "Other Mac").await;
    let step = sign_in(&fake, &other).await;
    assert!(is_done(&step, Stage::Ready));
    assert_eq!(other.storages()[0]["recovery"], words);
}

#[tokio::test(flavor = "multi_thread")]
async fn another_recovery_code_is_for_the_same_server() {
    let fake = Fake::start().await;
    let owner = fake.open_account(EMAIL).await;
    let mac = Mac::new(&fake, "Mac").await;
    let words = Zeroizing::new(owner.words.clone());
    let step = mac
        .backend
        .account_recover(EMAIL.into(), words)
        .await
        .unwrap();
    assert_eq!(
        mac.backend.account_resend_code().await.unwrap(),
        AccountStep::Code {
            email: EMAIL.into(),
            server: fake.base(),
            purpose: Purpose::Recover,
            can_resend: true,
        }
    );
    assert!(matches!(step, AccountStep::Code { server, .. } if server == fake.base()));
}

/// A host name the service would refuse: a control character, a format character (the joiner of an emoji) and more than a hundred characters.
fn refused_host_name() -> String {
    format!(
        "Ana\u{7}'s \u{1F468}\u{200D}\u{1F4BB} {}",
        "long".repeat(40)
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_name_the_service_refuses_is_cleaned_before_it_is_sent_to_register_and_to_sign_in() {
    let fake = Fake::start().await;
    let name = refused_host_name();
    let creator = Mac::new(&fake, &name).await;
    create(&fake, &creator).await;
    let other = Mac::new(&fake, &name).await;
    sign_in(&fake, &other).await;

    // The service refuses a name over 100 characters or with a control or format character, and answers 422 to the whole request.
    let sent: Vec<String> = ["post-auth-register", "post-auth-login-verify"]
        .iter()
        .map(|stem| {
            fake.mock.seen_for(stem)[0].body["name"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    for sent in sent {
        assert!(sent.chars().count() <= 100, "{sent}");
        assert!(
            sent.starts_with("Ana's \u{1F468}\u{1F4BB} long"),
            "{sent:?}"
        );
        assert!(!sent.chars().any(|c| c.is_control() || c == '\u{200D}'));
    }
}
