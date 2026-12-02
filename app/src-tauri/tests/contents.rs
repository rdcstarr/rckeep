//! Browsing inside archives: range reads on the crypt remote, folder levels and zip levels.

mod common;

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use common::{Log, S3Harness, noise, request, started, upload};
use rckeep_lib::backend::Backend;
use rckeep_lib::contents::{ContentEntry, EntryKind, RangeReader};
use tempfile::TempDir;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// Writes a zip holding exactly `entries` (no directory entries) to `path`.
fn make_zip(path: &Path, entries: &[(String, Vec<u8>)], method: CompressionMethod) {
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    let options = SimpleFileOptions::default().compression_method(method);
    for (name, content) in entries {
        zip.start_file(name, options).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap();
}

/// Uploads the zip file at `path` as the file archive `name` and waits for it to be listed.
async fn upload_file(backend: &Backend, log: &Log, path: &Path, name: &str) {
    let events = upload(backend, log, request(path, name, false, false)).await;
    assert_eq!(
        format!("{:?}", events.last().unwrap().step),
        "Done",
        "{events:?}"
    );
}

/// A file entry.
fn file(name: &str, size: u64) -> ContentEntry {
    ContentEntry {
        name: name.into(),
        kind: EntryKind::File,
        size,
    }
}

/// A folder entry.
fn folder(name: &str) -> ContentEntry {
    ContentEntry {
        name: name.into(),
        kind: EntryKind::Folder,
        size: 0,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn range_requests_on_the_crypt_remote_return_exactly_the_requested_plaintext() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let source = TempDir::new().unwrap();
    let data = noise(3_000_000, 11);
    std::fs::write(source.path().join("blob.bin"), &data).unwrap();
    upload_file(&backend, &log, &source.path().join("blob.bin"), "blob.bin").await;

    let client = backend.engine().await.unwrap().client().clone();
    for (start, end) in [
        (0u64, 99u64),
        (65_535, 65_600),
        (1_234_567, 1_300_000),
        (2_999_900, 2_999_999),
    ] {
        let bytes = client
            .get_range("vault:", "blob.bin", start, end)
            .await
            .unwrap();
        assert_eq!(bytes, data[start as usize..=end as usize], "{start}-{end}");
    }
    // A buffered seekable reader gives the same bytes, fetching only what it reads.
    let fetched = Arc::new(AtomicU64::new(0));
    let reader_client = client.clone();
    let counter = fetched.clone();
    let read = tokio::task::spawn_blocking(move || {
        let mut reader = RangeReader::new(
            reader_client,
            "vault:".into(),
            "blob.bin".into(),
            3_000_000,
            3_000_000,
            counter,
        );
        reader.seek(SeekFrom::End(-1000)).unwrap();
        let mut tail = vec![0u8; 1000];
        reader.read_exact(&mut tail).unwrap();
        reader.seek(SeekFrom::Start(2_000_000)).unwrap();
        let mut middle = vec![0u8; 50];
        reader.read_exact(&mut middle).unwrap();
        (tail, middle)
    })
    .await
    .unwrap();
    assert_eq!(read.0, data[2_999_000..]);
    assert_eq!(read.1, data[2_000_000..2_000_050]);
    assert!(
        fetched.load(Ordering::SeqCst) < 2_100_000,
        "fetched {}",
        fetched.load(Ordering::SeqCst)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_big_zips_entries_are_listed_after_fetching_only_a_small_fraction_of_it() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let source = TempDir::new().unwrap();
    // Sixty megabytes of incompressible data in ten entries, plus a few small ones.
    let mut entries: Vec<(String, Vec<u8>)> = (0..10)
        .map(|index| {
            (
                format!("videos/clip{index}.bin"),
                noise(6_000_000, index + 1),
            )
        })
        .collect();
    entries.push(("notes/readme.txt".into(), b"hello".to_vec()));
    let zip = source.path().join("big.zip");
    make_zip(&zip, &entries, CompressionMethod::Stored);
    let zip_size = std::fs::metadata(&zip).unwrap().len();
    upload_file(&backend, &log, &zip, "big.zip").await;

    let top = backend
        .list_contents("big.zip".into(), String::new())
        .await
        .unwrap();
    assert_eq!(top, [folder("notes"), folder("videos")]);
    let videos = backend
        .list_contents("big.zip".into(), "videos".into())
        .await
        .unwrap();
    assert_eq!(videos.len(), 10);
    assert_eq!(videos[3], file("clip3.bin", 6_000_000));

    let fetched = backend.range_bytes.load(Ordering::SeqCst);
    assert!(fetched > 0);
    assert!(
        fetched * 20 < zip_size,
        "fetched {fetched} of {zip_size} bytes to list the index"
    );
    // The second level comes from the cached index: no further bytes.
    backend
        .list_contents("big.zip".into(), "notes".into())
        .await
        .unwrap();
    assert_eq!(backend.range_bytes.load(Ordering::SeqCst), fetched);
}

#[tokio::test(flavor = "multi_thread")]
async fn nested_folders_list_the_same_in_a_folder_archive_and_in_a_zip_without_directory_entries() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let source = TempDir::new().unwrap();
    let tree = source.path().join("tree");
    let files: [(&str, &str); 5] = [
        ("top.txt", "t"),
        ("a/x.txt", "xx"),
        ("a/b/c.txt", "ccc"),
        ("a/b/d/e.txt", "eeee"),
        ("Z/last.txt", "l"),
    ];
    for (path, content) in files {
        std::fs::create_dir_all(tree.join(path).parent().unwrap()).unwrap();
        std::fs::write(tree.join(path), content).unwrap();
    }
    upload(&backend, &log, request(&tree, "tree", false, false)).await;
    let entries: Vec<(String, Vec<u8>)> = files
        .iter()
        .map(|(path, content)| (path.to_string(), content.as_bytes().to_vec()))
        .collect();
    let zip = source.path().join("tree.zip");
    make_zip(&zip, &entries, CompressionMethod::Deflated);
    upload_file(&backend, &log, &zip, "zipped-tree.zip").await;

    for archive in ["tree", "zipped-tree.zip"] {
        let list = |path: &'static str| {
            let backend = backend.clone();
            async move {
                backend
                    .list_contents(archive.into(), path.into())
                    .await
                    .unwrap()
            }
        };
        assert_eq!(
            list("").await,
            [folder("a"), folder("Z"), file("top.txt", 1)],
            "{archive}"
        );
        assert_eq!(
            list("a").await,
            [folder("b"), file("x.txt", 2)],
            "{archive}"
        );
        assert_eq!(
            list("a/b").await,
            [folder("d"), file("c.txt", 3)],
            "{archive}"
        );
        assert_eq!(list("a/b/d").await, [file("e.txt", 4)], "{archive}");
        assert!(list("nowhere").await.is_empty(), "{archive}");
    }
    // Paths that could leave the archive, and archives that do not exist, are refused.
    assert!(
        backend
            .list_contents("tree".into(), "../x".into())
            .await
            .is_err()
    );
    assert!(
        backend
            .list_contents("Bad Name".into(), String::new())
            .await
            .is_err()
    );
    assert!(
        backend
            .list_contents("absent".into(), String::new())
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zip_with_more_than_65535_entries_is_listed_level_by_level() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let source = TempDir::new().unwrap();
    let entries: Vec<(String, Vec<u8>)> = (0..70)
        .flat_map(|group| {
            (0..1000).map(move |index| {
                (
                    format!("g{group:02}/f{index:04}.txt"),
                    format!("{group}/{index}").into_bytes(),
                )
            })
        })
        .collect();
    let zip = source.path().join("many.zip");
    make_zip(&zip, &entries, CompressionMethod::Stored);
    upload_file(&backend, &log, &zip, "many.zip").await;

    let top = backend
        .list_contents("many.zip".into(), String::new())
        .await
        .unwrap();
    assert_eq!(top.len(), 70);
    assert_eq!(
        (top[0].clone(), top[69].clone()),
        (folder("g00"), folder("g69"))
    );
    let level = backend
        .list_contents("many.zip".into(), "g42".into())
        .await
        .unwrap();
    assert_eq!(level.len(), 1000);
    assert_eq!(
        (level[0].clone(), level[999].clone()),
        (file("f0000.txt", 4), file("f0999.txt", 6))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replaced_or_deleted_zip_is_read_again() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let source = TempDir::new().unwrap();
    let zip = source.path().join("a.zip");
    make_zip(
        &zip,
        &[("one.txt".to_string(), b"1".to_vec())],
        CompressionMethod::Stored,
    );
    upload_file(&backend, &log, &zip, "a.zip").await;
    assert_eq!(
        backend
            .list_contents("a.zip".into(), String::new())
            .await
            .unwrap(),
        [file("one.txt", 1)]
    );

    // Replaced (a later upload time, as another Mac would leave it): the cached index is not trusted.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    make_zip(
        &zip,
        &[("two.txt".to_string(), b"22".to_vec())],
        CompressionMethod::Stored,
    );
    let events = upload(&backend, &log, request(&zip, "a.zip", false, true)).await;
    assert_eq!(format!("{:?}", events.last().unwrap().step), "Done");
    assert_eq!(
        backend
            .list_contents("a.zip".into(), String::new())
            .await
            .unwrap(),
        [file("two.txt", 2)]
    );

    backend.delete_archive("a.zip".into()).await.unwrap();
    assert!(
        backend
            .list_contents("a.zip".into(), String::new())
            .await
            .is_err()
    );
}
