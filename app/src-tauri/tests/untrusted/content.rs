//! What came back from the storage, compared with what was uploaded.

use rckeep_lib::awake::Awake;
use rckeep_lib::library::{self, Kind};
use rckeep_lib::transfers::Step;
use serde_json::json;
use tempfile::TempDir;

use crate::common::{
    S3Harness, backend_logging, ended, files_under, noise, ready, request, started, upload,
};
use crate::support::{
    archived, at_step, client_of, downloaded, exchange, listed, renamed, source, stored_as,
    stored_files,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_download_that_brought_other_content_back_fails_and_leaves_it_there() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let (content, other) = (source(Kind::File, 1), source(Kind::File, 7));
    archived(&backend, &log, &content, "alpha").await;
    archived(&backend, &log, &other, "beta").await;
    let (last, destination) = downloaded(&backend, &log, "alpha").await;
    assert_eq!(last.step, Step::Done, "{last:?}");
    assert_eq!(
        std::fs::read(destination.path().join("alpha")).unwrap(),
        noise(40_000, 1)
    );

    // As large as the archive, so that only its content tells it apart.
    exchange(&client, "beta", "alpha").await;
    let (last, destination) = downloaded(&backend, &log, "alpha").await;
    assert_eq!((last.step, &last.saved_to), (Step::Failed, &None));
    let error = last.error.unwrap();
    let left = destination.path().join("alpha");
    assert!(error.contains("not what was uploaded"), "{error}");
    assert!(error.contains(left.to_str().unwrap()), "{error}");
    assert_eq!(std::fs::read(left).unwrap(), noise(40_000, 7));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_cut_at_a_block_and_a_folder_without_one_of_its_files_are_noticed() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("item"), noise(200_000, 1)).unwrap();
    archived(&backend, &log, &dir, "cut").await;
    let folder = source(Kind::Folder, 1);
    archived(&backend, &log, &folder, "short").await;
    // Two whole blocks and nothing after them: it decrypts without an error.
    let (path, _) = stored_files(&harness)
        .into_iter()
        .max_by_key(|(_, size)| *size)
        .unwrap();
    let bytes = std::fs::read(&path).unwrap();
    std::fs::write(&path, &bytes[..32 + 2 * (65_536 + 16)]).unwrap();
    client
        .call(
            "operations/deletefile",
            json!({ "fs": "vault:short", "remote": "sub/b.bin" }),
        )
        .await
        .unwrap();

    for name in ["cut", "short"] {
        let (last, destination) = downloaded(&backend, &log, name).await;
        assert_eq!(last.step, Step::Failed, "{name}");
        assert!(destination.path().join(name).exists());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversion_of_other_content_fails_and_removes_nothing() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    archived(&backend, &log, &source(Kind::File, 1), "alpha").await;
    archived(&backend, &log, &source(Kind::File, 7), "beta").await;
    exchange(&client, "beta", "alpha").await;
    // Two zips of one size, so that only the content tells them apart.
    for (name, seed) in [("one.zip", 1), ("two.zip", 7)] {
        let dir = TempDir::new().unwrap();
        let item = dir.path().join("item");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&item).unwrap());
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("a.bin", stored).unwrap();
        std::io::Write::write_all(&mut zip, &noise(9_000, seed)).unwrap();
        zip.finish().unwrap();
        archived(&backend, &log, &dir, name).await;
    }
    exchange(&client, "two.zip", "one.zip").await;
    let before = stored_files(&harness);

    for name in ["alpha", "one.zip"] {
        let id = backend.start_convert(name.into()).await.unwrap();
        let last = ended(&log, &id).await.last().unwrap().clone();
        assert_eq!(last.step, Step::Failed, "{last:?}");
        assert!(last.error.unwrap().contains("not what was uploaded"));
        assert_eq!(
            listed(&backend).await,
            ["alpha", "beta", "one.zip", "two.zip"]
        );
        assert_eq!(stored_files(&harness), before);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_renamed_and_a_converted_archive_are_still_known_by_what_they_hold() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let content = source(Kind::Folder, 1);
    let uploaded = archived(&backend, &log, &content, "alpha").await;
    assert_eq!(uploaded.name, "alpha");
    assert!(!uploaded.sha256.is_empty());
    renamed(&backend, &log, "alpha", "beta").await;
    let moved = library::read(&client, "beta").await.unwrap().unwrap();
    assert_eq!(moved.name, "beta");
    assert!(moved.same_archive(&uploaded));
    let (last, _destination) = downloaded(&backend, &log, "beta").await;
    assert_eq!(last.step, Step::Done, "{last:?}");

    let id = backend.start_convert("beta".into()).await.unwrap();
    assert_eq!(ended(&log, &id).await.last().unwrap().step, Step::Done);
    let zipped = library::read(&client, "beta.zip").await.unwrap().unwrap();
    assert!(!zipped.sha256.is_empty() && zipped.sha256 != uploaded.sha256);
    let (last, _destination) = downloaded(&backend, &log, "beta.zip").await;
    assert_eq!(last.step, Step::Done, "{last:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_storage_that_reports_no_hash_is_read_back_before_an_upload_counts() {
    for damaged in [false, true] {
        for kind in [Kind::File, Kind::Folder] {
            let harness = S3Harness::start_with(&["--etag-hash", ""]).await;
            let (secrets, _, _) = ready(&harness, "shelf").await;
            let vault = harness.create_bucket("shelf").join("vault");
            let once = std::sync::atomic::AtomicBool::new(damaged);
            let (backend, log) = backend_logging(&secrets, Awake::none(), move |event| {
                // Only as the check begins: it reports its progress many times over.
                if event.step == Step::Verifying
                    && once.swap(false, std::sync::atomic::Ordering::SeqCst)
                {
                    // One byte of the largest object changes, and its size does not.
                    let path = files_under(&vault)
                        .into_iter()
                        .max_by_key(|path| std::fs::metadata(path).unwrap().len())
                        .unwrap();
                    let mut bytes = std::fs::read(&path).unwrap();
                    bytes[100] ^= 0xff;
                    std::fs::write(&path, bytes).unwrap();
                }
            });
            let content = source(kind, 1);
            let item = content.path().join("item");
            let events = upload(&backend, &log, request(&item, "alpha", false, false)).await;
            let last = events.last().unwrap();
            if damaged {
                assert_eq!(last.step, Step::Failed, "{kind:?}");
                let error = last.error.as_ref().unwrap();
                assert!(error.contains("does not match"), "{error}");
                assert!(listed(&backend).await.is_empty());
            } else {
                assert_eq!(last.step, Step::Done, "{kind:?}: {last:?}");
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_size_of_an_archive_is_that_of_what_was_verified() {
    let harness = S3Harness::start(false).await;
    let (_, _, secrets) = started(&harness).await;
    let content = source(Kind::Folder, 1);
    let grown = content.path().join("item/1.txt");
    let (backend, log) = at_step(&secrets, Step::Uploading, move |_| {
        std::fs::write(&grown, noise(1_500, 2)).unwrap();
        async {}
    });
    let archive = archived(&backend, &log, &content, "alpha").await;
    assert_eq!(archive.size, 30_000 + 20_000 + 1_500);
    let (last, _destination) = downloaded(&backend, &log, "alpha").await;
    assert_eq!(last.step, Step::Done, "{last:?}");
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_mac_adds_to_a_downloaded_folder_is_no_difference() {
    let harness = S3Harness::start(false).await;
    let (backend, log, secrets) = started(&harness).await;
    let content = source(Kind::Folder, 1);
    std::fs::write(content.path().join("item/.DS_Store"), noise(6_148, 3)).unwrap();
    archived(&backend, &log, &content, "alpha").await;
    let destination = TempDir::new().unwrap();
    // Finder writes its own as soon as the owner opens the folder, and a disk without attributes keeps them beside the file.
    let (backend, log) = at_step(&secrets, Step::Verifying, {
        let at = destination.path().join("alpha");
        move |_| {
            std::fs::write(at.join(".DS_Store"), noise(8_196, 4)).unwrap();
            std::fs::write(at.join("sub/.DS_Store"), noise(6_148, 5)).unwrap();
            std::fs::write(at.join("._a.bin"), noise(4_096, 6)).unwrap();
            async {}
        }
    });
    let id = backend
        .start_download(
            "alpha".into(),
            destination.path().to_string_lossy().into_owned(),
        )
        .unwrap();
    let last = ended(&log, &id).await.last().unwrap().clone();
    assert_eq!(last.step, Step::Done, "{last:?}");
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversion_takes_exactly_what_was_recorded_and_nothing_larger_or_smaller() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    // An archive and a larger one's content in its place.
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("item"), noise(30_000, 1)).unwrap();
    archived(&backend, &log, &dir, "alpha").await;
    std::fs::write(dir.path().join("item"), noise(31_000, 2)).unwrap();
    archived(&backend, &log, &dir, "other").await;
    exchange(&client, "other", "alpha").await;
    // A folder of which the storage hides a file that the digest does not count.
    let folder = source(Kind::Folder, 1);
    std::fs::write(folder.path().join("item/._a.bin"), noise(40_000, 3)).unwrap();
    archived(&backend, &log, &folder, "folder").await;
    let hidden = json!({ "srcFs": "vault:folder", "srcRemote": "._a.bin", "dstFs": "vault:hidden", "dstRemote": "x" });
    client.call("operations/movefile", hidden).await.unwrap();

    for name in ["alpha", "folder"] {
        let before = stored_as(&client, name).await;
        let id = backend.start_convert(name.into()).await.unwrap();
        let last = ended(&log, &id).await.last().unwrap().clone();
        assert_eq!(last.step, Step::Failed, "{name}: {last:?}");
        assert!(last.error.unwrap().contains("not what was uploaded"));
        assert_eq!(stored_as(&client, name).await, before, "{name}");
    }
    assert_eq!(listed(&backend).await, ["alpha", "folder", "other"]);
}
