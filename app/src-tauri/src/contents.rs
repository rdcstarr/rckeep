//! Browsing inside archives: folder levels from rclone's listing, zip levels from the zip's own index.
//!
//! A zip is never downloaded to be browsed. Its central directory sits at the end of the file, and
//! rcd's file server honours HTTP range requests on the crypt remote, so only that tail is fetched.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde_json::json;
use tokio::runtime::Handle;
use zip::ZipArchive;
use zip::read::ZipArchiveMetadata;

use crate::backend::{Backend, failed};
use crate::connection::quick;
use crate::engine::RcClient;
use crate::library::{self, Kind, Manifest};
use crate::names;
use crate::vault::VAULT;

/// How many bytes one range request asks for, at least.
const CHUNK: u64 = 1 << 20;

/// The most bytes that are fetched to read one zip's index, whatever its size; the index of a few million entries fits.
const MOST_OF_AN_INDEX: u64 = 256 << 20;

/// How many bytes may be fetched to read something of `size` bytes: a zip can point back and forth in itself without end.
pub fn budget_of(size: u64) -> u64 {
    size.saturating_mul(2).saturating_add(8 << 20)
}

/// One entry inside a folder or zip archive, one level at a time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ContentEntry {
    /// The entry's own name, without its folder.
    pub name: String,
    /// Whether it is a folder or a file.
    pub kind: EntryKind,
    /// Bytes; 0 for folders.
    pub size: u64,
}

/// Whether a listed entry is a folder or a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    /// A folder.
    Folder,
    /// A file.
    File,
}

/// A seekable, buffered reader over one stored object that fetches only the ranges it is asked for.
pub struct RangeReader {
    client: RcClient,
    runtime: Handle,
    fs: String,
    path: String,
    size: u64,
    position: u64,
    buffer: Vec<u8>,
    buffer_start: u64,
    fetched: Arc<AtomicU64>,
    /// How many bytes may still be fetched.
    left: u64,
    /// Set when a fetch failed, so that what was read is no verdict on the zip.
    broken: Arc<AtomicBool>,
}

impl RangeReader {
    /// A reader over `path` of `fs`, which is `size` bytes long and of which `budget` bytes are fetched at most; `fetched` counts them.
    ///
    /// Reads block, so it must be used from a blocking thread, not from async code.
    pub fn new(
        client: RcClient,
        fs: String,
        path: String,
        size: u64,
        budget: u64,
        fetched: Arc<AtomicU64>,
    ) -> Self {
        Self {
            client,
            runtime: Handle::current(),
            fs,
            path,
            size,
            position: 0,
            buffer: Vec::new(),
            buffer_start: 0,
            fetched,
            left: budget,
            broken: Arc::default(),
        }
    }

    /// The flag that is set when a fetch fails.
    fn broken(&self) -> Arc<AtomicBool> {
        self.broken.clone()
    }

    /// Replaces the buffer with the range that starts at the current position.
    fn fill(&mut self) -> io::Result<()> {
        let end = (self.position + CHUNK).min(self.size) - 1;
        let Some(left) = self.left.checked_sub(end - self.position + 1) else {
            return Err(io::Error::other("this zip takes too much to read"));
        };
        self.left = left;
        let bytes = self
            .runtime
            .block_on(
                self.client
                    .get_range(&self.fs, &self.path, self.position, end),
            )
            .map_err(|error| {
                self.broken.store(true, Ordering::SeqCst);
                io::Error::other(error)
            })?;
        self.fetched.fetch_add(bytes.len() as u64, Ordering::SeqCst);
        self.buffer_start = self.position;
        self.buffer = bytes;
        Ok(())
    }
}

impl Read for RangeReader {
    /// Reads from the buffer, fetching the next range first when the position is outside it.
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.position >= self.size || out.is_empty() {
            return Ok(0);
        }
        let inside = self.position >= self.buffer_start
            && self.position < self.buffer_start + self.buffer.len() as u64;
        if !inside {
            self.fill()?;
        }
        let from = (self.position - self.buffer_start) as usize;
        let count = out.len().min(self.buffer.len() - from);
        out[..count].copy_from_slice(&self.buffer[from..from + count]);
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for RangeReader {
    /// Moves the position; nothing is fetched until the next read.
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        let position = match target {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(offset) => self.size.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        };
        self.position = position
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"))?;
        Ok(self.position)
    }
}

/// The folder levels of a zip, built once from its central directory.
pub struct ZipIndex {
    levels: HashMap<String, Vec<ContentEntry>>,
    files: HashMap<String, (usize, u64)>,
    total_size: u64,
}

/// Splits an entry name into path components, or `None` when it could leave its folder.
fn components(name: &str) -> Option<Vec<&str>> {
    if name.starts_with('/') {
        return None;
    }
    let parts: Vec<&str> = name.split('/').filter(|part| !part.is_empty()).collect();
    (!parts.iter().any(|part| *part == ".." || *part == ".")).then_some(parts)
}

impl ZipIndex {
    /// Builds the levels from the entry names, adding the folders that only appear inside file paths.
    pub fn from_metadata(metadata: &ZipArchiveMetadata) -> Self {
        let mut folders: BTreeMap<String, BTreeMap<String, ()>> = BTreeMap::new();
        let mut files_at: BTreeMap<String, Vec<(String, u64)>> = BTreeMap::new();
        let mut files = HashMap::new();
        folders.entry(String::new()).or_default();
        for index in 0..metadata.len() {
            let Ok(entry) = metadata.entry(index) else {
                continue;
            };
            let Ok(name) = entry.name() else { continue };
            let Some(parts) = components(&name) else {
                continue;
            };
            if parts.is_empty() || entry.is_symlink() {
                continue;
            }
            let is_folder = entry.is_dir() || name.ends_with('/');
            let depth = if is_folder {
                parts.len()
            } else {
                parts.len() - 1
            };
            for level in 0..depth {
                folders
                    .entry(parts[..level].join("/"))
                    .or_default()
                    .insert(parts[level].to_string(), ());
                folders.entry(parts[..=level].join("/")).or_default();
            }
            if !is_folder {
                let folder = parts[..depth].join("/");
                files_at
                    .entry(folder)
                    .or_default()
                    .push((parts[depth].to_string(), entry.size()));
                files.insert(parts.join("/"), (index, entry.size()));
            }
        }
        let levels = folders
            .into_iter()
            .map(|(path, children)| {
                let mut entries: Vec<ContentEntry> = children
                    .into_keys()
                    .map(|name| ContentEntry {
                        name,
                        kind: EntryKind::Folder,
                        size: 0,
                    })
                    .collect();
                entries.sort_by_key(|entry| entry.name.to_lowercase());
                let mut inside = files_at.remove(&path).unwrap_or_default();
                inside.sort_by_key(|(name, _)| name.to_lowercase());
                entries.extend(inside.into_iter().map(|(name, size)| ContentEntry {
                    name,
                    kind: EntryKind::File,
                    size,
                }));
                (path, entries)
            })
            .collect();
        // Over every entry, also those that are not listed and those that take the place of another: all of them are unpacked.
        let total_size = (0..metadata.len())
            .filter_map(|index| metadata.entry(index).ok())
            .fold(0u64, |sum, entry| sum.saturating_add(entry.size()));
        Self {
            levels,
            files,
            total_size,
        }
    }

    /// The entries one level inside `path` (`""` for the top); empty when there is no such folder.
    pub fn level(&self, path: &str) -> Vec<ContentEntry> {
        self.levels.get(path).cloned().unwrap_or_default()
    }

    /// The size in bytes of everything in the zip once unpacked, as it declares it.
    pub fn total_size(&self) -> u64 {
        self.total_size
    }

    /// The position and size of the file at `path` inside the zip.
    pub fn file(&self, path: &str) -> Option<(usize, u64)> {
        self.files.get(path).copied()
    }
}

/// What is kept about one zip for the session.
#[derive(Clone)]
pub struct CachedZip {
    /// The parsed central directory, reusable over any new reader of the same zip.
    pub metadata: Arc<ZipArchiveMetadata>,
    /// The folder levels built from it.
    pub index: Arc<ZipIndex>,
    /// The zip's stored size in bytes.
    pub size: u64,
}

/// The zips opened this session, by archive name.
#[derive(Default)]
pub struct ZipCache {
    zips: Mutex<HashMap<String, Opened>>,
    /// Held while the index of the archive of that name is read, so that it is read once however many ask for it.
    reading: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

/// What reading the index of an archive came to, good for as long as the archive keeps its manifest.
struct Opened {
    manifest: Manifest,
    zip: Result<CachedZip, String>,
}

impl ZipCache {
    /// Forgets every index, because the connection changed.
    pub fn clear(&self) {
        self.zips.lock().expect("never held across a panic").clear();
    }

    /// Forgets the index of `name`, because the archive was deleted or replaced.
    pub fn forget(&self, name: &str) {
        self.zips
            .lock()
            .expect("never held across a panic")
            .remove(name);
    }

    /// What reading the index of `name` came to, when the archive has still the manifest `manifest`.
    fn opened(&self, name: &str, manifest: &Manifest) -> Option<Result<CachedZip, String>> {
        self.zips
            .lock()
            .expect("never held across a panic")
            .get(name)
            .filter(|opened| opened.manifest == *manifest)
            .map(|opened| opened.zip.clone())
    }

    /// The lock of whoever reads the index of `name`.
    fn reading(&self, name: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.reading
            .lock()
            .expect("never held across a panic")
            .entry(name.to_string())
            .or_default()
            .clone()
    }
}

/// Cleans a path typed or sent by the frontend: `None` when it could leave the archive.
pub fn clean_path(path: &str) -> Option<String> {
    components(path).map(|parts| parts.join("/"))
}

impl Backend {
    /// Lists one level inside a folder or zip archive; `path` is `""` for its top.
    pub async fn list_contents(
        &self,
        name: String,
        path: String,
    ) -> Result<Vec<ContentEntry>, String> {
        self.ensure_words_fit().await?;
        if !names::is_valid(&name) {
            return Err("invalid name".into());
        }
        let path = clean_path(&path).ok_or("invalid path")?;
        let client = self.engine().await?.client().clone();
        let manifest = library::read(&client, &name)
            .await
            .map_err(failed)?
            .ok_or("this archive is not in the library")?;
        if manifest.kind == Kind::Folder {
            return list_folder(&client, &name, &path).await;
        }
        if !name.ends_with(".zip") {
            return Ok(Vec::new());
        }
        Ok(self.zip(&client, &name).await?.index.level(&path))
    }

    /// The cached index of the zip `name`, reading it with range requests when it is new or was replaced.
    pub async fn zip(&self, client: &RcClient, name: &str) -> Result<CachedZip, String> {
        let manifest = library::read(client, name)
            .await
            .map_err(failed)?
            .ok_or("this archive is not in the library")?;
        let reading = self.zips.reading(name);
        let _one = reading.lock().await;
        if let Some(opened) = self.zips.opened(name, &manifest) {
            return opened;
        }
        let reader = RangeReader::new(
            client.clone(),
            format!("{VAULT}:"),
            name.to_string(),
            manifest.size,
            budget_of(manifest.size).min(MOST_OF_AN_INDEX),
            self.range_bytes.clone(),
        );
        let broken = reader.broken();
        let zip = tokio::task::spawn_blocking(move || ZipArchive::new(reader))
            .await
            .map_err(|error| error.to_string())?
            .map(|opened| {
                let metadata = opened.metadata();
                CachedZip {
                    index: Arc::new(ZipIndex::from_metadata(&metadata)),
                    metadata,
                    size: manifest.size,
                }
            })
            .map_err(|error| error.to_string());
        // A zip that could not be fetched is tried again; one that could not be read stays as it is.
        if !broken.load(Ordering::SeqCst) {
            let opened = Opened {
                manifest,
                zip: zip.clone(),
            };
            self.zips
                .zips
                .lock()
                .expect("never held across a panic")
                .insert(name.to_string(), opened);
        }
        zip
    }
}

/// Lists one level of a folder archive with rclone.
async fn list_folder(
    client: &RcClient,
    name: &str,
    path: &str,
) -> Result<Vec<ContentEntry>, String> {
    let listing = client
        .call(
            "operations/list",
            json!({ "fs": format!("{VAULT}:{name}"), "remote": path, "_config": quick() }),
        )
        .await
        .map_err(failed)?;
    let mut folders = Vec::new();
    let mut files = Vec::new();
    for item in listing["list"].as_array().into_iter().flatten() {
        let Some(entry_name) = item["Name"].as_str() else {
            continue;
        };
        if item["IsDir"].as_bool().unwrap_or(false) {
            folders.push(ContentEntry {
                name: entry_name.to_string(),
                kind: EntryKind::Folder,
                size: 0,
            });
        } else {
            let size = item["Size"].as_u64().unwrap_or(0);
            files.push(ContentEntry {
                name: entry_name.to_string(),
                kind: EntryKind::File,
                size,
            });
        }
    }
    folders.sort_by_key(|entry| entry.name.to_lowercase());
    files.sort_by_key(|entry| entry.name.to_lowercase());
    folders.extend(files);
    Ok(folders)
}
