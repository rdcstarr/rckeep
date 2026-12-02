//! The folder for everything in plain on its way: the zip of a folder before it is uploaded, both sides of a conversion.
//!
//! Each piece is removed when its work ends. A crash, a kill or a panic (which aborts in a release build) ends it without that, so all
//! of it lives in one private folder, removed when the app exits and emptied when it starts.

use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;

use tempfile::TempDir;

use crate::backend::Backend;

impl Backend {
    /// Uses `root` as the work folder instead of the default under the system temp folder.
    pub fn with_work_root(mut self, root: PathBuf) -> Self {
        self.work_root = root;
        self
    }

    /// A new folder of this launch for one piece of work, removed when it is dropped; its name starts with `prefix`.
    pub fn work_folder(&self, prefix: &str) -> io::Result<TempDir> {
        let mine = self.work_root.join(&*self.owner);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&mine)?;
        tempfile::Builder::new().prefix(prefix).tempdir_in(mine)
    }

    /// Removes what earlier launches left in plain, and nothing of this one; called once, when the app starts.
    pub fn clear_work(&self) {
        let launches = std::fs::read_dir(&self.work_root);
        for launch in launches.into_iter().flatten().flatten() {
            if *launch.file_name() != *self.owner {
                let _ = std::fs::remove_dir_all(launch.path());
            }
        }
    }
}
