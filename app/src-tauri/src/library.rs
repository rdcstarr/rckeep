//! The archives in the vault: one encrypted manifest per verified archive, listed, read and deleted here.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::task::JoinSet;

use crate::connection::{is_network, quick};
use crate::engine::{Error, RcClient};
use crate::names;
use crate::vault::VAULT;

/// The vault folder that holds the manifests.
pub const MANIFEST_DIR: &str = ".rckeep";

/// How many manifests are read at the same time when listing.
const READ_BATCH: usize = 16;

/// Whether an archive is one file or a folder of files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A single file; a zip is a file.
    File,
    /// A folder of files.
    Folder,
}

/// What a manifest records about a verified archive.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Manifest {
    /// Whether the archive is a file or a folder.
    pub kind: Kind,
    /// The stored size in bytes.
    pub size: u64,
    /// When the upload was verified, as RFC 3339.
    pub uploaded: String,
    /// The archive this is the record of.
    pub name: String,
    /// What the archive holds, as `digest` sees it.
    pub sha256: String,
}

impl Manifest {
    /// A manifest of the archive `name`, which holds what `sha256` says, verified just now.
    pub fn now(name: &str, kind: Kind, size: u64, sha256: String) -> Self {
        let now = OffsetDateTime::now_utc()
            .replace_nanosecond(0)
            .expect("zero is a valid nanosecond");
        Self {
            kind,
            size,
            uploaded: now.format(&Rfc3339).expect("a UTC time always formats"),
            name: name.to_string(),
            sha256,
        }
    }

    /// Whether `other` is of the same archive, whatever name each is listed under.
    pub fn same_archive(&self, other: &Self) -> bool {
        (self.kind, self.size, &self.uploaded, &self.sha256)
            == (other.kind, other.size, &other.uploaded, &other.sha256)
    }
}

/// One archive as the library lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Archive {
    /// The archive's name.
    pub name: String,
    /// Whether it is a file or a folder.
    pub kind: Kind,
    /// The stored size in bytes.
    pub size: u64,
    /// When the upload was verified, as RFC 3339.
    pub uploaded: String,
}

/// The file inside `MANIFEST_DIR` that holds the manifest of `name`.
fn manifest_file(name: &str) -> String {
    format!("{name}.json")
}

/// Whether an error only says that the thing to remove was already gone.
fn is_gone(error: &Error) -> bool {
    error.status() == Some(404) || error.message().contains("not found")
}

/// What a manifest looked like when it was last read, and the listing entry that read was made under.
#[derive(Clone)]
struct CachedManifest {
    mod_time: String,
    size: u64,
    manifest: Option<Manifest>,
}

/// The manifests read this session, so listing again re-reads only the ones that changed.
///
/// An entry is trusted while the storage still lists the manifest with the same modification time
/// and size, which is how another Mac's rewrite or delete is noticed. This Mac's own writes and
/// deletes also drop their entry (`forget`), in case a rewrite lands within the same instant.
#[derive(Default)]
pub struct ManifestCache {
    entries: Mutex<HashMap<String, CachedManifest>>,
    /// How many manifests have been read from the storage, for tests that count the work a listing does.
    pub reads: AtomicU64,
}

impl ManifestCache {
    /// Forgets every manifest, because the connection changed.
    pub fn clear(&self) {
        self.entries
            .lock()
            .expect("never held across a panic")
            .clear();
    }

    /// Forgets the manifest of `name`, so the next listing reads it again.
    pub fn forget(&self, name: &str) {
        self.entries
            .lock()
            .expect("never held across a panic")
            .remove(name);
    }
}

/// Lists the archives that have a manifest, newest upload first.
///
/// One listing of the manifest folder tells which manifests are new or changed; only those are read.
pub async fn list(client: &RcClient, cache: &ManifestCache) -> Result<Vec<Archive>, Error> {
    let listing = client
        .call(
            "operations/list",
            json!({ "fs": format!("{VAULT}:{MANIFEST_DIR}"), "remote": "", "_config": quick() }),
        )
        .await?;
    // name -> (modification time, size) as the storage lists it now.
    let listed: HashMap<String, (String, u64)> = listing["list"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| !item["IsDir"].as_bool().unwrap_or(false))
        .filter_map(|item| {
            let name = item["Name"].as_str()?.strip_suffix(".json")?.to_string();
            let when = item["ModTime"].as_str().unwrap_or_default().to_string();
            Some((name, (when, item["Size"].as_u64().unwrap_or(0))))
        })
        // Bookkeeping files such as the pending-rename marker start with a dot, which no archive name does.
        .filter(|(name, _)| names::is_valid(name))
        .collect();
    let stale: Vec<String> = {
        let mut entries = cache.entries.lock().expect("never held across a panic");
        entries.retain(|name, _| listed.contains_key(name));
        listed
            .iter()
            .filter(|(name, (when, size))| {
                !entries
                    .get(*name)
                    .is_some_and(|cached| cached.mod_time == *when && cached.size == *size)
            })
            .map(|(name, _)| name.clone())
            .collect()
    };
    for batch in stale.chunks(READ_BATCH) {
        let mut reads = JoinSet::new();
        for name in batch {
            let (client, name) = (client.clone(), name.clone());
            reads.spawn(async move { read(&client, &name).await.map(|manifest| (name, manifest)) });
        }
        while let Some(read) = reads.join_next().await {
            let read = read.map_err(|error| Error::Transport(error.to_string()))?;
            cache.reads.fetch_add(1, Ordering::SeqCst);
            let (name, manifest) = match read {
                Ok(read) => read,
                Err(error) if is_network(error.message()) => return Err(error),
                // One that is damaged must not hide the others; it is not kept, so the next listing reads it again.
                Err(_) => continue,
            };
            let (mod_time, size) = listed[&name].clone();
            cache
                .entries
                .lock()
                .expect("never held across a panic")
                .insert(
                    name,
                    CachedManifest {
                        mod_time,
                        size,
                        manifest,
                    },
                );
        }
    }
    let entries = cache.entries.lock().expect("never held across a panic");
    let mut archives: Vec<Archive> = listed
        .keys()
        .filter_map(|name| {
            let manifest = entries.get(name)?.manifest.clone()?;
            Some(Archive {
                name: name.clone(),
                kind: manifest.kind,
                size: manifest.size,
                uploaded: manifest.uploaded,
            })
        })
        .collect();
    archives.sort_by(|a, b| {
        b.uploaded
            .cmp(&a.uploaded)
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(archives)
}

/// Reads the manifest of `name`; `None` when it has none or its content is not a manifest of it.
pub async fn read(client: &RcClient, name: &str) -> Result<Option<Manifest>, Error> {
    let bytes = client
        .get_file(&format!("{VAULT}:{MANIFEST_DIR}"), &manifest_file(name))
        .await?;
    // Nothing ties an encrypted file to its name, so the record of another archive can be served in its place.
    Ok(bytes
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .filter(|manifest: &Manifest| manifest.name == name))
}

/// Writes the manifest of `name`, which is what makes the archive appear in the list.
pub async fn write(client: &RcClient, name: &str, manifest: &Manifest) -> Result<(), Error> {
    let named = Manifest {
        name: name.to_string(),
        ..manifest.clone()
    };
    let content = serde_json::to_vec(&named).expect("a manifest always serialises");
    client
        .upload_file(
            &format!("{VAULT}:{MANIFEST_DIR}"),
            "",
            &manifest_file(name),
            content,
        )
        .await
}

/// Whether there is anything at `remote` of `fs`.
async fn is_there(client: &RcClient, fs: &str, remote: &str) -> Result<bool, Error> {
    let answer = client
        .call(
            "operations/stat",
            json!({ "fs": fs, "remote": remote, "_config": quick() }),
        )
        .await?;
    Ok(!answer["item"].is_null())
}

/// The objects of kind `kind` stored under `name`, with their sizes; a file archive is one object, under no path.
pub async fn objects(
    client: &RcClient,
    name: &str,
    kind: Kind,
) -> Result<BTreeMap<String, u64>, Error> {
    if kind == Kind::File {
        let answer = client
            .call(
                "operations/stat",
                json!({ "fs": format!("{VAULT}:"), "remote": name, "opt": { "filesOnly": true } }),
            )
            .await?;
        let size = answer["item"]["Size"].as_u64();
        return Ok(size.map(|size| (String::new(), size)).into_iter().collect());
    }
    let listing = client
        .call(
            "operations/list",
            // Without the times: reading them takes a request for each object, one after another.
            json!({
                "fs": format!("{VAULT}:{name}"), "remote": "",
                "opt": { "recurse": true, "filesOnly": true, "noModTime": true, "noMimeType": true },
            }),
        )
        .await;
    match listing {
        Ok(listing) => Ok(listing["list"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| Some((item["Path"].as_str()?.to_string(), item["Size"].as_u64()?)))
            .collect()),
        Err(error) if error.status() == Some(404) => Ok(BTreeMap::new()),
        Err(error) => Err(error),
    }
}

/// Whether something is stored as the manifest of `name`, readable or not.
pub async fn has_manifest(client: &RcClient, name: &str) -> Result<bool, Error> {
    is_there(
        client,
        &format!("{VAULT}:{MANIFEST_DIR}"),
        &manifest_file(name),
    )
    .await
}

/// Whether `name` is taken, by archive data or by a manifest.
pub async fn exists(client: &RcClient, name: &str) -> Result<bool, Error> {
    let vault = format!("{VAULT}:");
    let (data, manifest) =
        tokio::join!(is_there(client, &vault, name), has_manifest(client, name),);
    Ok(data? || manifest?)
}

/// Deletes the stored data of `name`, whichever kind it is when `kind` is unknown; already gone is fine.
pub async fn remove_data(client: &RcClient, name: &str, kind: Option<Kind>) -> Result<(), Error> {
    let fs = format!("{VAULT}:");
    let mut attempts: Vec<(&str, Value)> = Vec::new();
    if kind != Some(Kind::Folder) {
        attempts.push(("operations/deletefile", json!({ "fs": fs, "remote": name })));
    }
    if kind != Some(Kind::File) {
        attempts.push(("operations/purge", json!({ "fs": fs, "remote": name })));
    }
    for (method, params) in attempts {
        match client.call(method, params).await {
            Err(error) if !is_gone(&error) => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

/// Deletes the file `file` of the manifest folder; already gone is fine.
pub async fn delete_file_in_manifest_dir(client: &RcClient, file: &str) -> Result<(), Error> {
    let deleted = client
        .call(
            "operations/deletefile",
            json!({ "fs": format!("{VAULT}:{MANIFEST_DIR}"), "remote": file }),
        )
        .await;
    match deleted {
        Err(error) if !is_gone(&error) => Err(error),
        _ => Ok(()),
    }
}

/// Deletes the manifest of `name`, so the archive stops being listed; already gone is fine.
pub async fn delete_manifest(client: &RcClient, name: &str) -> Result<(), Error> {
    delete_file_in_manifest_dir(client, &manifest_file(name)).await
}

/// Deletes an archive's data, then its manifest, so a failure halfway leaves it listed and retryable.
pub async fn delete(client: &RcClient, name: &str) -> Result<(), Error> {
    let kind = read(client, name).await?.map(|manifest| manifest.kind);
    remove_data(client, name, kind).await?;
    delete_manifest(client, name).await
}

/// What a dropped Finder item is, and what the app proposes for it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DropItem {
    /// The item's path.
    pub path: String,
    /// Whether it is a file or a folder.
    pub kind: Kind,
    /// The archive name proposed for it.
    pub proposed_name: String,
    /// Its total size in bytes.
    pub size: u64,
    /// Whether there is room to zip it; always false for a file.
    pub can_zip: bool,
}

/// Whether a typed archive name follows the rule, whether it is already taken, and by which archive.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NameCheck {
    /// Whether the name follows the rule, with `.zip` added when it is to be zipped.
    pub valid: bool,
    /// Whether the name, or the name with `.zip`, is already an archive.
    pub exists: bool,
    /// The archive that has the name to be stored: the name itself, else its twin (`x` and `x.zip`); `None` when neither exists.
    pub taken_by: Option<String>,
    /// Whether an archive is listed under exactly the name to be stored, which is the only one the owner may replace.
    pub replaceable: bool,
}
