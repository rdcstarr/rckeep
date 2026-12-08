//! Storing a local item as an archive: copied, verified against the original, listed. When that does not end, what was stored goes again,
//! and nothing that somebody else stored under the name meanwhile.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::backend::{Backend, failed};
use crate::digest;
use crate::engine::RcClient;
use crate::library::{self, Kind, Manifest};
use crate::localfs::{self, is_the_macs};
use crate::transfers::{Cancel, Reporter, Step, run_job};
use crate::vault::VAULT;

/// The error of an upload or a conversion whose name is an archive's by now.
pub const NAME_EXISTS: &str = "name exists";

/// The failure of an upload that ended after another Mac listed an archive under its name: the storage keeps the last copy of a file, so
/// this one may be in the place of the other's, and the owner has to know.
const COLLIDED: &str = "another Mac listed an archive of this name while this upload ran; one may have replaced the other's data, so upload that archive again";

/// The failure of an upload whose objects another Mac removed or replaced before it could be listed.
const GONE: &str = "what was stored was changed while it was verified";

/// Stores `local` as the new archive `name` of kind `kind` and lists it; `Ok(false)` means cancelled.
pub async fn store(
    backend: &Backend,
    reporter: &Reporter,
    cancel: &Arc<Cancel>,
    local: &Path,
    name: &str,
    kind: Kind,
) -> Result<bool, String> {
    let client = backend.engine().await?.client().clone();
    let size = crate::upload::blocking_size(local).await?;
    reporter.progress(Step::Uploading, 0, size, None);
    // A rename may have begun with this name since the upload was queued: what is under it then may be all there is of its archive.
    backend.ensure_not_recovering(&[name]).await?;
    if library::exists(&client, name).await.map_err(failed)? {
        // Zipping or converting took its time, and another Mac may have taken the name meanwhile.
        return Err(NAME_EXISTS.into());
    }
    let (method, params) = copy_params(local, name, kind);
    let copied = copy(backend, reporter, cancel, method, params).await;
    // A file is there only once its copy ended; of a folder, some of it may be there however the copy ended.
    let mine = match (&copied, kind) {
        (Ok(true), Kind::File) => version(&client, name).await,
        _ => Ok(None),
    };
    let listed = match (copied, &mine) {
        (Ok(true), Ok(mine)) => list(backend, reporter, cancel, local, name, kind, mine).await,
        (Ok(true), Err(error)) => Err(error.clone()),
        (other, _) => other,
    };
    if !matches!(listed, Ok(true)) {
        remove_own(backend, local, name, kind, mine.unwrap_or(None)).await;
    }
    listed
}

/// How long a cancelled copy may take to stop before its rclone is ended: a copy that is sending stops in a fraction of a second.
const STOP_PATIENCE: Duration = Duration::from_secs(5);

/// Runs the copy `method` on the copier, the one copy it runs since transfers take turns; `Ok(false)` means cancelled.
async fn copy(
    backend: &Backend,
    reporter: &Reporter,
    cancel: &Arc<Cancel>,
    method: &str,
    params: Value,
) -> Result<bool, String> {
    let copier = backend.copier().await?;
    // Before the first byte goes out rclone reads the whole file for the checksum stored with it, and it does not heed a stop
    // while it reads: only ending its process ends that, which is why copies have an rclone of their own.
    tokio::select! {
        copied = run_job(copier.client(), cancel, reporter, Step::Uploading, method, params) => copied,
        () = async {
            cancel.cancelled().await;
            tokio::time::sleep(STOP_PATIENCE).await;
        } => {
            backend.end_copier();
            Ok(false)
        }
    }
}

/// The rc method and parameters that copy `local` into the vault as `name`.
fn copy_params(local: &Path, name: &str, kind: Kind) -> (&'static str, Value) {
    if kind == Kind::Folder {
        return (
            "sync/copy",
            json!({ "srcFs": localfs::with_links(local), "dstFs": format!("{VAULT}:{name}") }),
        );
    }
    let directory = local.parent().expect("a file has a folder");
    let file = local
        .file_name()
        .expect("a file has a name")
        .to_string_lossy();
    (
        "operations/copyfile",
        json!({ "srcFs": directory, "srcRemote": file, "dstFs": format!("{VAULT}:"), "dstRemote": name }),
    )
}

/// Verifies what was stored and writes the manifest; `Ok(false)` means cancelled.
async fn list(
    backend: &Backend,
    reporter: &Reporter,
    cancel: &Arc<Cancel>,
    local: &Path,
    name: &str,
    kind: Kind,
    mine: &Option<Value>,
) -> Result<bool, String> {
    let client = backend.engine().await?.client().clone();
    let size = crate::upload::blocking_size(local).await?;
    reporter.progress(Step::Verifying, 0, size, None);
    // Before the check, so that a file that changes in between fails it and no wrong digest or size is ever recorded.
    let Some(taken) = digest::take(local, cancel).await? else {
        return Ok(false);
    };
    let verified = tokio::select! {
        verified = backend.cryptcheck(local, name, kind) => verified,
        () = cancel.cancelled() => return Ok(false),
    };
    verified.map_err(|error| format!("the stored copy does not match the original: {error}"))?;
    // The check may have taken hours, and another Mac's cleanup of a failed upload of this name a moment.
    let mut macs_stored = 0;
    let still_there = match kind {
        Kind::File => version(&client, name).await? == *mine,
        Kind::Folder => {
            let stored = library::objects(&client, name, kind)
                .await
                .map_err(failed)?;
            // The Mac's own files are stored as they are but not compared, so they are not counted either.
            let (macs, others): (Vec<_>, Vec<_>) = stored
                .iter()
                .partition(|(path, _)| is_the_macs(path.rsplit('/').next().unwrap_or(path)));
            macs_stored = macs
                .iter()
                .filter(|(path, _)| !path.ends_with(".rclonelink"))
                .map(|(_, size)| **size)
                .sum();
            others.len() as u64 == taken.files - taken.macs_files
        }
    };
    if !still_there {
        return Err(GONE.into());
    }
    // Last, as all of the above took its time.
    if !is_free(backend, name).await? {
        return Err(COLLIDED.into());
    }
    // What a download brings back: the Mac's own files as the storage holds them, which are not the ones that were compared.
    let size = taken.size - taken.macs_size + macs_stored;
    let manifest = Manifest::now(name, kind, size, taken.sha256);
    library::write(&client, name, &manifest)
        .await
        .map_err(failed)?;
    backend.forget_archive(name);
    Ok(true)
}

/// Whether no archive is listed under `name`; an error while a rename names it.
///
/// Asked in this order, because a rename lists its archive and removes its marker after that: one that ends in between is seen by the
/// second question.
pub async fn is_free(backend: &Backend, name: &str) -> Result<bool, String> {
    backend.ensure_not_recovering(&[name]).await?;
    let client = backend.engine().await?.client();
    let listed = library::has_manifest(client, name).await.map_err(failed)?;
    Ok(!listed)
}

/// What tells the object of the file archive `name` from another one under that name: its size and its time; `None` when there is none.
async fn version(client: &RcClient, name: &str) -> Result<Option<Value>, String> {
    let answer = client
        .call(
            "operations/stat",
            json!({ "fs": format!("{VAULT}:"), "remote": name, "opt": { "filesOnly": true } }),
        )
        .await
        .map_err(failed)?;
    let item = &answer["item"];
    Ok((!item.is_null()).then(|| json!([item["Size"], item["ModTime"]])))
}

/// Removes what a failed upload of `local` stored under `name`: nothing once an archive is listed there, nothing when the object has not
/// the size of the one that was stored (`mine`), nothing when a folder holds a path that `local` does not, and nothing while a rename names it.
async fn remove_own(backend: &Backend, local: &Path, name: &str, kind: Kind, mine: Option<Value>) {
    let Ok(client) = backend.engine().await.map(|engine| engine.client()) else {
        return;
    };
    if !matches!(library::has_manifest(client, name).await, Ok(false)) {
        return;
    }
    let own = match kind {
        Kind::File => match (mine, version(client, name).await) {
            // Not by its time: what made the upload fail may be that the storage changed the object.
            (Some(mine), Ok(Some(now))) => mine[0] == now[0],
            _ => false,
        },
        Kind::Folder => match library::objects(client, name, kind).await {
            Ok(stored) => {
                let local = local.to_path_buf();
                tokio::task::spawn_blocking(move || stored.keys().all(|path| is_from(&local, path)))
                    .await
                    .unwrap_or(false)
            }
            Err(_) => false,
        },
    };
    // Looking took a while, and another Mac that uploads the same may have listed it meanwhile, or begun a rename with this name.
    if own && is_free(backend, name).await == Ok(true) {
        let _ = library::remove_data(client, name, Some(kind)).await;
    }
}

/// Whether the object `path` can have come from the folder `local`: the file, or the link, is there. Its size is not asked: a file that grew
/// since is the same one, and whatever else was at its path this upload has replaced or was about to.
fn is_from(local: &Path, path: &str) -> bool {
    let has = |path: &str| {
        let is = |path: &str, wanted: fn(&std::fs::Metadata) -> bool| {
            std::fs::symlink_metadata(local.join(path)).is_ok_and(|metadata| wanted(&metadata))
        };
        is(path, std::fs::Metadata::is_file)
            || path
                .strip_suffix(".rclonelink")
                .is_some_and(|link| is(link, std::fs::Metadata::is_symlink))
    };
    has(path) || has(&without_pictures(path))
}

/// `path` with each control character that rclone lists as its picture (`Icon\r` as `Icon␍`: U+2400 plus the code, and U+2421 for the
/// delete character) put back; a file may be named with the picture itself, which is why the caller tries both.
fn without_pictures(path: &str) -> String {
    path.chars()
        .map(|c| match c {
            '\u{2400}'..='\u{241F}' => char::from((c as u32 - 0x2400) as u8),
            '\u{2421}' => '\u{7F}',
            other => other,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_object_is_from_a_folder_that_has_the_file_or_the_link() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/a.txt"), "alpha").unwrap();
        std::os::unix::fs::symlink("sub/a.txt", dir.path().join("link")).unwrap();
        for path in ["sub/a.txt", "link.rclonelink"] {
            assert!(is_from(dir.path(), path), "{path}");
        }
        for path in ["sub", "link", "other.txt", "sub/a.txt.rclonelink"] {
            assert!(!is_from(dir.path(), path), "{path}");
        }
    }

    #[test]
    fn an_object_is_from_a_folder_that_has_the_file_with_the_control_characters_rclone_draws() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub\u{7}dir")).unwrap();
        for name in ["Icon\r", "a\tb", "sub\u{7}dir/x\u{7f}", "pic\u{240d}"] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        for path in [
            "Icon\r",
            "Icon\u{240d}",
            "a\u{2409}b",
            "sub\u{2407}dir/x\u{2421}",
            "pic\u{240d}",
        ] {
            assert!(is_from(dir.path(), path), "{path:?}");
        }
        for path in ["Icon", "Icon\u{240a}", "a\u{2420}b", "pic\r"] {
            assert!(!is_from(dir.path(), path), "{path:?}");
        }
    }
}
