//! The backend's state and operations: the engine, the Keychain item and the flows that join them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use tokio::sync::{Mutex, OnceCell};

use crate::account::{AccountError, Hub};
use crate::awake::Awake;
use crate::connection::{
    self, Connection, ConnectionInput, STORE, SavedConnection, TestResult, is_network,
};
use crate::contents::ZipCache;
use crate::engine::{self, Engine, RcClient, check};
use crate::library::{self, Archive, DropItem, Kind, ManifestCache, NameCheck};
use crate::localfs;
use crate::names;
use crate::preview::{PREVIEW_LIMIT, Previews};
use crate::secrets::Secrets;
use crate::storages::{Item, Storage};
use crate::transfer_list::TransferList;
use crate::transfers::{Emitter, Lock, Queue, UPDATING};
use crate::transfers::{Task, TransferKind};
use crate::upload;
use crate::vault::{self, JoinResult, Stage, VAULT};

/// The error a change of the connection or of the account rejects with while a transfer is queued or running.
pub const BUSY: &str = "busy";

/// The error `delete_archive` rejects with while a transfer of the archive is queued or running.
pub const IN_USE: &str = "in use";

/// The error a command rejects with while the words saved on this Mac do not open the bucket's archive.
pub const WRONG_WORDS: &str = "wrong words";

/// Whether this session has found the saved recovery words to open the bucket's archive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Words {
    /// Not looked at yet this session.
    #[default]
    Unknown,
    /// They open it (or the vault is theirs to repair).
    Fit,
    /// The vault holds data they cannot read.
    Wrong,
}

/// Why saving a connection failed: the account refused it, which the screens read as a code, or the storage or the Mac did, which stays text.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(untagged)]
pub enum SaveFailure {
    /// The account service or the account's own state, as `{ code, retryAfter? }`.
    Account(AccountError),
    /// Everything else: `busy`, `updating`, `not tested`, `account required`, an unreachable storage and the like.
    Storage(String),
}

impl From<String> for SaveFailure {
    /// A failure of the storage or of this Mac.
    fn from(message: String) -> Self {
        Self::Storage(message)
    }
}

impl From<&str> for SaveFailure {
    /// A failure of the storage or of this Mac.
    fn from(message: &str) -> Self {
        Self::Storage(message.to_string())
    }
}

impl From<crate::account::Error> for SaveFailure {
    /// A failure of the account service or of the keys.
    fn from(error: crate::account::Error) -> Self {
        Self::Account(AccountError::from(&error))
    }
}

impl From<AccountError> for SaveFailure {
    /// A failure of the account.
    fn from(error: AccountError) -> Self {
        Self::Account(error)
    }
}

impl PartialEq<&str> for SaveFailure {
    /// Whether the failure is this text, or this code of the account.
    fn eq(&self, other: &&str) -> bool {
        match self {
            Self::Account(error) => error.code == *other,
            Self::Storage(message) => message == other,
        }
    }
}

/// What this session has found out about the saved words, and how often that was reset, so that a check that began before a reset cannot store its answer after it.
#[derive(Default)]
pub(crate) struct WordsVerdict {
    found: Words,
    resets: u64,
}

impl WordsVerdict {
    /// Starts a check: the answer may be stored only while nothing has reset the verdict since.
    fn begin(&self) -> (Words, u64) {
        (self.found, self.resets)
    }

    /// Stores what a check that `began` found, unless the words or the connection changed since; says whether it was stored.
    fn store(&mut self, began: u64, found: Words) -> bool {
        let unchanged = self.resets == began;
        if unchanged {
            self.found = found;
        }
        unchanged
    }

    /// Forgets what was found, or puts a verdict that is known, and makes every check under way stale.
    fn reset(&mut self, to: Words) {
        self.found = to;
        self.resets += 1;
    }
}

/// The error every command that reaches a storage rejects with on a Mac that holds no account.
pub const ACCOUNT_REQUIRED: &str = "account required";

/// The error `save_connection` rejects with for a plain http address the owner has not agreed to.
pub const PLAIN_HTTP: &str = "plain http";

/// The error code a command rejects with when the storage cannot be reached.
pub const UNREACHABLE: &str = "unreachable";

/// A random id for this launch of the app.
fn random_owner() -> String {
    use rand::RngExt;
    format!("{:032x}", rand::rng().random::<u128>())
}

/// How much disk is free where a path lives; tests replace it to run out of room.
pub type FreeSpace = Arc<dyn Fn(&Path) -> std::io::Result<u64> + Send + Sync>;

/// The managed state behind every command: one lazily started rclone, one Keychain item and one queue.
///
/// Cloning shares everything, which is how the queue's worker holds the same backend as the commands.
#[derive(Clone)]
pub struct Backend {
    rclone: PathBuf,
    pub(crate) secrets: Secrets,
    pub(crate) engine: Arc<OnceCell<Engine>>,
    /// The engine that copies into the storage, apart from `engine` so that a copy that does not heed a stop can be ended with it.
    copier: Arc<std::sync::Mutex<Option<Arc<Engine>>>>,
    /// Serialises the flows that read then rewrite the Keychain item, so two calls cannot interleave.
    pub(crate) flow: Arc<Mutex<()>>,
    /// This Mac's side of the account: the flow under way, what the last sync found and the timers.
    pub(crate) account: Arc<Hub>,
    /// The connection that last passed a test, which is the only one a save accepts.
    pub(crate) tested: Arc<std::sync::Mutex<Option<Connection>>>,
    pub(crate) emit: Emitter,
    /// This launch's transfers, as the commands read and clear them; the app wires the one its emitter stamps through.
    pub transfer_list: Arc<TransferList>,
    pub(crate) awake: Arc<Awake>,
    pub(crate) queue: Arc<Queue>,
    /// Held from `begin_update` on, and while a save or a log out runs: no transfer may start, so a restart or a new connection cannot cut one short.
    pub(crate) lock: Arc<std::sync::Mutex<Lock>>,
    /// What this session has found out about the saved words; only a verdict that was reached is kept.
    words: Arc<std::sync::Mutex<WordsVerdict>>,
    /// This launch of the app, written into the markers of the renames it runs.
    pub(crate) owner: Arc<str>,
    /// Held while interrupted renames are finished, so that two listings never work on one at the same time.
    pub(crate) recovering: Arc<Mutex<()>>,
    /// The interrupted renames that could not be settled and that the owner was told of, by the name they rename from.
    pub(crate) unsettled: Arc<std::sync::Mutex<HashMap<String, crate::rename::Unsettled>>>,
    /// How a running rename keeps its marker alive.
    pub(crate) rhythm: crate::rename::Rhythm,
    /// Whether this session has already looked for a lost archive marker.
    pub(crate) markers_checked: Arc<AtomicBool>,
    /// How many times the connection was changed under the engine, so that remotes defined for an older one are defined again.
    /// Only code that holds `flow` may raise it: otherwise Join could check its words against a remote of another connection.
    connection_gen: Arc<AtomicU64>,
    /// The connection the engine's remotes were last defined for.
    remotes_gen: Arc<AtomicU64>,
    /// Held by whoever defines the live remotes, so that a definition made from an older read of the Keychain never lands after a newer one.
    remotes: Arc<tokio::sync::Mutex<()>>,
    pub(crate) zips: Arc<ZipCache>,
    /// The manifests read so far, so a listing re-reads only what changed.
    pub manifests: Arc<ManifestCache>,
    pub(crate) previews: Arc<Previews>,
    pub(crate) preview_root: PathBuf,
    pub(crate) preview_limit: u64,
    /// Where everything in plain on its way lives, a folder for each launch.
    pub(crate) work_root: PathBuf,
    pub(crate) opener: String,
    pub(crate) free_space: FreeSpace,
    /// Every byte requested by range reads, for tests that prove only a small part of a zip is fetched.
    pub range_bytes: Arc<AtomicU64>,
}

/// Turns an rclone failure into a command error, using the shared code for an unreachable storage.
pub(crate) fn failed(error: engine::Error) -> String {
    if is_network(error.message()) {
        UNREACHABLE.to_string()
    } else {
        error.to_string()
    }
}

impl Backend {
    /// Creates the state for the rclone binary at `rclone`; nothing is started until it is needed.
    ///
    /// `emit` receives every transfer's progress, and `awake` is held while the queue is busy.
    pub fn new(rclone: PathBuf, secrets: Secrets, emit: Emitter, awake: Awake) -> Self {
        Self {
            rclone,
            secrets,
            engine: Arc::new(OnceCell::new()),
            copier: Arc::default(),
            flow: Arc::new(Mutex::new(())),
            account: Arc::new(Hub::new()),
            tested: Arc::default(),
            emit,
            transfer_list: Arc::new(TransferList::new(|_| {})),
            awake: Arc::new(awake),
            queue: Arc::new(Queue::new()),
            lock: Arc::default(),
            words: Arc::default(),
            owner: random_owner().into(),
            recovering: Arc::default(),
            unsettled: Arc::default(),
            rhythm: crate::rename::Rhythm::default(),
            markers_checked: Arc::default(),
            connection_gen: Arc::default(),
            remotes_gen: Arc::default(),
            remotes: Arc::default(),
            zips: Arc::default(),
            manifests: Arc::default(),
            previews: Arc::default(),
            preview_root: std::env::temp_dir().join("rckeep-preview"),
            preview_limit: PREVIEW_LIMIT,
            work_root: std::env::temp_dir().join("rckeep-work"),
            free_space: Arc::new(localfs::free_space),
            opener: if cfg!(target_os = "macos") {
                "open"
            } else {
                "xdg-open"
            }
            .to_string(),
            range_bytes: Arc::default(),
        }
    }

    /// Kills the rclone process if one was started and removes the previews and the work folder; the app calls it when it exits.
    pub fn shutdown(&self) {
        if let Some(engine) = self.engine.get() {
            engine.shutdown();
        }
        self.end_copier();
        self.clear_previews();
        let _ = std::fs::remove_dir_all(&self.preview_root);
        let _ = std::fs::remove_dir_all(self.work_root.join(&*self.owner));
    }

    /// This launch's id, as written into the markers of its renames.
    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// Rewrites a running rename's heartbeat every `every` instead of every 30 seconds, which is how tests watch it.
    pub fn with_heartbeat_every(mut self, every: std::time::Duration) -> Self {
        self.rhythm.every = every;
        self
    }

    /// Lets a running rename know nothing of its marker from the last time it saw it, as after a long sleep.
    pub fn with_no_recent_marker(mut self) -> Self {
        self.rhythm.recent_for = std::time::Duration::ZERO;
        self
    }

    /// The hub while it is still this backend's alone, which is when the builders below run.
    fn hub_mut(&mut self) -> &mut Hub {
        Arc::get_mut(&mut self.account).expect("configured before the backend is shared")
    }

    /// Reaches account services with `connect` instead of the system's trust, which is how a test reaches a service with a throwaway authority.
    #[cfg(feature = "test-trust")]
    pub fn with_account_connect(mut self, connect: crate::account::hub::Connect) -> Self {
        self.hub_mut().connect = connect;
        self
    }

    /// Sends the account's events to `events`, by name.
    pub fn with_account_events(mut self, events: crate::account::hub::Events) -> Self {
        self.hub_mut().events = events;
        self
    }

    /// Reads and clears the transfers of `list`, the one the emitter stamps every progress through.
    pub fn with_transfer_list(mut self, list: Arc<TransferList>) -> Self {
        self.transfer_list = list;
        self
    }

    /// Opens addresses with `browser` instead of the system's browser.
    pub fn with_browser(mut self, browser: crate::account::hub::Browser) -> Self {
        self.hub_mut().browser = browser;
        self
    }

    /// Names this Mac to the account.
    pub fn with_mac_name(mut self, name: &str) -> Self {
        self.hub_mut().mac_name = name.into();
        self
    }

    /// Changes how long the account's waits last.
    pub fn with_account_timing(mut self, timing: crate::account::hub::Timing) -> Self {
        self.hub_mut().timing = timing;
        self
    }

    /// Checks, once per session, that the saved recovery words open the bucket's archive.
    ///
    /// Rejects with `wrong words` when the vault holds data they cannot read, before anything is
    /// written to the bucket. A storage that cannot be reached is an error that is not remembered.
    pub async fn ensure_words_fit(&self) -> Result<(), String> {
        // The words may change while the bucket is asked; an answer given for words that are gone is asked for again.
        for attempt in 0..4 {
            let Some(stored) = self.secrets.storage()? else {
                return Ok(());
            };
            if stored.recovery.is_none() {
                return Ok(());
            }
            let (found, began) = self
                .words
                .lock()
                .expect("never held across a panic")
                .begin();
            match found {
                Words::Fit => return Ok(()),
                Words::Wrong => return Err(WRONG_WORDS.into()),
                Words::Unknown => {}
            }
            let client = self.engine().await?.client().clone();
            let fits = vault::words_fit(&client, &stored.connection.bucket)
                .await
                .map_err(failed)?;
            let stored_it = self
                .words
                .lock()
                .expect("never held across a panic")
                .store(began, if fits { Words::Fit } else { Words::Wrong });
            if stored_it || attempt == 3 {
                return if fits {
                    Ok(())
                } else {
                    Err(WRONG_WORDS.into())
                };
            }
        }
        Ok(())
    }

    /// Fails with `wrong words` if this session already found the saved words not to fit; never asks the storage.
    fn ensure_words_not_wrong(&self) -> Result<(), String> {
        match self
            .words
            .lock()
            .expect("never held across a panic")
            .begin()
            .0
        {
            Words::Wrong => Err(WRONG_WORDS.into()),
            _ => Ok(()),
        }
    }

    /// Forgets what this session found out about the saved words, after they or the connection changed.
    pub(crate) fn reset_words(&self, to: Words) {
        self.words
            .lock()
            .expect("never held across a panic")
            .reset(to);
    }

    /// Drops everything cached about the archive `name`, after this Mac changed it.
    pub(crate) fn forget_archive(&self, name: &str) {
        self.zips.forget(name);
        self.manifests.forget(name);
    }

    /// Whether the Mac is being kept awake for the transfers right now.
    pub fn is_awake(&self) -> bool {
        self.awake.is_holding()
    }

    /// The engine that copies into the storage, started on first use, with the saved remotes defined again each time it is handed out.
    pub async fn copier(&self) -> Result<Arc<Engine>, String> {
        let running = self
            .copier
            .lock()
            .expect("never held across a panic")
            .clone();
        let engine = match running {
            Some(engine) => engine,
            None => {
                let started = Engine::start(&self.rclone)
                    .await
                    .map_err(|error| error.to_string())?;
                // The lock is never held across a wait, so that quitting can always take it; a copier started meanwhile is kept.
                self.copier
                    .lock()
                    .expect("never held across a panic")
                    .get_or_insert(Arc::new(started))
                    .clone()
            }
        };
        let stored = self.secrets.storage()?.ok_or("no connection")?;
        self.define_remotes(engine.client(), &stored)
            .await
            .map_err(failed)?;
        Ok(engine)
    }

    /// Ends the copier with every copy it runs and the remotes it holds; the next copy starts a new one.
    pub(crate) fn end_copier(&self) {
        let copier = self
            .copier
            .lock()
            .expect("never held across a panic")
            .take();
        if let Some(engine) = copier {
            engine.shutdown();
        }
    }

    /// The running engine, started on first use with the saved remotes already defined.
    pub async fn engine(&self) -> Result<&Engine, String> {
        let engine = self
            .engine
            .get_or_try_init(|| async {
                // Read before the Keychain is, so that a change made while rclone starts is not taken for one that was defined.
                let wanted = self.connection_gen.load(Ordering::SeqCst);
                let engine = Engine::start(&self.rclone)
                    .await
                    .map_err(|error| error.to_string())?;
                if let Some(stored) = self.secrets.storage()? {
                    self.define_remotes(engine.client(), &stored)
                        .await
                        .map_err(failed)?;
                }
                self.remotes_gen.store(wanted, Ordering::SeqCst);
                Ok::<_, String>(engine)
            })
            .await?;
        self.remotes_follow(engine).await?;
        Ok(engine)
    }

    /// Says that the connection in the Keychain changed, so that the remotes are defined for it, now if the engine runs and else when it is used.
    pub(crate) async fn connection_changed_under_engine(&self) -> Result<(), String> {
        self.connection_gen.fetch_add(1, Ordering::SeqCst);
        match self.engine.get() {
            Some(engine) => self.remotes_follow(engine).await,
            None => Ok(()),
        }
    }

    /// Defines the remotes again for the connection in the Keychain while they were defined for an older one; a failure is the caller's.
    async fn remotes_follow(&self, engine: &Engine) -> Result<(), String> {
        // Nothing to define: nobody waits for a lock that a definition holds.
        if self.remotes_gen.load(Ordering::SeqCst) == self.connection_gen.load(Ordering::SeqCst) {
            return Ok(());
        }
        let _remotes = self.remotes.lock().await;
        loop {
            let wanted = self.connection_gen.load(Ordering::SeqCst);
            if self.remotes_gen.load(Ordering::SeqCst) == wanted {
                return Ok(());
            }
            match self.secrets.storage()? {
                Some(stored) => self
                    .define_remotes(engine.client(), &stored)
                    .await
                    .map_err(failed)?,
                None => {
                    for remote in [STORE, VAULT, connection::PROBE] {
                        let _ = engine.client().delete_remote(remote).await;
                    }
                }
            }
            self.remotes_gen.store(wanted, Ordering::SeqCst);
        }
    }

    /// The saved connection without its secret.
    pub fn saved_connection(&self) -> Result<Option<SavedConnection>, String> {
        Ok(self.secrets.storage()?.map(|stored| {
            let connection = stored.connection;
            SavedConnection {
                plain_http: connection.plain_http(),
                former_words: !stored.former_words.is_empty(),
                address: connection.address,
                bucket: connection.bucket,
                access_key_id: connection.access_key_id,
            }
        }))
    }

    /// Refuses with `account required` on a Mac that holds no account; a session that ended still counts as one.
    pub fn require_account(&self) -> Result<(), String> {
        match self.secrets.load()? {
            Some(item) if item.account.is_some() => Ok(()),
            _ => Err(ACCOUNT_REQUIRED.into()),
        }
    }

    /// Where this Mac stands: Connect until it is signed in and holds the account's storage; only a storage with no words asks the bucket.
    pub async fn stage(&self) -> Result<Stage, String> {
        let item = self.secrets.load()?.unwrap_or_default();
        let (account, stored) = match (item.account, item.storages.into_iter().next()) {
            (Some(account), Some(stored)) => (account, stored),
            _ => return Ok(Stage::Connect),
        };
        if stored.recovery.is_some() {
            return Ok(Stage::Ready);
        }
        match self.stage_from_bucket(&stored, &account.words).await {
            // Unreachable: the screen that adds a storage, which says why when it is tried.
            Err(message) if message == UNREACHABLE => Ok(Stage::Connect),
            other => other,
        }
    }

    /// Runs `work` while no transfer is queued or running and none can be queued.
    ///
    /// Rejects with `busy` while one is, and with `if_updating` while the update lock is held.
    pub(crate) async fn when_idle<T, E: From<String>>(
        &self,
        if_updating: &str,
        work: impl Future<Output = Result<T, E>>,
    ) -> Result<T, E> {
        {
            // Held until the end, so no transfer can be queued halfway through.
            let mut lock = self.lock.lock().expect("never held across a panic");
            if *lock == Lock::Update {
                return Err(if_updating.to_string().into());
            }
            if *lock != Lock::Free || !self.queue.is_empty() {
                return Err(BUSY.to_string().into());
            }
            *lock = Lock::Connection;
        }
        let result = work.await;
        *self.lock.lock().expect("never held across a panic") = Lock::Free;
        result
    }

    /// Forgets the storage and everything this session learnt of it, keeping only `server` in the Keychain item; for a caller that made sure nothing runs.
    pub(crate) async fn forget_connection(&self, server: Option<String>) -> Result<(), String> {
        self.secrets.save(&Item {
            server,
            ..Item::default()
        })?;
        self.connection_gen.fetch_add(1, Ordering::SeqCst);
        if let Some(engine) = self.engine.get() {
            for remote in [STORE, VAULT, connection::PROBE] {
                let _ = engine.client().delete_remote(remote).await;
            }
        }
        self.end_copier();
        self.zips.clear();
        self.manifests.clear();
        self.queue.clear_claims();
        self.unsettled
            .lock()
            .expect("never held across a panic")
            .clear();
        *self.tested.lock().expect("never held across a panic") = None;
        self.reset_words(Words::Unknown);
        self.markers_checked.store(false, Ordering::SeqCst);
        self.clear_previews();
        Ok(())
    }

    /// Tests the four values and remembers them as tested when they work; nothing is saved.
    pub async fn test_connection(&self, input: ConnectionInput) -> Result<TestResult, String> {
        let _flow = self.flow.lock().await;
        let client = self.engine().await?.client();
        let outcome = connection::test(client, &input).await;
        let mut tested = self.tested.lock().expect("never held across a panic");
        match outcome {
            Ok(connection) => {
                *tested = Some(connection);
                Ok(TestResult::Passed)
            }
            Err(failure) => {
                *tested = None;
                Ok(TestResult::Failed(failure))
            }
        }
    }

    /// Saves the values that passed the test inside the account and says where the app goes next.
    ///
    /// A storage is added only to an account that has none: it is stored there and read back before this Mac keeps it. New keys
    /// for the account's storage are saved in the account first. Rejects with `busy` while a transfer is queued or running, with
    /// `updating` while an update is being installed, with `not tested` for values the last test did not pass, with
    /// `account required` on a Mac that is not signed in, with the account's `conflict` for another address or bucket than the
    /// account's storage, and with `plain http` for an address that is not encrypted, not this Mac's own and not the saved one
    /// unless the owner agreed to it (`plain_http_agreed`).
    pub async fn save_connection(
        &self,
        input: ConnectionInput,
        plain_http_agreed: bool,
    ) -> Result<Stage, SaveFailure> {
        // Asked before anything else, and again about the very connection that is saved, which another test may have made meanwhile.
        if let Some(tested) = self.tested_as(&input) {
            Self::refuse_plain_http(&tested, self.secrets.storage()?.as_ref(), plain_http_agreed)?;
        }
        // A Mac that holds no storage yet takes in the account's first, so the account's own bucket is not called a conflict.
        if self
            .secrets
            .load()?
            .is_some_and(|item| item.account.is_some() && item.storages.is_empty())
        {
            let tested = self.tested_as(&input);
            let _ = self.sync_with(None).await;
            // Taking a storage in forgets the last test, which is still the owner's own.
            *self.tested.lock().expect("never held across a panic") = tested;
        }
        let saved = {
            // A sync that listed the account before the storage was added there must not merge after it and call it missing.
            let _gate = self.account.sync_gate.lock().await;
            let _flow = self.flow.lock().await;
            self.when_idle(UPDATING, async {
                let connection = self.tested_as(&input).ok_or("not tested")?;
                let mut item = self.secrets.load()?.unwrap_or_default();
                Self::refuse_plain_http(&connection, item.storages.first(), plain_http_agreed)?;
                let words = item.account.as_ref().ok_or(ACCOUNT_REQUIRED)?.words.clone();
                match item.storages.first() {
                    None => {
                        self.add_to_account(&mut item, connection).await?;
                        self.reset_words(Words::Unknown);
                        self.markers_checked.store(false, Ordering::SeqCst);
                    }
                    Some(held)
                        if held.connection.address == connection.address
                            && held.connection.bucket == connection.bucket =>
                    {
                        self.save_in_account(&mut item, connection).await?;
                    }
                    // An account keeps one storage.
                    Some(_) => return Err(AccountError::new("conflict").into()),
                }
                let stored = item.storages[0].clone();
                self.connection_changed_under_engine().await?;
                self.engine().await?;
                Ok(self.stage_after_connect(&stored, &words).await?)
            })
            .await
        };
        if let Err(failure) = &saved
            && *failure == "conflict"
        {
            // Another Mac may have added the account's storage or changed it: it is taken in, so the screens move to it.
            let _ = self.sync_with(None).await;
        }
        saved
    }

    /// Refuses a plain http address that is not the saved one, unless the owner agreed to it.
    ///
    /// The saved address is the remembered answer: new keys for it are never asked about again.
    fn refuse_plain_http(
        connection: &Connection,
        saved: Option<&Storage>,
        agreed: bool,
    ) -> Result<(), String> {
        let remembered = saved.is_some_and(|saved| saved.connection.address == connection.address);
        if connection.plain_http() && !agreed && !remembered {
            return Err(PLAIN_HTTP.into());
        }
        Ok(())
    }

    /// The connection that was tested last, when it is the one these values are.
    fn tested_as(&self, input: &ConnectionInput) -> Option<Connection> {
        self.tested
            .lock()
            .expect("never held across a panic")
            .clone()
            .filter(|tested| tested.tested_with(input))
    }

    /// Creates the archive in the empty bucket of the account's storage with the account's words, and stores them in the account's item.
    ///
    /// The words reach this Mac's copy only once the account holds them. A try that failed on the way is made again as it was:
    /// a bucket that holds an archive the account's words open is this storage's.
    pub async fn create_archive(&self) -> Result<(), SaveFailure> {
        let _flow = self.flow.lock().await;
        let client = self.engine().await?.client();
        let item = self.secrets.load()?.unwrap_or_default();
        let account = item.account.ok_or(ACCOUNT_REQUIRED)?;
        let stored = item.storages.into_iter().next().ok_or("no connection")?;
        if stored.recovery.is_some() {
            return Err("the archive is already created".into());
        }
        let bucket = &stored.connection.bucket;
        let made: Result<(), SaveFailure> = async {
            {
                let _remotes = self.remotes.lock().await;
                vault::define(client, bucket, &account.words)
                    .await
                    .map_err(failed)?;
            }
            if vault::archive_exists(client, &stored.connection)
                .await
                .map_err(failed)?
            {
                if !vault::words_open_vault(client, bucket)
                    .await
                    .map_err(failed)?
                {
                    return Err("the bucket already holds an archive".into());
                }
            } else {
                vault::initialise(client, bucket).await.map_err(failed)?;
            }
            self.keep_joined_words(&stored, &account.words).await
        }
        .await;
        if made.is_err() {
            let _remotes = self.remotes.lock().await;
            vault::forget(client).await;
        }
        // What the Keychain holds now is what the remotes follow, whatever read of it a definition in flight was made from.
        let _ = self.connection_changed_under_engine().await;
        made?;
        self.reset_words(Words::Fit);
        Ok(())
    }

    /// Opens the bucket's archive with a pasted recovery text, keeping the text only if it opens it and the account stored it.
    pub async fn join_archive(&self, text: String) -> Result<JoinResult, SaveFailure> {
        let _flow = self.flow.lock().await;
        let Some(words) = vault::parse_words(&text) else {
            return Ok(JoinResult::Invalid);
        };
        let client = self.engine().await?.client();
        let stored = self.secrets.storage()?.ok_or("no connection")?;
        let recovery = words.join(" ");
        // The definition is made with the remotes held; the bucket is asked after, so that a bucket that does not answer blocks nobody else.
        {
            let _remotes = self.remotes.lock().await;
            vault::define(client, &stored.connection.bucket, &recovery)
                .await
                .map_err(failed)?;
        }
        match vault::words_open_vault(client, &stored.connection.bucket).await {
            Ok(true) => {
                if let Err(error) = self.keep_joined_words(&stored, &recovery).await {
                    // What was defined to try the words must not outlive them: the remotes are defined again for what the Keychain holds,
                    // which is the old words, or what the account served in the meantime.
                    let _ = self.connection_changed_under_engine().await;
                    return Err(error);
                }
                // The Keychain holds the words now: the remotes follow it, whatever read of it a definition in flight was made from.
                let _ = self.connection_changed_under_engine().await;
                self.reset_words(Words::Fit);
                Ok(JoinResult::Joined)
            }
            Ok(false) => {
                // The words that were tried do not outlive the try: the remotes go back to what the Keychain holds.
                let _ = self.connection_changed_under_engine().await;
                Ok(JoinResult::Mismatch)
            }
            Err(error) => {
                let _ = self.connection_changed_under_engine().await;
                Err(failed(error).into())
            }
        }
    }

    /// Opens the archive with words this storage had before others took their place, when the owner asks for it and one of them does.
    ///
    /// The words are stored in the account's item before this Mac uses them, so this needs the account service.
    pub async fn join_former_words(&self) -> Result<JoinResult, SaveFailure> {
        let _flow = self.flow.lock().await;
        let client = self.engine().await?.client().clone();
        let stored = self.secrets.storage()?.ok_or("no connection")?;
        let mut unknown = false;
        // The newest are the likeliest.
        for words in stored.former_words.iter().rev() {
            match vault::candidate_answer(&client, &stored.connection, words).await {
                vault::Answer::Opens => {
                    // Not under the idle lock: a conflict takes another Mac's change in under it.
                    self.keep_joined_words(&stored, words).await?;
                    // The Keychain holds the words now: the remotes follow it, whatever read of it a definition in flight was made from.
                    let _ = self.connection_changed_under_engine().await;
                    self.reset_words(Words::Fit);
                    return Ok(JoinResult::Joined);
                }
                vault::Answer::Closed => {}
                vault::Answer::Unknown => unknown = true,
            }
        }
        if unknown {
            return Err(UNREACHABLE.to_string().into());
        }
        Ok(JoinResult::Mismatch)
    }

    /// Verifies that the local `local` matches the archive `name` in the vault, without downloading it; of a file, `progress` hears how far
    /// the check has read into it.
    ///
    /// A file archive is compared through a symlink named like the archive, because it is stored under
    /// another name than the original's.
    pub async fn cryptcheck(
        &self,
        local: &Path,
        name: &str,
        kind: Kind,
        progress: impl FnMut(Option<u64>),
    ) -> Result<(), String> {
        let engine = self.engine().await?;
        let stored = self.secrets.storage()?.ok_or("no connection")?;
        let recovery = stored.recovery.ok_or("the archive is not open")?;
        let obscured = engine.client().obscure(&recovery).await.map_err(failed)?;
        let mut env = check::remote_env(STORE, "s3", &stored.connection.params());
        env.extend(check::remote_env(
            VAULT,
            "crypt",
            &vault::params(&stored.connection.bucket, &obscured),
        ));
        if kind == Kind::Folder {
            return check::cryptcheck(
                engine.binary(),
                &env,
                local,
                &format!("{VAULT}:{name}"),
                None,
                None,
                progress,
            )
            .await;
        }
        let folder = self
            .work_folder("check-")
            .map_err(|error| error.to_string())?;
        let original = std::fs::canonicalize(local).map_err(|error| error.to_string())?;
        std::os::unix::fs::symlink(&original, folder.path().join(name))
            .map_err(|error| error.to_string())?;
        check::cryptcheck(
            engine.binary(),
            &env,
            folder.path(),
            &format!("{VAULT}:"),
            Some(name),
            Some(&original),
            progress,
        )
        .await
    }

    /// Lists the verified archives, newest upload first.
    pub async fn list_archives(&self) -> Result<Vec<Archive>, String> {
        self.ensure_words_fit().await?;
        // Listing is the first sign the archive is open, and the moment after any rename: finish one a quit or crash left half done.
        // A storage that cannot be reached is the answer at once; each further call to it would only wait to say so again.
        if let Err(error) = self.recover_pending().await
            && error == UNREACHABLE
        {
            return Err(error);
        }
        if let Err(error) = self.restore_markers().await
            && error == UNREACHABLE
        {
            return Err(error);
        }
        library::list(self.engine().await?.client(), &self.manifests)
            .await
            .map_err(failed)
    }

    /// Deletes an archive's data and manifest, unless a transfer of this Mac holds its name.
    pub async fn delete_archive(&self, name: String) -> Result<(), String> {
        if !names::is_valid(&name) {
            return Err("invalid name".into());
        }
        self.ensure_words_fit().await?;
        // Held for the deletion like a transfer holds it, so none begins with the name meanwhile.
        if !self.queue.claim(&name) {
            return Err(IN_USE.into());
        }
        let deleted = async {
            self.ensure_not_recovering(&[&name]).await?;
            self.forget_archive(&name);
            library::delete(self.engine().await?.client(), &name)
                .await
                .map_err(failed)
        }
        .await;
        self.queue.unclaim(&[&name]);
        deleted
    }

    /// Whether `name` is taken in the vault, by data or by a manifest.
    pub async fn name_taken(&self, name: &str) -> Result<bool, String> {
        library::exists(self.engine().await?.client(), name)
            .await
            .map_err(failed)
    }

    /// Which archive keeps `name` from a new upload: `name` itself, else its twin (`x` and `x.zip` are one name to the owner); `None` when
    /// neither is taken.
    pub async fn taken_by(&self, name: &str) -> Result<Option<String>, String> {
        let twin = names::twin(name);
        let (own, other) = tokio::join!(self.name_taken(name), async {
            match &twin {
                Some(twin) => self.name_taken(twin).await,
                None => Ok(false),
            }
        });
        Ok(if own? {
            Some(name.to_string())
        } else if other? {
            twin
        } else {
            None
        })
    }

    /// Checks a typed name against the rule and the vault, as the archive it will be stored as: `name.zip` when `zip`.
    pub async fn check_name(&self, name: String, zip: bool) -> Result<NameCheck, String> {
        self.ensure_words_fit().await?;
        if !names::is_valid(&name) || (zip && name.contains('.')) {
            return Ok(NameCheck {
                valid: false,
                exists: false,
                taken_by: None,
                replaceable: false,
            });
        }
        let stored = if zip {
            format!("{name}.zip")
        } else {
            name.clone()
        };
        let client = self.engine().await?.client().clone();
        let (taken_by, replaceable) = tokio::join!(
            self.taken_by(&stored),
            library::has_manifest(&client, &stored)
        );
        let taken_by = taken_by?;
        let exists = taken_by.is_some();
        Ok(NameCheck {
            valid: true,
            exists,
            taken_by,
            replaceable: replaceable.map_err(failed)?,
        })
    }

    /// Describes dropped Finder paths: what each is, how big, the name proposed for it and whether it can be zipped.
    pub async fn inspect_drop(&self, paths: Vec<String>) -> Result<Vec<DropItem>, String> {
        let mut items = Vec::new();
        for path in paths {
            let path = PathBuf::from(path);
            let metadata = std::fs::metadata(&path).map_err(|error| error.to_string())?;
            let kind = if metadata.is_dir() {
                Kind::Folder
            } else {
                Kind::File
            };
            let size = upload::blocking_size(&path).await?;
            let original = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            items.push(DropItem {
                proposed_name: names::propose(&original, kind == Kind::Folder),
                can_zip: kind == Kind::Folder
                    && (self.free_space)(&std::env::temp_dir()).is_ok_and(|free| free >= size),
                path: path.to_string_lossy().into_owned(),
                kind,
                size,
            });
        }
        Ok(items)
    }

    /// Queues the download of the archive `name` into `destination`.
    pub fn start_download(&self, name: String, destination: String) -> Result<String, String> {
        self.ensure_not_updating()?;
        // A download only reads, and the archive is listed (and so checked) before it can be asked for.
        self.ensure_words_not_wrong()?;
        if !names::is_valid(&name) {
            return Err("invalid name".into());
        }
        let destination = PathBuf::from(destination);
        if !destination.is_dir() {
            return Err("the destination is not a folder".into());
        }
        self.enqueue(
            TransferKind::Download,
            name.clone(),
            Task::Download { name, destination },
        )
    }

    /// Queues unpacking the zip at `path` next to itself.
    pub fn start_unzip(&self, path: String) -> Result<String, String> {
        self.ensure_not_updating()?;
        let path = PathBuf::from(path);
        if !path.is_file() {
            return Err("the zip does not exist".into());
        }
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.enqueue(TransferKind::Unzip, name, Task::Unzip { path })
    }

    /// Writes the archive marker and check file again if the bucket lost them, once per session.
    ///
    /// Only a Mac that holds the recovery text does it, so later Macs can still join.
    async fn restore_markers(&self) -> Result<(), String> {
        if self.markers_checked.load(Ordering::SeqCst) {
            return Ok(());
        }
        let Some(stored) = self.secrets.storage()? else {
            return Ok(());
        };
        if stored.recovery.is_none() {
            return Ok(());
        }
        let client = self.engine().await?.client().clone();
        vault::restore_markers(&client, &stored.connection)
            .await
            .map_err(failed)?;
        // An unreachable storage returned above, so the next listing tries again.
        self.markers_checked.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// Defines `store`, and `vault` when the recovery text is known, from what is saved. Always both: `vault` is made over the `store` there
    /// is when it is defined, and does not follow a newer one.
    pub(crate) async fn define_remotes(
        &self,
        client: &RcClient,
        stored: &Storage,
    ) -> Result<(), engine::Error> {
        stored.connection.define_as(client, STORE).await?;
        match &stored.recovery {
            Some(recovery) => vault::define(client, &stored.connection.bucket, recovery).await,
            None => {
                // A vault left over from another bucket must not outlive the connection that made it.
                vault::forget(client).await;
                Ok(())
            }
        }
    }

    /// The stage right after a successful connect, asking the bucket when no words are saved.
    async fn stage_after_connect(&self, stored: &Storage, words: &str) -> Result<Stage, String> {
        if stored.recovery.is_some() {
            Ok(Stage::Ready)
        } else {
            self.stage_from_bucket(stored, words).await
        }
    }

    /// Create when the bucket holds no archive, or one the account's `words` open; join otherwise.
    async fn stage_from_bucket(&self, stored: &Storage, words: &str) -> Result<Stage, String> {
        let client = self.engine().await?.client();
        // Encrypted data without its marker is still an archive: never make a new one over it.
        let has = vault::archive_exists(client, &stored.connection)
            .await
            .map_err(failed)?;
        if !has {
            return Ok(Stage::Create);
        }
        // A create that made the archive and could not store the words in the account is finished by making it again.
        Ok(
            match vault::candidate_answer(client, &stored.connection, words).await {
                vault::Answer::Opens => Stage::Create,
                vault::Answer::Closed | vault::Answer::Unknown => Stage::Join,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_found_before_a_reset_is_not_stored_after_it() {
        let mut verdict = WordsVerdict::default();
        let (_, began) = verdict.begin();
        // The words are given while the bucket is asked.
        verdict.reset(Words::Fit);
        assert!(!verdict.store(began, Words::Wrong));
        assert_eq!(verdict.begin().0, Words::Fit);
    }

    #[test]
    fn an_answer_found_with_nothing_changed_is_stored() {
        let mut verdict = WordsVerdict::default();
        let (_, began) = verdict.begin();
        assert!(verdict.store(began, Words::Wrong));
        assert_eq!(verdict.begin().0, Words::Wrong);
        // A later reset makes the stored one forgotten, and the same check cannot be stored again.
        verdict.reset(Words::Unknown);
        assert!(!verdict.store(began, Words::Wrong));
        assert_eq!(verdict.begin().0, Words::Unknown);
    }
}
