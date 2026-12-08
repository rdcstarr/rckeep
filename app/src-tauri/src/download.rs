//! Downloading an archive to a chosen folder and unpacking a downloaded zip, never over anything that exists.

use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::json;
use tempfile::TempPath;

use crate::backend::Backend;
use crate::digest;
use crate::library::{self, Kind};
use crate::localfs;
use crate::quarantine;
use crate::transfers::{Cancel, Ended, Reporter, Step, run_job};
use crate::vault::VAULT;
use crate::zipping::{self, Stop};

/// The first path in `directory` that does not exist yet: `name`, then `name 2`, `name 3` and so on.
///
/// A file's counter goes before its extension, as Finder does it.
pub fn unused_path(directory: &Path, name: &str, kind: Kind) -> PathBuf {
    let taken = |candidate: &str| std::fs::symlink_metadata(directory.join(candidate)).is_ok();
    if !taken(name) {
        return directory.join(name);
    }
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if kind == Kind::File && !stem.is_empty() => {
            (stem, format!(".{extension}"))
        }
        _ => (name, String::new()),
    };
    (2..)
        .map(|counter| format!("{stem} {counter}{extension}"))
        .find(|candidate| !taken(candidate))
        .map(|candidate| directory.join(candidate))
        .expect("the counter never runs out")
}

/// A folder that a download or an unpacking made, known by what it is and not only by its path.
struct Made {
    path: PathBuf,
    device: u64,
    inode: u64,
}

impl Made {
    /// Makes a folder in `directory` called `name`, or the first name after it that is free.
    fn new(directory: &Path, name: &str) -> io::Result<Self> {
        loop {
            match Self::at(unused_path(directory, name, Kind::Folder)) {
                // Something took the name since it was found free: never written into.
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                made => return made,
            }
        }
    }

    /// Makes the folder `path`, which must not exist.
    fn at(path: PathBuf) -> io::Result<Self> {
        std::fs::create_dir(&path)?;
        let metadata = std::fs::symlink_metadata(&path)?;
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            path,
        })
    }

    /// Removes the folder with all that is in it, unless something else has its path by now.
    fn remove(&self) {
        let same = std::fs::symlink_metadata(&self.path)
            .is_ok_and(|metadata| metadata.dev() == self.device && metadata.ino() == self.inode);
        if same {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// Downloads the archive `name` into `destination`, where it takes a name that is free.
pub async fn download(
    backend: &Backend,
    reporter: &Reporter,
    cancel: &Arc<Cancel>,
    name: &str,
    destination: &Path,
) -> Result<Ended, String> {
    let client = backend.engine().await?.client().clone();
    let manifest = library::read(&client, name)
        .await
        .map_err(|error| error.to_string())?
        .ok_or("this archive is not in the library")?;
    let place = match manifest.kind {
        Kind::Folder => {
            Place::Folder(Made::new(destination, name).map_err(|error| error.to_string())?)
        }
        Kind::File => Place::File(part_in(destination).map_err(|error| error.to_string())?),
    };
    reporter.plan(
        &[(Step::Downloading, 1), (Step::Verifying, 1)],
        manifest.size,
    );
    reporter.progress(Step::Downloading, 0, manifest.size, None);
    let at = place.path();
    let (method, params) = match manifest.kind {
        Kind::Folder => (
            "sync/copy",
            json!({ "srcFs": format!("{VAULT}:{name}"), "dstFs": localfs::with_links(at) }),
        ),
        Kind::File => (
            "operations/copyfile",
            json!({
                "srcFs": format!("{VAULT}:"),
                "srcRemote": name,
                "dstFs": destination,
                "dstRemote": at.file_name().expect("a file has a name").to_string_lossy(),
            }),
        ),
    };
    let copied = run_job(&client, cancel, reporter, Step::Downloading, method, params).await;
    if !matches!(copied, Ok(true)) {
        place.remove();
        return copied.map(|_| Ended::Cancelled);
    }
    reporter.progress(Step::Verifying, 0, manifest.size, None);
    let (hashing, size) = (reporter.clone(), manifest.size);
    let compared = digest::matches(at, &manifest, false, cancel, move |done| {
        hashing.progress_throttled(Step::Verifying, done, size);
    })
    .await;
    if compared == Ok(None) {
        place.remove();
        return Ok(Ended::Cancelled);
    }
    // Whatever came of the comparison: what stays carries the mark.
    let marked = at.to_path_buf();
    tokio::task::spawn_blocking(move || quarantine::mark_all(&marked))
        .await
        .map_err(|error| error.to_string())?;
    let target = place
        .take_name(destination, name)
        .map_err(|error| error.to_string())?;
    match compared? {
        Some(true) => Ok(Ended::Done(Some(target))),
        // It may be all there is of the archive, so it stays.
        _ => Err(format!(
            "{}; it was left in {}",
            digest::DIFFERS,
            target.display()
        )),
    }
}

/// Where a download is written until it is whole.
enum Place {
    /// A folder has its name from the start, and is made under one that is free.
    Folder(Made),
    /// A file has a name nobody else uses until it is compared and marked, and takes its own without replacing anything.
    File(TempPath),
}

impl Place {
    /// Where it is now.
    fn path(&self) -> &Path {
        match self {
            Self::Folder(made) => &made.path,
            Self::File(part) => part,
        }
    }

    /// Removes it, and nothing else.
    fn remove(self) {
        match self {
            Self::Folder(made) => made.remove(),
            Self::File(part) => drop(part),
        }
    }

    /// Gives it the name `name` in `directory`, or the first name after it that is free, and says which.
    fn take_name(self, directory: &Path, name: &str) -> io::Result<PathBuf> {
        let mut part = match self {
            Self::Folder(made) => return Ok(made.path),
            Self::File(part) => part,
        };
        loop {
            let target = unused_path(directory, name, Kind::File);
            match put_at(part, &target) {
                Ok(()) => return Ok(target),
                // Something took the name since it was found free.
                Err((error, back)) if error.kind() == io::ErrorKind::AlreadyExists => part = back,
                // It may be all there is of the archive, so it keeps the name it has.
                Err((error, back)) => {
                    let kept = back.keep().map_err(|failure| failure.error)?;
                    return Err(io::Error::new(
                        error.kind(),
                        format!("{error}; it was left in {}", kept.display()),
                    ));
                }
            }
        }
    }
}

/// Moves `part` to `target`, which must not exist; hands it back when it does.
fn put_at(part: TempPath, target: &Path) -> Result<(), (io::Error, TempPath)> {
    match part.persist_noclobber(target) {
        Err(failure) if failure.error.kind() != io::ErrorKind::AlreadyExists => {
            place_unguarded(failure.path, target)
        }
        placed => placed.map_err(|failure| (failure.error, failure.path)),
    }
}

/// `put_at` for disks that have no operation which does not replace: there it can only be looked at first.
fn place_unguarded(part: TempPath, target: &Path) -> Result<(), (io::Error, TempPath)> {
    if std::fs::symlink_metadata(target).is_ok() {
        return Err((io::ErrorKind::AlreadyExists.into(), part));
    }
    part.persist(target)
        .map_err(|failure| (failure.error, failure.path))
}

/// A name in `directory` that nobody else uses, for a file on its way; whatever is there when it is dropped is removed.
fn part_in(directory: &Path) -> io::Result<TempPath> {
    // Not hidden: a crash leaves it there, and the owner has to see what fills the disk.
    let name = format!("rckeep-{:032x}.part", rand::random::<u128>());
    TempPath::try_from_path(directory.join(name))
}

/// Unpacks the zip at `path` into a new sibling folder named after it.
pub async fn unpack(
    backend: &Backend,
    reporter: &Reporter,
    cancel: &Arc<Cancel>,
    path: &Path,
) -> Result<Ended, String> {
    let directory = path.parent().ok_or("the zip has no folder")?;
    let stem = path
        .file_stem()
        .ok_or("the zip has no name")?
        .to_string_lossy()
        .into_owned();
    // The size only weighs the transfer against others; a zip that is not there fails below.
    let size = std::fs::metadata(path).map_or(0, |metadata| metadata.len());
    reporter.plan(&[(Step::Unpacking, 1)], size);
    let room = (backend.free_space)(directory).map_err(|error| error.to_string())?;
    let made = Made::new(directory, &stem).map_err(|error| error.to_string())?;
    let (archive, folder, reporter, cancel) = (
        path.to_path_buf(),
        made.path.clone(),
        reporter.clone(),
        cancel.clone(),
    );
    let unzipped = tokio::task::spawn_blocking(move || {
        reporter.progress(Step::Unpacking, 0, 0, None);
        zipping::unzip(
            &archive,
            &folder,
            room,
            &|| cancel.is_cancelled(),
            &mut |done, total| {
                reporter.progress_throttled(Step::Unpacking, done, total);
            },
        )
    })
    .await
    .map_err(|error| error.to_string())?;
    match unzipped {
        Ok(()) => Ok(Ended::Done(Some(made.path))),
        Err(stop) => {
            made.remove();
            match stop {
                Stop::Cancelled => Ok(Ended::Cancelled),
                Stop::Failed(message) => Err(message),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_made_under_a_free_name_and_never_taken_over() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), dir.path().join("a")).unwrap();
        std::os::unix::fs::symlink("nowhere", dir.path().join("a 2")).unwrap();
        std::fs::write(dir.path().join("a 3"), "x").unwrap();
        std::fs::create_dir(dir.path().join("a 4")).unwrap();
        for taken in ["a", "a 2", "a 3", "a 4"] {
            let made = Made::at(dir.path().join(taken));
            assert_eq!(
                made.err().map(|error| error.kind()),
                Some(io::ErrorKind::AlreadyExists),
                "{taken}"
            );
        }
        assert_eq!(
            Made::new(dir.path(), "a").unwrap().path,
            dir.path().join("a 5")
        );
        assert!(Made::new(&dir.path().join("absent"), "a").is_err());
    }

    #[test]
    fn a_file_takes_a_free_name_and_replaces_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::write(elsewhere.path().join("kept"), "kept").unwrap();
        std::os::unix::fs::symlink(elsewhere.path().join("kept"), dir.path().join("a.zip"))
            .unwrap();
        std::fs::write(dir.path().join("a 2.zip"), "mine").unwrap();
        let part = part_in(dir.path()).unwrap();
        std::fs::write(&part, "new").unwrap();
        let place = Place::File(part);
        let target = place.take_name(dir.path(), "a.zip").unwrap();
        assert_eq!(target, dir.path().join("a 3.zip"));
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        assert_eq!(std::fs::read(dir.path().join("a 2.zip")).unwrap(), b"mine");
        assert_eq!(
            std::fs::read(elsewhere.path().join("kept")).unwrap(),
            b"kept"
        );
        // One that is not whole goes with its name, and leaves nothing.
        let part = part_in(dir.path()).unwrap();
        std::fs::write(&part, "half").unwrap();
        Place::File(part).remove();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn a_file_is_put_where_nothing_is_and_handed_back_where_something_is() {
        for put in [put_at, place_unguarded] {
            let dir = tempfile::tempdir().unwrap();
            let target = dir.path().join("a");
            let part = part_in(dir.path()).unwrap();
            std::fs::write(&part, "one").unwrap();
            assert!(put(part, &target).is_ok());
            let part = part_in(dir.path()).unwrap();
            std::fs::write(&part, "two").unwrap();
            let (error, back) = put(part, &target).err().unwrap();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(std::fs::read(&target).unwrap(), b"one");
            assert_eq!(std::fs::read(&back).unwrap(), b"two");
            drop(back);
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn only_the_folder_that_was_made_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let made = Made::new(dir.path(), "a").unwrap();
        std::fs::write(made.path.join("x"), "x").unwrap();
        let moved = dir.path().join("moved");
        std::fs::rename(&made.path, &moved).unwrap();
        // Another folder in its place, then a link to one, then nothing.
        let other = dir.path().join("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("kept"), "kept").unwrap();
        std::fs::rename(&other, &made.path).unwrap();
        made.remove();
        assert!(made.path.join("kept").exists());
        std::fs::rename(&made.path, &other).unwrap();
        std::os::unix::fs::symlink(&moved, &made.path).unwrap();
        made.remove();
        assert!(moved.join("x").exists() && made.path.is_symlink());
        std::fs::remove_file(&made.path).unwrap();
        made.remove();
        // The folder itself, back in its place, goes whole.
        std::fs::rename(&moved, &made.path).unwrap();
        made.remove();
        assert!(!made.path.exists() && other.join("kept").exists());
    }
}
