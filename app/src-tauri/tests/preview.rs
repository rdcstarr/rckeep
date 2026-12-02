//! Previews: a file from each kind of archive is decrypted into the private folder and cleaned up again.

mod common;

use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{S3Harness, noise, request, started, upload};
use rckeep_lib::backend::Backend;
use rckeep_lib::library::{self, Kind};
use rckeep_lib::preview::{PreviewKind, PreviewResult, Reason};
use rckeep_lib::preview_protocol;
use rckeep_lib::quarantine;
use serde_json::json;
use tauri::http::{Request, Response};
use tempfile::TempDir;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// A backend whose preview folder is a fresh temporary one.
async fn with_previews(harness: &S3Harness) -> (Backend, common::Log, TempDir) {
    let (backend, log, _) = started(harness).await;
    let root = TempDir::new().unwrap();
    (
        backend.with_preview_root(root.path().join("preview")),
        log,
        root,
    )
}

/// The three archives every test works on, and the bytes of the files inside them.
struct Fixtures {
    photo: Vec<u8>,
    pic: Vec<u8>,
    notes: Vec<u8>,
    clip: Vec<u8>,
    _source: TempDir,
}

/// Uploads a file archive `photo.jpg`, a folder archive `album` and a zip archive `bundle.zip`.
async fn fixtures(backend: &Backend, log: &common::Log) -> Fixtures {
    let source = TempDir::new().unwrap();
    let photo = noise(300_000, 1);
    std::fs::write(source.path().join("photo.jpg"), &photo).unwrap();
    upload(
        backend,
        log,
        request(&source.path().join("photo.jpg"), "photo.jpg", false, false),
    )
    .await;

    let pic = noise(120_000, 2);
    let album = source.path().join("album");
    std::fs::create_dir_all(album.join("sub/deeper")).unwrap();
    std::fs::write(album.join("sub/deeper/Pic One.PNG"), &pic).unwrap();
    std::fs::write(album.join("top.txt"), "top").unwrap();
    upload(backend, log, request(&album, "album", false, false)).await;

    let notes = "deflated notes ".repeat(5000).into_bytes();
    let clip = noise(200_000, 3);
    let zip_path = source.path().join("bundle.zip");
    let mut zip = ZipWriter::new(File::create(&zip_path).unwrap());
    zip.start_file(
        "deep/er/notes.txt",
        SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
    )
    .unwrap();
    zip.write_all(&notes).unwrap();
    zip.start_file(
        "clip.mp4",
        SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
    )
    .unwrap();
    zip.write_all(&clip).unwrap();
    zip.finish().unwrap();
    upload(backend, log, request(&zip_path, "bundle.zip", false, false)).await;
    Fixtures {
        photo,
        pic,
        notes,
        clip,
        _source: source,
    }
}

/// Unwraps a ready preview.
fn ready(result: PreviewResult) -> (String, PreviewKind, u64, PathBuf) {
    match result {
        PreviewResult::Ready {
            file_name,
            kind,
            size,
            path,
            ..
        } => (file_name, kind, size, path),
        PreviewResult::Failed { reason, detail } => panic!("{reason:?}: {detail}"),
    }
}

/// Unwraps a failed preview's reason.
fn failure(result: PreviewResult) -> Reason {
    match result {
        PreviewResult::Failed { reason, .. } => reason,
        PreviewResult::Ready { file_name, .. } => panic!("expected a failure, got {file_name}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_a_folder_entry_and_a_zip_entry_preview_as_exact_copies() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _root) = with_previews(&harness).await;
    let files = fixtures(&backend, &log).await;
    let root = backend.preview_root().unwrap();

    let cases = [
        (
            "p1",
            "photo.jpg",
            None,
            "photo.jpg",
            PreviewKind::Image,
            &files.photo,
        ),
        (
            "p2",
            "album",
            Some("sub/deeper/Pic One.PNG"),
            "Pic One.PNG",
            PreviewKind::Image,
            &files.pic,
        ),
        (
            "p3",
            "bundle.zip",
            Some("deep/er/notes.txt"),
            "notes.txt",
            PreviewKind::Text,
            &files.notes,
        ),
        (
            "p4",
            "bundle.zip",
            Some("clip.mp4"),
            "clip.mp4",
            PreviewKind::Video,
            &files.clip,
        ),
    ];
    for (id, name, path, file_name, kind, bytes) in cases {
        let result = backend
            .prepare_preview(id.into(), name.into(), path.map(String::from))
            .await;
        let (found_name, found_kind, size, copy) = ready(result);
        assert_eq!(
            (found_name.as_str(), found_kind, size),
            (file_name, kind, bytes.len() as u64),
            "{id}"
        );
        assert_eq!(copy, root.join(id).join(file_name));
        assert_eq!(&std::fs::read(&copy).unwrap(), bytes, "{id}");
    }
    // The zip entries were read with range requests, not by fetching the whole zip.
    assert!(
        backend
            .range_bytes
            .load(std::sync::atomic::Ordering::SeqCst)
            > 0
    );
    assert_eq!(PreviewKind::of("a.unknown"), PreviewKind::Other);
    assert_eq!(PreviewKind::of("noextension"), PreviewKind::Other);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_over_the_limit_is_refused_before_anything_is_fetched() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _root) = with_previews(&harness).await;
    fixtures(&backend, &log).await;
    let backend = backend.with_preview_limit(100_000);
    let root = backend.preview_root().unwrap();

    for (name, path) in [
        ("photo.jpg", None),
        ("album", Some("sub/deeper/Pic One.PNG")),
        ("bundle.zip", Some("clip.mp4")),
    ] {
        let result = backend
            .prepare_preview("big".into(), name.into(), path.map(String::from))
            .await;
        assert_eq!(failure(result), Reason::TooLarge, "{name}");
        assert!(!root.join("big").exists());
    }
    // A file under the limit still opens.
    let small = backend
        .prepare_preview("small".into(), "album".into(), Some("top.txt".into()))
        .await;
    assert_eq!(ready(small).2, 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_things_and_bad_requests_are_reported_not_crashed_on() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _root) = with_previews(&harness).await;
    fixtures(&backend, &log).await;
    let prepare = |id: &'static str, name: &'static str, path: Option<&'static str>| {
        let backend = backend.clone();
        async move {
            backend
                .prepare_preview(id.into(), name.into(), path.map(String::from))
                .await
        }
    };
    assert_eq!(
        failure(prepare("a", "absent", None).await),
        Reason::NotFound
    );
    assert_eq!(
        failure(prepare("b", "album", Some("nope.txt")).await),
        Reason::NotFound
    );
    assert_eq!(
        failure(prepare("c", "album", Some("sub")).await),
        Reason::NotFound
    );
    assert_eq!(
        failure(prepare("d", "bundle.zip", Some("nope.txt")).await),
        Reason::NotFound
    );
    assert_eq!(
        failure(prepare("e", "bundle.zip", Some("deep")).await),
        Reason::NotFound
    );
    assert_eq!(
        failure(prepare("f", "photo.jpg", Some("x")).await),
        Reason::NotFound
    );
    assert_eq!(failure(prepare("g", "album", None).await), Reason::Other);
    assert_eq!(
        failure(prepare("../h", "photo.jpg", None).await),
        Reason::Other
    );
    assert_eq!(
        failure(prepare("i", "photo.jpg", Some("../../etc/passwd")).await),
        Reason::Other
    );
    assert_eq!(failure(prepare("j", "Bad Name", None).await), Reason::Other);
    // An id is used once at a time.
    ready(prepare("k", "photo.jpg", None).await);
    assert_eq!(
        failure(prepare("k", "photo.jpg", None).await),
        Reason::Other
    );
    // A storage that goes away is reported as unreachable.
    drop(harness);
    assert_eq!(
        failure(prepare("l", "photo.jpg", None).await),
        Reason::Unreachable
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_exiting_and_launching_leave_no_decrypted_copy_behind() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _root) = with_previews(&harness).await;
    fixtures(&backend, &log).await;
    let root = backend.preview_root().unwrap();

    let (_, _, _, copy) = ready(
        backend
            .prepare_preview("one".into(), "photo.jpg".into(), None)
            .await,
    );
    assert!(copy.exists());
    backend.close_preview("one");
    assert!(!copy.exists() && !root.join("one").exists(), "closed");
    assert_eq!(
        backend.open_preview_externally("one").unwrap_err(),
        "this preview is not open"
    );

    // A copy left by a crashed run is gone at the next launch.
    std::fs::create_dir_all(root.join("stale")).unwrap();
    std::fs::write(root.join("stale/left-over.jpg"), "x").unwrap();
    ready(
        backend
            .prepare_preview("two".into(), "photo.jpg".into(), None)
            .await,
    );
    backend.clear_previews();
    assert!(std::fs::read_dir(&root).unwrap().next().is_none(), "launch");

    ready(
        backend
            .prepare_preview("three".into(), "photo.jpg".into(), None)
            .await,
    );
    backend.shutdown();
    assert!(!root.exists(), "exit");
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_a_preview_cancels_its_fetch_in_flight() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _root) = with_previews(&harness).await;
    let source = TempDir::new().unwrap();
    let big = source.path().join("big.jpg");
    std::fs::write(&big, noise(4_000_000, 4)).unwrap();
    upload(&backend, &log, request(&big, "big.jpg", false, false)).await;
    let root = backend.preview_root().unwrap();
    let client = backend.engine().await.unwrap().client().clone();
    client
        .call("core/bwlimit", json!({ "rate": "512k" }))
        .await
        .unwrap();

    let fetching = tokio::spawn({
        let backend = backend.clone();
        async move {
            backend
                .prepare_preview("slow".into(), "big.jpg".into(), None)
                .await
        }
    });
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(root.join("slow").exists(), "the fetch is under way");
    assert_eq!(
        asked(&backend, "GET", "/slow", None).status(),
        404,
        "nothing is served before it is whole, typed and marked"
    );
    backend.close_preview("slow");
    let result = tokio::time::timeout(Duration::from_secs(10), fetching)
        .await
        .expect("the fetch stopped")
        .unwrap();
    assert_eq!(failure(result), Reason::Other);
    assert!(!root.join("slow").exists());
    client
        .call("core/bwlimit", json!({ "rate": "off" }))
        .await
        .unwrap();

    // A close that arrives before its prepare is honoured too.
    backend.close_preview("early");
    assert_eq!(
        failure(
            backend
                .prepare_preview("early".into(), "big.jpg".into(), None)
                .await
        ),
        Reason::Other
    );
    assert!(!root.join("early").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_close_that_lands_while_a_preview_is_being_registered_leaves_no_copy() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _root) = with_previews(&harness).await;
    fixtures(&backend, &log).await;
    let root = backend.preview_root().unwrap();
    // The window's close arrives on another thread exactly when the preparation is let through the closed ids.
    let closing = Arc::new(Mutex::new(None));
    backend.pause_previews_with(Arc::new({
        let (backend, closing) = (backend.clone(), closing.clone());
        move || {
            let closer = std::thread::spawn({
                let backend = backend.clone();
                move || backend.close_preview("raced")
            });
            // A close that has to wait for the registration is still waiting; one that need not has finished.
            for _ in 0..40 {
                if closer.is_finished() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            *closing.lock().unwrap() = Some(closer);
        }
    }));

    backend
        .prepare_preview("raced".into(), "photo.jpg".into(), None)
        .await;
    closing.lock().unwrap().take().unwrap().join().unwrap();

    assert!(
        std::fs::read_dir(&root).unwrap().next().is_none(),
        "no copy of a closed preview stays on the Mac"
    );
    assert!(backend.shown_preview("raced").is_none());
    assert_eq!(asked(&backend, "GET", "/raced", None).status(), 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn open_in_default_app_runs_the_opener_on_the_copy() {
    let harness = S3Harness::start(false).await;
    let (backend, log, root) = with_previews(&harness).await;
    fixtures(&backend, &log).await;
    let script = root.path().join("opener.sh");
    let out = root.path().join("opened.txt");
    std::fs::write(
        &script,
        format!("#!/bin/sh\necho \"$1\" > {}\n", out.display()),
    )
    .unwrap();
    std::os::unix::fs::PermissionsExt::set_mode(
        &mut std::fs::metadata(&script).unwrap().permissions(),
        0o755,
    );
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let backend = backend.with_opener(script.to_str().unwrap());

    let (_, _, _, copy) = ready(
        backend
            .prepare_preview("o".into(), "photo.jpg".into(), None)
            .await,
    );
    backend.open_preview_externally("o").unwrap();
    for _ in 0..50 {
        if out.exists() && !std::fs::read_to_string(&out).unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        std::fs::read_to_string(&out).unwrap().trim(),
        copy.to_string_lossy()
    );
}

/// What the window gets when it asks for `path` of the preview protocol, with the given `Range` header.
fn asked(backend: &Backend, method: &str, path: &str, range: Option<&str>) -> Response<Vec<u8>> {
    let mut request = Request::builder()
        .method(method)
        .uri(format!("preview://localhost{path}"));
    if let Some(range) = range {
        request = request.header("Range", range);
    }
    let own = "tauri://localhost".parse().unwrap();
    preview_protocol::answer(backend, &request.body(Vec::new()).unwrap(), &own)
}

/// The header `name` of an answer, or nothing.
fn header<'a>(answer: &'a Response<Vec<u8>>, name: &str) -> Option<&'a str> {
    answer
        .headers()
        .get(name)
        .map(|value| value.to_str().unwrap())
}

/// Uploads a folder archive `box` with the given files and prepares each of them under its name's number.
async fn prepared(
    backend: &Backend,
    log: &common::Log,
    files: &[(&str, &[u8])],
) -> Vec<(PreviewKind, PathBuf)> {
    let source = TempDir::new().unwrap();
    for (name, content) in files {
        std::fs::write(source.path().join(name), content).unwrap();
    }
    upload(backend, log, request(source.path(), "box", false, false)).await;
    let mut all = Vec::new();
    for (number, (name, _)) in files.iter().enumerate() {
        let id = format!("p{number}");
        let result = backend
            .prepare_preview(id, "box".into(), Some(name.to_string()))
            .await;
        let (_, kind, _, path) = ready(result);
        all.push((kind, path));
    }
    all
}

/// A page whose script would run if it were ever served as one.
const PAGE: &[u8] = b"<!DOCTYPE html><script>top.location = 'https://example.com'</script>";

#[tokio::test(flavor = "multi_thread")]
async fn a_preview_is_served_by_its_id_with_a_type_that_never_runs_anything() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _root) = with_previews(&harness).await;
    let pdf = b"%PDF-1.7 and the rest of it".to_vec();
    let late = [vec![b'\n'; 1000], pdf.clone()].concat();
    let too_late = [vec![b'\n'; 1024], pdf.clone()].concat();
    let files: [(&str, &[u8], PreviewKind, &str); 9] = [
        ("a.png", PAGE, PreviewKind::Image, "image/png"),
        ("b.svg", PAGE, PreviewKind::Image, "image/svg+xml"),
        (
            "c.html",
            PAGE,
            PreviewKind::Text,
            "text/plain; charset=utf-8",
        ),
        (
            "d.xml",
            PAGE,
            PreviewKind::Text,
            "text/plain; charset=utf-8",
        ),
        ("e.mp3", PAGE, PreviewKind::Audio, "audio/mpeg"),
        ("f.mp4", PAGE, PreviewKind::Video, "video/mp4"),
        ("g.pdf", &pdf, PreviewKind::Pdf, "application/pdf"),
        ("h.pdf", &late, PreviewKind::Pdf, "application/pdf"),
        ("i.txt", b"", PreviewKind::Text, "text/plain; charset=utf-8"),
    ];
    let contents: Vec<(&str, &[u8])> = files.iter().map(|file| (file.0, file.1)).collect();
    let kinds = prepared(&backend, &log, &contents).await;
    for (number, (name, content, kind, content_type)) in files.into_iter().enumerate() {
        assert_eq!(kinds[number].0, kind, "{name}");
        let answer = asked(&backend, "GET", &format!("/p{number}"), None);
        assert_eq!(answer.status(), 200, "{name}");
        assert_eq!(answer.body(), content, "{name}");
        assert_eq!(header(&answer, "Content-Type"), Some(content_type));
        assert_eq!(header(&answer, "X-Content-Type-Options"), Some("nosniff"));
        assert_eq!(header(&answer, "Cache-Control"), Some("no-store"));
        assert_eq!(
            header(&answer, "Access-Control-Allow-Origin"),
            Some("tauri://localhost")
        );
        assert_eq!(
            header(&answer, "Content-Length"),
            Some(content.len().to_string().as_str())
        );
        // The system's PDF viewer draws nothing in a sandbox, and a PDF is served as nothing else.
        let policy = (kind != PreviewKind::Pdf).then_some("default-src 'none'; sandbox");
        assert_eq!(header(&answer, "Content-Security-Policy"), policy, "{name}");
    }

    // What is no PDF by its content is not drawn as one, and what is not drawn is not served.
    backend.delete_archive("box".into()).await.unwrap();
    backend.clear_previews();
    let others: [(&str, &[u8]); 3] = [("x.pdf", PAGE), ("y.pdf", &too_late), ("z.terminal", PAGE)];
    let kinds = prepared(&backend, &log, &others).await;
    for (number, (kind, _)) in kinds.into_iter().enumerate() {
        assert_eq!(kind, PreviewKind::Other, "{}", others[number].0);
        let answer = asked(&backend, "GET", &format!("/p{number}"), None);
        assert_eq!((answer.status().as_u16(), answer.body().len()), (404, 0));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_preview_protocol_serves_no_other_file_and_no_closed_preview() {
    let harness = S3Harness::start(false).await;
    let (backend, log, root) = with_previews(&harness).await;
    let all = prepared(
        &backend,
        &log,
        &[("a.txt", b"0123456789"), ("b.txt", b"another")],
    )
    .await;
    std::fs::write(root.path().join("secret.txt"), "secret").unwrap();
    let outside = root.path().join("secret.txt");
    for path in [
        "/",
        "/unknown",
        "/p0/a.txt",
        "/p0/../p1",
        "/../secret.txt",
        "/..%2Fsecret.txt",
        outside.to_str().unwrap(),
        all[0].1.to_str().unwrap(),
    ] {
        let answer = asked(&backend, "GET", path, None);
        assert_eq!((answer.status().as_u16(), answer.body().len()), (404, 0));
    }

    let part = asked(&backend, "GET", "/p0", Some("bytes=2-4"));
    assert_eq!(
        (part.status().as_u16(), part.body().as_slice()),
        (206, &b"234"[..])
    );
    assert_eq!(header(&part, "Content-Range"), Some("bytes 2-4/10"));
    assert_eq!(header(&part, "Content-Length"), Some("3"));
    assert_eq!(header(&part, "X-Content-Type-Options"), Some("nosniff"));
    let beyond = asked(&backend, "GET", "/p0", Some("bytes=10-"));
    assert_eq!((beyond.status().as_u16(), beyond.body().len()), (416, 0));
    let head = asked(&backend, "HEAD", "/p0", None);
    assert_eq!((head.status().as_u16(), head.body().len()), (200, 0));
    assert_eq!(header(&head, "Content-Length"), Some("10"));

    backend.close_preview("p0");
    assert_eq!(asked(&backend, "GET", "/p0", None).status(), 404);
    assert_eq!(asked(&backend, "GET", "/p1", None).status(), 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_previewed_copy_carries_the_mark_of_a_file_that_came_from_elsewhere() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _root) = with_previews(&harness).await;
    let files = fixtures(&backend, &log).await;
    drop(files);
    for (id, name, path) in [
        ("file", "photo.jpg", None),
        ("folder", "album", Some("top.txt")),
        ("zip", "bundle.zip", Some("clip.mp4")),
    ] {
        let result = backend
            .prepare_preview(id.into(), name.into(), path.map(String::from))
            .await;
        let (_, _, _, copy) = ready(result);
        let mut mark = [0u8; 64];
        let length = rustix::fs::lgetxattr(&copy, quarantine::ATTRIBUTE, &mut mark[..]).unwrap();
        assert!(mark[..length].starts_with(b"0081;"), "{id}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_size_that_counts_for_the_limit_is_that_of_the_stored_file() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _root) = with_previews(&harness).await;
    fixtures(&backend, &log).await;
    let client = backend.engine().await.unwrap().client().clone();
    // The record of the archive says that it is small.
    let small = crate::common::manifest_of("photo.jpg", Kind::File, 10);
    library::write(&client, "photo.jpg", &small).await.unwrap();
    let backend = backend.with_preview_limit(100_000);
    let result = backend
        .prepare_preview("big".into(), "photo.jpg".into(), None)
        .await;
    assert_eq!(failure(result), Reason::TooLarge);
    assert!(!backend.preview_root().unwrap().join("big").exists());
}
