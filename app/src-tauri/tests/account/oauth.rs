//! Continue with Google and Continue with GitHub: the browser part, the six words, the 24 words, creating an account and connecting one.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rckeep_lib::account::failure::AccountError;
use rckeep_lib::account::hub::OAUTH_EVENT;
use rckeep_lib::account::provider::Provider;
use rckeep_lib::account::state::{AccountStep, Confirmed, Purpose};
use rckeep_lib::keys::ApprovalWords;
use rckeep_lib::vault::Stage;
use reqwest::Url;
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use zeroize::Zeroizing;

use super::fake::{CLIENT_ID, Fake, GITHUB_CLIENT_ID, Hostile};
use super::harness::{EMAIL, Mac, OTHER_PASSWORD, PASSWORD, answers, fresh_words, is_done, quick};
use super::signin::create;

/// The identity the stand-in for Google knows the owner as.
const SUB: &str = "google-sub-1";

/// The identity the stand-in for GitHub knows the owner as.
const GITHUB_ID: &str = "4242";

/// Wraps a secret as the commands take it.
fn secret(text: &str) -> Zeroizing<String> {
    Zeroizing::new(text.to_string())
}

/// What the app asked the browser to open, once it did.
async fn opened(mac: &Mac) -> Url {
    for _ in 0..500 {
        if let Some(address) = mac.opened.lock().unwrap().last().cloned() {
            return Url::parse(&address).unwrap();
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the browser was never opened");
}

/// The value of a query member.
fn member(url: &Url, name: &str) -> String {
    url.query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
        .unwrap_or_else(|| panic!("no {name} in the address"))
}

/// Sends one raw request to the listener and returns the answer's first line.
async fn raw(port: u16, request: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut answer)).await;
    String::from_utf8_lossy(&answer)
        .lines()
        .next()
        .unwrap_or_default()
        .to_string()
}

/// Plays the browser: brings `code` back to the listener the Mac opened, as Google's redirect does, and says what the listener answered.
async fn comes_back(mac: &Mac, query: impl Fn(&str) -> String) -> String {
    let url = opened(mac).await;
    let port = Url::parse(&member(&url, "redirect_uri"))
        .unwrap()
        .port()
        .unwrap();
    raw(
        port,
        &format!(
            "GET /callback?{} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            query(&member(&url, "state"))
        ),
    )
    .await
}

/// Starts Continue with Google on `mac` and finishes the browser part with `code`.
async fn start(mac: &Mac, code: &str) -> Result<AccountStep, AccountError> {
    start_with(mac, Provider::Google, code).await
}

/// Starts Continue with `provider` on `mac` and finishes the browser part with `code`.
async fn start_with(
    mac: &Mac,
    provider: Provider,
    code: &str,
) -> Result<AccountStep, AccountError> {
    mac.opened.lock().unwrap().clear();
    let (started, _) = tokio::join!(
        mac.backend.account_oauth_start(provider),
        comes_back(mac, |state| format!("code={code}&state={state}"))
    );
    started
}

/// Connects `provider` in Settings on `mac` with `password`, finishing the browser part with `code`.
async fn connect_with(
    mac: &Mac,
    provider: Provider,
    password: &str,
    code: &str,
) -> Result<rckeep_lib::account::state::AccountState, AccountError> {
    mac.opened.lock().unwrap().clear();
    let (connected, _) = tokio::join!(
        mac.backend
            .account_oauth_connect(provider, secret(password)),
        comes_back(mac, |state| format!("code={code}&state={state}"))
    );
    connected
}

/// An account whose owner connected GitHub, and a Mac that holds it.
async fn github_owner(fake: &Fake) -> (super::harness::Owner, Mac) {
    let owner = fake.open_account(EMAIL).await;
    fake.connect_github(EMAIL, GITHUB_ID);
    let signed_in = Mac::new(fake, "Signed In").await;
    signed_in.sign_in_as(fake, &owner);
    (owner, signed_in)
}

/// An account whose owner connected Google, and a Mac that holds it.
async fn connected_owner(fake: &Fake) -> (super::harness::Owner, Mac) {
    let owner = fake.open_account(EMAIL).await;
    fake.connect_google(EMAIL, SUB);
    let signed_in = Mac::new(fake, "Signed In").await;
    signed_in.sign_in_as(fake, &owner);
    (owner, signed_in)
}

/// Waits for what a wait that went on by itself said.
async fn told(mac: &Mac, count: usize) -> serde_json::Value {
    mac.until("the wait said something", |mac| {
        mac.emitted(OAUTH_EVENT).len() >= count
    })
    .await;
    mac.emitted(OAUTH_EVENT)[count - 1].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn back_from_the_browser_six_words_are_shown_and_the_browser_was_asked_the_way_google_needs()
{
    let fake = Fake::start().await;
    let (_, _) = connected_owner(&fake).await;
    fake.google_identity("code-1", SUB, EMAIL, true);
    let new = Mac::new(&fake, "New Mac").await;

    let step = start(&new, "code-1").await.unwrap();

    let AccountStep::Approval {
        words,
        expires_in_seconds,
    } = step
    else {
        panic!("{step:?}");
    };
    assert_eq!(words.len(), 6);
    assert_eq!(expires_in_seconds, 600);
    // The address the browser opened: Google's consent page, the service's client, PKCE with S256, a state and a nonce.
    let url = opened(&new).await;
    assert_eq!(url.host_str(), Some("accounts.google.com"));
    assert_eq!(url.scheme(), "https");
    assert_eq!(member(&url, "client_id"), CLIENT_ID);
    assert_eq!(member(&url, "response_type"), "code");
    assert_eq!(member(&url, "scope"), "openid email");
    assert_eq!(member(&url, "code_challenge_method"), "S256");
    assert!(member(&url, "state").len() >= 43 && member(&url, "nonce").len() >= 43);
    let redirect = Url::parse(&member(&url, "redirect_uri")).unwrap();
    assert_eq!(redirect.host_str(), Some("127.0.0.1"));
    assert_eq!(redirect.path(), "/callback");
    // The service redeemed the code with the verifier that the challenge was made from, for the very redirect the browser was given.
    let sent = &fake.mock.seen_for("post-auth-google")[0].body;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(sent["verifier"].as_str().unwrap()));
    assert_eq!(member(&url, "code_challenge"), challenge);
    assert_eq!(sent["redirect"], member(&url, "redirect_uri"));
    // What Google was asked with names this server: the service makes the same nonce from what it is sent, and another server another one.
    let seed = sent["nonce"].as_str().unwrap();
    assert!(seed.len() >= 43);
    assert_eq!(
        member(&url, "nonce"),
        rckeep_lib::keys::google_nonce(&fake.base(), seed)
    );
    assert_eq!(sent["name"], "New Mac");
    assert!(sent["verifier"].as_str().unwrap().len() >= 43);
    // Nothing of the account is on this Mac.
    assert!(new.holds_nothing());
}

#[tokio::test(flavor = "multi_thread")]
async fn something_else_calling_the_listener_is_answered_and_ignored_and_the_sign_in_goes_on() {
    let fake = Fake::start().await;
    connected_owner(&fake).await;
    fake.google_identity("code-1", SUB, EMAIL, true);
    let new = Mac::new(&fake, "New Mac").await;
    let waiting = tokio::spawn({
        let backend = new.backend.clone();
        async move { backend.account_oauth_start(Provider::Google).await }
    });
    let url = opened(&new).await;
    let state = member(&url, "state");
    let port = Url::parse(&member(&url, "redirect_uri"))
        .unwrap()
        .port()
        .unwrap();

    // Every one of these is answered, and none of them ends the wait or says anything that counts.
    for request in [
        "GET / HTTP/1.1\r\n\r\n".to_string(),
        "GET /callback HTTP/1.1\r\n\r\n".to_string(),
        "GET /callback?code=evil&state=wrong HTTP/1.1\r\n\r\n".to_string(),
        format!("GET /elsewhere?code=evil&state={state} HTTP/1.1\r\n\r\n"),
        format!("POST /callback?code=evil&state={state} HTTP/1.1\r\n\r\n"),
        format!("HEAD /callback?code=evil&state={state} HTTP/1.1\r\n\r\n"),
        "garbage that is not http at all\r\n\r\n".to_string(),
    ] {
        let line = raw(port, &request).await;
        assert!(
            line.starts_with("HTTP/1.1 404"),
            "{request:?} was answered {line:?}"
        );
    }
    // A connection that never finishes its request does not hold the listener up.
    let _idle = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    assert!(!waiting.is_finished());
    assert_eq!(fake.taken("post-auth-google"), 0);

    // The real callback is what ends it, and the page it is left on says one can go back to the app.
    let line = raw(
        port,
        &format!("GET /callback?code=code-1&state={state} HTTP/1.1\r\n\r\n"),
    )
    .await;
    assert!(line.starts_with("HTTP/1.1 200"));
    let step = waiting.await.unwrap().unwrap();
    assert!(matches!(step, AccountStep::Approval { .. }));
    // The listener is gone afterwards.
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn the_listener_answers_only_on_the_loopback_address() {
    let fake = Fake::start().await;
    connected_owner(&fake).await;
    let new = Mac::new(&fake, "New Mac").await;
    let waiting = tokio::spawn({
        let backend = new.backend.clone();
        async move { backend.account_oauth_start(Provider::Google).await }
    });
    let url = opened(&new).await;
    let port = Url::parse(&member(&url, "redirect_uri"))
        .unwrap()
        .port()
        .unwrap();
    let table = std::fs::read_to_string("/proc/net/tcp").unwrap();
    let listening: Vec<&str> = table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let mut columns = line.split_whitespace();
            let local = columns.nth(1)?;
            let state = columns.nth(1)?;
            (state == "0A" && local.ends_with(&format!(":{port:04X}"))).then_some(local)
        })
        .collect();
    assert_eq!(listening, [format!("0100007F:{port:04X}")]);
    new.backend.account_cancel();
    assert_eq!(waiting.await.unwrap().unwrap_err().code, "oauth_cancelled");
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_refusing_or_waiting_too_long_leaves_sign_in_as_it_was() {
    let fake = Fake::start().await;
    connected_owner(&fake).await;

    // Refused on Google's page.
    let refused = Mac::new(&fake, "New Mac").await;
    let (result, line) = tokio::join!(
        refused.backend.account_oauth_start(Provider::Google),
        comes_back(&refused, |state| format!(
            "error=access_denied&state={state}"
        ))
    );
    assert!(line.starts_with("HTTP/1.1 200"));
    assert_eq!(result.unwrap_err().code, "oauth_cancelled");
    assert!(refused.holds_nothing());

    // Five minutes, shortened: nobody comes back.
    let mut timing = quick();
    timing.browser_wait = Duration::from_millis(300);
    let slow = Mac::over_timed(&fake, "Slow Mac", Default::default(), timing).await;
    assert_eq!(
        slow.backend
            .account_oauth_start(Provider::Google)
            .await
            .unwrap_err()
            .code,
        "oauth_cancelled"
    );
    let port = Url::parse(&member(&opened(&slow).await, "redirect_uri"))
        .unwrap()
        .port()
        .unwrap();
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());

    // Leaving Sign in while the browser is open.
    let left = Mac::new(&fake, "Leaving Mac").await;
    let waiting = tokio::spawn({
        let backend = left.backend.clone();
        async move { backend.account_oauth_start(Provider::Google).await }
    });
    opened(&left).await;
    left.backend.account_cancel();
    assert_eq!(waiting.await.unwrap().unwrap_err().code, "oauth_cancelled");
    assert_eq!(fake.taken("post-auth-google"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_one_google_attempt_at_a_time_and_the_older_one_is_over() {
    let fake = Fake::start().await;
    connected_owner(&fake).await;
    fake.google_identity("code-1", SUB, EMAIL, true);
    let mac = Mac::new(&fake, "New Mac").await;
    let first = tokio::spawn({
        let backend = mac.backend.clone();
        async move { backend.account_oauth_start(Provider::Google).await }
    });
    let first_url = opened(&mac).await;
    let first_port = Url::parse(&member(&first_url, "redirect_uri"))
        .unwrap()
        .port()
        .unwrap();
    mac.opened.lock().unwrap().clear();

    let second = start(&mac, "code-1").await.unwrap();
    assert!(matches!(second, AccountStep::Approval { .. }));
    assert_eq!(first.await.unwrap().unwrap_err().code, "oauth_cancelled");
    assert!(TcpStream::connect(("127.0.0.1", first_port)).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn google_that_the_service_does_not_have_is_not_offered_and_an_address_with_an_account_is_sent_to_the_password()
 {
    let fake = Fake::start().await;
    fake.open_account(EMAIL).await;
    fake.google_identity("code-1", SUB, EMAIL, true);
    let mac = Mac::new(&fake, "New Mac").await;
    // The service has a client, and the owner's Google account is not connected to the account that has the address.
    assert_eq!(mac.state().google_available, Some(true));
    let refused = start(&mac, "code-1").await;
    assert_eq!(refused.unwrap_err().code, "address_has_account");
    assert!(mac.holds_nothing());

    fake.without_google();
    let state = mac.backend.account_sync_now().await.unwrap();
    assert_eq!(state.google_available, Some(false));
    let none = mac.backend.account_oauth_start(Provider::Google).await;
    assert_eq!(none.unwrap_err().code, "oauth_not_configured");
    assert!(
        mac.opened.lock().unwrap().len() == 1,
        "the browser was not opened a second time"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn typing_the_six_words_on_a_signed_in_mac_opens_the_account_on_the_new_one() {
    let fake = Fake::start().await;
    let (owner, approver) = connected_owner(&fake).await;
    fake.google_identity("code-1", SUB, EMAIL, true);
    let new = Mac::new(&fake, "New Mac").await;
    let AccountStep::Approval { words, .. } = start(&new, "code-1").await.unwrap() else {
        panic!("not an approval");
    };

    // The signed-in Mac shows who asks, and answers with the words typed there.
    let waiting = approver.backend.account_approvals().await.unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].name, "New Mac");
    assert!(!waiting[0].mismatch);
    approver
        .backend
        .account_approve(&waiting[0].id, secret(&words.join(" ")))
        .await
        .unwrap();

    let said = told(&new, 1).await;
    assert_eq!(said, json!({ "step": "done", "stage": "connect" }));
    let account = new.account();
    assert_eq!(account["accountId"], owner.account_id.to_string());
    assert_eq!(account["words"], owner.words);
    assert_eq!(account["googleConnected"], true);
    assert!(account["token"].is_string());
    // The address comes with the first listing of the account, which a sign-in ends with.
    assert_eq!(account["email"], EMAIL);
    let state = new.state();
    assert!(state.signed_in && state.email.as_deref() == Some(EMAIL) && state.google_connected);
    // The service saw neither the words nor the account key, and the request is over.
    let listed = approver.backend.account_approvals().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        listed[0].state,
        rckeep_lib::account::wire::ApprovalState::Taken
    );
    for request in fake.mock.seen() {
        let body = String::from_utf8_lossy(&request.raw_body);
        assert!(!body.contains(&words.join(" ")));
        assert!(!body.contains(&owner.words));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn words_that_do_not_match_are_said_on_both_macs_and_can_be_typed_again() {
    let fake = Fake::start().await;
    let (_, approver) = connected_owner(&fake).await;
    fake.google_identity("code-1", SUB, EMAIL, true);
    let new = Mac::new(&fake, "New Mac").await;
    let AccountStep::Approval { words, .. } = start(&new, "code-1").await.unwrap() else {
        panic!("not an approval");
    };
    let id = approver.backend.account_approvals().await.unwrap()[0]
        .id
        .clone();

    let wrong = ApprovalWords::generate().unwrap().text().to_string();
    approver
        .backend
        .account_approve(&id, secret(&wrong))
        .await
        .unwrap();
    // The new Mac says so, is not signed in, and the other Mac sees the mismatch.
    let said = told(&new, 1).await;
    assert_eq!(said, json!({ "code": "words_mismatch" }));
    assert!(new.holds_nothing());
    approver.until("the mismatch is shown", |_| true).await;
    let again = approver.backend.account_approvals().await.unwrap();
    assert!(again[0].mismatch);

    // Typed again, rightly.
    approver
        .backend
        .account_approve(&id, secret(&words.join(" ")))
        .await
        .unwrap();
    assert_eq!(
        told(&new, 2).await,
        json!({ "step": "done", "stage": "connect" })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn five_wrong_answers_end_the_request_on_both_macs() {
    let fake = Fake::start().await;
    let (_, approver) = connected_owner(&fake).await;
    fake.google_identity("code-1", SUB, EMAIL, true);
    let new = Mac::new(&fake, "New Mac").await;
    start(&new, "code-1").await.unwrap();
    let id = approver.backend.account_approvals().await.unwrap()[0]
        .id
        .clone();
    let wrong = ApprovalWords::generate().unwrap().text().to_string();
    for round in 1..=5 {
        approver
            .backend
            .account_approve(&id, secret(&wrong))
            .await
            .unwrap();
        if round < 5 {
            // The new Mac proves what was typed, and the request waits again with the mismatch shown.
            for _ in 0..500 {
                let waiting = approver.backend.account_approvals().await.unwrap();
                if waiting.first().is_some_and(|request| request.mismatch)
                    && fake.taken("post-auth-google-result") > round
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }
    new.until("the request ended", |mac| {
        mac.emitted(OAUTH_EVENT).last() == Some(&json!({ "code": "approval_ended" }))
    })
    .await;
    assert!(new.holds_nothing());
    // The request that ended on its fifth wrong proof is still listed until it expires, with all five tries failed, so this Mac can say so.
    let listed = approver.backend.account_approvals().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].mismatch);
    assert_eq!(listed[0].failed_tries, 5);
    // Nobody is late for a request that failed its five tries, and it is not "answered elsewhere" either.
    assert_eq!(
        approver
            .backend
            .account_deny(&listed[0].id)
            .await
            .unwrap_err()
            .code,
        "approval_ended"
    );
    assert_eq!(
        new.backend
            .account_oauth_use_words(secret(&fresh_words()))
            .await
            .unwrap_err()
            .code,
        "approval_ended"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn denying_it_tells_the_new_mac_and_nothing_of_the_account_reached_it() {
    let fake = Fake::start().await;
    let (_, approver) = connected_owner(&fake).await;
    fake.google_identity("code-1", SUB, EMAIL, true);
    let new = Mac::new(&fake, "New Mac").await;
    start(&new, "code-1").await.unwrap();
    let id = approver.backend.account_approvals().await.unwrap()[0]
        .id
        .clone();

    approver.backend.account_deny(&id).await.unwrap();

    assert_eq!(told(&new, 1).await, json!({ "code": "approval_ended" }));
    assert!(new.holds_nothing());
    // Answering what was denied is told it came too late.
    let late = approver
        .backend
        .account_approve(&id, secret("abandon ability able about above absent"))
        .await;
    assert!(matches!(
        late.unwrap_err().code,
        "approval_ended" | "already_answered"
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn ten_minutes_without_an_answer_end_the_request_on_both_macs() {
    let fake = Fake::start().await;
    let (_, approver) = connected_owner(&fake).await;
    fake.google_identity("code-1", SUB, EMAIL, true);
    let new = Mac::new(&fake, "New Mac").await;
    start(&new, "code-1").await.unwrap();
    assert_eq!(approver.backend.account_approvals().await.unwrap().len(), 1);

    fake.expire_approvals();

    assert_eq!(told(&new, 1).await, json!({ "code": "approval_ended" }));
    assert!(
        approver
            .backend
            .account_approvals()
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_answered_on_another_mac_first_says_so_here_and_changes_nothing() {
    let fake = Fake::start().await;
    let (owner, first) = connected_owner(&fake).await;
    let second = Mac::new(&fake, "Second Signed In").await;
    second.sign_in_as(&fake, &owner);
    fake.google_identity("code-1", SUB, EMAIL, true);
    let new = Mac::new(&fake, "New Mac").await;
    let AccountStep::Approval { words, .. } = start(&new, "code-1").await.unwrap() else {
        panic!("not an approval");
    };
    let id = first.backend.account_approvals().await.unwrap()[0]
        .id
        .clone();
    assert_eq!(second.backend.account_approvals().await.unwrap().len(), 1);

    let typed = words.join(" ");
    let (one, two) = tokio::join!(
        first.backend.account_approve(&id, secret(&typed)),
        second.backend.account_approve(&id, secret(&typed))
    );
    // Whichever came first counts; the other is told so, and the new Mac was opened exactly once.
    let outcomes = [one, two];
    assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 1);
    let late = outcomes
        .iter()
        .find_map(|outcome| outcome.as_ref().err())
        .unwrap();
    assert!(matches!(late.code, "already_answered" | "approval_ended"));
    assert_eq!(
        told(&new, 1).await,
        json!({ "step": "done", "stage": "connect" })
    );
    assert_eq!(new.emitted(OAUTH_EVENT).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_24_words_open_the_account_without_waiting_for_an_approval() {
    let fake = Fake::start().await;
    let (owner, approver) = connected_owner(&fake).await;
    fake.google_identity("code-1", SUB, EMAIL, true);
    let new = Mac::new(&fake, "New Mac").await;
    start(&new, "code-1").await.unwrap();

    let invalid = new.backend.account_oauth_use_words(secret("one two")).await;
    assert_eq!(invalid.unwrap_err().code, "invalid_words");
    let other = fresh_words();
    let wrong = new.backend.account_oauth_use_words(secret(&other)).await;
    assert_eq!(wrong.unwrap_err().code, "wrong_words");
    assert!(new.holds_nothing());

    let step = new
        .backend
        .account_oauth_use_words(secret(&owner.words))
        .await
        .unwrap();
    assert!(is_done(&step, Stage::Connect));
    assert_eq!(new.account()["words"], owner.words);
    assert_eq!(new.account()["googleConnected"], true);
    assert_eq!(new.account()["email"], EMAIL);
    // No mailed code was needed, and the wait is over on the other Mac as well.
    assert!(fake.mail().iter().all(|mail| mail.purpose == "register"));
    assert!(new.emitted(OAUTH_EVENT).is_empty());
    let _ = approver;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_google_account_creates_an_account_with_words_that_are_shown_and_confirmed() {
    let fake = Fake::start().await;
    fake.google_identity("code-1", "new-sub", "new@gmail.example", true);
    let mac = Mac::new(&fake, "New Mac").await;

    let step = start(&mac, "code-1").await.unwrap();

    let AccountStep::Words { .. } = &step else {
        panic!("{step:?}");
    };
    assert!(fake.account_id("new@gmail.example").is_none());
    let refused = mac.backend.account_confirm_words(vec![]).await;
    assert_eq!(refused.unwrap_err().code, "other");
    let confirmed = mac
        .backend
        .account_confirm_words(answers(&step))
        .await
        .unwrap();
    assert!(matches!(confirmed, Confirmed::Yes(ref next) if is_done(next, Stage::Connect)));
    assert_eq!(mac.account()["email"], "new@gmail.example");
    assert_eq!(mac.account()["googleConnected"], true);
    assert_eq!(mac.account()["hasPassword"], serde_json::Value::Null);
    // The account has no password: the service answers as for an unknown address and a sign-in is refused like a wrong password.
    let again = Mac::new(&fake, "Again").await;
    let sign_in = again
        .backend
        .account_sign_in("new@gmail.example".into(), secret(PASSWORD))
        .await;
    assert_eq!(sign_in.unwrap_err().code, "wrong_credentials");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_address_google_does_not_vouch_for_is_asked_for_a_mailed_code_before_any_words() {
    let fake = Fake::start().await;
    fake.google_identity("code-1", "new-sub", "new@own-domain.example", false);
    let mac = Mac::new(&fake, "New Mac").await;

    let step = start(&mac, "code-1").await.unwrap();

    assert_eq!(
        step,
        AccountStep::Code {
            email: "new@own-domain.example".into(),
            server: fake.base(),
            purpose: Purpose::Register,
            can_resend: false
        }
    );
    // The code is asked for before any words are made.
    let wrong = mac.backend.account_submit_code("00000000".into()).await;
    assert_eq!(wrong.unwrap_err().code, "invalid_code");
    // Another code cannot be sent for this sign-up, and asking leaves the flow and the code that was mailed as they were.
    let mails = fake.mail().len();
    assert_eq!(
        mac.backend.account_resend_code().await.unwrap_err().code,
        "other"
    );
    assert_eq!(fake.mail().len(), mails);
    let words = mac
        .backend
        .account_submit_code(fake.code("new@own-domain.example", "register"))
        .await
        .unwrap();
    assert!(matches!(words, AccountStep::Words { .. }));
    mac.backend.account_cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn sign_up_that_is_not_open_for_the_google_address_creates_nothing() {
    let fake = Fake::start().await;
    fake.allow_only(&["somebody-else@example.test"]);
    fake.google_identity("code-1", "new-sub", "new@gmail.example", true);
    let mac = Mac::new(&fake, "New Mac").await;
    let refused = start(&mac, "code-1").await;
    assert_eq!(refused.unwrap_err().code, "registration_closed");
    assert!(fake.account_id("new@gmail.example").is_none() && mac.holds_nothing());
}

#[tokio::test(flavor = "multi_thread")]
async fn google_is_connected_in_settings_with_the_current_password_and_disconnected_the_same_way() {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "Mac").await;
    create(&fake, &mac).await;
    fake.google_identity("code-1", SUB, EMAIL, true);

    mac.opened.lock().unwrap().clear();
    let (wrong, _) = tokio::join!(
        mac.backend
            .account_oauth_connect(Provider::Google, secret("not the password at all")),
        comes_back(&mac, |state| format!("code=code-1&state={state}"))
    );
    assert_eq!(wrong.unwrap_err().code, "wrong_credentials");
    mac.opened.lock().unwrap().clear();
    let (connected, _) = tokio::join!(
        mac.backend
            .account_oauth_connect(Provider::Google, secret(PASSWORD)),
        comes_back(&mac, |state| format!("code=code-1&state={state}"))
    );
    assert!(connected.unwrap().google_connected);
    assert_eq!(mac.account()["googleConnected"], true);

    let none = mac
        .backend
        .account_oauth_disconnect(Provider::Google, secret("not the password at all"))
        .await;
    assert_eq!(none.unwrap_err().code, "wrong_credentials");
    let state = mac
        .backend
        .account_oauth_disconnect(Provider::Google, secret(PASSWORD))
        .await
        .unwrap();
    assert!(!state.google_connected);
    assert!(mac.account().get("googleConnected").is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_google_account_that_belongs_to_another_account_is_refused_and_nothing_changes() {
    let fake = Fake::start().await;
    fake.open_account("someone@example.test").await;
    fake.connect_google("someone@example.test", SUB);
    let mac = Mac::new(&fake, "Mac").await;
    create(&fake, &mac).await;
    fake.google_identity("code-1", SUB, EMAIL, true);
    mac.opened.lock().unwrap().clear();
    mac.opened.lock().unwrap().clear();
    let (connected, _) = tokio::join!(
        mac.backend
            .account_oauth_connect(Provider::Google, secret(PASSWORD)),
        comes_back(&mac, |state| format!("code=code-1&state={state}"))
    );
    assert_eq!(connected.unwrap_err().code, "oauth_in_use");
    assert!(mac.account().get("googleConnected").is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_without_a_password_asks_to_set_one_before_google_can_be_disconnected() {
    let fake = Fake::start().await;
    let (owner, mac) = connected_owner(&fake).await;
    // The Mac signed in some other way and was never told there is a password.
    assert!(!mac.state().has_password);
    for result in [
        mac.backend
            .account_oauth_disconnect(Provider::Google, secret(PASSWORD))
            .await,
        mac.backend
            .account_oauth_connect(Provider::Google, secret(PASSWORD))
            .await,
        mac.backend
            .account_change_password(secret(PASSWORD), secret("another-long-passphrase-7731"))
            .await,
    ] {
        assert_eq!(result.unwrap_err().code, "password_needed");
    }
    assert_eq!(fake.taken("delete-account-google"), 0);

    // Setting a password is the Forgot password flow, with the 24 words and the mailed code.
    mac.backend
        .account_recover(EMAIL.into(), secret(&owner.words))
        .await
        .unwrap();
    mac.backend
        .account_submit_code(fake.code(EMAIL, "recover"))
        .await
        .unwrap();
    let done = mac
        .backend
        .account_finish_recovery(secret(PASSWORD))
        .await
        .unwrap();
    assert!(is_done(&done, Stage::Connect));
    assert!(mac.state().has_password && mac.state().email.as_deref() == Some(EMAIL));
    let other = Mac::new(&fake, "Other").await;
    other
        .backend
        .account_sign_in(EMAIL.into(), secret(PASSWORD))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn forgetting_a_password_ends_the_google_connection_a_mac_that_held_the_account_knew_of() {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "Mac").await;
    let words = create(&fake, &mac).await;
    fake.connect_google(EMAIL, SUB);
    mac.backend.sync_account().await.unwrap();
    assert!(mac.state().google_connected && mac.state().has_password);

    mac.backend
        .account_recover(EMAIL.into(), secret(&words))
        .await
        .unwrap();
    mac.backend
        .account_submit_code(fake.code(EMAIL, "recover"))
        .await
        .unwrap();
    // The sync that follows is lost, so what the Mac says is what it wrote when the new password was set.
    fake.mock.arm("get-vault", super::mock::Reply::Drop);
    mac.backend
        .account_finish_recovery(secret(OTHER_PASSWORD))
        .await
        .unwrap();

    assert!(!mac.state().google_connected);
    assert!(mac.account().get("googleConnected").is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn setting_a_first_password_keeps_the_google_connection_the_mac_knew_of() {
    let fake = Fake::start().await;
    let (owner, mac) = connected_owner(&fake).await;
    mac.backend.sync_account().await.unwrap();
    assert!(mac.state().google_connected && !mac.state().has_password);

    mac.backend
        .account_recover(EMAIL.into(), secret(&owner.words))
        .await
        .unwrap();
    mac.backend
        .account_submit_code(fake.code(EMAIL, "recover"))
        .await
        .unwrap();
    fake.mock.arm("get-vault", super::mock::Reply::Drop);
    mac.backend
        .account_finish_recovery(secret(PASSWORD))
        .await
        .unwrap();

    assert!(mac.state().has_password && mac.state().google_connected);
    assert_eq!(mac.account()["googleConnected"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_without_a_password_whose_session_ended_signs_in_again_with_the_words_or_with_google()
 {
    let fake = Fake::start().await;
    let (owner, first) = connected_owner(&fake).await;
    let second = Mac::new(&fake, "Second").await;
    second.sign_in_as(&fake, &owner);
    fake.end_every_session();
    for mac in [&first, &second] {
        mac.backend.sync_account().await.unwrap_err();
        assert!(mac.state().sign_in_again && !mac.state().has_password);
    }

    // Forgot password with the 24 words sets a password and brings the session back.
    first
        .backend
        .account_recover(EMAIL.into(), secret(&owner.words))
        .await
        .unwrap();
    first
        .backend
        .account_submit_code(fake.code(EMAIL, "recover"))
        .await
        .unwrap();
    let done = first
        .backend
        .account_finish_recovery(secret(PASSWORD))
        .await
        .unwrap();
    assert!(is_done(&done, Stage::Connect));
    assert!(!first.state().sign_in_again && first.state().has_password);
    assert_eq!(first.account()["accountId"], owner.account_id.to_string());

    // The other Mac uses Google and the 24 words, and is the same account again.
    fake.google_identity("code-2", SUB, EMAIL, true);
    start(&second, "code-2").await.unwrap();
    let done = second
        .backend
        .account_oauth_use_words(secret(&owner.words))
        .await
        .unwrap();
    assert!(is_done(&done, Stage::Connect));
    assert!(!second.state().sign_in_again);
    assert_eq!(second.account()["accountId"], owner.account_id.to_string());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_is_used_up_is_said_to_be_over_and_the_24_words_say_it_too() {
    let fake = Fake::start().await;
    let (owner, _approver) = connected_owner(&fake).await;
    fake.google_identity("code-1", SUB, EMAIL, true);
    let new = Mac::new(&fake, "New Mac").await;
    start(&new, "code-1").await.unwrap();

    // The service no longer knows the challenge as one that waits.
    fake.use_up_approvals();

    assert_eq!(told(&new, 1).await, json!({ "code": "approval_ended" }));
    let words = new
        .backend
        .account_oauth_use_words(secret(&owner.words))
        .await;
    assert_eq!(words.unwrap_err().code, "approval_ended");
    assert!(new.holds_nothing());
    // Said once.
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(new.emitted(OAUTH_EVENT).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn words_the_service_took_without_an_answer_end_the_flow_and_are_not_said_to_be_gone() {
    let fake = Fake::start().await;
    let (owner, approver) = connected_owner(&fake).await;
    fake.google_identity("code-1", SUB, EMAIL, true);
    let new = Mac::new(&fake, "New Mac").await;
    start(&new, "code-1").await.unwrap();
    let sessions = fake.sessions(EMAIL);
    fake.lose_the_answer_of("post-auth-google-recover");

    let lost = new
        .backend
        .account_oauth_use_words(secret(&owner.words))
        .await;

    // The service opened a session this Mac never heard of: it is listed there, and nothing says the request is gone.
    assert_eq!(lost.unwrap_err().code, "no_answer");
    assert_eq!(fake.sessions(EMAIL), sessions + 1);
    assert!(new.holds_nothing());
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(new.emitted(OAUTH_EVENT).is_empty());
    // The flow is over, so the next try starts again from the browser.
    let again = new
        .backend
        .account_oauth_use_words(secret(&owner.words))
        .await;
    assert_eq!(again.unwrap_err().code, "code_expired");
    let _ = approver;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_browser_that_opens_nothing_ends_the_google_flow_at_once_and_the_port_is_closed() {
    let fake = Fake::start().await;
    connected_owner(&fake).await;
    let mac = Mac::without_a_browser(&fake, "No Browser Mac").await;

    let started = std::time::Instant::now();
    let result = mac.backend.account_oauth_start(Provider::Google).await;

    assert_eq!(result.unwrap_err().code, "oauth_failed");
    assert!(started.elapsed() < Duration::from_secs(2));
    let port = Url::parse(&member(&opened(&mac).await, "redirect_uri"))
        .unwrap()
        .port()
        .unwrap();
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    assert_eq!(fake.taken("post-auth-google"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_that_is_not_about_the_words_is_said_as_it_is_even_when_the_request_ended_meanwhile()
 {
    let fake = Fake::start().await;
    let (owner, _approver) = connected_owner(&fake).await;
    fake.google_identity("code-1", SUB, EMAIL, true);
    let new = Mac::new(&fake, "New Mac").await;
    start(&new, "code-1").await.unwrap();
    // The words are refused for too many attempts, while the answer is held on its way.
    fake.set_hostile(Some(Hostile::Status(429)));
    let gate = fake.gate("post-auth-google-recover");
    let trying = tokio::spawn({
        let backend = new.backend.clone();
        let words = secret(&owner.words);
        async move { backend.account_oauth_use_words(words).await }
    });
    gate.reached().await;
    fake.set_hostile(None);
    // The service stops knowing the request, and the poll finds it so before the refusal arrives.
    fake.use_up_approvals();
    tokio::time::sleep(Duration::from_millis(200)).await;
    gate.open();

    let refused = trying.await.unwrap();

    assert_eq!(refused.unwrap_err().code, "too_many_attempts");
}

#[tokio::test(flavor = "multi_thread")]
async fn leaving_while_the_service_is_asked_opens_no_browser_for_google_in_settings_or_at_sign_in()
{
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "Mac").await;
    create(&fake, &mac).await;
    mac.opened.lock().unwrap().clear();

    // Connecting in Settings: the owner leaves while the service says whether it has Google.
    let gate = fake.gate("get-auth-google");
    let connecting = tokio::spawn({
        let backend = mac.backend.clone();
        async move {
            backend
                .account_oauth_connect(Provider::Google, secret(PASSWORD))
                .await
        }
    });
    gate.reached().await;
    mac.backend.account_cancel();
    gate.open();
    assert_eq!(
        connecting.await.unwrap().unwrap_err().code,
        "oauth_cancelled"
    );
    assert!(mac.opened.lock().unwrap().is_empty());
    assert_eq!(fake.taken("put-account-google"), 0);

    // Signing in: the same, before any account is held.
    let new = Mac::new(&fake, "New Mac").await;
    let gate = fake.gate("get-auth-google");
    let starting = tokio::spawn({
        let backend = new.backend.clone();
        async move { backend.account_oauth_start(Provider::Google).await }
    });
    gate.reached().await;
    new.backend.account_cancel();
    gate.open();
    assert_eq!(starting.await.unwrap().unwrap_err().code, "oauth_cancelled");
    assert!(new.opened.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn leaving_while_the_password_is_stretched_sends_nothing_to_connect_google() {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "Mac").await;
    create(&fake, &mac).await;
    fake.google_identity("code-1", SUB, EMAIL, true);
    mac.opened.lock().unwrap().clear();
    // The service is asked for the password's parameters after the browser came back, and the owner leaves then.
    let gate = fake.gate("post-auth-params");
    let (connected, _) = tokio::join!(
        mac.backend
            .account_oauth_connect(Provider::Google, secret(PASSWORD)),
        async {
            mac.browser_returns("code-1").await;
            gate.reached().await;
            mac.backend.account_cancel();
            gate.open();
        }
    );
    assert_eq!(connected.unwrap_err().code, "oauth_cancelled");
    assert_eq!(fake.taken("put-account-google"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_24_word_attempt_costs_a_try_and_is_not_the_six_words_not_matching() {
    let fake = Fake::start().await;
    let (owner, approver) = connected_owner(&fake).await;
    fake.google_identity("code-1", SUB, EMAIL, true);
    let new = Mac::new(&fake, "New Mac").await;
    let AccountStep::Approval { words, .. } = start(&new, "code-1").await.unwrap() else {
        panic!("not an approval");
    };
    let id = approver.backend.account_approvals().await.unwrap()[0]
        .id
        .clone();
    let wrong = new
        .backend
        .account_oauth_use_words(secret(&fresh_words()))
        .await;

    assert_eq!(wrong.unwrap_err().code, "wrong_words");
    tokio::time::sleep(Duration::from_millis(150)).await;
    // It was a try, and the six words did not fail to match: nobody says so.
    assert!(new.emitted(OAUTH_EVENT).is_empty());
    let listed = approver.backend.account_approvals().await.unwrap();
    assert_eq!(listed[0].failed_tries, 1);
    assert!(!listed[0].mismatch);
    // And the right six words still open the account.
    approver
        .backend
        .account_approve(&id, secret(&words.join(" ")))
        .await
        .unwrap();
    assert_eq!(
        told(&new, 1).await,
        json!({ "step": "done", "stage": "connect" })
    );
    assert_eq!(new.account()["words"], owner.words);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_found_gone_while_the_24_words_are_tried_is_said_to_be_over_whatever_they_answer()
{
    let fake = Fake::start().await;
    let (_, _approver) = connected_owner(&fake).await;
    fake.google_identity("code-1", SUB, EMAIL, true);
    let new = Mac::new(&fake, "New Mac").await;
    start(&new, "code-1").await.unwrap();
    // The words are wrong, and the answer to them is held back.
    let gate = fake.gate("post-auth-google-recover");
    let trying = tokio::spawn({
        let backend = new.backend.clone();
        let words = secret(&fresh_words());
        async move { backend.account_oauth_use_words(words).await }
    });
    gate.reached().await;
    // Meanwhile the request is revoked, and the poll finds it gone: it keeps quiet while the words are being tried.
    fake.use_up_approvals();
    let polls = fake.taken("post-auth-google-result");
    new.until("the poll found it gone", |_| {
        fake.taken("post-auth-google-result") > polls
    })
    .await;
    assert!(new.emitted(OAUTH_EVENT).is_empty());
    gate.open();

    // What the try answers is not the whole story: the request is over, and that is said.
    assert_eq!(trying.await.unwrap().unwrap_err().code, "approval_ended");
    assert_eq!(told(&new, 1).await, json!({ "code": "approval_ended" }));
    assert!(new.holds_nothing());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_24_words_open_the_account_while_an_answer_waits_to_be_taken_and_leave_nothing_of_the_request()
 {
    let fake = Fake::start().await;
    let (owner, approver) = connected_owner(&fake).await;
    fake.google_identity("code-1", SUB, EMAIL, true);
    let mut timing = super::harness::quick();
    timing.oauth_poll = Duration::from_secs(60);
    let new = Mac::over_timed(&fake, "New Mac", Default::default(), timing).await;
    let AccountStep::Approval { words, .. } = start(&new, "code-1").await.unwrap() else {
        panic!("not an approval");
    };
    let id = approver.backend.account_approvals().await.unwrap()[0]
        .id
        .clone();
    approver
        .backend
        .account_approve(&id, secret(&words.join(" ")))
        .await
        .unwrap();
    assert_eq!(
        approver.backend.account_approvals().await.unwrap()[0].state,
        rckeep_lib::account::wire::ApprovalState::Answered
    );

    let done = new
        .backend
        .account_oauth_use_words(secret(&owner.words))
        .await
        .unwrap();

    assert!(is_done(&done, Stage::Connect));
    assert!(
        approver
            .backend
            .account_approvals()
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn every_unvouched_address_is_asked_for_a_code_and_only_one_that_may_register_is_mailed() {
    let fake = Fake::start().await;
    fake.open_account("has-an-account@own-domain.example").await;
    fake.allow_only(&[
        "has-an-account@own-domain.example",
        "open@own-domain.example",
    ]);
    let mails = fake.mail().len();
    for (n, email) in [
        "has-an-account@own-domain.example",
        "closed@own-domain.example",
        "open@own-domain.example",
    ]
    .into_iter()
    .enumerate()
    {
        fake.google_identity(&format!("code-{n}"), &format!("sub-{n}"), email, false);
        let mac = Mac::new(&fake, "New Mac").await;
        let step = start(&mac, &format!("code-{n}")).await.unwrap();
        // The same step whoever the address is, and a code that was never sent is refused like a wrong one.
        assert_eq!(
            step,
            AccountStep::Code {
                email: email.into(),
                server: fake.base(),
                purpose: Purpose::Register,
                can_resend: false
            }
        );
        assert_eq!(
            mac.backend
                .account_submit_code("00000000".into())
                .await
                .unwrap_err()
                .code,
            "invalid_code"
        );
        mac.backend.account_cancel();
    }
    assert_eq!(fake.mail().len(), mails + 1);
    assert_eq!(fake.mail().last().unwrap().to, "open@own-domain.example");
}

#[tokio::test(flavor = "multi_thread")]
async fn five_wrong_codes_spend_the_code_of_the_handle_and_the_right_digits_are_refused_too() {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "Mac").await;
    mac.backend
        .account_register(EMAIL.into(), secret(PASSWORD))
        .await
        .unwrap();
    let right = fake.code(EMAIL, "register");
    for _ in 0..5 {
        assert_eq!(
            mac.backend
                .account_submit_code("00000000".into())
                .await
                .unwrap_err()
                .code,
            "invalid_code"
        );
    }
    assert_eq!(
        mac.backend
            .account_submit_code(right)
            .await
            .unwrap_err()
            .code,
        "invalid_code"
    );
    // Another code, for another handle, works.
    let again = mac.backend.account_resend_code().await.unwrap();
    assert!(matches!(again, AccountStep::Code { server, .. } if server == fake.base()));
    let step = mac
        .backend
        .account_submit_code(fake.code(EMAIL, "register"))
        .await
        .unwrap();
    assert!(matches!(step, AccountStep::Words { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn github_is_asked_with_a_verifier_the_service_derives_and_no_nonce_and_six_words_open_the_account()
 {
    let fake = Fake::start().await;
    let (owner, approver) = github_owner(&fake).await;
    fake.github_identity("code-1", GITHUB_ID, EMAIL);
    let new = Mac::new(&fake, "New Mac").await;

    let step = start_with(&new, Provider::GitHub, "code-1").await.unwrap();

    let AccountStep::Approval { words, .. } = step else {
        panic!("{step:?}");
    };
    assert_eq!(words.len(), 6);
    // GitHub's consent page, the service's client, the scope that reads addresses, PKCE with S256 and a state: and no nonce.
    let url = opened(&new).await;
    assert_eq!(url.scheme(), "https");
    assert_eq!(url.host_str(), Some("github.com"));
    assert_eq!(url.path(), "/login/oauth/authorize");
    assert_eq!(member(&url, "client_id"), GITHUB_CLIENT_ID);
    assert_eq!(member(&url, "response_type"), "code");
    assert_eq!(member(&url, "scope"), "user:email");
    assert_eq!(member(&url, "code_challenge_method"), "S256");
    assert!(member(&url, "state").len() >= 43);
    assert!(url.query_pairs().all(|(name, _)| name != "nonce"));
    // The challenge is made from the verifier the service derives again from the seed, and the verifier itself is never sent.
    let sent = &fake.mock.seen_for("post-auth-github")[0].body;
    let seed = sent["seed"].as_str().unwrap();
    assert!((43..=128).contains(&seed.len()));
    assert!(
        seed.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    );
    let verifier = rckeep_lib::keys::github_verifier(&fake.base(), seed);
    assert_eq!(verifier.len(), 43);
    assert_eq!(
        member(&url, "code_challenge"),
        URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
    );
    assert!(sent.get("verifier").is_none() && sent.get("nonce").is_none());
    assert_eq!(sent["redirect"], member(&url, "redirect_uri"));
    assert_eq!(sent["name"], "New Mac");
    assert!(new.holds_nothing());

    let waiting = approver.backend.account_approvals().await.unwrap();
    approver
        .backend
        .account_approve(&waiting[0].id, secret(&words.join(" ")))
        .await
        .unwrap();
    assert_eq!(
        told(&new, 1).await,
        json!({ "step": "done", "stage": "connect" })
    );
    assert_eq!(new.account()["accountId"], owner.account_id.to_string());
    assert_eq!(new.account()["githubConnected"], true);
    assert!(new.account().get("googleConnected").is_none());
    let state = new.state();
    assert!(state.github_connected && !state.google_connected);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_24_words_open_the_account_after_github_without_a_mailed_code() {
    let fake = Fake::start().await;
    let (owner, _approver) = github_owner(&fake).await;
    fake.github_identity("code-1", GITHUB_ID, EMAIL);
    let new = Mac::new(&fake, "New Mac").await;
    start_with(&new, Provider::GitHub, "code-1").await.unwrap();

    let wrong = new
        .backend
        .account_oauth_use_words(secret(&fresh_words()))
        .await;
    assert_eq!(wrong.unwrap_err().code, "wrong_words");
    let step = new
        .backend
        .account_oauth_use_words(secret(&owner.words))
        .await
        .unwrap();

    assert!(is_done(&step, Stage::Connect));
    assert_eq!(new.account()["githubConnected"], true);
    assert!(fake.mail().iter().all(|mail| mail.purpose == "register"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_github_account_that_is_not_connected_is_asked_for_a_code_that_is_never_mailed_when_the_address_has_an_account()
 {
    let fake = Fake::start().await;
    fake.open_account(EMAIL).await;
    fake.github_identity("code-1", GITHUB_ID, EMAIL);
    let mac = Mac::new(&fake, "New Mac").await;
    let mails = fake.mail().len();

    let step = start_with(&mac, Provider::GitHub, "code-1").await.unwrap();

    assert_eq!(
        step,
        AccountStep::Code {
            email: EMAIL.into(),
            server: fake.base(),
            purpose: Purpose::Register,
            can_resend: false
        }
    );
    assert_eq!(fake.mail().len(), mails);
    let wrong = mac.backend.account_submit_code("00000000".into()).await;
    assert_eq!(wrong.unwrap_err().code, "invalid_code");
    mac.backend.account_cancel();
    assert!(mac.holds_nothing());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_github_account_creates_an_account_after_a_mailed_code_with_words_that_are_confirmed()
{
    let fake = Fake::start().await;
    fake.github_identity("code-1", "new-id", "new@own-domain.example");
    let mac = Mac::new(&fake, "New Mac").await;

    let step = start_with(&mac, Provider::GitHub, "code-1").await.unwrap();
    assert!(matches!(step, AccountStep::Code { .. }));
    assert!(fake.account_id("new@own-domain.example").is_none());
    let step = mac
        .backend
        .account_submit_code(fake.code("new@own-domain.example", "register"))
        .await
        .unwrap();
    let AccountStep::Words { .. } = &step else {
        panic!("{step:?}");
    };
    let confirmed = mac
        .backend
        .account_confirm_words(answers(&step))
        .await
        .unwrap();

    assert!(matches!(confirmed, Confirmed::Yes(ref next) if is_done(next, Stage::Connect)));
    assert_eq!(mac.account()["email"], "new@own-domain.example");
    assert_eq!(mac.account()["githubConnected"], true);
    assert!(mac.account().get("googleConnected").is_none());
    assert_eq!(mac.account()["hasPassword"], serde_json::Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_github_address_that_may_not_register_gets_no_code_and_creates_nothing() {
    let fake = Fake::start().await;
    fake.allow_only(&["somebody-else@example.test"]);
    fake.github_identity("code-1", "new-id", "new@own-domain.example");
    let mac = Mac::new(&fake, "New Mac").await;
    let mails = fake.mail().len();

    let step = start_with(&mac, Provider::GitHub, "code-1").await.unwrap();

    assert!(matches!(step, AccountStep::Code { .. }));
    assert_eq!(fake.mail().len(), mails);
    let wrong = mac.backend.account_submit_code("00000000".into()).await;
    assert_eq!(wrong.unwrap_err().code, "invalid_code");
    assert!(fake.account_id("new@own-domain.example").is_none());
    mac.backend.account_cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_github_account_without_a_verified_address_says_so_and_signs_nobody_in() {
    let fake = Fake::start().await;
    fake.github_identity("code-1", GITHUB_ID, "");
    let mac = Mac::new(&fake, "New Mac").await;

    let refused = start_with(&mac, Provider::GitHub, "code-1").await;

    assert_eq!(refused.unwrap_err().code, "github_no_email");
    assert!(mac.holds_nothing());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_code_github_refuses_is_a_failed_sign_in() {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "New Mac").await;

    let refused = start_with(&mac, Provider::GitHub, "never-issued").await;

    assert_eq!(refused.unwrap_err().code, "oauth_failed");
    assert!(mac.holds_nothing());
}

#[tokio::test(flavor = "multi_thread")]
async fn github_that_the_service_does_not_have_is_not_offered_and_never_opens_the_browser() {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "New Mac").await;
    assert_eq!(mac.state().github_available, Some(true));

    fake.without_github();
    let state = mac.backend.account_sync_now().await.unwrap();
    assert_eq!(state.github_available, Some(false));
    assert_eq!(state.google_available, Some(true));
    let none = mac.backend.account_oauth_start(Provider::GitHub).await;
    assert_eq!(none.unwrap_err().code, "oauth_not_configured");
    assert!(mac.opened.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn github_is_connected_in_settings_with_the_current_password_and_disconnected_the_same_way() {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "Mac").await;
    create(&fake, &mac).await;
    fake.github_identity("code-1", GITHUB_ID, "somebody@own-domain.example");

    let wrong = connect_with(&mac, Provider::GitHub, "not the password at all", "code-1").await;
    assert_eq!(wrong.unwrap_err().code, "wrong_credentials");
    let connected = connect_with(&mac, Provider::GitHub, PASSWORD, "code-1")
        .await
        .unwrap();
    assert!(connected.github_connected && !connected.google_connected);
    assert_eq!(mac.account()["githubConnected"], true);
    // The body is the browser part's result: the code, the seed and the redirect, and never the verifier.
    let sent = &fake.mock.seen_for("put-account-github")[1].body;
    assert!(sent["seed"].is_string() && sent.get("verifier").is_none());

    let none = mac
        .backend
        .account_oauth_disconnect(Provider::GitHub, secret("not the password at all"))
        .await;
    assert_eq!(none.unwrap_err().code, "wrong_credentials");
    let state = mac
        .backend
        .account_oauth_disconnect(Provider::GitHub, secret(PASSWORD))
        .await
        .unwrap();
    assert!(!state.github_connected);
    assert!(mac.account().get("githubConnected").is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_github_account_that_belongs_to_another_account_is_refused_and_nothing_changes() {
    let fake = Fake::start().await;
    fake.open_account("someone@example.test").await;
    fake.connect_github("someone@example.test", GITHUB_ID);
    let mac = Mac::new(&fake, "Mac").await;
    create(&fake, &mac).await;
    fake.github_identity("code-1", GITHUB_ID, EMAIL);

    let connected = connect_with(&mac, Provider::GitHub, PASSWORD, "code-1").await;

    assert_eq!(connected.unwrap_err().code, "oauth_in_use");
    assert!(mac.account().get("githubConnected").is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn disconnecting_one_provider_leaves_the_other_and_a_replaced_password_ends_both() {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "Mac").await;
    let words = create(&fake, &mac).await;
    fake.google_identity("code-g", SUB, EMAIL, true);
    fake.github_identity("code-h", GITHUB_ID, EMAIL);
    connect_with(&mac, Provider::Google, PASSWORD, "code-g")
        .await
        .unwrap();
    let both = connect_with(&mac, Provider::GitHub, PASSWORD, "code-h")
        .await
        .unwrap();
    assert!(both.google_connected && both.github_connected);

    let state = mac
        .backend
        .account_oauth_disconnect(Provider::GitHub, secret(PASSWORD))
        .await
        .unwrap();
    assert!(state.google_connected && !state.github_connected);
    fake.github_identity("code-h2", GITHUB_ID, EMAIL);
    connect_with(&mac, Provider::GitHub, PASSWORD, "code-h2")
        .await
        .unwrap();

    mac.backend
        .account_recover(EMAIL.into(), secret(&words))
        .await
        .unwrap();
    mac.backend
        .account_submit_code(fake.code(EMAIL, "recover"))
        .await
        .unwrap();
    // The sync that follows is lost, so what the Mac says is what it wrote when the new password was set.
    fake.mock.arm("get-vault", super::mock::Reply::Drop);
    mac.backend
        .account_finish_recovery(secret(OTHER_PASSWORD))
        .await
        .unwrap();

    let state = mac.state();
    assert!(!state.google_connected && !state.github_connected);
    assert!(mac.account().get("githubConnected").is_none());
}
