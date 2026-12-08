//! Renaming and converting archives through the queue, against a local S3 endpoint.

mod common;

use std::collections::BTreeSet;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use rckeep_lib::awake::Awake;
use rckeep_lib::backend::{Backend, IN_USE};
use rckeep_lib::convert::NO_SPACE;
use rckeep_lib::library::{self, Kind};
use rckeep_lib::rename::restore_move;
use rckeep_lib::transfers::{Cancel, Step, TransferKind, TransferProgress};
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::Mutex;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use common::{
    S3Harness, assert_same_tree, backend_logging, ended, files_under, noise, ready, request,
    started, upload,
};

/// Conversions use temporary folders in the shared temp directory, so the tests that count them take turns.
static TURN: Mutex<()> = Mutex::const_new(());

/// A folder with a nested tree of files.
fn tree() -> TempDir {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir_all(dir.path().join("sub/deeper")).unwrap();
    std::fs::write(dir.path().join("a.txt"), "alpha").unwrap();
    std::fs::write(dir.path().join("sub/b.bin"), noise(150_000, 1)).unwrap();
    std::fs::write(dir.path().join("sub/deeper/c.txt"), "gamma").unwrap();
    dir
}

/// Writes a zip holding `tree()`'s files at `path`.
fn zip_of_tree(path: &Path) {
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, content) in [
        ("a.txt", b"alpha".to_vec()),
        ("sub/b.bin", noise(150_000, 1)),
        ("sub/deeper/c.txt", b"gamma".to_vec()),
    ] {
        zip.start_file(name, options).unwrap();
        zip.write_all(&content).unwrap();
    }
    zip.finish().unwrap();
}

/// The steps of a transfer's events, without repeats.
fn steps(events: &[TransferProgress]) -> Vec<Step> {
    let mut steps: Vec<Step> = events.iter().map(|event| event.step).collect();
    steps.dedup();
    steps
}

/// Every temporary conversion folder that exists right now.
fn convert_temps() -> BTreeSet<PathBuf> {
    common::in_work("convert-").into_iter().collect()
}

/// The names of the archives currently listed, sorted.
async fn listed(backend: &Backend) -> Vec<String> {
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

/// The files under the bucket's vault right now.
fn stored(harness: &S3Harness) -> BTreeSet<PathBuf> {
    files_under(&harness.create_bucket("shelf").join("vault"))
        .into_iter()
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn renaming_a_folder_and_a_file_moves_them_whole_and_keeps_their_dates() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = tree();
    let source = TempDir::new().unwrap();
    let file = source.path().join("report.pdf");
    std::fs::write(&file, noise(200_000, 2)).unwrap();
    upload(
        &backend,
        &log,
        request(folder.path(), "facturi-2022", false, false),
    )
    .await;
    upload(&backend, &log, request(&file, "report.pdf", false, false)).await;
    let before = backend.list_archives().await.unwrap();

    let id = backend
        .start_rename("facturi-2022".into(), "facturi-2022-firma".into())
        .await
        .unwrap();
    let events = ended(&log, &id).await;
    assert_eq!(
        steps(&events),
        [Step::Queued, Step::Moving, Step::Done],
        "{events:?}"
    );
    let size = before.iter().find(|archive| archive.name == "facturi-2022");
    common::assert_fills_once(&events, size.unwrap().size);
    assert_eq!(events[0].kind, TransferKind::Rename);
    let id = backend
        .start_rename("report.pdf".into(), "raport.pdf".into())
        .await
        .unwrap();
    assert_eq!(ended(&log, &id).await.last().unwrap().step, Step::Done);

    assert_eq!(listed(&backend).await, ["facturi-2022-firma", "raport.pdf"]);
    for (old, new) in [
        ("facturi-2022", "facturi-2022-firma"),
        ("report.pdf", "raport.pdf"),
    ] {
        let was = before.iter().find(|archive| archive.name == old).unwrap();
        let now = backend
            .list_archives()
            .await
            .unwrap()
            .into_iter()
            .find(|archive| archive.name == new)
            .unwrap();
        assert_eq!(
            (was.kind, was.size, &was.uploaded),
            (now.kind, now.size, &now.uploaded),
            "{new}"
        );
    }
    backend
        .cryptcheck(folder.path(), "facturi-2022-firma", Kind::Folder, |_| {})
        .await
        .unwrap();
    backend
        .cryptcheck(&file, "raport.pdf", Kind::File, |_| {})
        .await
        .unwrap();
    // The old names hold nothing any more.
    let client = backend.engine().await.unwrap().client().clone();
    let top = client
        .call("operations/list", json!({ "fs": "vault:", "remote": "" }))
        .await
        .unwrap();
    let names: Vec<&str> = top["list"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["Name"].as_str().unwrap())
        .collect();
    assert!(
        !names.contains(&"facturi-2022") && !names.contains(&"report.pdf"),
        "{names:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_taken_or_invalid_new_name_is_refused_and_nothing_moves() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = tree();
    upload(&backend, &log, request(folder.path(), "one", false, false)).await;
    upload(&backend, &log, request(folder.path(), "two", false, false)).await;
    let before = stored(&harness);

    assert_eq!(
        backend
            .start_rename("one".into(), "two".into())
            .await
            .unwrap_err(),
        "name exists"
    );
    assert_eq!(
        backend
            .start_rename("one".into(), "Bad Name".into())
            .await
            .unwrap_err(),
        "invalid name"
    );
    assert_eq!(
        backend
            .start_rename("one".into(), "one".into())
            .await
            .unwrap_err(),
        "invalid name"
    );
    assert!(
        backend
            .start_rename("absent".into(), "fresh".into())
            .await
            .is_err()
    );
    assert_eq!(listed(&backend).await, ["one", "two"]);
    assert_eq!(stored(&harness), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_rename_leaves_the_archive_listed_and_whole_under_its_old_name() {
    let harness = S3Harness::start(false).await;
    let (secrets, _, _) = ready(&harness, "shelf").await;
    // Cancel from the first progress of the move that has seen bytes, whether the move is still running or just done.
    let slot: Arc<OnceLock<Backend>> = Arc::default();
    let (backend, log) = backend_logging(&secrets, Awake::none(), {
        let slot = slot.clone();
        move |event| {
            if event.kind == TransferKind::Rename
                && event.step == Step::Moving
                && event.bytes > 0
                && let Some(backend) = slot.get()
            {
                backend.cancel_transfer(&event.id);
            }
        }
    });
    slot.set(backend.clone()).ok();
    let folder = tree();
    upload(
        &backend,
        &log,
        request(folder.path(), "archive", false, false),
    )
    .await;
    let before = backend.list_archives().await.unwrap();

    let id = backend
        .start_rename("archive".into(), "renamed".into())
        .await
        .unwrap();
    let events = ended(&log, &id).await;

    assert_eq!(events.last().unwrap().step, Step::Cancelled, "{events:?}");
    assert_eq!(backend.list_archives().await.unwrap(), before);
    backend
        .cryptcheck(folder.path(), "archive", Kind::Folder, |_| {})
        .await
        .unwrap();
    let client = backend.engine().await.unwrap().client().clone();
    let top = client
        .call("operations/list", json!({ "fs": "vault:", "remote": "" }))
        .await
        .unwrap();
    assert!(
        top["list"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["Name"] != "renamed")
    );
    // The names are free again.
    let id = backend
        .start_rename("archive".into(), "renamed".into())
        .await;
    assert!(id.is_ok(), "{id:?}");
    // The hook holds the backend, which holds the hook: stop rclone by hand.
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn restoring_a_half_moved_folder_puts_every_object_back() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = tree();
    upload(
        &backend,
        &log,
        request(folder.path(), "whole", false, false),
    )
    .await;
    let client = backend.engine().await.unwrap().client().clone();
    // A move that stopped after one file: it now lives under the new name, the rest under the old one.
    client
        .call("operations/movefile", json!({
            "srcFs": "vault:whole", "srcRemote": "sub/b.bin", "dstFs": "vault:half", "dstRemote": "sub/b.bin",
        }))
        .await
        .unwrap();
    assert!(
        backend
            .cryptcheck(folder.path(), "whole", Kind::Folder, |_| {})
            .await
            .is_err()
    );

    restore_move(&client, "whole", "half", Kind::Folder, &Cancel::default())
        .await
        .unwrap();

    backend
        .cryptcheck(folder.path(), "whole", Kind::Folder, |_| {})
        .await
        .unwrap();
    let left = client
        .call(
            "operations/list",
            json!({ "fs": "vault:half", "remote": "", "opt": { "recurse": true } }),
        )
        .await
        .unwrap();
    assert!(
        left["list"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["IsDir"] == true),
        "{left}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zip_converts_to_a_folder_with_every_entry_and_the_zip_is_removed() {
    let _turn = TURN.lock().await;
    let before = convert_temps();
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let source = TempDir::new().unwrap();
    let zip = source.path().join("photos.zip");
    zip_of_tree(&zip);
    upload(&backend, &log, request(&zip, "photos.zip", false, false)).await;
    let size = backend.list_archives().await.unwrap()[0].size;

    let id = backend.start_convert("photos.zip".into()).await.unwrap();
    let events = ended(&log, &id).await;
    assert_eq!(
        steps(&events),
        [
            Step::Queued,
            Step::Downloading,
            Step::Verifying,
            Step::Unpacking,
            Step::Uploading,
            Step::Verifying,
            Step::Done
        ],
        "{events:?}"
    );
    common::assert_fills_once(&events, size);
    assert_eq!(events[0].kind, TransferKind::Convert);

    let archives = backend.list_archives().await.unwrap();
    assert_eq!(archives.len(), 1);
    assert_eq!(
        (archives[0].name.as_str(), archives[0].kind),
        ("photos", Kind::Folder)
    );
    let destination = TempDir::new().unwrap();
    let id = backend
        .start_download(
            "photos".into(),
            destination.path().to_string_lossy().into_owned(),
        )
        .unwrap();
    let saved = ended(&log, &id)
        .await
        .last()
        .unwrap()
        .saved_to
        .clone()
        .unwrap();
    assert_same_tree(tree().path(), Path::new(&saved));
    assert_eq!(convert_temps(), before, "the temporary folder is gone");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_and_a_single_file_convert_to_zips_that_hold_the_same_bytes() {
    let _turn = TURN.lock().await;
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let root = TempDir::new().unwrap();
    let preview_root = TempDir::new().unwrap();
    let backend = backend.with_preview_root(preview_root.path().join("preview"));
    let folder = tree();
    let file = root.path().join("report.pdf");
    std::fs::write(&file, noise(250_000, 7)).unwrap();
    upload(&backend, &log, request(folder.path(), "tree", false, false)).await;
    upload(&backend, &log, request(&file, "report.pdf", false, false)).await;
    let listed_before = backend.list_archives().await.unwrap();
    let size = listed_before.iter().find(|archive| archive.name == "tree");

    let id = backend.start_convert("tree".into()).await.unwrap();
    let events = ended(&log, &id).await;
    assert_eq!(
        steps(&events),
        [
            Step::Queued,
            Step::Downloading,
            Step::Verifying,
            Step::Zipping,
            Step::Preparing,
            Step::Uploading,
            Step::Verifying,
            Step::Done
        ],
        "{events:?}"
    );
    common::assert_fills_once(&events, size.unwrap().size);
    let id = backend.start_convert("report.pdf".into()).await.unwrap();
    assert_eq!(ended(&log, &id).await.last().unwrap().step, Step::Done);

    assert_eq!(listed(&backend).await, ["report-pdf.zip", "tree.zip"]);
    // The folder zip holds the tree: unpack it and compare.
    let destination = TempDir::new().unwrap();
    let id = backend
        .start_download(
            "tree.zip".into(),
            destination.path().to_string_lossy().into_owned(),
        )
        .unwrap();
    let zip = ended(&log, &id)
        .await
        .last()
        .unwrap()
        .saved_to
        .clone()
        .unwrap();
    let id = backend.start_unzip(zip).unwrap();
    let unpacked = ended(&log, &id)
        .await
        .last()
        .unwrap()
        .saved_to
        .clone()
        .unwrap();
    assert_same_tree(folder.path(), Path::new(&unpacked));
    // The single-file zip holds that one file.
    let entries = backend
        .list_contents("report-pdf.zip".into(), String::new())
        .await
        .unwrap();
    assert_eq!(entries.len(), 1);
    let preview = backend
        .prepare_preview(
            "r".into(),
            "report-pdf.zip".into(),
            Some("report.pdf".into()),
        )
        .await;
    let rckeep_lib::preview::PreviewResult::Ready { path, .. } = preview else {
        panic!("{preview:?}")
    };
    assert_eq!(std::fs::read(path).unwrap(), std::fs::read(&file).unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_is_not_a_zip_is_refused_before_anything_is_queued_or_written() {
    let _turn = TURN.lock().await;
    let before_temps = convert_temps();
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let source = TempDir::new().unwrap();
    // A file that is a zip only by name: its index cannot be read, which the size check needs.
    let broken = source.path().join("broken.zip");
    std::fs::write(&broken, noise(40_000, 3)).unwrap();
    upload(&backend, &log, request(&broken, "broken.zip", false, false)).await;
    let listed_before = backend.list_archives().await.unwrap();
    let files_before = stored(&harness);

    let refused = backend.start_convert("broken.zip".into()).await;

    assert!(refused.unwrap_err().contains("Zip"));
    assert_eq!(backend.active_transfers(), 0);
    assert_eq!(backend.list_archives().await.unwrap(), listed_before);
    assert_eq!(stored(&harness), files_before);
    backend
        .cryptcheck(&broken, "broken.zip", Kind::File, |_| {})
        .await
        .unwrap();
    assert_eq!(convert_temps(), before_temps);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_converted_copy_that_does_not_verify_is_removed_and_the_original_stays() {
    let _turn = TURN.lock().await;
    let harness = S3Harness::start(false).await;
    let bucket = harness.create_bucket("shelf");
    let (secrets, _, _) = ready(&harness, "shelf").await;
    // When verification starts, one stored byte of the new copy (a file the original did not have) changes.
    let known: Arc<std::sync::Mutex<BTreeSet<PathBuf>>> = Arc::default();
    let damaged = std::sync::atomic::AtomicBool::new(false);
    let (backend, log) = backend_logging(&secrets, Awake::none(), {
        let known = known.clone();
        move |event| {
            if event.kind == TransferKind::Convert && event.step == Step::Verifying {
                let known = known.lock().unwrap();
                let fresh = files_under(&bucket.join("vault"))
                    .into_iter()
                    .filter(|path| !known.contains(path))
                    .max_by_key(|path| std::fs::metadata(path).unwrap().len());
                // What was downloaded is verified first, before there is a new copy.
                let Some(fresh) = fresh else { return };
                // Once: the check reports its progress many times over.
                if damaged.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                let mut bytes = std::fs::read(&fresh).unwrap();
                bytes[100] ^= 0xff;
                std::fs::write(&fresh, bytes).unwrap();
            }
        }
    });
    let folder = tree();
    upload(&backend, &log, request(folder.path(), "tree", false, false)).await;
    let files_before = stored(&harness);
    *known.lock().unwrap() = files_before.clone();
    let listed_before = backend.list_archives().await.unwrap();

    let id = backend.start_convert("tree".into()).await.unwrap();
    let events = ended(&log, &id).await;

    let last = events.last().unwrap();
    assert_eq!(last.step, Step::Failed);
    assert!(
        last.error.as_ref().unwrap().contains("does not match"),
        "{last:?}"
    );
    assert_eq!(backend.list_archives().await.unwrap(), listed_before);
    assert_eq!(
        stored(&harness),
        files_before,
        "the half-uploaded target was deleted"
    );
    backend
        .cryptcheck(folder.path(), "tree", Kind::Folder, |_| {})
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_conversion_leaves_the_original_listed_and_nothing_of_the_target() {
    let _turn = TURN.lock().await;
    let before_temps = convert_temps();
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("big.bin"), noise(3_000_000, 4)).unwrap();
    upload(&backend, &log, request(folder.path(), "big", false, false)).await;
    let listed_before = backend.list_archives().await.unwrap();
    let files_before = stored(&harness);
    common::throttle(&backend, "1M").await;

    let id = backend.start_convert("big".into()).await.unwrap();
    // Wait until the converted copy is on its way up, then cancel.
    for _ in 0..300 {
        if log
            .lock()
            .unwrap()
            .iter()
            .any(|event| event.id == id && event.step == Step::Uploading && event.bytes > 0)
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    backend.cancel_transfer(&id);
    let events = ended(&log, &id).await;
    common::throttle(&backend, "off").await;

    assert_eq!(events.last().unwrap().step, Step::Cancelled, "{events:?}");
    assert_eq!(backend.list_archives().await.unwrap(), listed_before);
    assert_eq!(stored(&harness), files_before);
    assert_eq!(convert_temps(), before_temps);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversion_without_room_is_refused_before_anything_starts() {
    let _turn = TURN.lock().await;
    let harness = S3Harness::start(false).await;
    let (backend, log, secrets) = started(&harness).await;
    let folder = tree();
    upload(&backend, &log, request(folder.path(), "tree", false, false)).await;
    let size = backend.list_archives().await.unwrap()[0].size;
    let files_before = stored(&harness);

    let (short, _) = backend_logging(&secrets, Awake::none(), |_| {});
    let short = short.with_free_space(move |_| Ok(size * 2 - 1));
    assert_eq!(
        short.start_convert("tree".into()).await.unwrap_err(),
        NO_SPACE
    );
    assert_eq!(short.active_transfers(), 0);
    assert_eq!(stored(&harness), files_before);

    // Exactly twice the size is enough.
    let (enough, enough_log) = backend_logging(&secrets, Awake::none(), |_| {});
    let enough = enough.with_free_space(move |_| Ok(size * 2));
    let id = enough.start_convert("tree".into()).await.unwrap();
    assert_eq!(
        ended(&enough_log, &id).await.last().unwrap().step,
        Step::Done
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_converted_name_that_is_taken_or_already_claimed_is_refused() {
    let _turn = TURN.lock().await;
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = tree();
    upload(
        &backend,
        &log,
        request(folder.path(), "tree-2", true, false),
    )
    .await;
    let source = TempDir::new().unwrap();
    let zip = source.path().join("tree.zip");
    zip_of_tree(&zip);
    upload(&backend, &log, request(&zip, "tree.zip", false, false)).await;
    // Written directly: an upload of `tree` is refused while `tree.zip` exists.
    let client = backend.engine().await.unwrap().client().clone();
    library::write(
        &client,
        "tree",
        &crate::common::manifest_of("tree", Kind::Folder, 1),
    )
    .await
    .unwrap();
    // `tree.zip` already exists, so `tree` cannot become it, and `tree.zip` cannot become `tree`.
    assert_eq!(
        backend.start_convert("tree".into()).await.unwrap_err(),
        "name exists"
    );
    assert_eq!(
        backend.start_convert("tree.zip".into()).await.unwrap_err(),
        "name exists"
    );

    common::throttle(&backend, "512k").await;
    let id = backend.start_convert("tree-2.zip".into()).await.unwrap();
    assert_eq!(
        backend
            .start_rename("tree-2.zip".into(), "else".into())
            .await
            .unwrap_err(),
        "name exists",
        "claimed by the running conversion"
    );
    backend.cancel_transfer(&id);
    ended(&log, &id).await;
    common::throttle(&backend, "off").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_update_lock_refuses_renames_and_conversions_too() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = tree();
    upload(&backend, &log, request(folder.path(), "tree", false, false)).await;
    assert!(backend.begin_update());
    assert_eq!(
        backend
            .start_rename("tree".into(), "other".into())
            .await
            .unwrap_err(),
        "updating"
    );
    assert_eq!(
        backend.start_convert("tree".into()).await.unwrap_err(),
        "updating"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_archive_that_an_upload_holds_is_not_deleted_until_the_upload_ends() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = tree();
    upload(&backend, &log, request(folder.path(), "tree", false, false)).await;
    upload(
        &backend,
        &log,
        request(folder.path(), "other", false, false),
    )
    .await;
    common::throttle(&backend, "300k").await;

    let id = backend
        .start_upload(request(folder.path(), "tree", false, true))
        .await
        .unwrap();
    // Queued, and then running.
    assert_eq!(
        backend.delete_archive("tree".into()).await.unwrap_err(),
        IN_USE
    );
    wait_for_bytes(&log, &id, Step::Uploading).await;
    assert_eq!(
        backend.delete_archive("tree".into()).await.unwrap_err(),
        IN_USE
    );
    assert_eq!(listed(&backend).await, ["other", "tree"]);
    backend.delete_archive("other".into()).await.unwrap();
    // The deletion gave its name back.
    upload(
        &backend,
        &log,
        request(folder.path(), "other", false, false),
    )
    .await;

    let events = ended(&log, &id).await;
    common::throttle(&backend, "off").await;
    assert_eq!(events.last().unwrap().step, Step::Done, "{events:?}");
    backend
        .cryptcheck(folder.path(), "tree", Kind::Folder, |_| {})
        .await
        .unwrap();
    backend.delete_archive("tree".into()).await.unwrap();
    assert_eq!(listed(&backend).await, ["other"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_archive_that_a_conversion_holds_is_not_deleted_under_either_name() {
    let _turn = TURN.lock().await;
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = tree();
    upload(&backend, &log, request(folder.path(), "tree", false, false)).await;
    common::throttle(&backend, "512k").await;

    let id = backend.start_convert("tree".into()).await.unwrap();
    for name in ["tree", "tree.zip"] {
        assert_eq!(
            backend.delete_archive(name.into()).await.unwrap_err(),
            IN_USE
        );
    }
    backend.cancel_transfer(&id);
    ended(&log, &id).await;
    common::throttle(&backend, "off").await;

    assert_eq!(listed(&backend).await, ["tree"]);
    backend
        .cryptcheck(folder.path(), "tree", Kind::Folder, |_| {})
        .await
        .unwrap();
    backend.delete_archive("tree".into()).await.unwrap();
}

/// Waits until `step` of the transfer `id` has moved some bytes.
async fn wait_for_bytes(log: &common::Log, id: &str, step: Step) {
    for _ in 0..300 {
        if log
            .lock()
            .unwrap()
            .iter()
            .any(|event| event.id == id && event.step == step && event.bytes > 0)
        {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("{id} never moved bytes in {step:?}");
}
