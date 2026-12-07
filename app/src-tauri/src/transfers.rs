//! The serial transfer queue: what is queued, how each transfer reports its progress, and how it is cancelled.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::backend::Backend;
use crate::engine::RcClient;
use crate::engine::jobs::{JobOutcome, Progress};

/// The error a transfer start rejects with while an update is being installed.
pub const UPDATING: &str = "updating";

/// What holds the lock that stops transfers from starting, so only the holder releases it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lock {
    /// Nothing holds it.
    #[default]
    Free,
    /// An update is being installed, from `begin_update` to `end_update`.
    Update,
    /// A save or a log out is changing the connection.
    Connection,
}

/// The event every transfer's progress is emitted on.
pub const TRANSFER_EVENT: &str = "transfer://progress";

/// The event emitted when the finished transfers are cleared from the list.
pub const TRANSFER_CLEARED_EVENT: &str = "transfer://cleared";

/// The shortest time between two progress events of the same local operation (zipping, unpacking).
const EMIT_EVERY: Duration = Duration::from_millis(200);

/// Receives every progress event; the app forwards them to the window.
pub type Emitter = Arc<dyn Fn(TransferProgress) + Send + Sync>;

/// What a transfer does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TransferKind {
    /// Archive a local file or folder.
    Upload,
    /// Fetch an archive to a local folder.
    Download,
    /// Unpack a downloaded zip.
    Unzip,
    /// Move an archive to a new name.
    Rename,
    /// Turn an archive into a zip or a folder.
    Convert,
}

/// The step a transfer is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Step {
    /// Waiting for the transfers before it.
    Queued,
    /// Moving an archive's objects to its new name, on the storage.
    Moving,
    /// Zipping a folder into a temporary file.
    Zipping,
    /// Sending to the bucket.
    Uploading,
    /// Comparing the stored copy with the original.
    Verifying,
    /// Fetching from the bucket.
    Downloading,
    /// Unpacking a zip.
    Unpacking,
    /// Finished successfully.
    Done,
    /// Ended with an error.
    Failed,
    /// Stopped on request.
    Cancelled,
}

impl Step {
    /// Whether the transfer has ended, however it did.
    pub fn is_finished(self) -> bool {
        matches!(self, Step::Done | Step::Failed | Step::Cancelled)
    }
}

/// Progress of one transfer, in the shape the frontend reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferProgress {
    /// The transfer's id.
    pub id: String,
    /// What it does.
    pub kind: TransferKind,
    /// The archive or file it concerns.
    pub name: String,
    /// The step it is in.
    pub step: Step,
    /// Bytes done in this step.
    pub bytes: u64,
    /// Bytes expected in this step.
    pub total_bytes: u64,
    /// Seconds left, when known.
    pub eta_seconds: Option<u64>,
    /// What went wrong, set when the step is `Failed`.
    pub error: Option<String>,
    /// Where a download or unpack put its result, set when it is done.
    pub saved_to: Option<String>,
    /// Which progress of this launch it is, rising with every one; stamped by the `TransferList`.
    pub seq: u64,
    /// When it ended, in seconds since the Unix epoch; stamped by the `TransferList`.
    pub finished_at: Option<u64>,
}

/// Emits the progress of one transfer and remembers its last byte counters for the closing event.
#[derive(Clone)]
pub struct Reporter {
    id: String,
    kind: TransferKind,
    name: String,
    emit: Emitter,
    last: Arc<Mutex<(u64, u64)>>,
    emitted_at: Arc<Mutex<Option<Instant>>>,
    started: Instant,
}

impl Reporter {
    /// A reporter for the transfer `id` of `kind` about `name`.
    fn new(id: String, kind: TransferKind, name: String, emit: Emitter) -> Self {
        Self {
            id,
            kind,
            name,
            emit,
            last: Arc::new(Mutex::new((0, 0))),
            emitted_at: Arc::new(Mutex::new(None)),
            started: Instant::now(),
        }
    }

    /// Emits one event for `step` with the given counters.
    pub fn progress(&self, step: Step, bytes: u64, total_bytes: u64, eta_seconds: Option<u64>) {
        *self
            .last
            .lock()
            .expect("counters are never held across a panic") = (bytes, total_bytes);
        self.send(step, bytes, total_bytes, eta_seconds, None, None);
    }

    /// Like `progress`, but skipped when the previous event was sent a moment ago; for tight local loops.
    pub fn progress_throttled(&self, step: Step, bytes: u64, total_bytes: u64) {
        let mut emitted_at = self.emitted_at.lock().expect("never held across a panic");
        if emitted_at.is_some_and(|at| at.elapsed() < EMIT_EVERY) && bytes < total_bytes {
            return;
        }
        *emitted_at = Some(Instant::now());
        drop(emitted_at);
        self.progress(step, bytes, total_bytes, self.eta(bytes, total_bytes));
    }

    /// Estimates the seconds left from the pace since this transfer started.
    fn eta(&self, bytes: u64, total_bytes: u64) -> Option<u64> {
        (bytes > 0).then(|| {
            let pace = self.started.elapsed().as_secs_f64() / bytes as f64;
            (pace * total_bytes.saturating_sub(bytes) as f64).round() as u64
        })
    }

    /// Emits the closing event of a transfer that ended as `step`.
    fn finish(&self, step: Step, error: Option<String>, saved_to: Option<String>) {
        let (bytes, total) = *self
            .last
            .lock()
            .expect("counters are never held across a panic");
        let bytes = if step == Step::Done { total } else { bytes };
        self.send(step, bytes, total, None, error, saved_to);
    }

    /// Builds and emits one event.
    fn send(
        &self,
        step: Step,
        bytes: u64,
        total_bytes: u64,
        eta_seconds: Option<u64>,
        error: Option<String>,
        saved_to: Option<String>,
    ) {
        (self.emit)(TransferProgress {
            id: self.id.clone(),
            kind: self.kind,
            name: self.name.clone(),
            step,
            bytes,
            total_bytes,
            eta_seconds,
            error,
            saved_to,
            seq: 0,
            finished_at: None,
        });
    }
}

/// A flag a running transfer checks, and can wait on, to know it has been cancelled.
#[derive(Default)]
pub struct Cancel {
    flag: AtomicBool,
    notify: Notify,
}

impl Cancel {
    /// A flag that is not set.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Sets the flag and wakes whoever waits on it.
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    /// Whether the flag is set.
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    /// Resolves once the flag is set.
    pub async fn cancelled(&self) {
        loop {
            let woken = self.notify.notified();
            if self.is_cancelled() {
                return;
            }
            woken.await;
        }
    }
}

/// How a transfer that did not fail ended.
pub enum Ended {
    /// It finished; carries where it put its result, if it makes one.
    Done(Option<PathBuf>),
    /// It finished, with something the owner should know; the text goes in the event's error field.
    DoneWith(String),
    /// It was stopped on request.
    Cancelled,
}

/// What a queued transfer will do.
pub enum Task {
    /// Archive a local item.
    Upload(crate::upload::UploadJob),
    /// Fetch the archive `name` into the folder `destination`.
    Download { name: String, destination: PathBuf },
    /// Unpack the zip at `path`.
    Unzip { path: PathBuf },
    /// Move the archive `name` to `new_name` on the storage.
    Rename { name: String, new_name: String },
    /// Turn the archive `name` into the archive `target`: a zip into a folder, or anything else into a zip.
    Convert { name: String, target: String },
}

/// A transfer on its way to the worker.
struct Queued {
    reporter: Reporter,
    cancel: Arc<Cancel>,
    task: Task,
}

/// Where a registered transfer is in its life.
#[derive(PartialEq, Eq)]
enum Phase {
    Queued,
    Running,
}

/// What the queue knows about a transfer that has not ended yet.
struct Entry {
    cancel: Arc<Cancel>,
    phase: Phase,
    reporter: Reporter,
    /// The archive name an upload holds until it ends.
    claim: Vec<String>,
}

/// The queue: one worker takes transfers one at a time, in the order they were queued.
pub struct Queue {
    sender: Mutex<Option<UnboundedSender<Queued>>>,
    entries: Mutex<HashMap<String, Entry>>,
    /// Archive names that an upload has claimed and not yet released.
    claimed: Mutex<HashSet<String>>,
    next: AtomicU64,
}

impl Queue {
    /// An empty queue whose worker starts with the first transfer.
    pub fn new() -> Self {
        Self {
            sender: Mutex::new(None),
            entries: Mutex::new(HashMap::new()),
            claimed: Mutex::new(HashSet::new()),
            next: AtomicU64::new(1),
        }
    }

    /// Whether a rename is queued or running, which must be left to finish or roll back.
    pub fn has_rename(&self) -> bool {
        self.entries
            .lock()
            .expect("never held across a panic")
            .values()
            .any(|entry| entry.reporter.kind == TransferKind::Rename)
    }

    /// Whether an upload or a conversion was cancelled and has not ended: until it does, what it stored is being removed or may still
    /// be, and cut short it leaves data under a name that nothing lists and nothing can remove.
    pub fn has_cancelled_store(&self) -> bool {
        self.entries
            .lock()
            .expect("never held across a panic")
            .values()
            .any(|entry| {
                matches!(
                    entry.reporter.kind,
                    TransferKind::Upload | TransferKind::Convert
                ) && entry.cancel.is_cancelled()
            })
    }

    /// How many transfers are queued or running.
    pub fn len(&self) -> usize {
        self.entries
            .lock()
            .expect("never held across a panic")
            .len()
    }

    /// Whether no transfer is queued or running.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The ids of every transfer queued or running.
    fn ids(&self) -> Vec<String> {
        self.entries
            .lock()
            .expect("never held across a panic")
            .keys()
            .cloned()
            .collect()
    }

    /// Claims every name in `names` for one transfer; false, claiming nothing, when any is already held.
    pub fn claim_all(&self, names: &[&str]) -> bool {
        let mut claimed = self.claimed.lock().expect("never held across a panic");
        if names.iter().any(|name| claimed.contains(*name)) {
            return false;
        }
        claimed.extend(names.iter().map(|name| name.to_string()));
        true
    }

    /// Whether a transfer of this Mac holds `name`: it is renaming, replacing or uploading it right now.
    pub fn is_claimed(&self, name: &str) -> bool {
        self.claimed
            .lock()
            .expect("never held across a panic")
            .contains(name)
    }

    /// Gives back every claimed name, when the connection they belonged to is gone.
    pub fn clear_claims(&self) {
        self.claimed
            .lock()
            .expect("never held across a panic")
            .clear();
    }

    /// Claims `name` for an upload; false when another transfer already holds it.
    pub fn claim(&self, name: &str) -> bool {
        self.claim_all(&[name])
    }

    /// Gives back names claimed for a transfer that never got queued.
    pub fn unclaim(&self, names: &[&str]) {
        let mut claimed = self.claimed.lock().expect("never held across a panic");
        for name in names {
            claimed.remove(*name);
        }
    }

    /// Gives back the name an ended transfer held.
    fn release(&self, entry: &Entry) {
        let mut claimed = self.claimed.lock().expect("never held across a panic");
        for name in &entry.claim {
            claimed.remove(name);
        }
    }

    /// Cancels a queued transfer on the spot, or tells a running one to stop; ended ones are left alone.
    pub fn cancel(&self, id: &str) {
        let cancelled = {
            let mut entries = self.entries.lock().expect("never held across a panic");
            let Some(entry) = entries.get(id) else {
                return;
            };
            entry.cancel.cancel();
            if entry.phase != Phase::Queued {
                return;
            }
            entries.remove(id)
        };
        // The event may wait for the main thread, which may be asking this queue whether the app can quit.
        if let Some(entry) = cancelled {
            self.release(&entry);
            entry.reporter.finish(Step::Cancelled, None, None);
        }
    }

    /// Marks a transfer as running; false when it was cancelled while it waited.
    fn start(&self, id: &str) -> bool {
        match self
            .entries
            .lock()
            .expect("never held across a panic")
            .get_mut(id)
        {
            Some(entry) => {
                entry.phase = Phase::Running;
                true
            }
            None => false,
        }
    }

    /// Forgets a transfer that has ended.
    fn end(&self, id: &str) {
        let ended = self
            .entries
            .lock()
            .expect("never held across a panic")
            .remove(id);
        if let Some(entry) = ended {
            self.release(&entry);
        }
    }
}

impl Default for Queue {
    /// An empty queue.
    fn default() -> Self {
        Self::new()
    }
}

impl Backend {
    /// Queues `task` as a transfer of `kind` about `name` and returns its id, or `updating` while the update lock is held.
    pub fn enqueue(&self, kind: TransferKind, name: String, task: Task) -> Result<String, String> {
        // Held until the entry is registered, so `begin_update` cannot count the queue in between.
        let lock = self.lock.lock().expect("never held across a panic");
        if *lock != Lock::Free {
            return Err(UPDATING.into());
        }
        let id = format!(
            "transfer-{}",
            self.queue.next.fetch_add(1, Ordering::SeqCst)
        );
        let reporter = Reporter::new(id.clone(), kind, name, self.emit.clone());
        let cancel = Arc::new(Cancel::new());
        self.queue
            .entries
            .lock()
            .expect("never held across a panic")
            .insert(
                id.clone(),
                Entry {
                    cancel: cancel.clone(),
                    phase: Phase::Queued,
                    reporter: reporter.clone(),
                    claim: match &task {
                        Task::Upload(job) => vec![job.name.clone()],
                        Task::Rename { name, new_name } => vec![name.clone(), new_name.clone()],
                        Task::Convert { name, target } => vec![name.clone(), target.clone()],
                        _ => Vec::new(),
                    },
                },
            );
        drop(lock);
        // The event may wait for the main thread, which may be taking the lock for an update.
        reporter.progress(Step::Queued, 0, 0, None);
        let mut sender = self.queue.sender.lock().expect("never held across a panic");
        let sender = sender.get_or_insert_with(|| {
            let (sender, receiver) = unbounded_channel();
            tokio::spawn(work(self.clone(), receiver));
            sender
        });
        let _ = sender.send(Queued {
            reporter,
            cancel,
            task,
        });
        Ok(id)
    }

    /// Tells the owner of a rename that failed and that no transfer of this launch was: one from `name` that could not be ended.
    pub(crate) fn report_failed_rename(&self, name: &str, error: &str) {
        let number = self.queue.next.fetch_add(1, Ordering::SeqCst);
        Reporter::new(
            format!("unsettled-{number}"),
            TransferKind::Rename,
            name.to_string(),
            self.emit.clone(),
        )
        .finish(Step::Failed, Some(error.to_string()), None);
    }

    /// Fails with `updating` while the update lock is held.
    pub fn ensure_not_updating(&self) -> Result<(), String> {
        if *self.lock.lock().expect("never held across a panic") != Lock::Free {
            return Err(UPDATING.into());
        }
        Ok(())
    }

    /// Takes the update lock unless a transfer is queued or running; says whether it was taken.
    pub fn begin_update(&self) -> bool {
        let mut lock = self.lock.lock().expect("never held across a panic");
        match *lock {
            Lock::Connection => false,
            Lock::Update => true,
            Lock::Free if !self.queue.is_empty() => false,
            Lock::Free => {
                *lock = Lock::Update;
                true
            }
        }
    }

    /// Releases the update lock; a lock held by a save or a log out is not an update's to release.
    pub fn end_update(&self) {
        let mut lock = self.lock.lock().expect("never held across a panic");
        if *lock == Lock::Update {
            *lock = Lock::Free;
        }
    }

    /// How many transfers are queued or running.
    pub fn active_transfers(&self) -> usize {
        self.queue.len()
    }

    /// Cancels every queued and running transfer and waits until each has cleaned up and ended, up to `patience`; an upload or a
    /// conversion that was cancelled is waited for up to `cleanup_patience`, and a rename has no limit.
    pub async fn cancel_all(&self, patience: Duration, cleanup_patience: Duration) {
        for id in self.queue.ids() {
            self.queue.cancel(&id);
        }
        let started = Instant::now();
        // A rename that is moving back must be allowed to finish however long it takes: leaving it would split the archive.
        while !self.queue.is_empty()
            && (self.queue.has_rename()
                || started.elapsed() < patience
                || (self.queue.has_cancelled_store() && started.elapsed() < cleanup_patience))
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Cancels the transfer `id`.
    pub fn cancel_transfer(&self, id: &str) {
        self.queue.cancel(id);
    }
}

/// Runs queued transfers one after another, keeping the Mac awake while any is waiting or running.
async fn work(backend: Backend, mut queued: UnboundedReceiver<Queued>) {
    while let Some(Queued {
        reporter,
        cancel,
        task,
    }) = queued.recv().await
    {
        if !backend.queue.start(&reporter.id) {
            // Cancelled while it waited: the transfer before it left the Mac awake for this one.
            if queued.is_empty() {
                backend.awake.release();
            }
            continue;
        }
        backend.awake.hold();
        let result = match task {
            Task::Upload(job) => crate::upload::upload(&backend, &reporter, &cancel, job).await,
            Task::Download { name, destination } => {
                crate::download::download(&backend, &reporter, &cancel, &name, &destination).await
            }
            Task::Unzip { path } => {
                crate::download::unpack(&backend, &reporter, &cancel, &path).await
            }
            Task::Rename { name, new_name } => {
                crate::rename::rename(&backend, &reporter, &cancel, &name, &new_name).await
            }
            Task::Convert { name, target } => {
                crate::convert::convert(&backend, &reporter, &cancel, &name, &target).await
            }
        };
        // The name is given back before the final event, so a follow-up request made on seeing it is not refused.
        backend.queue.end(&reporter.id);
        match result {
            Ok(Ended::Done(saved_to)) => reporter.finish(
                Step::Done,
                None,
                saved_to.map(|path| path.to_string_lossy().into_owned()),
            ),
            Ok(Ended::DoneWith(warning)) => reporter.finish(Step::Done, Some(warning), None),
            Ok(Ended::Cancelled) => reporter.finish(Step::Cancelled, None, None),
            Err(error) => reporter.finish(Step::Failed, Some(error), None),
        }
        if queued.is_empty() {
            backend.awake.release();
        }
    }
}

/// Runs one rc method as a job, reporting its progress as `step`; `Ok(false)` means it was cancelled.
pub async fn run_job(
    client: &RcClient,
    cancel: &Cancel,
    reporter: &Reporter,
    step: Step,
    method: &str,
    params: Value,
) -> Result<bool, String> {
    run_job_with(client, cancel, method, params, |progress| {
        reporter.progress(
            step,
            progress.bytes,
            progress.total_bytes,
            progress.eta_seconds,
        );
    })
    .await
}

/// Runs one rc method as a job, handing each progress snapshot to `on_progress`; `Ok(false)` means cancelled.
pub async fn run_job_with(
    client: &RcClient,
    cancel: &Cancel,
    method: &str,
    params: Value,
    on_progress: impl FnMut(Progress),
) -> Result<bool, String> {
    if cancel.is_cancelled() {
        return Ok(false);
    }
    let job = client
        .start_job(method, params)
        .await
        .map_err(|error| error.to_string())?;
    let outcome = tokio::select! {
        outcome = job.wait(on_progress) => outcome,
        // Stopping makes `wait` end as cancelled, so the select does not need to wait for it twice.
        () = async {
            cancel.cancelled().await;
            let _ = job.stop().await;
            std::future::pending::<()>().await;
        } => unreachable!("the stopper never finishes"),
    };
    match outcome.map_err(|error| error.to_string())? {
        JobOutcome::Done(_) => Ok(true),
        JobOutcome::Cancelled => Ok(false),
        JobOutcome::Failed(message) => Err(message),
    }
}

#[cfg(test)]
mod tests {
    use keyring::Entry;
    use keyring::mock::MockCredential;

    use super::*;
    use crate::awake::Awake;
    use crate::secrets::Secrets;

    /// A backend over a mock Keychain whose rclone is never started.
    fn backend() -> Backend {
        let secrets = Secrets::with_entry(Entry::new_with_credential(Box::new(
            MockCredential::default(),
        )));
        Backend::new(
            std::path::PathBuf::new(),
            secrets,
            Arc::new(|_| {}),
            Awake::none(),
        )
    }

    #[tokio::test]
    async fn the_queue_answers_while_the_event_of_a_cancelled_transfer_is_on_its_way() {
        let answered = Arc::new(Mutex::new(Vec::new()));
        let asked: Arc<std::sync::OnceLock<Backend>> = Arc::new(std::sync::OnceLock::new());
        let emit: Emitter = {
            let (answered, asked) = (answered.clone(), asked.clone());
            Arc::new(move |event: TransferProgress| {
                if event.step != Step::Cancelled {
                    return;
                }
                let backend = asked.get().expect("set before anything is queued").clone();
                let (sender, receiver) = std::sync::mpsc::channel();
                std::thread::spawn(move || sender.send(backend.active_transfers()));
                let answer = receiver.recv_timeout(Duration::from_secs(5)).is_ok();
                answered.lock().unwrap().push(answer);
            })
        };
        let secrets = Secrets::with_entry(Entry::new_with_credential(Box::new(
            MockCredential::default(),
        )));
        let backend = Backend::new(std::path::PathBuf::new(), secrets, emit, Awake::none());
        assert!(asked.set(backend.clone()).is_ok());
        let unzip = |name: &str| {
            let path = format!("/nowhere/{name}").into();
            backend
                .enqueue(TransferKind::Unzip, name.into(), Task::Unzip { path })
                .unwrap()
        };
        // The worker has not run yet: both still wait, and the second is cancelled while it does.
        unzip("a.zip");
        let waiting = unzip("b.zip");

        backend.cancel_transfer(&waiting);

        assert_eq!(*answered.lock().unwrap(), [true]);
    }

    #[tokio::test]
    async fn the_mac_may_sleep_again_after_the_last_waiting_transfer_is_cancelled() {
        let secrets = Secrets::with_entry(Entry::new_with_credential(Box::new(
            MockCredential::default(),
        )));
        let backend = Backend::new(
            std::path::PathBuf::new(),
            secrets,
            Arc::new(|_| {}),
            Awake::with_command("sleep", &["60"]),
        );
        let unzip = |name: &str| {
            let path = format!("/nowhere/{name}").into();
            backend
                .enqueue(TransferKind::Unzip, name.into(), Task::Unzip { path })
                .unwrap()
        };
        unzip("a.zip");
        let waiting = unzip("b.zip");
        backend.cancel_transfer(&waiting);

        let deadline = Instant::now() + Duration::from_secs(10);
        while backend.active_transfers() > 0 {
            assert!(Instant::now() < deadline, "the first transfer never ended");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;

        assert!(!backend.awake.is_holding());
    }

    #[tokio::test]
    async fn the_update_lock_answers_while_the_event_of_a_new_transfer_is_on_its_way() {
        let answered = Arc::new(Mutex::new(Vec::new()));
        let asked: Arc<std::sync::OnceLock<Backend>> = Arc::new(std::sync::OnceLock::new());
        let emit: Emitter = {
            let (answered, asked) = (answered.clone(), asked.clone());
            Arc::new(move |event: TransferProgress| {
                if event.step != Step::Queued {
                    return;
                }
                let backend = asked.get().expect("set before anything is queued").clone();
                let (sender, receiver) = std::sync::mpsc::channel();
                std::thread::spawn(move || sender.send(backend.begin_update()));
                let answer = receiver.recv_timeout(Duration::from_secs(5));
                answered.lock().unwrap().push(answer.ok());
            })
        };
        let secrets = Secrets::with_entry(Entry::new_with_credential(Box::new(
            MockCredential::default(),
        )));
        let backend = Backend::new(std::path::PathBuf::new(), secrets, emit, Awake::none());
        assert!(asked.set(backend.clone()).is_ok());

        let path = "/nowhere/a.zip".into();
        backend
            .enqueue(TransferKind::Unzip, "a.zip".into(), Task::Unzip { path })
            .unwrap();

        // Answered at once, and refused: the transfer is already counted.
        assert_eq!(*answered.lock().unwrap(), [Some(false)]);
    }

    #[test]
    fn an_update_lock_is_released_only_by_the_update_that_took_it() {
        let backend = backend();
        assert!(backend.begin_update());
        assert!(backend.begin_update(), "taking it again is harmless");
        backend.end_update();
        assert_eq!(*backend.lock.lock().unwrap(), Lock::Free);
    }

    #[tokio::test]
    async fn while_the_connection_changes_no_update_starts_no_transfer_queues_and_the_lock_is_free_afterwards()
     {
        let backend = backend();
        let (started, running) = tokio::sync::oneshot::channel();
        let (release, released) = tokio::sync::oneshot::channel::<()>();
        let save = tokio::spawn({
            let backend = backend.clone();
            async move {
                backend
                    .when_idle(crate::backend::BUSY, async {
                        started.send(()).unwrap();
                        released.await.unwrap();
                        Ok::<(), String>(())
                    })
                    .await
            }
        });
        running.await.unwrap();

        assert!(!backend.begin_update(), "no update starts meanwhile");
        let unzip = || {
            backend.enqueue(
                TransferKind::Unzip,
                "a.zip".into(),
                Task::Unzip {
                    path: "/nowhere/a.zip".into(),
                },
            )
        };
        assert_eq!(unzip(), Err(UPDATING.to_string()));
        assert_eq!(
            backend
                .when_idle(crate::backend::BUSY, async { Ok::<(), String>(()) })
                .await,
            Err(crate::backend::BUSY.to_string()),
            "nor a second change of the connection"
        );

        release.send(()).unwrap();
        save.await.unwrap().unwrap();
        assert_eq!(*backend.lock.lock().unwrap(), Lock::Free);
        assert!(backend.begin_update(), "the lock is free again");
    }

    #[test]
    fn a_save_or_log_out_holding_the_lock_is_not_released_by_an_update() {
        let backend = backend();
        *backend.lock.lock().unwrap() = Lock::Connection;
        assert!(
            !backend.begin_update(),
            "refused while the connection changes"
        );
        backend.end_update();
        assert_eq!(*backend.lock.lock().unwrap(), Lock::Connection);
        assert_eq!(backend.ensure_not_updating(), Err(UPDATING.to_string()));
    }
}
