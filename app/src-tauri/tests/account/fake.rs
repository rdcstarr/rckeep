//! A service that keeps its own state: accounts, sessions, mailed codes, the vault and Google's and GitHub's approvals, answering as the contract files say.
//!
//! It is the other side of the two-backends test and of every scenario that needs the service to remember what it was told.
//! Every request still goes through the contract's check, and a test may arm a hostile answer in front of it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rckeep_lib::account::hub::Connect;
use rckeep_lib::account::provider::Provider;
use rckeep_lib::account::{Client, Error};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::contract::{Received, fake_token};
use super::mock::{Mock, Served, reached_at};

/// The Google client the service reports.
pub const CLIENT_ID: &str = "test-client.apps.googleusercontent.com";

/// The GitHub client the service reports.
pub const GITHUB_CLIENT_ID: &str = "test-github-client";

/// Bytes as the contract writes them.
fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Fresh random text of the size of a handle, a grant or a secret.
fn random32() -> String {
    use rand::Rng as _;
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    b64(&bytes)
}

/// A new lower-case hyphenated id.
fn uuid() -> String {
    rckeep_lib::storages::new_id().hyphenated().to_string()
}

/// One account as the service holds it.
#[derive(Clone)]
struct Acct {
    id: String,
    email: String,
    kdf: Value,
    auth_key: Option<String>,
    password_slot: Option<String>,
    rec_auth: String,
    recovery_slot: String,
    google: Option<String>,
    github: Option<String>,
}

/// One item of the vault.
#[derive(Clone)]
pub struct Stored {
    /// The id the Mac made.
    pub id: String,
    /// `storage` or `phrase`.
    pub kind: String,
    /// The revision the Mac named.
    pub revision: u64,
    /// Whether it is a removal.
    pub deleted: bool,
    /// The sealed content as sent.
    pub ciphertext: String,
}

impl Stored {
    /// The item as the service shows it.
    fn json(&self) -> Value {
        json!({ "id": self.id, "kind": self.kind, "revision": self.revision, "deleted": self.deleted, "ciphertext": self.ciphertext })
    }
}

/// What a grant allows.
#[derive(Clone)]
enum GrantFor {
    /// Creating an account for an address, joined to a provider's identity when there is one.
    Register {
        email: String,
        identity: Option<(Provider, String)>,
    },
    /// Setting the password of an account once.
    Reset { account: String },
}

/// Where a Google sign-in stands.
#[derive(Clone, PartialEq)]
enum Wait {
    Waiting,
    Answered {
        ciphertext: String,
        proof_hash: String,
    },
    /// Over: denied, expired, failed on the fifth wrong proof, or taken by the new Mac.
    Ended(&'static str),
}

/// A Google sign-in of a Mac that is not signed in.
#[derive(Clone)]
struct Attempt {
    secret: String,
    account: String,
    name: String,
    wait: Wait,
    /// The wrong proofs and wrong 24 words counted so far; the fifth ends it.
    tries: u32,
    /// Whether the last wrong thing was the six words.
    mismatch: bool,
    /// The session that answered it: kept through taken, dropped by a wrong six-word proof, untouched by wrong 24 words.
    answered_by: Option<String>,
}

/// What a registration code is asked against: the address, the identity when a provider brought it, and the code, when one was sent.
struct Handle {
    email: String,
    identity: Option<(Provider, String)>,
    code: Option<String>,
    attempts: u32,
}

/// A mailed code, as the owner's mailbox holds it.
#[derive(Clone)]
pub struct Mail {
    /// The address it went to.
    pub to: String,
    /// `register`, `login` or `recover`.
    pub purpose: String,
    /// The eight digits.
    pub code: String,
}

/// Everything the service remembers.
#[derive(Default)]
struct Svc {
    counter: u64,
    accounts: Vec<Acct>,
    sessions: HashMap<String, (String, String)>,
    mail: Vec<Mail>,
    handles: HashMap<String, Handle>,
    grants: HashMap<String, GrantFor>,
    challenges: HashMap<String, (String, &'static str)>,
    vault: HashMap<String, Vec<Stored>>,
    /// What a provider redeems: a code to the identity it stands for and the address the provider vouches for, or not; GitHub never does, and has none when its account has no verified one.
    codes: HashMap<(Provider, String), (String, String, bool)>,
    attempts: HashMap<String, Attempt>,
    /// The addresses that may register; empty means every address.
    listed: Vec<String>,
    google_client: Option<String>,
    github_client: Option<String>,
    /// How many requests each endpoint took.
    taken: HashMap<String, usize>,
    /// How the service answers every request, when it is made to answer badly.
    hostile: Option<Hostile>,
    /// The endpoints whose next answer is lost after the service applied the request.
    lose: Vec<String>,
    /// The gates the next request of an endpoint waits at.
    gates: HashMap<String, (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
}

impl Svc {
    /// An eight digit code that has not been used before.
    fn next_code(&mut self) -> String {
        self.counter += 1;
        format!("{:08}", 10_000_000 + self.counter)
    }

    /// Puts a code in the mailbox and returns it.
    fn mail_to(&mut self, to: &str, purpose: &str) -> String {
        let code = self.next_code();
        self.mail.push(Mail {
            to: to.to_string(),
            purpose: purpose.to_string(),
            code: code.clone(),
        });
        code
    }

    /// Whether an address may register: listed, or registration open, and no account yet.
    fn may_register(&self, email: &str) -> bool {
        (self.listed.is_empty() || self.listed.iter().any(|listed| listed == email))
            && !self.accounts.iter().any(|account| account.email == email)
    }

    /// Whether the newest code mailed to `to` for `purpose` is `code`.
    fn code_is(&self, to: &str, purpose: &str, code: &str) -> bool {
        self.mail
            .iter()
            .rev()
            .find(|mail| mail.to == to && mail.purpose == purpose)
            .is_some_and(|mail| mail.code == code)
    }

    /// The account of this id.
    fn account(&self, id: &str) -> Option<&Acct> {
        self.accounts.iter().find(|account| account.id == id)
    }

    /// The account of this id, to change.
    fn account_mut(&mut self, id: &str) -> Option<&mut Acct> {
        self.accounts.iter_mut().find(|account| account.id == id)
    }

    /// Opens a session for an account and returns its token.
    fn session(&mut self, account: &str, name: &str) -> String {
        let token = fake_token();
        self.sessions
            .insert(token.clone(), (account.to_string(), name.to_string()));
        token
    }

    /// The account a request's session belongs to.
    fn who(&self, received: &Received) -> Option<String> {
        let token = received.header("authorization")?.strip_prefix("Bearer ")?;
        self.sessions.get(token).map(|(account, _)| account.clone())
    }

    /// Ends every session of the account but `keep`.
    fn end_sessions(&mut self, account: &str, keep: Option<&str>) {
        self.sessions
            .retain(|token, (owner, _)| owner != account || Some(token.as_str()) == keep);
    }

    /// The identity of `provider` the account holds, to change.
    fn identity_mut(acct: &mut Acct, provider: Provider) -> &mut Option<String> {
        match provider {
            Provider::Google => &mut acct.google,
            Provider::GitHub => &mut acct.github,
        }
    }

    /// The account that holds the identity `id` of `provider`.
    fn holder(&self, provider: Provider, id: &str) -> Option<&Acct> {
        self.accounts.iter().find(|account| {
            match provider {
                Provider::Google => &account.google,
                Provider::GitHub => &account.github,
            }
            .as_deref()
                == Some(id)
        })
    }

    /// The client id the service has for `provider`.
    fn client_of(&self, provider: Provider) -> &Option<String> {
        match provider {
            Provider::Google => &self.google_client,
            Provider::GitHub => &self.github_client,
        }
    }

    /// Deletes every challenge of the account, as a password change, a disconnection or an ended session does.
    fn end_attempts(&mut self, account: &str) {
        self.attempts
            .retain(|_, attempt| attempt.account != account);
    }
}

/// A refusal in the shape the contract gives.
fn refuse(status: u16, error: &str) -> Served {
    Served::Json(status, json!({ "error": error }))
}

/// The session's token of a request, for the calls that end it.
fn token_of(received: &Received) -> Option<String> {
    received
        .header("authorization")?
        .strip_prefix("Bearer ")
        .map(str::to_string)
}

/// The id the request path ends with.
fn last_segment(received: &Received) -> String {
    received.path.rsplit('/').next().unwrap().to_string()
}

/// How a service that has gone bad answers every request.
#[derive(Clone, Copy)]
pub enum Hostile {
    /// Every request is answered with this status and its code.
    Status(u16),
    /// Every request is taken and none is answered.
    Silent,
}

/// A request that waits for a test to let it go.
pub struct Gate {
    reached: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

impl Gate {
    /// Waits until the request has arrived and was answered in the service's mind, but not yet on the wire.
    pub async fn reached(&self) {
        self.reached.notified().await;
    }

    /// Lets the answer go.
    pub fn open(&self) {
        self.release.notify_one();
    }
}

/// A running service that remembers.
pub struct Fake {
    /// The transport, which tests may also arm hostile answers on.
    pub mock: Mock,
    svc: Arc<Mutex<Svc>>,
}

impl Fake {
    /// Starts a service with Google set up and registration open.
    pub async fn start() -> Self {
        let svc = Arc::new(Mutex::new(Svc {
            google_client: Some(CLIENT_ID.to_string()),
            github_client: Some(GITHUB_CLIENT_ID.to_string()),
            ..Svc::default()
        }));
        let mock = Mock::start().await;
        let shared = svc.clone();
        mock.serve_with(Arc::new(move |stem, received| {
            let mut svc = shared.lock().unwrap();
            *svc.taken.entry(stem.to_string()).or_default() += 1;
            let hostile_answer = svc.hostile.map(|hostile| match hostile {
                Hostile::Silent => Served::Drop,
                Hostile::Status(status) => {
                    let code = match status {
                        401 => "unauthenticated",
                        426 => "upgrade_required",
                        _ => "too_many_attempts",
                    };
                    let headers = if status == 429 {
                        vec![("Retry-After".to_string(), "7".to_string())]
                    } else {
                        Vec::new()
                    };
                    Served::JsonWith(status, headers, json!({ "error": code }))
                }
            });
            let served = match hostile_answer {
                Some(served) => served,
                None => answer(&mut svc, stem, received),
            };
            // The request is applied and the answer never arrives, which is what a lost answer is.
            if let Some(at) = svc.lose.iter().position(|lost| lost == stem) {
                svc.lose.remove(at);
                return Served::Drop;
            }
            match svc.gates.remove(stem) {
                Some((reached, release)) => {
                    reached.notify_one();
                    Served::Gated(release, Box::new(served))
                }
                None => served,
            }
        }));
        Self { mock, svc }
    }

    /// The address of the service.
    pub fn base(&self) -> String {
        self.mock.base.clone()
    }

    /// How a backend reaches this service: trusting the test authority and nobody else.
    pub fn connect(&self) -> Connect {
        let authority = self.mock.authority_pem.clone();
        Arc::new(move |address| {
            let authority = authority.clone();
            Box::pin(async move {
                Client::connect_trusting(
                    &address,
                    authority.as_bytes(),
                    "0.3.0",
                    Duration::from_secs(20),
                )
                .await
            })
        })
    }

    /// A client of this service, for a test that calls it directly.
    pub async fn client(&self) -> Result<Client, Error> {
        (self.connect())(self.base()).await
    }

    /// Holds the answer to the next request of the endpoint of a contract file until `Gate::open`, so that a test can act while it is in flight.
    pub fn gate(&self, stem: &str) -> Gate {
        let gate = Gate {
            reached: Arc::default(),
            release: Arc::default(),
        };
        self.svc.lock().unwrap().gates.insert(
            stem.to_string(),
            (gate.reached.clone(), gate.release.clone()),
        );
        gate
    }

    /// Every mailed code, oldest first.
    pub fn mail(&self) -> Vec<Mail> {
        self.svc.lock().unwrap().mail.clone()
    }

    /// The newest code mailed to `to` for `purpose`.
    pub fn code(&self, to: &str, purpose: &str) -> String {
        self.mail()
            .into_iter()
            .rev()
            .find(|mail| mail.to == to && mail.purpose == purpose)
            .unwrap_or_else(|| panic!("no {purpose} code was mailed to {to}"))
            .code
    }

    /// Lists the addresses that may register; an empty list opens registration to every address.
    pub fn allow_only(&self, emails: &[&str]) {
        self.svc.lock().unwrap().listed = emails.iter().map(|email| email.to_string()).collect();
    }

    /// Makes the next answer of an endpoint get lost after the service has applied the request.
    pub fn lose_the_answer_of(&self, stem: &str) {
        self.svc.lock().unwrap().lose.push(stem.to_string());
    }

    /// Makes the service answer every request badly, or well again.
    pub fn set_hostile(&self, hostile: Option<Hostile>) {
        self.svc.lock().unwrap().hostile = hostile;
    }

    /// Takes the Google client away, as a service without one is.
    pub fn without_google(&self) {
        self.svc.lock().unwrap().google_client = None;
    }

    /// Takes the GitHub client away, as a service without one is.
    pub fn without_github(&self) {
        self.svc.lock().unwrap().github_client = None;
    }

    /// Teaches Google's stand-in to redeem `code` as the identity `sub` with the address `email`; `vouched` says whether Google stands for the address.
    pub fn google_identity(&self, code: &str, sub: &str, email: &str, vouched: bool) {
        self.svc.lock().unwrap().codes.insert(
            (Provider::Google, code.to_string()),
            (sub.to_string(), email.to_string(), vouched),
        );
    }

    /// Teaches GitHub's stand-in to redeem `code` as the account `id` whose primary verified address is `email`, or has none when it is empty.
    pub fn github_identity(&self, code: &str, id: &str, email: &str) {
        self.svc.lock().unwrap().codes.insert(
            (Provider::GitHub, code.to_string()),
            (id.to_string(), email.to_string(), false),
        );
    }

    /// Connects an identity to an account without going through the app.
    pub fn connect_google(&self, email: &str, sub: &str) {
        let mut svc = self.svc.lock().unwrap();
        svc.accounts
            .iter_mut()
            .find(|account| account.email == email)
            .expect("the account exists")
            .google = Some(sub.to_string());
    }

    /// Connects a GitHub account to an account without going through the app.
    pub fn connect_github(&self, email: &str, id: &str) {
        let mut svc = self.svc.lock().unwrap();
        svc.accounts
            .iter_mut()
            .find(|account| account.email == email)
            .expect("the account exists")
            .github = Some(id.to_string());
    }

    /// Gives the account a password without going through the app, as one set on another Mac would be.
    pub fn give_password(&self, email: &str) {
        let mut svc = self.svc.lock().unwrap();
        svc.accounts
            .iter_mut()
            .find(|account| account.email == email)
            .expect("the account exists")
            .auth_key = Some(b64(&[1; 32]));
    }

    /// Makes the service name another address for the account, which it never does in Phase 1.
    pub fn rename_account(&self, email: &str, new: &str) {
        let mut svc = self.svc.lock().unwrap();
        svc.accounts
            .iter_mut()
            .find(|account| account.email == email)
            .expect("the account exists")
            .email = new.to_string();
    }

    /// How many requests the endpoint of a contract file took.
    pub fn taken(&self, stem: &str) -> usize {
        self.svc
            .lock()
            .unwrap()
            .taken
            .get(stem)
            .copied()
            .unwrap_or(0)
    }

    /// The items of the account with this address.
    pub fn vault(&self, email: &str) -> Vec<Stored> {
        let svc = self.svc.lock().unwrap();
        let id = svc
            .accounts
            .iter()
            .find(|account| account.email == email)
            .map(|account| account.id.clone());
        id.and_then(|id| svc.vault.get(&id).cloned())
            .unwrap_or_default()
    }

    /// Replaces the items of the account, as a restore from a backup would.
    pub fn restore_vault(&self, email: &str, items: Vec<Stored>) {
        let mut svc = self.svc.lock().unwrap();
        let id = svc
            .accounts
            .iter()
            .find(|account| account.email == email)
            .expect("the account exists")
            .id
            .clone();
        svc.vault.insert(id, items);
    }

    /// Opens a session of the account with this address without a password, and returns its token.
    pub fn open_session(&self, email: &str, name: &str) -> String {
        let mut svc = self.svc.lock().unwrap();
        let id = svc
            .accounts
            .iter()
            .find(|account| account.email == email)
            .expect("the account exists")
            .id
            .clone();
        svc.session(&id, name)
    }

    /// The id of the account with this address.
    pub fn account_id(&self, email: &str) -> Option<String> {
        self.svc
            .lock()
            .unwrap()
            .accounts
            .iter()
            .find(|account| account.email == email)
            .map(|account| account.id.clone())
    }

    /// How many sessions the account has.
    pub fn sessions(&self, email: &str) -> usize {
        let svc = self.svc.lock().unwrap();
        let Some(id) = svc
            .accounts
            .iter()
            .find(|account| account.email == email)
            .map(|account| account.id.clone())
        else {
            return 0;
        };
        svc.sessions
            .values()
            .filter(|(account, _)| *account == id)
            .count()
    }

    /// Ends every session of the account, as the operator can.
    pub fn end_every_session(&self) {
        self.svc.lock().unwrap().sessions.clear();
    }

    /// Deletes every challenge that waits, as a revocation does: they are then unknown to the service.
    pub fn use_up_approvals(&self) {
        self.svc
            .lock()
            .unwrap()
            .attempts
            .retain(|_, attempt| attempt.wait != Wait::Waiting);
    }

    /// Makes every approval that waits expire, as ten minutes do.
    pub fn expire_approvals(&self) {
        for attempt in self.svc.lock().unwrap().attempts.values_mut() {
            if attempt.wait == Wait::Waiting {
                attempt.wait = Wait::Ended("expired");
            }
        }
    }
}

/// Answers one request.
fn answer(svc: &mut Svc, stem: &str, received: &Received) -> Served {
    let body = &received.body;
    let text = |name: &str| body[name].as_str().unwrap_or_default().to_string();
    match stem {
        "get-health" => Served::Json(
            200,
            json!({ "protocol": 2, "server": reached_at(received), "commit": null }),
        ),
        "post-auth-params" => {
            let email = text("email");
            let kdf = svc
                .accounts
                .iter()
                .find(|account| account.email == email && account.auth_key.is_some())
                .map(|account| account.kdf.clone())
                .unwrap_or_else(|| json!({ "m": 262_144, "t": 3, "p": 4 }));
            Served::Json(200, json!({ "kdf": kdf }))
        }
        "post-auth-register-start" => {
            let email = text("email");
            let handle = random32();
            let code = svc
                .may_register(&email)
                .then(|| svc.mail_to(&email, "register"));
            svc.handles.insert(
                handle.clone(),
                Handle {
                    email,
                    identity: None,
                    code,
                    attempts: 0,
                },
            );
            Served::Json(200, json!({ "handle": handle }))
        }
        "post-auth-register-verify" => {
            let handle = text("handle");
            let code = text("code");
            // Five wrong guesses spend the handle's code, and then the right digits are refused too.
            let Some(row) = svc.handles.get_mut(&handle) else {
                return refuse(403, "invalid_code");
            };
            let right = row.attempts < 5 && row.code.as_deref() == Some(code.as_str());
            if !right {
                row.attempts += 1;
                return refuse(403, "invalid_code");
            }
            let Handle {
                email, identity, ..
            } = svc.handles.remove(&handle).unwrap();
            let grant = random32();
            svc.grants
                .insert(grant.clone(), GrantFor::Register { email, identity });
            Served::Json(200, json!({ "grant": grant, "expires_in": 1800 }))
        }
        "post-auth-register" => register(svc, body),
        "post-auth-login" => {
            let email = text("email");
            let Some(account) = svc
                .accounts
                .iter()
                .find(|account| account.email == email && account.auth_key.is_some())
                .filter(|account| account.auth_key.as_deref() == body["auth_key"].as_str())
                .cloned()
            else {
                return refuse(403, "invalid_credentials");
            };
            svc.mail_to(&email, "login");
            let challenge = random32();
            svc.challenges
                .insert(challenge.clone(), (account.id, "login"));
            Served::Json(200, json!({ "challenge": challenge }))
        }
        "post-auth-login-verify" => {
            let Some((account, _)) = svc.challenges.get(&text("challenge")).cloned() else {
                return refuse(403, "invalid_code");
            };
            let acct = svc.account(&account).unwrap().clone();
            if !svc.code_is(&acct.email, "login", &text("code")) {
                return refuse(403, "invalid_code");
            }
            svc.challenges.remove(&text("challenge"));
            let token = svc.session(&account, &text("name"));
            Served::Json(
                200,
                json!({ "token": token, "account_id": acct.id, "kdf": acct.kdf, "password_slot": acct.password_slot }),
            )
        }
        "post-auth-recover" => {
            let email = text("email");
            let Some(account) = svc
                .accounts
                .iter()
                .find(|account| account.email == email)
                .filter(|account| account.rec_auth == text("rec_auth"))
                .cloned()
            else {
                return refuse(403, "invalid_credentials");
            };
            svc.mail_to(&email, "recover");
            let challenge = random32();
            svc.challenges
                .insert(challenge.clone(), (account.id, "recover"));
            Served::Json(200, json!({ "challenge": challenge }))
        }
        "post-auth-recover-verify" => {
            let Some((account, _)) = svc.challenges.get(&text("challenge")).cloned() else {
                return refuse(403, "invalid_code");
            };
            let acct = svc.account(&account).unwrap().clone();
            if !svc.code_is(&acct.email, "recover", &text("code")) {
                return refuse(403, "invalid_code");
            }
            svc.challenges.remove(&text("challenge"));
            let grant = random32();
            svc.grants
                .insert(grant.clone(), GrantFor::Reset { account });
            Served::Json(
                200,
                json!({ "account_id": acct.id, "recovery_slot": acct.recovery_slot, "grant": grant, "expires_in": 600 }),
            )
        }
        "put-account-password" => password(svc, received),
        "post-auth-logout" | "post-auth-logout-others" => {
            let (Some(account), Some(token)) = (svc.who(received), token_of(received)) else {
                return refuse(401, "unauthenticated");
            };
            if stem == "post-auth-logout" {
                svc.sessions.remove(&token);
            } else {
                svc.end_sessions(&account, Some(&token));
            }
            Served::Json(200, json!({ "status": "ended" }))
        }
        "get-vault" => {
            let Some(account) = svc.who(received) else {
                return refuse(401, "unauthenticated");
            };
            let items: Vec<Value> = svc
                .vault
                .get(&account)
                .map(|items| items.iter().map(Stored::json).collect())
                .unwrap_or_default();
            let acct = svc.account(&account).unwrap();
            Served::Json(
                200,
                json!({
                    "account": { "email": acct.email, "has_password": acct.auth_key.is_some(), "google": acct.google.is_some(), "github": acct.github.is_some() },
                    "items": items,
                }),
            )
        }
        "put-vault-items-uuid" => put_item(svc, received),
        "get-auth-google" => Served::Json(200, json!({ "client_id": svc.google_client })),
        "get-auth-github" => Served::Json(200, json!({ "client_id": svc.github_client })),
        "post-auth-google" => sign_in(svc, body, Provider::Google),
        "post-auth-github" => sign_in(svc, body, Provider::GitHub),
        "post-auth-google-result" | "post-auth-github-result" => oauth_result(svc, body),
        "post-auth-google-recover" | "post-auth-github-recover" => {
            let id = text("challenge");
            let Some(attempt) = svc
                .attempts
                .get(&id)
                .cloned()
                .filter(|attempt| attempt.secret == text("secret"))
            else {
                return refuse(403, "invalid_challenge");
            };
            // Over, whatever the way, it opens nothing; an answer that waits to be taken stays, for the 24 words are another way in.
            if matches!(attempt.wait, Wait::Ended(_)) {
                return refuse(403, "invalid_challenge");
            }
            let acct = svc.account(&attempt.account).unwrap().clone();
            if acct.rec_auth != text("rec_auth") {
                let stored = svc.attempts.get_mut(&id).unwrap();
                stored.tries += 1;
                if stored.tries >= 5 {
                    stored.wait = Wait::Ended("failed");
                }
                return refuse(403, "invalid_credentials");
            }
            svc.attempts.remove(&id);
            let token = svc.session(&acct.id, &attempt.name);
            Served::Json(
                200,
                json!({ "account_id": acct.id, "recovery_slot": acct.recovery_slot, "token": token }),
            )
        }
        "get-auth-approvals" => {
            let Some(account) = svc.who(received) else {
                return refuse(401, "unauthenticated");
            };
            let waiting: Vec<Value> = svc
                .attempts
                .iter()
                // What waits, what was answered, what the new Mac then took (emptied) and what failed are listed until they expire.
                .filter(|(_, attempt)| {
                    attempt.account == account
                        && matches!(
                            attempt.wait,
                            Wait::Waiting
                                | Wait::Answered { .. }
                                | Wait::Ended("failed" | "taken")
                        )
                })
                .map(|(id, attempt)| {
                    json!({ "id": id, "state": match attempt.wait { Wait::Waiting => "waiting", Wait::Answered { .. } => "answered", Wait::Ended(reason) => reason }, "name": attempt.name, "created_at": "2026-11-29T12:00:00+00:00", "expires_at": "2026-11-29T12:10:00+00:00", "mismatch": attempt.mismatch, "tries_left": 5u32.saturating_sub(attempt.tries), "answered_here": attempt.answered_by.is_some() && attempt.answered_by == token_of(received) })
                })
                .collect();
            Served::Json(200, json!({ "approvals": waiting }))
        }
        "put-auth-approvals-id" | "delete-auth-approvals-id" => {
            let Some(account) = svc.who(received) else {
                return refuse(401, "unauthenticated");
            };
            let id = last_segment(received);
            let token = token_of(received);
            let Some(attempt) = svc.attempts.get_mut(&id).filter(|a| a.account == account) else {
                return refuse(404, "not_found");
            };
            // One that failed its five tries has nobody to be late for, and one that was taken is over.
            if matches!(attempt.wait, Wait::Ended("failed" | "taken")) {
                return refuse(404, "not_found");
            }
            if attempt.wait != Wait::Waiting {
                return refuse(409, "already_answered");
            }
            if stem == "delete-auth-approvals-id" {
                attempt.wait = Wait::Ended("denied");
                return Served::Json(200, json!({ "state": "denied" }));
            }
            attempt.wait = Wait::Answered {
                ciphertext: text("ciphertext"),
                proof_hash: text("proof_hash"),
            };
            attempt.mismatch = false;
            attempt.answered_by = token;
            Served::Json(200, json!({ "state": "answered" }))
        }
        "put-account-google" | "delete-account-google" => {
            account_identity(svc, stem, received, Provider::Google)
        }
        "put-account-github" | "delete-account-github" => {
            account_identity(svc, stem, received, Provider::GitHub)
        }
        other => panic!("the service has no answer for {other}"),
    }
}

/// Creates an account, or accepts the same request again.
fn register(svc: &mut Svc, body: &Value) -> Served {
    let id = body["account_id"].as_str().unwrap_or_default().to_string();
    if let Some(existing) = svc.account(&id).cloned() {
        let same = existing.rec_auth == body["rec_auth"].as_str().unwrap_or_default();
        if !same {
            return refuse(409, "account_exists");
        }
        let token = svc.session(&id, body["name"].as_str().unwrap_or_default());
        return Served::Json(201, json!({ "account_id": id, "token": token }));
    }
    let grant = body["grant"].as_str().unwrap_or_default().to_string();
    let Some(GrantFor::Register { email, identity }) = svc.grants.get(&grant).cloned() else {
        return refuse(403, "invalid_grant");
    };
    if svc.accounts.iter().any(|account| account.email == email) {
        return refuse(409, "account_exists");
    }
    svc.grants.remove(&grant);
    svc.accounts.push(Acct {
        id: id.clone(),
        email,
        kdf: body["kdf"].clone(),
        auth_key: body["auth_key"].as_str().map(str::to_string),
        password_slot: body["password_slot"].as_str().map(str::to_string),
        rec_auth: body["rec_auth"].as_str().unwrap_or_default().to_string(),
        recovery_slot: body["recovery_slot"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        google: identity
            .clone()
            .filter(|(provider, _)| *provider == Provider::Google)
            .map(|(_, id)| id),
        github: identity
            .filter(|(provider, _)| *provider == Provider::GitHub)
            .map(|(_, id)| id),
    });
    let phrase = &body["phrase_item"];
    svc.vault.entry(id.clone()).or_default().push(Stored {
        id: phrase["id"].as_str().unwrap_or_default().to_string(),
        kind: "phrase".into(),
        revision: phrase["revision"].as_u64().unwrap_or(1),
        deleted: false,
        ciphertext: phrase["ciphertext"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    });
    let token = svc.session(&id, body["name"].as_str().unwrap_or_default());
    Served::Json(201, json!({ "account_id": id, "token": token }))
}

/// Changes a password with a recovery grant, or with a session that proves the current one; every session ends, a new one comes back, and a password that is replaced ends the Google and GitHub connections.
fn password(svc: &mut Svc, received: &Received) -> Served {
    let body = &received.body;
    let account = if let Some(grant) = body["grant"].as_str() {
        match svc.grants.remove(grant) {
            Some(GrantFor::Reset { account }) => account,
            _ => return refuse(403, "invalid_grant"),
        }
    } else {
        let Some(account) = svc.who(received) else {
            return refuse(401, "unauthenticated");
        };
        let acct = svc.account(&account).unwrap();
        if acct.auth_key.is_none() || acct.auth_key.as_deref() != body["current_auth_key"].as_str()
        {
            return refuse(403, "invalid_credentials");
        }
        account
    };
    let acct = svc.account_mut(&account).unwrap();
    // Replacing a password ends the connections; setting the first one leaves them.
    if acct.auth_key.is_some() {
        acct.google = None;
        acct.github = None;
    }
    acct.kdf = body["kdf"].clone();
    acct.auth_key = body["auth_key"].as_str().map(str::to_string);
    acct.password_slot = body["password_slot"].as_str().map(str::to_string);
    svc.end_sessions(&account, None);
    svc.end_attempts(&account);
    let token = svc.session(&account, body["name"].as_str().unwrap_or_default());
    Served::Json(200, json!({ "token": token }))
}

/// Writes an item if its precondition holds, as the contract describes.
fn put_item(svc: &mut Svc, received: &Received) -> Served {
    let Some(account) = svc.who(received) else {
        return refuse(401, "unauthenticated");
    };
    let id = last_segment(received);
    let body = &received.body;
    let kind = body["kind"].as_str().unwrap_or_default().to_string();
    let revision = body["revision"].as_u64().unwrap_or(0);
    let deleted = body["deleted"].as_bool().unwrap_or(false);
    let items = svc.vault.entry(account).or_default();
    let current = items.iter().position(|item| item.id == id);
    let create = received.header("if-none-match") == Some("*");
    let precondition: Option<u64> = received.header("if-match").and_then(|v| v.parse().ok());
    match (create, precondition, current) {
        (false, None, _) => return refuse(422, "precondition_required"),
        (true, _, Some(at)) => {
            return Served::Json(
                412,
                json!({ "error": "revision_conflict", "item": items[at].json() }),
            );
        }
        (false, Some(_), None) => return refuse(404, "not_found"),
        (false, Some(expected), Some(at)) if items[at].revision != expected => {
            return Served::Json(
                412,
                json!({ "error": "revision_conflict", "item": items[at].json() }),
            );
        }
        _ => {}
    }
    if kind == "phrase" && create {
        return refuse(409, "phrase_exists");
    }
    if let Some(at) = current
        && revision <= items[at].revision
    {
        return refuse(422, "revision_not_higher");
    }
    if kind == "storage"
        && !deleted
        && items
            .iter()
            .any(|item| item.kind == "storage" && !item.deleted && item.id != id)
    {
        return refuse(409, "storage_limit");
    }
    let stored = Stored {
        id,
        kind,
        revision,
        deleted,
        ciphertext: body["ciphertext"].as_str().unwrap_or_default().to_string(),
    };
    let json = stored.json();
    match current {
        Some(at) => {
            items[at] = stored;
            Served::Json(200, json!({ "item": json }))
        }
        None => {
            items.push(stored);
            Served::Json(201, json!({ "item": json }))
        }
    }
}

/// Redeems a code of `provider`, as the stand-in for its token endpoint lets the service do.
fn sign_in(svc: &mut Svc, body: &Value, provider: Provider) -> Served {
    if svc.client_of(provider).is_none() {
        return refuse(
            404,
            match provider {
                Provider::Google => "google_not_configured",
                Provider::GitHub => "github_not_configured",
            },
        );
    }
    let redirect = body["redirect"].as_str().unwrap_or_default();
    if !redirect.starts_with("http://127.0.0.1:") {
        return refuse(422, "invalid_redirect");
    }
    let code = body["code"].as_str().unwrap_or_default();
    let Some((id, email, vouched)) = svc.codes.remove(&(provider, code.to_string())) else {
        return refuse(
            403,
            match provider {
                Provider::Google => "google_refused",
                Provider::GitHub => "github_refused",
            },
        );
    };
    if provider == Provider::GitHub && email.is_empty() {
        return refuse(403, "github_no_email");
    }
    let name = body["name"].as_str().unwrap_or_default().to_string();
    if let Some(account) = svc.holder(provider, &id).cloned() {
        let challenge = uuid();
        let secret = random32();
        svc.attempts.insert(
            challenge.clone(),
            Attempt {
                secret: secret.clone(),
                account: account.id,
                name,
                wait: Wait::Waiting,
                tries: 0,
                mismatch: false,
                answered_by: None,
            },
        );
        return Served::Json(
            200,
            json!({ "status": "challenge", "challenge": challenge, "secret": secret, "expires_in": 600 }),
        );
    }
    // The provider does not vouch for this address: the answer is the same whatever the service knows of it, and a code goes out only to one that may register.
    if !vouched {
        let handle = random32();
        let code = svc
            .may_register(&email)
            .then(|| svc.mail_to(&email, "register"));
        svc.handles.insert(
            handle.clone(),
            Handle {
                email: email.clone(),
                identity: Some((provider, id)),
                code,
                attempts: 0,
            },
        );
        return Served::Json(
            200,
            json!({ "status": "pending", "handle": handle, "email": email }),
        );
    }
    if svc.accounts.iter().any(|account| account.email == email) {
        return refuse(403, "address_has_account");
    }
    if !(svc.listed.is_empty() || svc.listed.contains(&email)) {
        return refuse(403, "registration_closed");
    }
    let grant = random32();
    svc.grants.insert(
        grant.clone(),
        GrantFor::Register {
            email: email.clone(),
            identity: Some((provider, id)),
        },
    );
    Served::Json(
        200,
        json!({ "status": "registration", "grant": grant, "email": email }),
    )
}

/// What became of a provider's sign-in when its Mac asked.
fn oauth_result(svc: &mut Svc, body: &Value) -> Served {
    let id = body["challenge"].as_str().unwrap_or_default().to_string();
    let secret = body["secret"].as_str().unwrap_or_default();
    let proof = body["appr_auth"].as_str().unwrap_or_default().to_string();
    let Some(attempt) = svc
        .attempts
        .get(&id)
        .cloned()
        .filter(|a| a.secret == secret)
    else {
        return refuse(403, "invalid_challenge");
    };
    let tries_left = |attempt: &Attempt| 5u32.saturating_sub(attempt.tries);
    match attempt.wait {
        Wait::Waiting => Served::Json(
            200,
            json!({ "state": "waiting", "mismatch": attempt.mismatch, "tries_left": tries_left(&attempt) }),
        ),
        // Taken once, it opens nothing again.
        Wait::Ended("taken") => refuse(403, "invalid_challenge"),
        Wait::Ended(reason) => Served::Json(200, json!({ "state": "ended", "reason": reason })),
        Wait::Answered {
            ciphertext,
            proof_hash,
        } => {
            let digest = b64(&Sha256::digest(
                URL_SAFE_NO_PAD.decode(&proof).unwrap_or_default(),
            ));
            let stored = svc.attempts.get_mut(&id).unwrap();
            if digest == proof_hash {
                // Kept, emptied, until its time is up.
                stored.wait = Wait::Ended("taken");
                let token = svc.session(&attempt.account, &attempt.name);
                return Served::Json(
                    200,
                    json!({ "state": "approved", "ciphertext": ciphertext, "token": token, "account_id": attempt.account }),
                );
            }
            // Only the six words set the mismatch, which both Macs say; the answer is discarded and the request waits again.
            stored.tries += 1;
            stored.mismatch = true;
            if stored.tries >= 5 {
                stored.wait = Wait::Ended("failed");
                return Served::Json(200, json!({ "state": "ended", "reason": "failed" }));
            }
            stored.answered_by = None;
            stored.wait = Wait::Waiting;
            Served::Json(
                200,
                json!({ "state": "waiting", "mismatch": true, "tries_left": 5 - stored.tries }),
            )
        }
    }
}

/// Connects or disconnects an identity of `provider`, proving the current password.
fn account_identity(svc: &mut Svc, stem: &str, received: &Received, provider: Provider) -> Served {
    let (connected, not_connected, in_use, refused) = match provider {
        Provider::Google => (
            "google_connected",
            "google_not_connected",
            "google_in_use",
            "google_refused",
        ),
        Provider::GitHub => (
            "github_connected",
            "github_not_connected",
            "github_in_use",
            "github_refused",
        ),
    };
    let Some(account) = svc.who(received) else {
        return refuse(401, "unauthenticated");
    };
    let body = &received.body;
    let mut acct = svc.account(&account).unwrap().clone();
    if acct.auth_key.is_none() || acct.auth_key.as_deref() != body["current_auth_key"].as_str() {
        return refuse(403, "invalid_credentials");
    }
    let held = Svc::identity_mut(&mut acct, provider).is_some();
    if stem.starts_with("delete-") {
        if !held {
            return refuse(409, not_connected);
        }
        *Svc::identity_mut(svc.account_mut(&account).unwrap(), provider) = None;
        svc.end_attempts(&account);
        return Served::Json(200, json!({ "status": "disconnected" }));
    }
    if held {
        return refuse(409, connected);
    }
    let code = body["code"].as_str().unwrap_or_default();
    let Some((id, email, _)) = svc.codes.remove(&(provider, code.to_string())) else {
        return refuse(403, refused);
    };
    if provider == Provider::GitHub && email.is_empty() {
        return refuse(403, "github_no_email");
    }
    if svc.holder(provider, &id).is_some() {
        return refuse(409, in_use);
    }
    *Svc::identity_mut(svc.account_mut(&account).unwrap(), provider) = Some(id);
    Served::Json(200, json!({ "status": "connected" }))
}
