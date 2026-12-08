//! Converting an archive between a zip and a folder: download, transform on this Mac, upload, verify, then swap.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::json;

use crate::backend::{Backend, failed};
use crate::digest;
use crate::library::{self, Kind, Manifest};
use crate::localfs;
use crate::names;
use crate::rename::PENDING_RECOVERY;
use crate::store::{self, NAME_EXISTS, store};
use crate::transfers::{Cancel, Ended, Reporter, Step, TransferKind, run_job};
use crate::vault::VAULT;
use crate::zipping::{self, Stop};

/// The error a conversion is refused with when the Mac lacks the room it needs.
pub const NO_SPACE: &str = "no space";

/// Whether the archive `name` of kind `kind` converts to a zip; a zip converts to a folder.
fn becomes_zip(name: &str, kind: Kind) -> bool {
    kind == Kind::Folder || !name.ends_with(".zip")
}

/// The name `name` converts to: a zip archive loses `.zip`, anything else gains it (a dot in the name becomes a hyphen).
pub fn target_name(name: &str, kind: Kind) -> String {
    if !becomes_zip(name, kind) {
        name.trim_end_matches(".zip").to_string()
    } else {
        format!("{}.zip", name.replace('.', "-"))
    }
}

impl Backend {
    /// Uses `probe` to ask how much disk is free instead of the real one, which is how tests run out of room.
    pub fn with_free_space(
        mut self,
        probe: impl Fn(&Path) -> std::io::Result<u64> + Send + Sync + 'static,
    ) -> Self {
        self.free_space = Arc::new(probe);
        self
    }

    /// Checks a conversion and queues it, returning the transfer id.
    pub async fn start_convert(&self, name: String) -> Result<String, String> {
        self.ensure_not_updating()?;
        self.ensure_words_fit().await?;
        if !names::is_valid(&name) {
            return Err("invalid name".into());
        }
        let client = self.engine().await?.client().clone();
        let manifest = library::read(&client, &name)
            .await
            .map_err(failed)?
            .ok_or("this archive is not in the library")?;
        let target = target_name(&name, manifest.kind);
        if !names::is_valid(&target) {
            return Err("invalid name".into());
        }
        // The archive is downloaded and its transformed copy made next to it: a zip unpacks to its
        // uncompressed size, anything else zips to about its own.
        let transformed = if becomes_zip(&name, manifest.kind) {
            manifest.size
        } else {
            self.zip(&client, &name).await?.index.total_size()
        };
        let free = (self.free_space)(&std::env::temp_dir()).map_err(|error| error.to_string())?;
        if free < manifest.size.saturating_add(transformed) {
            return Err(NO_SPACE.into());
        }
        self.ensure_not_recovering(&[&name, &target]).await?;
        if self.name_taken(&target).await? {
            return Err(NAME_EXISTS.into());
        }
        if !self.queue.claim_all(&[&name, &target]) {
            return Err(NAME_EXISTS.into());
        }
        self.enqueue(
            TransferKind::Convert,
            name.clone(),
            crate::transfers::Task::Convert {
                name: name.clone(),
                target: target.clone(),
            },
        )
        .inspect_err(|_| self.queue.unclaim(&[&name, &target]))
    }
}

/// Converts `name` into `target`; a failure or cancel removes what was uploaded and leaves `name` listed and intact, and `name` is kept when it changed meanwhile.
pub async fn convert(
    backend: &Backend,
    reporter: &Reporter,
    cancel: &Arc<Cancel>,
    name: &str,
    target: &str,
) -> Result<Ended, String> {
    let client = backend.engine().await?.client().clone();
    let manifest = library::read(&client, name)
        .await
        .map_err(failed)?
        .ok_or("this archive is not in the library")?;
    // Another Mac may have taken the name since it was queued; nothing has been written yet.
    if library::exists(&client, target).await.map_err(failed)? {
        return Err(NAME_EXISTS.into());
    }
    if !prepare(backend, reporter, cancel, name, target, &manifest).await? {
        return Ok(Ended::Cancelled);
    }
    // Nothing after this heeds a cancel, so one no longer says it is stopping.
    reporter.unstoppable();
    // The new archive is complete and listed; only now does the original go, and only if it is still what was converted.
    let unremoved = |error: String| {
        format!("{target} was made, but the original could not be removed: {error}")
    };
    let Some(now) = library::read(&client, name)
        .await
        .map_err(|error| unremoved(failed(error)))?
    else {
        return Ok(Ended::Done(None));
    };
    if !now.same_archive(&manifest) {
        return Ok(Ended::DoneWith(format!(
            "{target} was made and verified, but {name} was changed by another Mac meanwhile, so both were kept."
        )));
    }
    match backend.ensure_not_recovering(&[name]).await {
        Ok(()) => {}
        Err(error) if error == PENDING_RECOVERY => {
            return Ok(Ended::DoneWith(format!(
                "{target} was made and verified, but another Mac is renaming {name}, so both were kept."
            )));
        }
        Err(error) => return Err(unremoved(error)),
    }
    backend.forget_archive(name);
    backend.forget_archive(target);
    library::delete(&client, name)
        .await
        .map_err(|error| unremoved(failed(error)))?;
    Ok(Ended::Done(None))
}

/// Everything up to and including the new manifest; `Ok(false)` means cancelled.
async fn prepare(
    backend: &Backend,
    reporter: &Reporter,
    cancel: &Arc<Cancel>,
    name: &str,
    target: &str,
    manifest: &Manifest,
) -> Result<bool, String> {
    let client = backend.engine().await?.client().clone();
    let work = backend
        .work_folder("convert-")
        .map_err(|error| error.to_string())?;
    let to_zip = becomes_zip(name, manifest.kind);
    let download = work.path().join("download");
    std::fs::create_dir(&download).map_err(|error| error.to_string())?;
    let downloaded = match manifest.kind {
        Kind::Folder => download.clone(),
        Kind::File => download.join(name),
    };
    let target_kind = if to_zip { Kind::File } else { Kind::Folder };
    let mut plan = vec![
        (Step::Downloading, 1),
        (Step::Verifying, 1),
        (
            if to_zip {
                Step::Zipping
            } else {
                Step::Unpacking
            },
            1,
        ),
    ];
    plan.extend(store::passes(target_kind));
    reporter.plan(&plan, manifest.size);
    reporter.progress(Step::Downloading, 0, manifest.size, None);

    let local: PathBuf = if to_zip {
        let fetched = if manifest.kind == Kind::Folder {
            run_job(
                &client,
                cancel,
                reporter,
                Step::Downloading,
                "sync/copy",
                json!({ "srcFs": format!("{VAULT}:{name}"), "dstFs": localfs::with_links(&download) }),
            )
            .await?
        } else {
            run_job(&client, cancel, reporter, Step::Downloading, "operations/copyfile",
                json!({ "srcFs": format!("{VAULT}:"), "srcRemote": name, "dstFs": &download, "dstRemote": name })).await?
        };
        if !fetched || !is_whole(reporter, cancel, &downloaded, manifest).await? {
            return Ok(false);
        }
        let zip = work.path().join(target);
        if !run_blocking(reporter, cancel, Step::Zipping, manifest.size, {
            let (source, zip) = (download.clone(), zip.clone());
            move |cancelled, on_bytes| {
                let file = File::create(&zip).map_err(Stop::from)?;
                zipping::zip_folder(&source, file, cancelled, on_bytes)
            }
        })
        .await?
        {
            return Ok(false);
        }
        zip
    } else {
        let fetched = run_job(&client, cancel, reporter, Step::Downloading, "operations/copyfile",
            json!({ "srcFs": format!("{VAULT}:"), "srcRemote": name, "dstFs": &download, "dstRemote": name })).await?;
        if !fetched || !is_whole(reporter, cancel, &downloaded, manifest).await? {
            return Ok(false);
        }
        let unpacked = work.path().join("unpacked");
        std::fs::create_dir(&unpacked).map_err(|error| error.to_string())?;
        let room = (backend.free_space)(&unpacked).map_err(|error| error.to_string())?;
        if !run_unzip(reporter, cancel, downloaded, unpacked.clone(), room).await? {
            return Ok(false);
        }
        unpacked
    };

    store(backend, reporter, cancel, &local, target, target_kind).await
}

/// Compares what was downloaded with what the manifest records, and fails when it differs; `Ok(false)` means cancelled.
async fn is_whole(
    reporter: &Reporter,
    cancel: &Arc<Cancel>,
    downloaded: &Path,
    manifest: &Manifest,
) -> Result<bool, String> {
    reporter.progress(Step::Verifying, 0, manifest.size, None);
    let (hashing, size) = (reporter.clone(), manifest.size);
    let compared = digest::matches(downloaded, manifest, true, cancel, move |done| {
        hashing.progress_throttled(Step::Verifying, done, size);
    })
    .await?;
    match compared {
        Some(true) => Ok(true),
        Some(false) => Err(digest::DIFFERS.into()),
        None => Ok(false),
    }
}

/// Runs a blocking zip or unzip step over `total` bytes with progress; `Ok(false)` means cancelled.
async fn run_blocking(
    reporter: &Reporter,
    cancel: &Arc<Cancel>,
    step: Step,
    total: u64,
    work: impl FnOnce(&dyn Fn() -> bool, &mut dyn FnMut(u64)) -> Result<(), Stop> + Send + 'static,
) -> Result<bool, String> {
    let (reporter, cancel) = (reporter.clone(), cancel.clone());
    let done = tokio::task::spawn_blocking(move || {
        let mut moved = 0;
        work(&|| cancel.is_cancelled(), &mut |bytes| {
            moved += bytes;
            reporter.progress_throttled(step, moved, total);
        })
    })
    .await
    .map_err(|error| error.to_string())?;
    match done {
        Ok(()) => Ok(true),
        Err(Stop::Cancelled) => Ok(false),
        Err(Stop::Failed(message)) => Err(message),
    }
}

/// Unpacks the zip `archive` into `target`, where `room` bytes are free, with progress; `Ok(false)` means cancelled.
async fn run_unzip(
    reporter: &Reporter,
    cancel: &Arc<Cancel>,
    archive: PathBuf,
    target: PathBuf,
    room: u64,
) -> Result<bool, String> {
    let (reporter, cancel) = (reporter.clone(), cancel.clone());
    let done = tokio::task::spawn_blocking(move || {
        zipping::unzip(
            &archive,
            &target,
            room,
            &|| cancel.is_cancelled(),
            &mut |done, total| {
                reporter.progress_throttled(Step::Unpacking, done, total);
            },
        )
    })
    .await
    .map_err(|error| error.to_string())?;
    match done {
        Ok(()) => Ok(true),
        Err(Stop::Cancelled) => Ok(false),
        Err(Stop::Failed(message)) => Err(message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zip_loses_its_extension_and_everything_else_gains_one() {
        assert_eq!(target_name("poze-2019.zip", Kind::File), "poze-2019");
        assert_eq!(target_name("poze-2019", Kind::Folder), "poze-2019.zip");
        assert_eq!(target_name("raport", Kind::File), "raport.zip");
        assert_eq!(target_name("raport.pdf", Kind::File), "raport-pdf.zip");
        for name in ["poze-2019", "poze-2019.zip", "raport-pdf.zip"] {
            assert!(names::is_valid(name));
        }
    }
}
