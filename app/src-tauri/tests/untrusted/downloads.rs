//! What a download or an unpacking writes, where, and what it leaves and removes.

use std::path::Path;
use std::sync::Arc;
use std::sync::OnceLock;

use rckeep_lib::awake::Awake;
use rckeep_lib::backend::Backend;
use rckeep_lib::library::Kind;
use rckeep_lib::transfers::Step;
use tempfile::TempDir;

use crate::common::{
    RawEntry, S3Harness, backend_logging, ended, files_under, noise, raw_zip, ready, request,
    started, upload,
};
use crate::support::{
    archived, at_step, client_of, downloaded, exchange, in_plain, lying, mark_of, source, unpacked,
};

#[tokio::test(flavor = "multi_thread")]
async fn everything_a_download_writes_carries_the_mark() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    for (kind, name) in [(Kind::File, "file"), (Kind::Folder, "folder")] {
        archived(&backend, &log, &source(kind, 1), name).await;
        let (last, destination) = downloaded(&backend, &log, name).await;
        assert_eq!(last.step, Step::Done);
        let target = destination.path().join(name);
        assert!(mark_of(&target).unwrap().starts_with(b"0081;"));
        for file in files_under(destination.path()) {
            assert!(mark_of(&file).is_some(), "{file:?}");
        }
        assert_eq!(mark_of(destination.path()), None, "only what it wrote");
    }
    // Also what came back and is not the archive.
    archived(&backend, &log, &source(Kind::File, 7), "other").await;
    exchange(&client, "other", "file").await;
    let (last, destination) = downloaded(&backend, &log, "file").await;
    assert_eq!(last.step, Step::Failed);
    assert!(mark_of(&destination.path().join("file")).is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn everything_an_unpacking_writes_carries_the_mark_and_its_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("bundle.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    let files = [
        ("An.app/Contents/MacOS/An", 0o755),
        ("run.command", 0o500),
        ("read-only.txt", 0o444),
        ("a.txt", 0o644),
    ];
    for (name, mode) in files {
        let options = zip::write::SimpleFileOptions::default().unix_permissions(mode);
        zip.start_file(name, options).unwrap();
        std::io::Write::write_all(&mut zip, b"#!/bin/sh\n").unwrap();
    }
    zip.finish().unwrap();

    let (last, left) = unpacked(&backend, &log, &path).await;

    assert_eq!(last.step, Step::Done, "{last:?}");
    assert_eq!(left, ["bundle", "bundle.zip"]);
    let target = dir.path().join("bundle");
    for (name, mode) in files {
        let file = target.join(name);
        assert!(mark_of(&file).is_some(), "{name}");
        let found = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(found & 0o777, mode, "{name}");
    }
    for folder in ["", "An.app", "An.app/Contents", "An.app/Contents/MacOS"] {
        assert!(mark_of(&target.join(folder)).is_some(), "{folder}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_writes_into_nothing_that_appears_under_its_name_and_over_nothing() {
    for kind in [Kind::File, Kind::Folder] {
        let harness = S3Harness::start(false).await;
        let (first, first_log, secrets) = started(&harness).await;
        archived(&first, &first_log, &source(kind, 1), "alpha").await;
        let victim = TempDir::new().unwrap();
        std::fs::write(victim.path().join("a.bin"), "mine").unwrap();
        let destination = TempDir::new().unwrap();
        // Right after the name was found free, something appears under it.
        let (backend, log) = at_step(&secrets, Step::Downloading, {
            let (victim, taken) = (
                victim.path().to_path_buf(),
                destination.path().join("alpha"),
            );
            move |_| {
                match kind {
                    Kind::File if !taken.exists() => std::fs::write(&taken, "mine").unwrap(),
                    Kind::Folder if !taken.exists() => {
                        std::os::unix::fs::symlink(&victim, &taken).unwrap()
                    }
                    _ => {}
                }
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
        assert_eq!(files_under(victim.path()).len(), 1, "{kind:?}");
        assert_eq!(std::fs::read(victim.path().join("a.bin")).unwrap(), b"mine");
        if kind == Kind::File {
            assert_eq!(last.step, Step::Done, "{last:?}");
            let taken = destination.path().join("alpha");
            assert_eq!(std::fs::read(&taken).unwrap(), b"mine");
            assert_eq!(mark_of(&taken), None, "it is not the app's to mark");
            assert_eq!(files_under(destination.path()).len(), 2);
        }
        // The hook holds the backend, which holds the hook: stop rclone by hand.
        backend.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unpacking_writes_into_nothing_that_appears_under_its_name() {
    let harness = S3Harness::start(false).await;
    let (_, _, secrets) = started(&harness).await;
    let victim = TempDir::new().unwrap();
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("bundle.zip");
    lying(&path, 4_000_000);
    let (backend, log) = at_step(&secrets, Step::Unpacking, {
        let (victim, taken) = (victim.path().to_path_buf(), dir.path().join("bundle"));
        move |_| {
            if !taken.exists() {
                std::os::unix::fs::symlink(&victim, &taken).unwrap();
            }
            async {}
        }
    });
    unpacked(&backend, &log, &path).await;
    assert!(files_under(victim.path()).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_the_mac_writes_into_the_folder_of_an_unpacking_does_not_fail_it_and_any_other_does()
 {
    for (written, ends) in [
        (".DS_Store", Step::Done),
        ("._x", Step::Done),
        ("other.txt", Step::Failed),
    ] {
        let harness = S3Harness::start(false).await;
        let (_, _, secrets) = started(&harness).await;
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("bundle.zip");
        lying(&path, 4_000_000);
        // Finder looks into the folder as soon as it is there.
        let (backend, log) = at_step(&secrets, Step::Unpacking, {
            let taken = dir.path().join("bundle").join(written);
            move |_| {
                std::fs::write(&taken, "theirs").unwrap();
                async {}
            }
        });
        let (last, _) = unpacked(&backend, &log, &path).await;
        assert_eq!(last.step, ends, "{written}: {last:?}");
        if ends == Step::Done {
            let folder = dir.path().join("bundle");
            assert_eq!(std::fs::read(folder.join(written)).unwrap(), b"theirs");
            assert_eq!(std::fs::read(folder.join("a.txt")).unwrap(), b"alpha");
            assert_eq!(files_under(&folder).len(), 3);
        }
        backend.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ds_store_that_the_mac_wrote_before_the_one_in_the_zip_is_unpacked_stays() {
    let harness = S3Harness::start(false).await;
    let (_, _, secrets) = started(&harness).await;
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("bundle.zip");
    raw_zip(
        &path,
        &[
            RawEntry {
                name: "a.txt",
                content: b"alpha",
                declared: 5,
            },
            RawEntry {
                name: "sub/.DS_Store",
                content: b"the zip's",
                declared: 9,
            },
        ],
    );
    let (backend, log) = at_step(&secrets, Step::Unpacking, {
        let folder = dir.path().join("bundle");
        move |_| {
            std::fs::create_dir(folder.join("sub")).unwrap();
            std::fs::write(folder.join("sub/.DS_Store"), "finder's").unwrap();
            async {}
        }
    });
    let (last, _) = unpacked(&backend, &log, &path).await;
    assert_eq!(last.step, Step::Done, "{last:?}");
    let folder = dir.path().join("bundle");
    assert_eq!(
        std::fs::read(folder.join("sub/.DS_Store")).unwrap(),
        b"finder's"
    );
    assert_eq!(std::fs::read(folder.join("a.txt")).unwrap(), b"alpha");
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_download_removes_the_folder_it_made_and_no_other_in_its_place() {
    for swapped in [false, true] {
        let harness = S3Harness::start(false).await;
        let (first, first_log, secrets) = started(&harness).await;
        archived(&first, &first_log, &source(Kind::Folder, 1), "alpha").await;
        let destination = TempDir::new().unwrap();
        let slot: Arc<OnceLock<Backend>> = Arc::default();
        let (backend, log) = at_step(&secrets, Step::Downloading, {
            let (place, slot) = (destination.path().to_path_buf(), slot.clone());
            move |id| {
                if swapped {
                    std::fs::rename(place.join("alpha"), place.join("moved")).unwrap();
                    std::fs::create_dir(place.join("alpha")).unwrap();
                    std::fs::write(place.join("alpha/mine.txt"), "mine").unwrap();
                }
                slot.get().unwrap().cancel_transfer(&id);
                async {}
            }
        });
        slot.set(backend.clone()).ok();
        let id = backend
            .start_download(
                "alpha".into(),
                destination.path().to_string_lossy().into_owned(),
            )
            .unwrap();
        assert_eq!(ended(&log, &id).await.last().unwrap().step, Step::Cancelled);
        let target = destination.path().join("alpha");
        assert_eq!(target.exists(), swapped);
        if swapped {
            assert_eq!(std::fs::read(target.join("mine.txt")).unwrap(), b"mine");
        }
        backend.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_worked_on_in_plain_lives_in_one_private_folder_that_is_emptied() {
    use std::os::unix::fs::PermissionsExt;
    let harness = S3Harness::start(false).await;
    let (secrets, _, _) = ready(&harness, "shelf").await;
    let place = TempDir::new().unwrap();
    let root = place.path().join("work");
    let seen: Arc<std::sync::Mutex<Vec<(Step, usize)>>> = Arc::default();
    let (backend, log) = backend_logging(&secrets, Awake::none(), {
        let (root, seen) = (root.clone(), seen.clone());
        move |event| seen.lock().unwrap().push((event.step, in_plain(&root)))
    });
    let backend = backend.with_work_root(root.clone());
    let content = source(Kind::Folder, 1);
    let mut zip = request(&content.path().join("item"), "alpha", true, false);
    zip.name = "alpha".into();
    let events = upload(&backend, &log, zip).await;
    assert_eq!(events.last().unwrap().step, Step::Done, "{events:?}");
    let id = backend.start_convert("alpha.zip".into()).await.unwrap();
    assert_eq!(ended(&log, &id).await.last().unwrap().step, Step::Done);
    let most = |step| {
        let seen = seen.lock().unwrap();
        seen.iter()
            .filter(|(at, _)| *at == step)
            .map(|(_, files)| *files)
            .max()
            .unwrap()
    };
    assert!(most(Step::Uploading) > 0, "the zip of the upload is there");
    assert!(
        most(Step::Unpacking) > 0,
        "both sides of the conversion are"
    );
    assert_eq!(in_plain(&root), 0, "and nothing of either is left");
    let mode = std::fs::metadata(&root).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);

    // As a kill leaves it: a launch empties what others left and keeps its own, which goes when it quits.
    let own = backend.work_folder("convert-").unwrap().keep();
    std::fs::write(own.join("plain"), "plain").unwrap();
    let other = root.join("another-launch");
    std::fs::create_dir(&other).unwrap();
    std::fs::write(other.join("plain"), "plain").unwrap();
    backend.clear_work();
    assert!(own.join("plain").exists() && !other.exists());
    backend.shutdown();
    assert_eq!(in_plain(&root), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_appears_while_a_download_runs_is_not_replaced() {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("item"), noise(2_000_000, 1)).unwrap();
    archived(&first, &first_log, &dir, "alpha").await;
    let destination = TempDir::new().unwrap();
    let taken = destination.path().join("alpha");
    // Whole and compared, about to take its name: the owner saves something under it.
    let (backend, log) = at_step(&secrets, Step::Verifying, {
        let taken = taken.clone();
        move |_| {
            if !taken.exists() {
                std::fs::write(&taken, "mine").unwrap();
            }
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
    assert_eq!(std::fs::read(&taken).unwrap(), b"mine");
    assert_eq!(mark_of(&taken), None, "it is not the app's to mark");
    let saved = last.saved_to.unwrap();
    assert!(saved.ends_with("alpha 2"), "{saved}");
    assert_eq!(std::fs::read(&saved).unwrap(), noise(2_000_000, 1));
    assert!(mark_of(Path::new(&saved)).is_some());
    let names = std::fs::read_dir(destination.path()).unwrap().count();
    assert_eq!(names, 2, "and nothing hidden is left beside them");
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_that_is_cancelled_while_it_is_compared_leaves_nothing_and_removes_nothing_else()
{
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    archived(&first, &first_log, &source(Kind::File, 1), "alpha").await;
    let destination = TempDir::new().unwrap();
    let slot: Arc<OnceLock<Backend>> = Arc::default();
    let (backend, log) = at_step(&secrets, Step::Verifying, {
        let (slot, place) = (slot.clone(), destination.path().to_path_buf());
        move |id| {
            std::fs::write(place.join("alpha"), "mine").unwrap();
            slot.get().unwrap().cancel_transfer(&id);
            async {}
        }
    });
    slot.set(backend.clone()).ok();
    let id = backend
        .start_download(
            "alpha".into(),
            destination.path().to_string_lossy().into_owned(),
        )
        .unwrap();
    assert_eq!(ended(&log, &id).await.last().unwrap().step, Step::Cancelled);
    assert_eq!(std::fs::read_dir(destination.path()).unwrap().count(), 1);
    let kept = std::fs::read(destination.path().join("alpha")).unwrap();
    assert_eq!(kept, b"mine");
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_that_cannot_be_compared_is_marked_all_the_same() {
    use std::os::unix::fs::PermissionsExt;
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    archived(&first, &first_log, &source(Kind::Folder, 1), "alpha").await;
    let destination = TempDir::new().unwrap();
    let target = destination.path().join("alpha");
    let (backend, log) = at_step(&secrets, Step::Verifying, {
        let target = target.clone();
        move |_| {
            let none = std::fs::Permissions::from_mode(0o000);
            std::fs::set_permissions(target.join("1.txt"), none).unwrap();
            async {}
        }
    });
    let id = backend
        .start_download(
            "alpha".into(),
            destination.path().to_string_lossy().into_owned(),
        )
        .unwrap();
    assert_eq!(ended(&log, &id).await.last().unwrap().step, Step::Failed);
    for path in ["", "sub", "sub/b.bin", "a.bin"] {
        assert!(mark_of(&target.join(path)).is_some(), "{path}");
    }
    backend.shutdown();
}
