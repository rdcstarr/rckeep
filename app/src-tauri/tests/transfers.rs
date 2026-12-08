//! Uploads, downloads and unpacking through the queue, against a local S3 endpoint.

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rckeep_lib::awake::Awake;
use rckeep_lib::library::{self, Kind};
use rckeep_lib::transfers::{Step, TransferProgress};
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::Mutex;

use common::{
    S3Harness, assert_same_tree, backend_logging, ended, files_under, noise, ready, request,
    started, upload,
};

/// Zip uploads create temporary files in the shared temp folder, so the tests that look at it take turns.
static ZIP_TURN: Mutex<()> = Mutex::const_new(());

/// A folder with a nested tree of files.
fn tree() -> TempDir {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir_all(dir.path().join("sub/deeper")).unwrap();
    std::fs::write(dir.path().join("a.txt"), "alpha").unwrap();
    std::fs::write(dir.path().join("sub/b.bin"), noise(200_000, 1)).unwrap();
    std::fs::write(dir.path().join("sub/deeper/c.txt"), "gamma").unwrap();
    dir
}

/// The steps of a transfer, without repeats.
fn steps(events: &[TransferProgress]) -> Vec<Step> {
    let mut steps: Vec<Step> = events.iter().map(|event| event.step).collect();
    steps.dedup();
    steps
}

/// The temporary zips that exist right now.
fn temp_zips() -> Vec<PathBuf> {
    common::in_work("zip-")
}

#[tokio::test]
async fn a_file_upload_is_verified_listed_and_leaves_the_original_alone() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let source = TempDir::new().unwrap();
    let original = source.path().join("Report Final.pdf");
    std::fs::write(&original, noise(300_000, 7)).unwrap();
    let before = (
        std::fs::read(&original).unwrap(),
        std::fs::metadata(&original).unwrap().modified().unwrap(),
    );

    let events = upload(
        &backend,
        &log,
        request(&original, "report-final.pdf", false, false),
    )
    .await;

    assert_eq!(
        steps(&events),
        [
            Step::Queued,
            Step::Preparing,
            Step::Uploading,
            Step::Verifying,
            Step::Done
        ]
    );
    common::assert_fills_once(&events, 300_000);
    let done = events.last().unwrap();
    assert_eq!(
        (
            done.name.as_str(),
            done.error.clone(),
            done.bytes,
            done.total_bytes
        ),
        ("report-final.pdf", None, 300_000, 300_000)
    );
    let listed = backend.list_archives().await.unwrap();
    assert_eq!(
        (listed[0].name.as_str(), listed[0].kind, listed[0].size),
        ("report-final.pdf", Kind::File, 300_000)
    );
    assert_eq!(
        before,
        (
            std::fs::read(&original).unwrap(),
            std::fs::metadata(&original).unwrap().modified().unwrap()
        )
    );
    backend
        .cryptcheck(&original, "report-final.pdf", Kind::File, |_| {})
        .await
        .unwrap();
}

#[tokio::test]
async fn a_folder_upload_is_verified_and_listed_as_a_folder() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = tree();
    let events = upload(
        &backend,
        &log,
        request(folder.path(), "projects", false, false),
    )
    .await;
    assert_eq!(
        steps(&events),
        [Step::Queued, Step::Uploading, Step::Verifying, Step::Done],
        "nothing is read ahead of sending a folder"
    );
    common::assert_fills_once(&events, 200_000 + 5 + 5);
    let listed = backend.list_archives().await.unwrap();
    assert_eq!(
        (listed[0].kind, listed[0].size),
        (Kind::Folder, 200_000 + 5 + 5)
    );
    assert_eq!(
        std::fs::read_to_string(folder.path().join("a.txt")).unwrap(),
        "alpha"
    );
}

#[tokio::test]
async fn a_zipped_folder_is_stored_as_a_zip_and_its_temporary_file_is_removed() {
    let _turn = ZIP_TURN.lock().await;
    let before = temp_zips();
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = tree();
    let events = upload(
        &backend,
        &log,
        request(folder.path(), "projects", true, false),
    )
    .await;
    assert_eq!(
        steps(&events),
        [
            Step::Queued,
            Step::Zipping,
            Step::Preparing,
            Step::Uploading,
            Step::Verifying,
            Step::Done
        ]
    );
    common::assert_fills_once(&events, 200_000 + 5 + 5);
    let listed = backend.list_archives().await.unwrap();
    assert_eq!(
        (listed[0].name.as_str(), listed[0].kind),
        ("projects.zip", Kind::File)
    );
    assert_eq!(temp_zips(), before);
    // A zip name must not carry its own extension, and only folders are zipped.
    assert!(
        backend
            .start_upload(request(folder.path(), "projects.pdf", true, false))
            .await
            .is_err()
    );
    assert!(
        backend
            .start_upload(request(&folder.path().join("a.txt"), "a", true, false))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_stored_copy_that_does_not_match_fails_the_upload_and_leaves_nothing() {
    let harness = S3Harness::start(false).await;
    let bucket = harness.create_bucket("shelf");
    let (secrets, _, _) = ready(&harness, "shelf").await;
    // Between the copy and the check, one stored byte changes, once: the check reports its progress many times over.
    let once = AtomicBool::new(true);
    let (backend, log) = backend_logging(&secrets, Awake::none(), move |event| {
        if event.step == Step::Verifying && once.swap(false, Ordering::SeqCst) {
            let stored = files_under(&bucket.join("vault"))
                .into_iter()
                .max_by_key(|path| std::fs::metadata(path).unwrap().len())
                .unwrap();
            let mut bytes = std::fs::read(&stored).unwrap();
            bytes[100] ^= 0xff;
            std::fs::write(&stored, bytes).unwrap();
        }
    });
    let folder = tree();
    let events = upload(
        &backend,
        &log,
        request(folder.path(), "projects", false, false),
    )
    .await;

    let last = events.last().unwrap();
    assert_eq!(last.step, Step::Failed);
    assert!(
        last.error.as_ref().unwrap().contains("does not match"),
        "{last:?}"
    );
    assert!(backend.list_archives().await.unwrap().is_empty());
    // Only the vault's check file remains: the failed data was purged.
    assert_eq!(
        files_under(&harness.create_bucket("shelf").join("vault")).len(),
        1
    );
    assert_eq!(
        std::fs::read_to_string(folder.path().join("a.txt")).unwrap(),
        "alpha"
    );
}

#[tokio::test]
async fn cancelling_an_upload_lists_nothing_and_purges_what_was_written() {
    let _turn = ZIP_TURN.lock().await;
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("big.bin"), noise(4_000_000, 3)).unwrap();
    common::throttle(&backend, "512k").await;

    let id = backend
        .start_upload(request(folder.path(), "projects", true, false))
        .await
        .unwrap();
    for _ in 0..200 {
        if log
            .lock()
            .unwrap()
            .iter()
            .any(|event| event.step == Step::Uploading && event.bytes > 0)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    backend.cancel_transfer(&id);
    let events = ended(&log, &id).await;

    assert_eq!(events.last().unwrap().step, Step::Cancelled);
    assert!(backend.list_archives().await.unwrap().is_empty());
    assert_eq!(
        files_under(&harness.create_bucket("shelf").join("vault")).len(),
        1
    );
    assert!(temp_zips().is_empty());
}

#[tokio::test]
async fn cancelling_an_upload_while_rclone_reads_its_file_before_sending_ends_it_at_once() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = TempDir::new().unwrap();
    let file = folder.path().join("huge.zip");
    // Sparse, so it takes no room; rclone still reads and encrypts all of it for its checksum before sending a byte, which takes
    // about a minute and does not heed a stop.
    std::fs::File::create(&file)
        .unwrap()
        .set_len(32 << 30)
        .unwrap();

    let id = backend
        .start_upload(request(&file, "huge.zip", false, false))
        .await
        .unwrap();
    // Until the read is seen going forward: then rclone is in the middle of it.
    let read = |event: &TransferProgress| {
        event.step == Step::Preparing && event.measured && event.bytes > 0
    };
    for _ in 0..400 {
        if log
            .lock()
            .unwrap()
            .iter()
            .filter(|event| read(event))
            .count()
            >= 2
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let cancelled_at = std::time::Instant::now();
    backend.cancel_transfer(&id);
    let events = common::ended_within(&log, &id, 120).await;
    let took = cancelled_at.elapsed();

    let prepared: Vec<_> = events.iter().filter(|event| read(event)).collect();
    assert!(prepared.len() >= 2, "{events:?}");
    assert!(
        prepared
            .windows(2)
            .all(|pair| pair[0].bytes <= pair[1].bytes && pair[0].percent <= pair[1].percent)
    );
    assert!(
        prepared
            .iter()
            .all(|event| event.percent < 25 && event.size == 32 << 30)
    );
    assert!(
        events.iter().all(|event| event.step != Step::Uploading),
        "cancelled before the first byte went out"
    );
    // The row says it is stopping at once, from where it was, and so does every event until the end.
    let asked = events.iter().position(|event| event.cancelling).unwrap();
    assert_eq!(events[asked].step, Step::Preparing);
    assert!(events[asked..].iter().all(|event| event.cancelling));
    assert_eq!(events.last().unwrap().step, Step::Cancelled);
    // rclone heeds no stop while it reads for the checksum, so its process is ended a second after the cancel, not five.
    assert!(took < Duration::from_secs(3), "the cancel took {took:?}");
    assert!(backend.list_archives().await.unwrap().is_empty());
    assert_eq!(std::fs::metadata(&file).unwrap().len(), 32 << 30);
}

#[tokio::test]
async fn an_existing_name_is_refused_unless_replacing_and_a_zip_clashes_with_its_bare_name() {
    let _turn = ZIP_TURN.lock().await;
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = tree();
    upload(
        &backend,
        &log,
        request(folder.path(), "projects", false, false),
    )
    .await;
    upload(
        &backend,
        &log,
        request(folder.path(), "bundle", true, false),
    )
    .await;

    let again = backend
        .start_upload(request(folder.path(), "projects", false, false))
        .await;
    assert_eq!(again.unwrap_err(), "name exists");
    assert!(
        backend
            .check_name("projects".into(), false)
            .await
            .unwrap()
            .exists
    );
    assert!(
        backend
            .check_name("bundle".into(), false)
            .await
            .unwrap()
            .exists,
        "bundle.zip is stored"
    );
    assert!(
        !backend
            .check_name("other".into(), false)
            .await
            .unwrap()
            .exists
    );
    let zip_again = backend
        .start_upload(request(folder.path(), "bundle", true, false))
        .await;
    assert_eq!(zip_again.unwrap_err(), "name exists");
    assert!(
        backend
            .start_upload(request(folder.path(), "Bad Name", false, false))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_name_whose_twin_is_listed_refuses_a_new_upload_even_when_a_replacement_was_confirmed() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = tree();
    let file = folder.path().join("a.txt");
    upload(&backend, &log, request(&file, "poze.zip", false, false)).await;
    upload(&backend, &log, request(&file, "bare", false, false)).await;

    // The twin of `poze` is listed, not `poze` itself: there is nothing to replace, and the name is the zip's.
    for replace in [false, true] {
        let bare = backend
            .start_upload(request(folder.path(), "poze", false, replace))
            .await;
        assert_eq!(bare.unwrap_err(), "name exists", "{replace}");
        let zipped = backend
            .start_upload(request(folder.path(), "bare", true, replace))
            .await;
        assert_eq!(zipped.unwrap_err(), "name exists", "{replace}");
    }
    assert_eq!(backend.list_archives().await.unwrap().len(), 2);
}

#[tokio::test]
async fn a_name_check_says_which_archive_has_the_name_and_whether_it_may_be_replaced() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let source = TempDir::new().unwrap();
    let file = source.path().join("poze.zip");
    std::fs::write(&file, noise(30_000, 4)).unwrap();
    upload(&backend, &log, request(&file, "poze.zip", false, false)).await;
    upload(&backend, &log, request(&file, "bare", false, false)).await;

    let check = |name: &'static str, zip: bool| {
        let backend = backend.clone();
        async move {
            let check = backend.check_name(name.into(), zip).await.unwrap();
            (check.valid, check.exists, check.taken_by, check.replaceable)
        }
    };
    let taken = |by: &str, replaceable: bool| (true, true, Some(by.to_string()), replaceable);
    // The zip has the name of the bare one, and only the name that is exactly stored may be replaced.
    assert_eq!(check("poze", false).await, taken("poze.zip", false));
    assert_eq!(check("poze.zip", false).await, taken("poze.zip", true));
    assert_eq!(check("poze", true).await, taken("poze.zip", true));
    assert_eq!(check("bare", true).await, taken("bare", false));
    assert_eq!(check("bare", false).await, taken("bare", true));
    assert_eq!(check("other", false).await, (true, false, None, false));
    assert_eq!(check("other", true).await, (true, false, None, false));
    // The twin of a typed `x.zip` takes the name too: an upload under it is refused.
    assert_eq!(check("bare.zip", false).await, taken("bare", false));
    // A name that is zipped carries no extension of its own.
    assert_eq!(check("poze.pdf", true).await, (false, false, None, false));
    assert_eq!(check("Poze", false).await, (false, false, None, false));
}

#[tokio::test]
async fn replacing_leaves_the_archive_equal_to_the_new_original_with_no_stale_files() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = tree();
    upload(
        &backend,
        &log,
        request(folder.path(), "projects", false, false),
    )
    .await;

    std::fs::remove_file(folder.path().join("sub/b.bin")).unwrap();
    std::fs::write(folder.path().join("a.txt"), "changed").unwrap();
    std::fs::write(folder.path().join("new.txt"), "fresh").unwrap();
    let events = upload(
        &backend,
        &log,
        request(folder.path(), "projects", false, true),
    )
    .await;
    assert_eq!(
        steps(&events),
        [
            Step::Queued,
            Step::Uploading,
            Step::Verifying,
            Step::Moving,
            Step::Done
        ]
    );
    common::assert_fills_once(&events, 7 + 5 + 5);

    backend
        .cryptcheck(folder.path(), "projects", Kind::Folder, |_| {})
        .await
        .unwrap();
    let client = backend.engine().await.unwrap().client().clone();
    let stored = client
        .call("operations/list", json!({ "fs": "vault:projects", "remote": "", "opt": { "recurse": true, "noMimeType": true } }))
        .await
        .unwrap();
    let mut names: Vec<_> = stored["list"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["IsDir"] == false)
        .map(|item| item["Path"].as_str().unwrap().to_string())
        .collect();
    names.sort();
    assert_eq!(names, ["a.txt", "new.txt", "sub/deeper/c.txt"]);
    assert_eq!(backend.list_archives().await.unwrap().len(), 1);

    // An archive that changes from a folder to a file is replaced whole.
    let file = folder.path().join("a.txt");
    let events = upload(&backend, &log, request(&file, "projects", false, true)).await;
    assert_eq!(events.last().unwrap().step, Step::Done, "{events:?}");
    assert_eq!(backend.list_archives().await.unwrap()[0].kind, Kind::File);
}

#[tokio::test]
async fn a_failed_replace_keeps_the_old_archive_whole_and_stores_nothing_of_the_new_one() {
    let harness = S3Harness::start(false).await;
    let bucket = harness.create_bucket("shelf");
    let (secrets, _, _) = ready(&harness, "shelf").await;
    // Once armed, the files the vault held before the replacement began.
    let known: Arc<std::sync::Mutex<Option<Vec<PathBuf>>>> = Arc::default();
    let once = AtomicBool::new(true);
    let (backend, log) = backend_logging(&secrets, Awake::none(), {
        let (known, vault) = (known.clone(), bucket.join("vault"));
        move |event| {
            let known = known.lock().unwrap();
            if event.step == Step::Verifying
                && let Some(known) = known.as_ref()
                && once.swap(false, Ordering::SeqCst)
            {
                let stored = files_under(&vault)
                    .into_iter()
                    .filter(|path| !known.contains(path))
                    .max_by_key(|path| std::fs::metadata(path).unwrap().len())
                    .unwrap();
                let mut bytes = std::fs::read(&stored).unwrap();
                bytes[100] ^= 0xff;
                std::fs::write(&stored, bytes).unwrap();
            }
        }
    });
    let folder = tree();
    upload(
        &backend,
        &log,
        request(folder.path(), "projects", false, false),
    )
    .await;
    let old = backend.list_archives().await.unwrap();
    let before = files_under(&bucket.join("vault"));
    *known.lock().unwrap() = Some(before.clone());

    let newer = tree();
    std::fs::write(newer.path().join("a.txt"), "changed").unwrap();
    let events = upload(
        &backend,
        &log,
        request(newer.path(), "projects", false, true),
    )
    .await;

    assert_eq!(events.last().unwrap().step, Step::Failed);
    assert_eq!(
        backend.list_archives().await.unwrap(),
        old,
        "the old manifest is still the one listed"
    );
    backend
        .cryptcheck(folder.path(), "projects", Kind::Folder, |_| {})
        .await
        .unwrap();
    let mut left = files_under(&bucket.join("vault"));
    let mut before = before;
    left.sort();
    before.sort();
    assert_eq!(left, before, "nothing of the replacement is stored");
}

#[tokio::test]
async fn downloads_are_identical_and_never_overwrite_anything() {
    let _turn = ZIP_TURN.lock().await;
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = tree();
    let source = TempDir::new().unwrap();
    let file = source.path().join("report.pdf");
    std::fs::write(&file, noise(250_000, 9)).unwrap();
    upload(
        &backend,
        &log,
        request(folder.path(), "projects", false, false),
    )
    .await;
    upload(&backend, &log, request(&file, "report.pdf", false, false)).await;
    upload(
        &backend,
        &log,
        request(folder.path(), "bundle", true, false),
    )
    .await;

    let destination = TempDir::new().unwrap();
    let download = |name: &'static str| {
        let (backend, log, destination) = (
            backend.clone(),
            log.clone(),
            destination.path().to_string_lossy().into_owned(),
        );
        async move {
            let id = backend.start_download(name.into(), destination).unwrap();
            let events = ended(&log, &id).await;
            let last = events.last().unwrap().clone();
            assert_eq!(
                (last.step, last.error.clone()),
                (Step::Done, None),
                "{events:?}"
            );
            assert_eq!(
                steps(&events),
                [Step::Queued, Step::Downloading, Step::Verifying, Step::Done]
            );
            let listed = backend.list_archives().await.unwrap();
            let size = listed
                .iter()
                .find(|archive| archive.name == name)
                .unwrap()
                .size;
            common::assert_fills_once(&events, size);
            PathBuf::from(last.saved_to.unwrap())
        }
    };

    let saved = download("projects").await;
    assert_eq!(saved, destination.path().join("projects"));
    assert_same_tree(folder.path(), &saved);
    assert_eq!(
        download("projects").await,
        destination.path().join("projects 2")
    );
    assert_eq!(
        download("projects").await,
        destination.path().join("projects 3")
    );

    let saved = download("report.pdf").await;
    assert_eq!(saved, destination.path().join("report.pdf"));
    assert_eq!(
        std::fs::read(&saved).unwrap(),
        std::fs::read(&file).unwrap()
    );
    assert_eq!(
        download("report.pdf").await,
        destination.path().join("report 2.pdf")
    );
    // The first copy was not touched by the second download.
    assert_eq!(
        std::fs::read(&saved).unwrap(),
        std::fs::read(&file).unwrap()
    );

    // A zip downloads as a file, then unpacks into a sibling folder holding the original tree.
    let zip = download("bundle.zip").await;
    assert_eq!(zip, destination.path().join("bundle.zip"));
    for expected in [
        destination.path().join("bundle"),
        destination.path().join("bundle 2"),
    ] {
        let id = backend
            .start_unzip(zip.to_string_lossy().into_owned())
            .unwrap();
        let events = ended(&log, &id).await;
        let last = events.last().unwrap();
        assert_eq!(
            (last.step, last.name.as_str()),
            (Step::Done, "bundle.zip"),
            "{events:?}"
        );
        common::assert_fills_once(&events, std::fs::metadata(&zip).unwrap().len());
        assert_eq!(PathBuf::from(last.saved_to.clone().unwrap()), expected);
        assert_same_tree(folder.path(), &expected);
    }
}

#[tokio::test]
async fn transfers_run_one_at_a_time_and_a_queued_one_can_be_cancelled() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("big.bin"), noise(1_500_000, 5)).unwrap();
    common::throttle(&backend, "1M").await;

    let first = backend
        .start_upload(request(folder.path(), "first", false, false))
        .await
        .unwrap();
    let second = backend
        .start_upload(request(folder.path(), "second", false, false))
        .await
        .unwrap();
    let third = backend
        .start_upload(request(folder.path(), "third", false, false))
        .await
        .unwrap();
    backend.cancel_transfer(&third);

    let second_events = ended(&log, &second).await;
    assert_eq!(ended(&log, &first).await.last().unwrap().step, Step::Done);
    assert_eq!(second_events.last().unwrap().step, Step::Done);
    assert_eq!(
        steps(&ended(&log, &third).await),
        [Step::Queued, Step::Cancelled]
    );

    let all = log.lock().unwrap().clone();
    let position = |id: &str, wanted: &dyn Fn(Step) -> bool| {
        all.iter()
            .position(|event| event.id == id && wanted(event.step))
    };
    let first_done = position(&first, &|step| step == Step::Done).unwrap();
    let second_started = position(&second, &|step| step != Step::Queued).unwrap();
    assert!(
        first_done < second_started,
        "the second upload started before the first ended"
    );
    assert_eq!(backend.list_archives().await.unwrap().len(), 2);
}

#[tokio::test]
async fn the_mac_is_held_awake_while_the_queue_is_busy_and_released_when_it_is_idle() {
    let harness = S3Harness::start(false).await;
    let (secrets, _, _) = ready(&harness, "shelf").await;
    let (backend, log) = backend_logging(&secrets, Awake::with_command("sleep", &["60"]), |_| {});
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("big.bin"), noise(1_000_000, 2)).unwrap();
    common::throttle(&backend, "1M").await;
    assert!(!backend.is_awake());

    let first = backend
        .start_upload(request(folder.path(), "first", false, false))
        .await
        .unwrap();
    let second = backend
        .start_upload(request(folder.path(), "second", false, false))
        .await
        .unwrap();
    for _ in 0..100 {
        if log
            .lock()
            .unwrap()
            .iter()
            .any(|event| event.step == Step::Uploading)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(backend.is_awake(), "held during the first upload");
    ended(&log, &first).await;
    assert!(
        backend.is_awake(),
        "still held: the second upload is waiting"
    );
    ended(&log, &second).await;
    for _ in 0..40 {
        if !backend.is_awake() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the Mac was still held awake after the queue went idle");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_without_room_for_its_zip_is_not_offered_one_and_an_upload_as_a_zip_fails_before_zipping()
 {
    let _turn = ZIP_TURN.lock().await;
    let before = temp_zips();
    let harness = S3Harness::start(false).await;
    let (_, _, secrets) = started(&harness).await;
    let folder = tree();
    let path = folder.path().to_string_lossy().into_owned();
    let size = started_with_space(&secrets, u64::MAX)
        .0
        .inspect_drop(vec![path.clone()])
        .await
        .unwrap()[0]
        .size;

    // One byte short: the question offers no zip, and one asked for anyway ends before anything is zipped or sent.
    let (short, log) = started_with_space(&secrets, size - 1);
    assert!(!short.inspect_drop(vec![path.clone()]).await.unwrap()[0].can_zip);
    let events = upload(
        &short,
        &log,
        request(folder.path(), "projects", true, false),
    )
    .await;
    assert_eq!(steps(&events), [Step::Queued, Step::Failed]);
    assert_eq!(
        events.last().unwrap().error.as_deref(),
        Some("not enough free space")
    );
    assert!(short.list_archives().await.unwrap().is_empty());
    assert_eq!(temp_zips(), before);

    // Exactly the folder's size is enough.
    let (enough, log) = started_with_space(&secrets, size);
    assert!(enough.inspect_drop(vec![path]).await.unwrap()[0].can_zip);
    let events = upload(
        &enough,
        &log,
        request(folder.path(), "projects", true, false),
    )
    .await;
    assert_eq!(events.last().unwrap().step, Step::Done);
}

/// A backend over the same Keychain item whose disk has `free` bytes left.
fn started_with_space(
    secrets: &rckeep_lib::secrets::Secrets,
    free: u64,
) -> (rckeep_lib::backend::Backend, common::Log) {
    let (backend, log) = common::backend_logging(secrets, rckeep_lib::awake::Awake::none(), |_| {});
    (backend.with_free_space(move |_| Ok(free)), log)
}

#[tokio::test]
async fn dropped_items_are_described_and_named() {
    let harness = S3Harness::start(false).await;
    let (backend, _, _) = started(&harness).await;
    let parent = TempDir::new().unwrap();
    let folder = parent.path().join("Proiecte Vechi 2019");
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    std::fs::write(folder.join("a.txt"), "12345").unwrap();
    std::fs::write(folder.join("sub/b.txt"), "123").unwrap();
    let file = parent.path().join("Raport Final.PDF");
    std::fs::write(&file, "1234567890").unwrap();

    let paths = vec![
        folder.to_string_lossy().into_owned(),
        file.to_string_lossy().into_owned(),
    ];
    let items = backend.inspect_drop(paths).await.unwrap();
    let json = serde_json::to_value(&items).unwrap();
    assert_eq!(json[0]["kind"], "folder");
    assert_eq!(json[0]["size"], 8);
    assert_eq!(json[0]["proposedName"], "proiecte-vechi-2019");
    assert_eq!(json[0]["canZip"], true);
    assert_eq!(json[1]["kind"], "file");
    assert_eq!(json[1]["size"], 10);
    assert_eq!(json[1]["proposedName"], "raport-final.pdf");
    assert_eq!(json[1]["canZip"], false);
    assert!(
        backend
            .inspect_drop(vec!["/no/such/path".into()])
            .await
            .is_err()
    );
}

#[tokio::test]
async fn progress_events_have_the_shape_the_frontend_reads() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = tree();
    upload(
        &backend,
        &log,
        request(folder.path(), "projects", false, false),
    )
    .await;
    let events = log.lock().unwrap().clone();
    let uploading = events
        .iter()
        .find(|event| event.step == Step::Uploading && event.total_bytes > 0)
        .unwrap();
    let json = serde_json::to_value(uploading).unwrap();
    let mut keys: Vec<_> = json.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "bytes",
            "cancelling",
            "error",
            "etaSeconds",
            "finishedAt",
            "id",
            "kind",
            "measured",
            "name",
            "percent",
            "savedTo",
            "seq",
            "size",
            "step",
            "totalBytes"
        ]
    );
    assert_eq!(
        (
            json["kind"].clone(),
            json["step"].clone(),
            json["name"].clone()
        ),
        (json!("upload"), json!("uploading"), json!("projects"))
    );
    assert!(json["error"].is_null() && json["savedTo"].is_null());
}

#[tokio::test]
async fn one_name_cannot_be_queued_twice_and_the_first_archive_survives() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = tree();
    common::throttle(&backend, "1M").await;

    let first = backend
        .start_upload(request(folder.path(), "dup", false, false))
        .await
        .unwrap();
    // The clash check at queue time sees nothing yet; the queue itself refuses the second claim.
    let second = backend
        .start_upload(request(folder.path(), "dup", false, false))
        .await;
    assert_eq!(second.unwrap_err(), "name exists");
    let replacing = backend
        .start_upload(request(folder.path(), "dup", false, true))
        .await;
    assert_eq!(replacing.unwrap_err(), "name exists");
    assert_eq!(ended(&log, &first).await.last().unwrap().step, Step::Done);

    backend
        .cryptcheck(folder.path(), "dup", Kind::Folder, |_| {})
        .await
        .unwrap();
    assert_eq!(backend.list_archives().await.unwrap().len(), 1);

    // A queued upload that is cancelled gives its name back.
    let blocker = backend
        .start_upload(request(folder.path(), "blocker", false, false))
        .await
        .unwrap();
    let queued = backend
        .start_upload(request(folder.path(), "again", false, false))
        .await
        .unwrap();
    backend.cancel_transfer(&queued);
    let retry = backend
        .start_upload(request(folder.path(), "again", false, false))
        .await
        .unwrap();
    backend.cancel_transfer(&retry);
    backend.cancel_transfer(&blocker);
    ended(&log, &blocker).await;
    backend
        .cryptcheck(folder.path(), "dup", Kind::Folder, |_| {})
        .await
        .unwrap();
}

#[tokio::test]
async fn a_name_taken_by_another_mac_while_queued_fails_the_upload_without_touching_it() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = backend.engine().await.unwrap().client().clone();
    let folder = tree();
    common::throttle(&backend, "1M").await;

    std::fs::write(folder.path().join("slow.bin"), noise(3_000_000, 8)).unwrap();
    let first = backend
        .start_upload(request(folder.path(), "slow", false, false))
        .await
        .unwrap();
    let second = backend
        .start_upload(request(folder.path(), "taken", false, false))
        .await
        .unwrap();
    // Another Mac finishes an archive called "taken" while this one is still queued.
    let theirs = common::put(&backend, "taken", "theirs.txt", "their data").await;
    library::write(
        &client,
        "taken",
        &crate::common::manifest_of("taken", Kind::Folder, 10),
    )
    .await
    .unwrap();

    ended(&log, &first).await;
    let events = ended(&log, &second).await;
    let last = events.last().unwrap();
    assert_eq!(
        (last.step, last.error.as_deref()),
        (Step::Failed, Some("name exists"))
    );
    backend
        .cryptcheck(theirs.path(), "taken", Kind::Folder, |_| {})
        .await
        .unwrap();
    let listed = backend.list_archives().await.unwrap();
    assert_eq!(
        listed
            .iter()
            .find(|archive| archive.name == "taken")
            .unwrap()
            .size,
        10
    );
}
