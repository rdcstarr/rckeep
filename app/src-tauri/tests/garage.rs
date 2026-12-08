//! The connection test and the archive's work against the dedicated Garage test bucket; run with `cargo test -- --ignored`.
//!
//! The account is the account tests' stand-in service, which runs on this machine: only the bucket is real.

mod common;

/// The account's stand-in service and the contract files it answers by, as the account tests use them.
#[allow(dead_code)]
mod account {
    use crate::common;
    #[path = "contract.rs"]
    pub mod contract;
    #[path = "fake.rs"]
    pub mod fake;
    #[path = "harness.rs"]
    pub mod harness;
    #[path = "mock.rs"]
    pub mod mock;
}

use std::collections::HashMap;

use rckeep_lib::awake::Awake;
use rckeep_lib::backend::Backend;
use rckeep_lib::connection::{ConnectionInput, Field, Reason, TestResult};
use rckeep_lib::secrets::Secrets;
use rckeep_lib::vault::Stage;
use serde_json::json;

use account::fake::Fake;
use account::harness::{EMAIL, Mac};
use common::{ConnectResult, Log, backend, mock_secrets};

/// The tests that write to the one test bucket take turns.
static BUCKET_TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The CI bucket's four values, read from `~/.config/rckeep/ci-garage.env`: a bucket and key of its own, so these
/// tests, which purge what they write, can never reach a bucket a person uses.
fn garage() -> ConnectionInput {
    let path =
        std::path::Path::new(&std::env::var("HOME").unwrap()).join(".config/rckeep/ci-garage.env");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("missing {path:?}"));
    let values: HashMap<&str, &str> = text
        .lines()
        .filter_map(|line| line.split_once('='))
        .collect();
    let get = |key: &str| values[key].trim().to_string();
    ConnectionInput {
        address: get("RCKEEP_TEST_S3_ADDRESS"),
        bucket: get("RCKEEP_TEST_S3_BUCKET"),
        access_key_id: get("RCKEEP_TEST_S3_ACCESS_KEY_ID"),
        secret_key: get("RCKEEP_TEST_S3_SECRET_KEY"),
    }
}

/// A backend over the Keychain item of a Mac signed in to the stand-in account service, recording its transfers in the returned log.
///
/// The service is returned too, so that it lives as long as the test.
async fn signed_in() -> (Fake, Secrets, Backend, Log) {
    let fake = Fake::start().await;
    let owner = fake.open_account(EMAIL).await;
    let mac = Mac::new(&fake, "A").await;
    mac.sign_in_as(&fake, &owner);
    mac.backend.shutdown();
    let secrets = mac.keychain.secrets();
    let (backend, log) = common::backend_logging(&secrets, Awake::none(), |_| {});
    let backend = backend.with_account_connect(fake.connect());
    (fake, secrets, backend, log)
}

/// Tests `input` and, when it passes, saves it the way the connection form does once the owner agreed to plain http, which the
/// CI bucket's address is.
async fn connect(backend: &Backend, input: ConnectionInput) -> ConnectResult {
    match backend.test_connection(input.clone()).await.unwrap() {
        TestResult::Failed(failure) => ConnectResult::Failed(failure),
        TestResult::Passed => {
            ConnectResult::Connected(backend.save_connection(input, true).await.unwrap())
        }
    }
}

/// Unwraps a failed connect into its field and reason, printing rclone's detail (never the secret).
fn failure(label: &str, result: ConnectResult) -> (Field, Reason) {
    match result {
        ConnectResult::Failed(failure) => {
            println!(
                "{label}: {:?}/{:?} <- {}",
                failure.field, failure.reason, failure.detail
            );
            (failure.field, failure.reason)
        }
        ConnectResult::Connected(stage) => {
            panic!("{label}: expected a failure, connected at {stage:?}")
        }
    }
}

#[tokio::test]
#[ignore = "needs the Garage test bucket"]
async fn right_values_connect_and_find_the_garage_region() {
    let (_fake, secrets, backend, _) = signed_in().await;
    let result = connect(&backend, garage()).await;
    assert!(matches!(
        result,
        ConnectResult::Connected(Stage::Create | Stage::Join)
    ));
    assert_eq!(
        secrets.storage().unwrap().unwrap().connection.region,
        "garage"
    );
    // The probe object was deleted again: nothing of ours is left in the bucket.
    let listed = backend
        .engine()
        .await
        .unwrap()
        .client()
        .call(
            "operations/list",
            json!({ "fs": format!("store:{}", garage().bucket), "remote": "" }),
        )
        .await
        .unwrap();
    let left: Vec<_> = listed["list"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["Name"].as_str().unwrap().starts_with(".rckeep-probe"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[tokio::test]
#[ignore = "needs the Garage test bucket"]
async fn a_wrong_secret_marks_the_keys() {
    let mut input = garage();
    input.secret_key = "0".repeat(64);
    let secrets = mock_secrets();
    let result = connect(&backend(&secrets), input).await;
    assert_eq!(
        failure("wrong secret", result),
        (Field::Keys, Reason::Refused)
    );
}

#[tokio::test]
#[ignore = "needs the Garage test bucket"]
async fn a_wrong_key_id_marks_the_keys() {
    let mut input = garage();
    input.access_key_id = "GK000000000000000000000000".into();
    let secrets = mock_secrets();
    let result = connect(&backend(&secrets), input).await;
    assert_eq!(
        failure("wrong key id", result),
        (Field::Keys, Reason::Refused)
    );
}

#[tokio::test]
#[ignore = "needs the Garage test bucket"]
async fn a_wrong_bucket_marks_the_bucket() {
    let mut input = garage();
    input.bucket = "rckeep-no-such-bucket".into();
    let secrets = mock_secrets();
    let result = connect(&backend(&secrets), input).await;
    assert_eq!(
        failure("wrong bucket", result),
        (Field::Bucket, Reason::NotFound)
    );
}

#[tokio::test]
#[ignore = "needs the Garage test bucket"]
async fn an_unreachable_address_marks_the_address() {
    let mut input = garage();
    input.address = "http://127.0.0.1:1".into();
    let secrets = mock_secrets();
    let result = connect(&backend(&secrets), input).await;
    assert_eq!(
        failure("unreachable", result),
        (Field::Address, Reason::Unreachable)
    );
}

/// Deletes everything Rckeep may have written to the test bucket: the vault and the marker file.
async fn clean(backend: &rckeep_lib::backend::Backend, bucket: &str) {
    let client = backend.engine().await.unwrap().client().clone();
    let _ = client
        .call(
            "operations/purge",
            json!({ "fs": format!("store:{bucket}"), "remote": "vault" }),
        )
        .await;
    let _ = client
        .call(
            "operations/deletefile",
            json!({ "fs": format!("store:{bucket}"), "remote": "rckeep.json" }),
        )
        .await;
}

#[tokio::test]
#[ignore = "needs the Garage test bucket"]
async fn a_folder_and_a_multipart_file_upload_verify_and_delete_cleanly() {
    let _turn = BUCKET_TURN.lock().await;
    use rckeep_lib::library::Kind;
    use rckeep_lib::transfers::Step;
    use rckeep_lib::upload::UploadRequest;

    let input = garage();
    let bucket = input.bucket.clone();
    let (_fake, _, backend, log) = signed_in().await;
    let connected = connect(&backend, input).await;
    assert!(matches!(connected, ConnectResult::Connected(_)));
    clean(&backend, &bucket).await;
    assert_eq!(backend.stage().await.unwrap(), Stage::Create);
    backend.create_archive().await.unwrap();

    let scratch = tempfile::TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let folder = scratch.path().join("small");
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    std::fs::write(folder.join("a.txt"), "alpha").unwrap();
    std::fs::write(folder.join("sub/b.txt"), "beta").unwrap();
    let big = scratch.path().join("big.bin");
    let mut state: u64 = 0x2545F4914F6CDD1D;
    // Over rclone's 200 MiB upload cutoff, so it goes up as 64 MiB parts.
    let data: Vec<u8> = (0..230_000_000)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect();
    std::fs::write(&big, data).unwrap();

    let mut outcome = Vec::new();
    for (path, name) in [(&folder, "small"), (&big, "big.bin")] {
        let request = UploadRequest {
            path: path.to_string_lossy().into_owned(),
            name: name.into(),
            zip: false,
            replace: false,
        };
        let id = backend.start_upload(request).await.unwrap();
        let events = common::ended_within(&log, &id, 900).await;
        let last = events.last().unwrap();
        println!("{name}: {:?} {:?}", last.step, last.error);
        outcome.push((last.step, last.error.clone()));
    }
    let verified = backend
        .cryptcheck(&big, "big.bin", Kind::File, |_| {})
        .await;
    let listed = backend.list_archives().await.unwrap();
    for archive in &listed {
        backend.delete_archive(archive.name.clone()).await.unwrap();
    }
    let left = backend.list_archives().await.unwrap();
    clean(&backend, &bucket).await;
    let client = backend.engine().await.unwrap().client().clone();
    let bucket_listing = client
        .call("operations/list", json!({ "fs": format!("store:{bucket}"), "remote": "", "opt": { "recurse": true, "filesOnly": true } }))
        .await
        .unwrap();

    assert_eq!(outcome, [(Step::Done, None), (Step::Done, None)]);
    verified.unwrap();
    assert_eq!(listed.len(), 2);
    assert!(left.is_empty());
    assert_eq!(
        bucket_listing["list"].as_array().unwrap().len(),
        0,
        "{bucket_listing}"
    );
}

#[tokio::test]
#[ignore = "needs the Garage test bucket"]
async fn a_large_upload_shows_its_preparation_and_both_reads_of_its_check_on_one_bar() {
    let _turn = BUCKET_TURN.lock().await;
    use rckeep_lib::transfers::Step;
    use rckeep_lib::upload::UploadRequest;

    let input = garage();
    let bucket = input.bucket.clone();
    let (_fake, _, backend, log) = signed_in().await;
    let connected = connect(&backend, input).await;
    assert!(matches!(connected, ConnectResult::Connected(_)));
    clean(&backend, &bucket).await;
    backend.create_archive().await.unwrap();
    let scratch = tempfile::TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let big = scratch.path().join("large.bin");
    // Large enough that reading it for its checksum, and each read of the check, spans several polls.
    let size = 600_000_000;
    std::fs::write(&big, common::noise(size, 11)).unwrap();

    let request = UploadRequest {
        path: big.to_string_lossy().into_owned(),
        name: "large.bin".into(),
        zip: false,
        replace: false,
    };
    let id = backend.start_upload(request).await.unwrap();
    let events = common::ended_within(&log, &id, 900).await;
    for archive in backend.list_archives().await.unwrap() {
        backend.delete_archive(archive.name).await.unwrap();
    }
    clean(&backend, &bucket).await;

    common::assert_fills_once(&events, size as u64);
    let sending = events
        .iter()
        .position(|event| event.step == Step::Uploading)
        .unwrap();
    let read: Vec<_> = events[..sending]
        .iter()
        .filter(|event| event.step == Step::Preparing && event.measured && event.bytes > 0)
        .map(|event| event.percent)
        .collect();
    assert!(read.len() >= 2 && read.first() < read.last(), "{read:?}");
    let checked: Vec<_> = events
        .iter()
        .filter(|event| event.step == Step::Verifying && event.measured)
        .map(|event| event.percent)
        .collect();
    assert!(
        checked.iter().any(|percent| (51..75).contains(percent)),
        "the digest's read moves the bar: {checked:?}"
    );
    assert!(
        checked.iter().any(|percent| (76..100).contains(percent)),
        "the comparison's read moves it too: {checked:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the Garage test bucket"]
async fn a_zip_archive_is_browsed_and_one_entry_previewed_through_range_reads() {
    let _turn = BUCKET_TURN.lock().await;
    use std::io::Write;

    use rckeep_lib::contents::{ContentEntry, EntryKind};
    use rckeep_lib::preview::PreviewResult;
    use rckeep_lib::upload::UploadRequest;
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    let input = garage();
    let bucket = input.bucket.clone();
    let (_fake, _, backend, log) = signed_in().await;
    let preview_root = tempfile::TempDir::new().unwrap();
    let backend = backend.with_preview_root(preview_root.path().join("preview"));
    assert!(matches!(
        connect(&backend, input).await,
        ConnectResult::Connected(_)
    ));
    clean(&backend, &bucket).await;
    backend.create_archive().await.unwrap();

    let scratch = tempfile::TempDir::new().unwrap();
    let picture: Vec<u8> = (0..3_000_000u32)
        .map(|index| (index.wrapping_mul(2654435761) >> 11) as u8)
        .collect();
    let zip_path = scratch.path().join("photos.zip");
    let mut zip = ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    zip.start_file("2024/holiday/beach.jpg", options).unwrap();
    zip.write_all(&picture).unwrap();
    zip.start_file("2024/readme.txt", options).unwrap();
    zip.write_all(b"hello from the zip").unwrap();
    zip.finish().unwrap();
    let request = UploadRequest {
        path: zip_path.to_string_lossy().into_owned(),
        name: "photos.zip".into(),
        zip: false,
        replace: false,
    };
    let id = backend.start_upload(request).await.unwrap();
    let events = common::ended_within(&log, &id, 300).await;
    let uploaded = events.last().unwrap().step;

    let top = backend
        .list_contents("photos.zip".into(), String::new())
        .await;
    let year = backend
        .list_contents("photos.zip".into(), "2024".into())
        .await;
    let preview = backend
        .prepare_preview(
            "garage-1".into(),
            "photos.zip".into(),
            Some("2024/holiday/beach.jpg".into()),
        )
        .await;
    let copy = match &preview {
        PreviewResult::Ready { path, .. } => Some(std::fs::read(path).unwrap()),
        PreviewResult::Failed { .. } => None,
    };
    let fetched = backend
        .range_bytes
        .load(std::sync::atomic::Ordering::SeqCst);
    backend.close_preview("garage-1");
    backend.delete_archive("photos.zip".into()).await.unwrap();
    clean(&backend, &bucket).await;

    assert_eq!(uploaded, rckeep_lib::transfers::Step::Done);
    assert_eq!(
        top.unwrap(),
        [ContentEntry {
            name: "2024".into(),
            kind: EntryKind::Folder,
            size: 0
        }]
    );
    assert_eq!(year.unwrap().len(), 2);
    assert_eq!(copy.expect("the preview is ready"), picture);
    println!("range bytes fetched on Garage: {fetched}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the Garage test bucket"]
async fn an_archive_is_renamed_and_converted_there_and_back() {
    use rckeep_lib::library::Kind;
    use rckeep_lib::transfers::Step;
    use rckeep_lib::upload::UploadRequest;

    let _turn = BUCKET_TURN.lock().await;
    let input = garage();
    let bucket = input.bucket.clone();
    let (_fake, _, backend, log) = signed_in().await;
    assert!(matches!(
        connect(&backend, input).await,
        ConnectResult::Connected(_)
    ));
    clean(&backend, &bucket).await;
    backend.create_archive().await.unwrap();

    let scratch = tempfile::TempDir::new().unwrap();
    let folder = scratch.path().join("small");
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    std::fs::write(folder.join("a.txt"), "alpha").unwrap();
    std::fs::write(folder.join("sub/b.txt"), "beta").unwrap();
    let request = UploadRequest {
        path: folder.to_string_lossy().into_owned(),
        name: "gtest".into(),
        zip: false,
        replace: false,
    };
    let id = backend.start_upload(request).await.unwrap();
    let mut results = vec![
        common::ended_within(&log, &id, 120)
            .await
            .last()
            .unwrap()
            .step,
    ];
    let uploaded = backend.list_archives().await.unwrap()[0].uploaded.clone();

    let id = backend
        .start_rename("gtest".into(), "gtest-2".into())
        .await
        .unwrap();
    results.push(
        common::ended_within(&log, &id, 120)
            .await
            .last()
            .unwrap()
            .step,
    );
    let renamed = backend.list_archives().await.unwrap();
    let id = backend.start_convert("gtest-2".into()).await.unwrap();
    results.push(
        common::ended_within(&log, &id, 120)
            .await
            .last()
            .unwrap()
            .step,
    );
    let zipped = backend.list_archives().await.unwrap();
    let id = backend.start_convert("gtest-2.zip".into()).await.unwrap();
    results.push(
        common::ended_within(&log, &id, 120)
            .await
            .last()
            .unwrap()
            .step,
    );
    let back = backend.list_archives().await.unwrap();
    let verified = backend
        .cryptcheck(&folder, "gtest-2", Kind::Folder, |_| {})
        .await;

    for archive in backend.list_archives().await.unwrap() {
        backend.delete_archive(archive.name).await.unwrap();
    }
    clean(&backend, &bucket).await;

    assert_eq!(results, [Step::Done; 4]);
    assert_eq!(
        (renamed[0].name.as_str(), renamed[0].uploaded.as_str()),
        ("gtest-2", uploaded.as_str())
    );
    assert_eq!(
        (zipped[0].name.as_str(), zipped[0].kind),
        ("gtest-2.zip", Kind::File)
    );
    assert_eq!(
        (back[0].name.as_str(), back[0].kind),
        ("gtest-2", Kind::Folder)
    );
    verified.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the Garage test bucket"]
async fn a_rename_cut_short_after_its_copies_is_finished_and_undone_and_a_cancelled_one_leaves_no_copy()
 {
    use rckeep_lib::library::{self, Kind};
    use rckeep_lib::transfers::Step;

    let _turn = BUCKET_TURN.lock().await;
    let input = garage();
    let bucket = input.bucket.clone();
    let (_fake, _, backend, log) = signed_in().await;
    connect(&backend, input).await;
    clean(&backend, &bucket).await;
    backend.create_archive().await.unwrap();
    let client = backend.engine().await.unwrap().client().clone();
    let scratch = tempfile::TempDir::new().unwrap();
    let folder = scratch.path().join("folder");
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    std::fs::write(folder.join("a.txt"), "alpha").unwrap();
    std::fs::write(folder.join("sub/b.bin"), common::noise(300_000, 1)).unwrap();
    // Sent in parts, and copied by the storage in one piece or in parts of its own.
    let file = scratch.path().join("file");
    std::fs::write(&file, common::noise(80_000_000, 2)).unwrap();

    let mut seen = Vec::new();
    for (kind, local, name, to) in [
        (Kind::Folder, &folder, "gfolder", "gfolder-2"),
        (Kind::File, &file, "gfile", "gfile-2"),
    ] {
        let request = common::request(local, name, false, false);
        let id = backend.start_upload(request).await.unwrap();
        let uploaded = common::ended_within(&log, &id, 300).await;
        assert_eq!(uploaded.last().unwrap().step, Step::Done, "{uploaded:?}");
        let archive = library::read(&client, name).await.unwrap().unwrap();
        for direction in ["back", "forward"] {
            // As a crash leaves it when everything is copied and nothing was deleted yet.
            let (method, params) = match kind {
                Kind::Folder => (
                    "sync/copy",
                    json!({ "srcFs": format!("vault:{name}"), "dstFs": format!("vault:{to}"), "_config": { "Immutable": true } }),
                ),
                Kind::File => (
                    "operations/copyfile",
                    json!({ "srcFs": "vault:", "srcRemote": name, "dstFs": "vault:", "dstRemote": to, "_config": { "Immutable": true } }),
                ),
            };
            client.call(method, params).await.unwrap();
            let objects = library::objects(&client, to, kind).await.unwrap();
            let marker = json!({
                "from": name, "to": to, "direction": direction, "owner": "gone", "heartbeat": "2026-01-01T00:00:00Z",
                "archive": archive,
                "stored": { "files": objects.len(), "bytes": objects.values().sum::<u64>() },
            });
            client
                .upload_file(
                    "vault:.rckeep",
                    "",
                    &format!(".pending-rename-{name}.json"),
                    marker.to_string().into_bytes(),
                )
                .await
                .unwrap();
            let listed: Vec<String> = backend
                .list_archives()
                .await
                .unwrap()
                .into_iter()
                .map(|archive| archive.name)
                .collect();
            let left = rckeep_lib::rename::list_pending(&client).await.unwrap();
            let kept = if direction == "back" { name } else { to };
            let other = if direction == "back" { to } else { name };
            let whole = backend.cryptcheck(local, kept, kind, |_| {}).await;
            let gone = library::objects(&client, other, kind).await.unwrap();
            seen.push((
                kind,
                direction,
                listed.contains(&kept.to_string()) && !listed.contains(&other.to_string()),
                left.len(),
                whole.is_ok(),
                gone.len(),
            ));
        }
        // And one that the owner cancels.
        let id = backend.start_rename(to.into(), name.into()).await.unwrap();
        backend.cancel_transfer(&id);
        let ended = common::ended_within(&log, &id, 300).await;
        let step = ended.last().unwrap().step;
        let whole = backend.cryptcheck(local, to, kind, |_| {}).await;
        let copies = library::objects(&client, name, kind).await.unwrap();
        seen.push((
            kind,
            "cancelled",
            step == Step::Cancelled,
            0,
            whole.is_ok(),
            copies.len(),
        ));
        backend.delete_archive(to.into()).await.unwrap();
    }
    // A folder without files has nothing under its name that the storage could copy.
    let empty = scratch.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let request = common::request(&empty, "gempty", false, false);
    let id = backend.start_upload(request).await.unwrap();
    common::ended_within(&log, &id, 120).await;
    let id = backend
        .start_rename("gempty".into(), "gempty-2".into())
        .await
        .unwrap();
    let ended = common::ended_within(&log, &id, 120).await;
    let renamed = ended.last().unwrap().clone();
    clean(&backend, &bucket).await;
    assert_eq!(renamed.step, Step::Done, "{renamed:?}");
    for (kind, what, listed, markers, whole, left) in seen {
        assert!(
            listed && markers == 0 && whole && left == 0,
            "{kind:?} {what}: listed {listed}, markers {markers}, whole {whole}, left {left}"
        );
    }
}
