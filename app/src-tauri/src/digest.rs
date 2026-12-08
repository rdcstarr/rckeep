//! What an archive holds, as one SHA-256: recorded when it is verified, compared with what a download brings back.

use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::Arc;

use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::library::Manifest;
use crate::localfs::is_the_macs;
use crate::transfers::Cancel;
use crate::zipping::{self, Stop};

/// The failure of a download or a conversion whose content is not what the manifest records.
pub const DIFFERS: &str = "what came back from the storage is not what was uploaded";

/// What was counted of a local item, and the digest of what it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Taken {
    /// The digest, which leaves the Mac's own files out.
    pub sha256: String,
    /// The bytes of its files, the Mac's own included.
    pub size: u64,
    /// Its files and links, which are the objects it is stored as, the Mac's own included.
    pub files: u64,
    /// The bytes of the Mac's own files among them.
    pub macs_size: u64,
    /// How many of the files and links are the Mac's own.
    pub macs_files: u64,
}

/// The digest of what is at `path`: of a file its content, of a folder its files and links by their paths; `on_bytes` hears every
/// read of the files it hashes.
///
/// Folders without files and anything that is neither a file nor a link are not archived, so they do not count.
pub fn of(
    path: &Path,
    cancelled: &dyn Fn() -> bool,
    on_bytes: &mut dyn FnMut(u64),
) -> Result<Taken, Stop> {
    if !std::fs::metadata(path)?.is_dir() {
        let (digest, size) = content(path, cancelled, on_bytes)?;
        return Ok(Taken {
            sha256: hex(&digest),
            size,
            files: 1,
            macs_size: 0,
            macs_files: 0,
        });
    }
    let (mut size, mut files, mut macs_size, mut macs_files) = (0, 0, 0, 0);
    let mut entries: Vec<(String, &str, [u8; 32])> = Vec::new();
    let mut pending = vec![path.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory)? {
            let entry = entry?;
            let at = entry.path();
            let kind = entry.file_type()?;
            // A disk may give a name back composed differently from how it was written.
            let name = || -> String {
                at.strip_prefix(path)
                    .expect("entries live under their folder")
                    .to_string_lossy()
                    .nfc()
                    .collect()
            };
            let file_name = entry.file_name().to_string_lossy().into_owned();
            if kind.is_dir() {
                pending.push(at);
            } else if kind.is_file() && is_the_macs(&file_name) {
                let length = entry.metadata()?.len();
                // Not read, but counted in the size the progress is measured against.
                on_bytes(length);
                (size, macs_size) = (size + length, macs_size + length);
                (files, macs_files) = (files + 1, macs_files + 1);
            } else if kind.is_file() {
                let (digest, length) = content(&at, cancelled, on_bytes)?;
                size += length;
                files += 1;
                entries.push((name(), "file", digest));
            } else if kind.is_symlink() {
                files += 1;
                // A link is stored as `<name>.rclonelink`, and is the Mac's own where that name is.
                if is_the_macs(&format!("{file_name}.rclonelink")) {
                    macs_files += 1;
                }
                let target = std::fs::read_link(&at)?;
                let target = Sha256::digest(target.to_string_lossy().as_bytes());
                entries.push((name(), "link", target.into()));
            }
        }
    }
    entries.sort();
    let mut all = Sha256::new();
    for (name, kind, digest) in entries {
        all.update(format!("{kind} {} {name}\0", hex(&digest)));
    }
    Ok(Taken {
        sha256: hex(&all.finalize().into()),
        size,
        files,
        macs_size,
        macs_files,
    })
}

/// The SHA-256 of the file at `path` and how many bytes it has; `on_bytes` hears every read.
fn content(
    path: &Path,
    cancelled: &dyn Fn() -> bool,
    on_bytes: &mut dyn FnMut(u64),
) -> Result<([u8; 32], u64), Stop> {
    let mut digest = Hashing(Sha256::new());
    let mut size = 0;
    zipping::copy(
        &mut File::open(path)?,
        &mut digest,
        cancelled,
        &mut |bytes| {
            size += bytes;
            on_bytes(bytes);
        },
    )?;
    Ok((digest.0.finalize().into(), size))
}

/// A digest that takes what is written to it.
struct Hashing(Sha256);

impl io::Write for Hashing {
    /// Adds `bytes` to the digest.
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    /// Nothing is held back.
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// `bytes` in lowercase hexadecimal.
fn hex(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The digest of what is at `path`, taken without blocking the async runtime; `hashed` hears how many bytes are done so far, and
/// `None` means cancelled.
pub async fn take(
    path: &Path,
    cancel: &Arc<Cancel>,
    mut hashed: impl FnMut(u64) + Send + 'static,
) -> Result<Option<Taken>, String> {
    let (path, cancel) = (path.to_path_buf(), cancel.clone());
    let taken = tokio::task::spawn_blocking(move || {
        let mut done = 0;
        of(&path, &|| cancel.is_cancelled(), &mut |bytes| {
            done += bytes;
            hashed(done);
        })
    })
    .await
    .map_err(|error| error.to_string())?;
    match taken {
        Ok(taken) => Ok(Some(taken)),
        Err(Stop::Cancelled) => Ok(None),
        Err(Stop::Failed(message)) => Err(message),
    }
}

/// Whether what is at `path` is what the digest of `manifest` says, with `hashed` hearing how many bytes are done; `None` when cancelled.
///
/// Where the owner sees it, the Mac adds files of its own, which the digest does not count. `exactly` is for a folder of the app's own,
/// where nothing may be added or missing: its size must be the recorded one too.
pub async fn matches(
    path: &Path,
    manifest: &Manifest,
    exactly: bool,
    cancel: &Arc<Cancel>,
    hashed: impl FnMut(u64) + Send + 'static,
) -> Result<Option<bool>, String> {
    let taken = take(path, cancel, hashed).await?;
    Ok(taken
        .map(|taken| taken.sha256 == manifest.sha256 && (!exactly || taken.size == manifest.size)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The digest of `path`, never cancelled.
    fn taken(path: &Path) -> String {
        of(path, &|| false, &mut |_| {}).unwrap().sha256
    }

    /// A folder with two files, an empty folder and a link.
    fn tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("sub/empty")).unwrap();
        std::fs::write(dir.path().join("a.txt"), "alpha").unwrap();
        std::fs::write(dir.path().join("sub/b.txt"), "beta").unwrap();
        std::os::unix::fs::symlink("a.txt", dir.path().join("link")).unwrap();
        dir
    }

    #[test]
    fn a_file_has_the_sha_256_of_its_content() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a");
        std::fs::write(&file, "abc").unwrap();
        assert_eq!(
            taken(&file),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn two_folders_with_the_same_files_and_links_have_the_same_digest() {
        let (one, two) = (tree(), tree());
        std::fs::create_dir_all(two.path().join("only/empty/folders")).unwrap();
        assert_eq!(taken(one.path()), taken(two.path()));
    }

    #[test]
    fn the_digest_of_a_folder_is_the_one_every_archive_is_recorded_with() {
        // Archives are compared with this for as long as they live: the way it is made must never change.
        assert_eq!(
            taken(tree().path()),
            "8667fc731547ff8b559820d6012cd3a2c217cfbd6633bf2cd1ce7921794795bd"
        );
    }

    #[test]
    fn anything_that_changes_in_a_folder_changes_its_digest() {
        type Change = fn(&Path);
        let changes: [(&str, Change); 7] = [
            ("content", |dir| {
                std::fs::write(dir.join("a.txt"), "alphb").unwrap()
            }),
            ("a shorter file", |dir| {
                std::fs::write(dir.join("a.txt"), "alph").unwrap()
            }),
            ("a missing file", |dir| {
                std::fs::remove_file(dir.join("sub/b.txt")).unwrap()
            }),
            ("a file more", |dir| {
                std::fs::write(dir.join("c.txt"), "").unwrap()
            }),
            ("a moved file", |dir| {
                std::fs::rename(dir.join("sub/b.txt"), dir.join("b.txt")).unwrap()
            }),
            ("a link elsewhere", |dir| {
                std::fs::remove_file(dir.join("link")).unwrap();
                std::os::unix::fs::symlink("sub/b.txt", dir.join("link")).unwrap();
            }),
            ("a file in place of a link", |dir| {
                std::fs::remove_file(dir.join("link")).unwrap();
                std::fs::write(dir.join("link"), "a.txt").unwrap();
            }),
        ];
        let before = taken(tree().path());
        for (what, change) in changes {
            let dir = tree();
            change(dir.path());
            assert_ne!(taken(dir.path()), before, "{what}");
        }
    }

    #[test]
    fn what_the_mac_adds_by_itself_counts_for_the_size_and_not_for_the_digest() {
        let (one, two) = (tree(), tree());
        for (name, content) in [
            (".DS_Store", "finder"),
            ("sub/.DS_Store", "finder"),
            ("._a.txt", "attributes"),
        ] {
            std::fs::write(two.path().join(name), content).unwrap();
        }
        let (plain, added) = (
            of(one.path(), &|| false, &mut |_| {}),
            of(two.path(), &|| false, &mut |_| {}),
        );
        let (plain, added) = (plain.unwrap(), added.unwrap());
        assert_eq!(plain.sha256, added.sha256);
        assert_eq!((plain.size, plain.files), (9, 3));
        assert_eq!((added.size, added.files), (9 + 6 + 6 + 10, 6));
        // Names that only look like them do count.
        for name in ["DS_Store", ".DS_Store.txt", "a._b"] {
            let dir = tree();
            std::fs::write(dir.path().join(name), "x").unwrap();
            assert_ne!(taken(dir.path()), plain.sha256, "{name}");
        }
    }

    #[test]
    fn files_whose_contents_were_exchanged_are_told_apart() {
        let (one, two) = (tree(), tree());
        std::fs::write(two.path().join("a.txt"), "beta").unwrap();
        std::fs::write(two.path().join("sub/b.txt"), "alpha").unwrap();
        assert_ne!(taken(one.path()), taken(two.path()));
    }

    #[test]
    fn a_name_counts_the_same_however_the_disk_composes_it() {
        let names = ["\u{e8}.txt", "e\u{300}.txt"];
        let digests = names.map(|name| {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join(name), "x").unwrap();
            taken(dir.path())
        });
        assert_eq!(digests[0], digests[1]);
    }

    #[test]
    fn taking_it_stops_when_cancelled() {
        let dir = tree();
        assert_eq!(of(dir.path(), &|| true, &mut |_| {}), Err(Stop::Cancelled));
    }

    #[tokio::test]
    async fn a_manifest_is_matched_by_its_digest_and_exactly_by_its_size_too() {
        let dir = tree();
        let cancel = Arc::new(Cancel::new());
        let manifest = Manifest::now("a", crate::library::Kind::Folder, 9, taken(dir.path()));
        let sized = |size: u64| Manifest {
            size,
            ..manifest.clone()
        };
        // The digest decides, whatever the size says.
        for size in [8, 9, 10] {
            let found = matches(dir.path(), &sized(size), false, &cancel, |_| {}).await;
            assert_eq!(found, Ok(Some(true)), "{size}");
        }
        // Exactly: nothing may be added or missing.
        for (size, whole) in [(8, false), (9, true), (10, false)] {
            let exact = matches(dir.path(), &sized(size), true, &cancel, |_| {}).await;
            assert_eq!(exact, Ok(Some(whole)), "{size}");
        }
        let wrong = Manifest {
            sha256: "00".repeat(32),
            ..manifest.clone()
        };
        assert_eq!(
            matches(dir.path(), &wrong, false, &cancel, |_| {}).await,
            Ok(Some(false))
        );
        cancel.cancel();
        assert_eq!(
            matches(dir.path(), &manifest, false, &cancel, |_| {}).await,
            Ok(None)
        );
    }

    #[tokio::test]
    async fn the_bytes_heard_while_hashing_add_up_to_the_size() {
        let dir = tree();
        std::fs::write(dir.path().join(".DS_Store"), "finder").unwrap();
        let file = dir.path().join("big");
        std::fs::write(&file, vec![1u8; 3 * 1024 * 1024 + 5]).unwrap();
        for (path, size) in [
            (file.clone(), 3 * 1024 * 1024 + 5),
            (dir.path().to_path_buf(), 9 + 6 + 3 * 1024 * 1024 + 5),
        ] {
            let heard = Arc::new(std::sync::Mutex::new(Vec::new()));
            let sink = heard.clone();
            let taken = take(&path, &Arc::default(), move |done| {
                sink.lock().unwrap().push(done)
            })
            .await
            .unwrap()
            .unwrap();
            let heard = heard.lock().unwrap();
            assert!(heard.is_sorted(), "{heard:?}");
            assert_eq!(heard.last(), Some(&size));
            assert_eq!(taken.size, size);
        }
    }
}
