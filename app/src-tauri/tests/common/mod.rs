//! Shared test harness: a local S3 endpoint served by the same rclone binary the app bundles.

#![allow(dead_code)]

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use keyring::credential::CredentialApi;
use keyring::mock::MockCredential;
use keyring::{Entry, Error as KeyringError};
use rckeep_lib::awake::Awake;
use rckeep_lib::backend::Backend;
use rckeep_lib::connection::{Connection, ConnectionInput, Failure, TestResult};
use rckeep_lib::library::{Kind, Manifest};
use rckeep_lib::secrets::Secrets;
use rckeep_lib::storages::{Account, Item, Storage};
use rckeep_lib::transfers::{Step, TransferProgress};
use rckeep_lib::upload::UploadRequest;
use tempfile::TempDir;

/// The access key id the harness accepts.
pub const KEY_ID: &str = "harness-key-id";

/// The secret key the harness accepts.
pub const SECRET: &str = "harness-secret-key-0123456789";

/// The pinned rclone sidecar installed by `npm run fetch-rclone`, for the machine the tests run on.
pub fn rclone() -> PathBuf {
    let triple = if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            "aarch64-apple-darwin"
        } else {
            "x86_64-apple-darwin"
        }
    } else {
        "x86_64-unknown-linux-gnu"
    };
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("binaries/rclone-{triple}"));
    assert!(path.exists(), "run `npm run fetch-rclone` first: {path:?}");
    path
}

/// A free loopback port.
pub fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// An S3 endpoint over a temporary directory whose subdirectories are buckets; dies with the value.
pub struct S3Harness {
    dir: TempDir,
    child: Child,
    /// The endpoint address, `http://127.0.0.1:<port>`.
    pub address: String,
}

impl S3Harness {
    /// Starts `rclone serve s3` accepting only the harness key, optionally refusing every write.
    ///
    /// A free port is only free until somebody takes it, as other tests start servers too, so a server that could not bind is started again on another.
    pub async fn start(read_only: bool) -> Self {
        Self::start_with(if read_only { &["--read-only"] } else { &[] }).await
    }

    /// Like `start`, with more flags for `rclone serve s3`.
    pub async fn start_with(flags: &[&str]) -> Self {
        let dir = TempDir::new().unwrap();
        for _ in 0..10 {
            let port = free_port();
            let mut command = Command::new(rclone());
            command
                .args(["serve", "s3"])
                .arg(dir.path())
                .args(["--addr", &format!("127.0.0.1:{port}")])
                .args(["--auth-key", &format!("{KEY_ID},{SECRET}")])
                .args(["--config", ""])
                .args(flags)
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let mut child = command.spawn().unwrap();
            for _ in 0..100 {
                if child.try_wait().unwrap().is_some() {
                    break;
                }
                if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                    // Somebody else's server answers too, so a server that fails to bind must have the time to say so.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    if child.try_wait().unwrap().is_some() {
                        break;
                    }
                    return Self {
                        dir,
                        child,
                        address: format!("http://127.0.0.1:{port}"),
                    };
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        panic!("rclone serve s3 could not be started");
    }

    /// Creates the bucket `name` and returns its directory on disk.
    pub fn create_bucket(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    /// The four values that connect to `bucket` with the harness key.
    pub fn input(&self, bucket: &str) -> ConnectionInput {
        ConnectionInput {
            address: self.address.clone(),
            bucket: bucket.to_string(),
            access_key_id: KEY_ID.to_string(),
            secret_key: SECRET.to_string(),
        }
    }
}

impl Drop for S3Harness {
    /// Stops the served endpoint.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// What testing and then saving a connection came to, as the connection form sees it.
pub enum ConnectResult {
    /// The test passed and the connection is saved; the app continues at this stage.
    Connected(rckeep_lib::vault::Stage),
    /// The test failed and nothing was saved.
    Failed(Failure),
}

/// Whether the answer of `config/listremotes` holds a definition of the remote the app calls `name`: each has a name of its own, `name-3`.
pub fn has_remote(answer: &serde_json::Value, name: &str) -> bool {
    answer["remotes"].as_array().unwrap().iter().any(|remote| {
        remote
            .as_str()
            .unwrap()
            .strip_prefix(name)
            .is_some_and(|rest| {
                rest.strip_prefix('-')
                    .is_some_and(|number| number.parse::<u64>().is_ok())
            })
    })
}

/// Tests `input` and, when it passes, saves it, the way the connection form does.
///
/// Saving happens inside an account, so the Mac behind `backend` must be signed in to a service that answers.
pub async fn connect(backend: &Backend, input: ConnectionInput) -> ConnectResult {
    match backend.test_connection(input.clone()).await.unwrap() {
        TestResult::Failed(failure) => ConnectResult::Failed(failure),
        TestResult::Passed => {
            ConnectResult::Connected(backend.save_connection(input, false).await.unwrap())
        }
    }
}

/// A Keychain item backed by keyring's in-memory mock store.
pub fn mock_secrets() -> Secrets {
    Secrets::with_entry(Entry::new_with_credential(Box::new(
        MockCredential::default(),
    )))
}

/// An in-memory Keychain credential whose stored text a test can read and write directly.
#[derive(Clone, Default)]
pub struct RawKeychain(Arc<Mutex<Option<String>>>);

impl RawKeychain {
    /// A Keychain item over this credential, which shares its text with every clone.
    pub fn secrets(&self) -> Secrets {
        Secrets::with_entry(Entry::new_with_credential(Box::new(self.clone())))
    }

    /// The text stored in the item, or `None` when there is none.
    pub fn text(&self) -> Option<String> {
        self.0.lock().unwrap().clone()
    }

    /// Stores `text` as the item, as another version of the app would have.
    pub fn put(&self, text: &str) {
        *self.0.lock().unwrap() = Some(text.to_string());
    }
}

/// A Keychain item holding what `secrets` holds without its account part, or with a session-less one when `signed_in`.
pub fn keychain_like(secrets: &Secrets, signed_in: bool) -> RawKeychain {
    let text = secrets.load().unwrap().unwrap().to_json().unwrap();
    let mut item: serde_json::Value = serde_json::from_str(&text).unwrap();
    let words = item["storages"][0]["recovery"].clone();
    let object = item.as_object_mut().unwrap();
    object.remove("account");
    if signed_in {
        // An account remembers its own server, and a session that ended has no token.
        object.remove("server");
        object.insert(
            "account".into(),
            serde_json::json!({
                "server": "https://127.0.0.1:9",
                "email": "owner@example.com",
                "accountId": "0b6e4d2a-5a4f-4c1e-9d3b-7a8e1f2c3d4e",
                "ak": "ab".repeat(32),
                "words": words,
            }),
        );
    }
    let keychain = RawKeychain::default();
    keychain.put(&item.to_string());
    keychain
}

/// A Keychain credential over the same text as a `RawKeychain` that stops working from its `n`th write on, as the app does when it dies there.
struct Dying {
    inner: RawKeychain,
    writes: Arc<std::sync::atomic::AtomicUsize>,
    from: usize,
}

impl Dying {
    /// Counts one write and says whether the app is still alive for it.
    fn alive(&self) -> keyring::Result<()> {
        let n = self
            .writes
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        if n >= self.from {
            return Err(KeyringError::NoStorageAccess("the app died here".into()));
        }
        Ok(())
    }
}

impl CredentialApi for Dying {
    /// Stores the secret unless the app died before this write.
    fn set_secret(&self, secret: &[u8]) -> keyring::Result<()> {
        self.alive()?;
        self.inner.set_secret(secret)
    }

    /// Reads what was stored.
    fn get_secret(&self) -> keyring::Result<Vec<u8>> {
        self.inner.get_secret()
    }

    /// Deletes what was stored unless the app died before this write.
    fn delete_credential(&self) -> keyring::Result<()> {
        self.alive()?;
        self.inner.delete_credential()
    }

    /// This credential as `Any`.
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

impl RawKeychain {
    /// A Keychain item over this text whose writes stop working from the `n`th on, and how many writes were tried.
    pub fn dying_at(&self, n: usize) -> (Secrets, Arc<std::sync::atomic::AtomicUsize>) {
        let writes: Arc<std::sync::atomic::AtomicUsize> = Arc::default();
        let credential = Dying {
            inner: self.clone(),
            writes: writes.clone(),
            from: n,
        };
        (
            Secrets::with_entry(Entry::new_with_credential(Box::new(credential))),
            writes,
        )
    }
}

impl CredentialApi for RawKeychain {
    /// Stores the secret as text.
    fn set_secret(&self, secret: &[u8]) -> keyring::Result<()> {
        *self.0.lock().unwrap() = Some(String::from_utf8(secret.to_vec()).unwrap());
        Ok(())
    }

    /// Reads the stored text, or says there is no entry.
    fn get_secret(&self) -> keyring::Result<Vec<u8>> {
        self.text()
            .map(String::into_bytes)
            .ok_or(KeyringError::NoEntry)
    }

    /// Forgets the stored text, or says there is no entry.
    fn delete_credential(&self) -> keyring::Result<()> {
        self.0
            .lock()
            .unwrap()
            .take()
            .map(|_| ())
            .ok_or(KeyringError::NoEntry)
    }

    /// This credential as `Any`.
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// A backend over the pinned rclone and the given Keychain item, whose progress events go nowhere.
pub fn backend(secrets: &Secrets) -> Backend {
    Backend::new(rclone(), secrets.clone(), Arc::new(|_| {}), Awake::none())
}

/// Every progress event a backend emitted, in order.
pub type Log = Arc<Mutex<Vec<TransferProgress>>>;

/// A backend that records its events in the returned log and calls `on_event` first for each one.
pub fn backend_logging(
    secrets: &Secrets,
    awake: Awake,
    on_event: impl Fn(&TransferProgress) + Send + Sync + 'static,
) -> (Backend, Log) {
    let log: Log = Arc::default();
    let sink = log.clone();
    let emit = Arc::new(move |event: TransferProgress| {
        on_event(&event);
        sink.lock().unwrap().push(event);
    });
    (Backend::new(rclone(), secrets.clone(), emit, awake), log)
}

/// Limits how fast `backend` sends and receives, through the engine that copies into the storage too; `"off"` lifts the limit.
pub async fn throttle(backend: &Backend, rate: &str) {
    let engines = [
        backend.engine().await.unwrap().client().clone(),
        backend.copier().await.unwrap().client().clone(),
    ];
    for client in engines {
        client
            .call("core/bwlimit", serde_json::json!({ "rate": rate }))
            .await
            .unwrap();
    }
}

/// Waits until the transfer `id` has ended and returns its events.
pub async fn ended(log: &Log, id: &str) -> Vec<TransferProgress> {
    ended_within(log, id, 30).await
}

/// Like `ended`, but waits up to `seconds` for a slow transfer.
pub async fn ended_within(log: &Log, id: &str, seconds: u64) -> Vec<TransferProgress> {
    for _ in 0..seconds * 20 {
        let events: Vec<_> = log
            .lock()
            .unwrap()
            .iter()
            .filter(|event| event.id == id)
            .cloned()
            .collect();
        if events
            .iter()
            .any(|event| matches!(event.step, Step::Done | Step::Failed | Step::Cancelled))
        {
            return events;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("transfer {id} did not end");
}

/// Asserts that the events of one finished transfer fill its bar once: the percent never goes down, every event after the wait carries the
/// item's `size`, and the transfer ends full.
pub fn assert_fills_once(events: &[TransferProgress], size: u64) {
    assert!(
        events
            .windows(2)
            .all(|pair| pair[0].percent <= pair[1].percent),
        "{events:?}"
    );
    assert!(
        events
            .iter()
            .filter(|event| event.step != Step::Queued)
            .all(|event| event.size == size),
        "{events:?}"
    );
    let last = events.last().unwrap();
    assert_eq!((last.step, last.percent), (Step::Done, 100), "{events:?}");
}

/// Uploads `content` as `name` inside the archive `folder` through the vault, returning the source folder.
pub async fn put(backend: &Backend, folder: &str, name: &str, content: &str) -> TempDir {
    let source = TempDir::new().unwrap();
    std::fs::write(source.path().join(name), content).unwrap();
    let job = backend
        .engine()
        .await
        .unwrap()
        .client()
        .start_job(
            "sync/copy",
            serde_json::json!({ "srcFs": source.path(), "dstFs": format!("vault:{folder}") }),
        )
        .await
        .unwrap();
    assert!(matches!(
        job.wait(|_| {}).await.unwrap(),
        rckeep_lib::engine::jobs::JobOutcome::Done(_)
    ));
    source
}

/// Asserts that two folders hold the same files with the same bytes.
pub fn assert_same_tree(left: &Path, right: &Path) {
    let relative = |root: &Path| {
        let mut files: Vec<_> = files_under(root)
            .into_iter()
            .map(|file| file.strip_prefix(root).unwrap().to_path_buf())
            .collect();
        files.sort();
        files
    };
    let files = relative(left);
    assert_eq!(files, relative(right));
    for file in files {
        assert!(
            std::fs::read(left.join(&file)).unwrap() == std::fs::read(right.join(&file)).unwrap(),
            "{file:?} differs"
        );
    }
}

/// Every file under `dir`, recursively.
pub fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in std::fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                found.push(path);
            }
        }
    }
    found
}

/// Every file and directory name under `dir`, recursively, as one string per path.
pub fn names_under(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in std::fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            names.push(
                path.strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
            );
            if path.is_dir() {
                pending.push(path);
            }
        }
    }
    names
}

/// The 24 words every archive of the harness is made with: the BIP39 phrase of all-zero entropy.
pub fn harness_words() -> Vec<String> {
    let mut words = vec!["abandon".to_string(); 23];
    words.push("art".to_string());
    words
}

/// A Keychain item signed in to an account whose session ended, so that no service is asked, holding `bucket` with `words` as the
/// storage's when they are given.
fn signed_in_item(harness: &S3Harness, bucket: &str, words: Option<&[String]>) -> Item {
    let input = harness.input(bucket);
    let mut storage = Storage::new(Connection {
        address: input.address,
        bucket: input.bucket,
        access_key_id: input.access_key_id,
        secret_key: input.secret_key,
        region: "us-east-1".to_string(),
    });
    storage.recovery = words.map(|words| words.join(" "));
    Item {
        account: Some(Account {
            server: "https://127.0.0.1:9".to_string(),
            email: "owner@example.com".to_string(),
            account_id: "0b6e4d2a-5a4f-4c1e-9d3b-7a8e1f2c3d4e".to_string(),
            token: None,
            ak: "ab".repeat(32),
            words: harness_words().join(" "),
            has_password: false,
            google_connected: false,
            github_connected: false,
        }),
        storages: vec![storage],
        ..Item::default()
    }
}

/// A fresh Keychain item signed in to an account whose session ended, so that no service is asked, holding `bucket` with its
/// words; and the archive made in it with them through the vault's own functions.
pub async fn ready(harness: &S3Harness, bucket: &str) -> (Secrets, Backend, Vec<String>) {
    let secrets = mock_secrets();
    harness.create_bucket(bucket);
    let words = harness_words();
    secrets
        .save(&signed_in_item(harness, bucket, Some(&words)))
        .unwrap();
    let backend = backend(&secrets);
    // The engine starts with the remotes of what the Keychain holds, the vault with these words among them.
    let client = backend.engine().await.unwrap().client().clone();
    rckeep_lib::vault::initialise(&client, bucket)
        .await
        .unwrap();
    (secrets, backend, words)
}

/// A fresh Keychain item signed in as `ready` is, holding `bucket` with no words yet and no archive made in it.
pub fn connected(harness: &S3Harness, bucket: &str) -> (Secrets, Backend) {
    let secrets = mock_secrets();
    harness.create_bucket(bucket);
    secrets
        .save(&signed_in_item(harness, bucket, None))
        .unwrap();
    let backend = backend(&secrets);
    (secrets, backend)
}

/// A connected, unlocked backend over `bucket` whose events are recorded.
pub async fn started(harness: &S3Harness) -> (Backend, Log, Secrets) {
    let (secrets, _, _) = ready(harness, "shelf").await;
    let (backend, log) = backend_logging(&secrets, Awake::none(), |_| {});
    (backend, log, secrets)
}

/// The manifest of the archive `name`, as the app makes one, with a digest that no content has.
pub fn manifest_of(name: &str, kind: Kind, size: u64) -> Manifest {
    Manifest::now(name, kind, size, "ab".repeat(32))
}

/// Deterministic bytes that do not compress.
pub fn noise(size: usize, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    (0..size)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect()
}

/// An upload request.
pub fn request(path: &Path, name: &str, zip: bool, replace: bool) -> UploadRequest {
    UploadRequest {
        path: path.to_string_lossy().into_owned(),
        name: name.to_string(),
        zip,
        replace,
    }
}

/// Uploads and waits for the end, returning the transfer's events.
pub async fn upload(backend: &Backend, log: &Log, request: UploadRequest) -> Vec<TransferProgress> {
    let id = backend.start_upload(request).await.unwrap();
    ended(log, &id).await
}

/// One entry of a zip that is written byte by byte, so that its index can say anything.
pub struct RawEntry<'a> {
    /// Its name, as the index and its own header have it.
    pub name: &'a str,
    /// What it holds.
    pub content: &'a [u8],
    /// How many bytes it says it unpacks to.
    pub declared: u64,
}

/// `content` deflated, and its checksum as a zip stores it: taken out of a zip of nothing else.
fn deflated(content: &[u8]) -> (Vec<u8>, [u8; 4]) {
    use std::io::{Cursor, Write};
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("a", options).unwrap();
    zip.write_all(content).unwrap();
    let zip = zip.finish().unwrap().into_inner();
    let number = |at: usize| usize::from(u16::from_le_bytes([zip[at], zip[at + 1]]));
    let start = 30 + number(26) + number(28);
    let length = u32::from_le_bytes(zip[18..22].try_into().unwrap()) as usize;
    (
        zip[start..start + length].to_vec(),
        zip[14..18].try_into().unwrap(),
    )
}

/// Writes a zip of deflated entries whose index says what each entry declares.
pub fn raw_zip(path: &Path, entries: &[RawEntry]) {
    let mut zip = Vec::new();
    let mut index = Vec::new();
    for entry in entries {
        let (deflated, sum) = deflated(entry.content);
        // Sizes over 32 bits are in the Zip64 field, which holds the unpacked size and then the stored one.
        let mut extra = Vec::new();
        let wide = entry.declared >= u64::from(u32::MAX);
        if wide {
            extra.extend(1u16.to_le_bytes());
            extra.extend(16u16.to_le_bytes());
            extra.extend(entry.declared.to_le_bytes());
            extra.extend((deflated.len() as u64).to_le_bytes());
        }
        let sizes = if wide {
            [u32::MAX, u32::MAX]
        } else {
            [deflated.len() as u32, entry.declared as u32]
        };
        let offset = zip.len() as u32;
        let mut common = Vec::new();
        common.extend(if wide { 45u16 } else { 20u16 }.to_le_bytes());
        common.extend(0u16.to_le_bytes());
        common.extend(8u16.to_le_bytes());
        common.extend([0u8; 2]);
        common.extend(0x21u16.to_le_bytes());
        common.extend(sum);
        common.extend(sizes[0].to_le_bytes());
        common.extend(sizes[1].to_le_bytes());
        common.extend((entry.name.len() as u16).to_le_bytes());
        common.extend((extra.len() as u16).to_le_bytes());
        zip.extend(b"PK\x03\x04");
        zip.extend(&common);
        zip.extend(entry.name.as_bytes());
        zip.extend(&extra);
        zip.extend(&deflated);
        index.extend(b"PK\x01\x02");
        index.extend(45u16.to_le_bytes());
        index.extend(&common);
        index.extend([0u8; 10]);
        index.extend(offset.to_le_bytes());
        index.extend(entry.name.as_bytes());
        index.extend(&extra);
    }
    let start = zip.len() as u32;
    zip.extend(&index);
    zip.extend(b"PK\x05\x06");
    zip.extend([0u8; 4]);
    zip.extend((entries.len() as u16).to_le_bytes());
    zip.extend((entries.len() as u16).to_le_bytes());
    zip.extend((index.len() as u32).to_le_bytes());
    zip.extend(start.to_le_bytes());
    zip.extend([0u8; 2]);
    std::fs::write(path, zip).unwrap();
}

/// Every piece of work in plain that exists right now whose name starts with `prefix`, whatever launch made it.
pub fn in_work(prefix: &str) -> Vec<PathBuf> {
    let launches = std::fs::read_dir(std::env::temp_dir().join("rckeep-work"));
    let mut found: Vec<PathBuf> = launches
        .into_iter()
        .flatten()
        .filter_map(|launch| std::fs::read_dir(launch.unwrap().path()).ok())
        .flatten()
        .map(|piece| piece.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(prefix)
        })
        .collect();
    found.sort();
    found
}
