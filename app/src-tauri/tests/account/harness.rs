//! What the scenarios share: a Mac with its own Keychain over a service that remembers, accounts made without the slow derivations, and a storage in a bucket.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rckeep_lib::account::flows::NewAccount;
use rckeep_lib::account::hub::Timing;
use rckeep_lib::account::state::{AccountState, AccountStep};
use rckeep_lib::awake::Awake;
use rckeep_lib::backend::Backend;
use rckeep_lib::keys::{AccountKey, ItemContext, RecoveryPhrase, seal_item};
use rckeep_lib::vault::{Stage, WordAnswer};
use serde_json::{Value, json};
use uuid::Uuid;

use super::common::{KEY_ID, Log, RawKeychain, S3Harness, SECRET, rclone};
use super::fake::{Fake, Stored};

/// The address every scenario's owner has.
pub const EMAIL: &str = "owner@example.test";

/// A password that passes the floor.
pub const PASSWORD: &str = "correct-horse-battery-staple-9047";

/// A second password that passes the floor.
pub const OTHER_PASSWORD: &str = "another-long-passphrase-with-words-3821";

/// The revision of a storage once `Mac::add_storage` is done: stored with its connection, then again with the account's words.
pub const MADE: u64 = 2;

/// The events a Mac emitted, by name and payload.
pub type Events = Arc<Mutex<Vec<(String, Value)>>>;

/// The addresses a Mac asked its browser to open.
pub type Opened = Arc<Mutex<Vec<String>>>;

/// Waits that make a scenario take milliseconds and not minutes.
pub fn quick() -> Timing {
    Timing {
        browser_wait: Duration::from_secs(30),
        retry_base: Duration::from_millis(40),
        retry_cap: Duration::from_millis(160),
        idle_every: Duration::from_millis(20),
        google_poll: Duration::from_millis(30),
    }
}

/// One Mac: its own Keychain item, its backend over a service, and what it said and opened.
pub struct Mac {
    /// The Keychain item, shared with every backend made over it.
    pub keychain: RawKeychain,
    /// The backend.
    pub backend: Backend,
    /// The events it emitted.
    pub events: Events,
    /// The addresses it was asked to open in the browser.
    pub opened: Opened,
    /// The progress of its transfers.
    pub log: Log,
}

impl Mac {
    /// A Mac with nothing saved.
    pub async fn new(fake: &Fake, name: &str) -> Self {
        Self::over(fake, name, RawKeychain::default()).await
    }

    /// A Mac started again over a Keychain item that already exists.
    pub async fn over(fake: &Fake, name: &str, keychain: RawKeychain) -> Self {
        Self::over_timed(fake, name, keychain, quick()).await
    }

    /// Like `over`, with the waits `timing` gives.
    pub async fn over_timed(
        fake: &Fake,
        name: &str,
        keychain: RawKeychain,
        timing: Timing,
    ) -> Self {
        let secrets = keychain.secrets();
        Self::over_secrets(fake, name, keychain, secrets, timing).await
    }

    /// A Mac whose browser refuses to open anything, as a system with no browser does.
    pub async fn without_a_browser(fake: &Fake, name: &str) -> Self {
        let keychain = RawKeychain::default();
        let secrets = keychain.secrets();
        Self::built(fake, name, keychain, secrets, quick(), false).await
    }

    /// Like `over_timed`, reading and writing the Keychain item through `secrets`, which may be one that fails.
    pub async fn over_secrets(
        fake: &Fake,
        name: &str,
        keychain: RawKeychain,
        secrets: rckeep_lib::secrets::Secrets,
        timing: Timing,
    ) -> Self {
        Self::built(fake, name, keychain, secrets, timing, true).await
    }

    /// The Mac itself, with a browser that opens addresses or one that cannot.
    async fn built(
        fake: &Fake,
        name: &str,
        keychain: RawKeychain,
        secrets: rckeep_lib::secrets::Secrets,
        timing: Timing,
        browser_opens: bool,
    ) -> Self {
        let events: Events = Arc::default();
        let opened: Opened = Arc::default();
        let sink = events.clone();
        let seen = opened.clone();
        let log: Log = Arc::default();
        let transfers = log.clone();
        let backend = Backend::new(
            rclone(),
            secrets,
            Arc::new(move |progress| transfers.lock().unwrap().push(progress)),
            Awake::none(),
        )
        .with_account_connect(fake.connect())
        .with_account_events(Arc::new(move |name, payload| {
            sink.lock().unwrap().push((name.to_string(), payload));
        }))
        .with_browser(Arc::new(move |address| {
            seen.lock().unwrap().push(address.to_string());
            if browser_opens {
                Ok(())
            } else {
                Err(std::io::Error::other("no browser"))
            }
        }))
        .with_mac_name(name)
        .with_account_timing(timing);
        // A Mac without an account is told where the service is, as the owner's own server would be; one with an account knows.
        let _ = backend.account_set_server(Some(fake.base())).await;
        Self {
            keychain,
            backend,
            events,
            opened,
            log,
        }
    }

    /// The same Mac after the app was quit and opened again.
    pub async fn restarted(&self, fake: &Fake, name: &str) -> Self {
        self.backend.shutdown();
        Self::over(fake, name, self.keychain.clone()).await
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
        item.is_null()
            || item["account"].is_null() && self.storages().is_empty() && item["removed"].is_null()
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

    /// Waits until `check` holds, for up to ten seconds.
    pub async fn until(&self, what: &str, check: impl Fn(&Mac) -> bool) {
        for _ in 0..500 {
            if check(self) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("never came about: {what}");
    }

    /// Signs this Mac in to `owner` without the slow derivations, as a Mac that signed in earlier is.
    pub fn sign_in_as(&self, fake: &Fake, owner: &Owner) {
        let token = fake.open_session(&owner.email, "Seeded Mac");
        self.seed(&owner.account_part(fake, &token), None);
    }

    /// Plays the browser: brings `code` back to the listener of the address this Mac opened last, as Google's redirect does.
    pub async fn browser_returns(&self, code: &str) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for _ in 0..500 {
            let last = self.opened.lock().unwrap().last().cloned();
            if let Some(address) = last {
                let url = reqwest::Url::parse(&address).unwrap();
                let query = |name: &str| {
                    url.query_pairs()
                        .find(|(key, _)| key == name)
                        .unwrap()
                        .1
                        .into_owned()
                };
                let port = reqwest::Url::parse(&query("redirect_uri"))
                    .unwrap()
                    .port()
                    .unwrap();
                let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
                    .await
                    .unwrap();
                let request = format!(
                    "GET /callback?code={code}&state={} HTTP/1.1\r\n\r\n",
                    query("state")
                );
                stream.write_all(request.as_bytes()).await.unwrap();
                let mut answer = Vec::new();
                let _ = stream.read_to_end(&mut answer).await;
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the browser was never opened");
    }

    /// Writes the Keychain item: an account part and storages as they are given.
    pub fn seed(&self, account: &Value, storages: Option<Vec<Value>>) {
        let mut item = self.item();
        if item.is_null() {
            item = json!({ "version": 2, "storages": [] });
        }
        item["account"] = account.clone();
        // An account remembers its own server, as it does once somebody signed in.
        item.as_object_mut().unwrap().remove("server");
        if let Some(storages) = storages {
            item["storages"] = Value::Array(storages);
        }
        self.keychain.put(&item.to_string());
    }
}

/// An account made on a service, with the keys its Macs would hold.
pub struct Owner {
    /// The address.
    pub email: String,
    /// The account's id.
    pub account_id: Uuid,
    /// The account key.
    pub key: [u8; 32],
    /// The account's 24 words.
    pub words: String,
}

impl Owner {
    /// The account part of a Keychain item for a session `token`.
    pub fn account_part(&self, fake: &Fake, token: &str) -> Value {
        json!({
            "server": fake.base(),
            "email": self.email,
            "accountId": self.account_id.to_string(),
            "token": token,
            "ak": self.key.iter().map(|byte| format!("{byte:02x}")).collect::<String>(),
            "words": self.words,
            "googleConnected": false,
        })
    }

    /// Seals a storage item the way the app does: the connection and the words as JSON under the account key.
    pub fn seal(&self, id: Uuid, revision: u64, connection: &Value, recovery: &str) -> Stored {
        let mut payload = connection.clone();
        payload["recovery"] = json!(recovery);
        self.seal_payload(id, revision, false, &payload)
    }

    /// Seals the removal of a storage.
    pub fn seal_removal(&self, id: Uuid, revision: u64) -> Stored {
        self.seal_payload(id, revision, true, &json!({ "removed": true }))
    }

    /// Seals any content as an item.
    pub fn seal_payload(&self, id: Uuid, revision: u64, deleted: bool, payload: &Value) -> Stored {
        let context = ItemContext {
            account_id: self.account_id,
            item_id: id,
            kind: "storage",
            revision,
        };
        let sealed = seal_item(
            &AccountKey::from_bytes(self.key).item_key(),
            &context,
            payload.to_string().as_bytes(),
        )
        .unwrap();
        Stored {
            id: id.hyphenated().to_string(),
            kind: "storage".into(),
            revision,
            deleted,
            ciphertext: URL_SAFE_NO_PAD.encode(sealed),
        }
    }
}

impl Fake {
    /// Makes an account without a password, which costs no key derivation, and returns what its Macs would hold.
    pub async fn open_account(&self, email: &str) -> Owner {
        let client = self.client().await.unwrap();
        let handle = client.register_start(email).await.unwrap();
        let granted = client
            .register_verify(&handle, &self.code(email, "register"))
            .await
            .unwrap();
        let phrase = RecoveryPhrase::generate().unwrap();
        let words = phrase.text().to_string();
        let account = NewAccount::without_password(client.server(), phrase).unwrap();
        let registered = account
            .submit(&client, &granted.grant, "First")
            .await
            .unwrap();
        let (signed, _) = account.accepted(registered).unwrap();
        Owner {
            email: email.to_string(),
            account_id: signed.account_id,
            key: *signed.account_key.as_bytes(),
            words,
        }
    }
}

impl Mac {
    /// Connects this Mac, signed in already, to an empty bucket of the harness and makes its archive with the account's words.
    pub async fn add_storage(&self, harness: &S3Harness, bucket: &str) {
        harness.create_bucket(bucket);
        let input = harness.input(bucket);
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
}

/// Makes the account of `owner` serve `connection` as its one storage, stored once and without words, and puts that storage in `keychain` under a session of its own.
pub fn seed_bare_storage(fake: &Fake, owner: &Owner, keychain: &RawKeychain, connection: &Value) {
    let id = Uuid::parse_str("a1a1a1a1-a1a1-4a1a-8a1a-a1a1a1a1a1a1").unwrap();
    let served = owner.seal_payload(id, 1, false, connection);
    let mut items: Vec<_> = fake
        .vault(&owner.email)
        .into_iter()
        .filter(|item| item.kind == "phrase")
        .collect();
    items.push(served.clone());
    fake.restore_vault(&owner.email, items);
    let token = fake.open_session(&owner.email, "Mac");
    let hash =
        rckeep_lib::storages::content_hash(&URL_SAFE_NO_PAD.decode(&served.ciphertext).unwrap());
    keychain.put(
        &json!({
            "version": 2,
            "account": owner.account_part(fake, &token),
            "storages": [{
                "id": id.to_string(), "revision": 1, "hash": hash,
                "connection": connection,
            }],
        })
        .to_string(),
    );
}

/// An account with one storage in `shelf`, made on a first Mac and held by a second one too.
pub struct Pair {
    pub fake: Fake,
    pub harness: S3Harness,
    pub owner: Owner,
    pub a: Mac,
    pub b: Mac,
}

/// Starts a service and a bucket, makes the account's first storage on one Mac, and lets a second Mac take it in.
pub async fn pair() -> Pair {
    let fake = Fake::start().await;
    let harness = S3Harness::start(false).await;
    let owner = fake.open_account(EMAIL).await;
    // The served buckets are listed once, so the one a scenario may add later exists before anybody looks.
    harness.create_bucket("elsewhere");
    let a = Mac::new(&fake, "A").await;
    a.sign_in_as(&fake, &owner);
    a.add_storage(&harness, "shelf").await;
    let b = Mac::new(&fake, "B").await;
    b.sign_in_as(&fake, &owner);
    b.backend.sync_account().await.unwrap();
    Pair {
        fake,
        harness,
        owner,
        a,
        b,
    }
}

/// The id of the storage item the service holds.
pub fn storage_id(fake: &Fake) -> Uuid {
    let items = fake.vault(EMAIL);
    let item = items.iter().find(|item| item.kind == "storage").unwrap();
    Uuid::parse_str(&item.id).unwrap()
}

/// The connection of the storage the S3 harness serves, as the item holds it.
pub fn connection(address: &str, bucket: &str) -> Value {
    json!({
        "address": address, "bucket": bucket, "accessKeyId": KEY_ID,
        "secretKey": SECRET, "region": "us-east-1",
    })
}

/// 24 words nobody's account holds.
pub fn fresh_words() -> String {
    RecoveryPhrase::generate().unwrap().text().to_string()
}

/// Three of the 24 words shown, retyped as the screen does.
pub fn answers(step: &AccountStep) -> Vec<WordAnswer> {
    let AccountStep::Words { words } = step else {
        panic!("not a words step: {step:?}");
    };
    [3, 11, 20]
        .into_iter()
        .map(|index| WordAnswer {
            index,
            word: words[index].clone(),
        })
        .collect()
}

/// Whether a step says the Mac continues at `stage`.
pub fn is_done(step: &AccountStep, stage: Stage) -> bool {
    matches!(step, AccountStep::Done { stage: got } if *got == stage)
}

impl Owner {
    /// The content of a storage item of the service, opened with this account's key.
    pub fn open(&self, item: &Stored) -> Value {
        let context = ItemContext {
            account_id: self.account_id,
            item_id: Uuid::parse_str(&item.id).unwrap(),
            kind: "storage",
            revision: item.revision,
        };
        let sealed = URL_SAFE_NO_PAD.decode(&item.ciphertext).unwrap();
        let plain = rckeep_lib::keys::open_item(
            &AccountKey::from_bytes(self.key).item_key(),
            &context,
            &sealed,
        )
        .unwrap();
        serde_json::from_slice(&plain).unwrap()
    }
}

/// The storage items the service holds for the account of `EMAIL` that are not removals.
pub fn live_storages(fake: &Fake) -> Vec<Stored> {
    fake.vault(EMAIL)
        .into_iter()
        .filter(|item| item.kind == "storage" && !item.deleted)
        .collect()
}
