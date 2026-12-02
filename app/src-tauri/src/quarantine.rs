//! The Mac's mark of a file that came from elsewhere, by which it asks before anything in the file runs.
//!
//! What an archive holds may have been made by anybody, and the mark a file had when it was archived is not kept in the archive. So
//! everything that comes out of one is marked, as a browser marks what it downloads.

use std::io;
use std::path::Path;
use std::time::SystemTime;

use rustix::fs::XattrFlags;

/// The attribute that holds the mark. Off macOS, where only the tests look at it, it has a name that Linux lets a program set.
pub const ATTRIBUTE: &str = if cfg!(target_os = "macos") {
    "com.apple.quarantine"
} else {
    "user.com.apple.quarantine"
};

/// The mark of now: downloaded, not yet allowed by the owner, by this app.
fn value() -> String {
    let seconds = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format!("0081;{seconds:08x};Rckeep;")
}

/// Marks the file or folder at `path`, not what is inside it; a link is marked itself.
pub fn mark(path: &Path) -> io::Result<()> {
    rustix::fs::lsetxattr(path, ATTRIBUTE, value().as_bytes(), XattrFlags::empty())?;
    Ok(())
}

/// Marks `path` and everything inside it, as far as their disk can hold the mark; no link is followed.
pub fn mark_all(path: &Path) {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return;
    };
    let _ = mark(path);
    if !metadata.is_dir() {
        return;
    }
    for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
        mark_all(&entry.path());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The mark of `path`, or `None` when it has none.
    fn marked(path: &Path) -> Option<String> {
        let mut value = [0u8; 256];
        let length = rustix::fs::lgetxattr(path, ATTRIBUTE, &mut value[..]).ok()?;
        Some(String::from_utf8(value[..length].to_vec()).unwrap())
    }

    #[test]
    fn a_file_is_marked_as_downloaded_by_this_app_at_this_time() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.terminal");
        std::fs::write(&file, "x").unwrap();
        assert_eq!(marked(&file), None);
        mark(&file).unwrap();
        let mark = marked(&file).unwrap();
        let parts: Vec<&str> = mark.split(';').collect();
        assert_eq!((parts[0], parts[2], parts.len()), ("0081", "Rckeep", 4));
        let at = u64::from_str_radix(parts[1], 16).unwrap();
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert!(now - at < 60, "{mark}");
        assert!(super::mark(&dir.path().join("absent")).is_err());
    }

    #[test]
    fn a_tree_is_marked_whole_and_no_link_is_followed() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside.txt");
        std::fs::write(&outside, "x").unwrap();
        let tree = dir.path().join("tree");
        std::fs::create_dir_all(tree.join("An.app/Contents/MacOS")).unwrap();
        std::fs::write(tree.join("An.app/Contents/MacOS/An"), "x").unwrap();
        std::os::unix::fs::symlink(&outside, tree.join("link")).unwrap();
        std::os::unix::fs::symlink(dir.path(), tree.join("up")).unwrap();
        mark_all(&tree);
        for path in [
            "",
            "An.app",
            "An.app/Contents/MacOS",
            "An.app/Contents/MacOS/An",
        ] {
            assert!(marked(&tree.join(path)).is_some(), "{path}");
        }
        assert_eq!(marked(&outside), None);
        assert_eq!(marked(dir.path()), None);
    }
}
