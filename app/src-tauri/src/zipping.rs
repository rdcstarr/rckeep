//! Zip64 archives of folders: writing one to a file and unpacking one into a folder.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::localfs::is_the_macs;
use crate::quarantine;

/// How many bytes move between progress reports and cancel checks.
const CHUNK: usize = 1 << 20;

/// Entries from this size up need the Zip64 extension in their own header.
const ZIP64_ENTRY: u64 = u32::MAX as u64;

/// Why zipping or unzipping stopped before the end.
#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    /// The caller asked to stop.
    Cancelled,
    /// Reading, writing or the zip format failed.
    Failed(String),
}

impl From<io::Error> for Stop {
    /// Reports an I/O failure with its message.
    fn from(error: io::Error) -> Self {
        Stop::Failed(error.to_string())
    }
}

impl From<zip::result::ZipError> for Stop {
    /// Reports a zip format failure with its message.
    fn from(error: zip::result::ZipError) -> Self {
        Stop::Failed(error.to_string())
    }
}

/// Copies `from` to `to` in chunks, reporting each chunk and stopping when `cancelled` says so.
pub fn copy(
    from: &mut impl Read,
    to: &mut impl Write,
    cancelled: &dyn Fn() -> bool,
    on_bytes: &mut dyn FnMut(u64),
) -> Result<(), Stop> {
    let mut buffer = vec![0u8; CHUNK];
    loop {
        if cancelled() {
            return Err(Stop::Cancelled);
        }
        let read = from.read(&mut buffer)?;
        if read == 0 {
            return Ok(());
        }
        to.write_all(&buffer[..read])?;
        on_bytes(read as u64);
    }
}

/// Zips the folder `source` into the already created file `target` with relative paths, Zip64 and fast Deflate.
///
/// Symlinks are stored as links, never followed. `on_bytes` receives the size of each chunk read.
pub fn zip_folder(
    source: &Path,
    target: File,
    cancelled: &dyn Fn() -> bool,
    on_bytes: &mut dyn FnMut(u64),
) -> Result<(), Stop> {
    let mut writer = ZipWriter::new(target);
    let base = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(1));
    let mut pending: Vec<PathBuf> = vec![source.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let mut entries = std::fs::read_dir(&directory)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            if cancelled() {
                return Err(Stop::Cancelled);
            }
            let path = entry.path();
            let name = path
                .strip_prefix(source)
                .expect("entries live under their folder")
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            let metadata = std::fs::symlink_metadata(&path)?;
            let options = with_metadata(base, &metadata);
            if metadata.is_symlink() {
                let link = std::fs::read_link(&path)?;
                writer.add_symlink(name, link.to_string_lossy(), options)?;
            } else if metadata.is_dir() {
                writer.add_directory(name, options)?;
                pending.push(path);
            } else if metadata.is_file() {
                writer.start_file(name, options.large_file(metadata.len() >= ZIP64_ENTRY))?;
                copy(&mut File::open(&path)?, &mut writer, cancelled, on_bytes)?;
            }
        }
    }
    writer.finish()?;
    Ok(())
}

/// Carries the permissions and modification time of `metadata` into the entry options.
fn with_metadata(options: SimpleFileOptions, metadata: &std::fs::Metadata) -> SimpleFileOptions {
    #[cfg(unix)]
    let options = {
        use std::os::unix::fs::PermissionsExt;
        options.unix_permissions(metadata.permissions().mode() & 0o7777)
    };
    metadata
        .modified()
        .ok()
        .and_then(|modified| {
            let utc = time::OffsetDateTime::from(modified);
            zip::DateTime::try_from(time::PrimitiveDateTime::new(utc.date(), utc.time())).ok()
        })
        .map_or(options, |modified| options.last_modified_time(modified))
}

/// What a zip's index says it holds: the regular files, the links and the bytes of the files, the Mac's own files left out.
#[derive(Debug, Default, PartialEq, Eq)]
struct Contents {
    files: u64,
    links: u64,
    bytes: u64,
}

impl Contents {
    /// What the folder `root` holds right now, links not followed.
    fn of_folder(root: &Path) -> io::Result<Self> {
        let mut found = Self::default();
        let mut pending = vec![root.to_path_buf()];
        while let Some(directory) = pending.pop() {
            for entry in std::fs::read_dir(&directory)? {
                let entry = entry?;
                let kind = entry.file_type()?;
                if kind.is_dir() {
                    pending.push(entry.path());
                } else if is_the_macs(&entry.file_name().to_string_lossy()) {
                    // Finder writes these into a folder that is open, whatever the zip holds.
                } else if kind.is_symlink() {
                    found.links += 1;
                } else if kind.is_file() {
                    found.files += 1;
                    found.bytes += entry.metadata()?.len();
                }
            }
        }
        Ok(found)
    }
}

/// The last part of the path of `entry`.
fn file_name(entry: &zip::read::ZipFile<'_, File>) -> String {
    let name = String::from_utf8_lossy(entry.name_raw());
    name.rsplit('/').next().unwrap_or_default().to_string()
}

/// Fails when a part of `relative` below `root` is a link, so a file is never written through one.
fn ensure_no_link_on_the_way(root: &Path, relative: &Path) -> Result<(), Stop> {
    let mut walked = root.to_path_buf();
    for part in relative.components() {
        walked.push(part);
        if std::fs::symlink_metadata(&walked).is_ok_and(|metadata| metadata.is_symlink()) {
            return Err(Stop::Failed(
                "entries that would be written through a link".into(),
            ));
        }
    }
    Ok(())
}

/// The failure for a name that is already taken in the target folder.
fn collision(name: &Path) -> Stop {
    Stop::Failed(format!(
        "names that repeat or differ only in letter case, such as {}",
        name.display()
    ))
}

/// The failure of an unpacking that would not fit on the disk.
pub const NO_ROOM: &str = "not enough free space";

/// Unpacks the zip file `archive` into the empty folder `target`, exactly or not at all, when it fits into `room` bytes.
///
/// Symlinks are recreated as links and never followed. An entry that cannot be placed fails the
/// whole unpacking: a path that would leave `target`, a name that is already taken (two entries
/// differing only in letter case collide on a case-insensitive disk), or a write through a link.
/// Afterwards the folder is compared with the zip's own index (files, links and bytes), and any
/// difference is an error. `on_progress` receives the bytes written so far and the total to write.
pub fn unzip(
    archive: &Path,
    target: &Path,
    room: u64,
    cancelled: &dyn Fn() -> bool,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<(), Stop> {
    let mut zip = ZipArchive::new(File::open(archive)?)?;
    if zip.has_duplicate_names() {
        return Err(Stop::Failed("names that repeat inside the zip".into()));
    }
    let (mut expected, mut total) = (Contents::default(), 0u64);
    for index in 0..zip.len() {
        let entry = zip.by_index_raw(index)?;
        if entry.enclosed_name().is_none() {
            return Err(Stop::Failed(format!(
                "entries with unsafe paths, such as {}",
                String::from_utf8_lossy(entry.name_raw())
            )));
        }
        if entry.is_dir() {
            continue;
        }
        if !entry.is_symlink() {
            // Each size is what the zip says, so the sum can be beyond any number; no disk holds the largest one.
            total = total.saturating_add(entry.size());
        }
        if is_the_macs(&file_name(&entry)) {
            continue;
        }
        if entry.is_symlink() {
            expected.links += 1;
        } else {
            expected.files += 1;
            expected.bytes = expected.bytes.saturating_add(entry.size());
        }
    }
    if total > room {
        return Err(Stop::Failed(NO_ROOM.into()));
    }
    let mut done = 0;
    for index in 0..zip.len() {
        if cancelled() {
            return Err(Stop::Cancelled);
        }
        let mut entry = zip.by_index(index)?;
        let relative = entry.enclosed_name().expect("checked above");
        let path = target.join(&relative);
        if let Some(parent) = relative.parent() {
            ensure_no_link_on_the_way(target, parent)?;
            std::fs::create_dir_all(target.join(parent))?;
        }
        if entry.is_dir() {
            std::fs::create_dir_all(&path)?;
        } else if entry.is_symlink() {
            let mut destination = String::new();
            entry.by_ref().take(4096).read_to_string(&mut destination)?;
            place_link(&destination, &path).map_err(|error| placement(error, &relative))?;
        } else {
            let opened = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path);
            let mut file = match opened {
                // Finder wrote its own before this entry came: it stays as it is, and the unpacking does not depend on it.
                Err(error)
                    if error.kind() == io::ErrorKind::AlreadyExists
                        && is_the_macs(&file_name(&entry)) =>
                {
                    continue;
                }
                other => other.map_err(|error| placement(error, &relative))?,
            };
            copy(&mut entry, &mut file, cancelled, &mut |bytes| {
                done += bytes;
                on_progress(done, total);
            })?;
        }
    }
    on_progress(done, total);
    let unpacked = Contents::of_folder(target)?;
    if unpacked != expected {
        return Err(Stop::Failed(format!(
            "the zip lists {} files, {} links and {} bytes but {} files, {} links and {} bytes were unpacked",
            expected.files,
            expected.links,
            expected.bytes,
            unpacked.files,
            unpacked.links,
            unpacked.bytes
        )));
    }
    // After the comparison, because some disks keep a mark in a file of its own, and before anything may run or turns read-only.
    quarantine::mark_all(target);
    restore_modes(&mut zip, target)
}

/// Gives every unpacked file the permissions its entry has.
fn restore_modes(zip: &mut ZipArchive<File>, target: &Path) -> Result<(), Stop> {
    for index in 0..zip.len() {
        let entry = zip.by_index_raw(index)?;
        if entry.is_dir() || entry.is_symlink() {
            continue;
        }
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let path = target.join(entry.enclosed_name().expect("checked when it was unpacked"));
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode & 0o777))?;
        }
    }
    Ok(())
}

/// Turns an I/O error placing `name` into a failure: an existing name is a collision.
fn placement(error: io::Error, name: &Path) -> Stop {
    if error.kind() == io::ErrorKind::AlreadyExists {
        collision(name)
    } else {
        Stop::from(error)
    }
}

/// Creates the symlink `path` pointing at `destination`, which is only stored, never followed.
fn place_link(destination: &str, path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(destination, path)
    }
    #[cfg(not(unix))]
    {
        let _ = (destination, path);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "links cannot be created here",
        ))
    }
}
