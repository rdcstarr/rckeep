//! Previews: one file of an archive, decrypted into the app's private temporary folder and shown from there.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde_json::{Value, json};
use zip::ZipArchive;

use crate::backend::Backend;
use crate::connection::{is_network, quick};
use crate::contents::{RangeReader, budget_of, clean_path};
use crate::library::{self, Kind};
use crate::names;
use crate::quarantine;
use crate::transfers::{Cancel, run_job_with};
use crate::vault::VAULT;
use crate::zipping::{self, Stop};

/// The largest file a preview will fetch, in bytes.
pub const PREVIEW_LIMIT: u64 = 500_000_000;

/// How many closed preview ids are remembered, so a close that arrives before its prepare is honoured.
const REMEMBERED_CLOSES: usize = 1024;

/// How a previewed file is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PreviewKind {
    /// Shown as an image.
    Image,
    /// Shown in a PDF frame.
    Pdf,
    /// Shown as text.
    Text,
    /// Played as audio.
    Audio,
    /// Played as video.
    Video,
    /// Not shown: the app offers the system's default app instead.
    Other,
}

impl PreviewKind {
    /// The kind of `file_name`, judged by its extension.
    pub fn of(file_name: &str) -> Self {
        let extension = file_name
            .rsplit_once('.')
            .map(|(_, extension)| extension.to_lowercase())
            .unwrap_or_default();
        match extension.as_str() {
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "heif" | "bmp" | "tiff" | "svg" => {
                Self::Image
            }
            "pdf" => Self::Pdf,
            "txt" | "md" | "csv" | "json" | "log" | "xml" | "yaml" | "yml" | "toml" | "ini"
            | "rs" | "ts" | "js" | "py" | "sh" | "html" | "css" => Self::Text,
            "mp3" | "m4a" | "aac" | "wav" | "flac" => Self::Audio,
            "mp4" | "mov" | "m4v" => Self::Video,
            _ => Self::Other,
        }
    }
}

/// Why a preview could not be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The file is over the preview limit.
    TooLarge,
    /// There is no such archive or file.
    NotFound,
    /// The storage cannot be reached.
    Unreachable,
    /// Anything else, including a fetch cancelled by closing the preview.
    Other,
}

/// The outcome of fetching one file for a preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewResult {
    /// The file is ready at `path`.
    Ready {
        /// The id the frontend chose.
        id: String,
        /// How to show it.
        kind: PreviewKind,
        /// The file's own name.
        file_name: String,
        /// Its size in bytes.
        size: u64,
        /// The decrypted copy in the private preview folder.
        path: PathBuf,
    },
    /// It could not be made.
    Failed {
        /// Why.
        reason: Reason,
        /// What happened, for the details line.
        detail: String,
    },
}

impl Serialize for PreviewResult {
    /// Writes the `{ ok: true, id, kind, fileName, size }` or `{ ok: false, reason, detail }` union the frontend reads.
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            PreviewResult::Ready {
                id,
                kind,
                file_name,
                size,
                ..
            } => json!({
                "ok": true, "id": id, "kind": kind, "fileName": file_name, "size": size,
            }),
            PreviewResult::Failed { reason, detail } => json!({
                "ok": false,
                "reason": match reason {
                    Reason::TooLarge => "tooLarge",
                    Reason::NotFound => "notFound",
                    Reason::Unreachable => "unreachable",
                    Reason::Other => "other",
                },
                "detail": detail,
            }),
        }
        .serialize(serializer)
    }
}

/// What the registry knows about one preview.
struct Preview {
    cancel: Arc<Cancel>,
    /// The copy and how it is shown, once it is ready.
    ready: Option<(PathBuf, PreviewKind)>,
}

/// The previews that are being fetched or shown, and the ids closed before they were prepared.
#[derive(Default)]
pub struct Previews {
    entries: Mutex<HashMap<String, Preview>>,
    closed: Mutex<HashSet<String>>,
    #[cfg(feature = "test-trust")]
    pause: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

#[cfg(feature = "test-trust")]
impl Previews {
    /// Runs the hook a test set, if any, at the instant a preparation has been let through the closed ids and is not yet registered.
    fn pause(&self) {
        let hook = self
            .pause
            .lock()
            .expect("never held across a panic")
            .clone();
        if let Some(hook) = hook {
            hook();
        }
    }
}

/// A preview that failed before it had a file.
struct Failure(Reason, String);

impl Failure {
    /// A failure of kind `reason` with `detail`.
    fn new(reason: Reason, detail: impl Into<String>) -> Self {
        Self(reason, detail.into())
    }

    /// Classifies an rclone error text: an unreachable storage, a missing object, or anything else.
    fn from_rclone(message: &str) -> Self {
        if is_network(message) {
            Self::new(Reason::Unreachable, message)
        } else if message.contains("not found") {
            Self::new(Reason::NotFound, message)
        } else {
            Self::new(Reason::Other, message)
        }
    }
}

/// Whether `id` is a safe directory name: letters, digits, hyphen and underscore.
fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

impl Backend {
    /// Uses `root` as the private preview folder instead of the default under the system temp folder.
    pub fn with_preview_root(mut self, root: PathBuf) -> Self {
        self.preview_root = root;
        self
    }

    /// Uses `bytes` as the preview size limit instead of `PREVIEW_LIMIT`.
    pub fn with_preview_limit(mut self, bytes: u64) -> Self {
        self.preview_limit = bytes;
        self
    }

    /// Opens previews with `program` (given the file path) instead of `open`, or `xdg-open` off macOS.
    pub fn with_opener(mut self, program: &str) -> Self {
        self.opener = program.to_string();
        self
    }

    /// Makes every preparation call `hook` between its check against the closed ids and its registration.
    #[cfg(feature = "test-trust")]
    pub fn pause_previews_with(&self, hook: Arc<dyn Fn() + Send + Sync>) {
        *self
            .previews
            .pause
            .lock()
            .expect("never held across a panic") = Some(hook);
    }

    /// Creates the private preview folder if needed and returns its canonical path.
    pub fn preview_root(&self) -> std::io::Result<PathBuf> {
        if !self.preview_root.exists() {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder.create(&self.preview_root)?;
        }
        std::fs::canonicalize(&self.preview_root)
    }

    /// Cancels every preview in flight and deletes everything in the preview folder.
    pub fn clear_previews(&self) {
        for preview in self
            .previews
            .entries
            .lock()
            .expect("never held across a panic")
            .drain()
            .map(|(_, preview)| preview)
        {
            preview.cancel.cancel();
        }
        let _ = std::fs::remove_dir_all(&self.preview_root);
        let _ = self.preview_root();
    }

    /// Fetches and decrypts one file (the archive itself when `path` is `None`) for a preview.
    pub async fn prepare_preview(
        &self,
        id: String,
        name: String,
        path: Option<String>,
    ) -> PreviewResult {
        match self.prepare(&id, &name, path.as_deref()).await {
            Ok(ready) => ready,
            Err(Failure(reason, detail)) => {
                self.previews
                    .entries
                    .lock()
                    .expect("never held across a panic")
                    .remove(&id);
                if is_valid_id(&id) {
                    let _ = std::fs::remove_dir_all(self.preview_root.join(&id));
                }
                PreviewResult::Failed { reason, detail }
            }
        }
    }

    /// Deletes a preview's copy, or cancels its fetch if it is still running.
    pub fn close_preview(&self, id: &str) {
        if !is_valid_id(id) {
            return;
        }
        // Held until the id is recorded as closed, so that a preparation sees either the entry or the record.
        let mut entries = self
            .previews
            .entries
            .lock()
            .expect("never held across a panic");
        match entries.remove(id) {
            Some(preview) => preview.cancel.cancel(),
            None => {
                let mut closed = self
                    .previews
                    .closed
                    .lock()
                    .expect("never held across a panic");
                if closed.len() >= REMEMBERED_CLOSES {
                    closed.clear();
                }
                closed.insert(id.to_string());
            }
        }
        drop(entries);
        if let Ok(root) = self.preview_root() {
            let _ = std::fs::remove_dir_all(root.join(id));
        }
    }

    /// The copy of the preview `id` and how it is shown; `None` while it is not ready and after it was closed.
    pub fn shown_preview(&self, id: &str) -> Option<(PathBuf, PreviewKind)> {
        self.previews
            .entries
            .lock()
            .expect("never held across a panic")
            .get(id)
            .and_then(|preview| preview.ready.clone())
    }

    /// Opens a prepared preview's copy in the system's default app for its type.
    pub fn open_preview_externally(&self, id: &str) -> Result<(), String> {
        let (file, _) = self.shown_preview(id).ok_or("this preview is not open")?;
        let mut child = Command::new(&self.opener)
            .arg(file)
            .spawn()
            .map_err(|error| error.to_string())?;
        // Reaped on a thread so the opener never lingers as a zombie.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }

    /// Does the work of `prepare_preview`, with the registry entry removed by the caller on failure.
    async fn prepare(
        &self,
        id: &str,
        name: &str,
        path: Option<&str>,
    ) -> Result<PreviewResult, Failure> {
        if !is_valid_id(id) || !names::is_valid(name) {
            return Err(Failure::new(Reason::Other, "invalid id or name"));
        }
        let entry_path = match path {
            Some(path) => Some(
                clean_path(path)
                    .filter(|clean| !clean.is_empty())
                    .ok_or_else(|| Failure::new(Reason::Other, "invalid path"))?,
            ),
            None => None,
        };
        let cancel = Arc::new(Cancel::new());
        // The same order as `close_preview`, and both held until the entry is in: a close lands before or after, never between.
        {
            let mut entries = self
                .previews
                .entries
                .lock()
                .expect("never held across a panic");
            if self
                .previews
                .closed
                .lock()
                .expect("never held across a panic")
                .remove(id)
            {
                return Err(Failure::new(Reason::Other, "cancelled"));
            }
            #[cfg(feature = "test-trust")]
            self.previews.pause();
            if entries.contains_key(id) {
                return Err(Failure::new(
                    Reason::Other,
                    "this preview id is already in use",
                ));
            }
            entries.insert(
                id.to_string(),
                Preview {
                    cancel: cancel.clone(),
                    ready: None,
                },
            );
        }
        let client = self
            .engine()
            .await
            .map_err(|error| Failure::new(Reason::Other, error))?
            .client()
            .clone();
        let manifest = library::read(&client, name)
            .await
            .map_err(|error| Failure::from_rclone(error.message()))?
            .ok_or_else(|| Failure::new(Reason::NotFound, "this archive is not in the library"))?;

        let file_name = entry_path
            .as_deref()
            .map_or(name, |entry| entry.rsplit('/').next().unwrap_or(entry))
            .to_string();
        let root = self
            .preview_root()
            .map_err(|error| Failure::new(Reason::Other, error.to_string()))?;
        let folder = root.join(id);
        let target = folder.join(&file_name);
        let source = match (&entry_path, manifest.kind) {
            (None, Kind::File) => Source::Archive,
            (None, Kind::Folder) => {
                return Err(Failure::new(
                    Reason::Other,
                    "a folder cannot be previewed as one file",
                ));
            }
            (Some(entry), Kind::Folder) => Source::FolderEntry(entry.clone()),
            (Some(entry), Kind::File) if name.ends_with(".zip") => {
                let zip = self
                    .zip(&client, name)
                    .await
                    .map_err(|error| Failure::new(Reason::Other, error))?;
                let (index, _) = zip
                    .index
                    .file(entry)
                    .ok_or_else(|| Failure::new(Reason::NotFound, "no such file in the zip"))?;
                Source::ZipEntry(index, zip)
            }
            (Some(_), Kind::File) => {
                return Err(Failure::new(
                    Reason::NotFound,
                    "this archive has no folders",
                ));
            }
        };
        let size = match &source {
            Source::Archive => stat_size(&client, &format!("{VAULT}:"), name).await?,
            Source::ZipEntry(index, zip) => {
                zip.metadata.entry(*index).map_or(0, |entry| entry.size())
            }
            Source::FolderEntry(entry) => {
                stat_size(&client, &format!("{VAULT}:{name}"), entry).await?
            }
        };
        if size > self.preview_limit {
            return Err(Failure::new(
                Reason::TooLarge,
                format!("{size} bytes is over the preview limit"),
            ));
        }
        std::fs::create_dir_all(&folder)
            .map_err(|error| Failure::new(Reason::Other, error.to_string()))?;
        let fetched = match source {
            Source::Archive => {
                copy_file(
                    &client,
                    &cancel,
                    format!("{VAULT}:"),
                    name.to_string(),
                    &target,
                    self.preview_limit,
                )
                .await
            }
            Source::FolderEntry(entry) => {
                copy_file(
                    &client,
                    &cancel,
                    format!("{VAULT}:{name}"),
                    entry,
                    &target,
                    self.preview_limit,
                )
                .await
            }
            Source::ZipEntry(index, zip) => {
                let reader = RangeReader::new(
                    client.clone(),
                    format!("{VAULT}:"),
                    name.to_string(),
                    zip.size,
                    budget_of(size),
                    self.range_bytes.clone(),
                );
                let (target, cancel) = (target.clone(), cancel.clone());
                tokio::task::spawn_blocking(move || extract(reader, zip, index, &target, &cancel))
                    .await
                    .map_err(|error| Failure::new(Reason::Other, error.to_string()))?
            }
        };
        let cancelled = cancel.is_cancelled();
        if let Err(failure) = fetched.and_then(|finished| {
            if finished && !cancelled {
                Ok(())
            } else {
                Err(Failure::new(Reason::Other, "cancelled"))
            }
        }) {
            let _ = std::fs::remove_dir_all(&folder);
            return Err(failure);
        }
        let other = |error: std::io::Error| Failure::new(Reason::Other, error.to_string());
        let size = std::fs::metadata(&target).map_err(other)?.len();
        // Before anybody can open it: the Mac asks about what is marked and runs what is not.
        quarantine::mark(&target).map_err(other)?;
        let kind = match PreviewKind::of(&file_name) {
            PreviewKind::Pdf if !is_pdf(&target).map_err(other)? => PreviewKind::Other,
            kind => kind,
        };
        if let Some(preview) = self
            .previews
            .entries
            .lock()
            .expect("never held across a panic")
            .get_mut(id)
        {
            preview.ready = Some((target.clone(), kind));
        }
        Ok(PreviewResult::Ready {
            id: id.to_string(),
            kind,
            file_name,
            size,
            path: target,
        })
    }
}

/// The size of the stored file `remote` of `fs`, as the storage has it now.
async fn stat_size(
    client: &crate::engine::RcClient,
    fs: &str,
    remote: &str,
) -> Result<u64, Failure> {
    let stat: Value = client
        .call(
            "operations/stat",
            json!({ "fs": fs, "remote": remote, "_config": quick() }),
        )
        .await
        .map_err(|error| Failure::from_rclone(error.message()))?;
    let item = &stat["item"];
    if item.is_null() || item["IsDir"].as_bool().unwrap_or(false) {
        return Err(Failure::new(
            Reason::NotFound,
            "no such file in the archive",
        ));
    }
    Ok(item["Size"].as_u64().unwrap_or(0))
}

/// Whether the file at `path` is a PDF by its content: the header stands within its first kilobyte.
fn is_pdf(path: &Path) -> std::io::Result<bool> {
    let mut start = Vec::new();
    File::open(path)?.take(1024).read_to_end(&mut start)?;
    Ok(start.windows(5).any(|bytes| bytes == b"%PDF-"))
}

/// Where a preview's bytes come from.
enum Source {
    /// The archive itself, a single file.
    Archive,
    /// A file inside a folder archive.
    FolderEntry(String),
    /// The entry at this position of a zip archive.
    ZipEntry(usize, crate::contents::CachedZip),
}

/// Copies `remote` of `fs` to the file `target` with rclone, which stops past `limit` bytes; `Ok(false)` means it was cancelled.
async fn copy_file(
    client: &crate::engine::RcClient,
    cancel: &Cancel,
    fs: String,
    remote: String,
    target: &Path,
    limit: u64,
) -> Result<bool, Failure> {
    let (folder, file_name) = (
        target.parent().expect("a copy has a folder"),
        target.file_name().expect("a copy has a name"),
    );
    run_job_with(
        client,
        cancel,
        "operations/copyfile",
        json!({
            "srcFs": fs, "srcRemote": remote, "dstFs": folder, "dstRemote": file_name.to_string_lossy(),
            // The storage may serve more than it said it has.
            "_config": { "MaxTransfer": limit, "CutoffMode": "HARD" },
        }),
        |_| {},
    )
    .await
    .map_err(|message| Failure::from_rclone(&message))
}

/// Inflates one zip entry into `target`, reading only that entry's bytes; `Ok(false)` means it was cancelled.
fn extract(
    reader: RangeReader,
    zip: crate::contents::CachedZip,
    index: usize,
    target: &Path,
    cancel: &Cancel,
) -> Result<bool, Failure> {
    // SAFETY: the metadata was parsed from this very zip, and the reader reads the same stored object.
    let mut archive = unsafe { ZipArchive::unsafe_new_with_metadata(reader, zip.metadata) };
    let mut entry = archive
        .by_index(index)
        .map_err(|error| Failure::new(Reason::Other, error.to_string()))?;
    let mut file =
        File::create(target).map_err(|error| Failure::new(Reason::Other, error.to_string()))?;
    match zipping::copy(
        &mut entry,
        &mut file,
        &|| cancel.is_cancelled(),
        &mut |_| {},
    ) {
        Ok(()) => Ok(true),
        Err(Stop::Cancelled) => Ok(false),
        Err(Stop::Failed(message)) => Err(Failure::from_rclone(&message)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_copy_stops_at_the_limit_whatever_the_storage_said_it_has() {
        let (_engine, client) = crate::engine::tests::started().await;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("big"), vec![7u8; 3_000_000]).unwrap();
        // Named apart from the target's: between two paths of one remote a Mac clones the file, and nothing is transferred.
        let fs = format!(":local:{}", dir.path().to_string_lossy());
        let out = tempfile::tempdir().unwrap();
        let target = out.path().join("copy");
        let copy = async |limit: u64| {
            let cancel = Cancel::new();
            copy_file(&client, &cancel, fs.clone(), "big".into(), &target, limit).await
        };
        assert!(copy(2_000_000).await.is_err());
        assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);
        // One exactly as large as the limit is whole.
        assert!(matches!(copy(3_000_000).await, Ok(true)));
        assert_eq!(std::fs::metadata(&target).unwrap().len(), 3_000_000);
    }
}
