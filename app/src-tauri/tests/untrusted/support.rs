//! What the tests of this target share: archives, records of renames, Macs that wait, and a storage that is slow to answer.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rckeep_lib::awake::Awake;
use rckeep_lib::backend::Backend;
use rckeep_lib::engine::RcClient;
use rckeep_lib::library::{self, Kind, Manifest};
use rckeep_lib::rename;
use rckeep_lib::transfers::{Step, TransferProgress};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::common;
use crate::common::{
    RawEntry, S3Harness, backend_logging, ended, files_under, noise, raw_zip, request, upload,
};

/// The engine's client of `backend`.
pub async fn client_of(backend: &Backend) -> RcClient {
    backend.engine().await.unwrap().client().clone()
}

/// The names of the archives listed, sorted.
pub async fn listed(backend: &Backend) -> Vec<String> {
    let mut names: Vec<String> = backend
        .list_archives()
        .await
        .unwrap()
        .into_iter()
        .map(|archive| archive.name)
        .collect();
    names.sort();
    names
}

/// Puts `content` in the vault's manifest folder as `file`.
pub async fn put_record(client: &RcClient, file: &str, content: &Value) {
    client
        .upload_file("vault:.rckeep", "", file, content.to_string().into_bytes())
        .await
        .unwrap();
}

/// An inline remote that runs `touch` on `canary` when rclone opens it, as a path that climbs out of the folder it is asked in.
pub fn running(canary: &Path) -> String {
    format!(
        "../[:webdav,url='http://127.0.0.1:1',bearer_token_command='touch {}':]/x",
        canary.display()
    )
}

/// A record of the rename of `from` to `to`, whose launch is gone, for the archive whose manifest is `archive`.
pub fn rename_record(from: &str, to: &str, direction: &str, archive: &Manifest) -> Value {
    // As `source` makes them: one object, or three.
    let files = match archive.kind {
        Kind::File => 1,
        Kind::Folder => 3,
    };
    json!({
        "from": from, "to": to, "direction": direction, "owner": "a-launch-that-is-gone", "heartbeat": "2026-01-01T00:00:00Z",
        "archive": archive, "stored": { "files": files, "bytes": archive.size },
    })
}

/// Puts the record of a rename in the vault.
pub async fn put_rename(client: &RcClient, record: &Value) {
    let file = format!(".pending-rename-{}.json", record["from"].as_str().unwrap());
    put_record(client, &file, record).await;
}

/// A source whose content is told apart by `seed`: a file, or a folder with files that have the same names whatever the seed.
pub fn source(kind: Kind, seed: u64) -> TempDir {
    let dir = TempDir::new().unwrap();
    match kind {
        Kind::File => std::fs::write(dir.path().join("item"), noise(40_000, seed)).unwrap(),
        Kind::Folder => {
            std::fs::create_dir_all(dir.path().join("item/sub")).unwrap();
            std::fs::write(dir.path().join("item/a.bin"), noise(30_000, seed)).unwrap();
            std::fs::write(dir.path().join("item/sub/b.bin"), noise(20_000, seed + 1)).unwrap();
            std::fs::write(dir.path().join(format!("item/{seed}.txt")), "its own").unwrap();
        }
    }
    dir
}

/// Uploads `source` as `name` and returns its manifest.
pub async fn archived(
    backend: &Backend,
    log: &common::Log,
    source: &TempDir,
    name: &str,
) -> Manifest {
    let item = source.path().join("item");
    let events = upload(backend, log, request(&item, name, false, false)).await;
    assert_eq!(events.last().unwrap().step, Step::Done, "{events:?}");
    library::read(&client_of(backend).await, name)
        .await
        .unwrap()
        .unwrap()
}

/// Renames `from` to `to` and waits for the end.
pub async fn renamed(backend: &Backend, log: &common::Log, from: &str, to: &str) {
    let id = backend.start_rename(from.into(), to.into()).await.unwrap();
    assert_eq!(ended(log, &id).await.last().unwrap().step, Step::Done);
}

/// Asserts that `name` is stored whole, as `source` is.
pub async fn assert_whole(backend: &Backend, source: &TempDir, name: &str, kind: Kind) {
    backend
        .cryptcheck(&source.path().join("item"), name, kind, |_| {})
        .await
        .unwrap_or_else(|error| panic!("{name}: {error}"));
}

/// A backend over the harness whose renames wait at their move until the gate is opened, and which beats every `beat`.
pub fn held_at_the_move(
    secrets: &rckeep_lib::secrets::Secrets,
    beat: Duration,
) -> (Backend, common::Log, tokio::sync::watch::Sender<bool>) {
    let (gate, _) = tokio::sync::watch::channel(false);
    let open = gate.subscribe();
    let (backend, log) = backend_logging(secrets, Awake::none(), move |event| {
        if event.step == Step::Moving {
            let mut open = open.clone();
            tokio::task::block_in_place(|| {
                let _ = tokio::runtime::Handle::current().block_on(open.wait_for(|open| *open));
            });
        }
    });
    (backend.with_heartbeat_every(beat), log, gate)
}

/// The time now as a marker writes it.
pub fn now() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

/// Downloads `name` into a fresh folder and returns the last event with that folder.
pub async fn downloaded(
    backend: &Backend,
    log: &common::Log,
    name: &str,
) -> (TransferProgress, TempDir) {
    let destination = TempDir::new().unwrap();
    let id = backend
        .start_download(
            name.into(),
            destination.path().to_string_lossy().into_owned(),
        )
        .unwrap();
    (ended(log, &id).await.last().unwrap().clone(), destination)
}

/// Puts the stored object of the file archive `from` in the place of `to`, as a storage can without any words.
pub async fn exchange(client: &RcClient, from: &str, to: &str) {
    // Two files made in the same instant and as large as each other count as equal to rclone, which then copies nothing.
    library::remove_data(client, to, Some(Kind::File))
        .await
        .unwrap();
    client
        .call(
            "operations/copyfile",
            json!({ "srcFs": "vault:", "srcRemote": from, "dstFs": "vault:", "dstRemote": to }),
        )
        .await
        .unwrap();
}

/// The files stored in the vault, with their sizes.
pub fn stored_files(harness: &S3Harness) -> Vec<(PathBuf, u64)> {
    files_under(&harness.create_bucket("shelf").join("vault"))
        .into_iter()
        .map(|path| {
            let size = std::fs::metadata(&path).unwrap().len();
            (path, size)
        })
        .collect()
}

/// Uploads the zip that `make` writes as `name`.
pub async fn zipped(backend: &Backend, log: &common::Log, name: &str, make: impl FnOnce(&Path)) {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("item");
    make(&path);
    let events = upload(backend, log, request(&path, name, false, false)).await;
    assert_eq!(events.last().unwrap().step, Step::Done, "{events:?}");
}

/// A backend over the same Keychain item as `secrets` whose disk has `free` bytes left.
pub fn with_room(secrets: &rckeep_lib::secrets::Secrets, free: u64) -> (Backend, common::Log) {
    let (backend, log) = backend_logging(secrets, Awake::none(), |_| {});
    (backend.with_free_space(move |_| Ok(free)), log)
}

/// A zip as small as its content compresses, whose index is made to say something else than the entries hold.
pub fn lying(path: &Path, declared: u64) {
    let zeros = vec![0u8; 4_000_000];
    raw_zip(
        path,
        &[
            RawEntry {
                name: "a.txt",
                content: b"alpha",
                declared: 5,
            },
            RawEntry {
                name: "zeros.bin",
                content: &zeros,
                declared,
            },
        ],
    );
}

/// Unpacks the zip at `path` with the whole disk free and returns how it ended and what is beside the zip afterwards.
pub async fn unpacked(
    backend: &Backend,
    log: &common::Log,
    path: &Path,
) -> (TransferProgress, Vec<String>) {
    let id = backend
        .start_unzip(path.to_string_lossy().into_owned())
        .unwrap();
    let last = ended(log, &id).await.last().unwrap().clone();
    let mut names: Vec<String> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    (last, names)
}

/// A zip of two megabytes whose last bytes are nothing but ends of an index, each of which points somewhere in the first one.
pub fn endless(path: &Path) {
    let mut zip = vec![0u8; 2_000_000];
    let tail = zip.len() - 65_000;
    let mut at = tail;
    while at + 22 <= zip.len() {
        let directory = at as u32 - ((at - tail) as u32 * 15);
        let mut end = Vec::new();
        end.extend(b"PK\x05\x06");
        end.extend([0u8; 4]);
        end.extend(1u16.to_le_bytes());
        end.extend(1u16.to_le_bytes());
        end.extend(directory.to_le_bytes());
        end.extend([0u8; 4]);
        end.extend([0u8; 2]);
        zip[at..at + 22].copy_from_slice(&end);
        at += 22;
    }
    std::fs::write(path, zip).unwrap();
}

/// A backend that calls `on_step` the first time a transfer reaches `step`, from where it can wait for what it starts.
pub fn at_step<F, Fut>(
    secrets: &rckeep_lib::secrets::Secrets,
    step: Step,
    on_step: F,
) -> (Backend, common::Log)
where
    F: Fn(String) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = ()>,
{
    let reached = AtomicBool::new(false);
    backend_logging(secrets, Awake::none(), move |event| {
        if event.step == step && !reached.swap(true, Ordering::SeqCst) {
            let work = on_step(event.id.clone());
            tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(work));
        }
    })
}

/// The mark of a file that came from elsewhere, or `None` when `path` has none.
pub fn mark_of(path: &Path) -> Option<Vec<u8>> {
    let mut value = [0u8; 128];
    rustix::fs::lgetxattr(path, rckeep_lib::quarantine::ATTRIBUTE, &mut value[..])
        .ok()
        .map(|length| value[..length].to_vec())
}

/// What the backend keeps in plain right now: every file of its work folder under `root`.
pub fn in_plain(root: &Path) -> usize {
    if root.exists() {
        files_under(root).len()
    } else {
        0
    }
}

/// The stored object of the vault that `make` adds.
pub async fn added<Fut: std::future::Future<Output = ()>>(
    harness: &S3Harness,
    make: Fut,
) -> PathBuf {
    let before = stored_files(harness);
    make.await;
    let (path, _) = stored_files(harness)
        .into_iter()
        .find(|(path, _)| !before.iter().any(|(known, _)| known == path))
        .unwrap();
    path
}

/// The stored object of the vault that `make` adds, with its last byte changed: its name decrypts and its content does not.
pub async fn damaged<Fut: std::future::Future<Output = ()>>(
    harness: &S3Harness,
    make: Fut,
) -> PathBuf {
    let path = added(harness, make).await;
    let mut bytes = std::fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() ^= 0xff;
    std::fs::write(&path, bytes).unwrap();
    path
}

/// What is stored under `name` right now, with the sizes.
pub async fn stored_as(client: &RcClient, name: &str) -> Vec<(String, u64)> {
    let listing = client
        .call(
            "operations/list",
            json!({ "fs": "vault:", "remote": "", "opt": { "recurse": true, "filesOnly": true } }),
        )
        .await
        .unwrap();
    let mut found: Vec<(String, u64)> = listing["list"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["Path"].as_str().unwrap().to_string(),
                item["Size"].as_u64().unwrap(),
            )
        })
        .filter(|(path, _)| path == name || path.starts_with(&format!("{name}/")))
        .collect();
    found.sort();
    found
}

/// Copies the object of the file archive `from` to `to`, as the first half of its move does.
pub async fn copied(client: &RcClient, from: &str, to: &str) {
    client
        .call(
            "operations/copyfile",
            json!({ "srcFs": "vault:", "srcRemote": from, "dstFs": "vault:", "dstRemote": to }),
        )
        .await
        .unwrap();
}

/// Uploads a folder archive `alpha` of many small files and cuts a rename of it to `beta` short: the record waits, and ending it takes a while.
pub async fn long_to_recover(backend: &Backend, log: &common::Log) -> (TempDir, RcClient) {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir(dir.path().join("item")).unwrap();
    for number in 0..60 {
        let file = dir.path().join(format!("item/{number}.txt"));
        std::fs::write(file, format!("number {number}")).unwrap();
    }
    let archive = archived(backend, log, &dir, "alpha").await;
    let client = client_of(backend).await;
    let mut record = rename_record("alpha", "beta", "forward", &archive);
    record["stored"] = json!({ "files": 60, "bytes": archive.size });
    put_rename(&client, &record).await;
    (dir, client)
}

/// Puts the record of a rename in the vault beside one that is running: rclone compares what it wrote, so a write that a beat came
/// between fails, and is made again.
pub async fn put_beside(client: &RcClient, record: &Value) {
    let file = format!(".pending-rename-{}.json", record["from"].as_str().unwrap());
    let content = record.to_string().into_bytes();
    for _ in 0..50 {
        let put = client.upload_file("vault:.rckeep", "", &file, content.clone());
        if put.await.is_ok() {
            return;
        }
    }
    panic!("the record could not be written beside the beat");
}

/// Puts the record of another Mac's rename over one that is running: a beat that had read its own before writes it once more after, and
/// no beat that comes later does.
pub async fn put_over(client: &RcClient, theirs: &Value) {
    let owner = theirs["owner"].as_str().unwrap();
    for _ in 0..50 {
        put_beside(client, theirs).await;
        tokio::time::sleep(Duration::from_millis(120)).await;
        let left = rename::list_pending(client).await.unwrap();
        if left.iter().any(|marker| marker.owner == owner) {
            return;
        }
    }
    panic!("the rename that is running writes over a record that is alive");
}

/// A rename of `alpha` to `beta` on a Mac that stops right before it begins to move, as if it slept there.
pub async fn asleep_before_the_move(
    secrets: &rckeep_lib::secrets::Secrets,
    client: &RcClient,
    beat: Duration,
    recently: bool,
) -> (
    Backend,
    common::Log,
    tokio::sync::watch::Sender<bool>,
    String,
) {
    let (mut backend, log, gate) = held_at_the_move(secrets, beat);
    if !recently {
        backend = backend.with_no_recent_marker();
    }
    let id = backend
        .start_rename("alpha".into(), "beta".into())
        .await
        .unwrap();
    for _ in 0..1500 {
        if !rename::list_pending(client).await.unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    (backend, log, gate, id)
}

/// What another Mac does that finishes the rename of `alpha` to `beta`: moves it, lists it and removes the record, which a beat that had
/// read it before may write once more.
pub async fn finished_by_another(client: &RcClient) {
    let manifest = library::read(client, "alpha").await.unwrap().unwrap();
    client
        .call(
            "sync/move",
            json!({ "srcFs": "vault:alpha", "dstFs": "vault:beta" }),
        )
        .await
        .unwrap();
    library::write(client, "beta", &manifest).await.unwrap();
    library::delete_manifest(client, "alpha").await.unwrap();
    for _ in 0..50 {
        library::delete_file_in_manifest_dir(client, ".pending-rename-alpha.json")
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(120)).await;
        if rename::list_pending(client).await.unwrap().is_empty() {
            return;
        }
    }
    panic!("the rename that is running writes its record again and again");
}

/// The record of another Mac's rename of `alpha` to `beta` that is running right now.
pub fn running_elsewhere(archive: &Manifest) -> Value {
    let mut theirs = rename_record("alpha", "beta", "forward", archive);
    theirs["owner"] = json!("mac-b");
    theirs["heartbeat"] = json!(now());
    theirs
}

/// Passes connections on to the storage at `address`, every part of a request held for as long as `hold` says; returns its own address.
pub fn proxied(address: &str, hold: impl Fn(&[u8]) -> Duration + Send + Sync + 'static) -> String {
    forwarded(address, hold, |_| false)
}

/// Passes connections on to the storage at `address`, except that a part of a request for which `refuse` says so is answered with a
/// refusal and its connection is closed; returns its own address.
pub fn refusing(address: &str, refuse: impl Fn(&[u8]) -> bool + Send + Sync + 'static) -> String {
    forwarded(address, |_| Duration::ZERO, refuse)
}

/// The name under which the storage keeps the record of a rename of `alpha`, found by writing one and removing it again.
pub async fn marker_object(harness: &S3Harness, client: &RcClient) -> String {
    let record = rename_record(
        "alpha",
        "beta",
        "forward",
        &common::manifest_of("alpha", Kind::Folder, 1),
    );
    let path = added(harness, put_rename(client, &record)).await;
    library::delete_file_in_manifest_dir(client, ".pending-rename-alpha.json")
        .await
        .unwrap();
    path.file_name().unwrap().to_string_lossy().into_owned()
}

/// Passes connections on to the storage at `address` and runs `on_read` once, right before the first read of the object `marker` that
/// comes after a server side copy was asked for: where a rename that has copied looks at its own record again. Returns its own address.
pub fn after_the_copy(
    address: &str,
    marker: String,
    on_read: impl Fn() + Send + Sync + 'static,
) -> String {
    let (copied, fired) = (AtomicBool::new(false), AtomicBool::new(false));
    proxied(address, move |part| {
        let part = String::from_utf8_lossy(part);
        let line = part.lines().next().unwrap_or_default();
        if line.starts_with("PUT ") && part.to_ascii_lowercase().contains("x-amz-copy-source") {
            copied.store(true, Ordering::SeqCst);
        // Right before rclone looks at the object, so that what it reads is not half the old one and half the new.
        } else if (line.starts_with("GET ") || line.starts_with("HEAD "))
            && line.contains(&marker)
            && copied.load(Ordering::SeqCst)
            && !fired.swap(true, Ordering::SeqCst)
        {
            on_read();
        }
        Duration::ZERO
    })
}

/// The proxy that `proxied` and `refusing` are.
fn forwarded(
    address: &str,
    hold: impl Fn(&[u8]) -> Duration + Send + Sync + 'static,
    refuse: impl Fn(&[u8]) -> bool + Send + Sync + 'static,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let own = format!("http://{}", listener.local_addr().unwrap());
    let target = address.trim_start_matches("http://").to_string();
    let (hold, refuse) = (Arc::new(hold), Arc::new(refuse));
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let (Ok(mut client), Ok(mut server)) = (client, TcpStream::connect(&target)) else {
                break;
            };
            let (mut back, mut answers) =
                (client.try_clone().unwrap(), server.try_clone().unwrap());
            std::thread::spawn(move || std::io::copy(&mut answers, &mut back));
            let (hold, refuse) = (hold.clone(), refuse.clone());
            std::thread::spawn(move || {
                let mut buffer = [0u8; 65_536];
                while let Ok(read) = client.read(&mut buffer) {
                    if refuse(&buffer[..read]) {
                        let answer = "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = client.write_all(answer.as_bytes());
                        let _ = client.shutdown(std::net::Shutdown::Both);
                        break;
                    }
                    std::thread::sleep(hold(&buffer[..read]));
                    if read == 0 || server.write_all(&buffer[..read]).is_err() {
                        break;
                    }
                }
            });
        }
    });
    own
}
