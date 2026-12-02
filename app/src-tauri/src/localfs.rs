//! Questions about the local disk: how big a folder is and how much room is left.

use std::io;
use std::path::Path;

/// The size in bytes of every regular file under `path`, not following symlinks; a file counts as itself.
pub fn size_of(path: &Path) -> io::Result<u64> {
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.is_dir() {
        return Ok(metadata.len());
    }
    let mut total = 0;
    let mut pending = vec![path.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() {
                total += entry.metadata()?.len();
            }
        }
    }
    Ok(total)
}

/// Whether a file called `name` is the Mac's own, which it adds to folders and rewrites by itself: it tells nothing about an archive.
pub fn is_the_macs(name: &str) -> bool {
    name == ".DS_Store" || name.starts_with("._")
}

/// The bytes a non-root user can still write on the disk that holds `path`.
pub fn free_space(path: &Path) -> io::Result<u64> {
    let stats = rustix::fs::statvfs(path)?;
    Ok(stats.f_bavail.saturating_mul(stats.f_frsize))
}

/// The rclone path of the local folder `path` with symlinks kept as links (stored as `.rclonelink` objects), not skipped.
pub fn with_links(path: &Path) -> String {
    format!(":local,links:{}", path.display())
}
