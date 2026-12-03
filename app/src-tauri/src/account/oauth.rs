//! A provider's sign-in in the system browser: PKCE, a loopback listener that only the right callback ends, and what follows the browser.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::Rng;
use reqwest::Url;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, mpsc, oneshot};
use zeroize::Zeroizing;

use super::error::Error;
use super::failure::AccountError;
use super::flows::{self, ApprovalWait, Progress};
use super::hub::{Browser, OAUTH_EVENT};
use super::keep;
use super::provider::Provider;
use super::session::{Flow, OAuthWaiting};
use super::signin::{Joined, Start};
use super::state::{AccountState, AccountStep, oauth_event};
use super::wire::OAuthOutcome;
use crate::backend::Backend;
use crate::keys::{ApprovalWords, RecoveryPhrase};

/// The only path the listener answers as the callback.
const CALLBACK: &str = "/callback";

/// How long one request to the listener may take to arrive.
const REQUEST_PATIENCE: Duration = Duration::from_secs(5);

/// The most a request to the listener may weigh before it is not read any further.
const REQUEST_LIMIT: usize = 8 * 1024;

/// What the browser part gave, to be redeemed by the service.
pub struct Authorized {
    /// The authorization code.
    pub code: Zeroizing<String>,
    /// The PKCE verifier.
    pub verifier: Zeroizing<String>,
    /// The loopback address the code was issued for.
    pub redirect: String,
    /// The random value of the attempt, which the provider makes what it needs of together with the server it is for.
    pub seed: String,
}

/// Why the browser part gave nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Declined {
    /// The owner closed the page or refused, five minutes passed, or the flow was cancelled.
    Cancelled,
    /// The page could not be opened or the provider answered with something else.
    Failed,
}

impl From<Declined> for AccountError {
    /// Names why the browser part gave nothing.
    fn from(declined: Declined) -> Self {
        Self::new(match declined {
            Declined::Cancelled => "oauth_cancelled",
            Declined::Failed => "oauth_failed",
        })
    }
}

/// 32 random bytes as base64url without padding, which is 43 characters.
fn random_text() -> Zeroizing<String> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    rand::rng().fill_bytes(bytes.as_mut_slice());
    Zeroizing::new(URL_SAFE_NO_PAD.encode(bytes.as_slice()))
}

/// The page the browser is left on: it says to go back to the app, in the Mac's language.
fn page(locale: Option<&str>) -> String {
    let (lang, text) = if locale.is_some_and(|locale| locale.to_lowercase().starts_with("ro")) {
        ("ro", "Te poți întoarce în Rckeep.")
    } else {
        ("en", "You can go back to Rckeep.")
    };
    format!(
        "<!doctype html><html lang=\"{lang}\"><meta charset=\"utf-8\"><title>Rckeep</title><body style=\"font-family:system-ui;margin:4rem;text-align:center\"><p>{text}</p></body></html>"
    )
}

/// Writes one answer and closes the connection.
async fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let answer = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(answer.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// What the callback said.
enum Callback {
    /// The provider gave a code.
    Code(Zeroizing<String>),
    /// The owner refused.
    Refused,
    /// Anything else.
    Broken,
}

/// Reads one request, answers it, and reports it only when it is the callback with the right `state`.
async fn serve_one(mut stream: TcpStream, expected: Arc<str>, verdict: mpsc::Sender<Callback>) {
    let mut head = Vec::new();
    let read = tokio::time::timeout(REQUEST_PATIENCE, async {
        let mut chunk = [0u8; 1024];
        while head.len() < REQUEST_LIMIT && !head.windows(4).any(|window| window == b"\r\n\r\n") {
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(read) => head.extend_from_slice(&chunk[..read]),
            }
        }
    })
    .await;
    let line = String::from_utf8_lossy(&head);
    let mut parts = line.lines().next().unwrap_or_default().split(' ');
    let (method, target) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    );
    let query = Url::parse(&format!("http://127.0.0.1{target}")).ok();
    let genuine = read.is_ok()
        && method == "GET"
        && query.as_ref().is_some_and(|url| url.path() == CALLBACK)
        && query.as_ref().is_some_and(|url| {
            url.query_pairs()
                .find(|(name, _)| name == "state")
                .is_some_and(|(_, state)| bool::from(state.as_bytes().ct_eq(expected.as_bytes())))
        });
    if !genuine {
        // Whatever else asks is answered and left alone: nothing it says counts.
        respond(&mut stream, "404 Not Found", "").await;
        return;
    }
    respond(
        &mut stream,
        "200 OK",
        &page(tauri_plugin_os::locale().as_deref()),
    )
    .await;
    let url = query.expect("a genuine request has a query");
    let pair = |wanted: &str| {
        url.query_pairs()
            .find(|(name, _)| name == wanted)
            .map(|(_, value)| value.into_owned())
    };
    let callback = match (pair("code"), pair("error")) {
        (Some(code), None) if !code.is_empty() => Callback::Code(Zeroizing::new(code)),
        (None, Some(error)) if error == "access_denied" => Callback::Refused,
        _ => Callback::Broken,
    };
    let _ = verdict.send(callback).await;
}

/// Opens `provider`'s consent page for a sign-in to `server` and waits on a loopback port for the answer, at most `wait`.
///
/// What the provider's answer is bound to is made for `server`, so what comes back is worth nothing at another service.
/// Only a GET of the callback path with the right `state` ends the wait; everything else is answered and ignored.
/// The port is closed when this returns, whatever way.
pub async fn authorize(
    provider: Provider,
    server: &str,
    client_id: &str,
    browser: &Browser,
    cancel: Arc<Notify>,
    wait: Duration,
) -> Result<Authorized, Declined> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|_| Declined::Failed)?;
    let port = listener.local_addr().map_err(|_| Declined::Failed)?.port();
    let redirect = format!("http://127.0.0.1:{port}{CALLBACK}");
    let state: Arc<str> = random_text().as_str().into();
    let seed = random_text().as_str().to_string();
    // A provider with no nonce binds the code to `server` through the verifier, which is never sent: the service derives it again.
    let verifier = provider
        .derived_verifier(server, &seed)
        .map_or_else(random_text, Zeroizing::new);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = Url::parse(provider.authorize_endpoint()).expect("a constant address parses");
    url.query_pairs_mut()
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", &redirect)
        .append_pair("response_type", "code")
        .append_pair("scope", provider.scope())
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", &state)
        .extend_pairs(provider.authorize_parameters(server, &seed));
    let (verdict, mut heard) = mpsc::channel(1);
    // The browser is opened only once the port is held, so the redirect can never reach another listener.
    browser(url.as_str()).map_err(|_| Declined::Failed)?;
    let ending = tokio::time::sleep(wait);
    tokio::pin!(ending);
    loop {
        tokio::select! {
            () = cancel.notified() => return Err(Declined::Cancelled),
            () = &mut ending => return Err(Declined::Cancelled),
            accepted = listener.accept() => {
                if let Ok((stream, _)) = accepted {
                    tokio::spawn(serve_one(stream, state.clone(), verdict.clone()));
                }
            }
            callback = heard.recv() => match callback {
                Some(Callback::Code(code)) => {
                    return Ok(Authorized {
                        code,
                        verifier,
                        redirect,
                        seed,
                    });
                }
                Some(Callback::Refused) => return Err(Declined::Cancelled),
                _ => return Err(Declined::Failed),
            }
        }
    }
}

impl Backend {
    /// The client the service has for `provider`, or the refusal that says there is none.
    async fn oauth_client_id(
        provider: Provider,
        client: &super::client::Client,
    ) -> Result<String, Error> {
        client
            .oauth_client_id(provider)
            .await?
            .ok_or_else(|| provider.not_configured())
    }

    /// Opens the browser and waits for the owner; what follows is the step to show, or arrives through `OAUTH_EVENT`.
    pub async fn account_oauth_start(
        &self,
        provider: Provider,
    ) -> Result<AccountStep, AccountError> {
        let server = self.start_server(Start::OAuth, "")?;
        let (ticket, cancel) = self.account.session.begin_browser();
        let client = self.account.fresh_client(&server).await?;
        let client_id = Self::oauth_client_id(provider, &client).await?;
        // The owner may have left while the service was asked: then the browser is not opened.
        if !self.account.session.is_current(ticket) {
            return Err(Declined::Cancelled.into());
        }
        let authorized = authorize(
            provider,
            client.server(),
            &client_id,
            &self.account.browser,
            cancel,
            self.account.timing.browser_wait,
        )
        .await?;
        if !self.account.session.is_current(ticket) {
            return Err(Declined::Cancelled.into());
        }
        let name = self.account.sent_name();
        let exchange = provider.exchange(&authorized, &name);
        match client.oauth_exchange(&exchange).await? {
            OAuthOutcome::Challenge {
                challenge,
                secret,
                expires_in,
            } => {
                let words = ApprovalWords::generate().map_err(AccountError::from)?;
                let stop = Arc::new(AtomicBool::new(false));
                let wait = Arc::new(
                    ApprovalWait::new(
                        provider,
                        client.server(),
                        challenge.clone(),
                        secret.clone(),
                        Duration::from_secs(expires_in),
                        &words,
                    )
                    .await?
                    .stopped_by(stop.clone()),
                );
                let (go, started) = oneshot::channel();
                tokio::spawn(
                    self.clone()
                        .wait_for_approval(ticket, client.clone(), wait, started),
                );
                let waiting = OAuthWaiting::new(provider, client, challenge, secret, stop);
                // The wait begins only once it is held, so an approval that comes at once finds the flow.
                self.hold(ticket, Flow::OAuthWaiting(Box::new(waiting)))?;
                let _ = go.send(());
                Ok(AccountStep::Approval {
                    words: words.text().split(' ').map(str::to_string).collect(),
                    expires_in_seconds: expires_in,
                })
            }
            OAuthOutcome::Registration { grant, email } => {
                self.show_words(ticket, client, email, grant, None, Some(provider))
                    .await
            }
            OAuthOutcome::Pending { handle, email } => {
                let server = client.server().to_string();
                self.hold(
                    ticket,
                    Flow::RegisterCode(Box::new(super::session::RegisterCode {
                        client,
                        email: email.clone(),
                        password: None,
                        handle,
                        provider: Some(provider),
                    })),
                )?;
                Ok(AccountStep::Code {
                    email,
                    server,
                    purpose: super::state::Purpose::Register,
                    can_resend: false,
                })
            }
        }
    }

    /// Asks in the background until a signed-in Mac approves, denies or the request ends, then says how it ended through `OAUTH_EVENT`.
    async fn wait_for_approval(
        self,
        ticket: u64,
        client: super::client::Client,
        wait: Arc<ApprovalWait>,
        started: oneshot::Receiver<()>,
    ) {
        if started.await.is_err() {
            return;
        }
        let mut told = false;
        let outcome = wait
            .until_settled(&client, self.account.timing.oauth_poll, |mismatch, _| {
                // The words that were typed are not the ones shown: said once, and the wait goes on.
                if mismatch && !told {
                    self.account.emit(
                        OAUTH_EVENT,
                        oauth_event(&Err(AccountError::new("words_mismatch"))),
                    );
                }
                told = mismatch;
            })
            .await;
        let result = match outcome {
            Ok(Progress::Approved(signed)) => {
                // Taken out of the session first, so that the 24 words cannot also finish it.
                let Some(Flow::OAuthWaiting(mut waiting)) = self
                    .account
                    .session
                    .take_with(ticket, |flow| matches!(flow, Flow::OAuthWaiting(_)))
                else {
                    // Nobody awaits it any more, and the request that brought it has come back: the session it hands over is ended.
                    let _ = client.logout(&signed.token).await;
                    return;
                };
                waiting.disarm();
                let joined = Joined {
                    email: String::new(),
                    words: None,
                    has_password: false,
                    google_connected: waiting.provider == Provider::Google,
                    github_connected: waiting.provider == Provider::GitHub,
                    sets_password: false,
                };
                self.establish(&client, signed, joined, None, ticket)
                    .await
                    .map(|stage| AccountStep::Done { stage })
            }
            Ok(Progress::Ended(_)) => return self.request_over(ticket),
            Ok(Progress::Waiting { .. }) => return,
            // Used up: by the 24 words, which are being tried, or by something else, which ended the request.
            Err(Error::InvalidChallenge) => return self.request_over(ticket),
            Err(error) => Err(AccountError::from(error)),
        };
        // Nobody is told of a flow the owner has left.
        if !self.account.session.is_current(ticket) {
            return;
        }
        if result.is_err() {
            let _ = self
                .account
                .session
                .take_with(ticket, |flow| matches!(flow, Flow::OAuthWaiting(_)));
        }
        self.account.emit(OAUTH_EVENT, oauth_event(&result));
    }

    /// Says that the request is over, while the flow is still held and the 24 words are not being tried; it stays held, ended, so that they say it too.
    fn request_over(&self, ticket: u64) {
        let over = self
            .account
            .session
            .update_waiting(Some(ticket), |waiting| {
                if waiting.claimed {
                    // The 24 words are being tried: what they answer is said, unless they were wrong, and then this is.
                    waiting.gone_meanwhile = true;
                    false
                } else {
                    waiting.ended = true;
                    true
                }
            });
        if matches!(over, Some((_, true))) {
            self.account.emit(
                OAUTH_EVENT,
                oauth_event(&Err(AccountError::new("approval_ended"))),
            );
        }
    }

    /// Opens the account with its 24 words instead of an approval on another Mac.
    pub async fn account_oauth_use_words(
        &self,
        words: Zeroizing<String>,
    ) -> Result<AccountStep, AccountError> {
        // Read before anything is claimed, so that words that are not words change nothing.
        let phrase = RecoveryPhrase::parse(&words).map_err(AccountError::from)?;
        let text = phrase.text();
        let claimed = self.account.session.update_waiting(None, |waiting| {
            if waiting.ended {
                return Err(AccountError::new("approval_ended"));
            }
            waiting.claimed = true;
            Ok((
                waiting.provider,
                waiting.client.clone(),
                waiting.challenge.clone(),
                waiting.secret.clone(),
            ))
        });
        let Some((ticket, claimed)) = claimed else {
            return Err(AccountError::new("code_expired"));
        };
        let (provider, client, challenge, secret) = claimed?;
        let signed = match flows::oauth_recover(&client, provider, &challenge, &secret, &text).await
        {
            Ok(signed) => signed,
            Err(Error::NoAnswer) => {
                // The service may have taken the words and opened a session whose answer was lost: that one stays on the service, listed among the Macs, and the flow ends here.
                self.account
                    .session
                    .take_with(ticket, |flow| matches!(flow, Flow::OAuthWaiting(_)));
                return Err(AccountError::new("no_answer"));
            }
            Err(error) => {
                // The challenge is still there when the words were wrong, and the wait goes on; unless the service no longer knows it, or the poll found it gone meanwhile and the words were refused.
                let gone_before = matches!(error, Error::InvalidChallenge);
                let refused = matches!(error, Error::WrongCredentials);
                let gone = self
                    .account
                    .session
                    .update_waiting(Some(ticket), |waiting| {
                        waiting.claimed = false;
                        let gone = gone_before || (refused && waiting.gone_meanwhile);
                        waiting.ended |= gone;
                        gone
                    })
                    .is_some_and(|(_, gone)| gone);
                if gone {
                    self.account.emit(
                        OAUTH_EVENT,
                        oauth_event(&Err(AccountError::new("approval_ended"))),
                    );
                    return Err(AccountError::new("approval_ended"));
                }
                return Err(AccountError::about_words(&error));
            }
        };
        // If an approval got there first it has taken the flow, and this session is not wanted.
        if self
            .account
            .session
            .take_with(ticket, |flow| matches!(flow, Flow::OAuthWaiting(_)))
            .is_none()
        {
            let _ = client.logout(&signed.token).await;
            return Err(AccountError::new("code_expired"));
        }
        let joined = Joined {
            email: String::new(),
            words: Some(text),
            has_password: false,
            google_connected: provider == Provider::Google,
            github_connected: provider == Provider::GitHub,
            sets_password: false,
        };
        let stage = self
            .establish(&client, signed, joined, None, ticket)
            .await?;
        Ok(AccountStep::Done { stage })
    }

    /// Connects an account of `provider` to this account, proving the current password, after the browser part.
    pub async fn account_oauth_connect(
        &self,
        provider: Provider,
        password: Zeroizing<String>,
    ) -> Result<AccountState, AccountError> {
        let (account, signed) = self.with_password()?;
        // The ticket comes first, so that leaving while the service is asked is not lost.
        let (ticket, cancel) = self.account.session.begin_browser();
        let client = self.account.client(&account.server).await?;
        let client_id = Self::oauth_client_id(provider, &client).await?;
        if !self.account.session.is_current(ticket) {
            return Err(Declined::Cancelled.into());
        }
        let authorized = authorize(
            provider,
            client.server(),
            &client_id,
            &self.account.browser,
            cancel,
            self.account.timing.browser_wait,
        )
        .await?;
        if !self.account.session.is_current(ticket) {
            return Err(Declined::Cancelled.into());
        }
        let name = self.account.sent_name();
        let exchange = provider.exchange(&authorized, &name);
        // The password is stretched first, which takes a while, and the owner may leave meanwhile: then nothing is sent.
        let connected = match flows::current_auth_key(&client, &account.email, &password).await {
            Ok(current) if self.account.session.is_current(ticket) => {
                client
                    .connect_oauth(&signed.token, &current, &exchange)
                    .await
            }
            Ok(_) => return Err(Declined::Cancelled.into()),
            Err(error) => Err(error),
        };
        self.account.session.cancel();
        match connected {
            Ok(()) => self.remember_connection(provider, &signed, true).await,
            Err(error) => {
                self.session_check(&account, &signed, &error).await;
                Err(error.into())
            }
        }
    }

    /// Disconnects the account of `provider`, proving the current password.
    pub async fn account_oauth_disconnect(
        &self,
        provider: Provider,
        password: Zeroizing<String>,
    ) -> Result<AccountState, AccountError> {
        let (account, signed) = self.with_password()?;
        let client = self.account.client(&account.server).await?;
        match flows::disconnect_oauth(&client, provider, &signed, &account.email, &password).await {
            Ok(()) => self.remember_connection(provider, &signed, false).await,
            Err(error) => {
                self.session_check(&account, &signed, &error).await;
                Err(error.into())
            }
        }
    }

    /// Keeps whether an account of `provider` is connected, and says the state.
    async fn remember_connection(
        &self,
        provider: Provider,
        signed: &flows::SignedIn,
        connected: bool,
    ) -> Result<AccountState, AccountError> {
        {
            let _flow = self.flow.lock().await;
            self.secrets
                .update_item(|item| {
                    if let Some(held) = &mut item.account
                        && keep::account_id(held) == Some(signed.account_id)
                    {
                        match provider {
                            Provider::Google => held.google_connected = connected,
                            Provider::GitHub => held.github_connected = connected,
                        }
                    }
                    Ok(())
                })
                .map_err(AccountError::keychain)?;
        }
        self.publish();
        self.account_state()
    }
}
