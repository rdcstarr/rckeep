//! One Mac of a test: its own Keychain item and backend over the service under test, and the flows a person runs on it.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rand::Rng as _;
use rckeep_lib::account::Client;
use rckeep_lib::account::failure::AccountError;
use rckeep_lib::account::hub::Connect;
use rckeep_lib::account::state::{AccountState, AccountStep, Confirmed};
use rckeep_lib::account::wire::{ItemKind, Token};
use rckeep_lib::awake::Awake;
use rckeep_lib::backend::Backend;
use rckeep_lib::vault::{Stage, WordAnswer};
use serde_json::Value;
use zeroize::Zeroizing;

use super::common::{Log, RawKeychain, rclone};
use super::env::Env;
use super::run::Run;
use super::storage::Storage;

/// The version the test client names, which is the one the built app names.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The longest a call that the service refused for being too frequent is waited out in all.
const THROTTLE_PATIENCE: Duration = Duration::from_secs(25 * 60);

/// A password that passes the floor, made for one account and never reused.
pub fn password() -> String {
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes);
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("e2e-{hex}")
}

/// Wraps a secret as the commands take it.
pub fn secret(text: &str) -> Zeroizing<String> {
    Zeroizing::new(text.to_string())
}

/// Runs a call and, while the service says there were too many, waits as long as it asks and runs it again.
pub async fn patient<T, F, Fut>(mut call: F) -> Result<T, AccountError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, AccountError>>,
{
    let mut waited = Duration::ZERO;
    loop {
        match call().await {
            Err(error) if error.code == "too_many_attempts" && waited < THROTTLE_PATIENCE => {
                let wait = Duration::from_secs(error.retry_after.unwrap_or(60).clamp(1, 700) + 1);
                eprintln!(
                    "the service asked to wait {}s, which is waited",
                    wait.as_secs()
                );
                tokio::time::sleep(wait).await;
                waited += wait;
            }
            other => return other,
        }
    }
}

/// Says what a refused call answered, which is a code and never a secret.
pub fn code_of<T>(result: Result<T, AccountError>) -> &'static str {
    match result {
        Ok(_) => "ok",
        Err(error) => error.code,
    }
}

/// Plays a call that must succeed, saying which one failed and with what code when it does not.
pub fn done<T>(what: &str, result: Result<T, AccountError>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!(
            "{what} was refused with {} (retry after {:?})",
            error.code, error.retry_after
        ),
    }
}

/// The events a Mac emitted, by name and payload.
type Events = Arc<Mutex<Vec<(String, Value)>>>;

/// One Mac: its own Keychain item, its backend over the service, and what it said and opened.
pub struct Mac {
    /// The Keychain item, shared with every backend made over it.
    pub keychain: RawKeychain,
    /// The backend.
    pub backend: Backend,
    /// The events it emitted.
    events: Events,
    /// The addresses it was asked to open in the browser.
    pub opened: Arc<Mutex<Vec<String>>>,
    /// The progress of its transfers.
    pub log: Log,
    /// The service it reaches, for what a test asks the service itself.
    client: Client,
}

/// How a backend reaches the service: trusting the throwaway authority when there is one and the system otherwise.
pub fn connector(env: &Env) -> Connect {
    let authority = env.ca.clone();
    Arc::new(move |address| {
        let authority = authority.clone();
        Box::pin(async move {
            match authority {
                Some(pem) => {
                    Client::connect_trusting(&address, &pem, VERSION, Duration::from_secs(30)).await
                }
                None => Client::connect(&address).await,
            }
        })
    })
}

impl Mac {
    /// A Mac with nothing saved, told where the service is as the owner's own server would be.
    pub async fn new(env: &Env, name: &str) -> Self {
        let keychain = RawKeychain::default();
        let events: Events = Arc::default();
        let opened: Arc<Mutex<Vec<String>>> = Arc::default();
        let log: Log = Arc::default();
        let (sink, seen, transfers) = (events.clone(), opened.clone(), log.clone());
        let backend = Backend::new(
            rclone(),
            keychain.secrets(),
            Arc::new(move |progress| transfers.lock().unwrap().push(progress)),
            Awake::none(),
        )
        .with_account_connect(connector(env))
        .with_account_events(Arc::new(move |name, payload| {
            sink.lock().unwrap().push((name.to_string(), payload));
        }))
        .with_browser(Arc::new(move |address| {
            seen.lock().unwrap().push(address.to_string());
            Ok(())
        }))
        .with_mac_name(name);
        let client = (connector(env))(env.url.clone())
            .await
            .unwrap_or_else(|error| {
                panic!("the service at the given address was not reached: {error}")
            });
        let state = backend.account_set_server(Some(env.url.clone())).await;
        done("telling the Mac where the service is", state);
        Self {
            keychain,
            backend,
            events,
            opened,
            log,
            client,
        }
    }

    /// The Keychain item as JSON, or null when there is none.
    pub fn item(&self) -> Value {
        self.keychain
            .text()
            .map_or(Value::Null, |text| serde_json::from_str(&text).unwrap())
    }

    /// Whether nothing of an account and no storage is on this Mac: at most the server that was chosen is kept.
    pub fn holds_nothing(&self) -> bool {
        let item = self.item();
        item.is_null() || item["account"].is_null() && self.storages().is_empty()
    }

    /// The account part of the Keychain item, or null.
    pub fn account(&self) -> Value {
        self.item()["account"].clone()
    }

    /// The storages of the Keychain item.
    pub fn storages(&self) -> Vec<Value> {
        self.item()["storages"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    /// The state as the screens read it.
    pub fn state(&self) -> AccountState {
        self.backend.account_state().unwrap()
    }

    /// Every event of this name, oldest first.
    pub fn emitted(&self, name: &str) -> Vec<Value> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|(emitted, _)| emitted == name)
            .map(|(_, payload)| payload.clone())
            .collect()
    }

    /// Waits until `check` holds, for up to a minute.
    pub async fn until(&self, what: &str, check: impl Fn(&Mac) -> bool) {
        for _ in 0..600 {
            if check(self) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("never came about: {what}");
    }

    /// This Mac's session token, as it is in the Keychain item.
    pub fn token(&self) -> Token {
        Token::new(
            self.account()["token"]
                .as_str()
                .expect("this Mac is signed in")
                .to_string(),
        )
    }

    /// What the service answers to this Mac's session when it lists the account's items, as the code the screens would read.
    pub async fn session(&self) -> &'static str {
        match self.client.vault(&self.token()).await {
            Ok(_) => "ok",
            Err(error) => AccountError::from(error).code,
        }
    }

    /// How many items the service holds for this Mac's account, and whether one of them is a storage.
    pub async fn items_on_the_service(&self) -> (usize, bool) {
        let vault = self.client.vault(&self.token()).await.unwrap();
        let storage = vault
            .items
            .iter()
            .any(|item| item.kind == ItemKind::Storage && !item.deleted);
        (vault.items.len(), storage)
    }

    /// Creates the account of `email` from the first press to the last, and returns its 24 words.
    pub async fn create_account(&self, run: &Run, email: &str, password: &str) -> String {
        let since = Run::now();
        let step = patient(|| {
            self.backend
                .account_register(email.to_string(), secret(password))
        })
        .await;
        assert_eq!(
            done("asking for the code", step),
            AccountStep::Code {
                email: email.to_string(),
                server: self.client.server().to_string(),
                purpose: rckeep_lib::account::state::Purpose::Register,
                can_resend: true
            }
        );
        let code = run.code(email, &since).await;
        let step = patient(|| self.backend.account_submit_code(code.clone())).await;
        let words = done("the registration code", step);
        let shown = words;
        let words = words_of(&shown);
        let confirmed = done(
            "the three retyped words",
            patient(|| self.backend.account_confirm_words(answers(&shown))).await,
        );
        let Confirmed::Yes(next) = confirmed else {
            panic!("the three retyped words were refused");
        };
        assert_at(&next, Stage::Connect);
        words
    }

    /// Signs `email` in with its password and the mailed code, and says where the app goes next.
    pub async fn sign_in(&self, run: &Run, email: &str, password: &str) -> AccountStep {
        let since = Run::now();
        done(
            "the password",
            patient(|| {
                self.backend
                    .account_sign_in(email.to_string(), secret(password))
            })
            .await,
        );
        let code = run.code(email, &since).await;
        done(
            "the sign-in code",
            patient(|| self.backend.account_submit_code(code.clone())).await,
        )
    }

    /// Connects this Mac, signed in already, to an empty bucket of `storage` and makes the archive with the account's words.
    pub async fn add_storage(&self, storage: &Storage, bucket: &str) {
        let input = storage.input(bucket, 0);
        let tested = self.backend.test_connection(input.clone()).await.unwrap();
        if let rckeep_lib::connection::TestResult::Failed(failure) = &tested {
            panic!("the bucket {bucket} did not pass: {}", failure.detail);
        }
        assert_eq!(
            self.backend.save_connection(input, false).await.unwrap(),
            Stage::Create
        );
        self.backend.create_archive().await.unwrap();
    }

    /// Starts Recover with the account's 24 words and the mailed code, and sets `password`.
    pub async fn recover(
        &self,
        run: &Run,
        email: &str,
        words: &str,
        password: &str,
    ) -> AccountStep {
        let since = Run::now();
        done(
            "the recovery words",
            patient(|| {
                self.backend
                    .account_recover(email.to_string(), secret(words))
            })
            .await,
        );
        let code = run.code(email, &since).await;
        done(
            "the recovery code",
            patient(|| self.backend.account_submit_code(code.clone())).await,
        );
        done(
            "the new password",
            patient(|| self.backend.account_finish_recovery(secret(password))).await,
        )
    }
}

/// Asserts that a secret read from the Keychain item is the one that was expected, saying only what it is when it is not.
pub fn same(what: &str, kept: &Value, expected: &str) {
    assert!(
        kept.as_str() == Some(expected),
        "{what} is not what it should be"
    );
}

/// Which step a step is, without what it carries: its words are secrets that no failure may print.
pub fn kind(step: &AccountStep) -> &'static str {
    match step {
        AccountStep::Code { .. } => "a code step",
        AccountStep::Words { .. } => "a words step",
        AccountStep::NewPassword => "a new-password step",
        AccountStep::Approval { .. } => "an approval step",
        AccountStep::Done { .. } => "a done step",
    }
}

/// Asserts that the step says the app continues at `stage`, naming only the kind of step when it does not.
pub fn assert_at(step: &AccountStep, stage: Stage) {
    assert!(
        matches!(step, AccountStep::Done { stage: got } if *got == stage),
        "expected the app to continue at {stage:?}, but the step was {}",
        kind(step)
    );
}

/// The three of the account's words the screen asks back, retyped as the owner has them on paper.
pub fn answers(step: &AccountStep) -> Vec<WordAnswer> {
    let AccountStep::Words { words } = step else {
        panic!("expected a words step, got {}", kind(step));
    };
    [3, 11, 20]
        .into_iter()
        .map(|index| WordAnswer {
            index,
            word: words[index].clone(),
        })
        .collect()
}

/// The 24 words a Words step shows, as one text.
pub fn words_of(step: &AccountStep) -> String {
    let AccountStep::Words { words } = step else {
        panic!("expected a words step, got {}", kind(step));
    };
    words.join(" ")
}
