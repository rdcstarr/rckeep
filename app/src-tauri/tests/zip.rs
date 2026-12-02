//! Zip64: entries over 4 GB and archives of more than 65,535 entries survive a round trip.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use rckeep_lib::zipping::{self, Stop, zip_folder};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

/// A scratch folder on the build disk, because `/tmp` may be RAM.
fn scratch() -> TempDir {
    TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap()
}

/// Unpacks `archive` into a new folder `target` on a disk with all the room there is.
fn unzip(
    archive: &Path,
    target: &Path,
    cancelled: &dyn Fn() -> bool,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<(), Stop> {
    std::fs::create_dir(target).unwrap();
    zipping::unzip(archive, target, u64::MAX, cancelled, on_progress)
}

#[test]
fn an_entry_over_4_gb_round_trips() {
    let work = scratch();
    let source = work.path().join("source");
    std::fs::create_dir(&source).unwrap();
    let big = source.join("big.bin");
    // Sparse: 4.5 GB of zeros with a marker at the start, in the middle (past 4 GiB) and at the end.
    let length: u64 = 4_500_000_000;
    let mut file = File::create(&big).unwrap();
    file.set_len(length).unwrap();
    for (offset, marker) in [
        (0, b"head".as_slice()),
        (4_300_000_000, b"deep".as_slice()),
        (length - 4, b"tail".as_slice()),
    ] {
        file.seek(SeekFrom::Start(offset)).unwrap();
        file.write_all(marker).unwrap();
    }
    drop(file);

    let zip = work.path().join("big.zip");
    let mut moved = 0;
    zip_folder(
        &source,
        File::create(&zip).unwrap(),
        &|| false,
        &mut |bytes| moved += bytes,
    )
    .unwrap();
    assert_eq!(moved, length);
    assert!(
        std::fs::metadata(&zip).unwrap().len() < 100_000_000,
        "zeros compress"
    );

    let target = work.path().join("unpacked");
    let mut last = (0, 0);
    unzip(&zip, &target, &|| false, &mut |done, total| {
        last = (done, total)
    })
    .unwrap();
    assert_eq!(last, (length, length));
    let unpacked = target.join("big.bin");
    assert_eq!(std::fs::metadata(&unpacked).unwrap().len(), length);
    let mut file = File::open(&unpacked).unwrap();
    for (offset, marker) in [
        (0, b"head"),
        (4_300_000_000, b"deep"),
        (length - 4, b"tail"),
    ] {
        let mut found = [0u8; 4];
        file.seek(SeekFrom::Start(offset)).unwrap();
        file.read_exact(&mut found).unwrap();
        assert_eq!(&found, marker, "offset {offset}");
    }
}

#[test]
fn more_than_65535_entries_round_trip() {
    let work = scratch();
    let source = work.path().join("source");
    let count = 70_000;
    for group in 0..70 {
        let folder = source.join(format!("g{group:02}"));
        std::fs::create_dir_all(&folder).unwrap();
        for index in 0..1000 {
            std::fs::write(
                folder.join(format!("f{index:04}.txt")),
                format!("{group}/{index}"),
            )
            .unwrap();
        }
    }
    let zip = work.path().join("many.zip");
    zip_folder(&source, File::create(&zip).unwrap(), &|| false, &mut |_| {}).unwrap();
    let target = work.path().join("unpacked");
    unzip(&zip, &target, &|| false, &mut |_, _| {}).unwrap();

    let mut found = 0;
    for group in 0..70 {
        for index in 0..1000 {
            let path = target.join(format!("g{group:02}/f{index:04}.txt"));
            assert_eq!(
                std::fs::read_to_string(path).unwrap(),
                format!("{group}/{index}")
            );
            found += 1;
        }
    }
    assert_eq!(found, count);
}

#[test]
fn symlinks_are_stored_and_recreated_as_links_and_never_followed() {
    let work = scratch();
    let source = work.path().join("source");
    std::fs::create_dir_all(source.join("sub")).unwrap();
    std::fs::write(source.join("sub/a.txt"), "a").unwrap();
    let outside = work.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "secret").unwrap();
    std::os::unix::fs::symlink(&outside, source.join("link")).unwrap();

    let zip = work.path().join("a.zip");
    let mut moved = 0;
    zip_folder(
        &source,
        File::create(&zip).unwrap(),
        &|| false,
        &mut |bytes| moved += bytes,
    )
    .unwrap();
    assert_eq!(moved, 1, "only a.txt was read: the link was not followed");

    let target = work.path().join("unpacked");
    unzip(&zip, &target, &|| false, &mut |_, _| {}).unwrap();
    assert_eq!(
        std::fs::read_to_string(target.join("sub/a.txt")).unwrap(),
        "a"
    );
    // The link comes back as a link to the same place; nothing behind it was copied.
    assert_eq!(std::fs::read_link(target.join("link")).unwrap(), outside);
    assert!(!target.join("secret.txt").exists());
}

#[test]
fn cancelling_stops_zipping_and_unpacking() {
    let work = scratch();
    let source = work.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("a.txt"), "a").unwrap();
    let zip = work.path().join("a.zip");
    let stopped = zip_folder(&source, File::create(&zip).unwrap(), &|| true, &mut |_| {});
    assert_eq!(stopped, Err(rckeep_lib::zipping::Stop::Cancelled));
    let target = work.path().join("unpacked");
    zip_folder(&source, File::create(&zip).unwrap(), &|| false, &mut |_| {}).unwrap();
    let stopped = unzip(&zip, &target, &|| true, &mut |_, _| {});
    assert_eq!(stopped, Err(rckeep_lib::zipping::Stop::Cancelled));
}

#[test]
fn an_entry_that_cannot_be_placed_fails_the_whole_unpacking() {
    let work = scratch();
    for (label, entries, reason) in [
        ("unsafe", vec!["ok.txt", "../evil.txt"], "unsafe paths"),
        (
            "clash",
            vec!["x.txt", "sub/../x.txt"],
            "repeat or differ only in letter case",
        ),
    ] {
        let zip_path = work.path().join(format!("{label}.zip"));
        let mut zip = ZipWriter::new(File::create(&zip_path).unwrap());
        for name in &entries {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(b"data").unwrap();
        }
        zip.finish().unwrap();
        let target = work.path().join(format!("{label}-out"));
        let outcome = unzip(&zip_path, &target, &|| false, &mut |_, _| {});
        match outcome {
            Err(rckeep_lib::zipping::Stop::Failed(message)) => {
                assert!(message.contains(reason), "{label}: {message}")
            }
            other => panic!("{label}: {other:?}"),
        }
        assert!(
            !work.path().join("evil.txt").exists(),
            "nothing was written outside"
        );
    }
}

#[test]
fn a_file_is_never_written_through_a_link_inside_the_zip() {
    let work = scratch();
    let outside = work.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    let zip_path = work.path().join("trap.zip");
    let mut zip = ZipWriter::new(File::create(&zip_path).unwrap());
    zip.add_symlink(
        "door",
        outside.to_string_lossy(),
        SimpleFileOptions::default(),
    )
    .unwrap();
    zip.start_file("door/planted.txt", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"planted").unwrap();
    zip.finish().unwrap();

    let outcome = unzip(
        &zip_path,
        &work.path().join("out"),
        &|| false,
        &mut |_, _| {},
    );

    assert!(outcome.is_err());
    assert!(!outside.join("planted.txt").exists());
}
