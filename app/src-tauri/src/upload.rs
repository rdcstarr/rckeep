//! The upload pipeline: zip if asked, copy into the vault, verify the stored copy, then write the manifest. A replacement is stored apart,
//! under a working name, and takes the old archive's name only once it is whole.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::backend::{Backend, failed};
use crate::engine::RcClient;
use crate::library::{self, Kind, Manifest};
use crate::localfs;
use crate::names;
use crate::rename::{self, PENDING_RECOVERY};
use crate::store::{self, NAME_EXISTS, store};
use crate::transfers::{Cancel, Ended, Reporter, Step, TransferKind};
use crate::zipping::{self, Stop};
use serde::Deserialize;

/// One queued upload, as the dialog sends it.
#[derive(Clone, Deserialize)]
pub struct UploadRequest {
    /// The local file or folder.
    pub path: String,
    /// The archive name; `.zip` is appended when `zip` is true.
    pub name: String,
    /// Whether to zip the folder first.
    pub zip: bool,
    /// Whether the owner confirmed replacing an existing archive.
    pub replace: bool,
}

/// An upload that passed the checks made when it was queued.
pub struct UploadJob {
    /// The local file or folder.
    pub path: PathBuf,
    /// The name it will have in the vault, `.zip` included.
    pub name: String,
    /// Whether the folder is zipped first.
    pub zip: bool,
    /// Whether it replaces the archive listed under its name.
    pub replace: bool,
}

impl Backend {
    /// Checks an upload request and queues it, returning the transfer id.
    pub async fn start_upload(&self, request: UploadRequest) -> Result<String, String> {
        self.ensure_not_updating()?;
        self.ensure_words_fit().await?;
        let path = PathBuf::from(&request.path);
        let metadata = std::fs::metadata(&path).map_err(|error| error.to_string())?;
        if !names::is_valid(&request.name) || (request.zip && request.name.contains('.')) {
            return Err("invalid name".into());
        }
        if request.zip && !metadata.is_dir() {
            return Err("only a folder can be zipped".into());
        }
        let name = if request.zip {
            format!("{}.zip", request.name)
        } else {
            request.name.clone()
        };
        // Replacing a name that an unfinished rename has moved something to would remove the only copy of it.
        self.ensure_not_recovering(&[&name]).await?;
        // The owner confirmed a replacement of what was there when the dialog asked: with nothing listed under the name any more, this is
        // a new archive, and every check of a new one applies.
        let replace = request.replace
            && library::has_manifest(self.engine().await?.client(), &name)
                .await
                .map_err(failed)?;
        if !replace && self.taken_by(&name).await?.is_some() {
            return Err(NAME_EXISTS.into());
        }
        // Two uploads of one name would write into the same folder, and the loser's cleanup would purge the winner's data.
        if !self.queue.claim(&name) {
            return Err(NAME_EXISTS.into());
        }
        let job = UploadJob {
            path,
            name: name.clone(),
            zip: request.zip,
            replace,
        };
        self.enqueue(
            TransferKind::Upload,
            name.clone(),
            crate::transfers::Task::Upload(job),
        )
        .inspect_err(|_| self.queue.unclaim(&[&name]))
    }
}

/// Measures a local item without blocking the async runtime.
pub async fn blocking_size(path: &Path) -> Result<u64, String> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || localfs::size_of(&path))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

/// Runs one upload; what it stored is removed when it fails or is cancelled, and the archive that it replaces is left whole until the new one is.
pub async fn upload(
    backend: &Backend,
    reporter: &Reporter,
    cancel: &Arc<Cancel>,
    job: UploadJob,
) -> Result<Ended, String> {
    let size = blocking_size(&job.path).await?;
    if job.replace {
        let client = backend.engine().await?.client().clone();
        // Somebody may have deleted it since the upload was queued: then there is nothing to replace, and it is stored as a new archive.
        if let Some(old) = library::read(&client, &job.name).await.map_err(failed)? {
            reporter.plan(&plan(&job, true), size);
            return replace(backend, reporter, cancel, &job, &old).await;
        }
    }
    reporter.plan(&plan(&job, false), size);
    add(backend, reporter, cancel, &job, &job.name).await
}

/// What `job` stores: its folder as it is, or a file, which a zipped folder is too.
fn kind(job: &UploadJob) -> Kind {
    if job.path.is_dir() && !job.zip {
        Kind::Folder
    } else {
        Kind::File
    }
}

/// The steps the upload of `job` goes through, each with its passes over the item; one that `replaces` ends by moving the new archive
/// into the old one's place.
fn plan(job: &UploadJob, replaces: bool) -> Vec<(Step, u32)> {
    let mut plan = Vec::new();
    if job.zip {
        plan.push((Step::Zipping, 1));
    }
    plan.extend(store::passes(kind(job)));
    if replaces {
        plan.push((Step::Moving, 1));
    }
    plan
}

/// Stores the item of `job` as the new archive `name`: zipped if asked, copied, verified and listed.
async fn add(
    backend: &Backend,
    reporter: &Reporter,
    cancel: &Arc<Cancel>,
    job: &UploadJob,
    name: &str,
) -> Result<Ended, String> {
    let kind = kind(job);
    // Another Mac may have taken the name since it was queued: no need to zip for that.
    let client = backend.engine().await?.client().clone();
    if library::exists(&client, name).await.map_err(failed)? {
        return Err(NAME_EXISTS.into());
    }
    // Held until the end so the temporary zip is removed on every outcome.
    let mut zipped = None;
    let local = if job.zip {
        let Some(work) = zip_to_temp(backend, reporter, cancel, &job.path).await? else {
            return Ok(Ended::Cancelled);
        };
        let local = work.path().join(ZIPPED);
        zipped = Some(work);
        local
    } else {
        job.path.clone()
    };
    let stored = store(backend, reporter, cancel, &local, name, kind).await;
    drop(zipped);
    Ok(match stored? {
        true => Ended::Done(None),
        false => Ended::Cancelled,
    })
}

/// The failure of a replacement that found the archive changed, or named by a rename, when it was about to take its place.
const CHANGED: &str = "the archive was changed or is being renamed by another Mac while its replacement was stored; it was left as it is";

/// The failure of a replacement whose archive was removed or changed by another Mac before it could take its place.
const LOST: &str = "the new archive was removed or changed by another Mac before it could take its place; the old archive was left as it is";

/// Replaces `old`, the archive listed under the name of `job`: the new one is stored under a working name, and only once it is verified
/// does it take the old one's place.
async fn replace(
    backend: &Backend,
    reporter: &Reporter,
    cancel: &Arc<Cancel>,
    job: &UploadJob,
    old: &Manifest,
) -> Result<Ended, String> {
    let working = claim_working_name(backend, &job.name).await?;
    let stored = add(backend, reporter, cancel, job, &working).await;
    let ended = match stored {
        Ok(Ended::Done(_)) => {
            // Marked before the last look at the cancel, so that a cancel the exchange will not heed never says it is stopping.
            reporter.unstoppable();
            // Until the old archive is removed the owner may still change their mind: what this upload stored goes, and nothing else.
            if cancel.is_cancelled() {
                withdraw(backend, &working).await;
                Ok(Ended::Cancelled)
            } else {
                exchange(backend, reporter, &job.name, &working, old).await
            }
        }
        other => other,
    };
    backend.queue.unclaim(&[&working]);
    ended
}

/// Claims the first working name for the replacement of `name` that is free: neither it nor its twin is taken, and no transfer holds it.
async fn claim_working_name(backend: &Backend, name: &str) -> Result<String, String> {
    let mut attempt = 1;
    loop {
        let candidate = working_name(name, attempt);
        attempt += 1;
        if !backend.queue.claim(&candidate) {
            continue;
        }
        match backend.taken_by(&candidate).await {
            Ok(None) => return Ok(candidate),
            Ok(Some(_)) => backend.queue.unclaim(&[&candidate]),
            Err(error) => {
                backend.queue.unclaim(&[&candidate]);
                return Err(error);
            }
        }
    }
}

/// The working name of the `attempt`th try for `name`: `-replacement` before its extension, then `-replacement-2`, `-replacement-3`...
fn working_name(name: &str, attempt: u32) -> String {
    let (words, extension) = name.split_at(name.find('.').unwrap_or(name.len()));
    match attempt {
        1 => format!("{words}-replacement{extension}"),
        _ => format!("{words}-replacement-{attempt}{extension}"),
    }
}

/// Puts the verified archive `working` in the place of `name`, which is still `old`: removes `old` and renames `working`.
///
/// Asked again first, since storing took its time. From the removal on it only goes forward, the owner's cancel included: a failure after
/// it leaves the new archive listed under its working name. `old` is unlisted before its data goes, so that no failure leaves it listed
/// with part of its data.
async fn exchange(
    backend: &Backend,
    reporter: &Reporter,
    name: &str,
    working: &str,
    old: &Manifest,
) -> Result<Ended, String> {
    let client = backend.engine().await?.client().clone();
    // What `store` listed, which has to be what is listed when `old` goes.
    let Some(kept) = library::read(&client, working).await.map_err(failed)? else {
        return Err(LOST.into());
    };
    let listed = match still_listed(backend, &client, name, working, &kept, old).await {
        Ok(listed) => listed,
        Err(error) => {
            // The old archive was not touched. What this upload stored goes, unless it is not that any more.
            if error != LOST {
                withdraw(backend, working).await;
            }
            return Err(error);
        }
    };
    if listed {
        library::delete_manifest(&client, name)
            .await
            .map_err(failed)?;
        library::remove_data(&client, name, Some(old.kind))
            .await
            .map_err(failed)?;
    }
    rename::rename(backend, reporter, &Arc::new(Cancel::new()), working, name).await
}

/// Removes the archive `working` that a replacement stored, as far as it can be reached.
async fn withdraw(backend: &Backend, working: &str) {
    if let Ok(engine) = backend.engine().await {
        let _ = library::delete(engine.client(), working).await;
    }
    backend.forget_archive(working);
}

/// Whether `old` is still the archive listed under `name`, `false` when nothing is any more; an error when another one is, when a rename
/// names `name` or the working archive, or when the working archive is not the `kept` one any more.
async fn still_listed(
    backend: &Backend,
    client: &RcClient,
    name: &str,
    working: &str,
    kept: &Manifest,
    old: &Manifest,
) -> Result<bool, String> {
    backend
        .ensure_not_recovering(&[name, working])
        .await
        .map_err(|error| {
            if error == PENDING_RECOVERY {
                CHANGED.into()
            } else {
                error
            }
        })?;
    match library::read(client, working).await.map_err(failed)? {
        Some(now) if now.same_archive(kept) => {}
        _ => return Err(LOST.into()),
    }
    match library::read(client, name).await.map_err(failed)? {
        Some(now) if now.same_archive(old) => Ok(true),
        None if !library::has_manifest(client, name).await.map_err(failed)? => Ok(false),
        _ => Err(CHANGED.into()),
    }
}

/// What the temporary zip of an upload is called inside its work folder.
const ZIPPED: &str = "folder.zip";

/// Zips `folder` into a file of a new work folder, removed when that is dropped; `None` when cancelled.
async fn zip_to_temp(
    backend: &Backend,
    reporter: &Reporter,
    cancel: &Arc<Cancel>,
    folder: &Path,
) -> Result<Option<tempfile::TempDir>, String> {
    let total = blocking_size(folder).await?;
    if (backend.free_space)(&std::env::temp_dir()).map_err(|error| error.to_string())? < total {
        return Err(zipping::NO_ROOM.into());
    }
    reporter.progress(Step::Zipping, 0, total, None);
    let work = backend
        .work_folder("zip-")
        .map_err(|error| error.to_string())?;
    let file = File::create(work.path().join(ZIPPED)).map_err(|error| error.to_string())?;
    let (folder, reporter, cancel_flag) = (folder.to_path_buf(), reporter.clone(), cancel.clone());
    let zipped = tokio::task::spawn_blocking(move || {
        let mut done = 0;
        zipping::zip_folder(
            &folder,
            file,
            &|| cancel_flag.is_cancelled(),
            &mut |bytes| {
                done += bytes;
                reporter.progress_throttled(Step::Zipping, done, total);
            },
        )
    })
    .await
    .map_err(|error| error.to_string())?;
    match zipped {
        Ok(()) => Ok(Some(work)),
        Err(Stop::Cancelled) => Ok(None),
        Err(Stop::Failed(message)) => Err(message),
    }
}
