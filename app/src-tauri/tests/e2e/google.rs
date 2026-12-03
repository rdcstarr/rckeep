//! The browser's part of Continue with Google, played against the stand-in the composed service uses for Google's token endpoint.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rckeep_lib::account::failure::AccountError;
use rckeep_lib::account::provider::Provider;
use rckeep_lib::account::state::{AccountState, AccountStep};
use rckeep_lib::account::wire::ApprovalState;
use reqwest::Url;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use zeroize::Zeroizing;

use super::mac::Mac;

/// The event the Google wait of a Mac says what happened through.
use rckeep_lib::account::hub::OAUTH_EVENT;

/// Who Google says the person is: what the stand-in puts into the ID token.
#[derive(Clone)]
pub struct Identity {
    /// The identity Google knows the person by.
    pub sub: String,
    /// The address on the Google account.
    pub email: String,
}

/// The value of a member of the address the browser was sent to.
fn member(url: &Url, name: &str) -> String {
    url.query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
        .unwrap_or_else(|| panic!("no {name} in the address the browser was sent to"))
}

/// The address the app asked its browser to open last, once it did.
async fn opened(mac: &Mac) -> Url {
    for _ in 0..600 {
        if let Some(address) = mac.opened.lock().unwrap().last().cloned() {
            return Url::parse(&address).unwrap();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the app never opened its browser");
}

/// Plays Google's redirect: the stand-in's code for `who`, brought to the listener of the address the app opened, with the nonce, the challenge and the redirect it was given.
async fn browser_returns(mac: &Mac, who: &Identity) {
    let url = opened(mac).await;
    let claims = json!({
        "sub": who.sub,
        "email": who.email,
        "email_verified": true,
        "nonce": member(&url, "nonce"),
        "code_challenge": member(&url, "code_challenge"),
        "redirect_uri": member(&url, "redirect_uri"),
    });
    let code = format!("standin.{}", URL_SAFE_NO_PAD.encode(claims.to_string()));
    let port = Url::parse(&member(&url, "redirect_uri"))
        .unwrap()
        .port()
        .unwrap();
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!(
        "GET /callback?code={code}&state={} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        member(&url, "state")
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut answer)).await;
    assert!(
        String::from_utf8_lossy(&answer).starts_with("HTTP/1.1 200"),
        "the app's listener did not take the callback"
    );
}

/// Presses Continue with Google on `mac` and finishes the browser's part as `who`.
pub async fn start(mac: &Mac, who: &Identity) -> Result<AccountStep, AccountError> {
    mac.opened.lock().unwrap().clear();
    let (started, _) = tokio::join!(
        mac.backend.account_oauth_start(Provider::Google),
        browser_returns(mac, who)
    );
    started
}

/// Presses Connect Google in Settings on `mac` with `password` and finishes the browser's part as `who`.
pub async fn connect(
    mac: &Mac,
    password: &str,
    who: &Identity,
) -> Result<AccountState, AccountError> {
    mac.opened.lock().unwrap().clear();
    let (connected, _) = tokio::join!(
        mac.backend
            .account_oauth_connect(Provider::Google, Zeroizing::new(password.to_string())),
        browser_returns(mac, who)
    );
    connected
}

/// What an event is, by its step or its code, without anything else it carries.
fn summary(event: &Value) -> String {
    event["code"]
        .as_str()
        .or(event["step"].as_str())
        .unwrap_or("something else")
        .to_string()
}

/// Waits until the last thing the Google wait of `mac` said is `expected`, and says what it said if it never is.
pub async fn tells(mac: &Mac, expected: Value) {
    let latest = || mac.emitted(OAUTH_EVENT).last().cloned();
    for _ in 0..600 {
        if latest().as_ref() == Some(&expected) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!(
        "the wait never said {}: it said {}",
        summary(&expected),
        latest().map_or("nothing".to_string(), |said| summary(&said))
    );
}

/// How many times the Google wait of `mac` has said `event`.
pub fn times(mac: &Mac, event: &Value) -> usize {
    mac.emitted(OAUTH_EVENT)
        .iter()
        .filter(|said| *said == event)
        .count()
}

/// Waits until the signed-in Mac `approver` lists the request with `tries` wrong typings, which the new Mac has proved did not match.
pub async fn shows_mismatch(approver: &Mac, tries: u32) {
    for _ in 0..600 {
        let listed = approver.backend.account_approvals().await.unwrap();
        if listed
            .first()
            .is_some_and(|request| request.failed_tries == tries && request.mismatch)
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the request never showed {tries} wrong typings");
}

/// Waits until `approver` lists a request of the new Mac called `name` that can be answered, and returns its id.
pub async fn request_of(approver: &Mac, name: &str) -> String {
    for _ in 0..600 {
        let listed = approver.backend.account_approvals().await.unwrap();
        if let Some(request) = listed
            .iter()
            .find(|request| request.name == name && request.state == ApprovalState::Waiting)
        {
            return request.id.clone();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("no request of {name} was ever listed");
}
