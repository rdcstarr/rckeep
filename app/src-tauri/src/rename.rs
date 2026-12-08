//! Renaming an archive: its objects are moved on the storage, then its manifest follows under the new name.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::json;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::backend::{Backend, UNREACHABLE, failed};
use crate::connection::{is_network, quick};
use crate::engine::RcClient;
use crate::library::{self, Kind, MANIFEST_DIR, Manifest};
use crate::names;
use crate::store::NAME_EXISTS;
use crate::transfers::{Cancel, Ended, Reporter, Step, TransferKind, run_job, run_job_with};
use crate::vault::VAULT;

impl Backend {
    /// Checks a rename and queues it, returning the transfer id.
    pub async fn start_rename(&self, name: String, new_name: String) -> Result<String, String> {
        self.ensure_not_updating()?;
        self.ensure_words_fit().await?;
        if !names::is_valid(&name) || !names::is_valid(&new_name) || name == new_name {
            return Err("invalid name".into());
        }
        let client = self.engine().await?.client().clone();
        library::read(&client, &name)
            .await
            .map_err(failed)?
            .ok_or("this archive is not in the library")?;
        self.ensure_not_recovering(&[&name, &new_name]).await?;
        if self.name_taken(&new_name).await? {
            return Err(NAME_EXISTS.into());
        }
        if !self.queue.claim_all(&[&name, &new_name]) {
            return Err(NAME_EXISTS.into());
        }
        self.enqueue(
            TransferKind::Rename,
            name.clone(),
            crate::transfers::Task::Rename {
                name: name.clone(),
                new_name: new_name.clone(),
            },
        )
        .inspect_err(|_| self.queue.unclaim(&[&name, &new_name]))
    }
}

/// The prefix of the vault files that record renames in progress, one file per rename (`<prefix><from>.json`).
///
/// It starts with a dot: no archive name can, so a marker never collides with a manifest, and the list ignores it.
const MARKER_PREFIX: &str = ".pending-rename-";

/// How many times the old manifest's removal is tried before it is left to the next recovery.
const MANIFEST_TRIES: u32 = 3;

/// How often the Mac doing a rename rewrites its marker's heartbeat while it works.
pub const HEARTBEAT_EVERY: Duration = Duration::from_secs(30);

/// How old a heartbeat must be before the Mac that wrote it is taken to have quit or crashed.
///
/// Heartbeats are compared with the local clock, so Macs are assumed to keep time (macOS does, through
/// NTP); five minutes is ten missed beats and far more than any realistic skew.
pub const STALE_AFTER: Duration = Duration::from_secs(300);

/// Which way an interrupted rename is being finished.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// Moving `from` to `to`, as asked.
    Forward,
    /// Rolling back: moving `to` back to `from`.
    Back,
}

/// A rename in progress, as recorded on the storage.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Pending {
    /// The archive's name before the rename.
    pub from: String,
    /// The name it is moving to.
    pub to: String,
    /// Which way it is being finished.
    pub direction: Direction,
    /// The launch of the app that is doing (or did) the rename.
    #[serde(default)]
    pub owner: String,
    /// When that launch last said it was alive, as RFC 3339.
    #[serde(default)]
    pub heartbeat: String,
    /// The manifest of the archive being moved.
    pub archive: Manifest,
    /// What was stored under `from` when the rename began.
    pub stored: Stored,
}

/// How much is stored of an archive: how many objects, and how many bytes they hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Stored {
    /// The objects, links included.
    pub files: u64,
    /// Their bytes, decrypted.
    pub bytes: u64,
}

impl Stored {
    /// What `objects` come to.
    fn of<'a>(objects: impl Iterator<Item = &'a u64>) -> Self {
        objects.fold(Self { files: 0, bytes: 0 }, |sum, size| Self {
            files: sum.files + 1,
            bytes: sum.bytes.saturating_add(*size),
        })
    }
}

impl Pending {
    /// A marker for `from` to `to` held by `owner`, with a heartbeat of now, for the archive whose manifest is `archive` and of which `stored` was there.
    pub fn new(
        from: &str,
        to: &str,
        direction: Direction,
        owner: &str,
        archive: Manifest,
        stored: Stored,
    ) -> Self {
        Self {
            from: from.into(),
            to: to.into(),
            direction,
            owner: owner.into(),
            heartbeat: now(),
            archive,
            stored,
        }
    }

    /// Whether this can be what the app wrote as `file`: two different archive names, the first of which the file carries.
    fn is_sound(&self, file: &str) -> bool {
        names::is_valid(&self.from)
            && names::is_valid(&self.to)
            && self.from != self.to
            && marker_file(&self.from) == file
    }

    /// Whether the rename `mine` is lost to whoever wrote this, found under its file name by a Mac that had its own marker there `recently` or not.
    ///
    /// Nobody takes over a marker that is not stale, so while this Mac's own was there a moment ago, only one that is alive is another
    /// Mac's. An old one is then an old one put back, and has to be written over, or it would be acted on.
    fn took_over(&self, mine: &Self, recently: bool) -> bool {
        self.owner != mine.owner && (!recently || !self.is_stale())
    }

    /// Whether this rename involves `name`.
    pub fn names(&self, name: &str) -> bool {
        self.from == name || self.to == name
    }

    /// Whether the heartbeat is older than `STALE_AFTER` (or missing or unreadable), so its owner is gone.
    pub fn is_stale(&self) -> bool {
        OffsetDateTime::parse(&self.heartbeat, &Rfc3339)
            .map(|beat| OffsetDateTime::now_utc() - beat > STALE_AFTER)
            .unwrap_or(true)
    }
}

/// The current time as RFC 3339.
fn now() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .expect("a UTC time always formats")
}

/// The vault file holding the marker of the rename of `from`.
fn marker_file(from: &str) -> String {
    format!("{MARKER_PREFIX}{from}.json")
}

/// The archive name that the marker file `file` is of, or `None` when it has not the name of one.
fn renamed_by(file: &str) -> Option<&str> {
    file.strip_prefix(MARKER_PREFIX)
        .and_then(|rest| rest.strip_suffix(".json"))
        .filter(|name| names::is_valid(name))
}

/// Reads every pending-rename marker on the storage, whoever owns it; what the app could not have written does not count.
pub async fn list_pending(client: &RcClient) -> Result<Vec<Pending>, String> {
    Ok(markers(client).await?.0)
}

/// Every pending-rename marker on the storage, and the names whose marker is there and could not be read.
async fn markers(client: &RcClient) -> Result<(Vec<Pending>, Vec<String>), String> {
    let listing = client
        .call(
            "operations/list",
            json!({ "fs": format!("{VAULT}:{MANIFEST_DIR}"), "remote": "", "_config": quick() }),
        )
        .await
        .map_err(failed)?;
    let files: Vec<String> = listing["list"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["Name"].as_str())
        .filter(|name| renamed_by(name).is_some())
        .map(str::to_string)
        .collect();
    let (mut markers, mut unreadable) = (Vec::new(), Vec::new());
    for file in files {
        match read_marker(client, &file).await {
            Ok(Some(pending)) if pending.is_sound(&file) => markers.push(pending),
            Ok(_) => {}
            Err(error) if error == UNREACHABLE => return Err(error),
            // A damaged one must not hold up every other archive; the name it is of stays held, as it may be in use.
            Err(_) => unreadable.extend(renamed_by(&file).map(str::to_string)),
        }
    }
    Ok((markers, unreadable))
}

/// Reads one marker file, asking again a few times when it is listed but not readable (a rewrite in flight).
async fn read_marker(client: &RcClient, file: &str) -> Result<Option<Pending>, String> {
    for attempt in 0..3 {
        let bytes = client
            .get_file(&format!("{VAULT}:{MANIFEST_DIR}"), file)
            .await
            .map_err(failed)?;
        if let Some(pending) = bytes.and_then(|bytes| serde_json::from_slice(&bytes).ok()) {
            return Ok(Some(pending));
        }
        if attempt < 2 {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
    Ok(None)
}

/// Whether the Mac slept since a read, or its clock was set back: the wall clock moved on by more than a third of `STALE_AFTER` beyond what the monotonic clock did (which stops while a Mac sleeps), or went backwards. A slow read moves both alike.
fn slept_since(
    wall_then: SystemTime,
    mono_then: Instant,
    wall_now: SystemTime,
    mono_now: Instant,
) -> bool {
    let Ok(wall) = wall_now.duration_since(wall_then) else {
        return true;
    };
    wall.saturating_sub(mono_now.saturating_duration_since(mono_then)) > STALE_AFTER / 3
}

/// How long a read may take before the heartbeat it found is no longer taken as fresh.
const SLOW_READ: Duration = Duration::from_secs(5);

/// Whether a read that went on for long found a heartbeat that is stale by now: older than `STALE_AFTER` by the wall clock, and more than `SLOW_READ` (a third of `STALE_AFTER` for a re-read) passed on either clock since the read began.
///
/// An owner that woke up finds its own marker as stale as that, and renews it after a quick read; a slow one may have been overtaken.
fn read_went_stale(
    heartbeat: &str,
    wall_then: SystemTime,
    mono_then: Instant,
    wall_now: SystemTime,
    mono_now: Instant,
    rereading: bool,
) -> bool {
    let old = !OffsetDateTime::parse(heartbeat, &Rfc3339)
        .is_ok_and(|beat| OffsetDateTime::from(wall_now) - beat <= STALE_AFTER);
    // The read that follows a give-up has just found the marker still its own, so it may take longer, or an owner whose reads all take
    // more than `SLOW_READ` could never renew a stale marker.
    let allowed = if rereading {
        STALE_AFTER / 3
    } else {
        SLOW_READ
    };
    let slow = wall_now.duration_since(wall_then).unwrap_or_default() > allowed
        || mono_now.saturating_duration_since(mono_then) > allowed;
    old && slow
}

/// The two clocks as they are.
fn clocks() -> (SystemTime, Instant) {
    (SystemTime::now(), Instant::now())
}

/// How a rename that is running keeps its marker alive.
#[derive(Clone, Copy, Debug)]
pub struct Rhythm {
    /// How often it rewrites the heartbeat.
    pub every: Duration,
    /// For how long after it last saw its own marker it knows that nobody can have taken it for stale.
    pub recent_for: Duration,
}

impl Default for Rhythm {
    /// What an app does that is not a test's.
    fn default() -> Self {
        Self {
            every: HEARTBEAT_EVERY,
            recent_for: STALE_AFTER / 3,
        }
    }
}

/// Whether no more than `limit` passed since `then`, on both clocks.
fn recent((wall, mono): (SystemTime, Instant), limit: Duration) -> bool {
    SystemTime::now()
        .duration_since(wall)
        .is_ok_and(|passed| passed < limit)
        && mono.elapsed() < limit
}

/// The rename in progress that this Mac holds: its marker on the storage and the beat that keeps it alive.
///
/// It writes only its own marker and clears it only while it is still its own (same names and owner),
/// so renames of different archives, here or on another Mac, never touch each other's markers.
struct Held {
    client: RcClient,
    state: Arc<std::sync::Mutex<Pending>>,
    /// Held across every read-then-write of the marker, so the beat and a change of direction never interleave.
    io: Arc<tokio::sync::Mutex<()>>,
    /// The clocks before the marker was last written, or last read and found to be this Mac's.
    seen: Arc<std::sync::Mutex<(SystemTime, Instant)>>,
    rhythm: Rhythm,
    beat: tokio::task::JoinHandle<()>,
}

/// How far the clocks are taken to have moved at one check of the beat, on top of the real time.
#[cfg(test)]
#[derive(Clone, Copy, Default)]
struct Shift {
    /// Both clocks alike: a read that was slow.
    both: Duration,
    /// The wall clock only: a Mac that slept.
    slept: Duration,
    /// The wall clock back: a clock that was set earlier.
    back: Duration,
}

/// Lets a test stop the beat between its read and its write, once, and move its clocks.
#[cfg(test)]
struct Pause {
    reached: tokio::sync::Notify,
    resume: tokio::sync::Notify,
    used: std::sync::atomic::AtomicBool,
    /// How many times the beat has read the marker.
    reads: std::sync::atomic::AtomicUsize,
    /// What the next checks see of the clocks, one entry for each; later ones see the real time.
    shifts: std::sync::Mutex<std::collections::VecDeque<Shift>>,
}

#[cfg(test)]
impl Pause {
    /// A pause that has not been used and moves no clock.
    fn new() -> Arc<Self> {
        Arc::new(Self {
            reached: tokio::sync::Notify::new(),
            resume: tokio::sync::Notify::new(),
            used: std::sync::atomic::AtomicBool::new(false),
            reads: std::sync::atomic::AtomicUsize::new(0),
            shifts: std::sync::Mutex::default(),
        })
    }

    /// Makes the next `times` checks see the clocks moved by `shift`.
    fn shift(&self, shift: Shift, times: usize) {
        self.shifts
            .lock()
            .expect("never held across a panic")
            .extend(std::iter::repeat_n(shift, times));
    }

    /// The clocks as the next check sees them.
    fn clocks(&self) -> (SystemTime, Instant) {
        let shift = self
            .shifts
            .lock()
            .expect("never held across a panic")
            .pop_front()
            .unwrap_or_default();
        (
            SystemTime::now() + shift.both + shift.slept - shift.back,
            Instant::now() + shift.both,
        )
    }
}

impl Held {
    /// Writes `pending` as a marker and starts rewriting its heartbeat in `rhythm`; `stop` is set when another Mac takes the rename over.
    async fn start(
        client: &RcClient,
        pending: Pending,
        rhythm: Rhythm,
        stop: &Arc<Cancel>,
    ) -> Result<Self, String> {
        Self::start_inner(
            client,
            pending,
            rhythm,
            stop,
            #[cfg(test)]
            None,
        )
        .await
    }

    /// `start`, with a pause the test can use to hold the beat half way through.
    async fn start_inner(
        client: &RcClient,
        pending: Pending,
        rhythm: Rhythm,
        stop: &Arc<Cancel>,
        #[cfg(test)] pause: Option<Arc<Pause>>,
    ) -> Result<Self, String> {
        let seen = Arc::new(std::sync::Mutex::new(clocks()));
        write_marker(client, &pending).await?;
        let state = Arc::new(std::sync::Mutex::new(pending));
        let io = Arc::new(tokio::sync::Mutex::new(()));
        let beat = tokio::spawn({
            let (client, state, io) = (client.clone(), state.clone(), io.clone());
            let (stop, seen) = (stop.clone(), seen.clone());
            async move {
                // Set when a beat gave up because the Mac slept: the next read follows at once, but only one in a row.
                let mut at_once = false;
                loop {
                    if !at_once {
                        tokio::time::sleep(rhythm.every).await;
                    }
                    let rereading = std::mem::take(&mut at_once);
                    let _io = io.lock().await;
                    let mine = state.lock().expect("never held across a panic").clone();
                    let (wall_then, mono_then) = clocks();
                    // Only while the marker is still ours: another Mac that took it over, or a clear, must stick. The
                    // direction is not compared — under this lock a different one can only be our own failed write,
                    // which this beat must repair rather than give up on.
                    let on_storage = read_marker(&client, &marker_file(&mine.from)).await;
                    #[cfg(test)]
                    if let Some(pause) = &pause {
                        pause
                            .reads
                            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                    let last = *seen.lock().expect("never held across a panic");
                    let recently = recent(last, rhythm.recent_for);
                    let stored = match on_storage {
                        // The move stops here: two Macs moving one archive, perhaps in opposite directions, would take it apart.
                        Ok(Some(stored)) if stored.took_over(&mine, recently) => {
                            stop.cancel();
                            continue;
                        }
                        // Ours, or an old one put back, which would invite a takeover of a live rename.
                        Ok(Some(stored)) => stored,
                        // Somebody removed it, as whoever took a rename over does when it is done; nobody could have, if it was here just now.
                        Ok(None) if !recently => {
                            stop.cancel();
                            continue;
                        }
                        Ok(None) => mine.clone(),
                        Err(_) => continue,
                    };
                    #[cfg(test)]
                    if let Some(pause) = &pause
                        && !pause.used.swap(true, std::sync::atomic::Ordering::SeqCst)
                    {
                        pause.reached.notify_one();
                        pause.resume.notified().await;
                    }
                    #[cfg(test)]
                    let (wall_now, mono_now) =
                        pause.as_ref().map_or_else(clocks, |pause| pause.clocks());
                    #[cfg(not(test))]
                    let (wall_now, mono_now) = clocks();
                    // A Mac that slept may find another one has taken over, so what it read is not written back; it reads again at once.
                    // A slow read moves both clocks alike and is no sleep. A write already in flight can still land after a takeover.
                    if slept_since(wall_then, mono_then, wall_now, mono_now)
                        || read_went_stale(
                            &stored.heartbeat,
                            wall_then,
                            mono_then,
                            wall_now,
                            mono_now,
                            rereading,
                        )
                    {
                        at_once = !rereading;
                        continue;
                    }
                    // Built from the state now, under the lock: a direction changed meanwhile cannot be undone by this write.
                    let current = {
                        let mut pending = state.lock().expect("never held across a panic");
                        pending.heartbeat = now();
                        pending.clone()
                    };
                    if write_marker(&client, &current).await.is_ok() {
                        *seen.lock().expect("never held across a panic") = (wall_now, mono_now);
                    }
                }
            }
        });
        Ok(Self {
            client: client.clone(),
            state,
            io,
            seen,
            rhythm,
            beat,
        })
    }

    /// The marker as it stands.
    fn pending(&self) -> Pending {
        self.state
            .lock()
            .expect("never held across a panic")
            .clone()
    }

    /// Records that the rename is now being rolled back, unless another Mac has taken it over; nothing may move back before that is on the storage.
    async fn turn_back(&self) -> Result<(), String> {
        let _io = self.io.lock().await;
        self.ensure_mine().await?;
        let current = {
            let mut pending = self.state.lock().expect("never held across a panic");
            pending.direction = Direction::Back;
            pending.heartbeat = now();
            pending.clone()
        };
        self.write(&current).await
    }

    /// Fails with `TAKEN_OVER` unless this rename is still this Mac's; asked before anything that cannot be taken back.
    async fn still_mine(&self) -> Result<(), String> {
        let _io = self.io.lock().await;
        self.ensure_mine().await
    }

    /// The work of `still_mine`, for whoever holds the lock: reads the marker, again when the Mac slept meanwhile, and writes it back over an old one put there.
    async fn ensure_mine(&self) -> Result<(), String> {
        self.ensure_mine_by(clocks).await
    }

    /// `ensure_mine` by the clocks given.
    async fn ensure_mine_by(
        &self,
        clocks: impl Fn() -> (SystemTime, Instant),
    ) -> Result<(), String> {
        let mine = self.pending();
        for _ in 0..2 {
            let before = clocks();
            let stored = read_marker(&self.client, &marker_file(&mine.from)).await?;
            let (wall, mono) = clocks();
            // After the read, which may have taken long enough for another Mac to take the rename over and finish it.
            let last = *self.seen.lock().expect("never held across a panic");
            let recently = recent(last, self.rhythm.recent_for);
            if slept_since(before.0, before.1, wall, mono) {
                continue;
            }
            let own = stored
                .as_ref()
                .is_some_and(|stored| stored.owner == mine.owner);
            let lost = match &stored {
                Some(stored) => stored.took_over(&mine, recently),
                None => !recently,
            };
            return match (own, lost) {
                (true, _) => {
                    *self.seen.lock().expect("never held across a panic") = before;
                    Ok(())
                }
                (false, true) => Err(TAKEN_OVER.into()),
                (false, false) => self.write(&mine).await,
            };
        }
        Err(TAKEN_OVER.into())
    }

    /// Writes `pending` as this rename's marker.
    async fn write(&self, pending: &Pending) -> Result<(), String> {
        let before = clocks();
        write_marker(&self.client, pending).await?;
        *self.seen.lock().expect("never held across a panic") = before;
        Ok(())
    }

    /// Removes the marker, but only if it is still the one this Mac wrote.
    async fn clear(&self) -> Result<(), String> {
        self.beat.abort();
        let _io = self.io.lock().await;
        let mine = self.pending();
        let file = marker_file(&mine.from);
        let current = read_marker(&self.client, &file).await?;
        match current {
            Some(current) if current.to == mine.to && current.owner == mine.owner => {
                library::delete_file_in_manifest_dir(&self.client, &file)
                    .await
                    .map_err(failed)
            }
            _ => Ok(()),
        }
    }
}

impl Drop for Held {
    /// Stops the heartbeat; a marker that is not cleared then goes stale and is recovered.
    fn drop(&mut self) {
        self.beat.abort();
    }
}

/// Writes (or rewrites) the marker file of the rename `pending` describes.
async fn write_marker(client: &RcClient, pending: &Pending) -> Result<(), String> {
    let content = serde_json::to_vec(pending).expect("a marker always serialises");
    client
        .upload_file(
            &format!("{VAULT}:{MANIFEST_DIR}"),
            "",
            &marker_file(&pending.from),
            content,
        )
        .await
        .map_err(failed)
}

impl Backend {
    /// Fails with `pending recovery` when an unfinished rename, anybody's, involves one of `names`.
    pub async fn ensure_not_recovering(&self, names: &[&str]) -> Result<(), String> {
        let client = self.engine().await?.client().clone();
        let (markers, unreadable) = markers(&client).await?;
        let held = |name: &str| {
            markers.iter().any(|pending| pending.names(name))
                || unreadable.iter().any(|held| held == name)
        };
        if names.iter().any(|name| held(name)) {
            return Err(PENDING_RECOVERY.into());
        }
        Ok(())
    }

    /// Whether this Mac may take over `pending` now: its owner is gone, or it is this launch's own and no transfer here holds its names.
    ///
    /// A rename and a replacement's exchange both hold the names they move, so neither is taken over while it runs.
    fn may_recover(&self, pending: &Pending) -> bool {
        if pending.owner == *self.owner {
            !self.queue.is_claimed(&pending.from) && !self.queue.is_claimed(&pending.to)
        } else {
            pending.is_stale()
        }
    }

    /// Finishes renames that a quit or a crash interrupted, each in the direction its marker records.
    ///
    /// Runs whenever the archive is listed, once at a time. A marker whose owner is alive (fresh heartbeat, another
    /// Mac or another launch) is left alone: that rename is running right now. Returns what was recovered.
    pub async fn recover_pending(&self) -> Result<Vec<Pending>, String> {
        let _one = self.recovering.lock().await;
        let client = self.engine().await?.client().clone();
        let mut recovered = Vec::new();
        let mut failure = None;
        for pending in list_pending(&client).await? {
            if !self.may_recover(&pending) {
                continue;
            }
            match self.is_unchanged(&client, &pending).await {
                Ok(true) => continue,
                Err(error) if error == UNREACHABLE => return Err(error),
                // What cannot be read is no reason not to look, and none to keep the others waiting.
                Ok(false) | Err(_) => {}
            }
            match self.recover_one(&client, &pending).await {
                Ok(()) => {
                    self.settled(&pending.from);
                    recovered.push(pending);
                }
                Err(error) if error == UNREACHABLE => return Err(error),
                // One that cannot be finished does not keep the others from it, and is told once: its names stay held.
                Err(error) => {
                    if error == unclear(&pending) {
                        self.tell_unsettled(&client, &pending, &error).await;
                    }
                    failure = Some(error);
                }
            }
        }
        failure.map_or(Ok(recovered), Err)
    }

    /// Whether `pending` could not be settled a while ago and neither it nor what is listed under its names changed since: looking at all
    /// that is stored again, at every listing, would come to the same.
    async fn is_unchanged(&self, client: &RcClient, pending: &Pending) -> Result<bool, String> {
        let known = self
            .unsettled
            .lock()
            .expect("never held across a panic")
            .get(&pending.from)
            .cloned();
        let Some(known) = known else {
            return Ok(false);
        };
        Ok(known.at.elapsed() < LOOK_AGAIN && known.seen == Some(Seen::of(client, pending).await?))
    }

    /// Remembers that `pending` could not be settled, and tells the owner the first time, as a rename that failed.
    async fn tell_unsettled(&self, client: &RcClient, pending: &Pending, error: &str) {
        let seen = Seen::of(client, pending).await.ok();
        let known = Unsettled {
            seen,
            at: Instant::now(),
        };
        let before = self
            .unsettled
            .lock()
            .expect("never held across a panic")
            .insert(pending.from.clone(), known);
        if before.is_none() {
            self.report_failed_rename(&pending.from, error);
        }
    }

    /// Forgets that the rename from `name` could not be settled.
    fn settled(&self, name: &str) {
        self.unsettled
            .lock()
            .expect("never held across a panic")
            .remove(name);
    }

    /// Takes over the marker `pending` (so nobody else starts on it) and finishes or undoes that rename, or only removes the marker of one that is over.
    async fn recover_one(&self, client: &RcClient, pending: &Pending) -> Result<(), String> {
        // The one before may have taken hours, and this one may be somebody's by now.
        let file = marker_file(&pending.from);
        if read_marker(client, &file).await?.as_ref() != Some(pending) {
            return Ok(());
        }
        self.forget_archive(&pending.from);
        self.forget_archive(&pending.to);
        let manifest = match standing(client, pending).await? {
            Standing::Live(manifest) => manifest,
            Standing::Over => {
                return library::delete_file_in_manifest_dir(client, &file)
                    .await
                    .map_err(failed);
            }
            Standing::Unclear => return Err(unclear(pending)),
        };
        // Looked at before it is taken over: one that cannot be settled keeps its old owner, and every Mac can try.
        let found = look(client, pending, &manifest).await?;
        // The look took its time: the Mac that began the rename may have undone it or finished it meanwhile.
        if read_marker(client, &file).await?.as_ref() != Some(pending) {
            return Ok(());
        }
        let stop = Arc::new(Cancel::new());
        let held = Held::start(
            client,
            Pending::new(
                &pending.from,
                &pending.to,
                pending.direction,
                &self.owner,
                manifest.clone(),
                pending.stored,
            ),
            self.rhythm,
            &stop,
        )
        .await?;
        settle(&held, &manifest, &found, Equal::BySizeAndTime, &stop).await?;
        self.forget_archive(&pending.from);
        self.forget_archive(&pending.to);
        held.clear().await
    }
}

/// How long a rename that could not be settled is left alone while nothing about it changes.
const LOOK_AGAIN: Duration = Duration::from_secs(600);

/// A rename that could not be settled, as it was found, and when.
#[derive(Clone)]
pub(crate) struct Unsettled {
    /// Nothing when it could not be read, which never counts as unchanged.
    seen: Option<Seen>,
    at: Instant,
}

/// What a rename is judged by that takes no look at what is stored: its marker and what is listed under its names.
#[derive(Clone, PartialEq, Eq)]
struct Seen {
    /// Its marker, whoever holds it and whenever that launch was last alive.
    pending: Pending,
    from: Option<Manifest>,
    to: Option<Manifest>,
}

impl Seen {
    /// What is there now for `pending`.
    async fn of(client: &RcClient, pending: &Pending) -> Result<Self, String> {
        Ok(Self {
            pending: Pending {
                owner: String::new(),
                heartbeat: String::new(),
                ..pending.clone()
            },
            from: library::read(client, &pending.from).await.map_err(failed)?,
            to: library::read(client, &pending.to).await.map_err(failed)?,
        })
    }
}

/// What is to be made of the marker of a rename that nobody is running.
enum Standing {
    /// The archive with this manifest is being renamed: it is listed under its old name, and under the new one nothing is, or that same archive.
    Live(Manifest),
    /// The rename ended, or was never of the archives that have its names now, and nothing of it is left behind.
    Over,
    /// It cannot be told: nothing is touched and the marker stays, because what it names may be all that is known of an archive.
    Unclear,
}

/// The error of a rename that cannot be settled.
fn unclear(pending: &Pending) -> String {
    format!(
        "the rename of {} to {} was cut short and what is stored does not say how to end it; nothing was touched",
        pending.from, pending.to
    )
}

/// Looks at what is listed and, where that is not what a running rename shows, at what is stored, to say how the rename `pending` stands.
///
/// The storage can put an old marker or manifest back and can hide one for a moment, so a marker is given up only when no object
/// is under a name that does not list it.
async fn standing(client: &RcClient, pending: &Pending) -> Result<Standing, String> {
    let (from, to) = (pending.from.as_str(), pending.to.as_str());
    let of = library::read(client, from).await.map_err(failed)?;
    let there = library::read(client, to).await.map_err(failed)?;
    let listed = there.is_some() || library::has_manifest(client, to).await.map_err(failed)?;
    let moves = |manifest: &Manifest| pending.archive.same_archive(manifest);
    if let Some(manifest) = &of
        && moves(manifest)
        && (!listed
            || there
                .as_ref()
                .is_some_and(|there| there.same_archive(manifest)))
    {
        return Ok(Standing::Live(manifest.clone()));
    }
    let left_behind = match (&of, listed) {
        (_, false) => !anything(client, to).await?.is_empty(),
        (None, true) => !anything(client, from).await?.is_empty(),
        // Listed under both names, as two archives: the old one is whole unless the marker says that more was there.
        (Some(manifest), true) if moves(manifest) => {
            Stored::of(objects(client, from, manifest.kind).await?.values()) != pending.stored
        }
        (Some(_), true) => false,
    };
    Ok(if left_behind {
        Standing::Unclear
    } else {
        Standing::Over
    })
}

/// The objects of an archive under one of the names of a rename, with their sizes: of a file archive itself, of a folder those in it.
type Objects = BTreeMap<String, u64>;

/// The objects of kind `kind` stored under `name`.
async fn objects(client: &RcClient, name: &str, kind: Kind) -> Result<Objects, String> {
    library::objects(client, name, kind).await.map_err(failed)
}

/// Whatever is stored under `name`, of either kind.
async fn anything(client: &RcClient, name: &str) -> Result<Objects, String> {
    let file = objects(client, name, Kind::File).await?;
    if !file.is_empty() {
        return Ok(file);
    }
    objects(client, name, Kind::Folder).await
}

/// Whether what is under the two names can be the one archive that a rename of it left there, some of it moved and some not: no more of it
/// than its marker says was stored.
fn belong_together(under_from: &Objects, under_to: &Objects, pending: &Pending) -> bool {
    let agree = under_from
        .iter()
        .all(|(path, size)| under_to.get(path).is_none_or(|other| other == size));
    let all: Objects = under_from
        .iter()
        .chain(under_to)
        .map(|(path, size)| (path.clone(), *size))
        .collect();
    let found = Stored::of(all.values());
    agree && found.files <= pending.stored.files && found.bytes <= pending.stored.bytes
}

/// How much of the beginning and of the end of two objects is compared to tell whether one is a copy of the other.
const SAMPLE: u64 = 64 * 1024;

/// Whether the file archive stored under `to` is a copy of the one under `from`, judged by the size and by how both begin and end.
async fn alike(client: &RcClient, from: &str, to: &str, size: u64) -> Result<bool, String> {
    let vault = format!("{VAULT}:");
    let Some(last) = size.checked_sub(1) else {
        return Ok(true);
    };
    for start in [0, size.saturating_sub(SAMPLE)] {
        let end = last.min(start + SAMPLE - 1);
        let (one, other) = tokio::join!(
            client.get_range(&vault, from, start, end),
            client.get_range(&vault, to, start, end)
        );
        match (one, other) {
            (Ok(one), Ok(other)) if one == other => {}
            (Err(error), _) | (_, Err(error)) if is_network(error.message()) => {
                return Err(failed(error));
            }
            _ => return Ok(false),
        }
    }
    Ok(true)
}

/// What is stored under the two names of a rename, once it was found to be what that rename leaves there.
struct Found {
    under_from: Objects,
    under_to: Objects,
    /// Whether a file archive is under both names.
    copied: bool,
}

/// Looks at what is stored under the names of the rename `pending` of the archive with the manifest `manifest`; what such a rename does not
/// leave behind is an error.
async fn look(client: &RcClient, pending: &Pending, manifest: &Manifest) -> Result<Found, String> {
    let (from, to, kind) = (pending.from.as_str(), pending.to.as_str(), manifest.kind);
    let listed = library::has_manifest(client, to).await.map_err(failed)?;
    let under_from = objects(client, from, kind).await?;
    let under_to = objects(client, to, kind).await?;
    let fits = belong_together(&under_from, &under_to, pending);
    // A folder that held no files has nothing under either name, whatever was done to it.
    let empty = kind == Kind::Folder && pending.stored.files == 0;
    if !fits || (under_from.is_empty() && under_to.is_empty() && !empty) {
        return Err(unclear(pending));
    }
    let copied = kind == Kind::File && !under_from.is_empty() && !under_to.is_empty();
    if copied && !alike(client, from, to, under_from.values().sum()).await? {
        return Err(unclear(pending));
    }
    // Going forward, the new manifest is written once nothing is left under the old name.
    if pending.direction == Direction::Forward && listed && !under_from.is_empty() {
        return Err(unclear(pending));
    }
    Ok(Found {
        under_from,
        under_to,
        copied,
    })
}

/// What rclone says of a move that found a different object in its way.
const MODIFIED: &str = "immutable file modified";

/// When two objects of one path count as the same.
#[derive(Clone, Copy)]
enum Equal {
    /// Their sizes and times are equal: for what was found, and may not be what it seems.
    BySizeAndTime,
    /// Their sizes are equal: for what this Mac has just copied.
    BySize,
}

/// Finishes the rename that `held` holds, of the archive with the manifest `manifest`, or undoes it, as its direction says.
///
/// A move of another Mac, asleep between its copy and its delete, ends with that delete whatever happens here. So going forward deletes
/// only what is under the old name, and going back only what is under the new one: whoever else ends this rename deletes the same.
async fn settle(
    held: &Held,
    manifest: &Manifest,
    found: &Found,
    equal: Equal,
    stop: &Cancel,
) -> Result<(), String> {
    let (client, pending, kind) = (&held.client, held.pending(), manifest.kind);
    let (from, to) = (pending.from.as_str(), pending.to.as_str());
    ensure_live(held).await?;
    match pending.direction {
        Direction::Forward => {
            let left = &found.under_from;
            // A file under both names is removed from the old one at once, so the new one is checked before, not after.
            if found.copied {
                ensure_whole(client, &pending, kind).await?;
            }
            bring(
                client,
                &pending,
                from,
                to,
                kind,
                left,
                found.copied,
                equal,
                stop,
            )
            .await?;
            ensure_whole(client, &pending, kind).await?;
            held.still_mine().await?;
            library::write(client, to, manifest).await.map_err(failed)?;
            unlist_old(held, manifest).await
        }
        Direction::Back => {
            let left = &found.under_to;
            bring(
                client,
                &pending,
                to,
                from,
                kind,
                left,
                found.copied,
                equal,
                stop,
            )
            .await?;
            held.still_mine().await?;
            library::delete_manifest(client, to).await.map_err(failed)
        }
    }
}

/// Fails unless the rename that `held` holds is still this Mac's and its archive still the one that is listed under the old name: whatever the
/// marker says, another one may have ended this rename, and a newer archive may have that name.
async fn ensure_live(held: &Held) -> Result<(), String> {
    held.still_mine().await?;
    match standing(&held.client, &held.pending()).await? {
        Standing::Live(_) => Ok(()),
        _ => Err(TAKEN_OVER.into()),
    }
}

/// Fails unless under the new name of `pending` is all that the rename began with.
async fn ensure_whole(client: &RcClient, pending: &Pending, kind: Kind) -> Result<(), String> {
    let there = Stored::of(objects(client, &pending.to, kind).await?.values());
    if pending.stored == there {
        Ok(())
    } else {
        Err(unclear(pending))
    }
}

/// Removes the manifest of the old name, when it is still the one that was moved: a newer archive may have that name by now.
async fn unlist_old(held: &Held, manifest: &Manifest) -> Result<(), String> {
    held.still_mine().await?;
    let from = held.pending().from;
    match library::read(&held.client, &from).await.map_err(failed)? {
        Some(there) if there.same_archive(manifest) => {
            retry(MANIFEST_TRIES, Duration::from_millis(200), || async {
                library::delete_manifest(&held.client, &from)
                    .await
                    .map_err(failed)
            })
            .await
        }
        Some(_) => Err(TAKEN_OVER.into()),
        None => Ok(()),
    }
}

/// Brings what is still under `source` to `target`, leaving nothing under `source`; `copied` says that a file is under both already.
#[allow(clippy::too_many_arguments)]
async fn bring(
    client: &RcClient,
    pending: &Pending,
    source: &str,
    target: &str,
    kind: Kind,
    left: &Objects,
    copied: bool,
    equal: Equal,
    stop: &Cancel,
) -> Result<(), String> {
    if copied {
        return library::remove_data(client, source, Some(Kind::File))
            .await
            .map_err(failed);
    }
    if !left.is_empty() {
        let (method, params) = move_params(source, target, kind, equal);
        moving(client, stop, method, params)
            .await
            .map_err(|error| match error.contains(MODIFIED) {
                // One path holds two different objects: which of them is the archive's cannot be told.
                true => unclear(pending),
                false => error,
            })?;
    }
    if kind == Kind::Folder {
        remove_empty_folders(client, source).await?;
    }
    Ok(())
}

/// Runs a move that only a takeover stops.
async fn moving(
    client: &RcClient,
    stop: &Cancel,
    method: &str,
    params: serde_json::Value,
) -> Result<(), String> {
    match run_job_with(client, stop, method, params, |_| {}).await? {
        true => Ok(()),
        false => Err(TAKEN_OVER.into()),
    }
}

/// What is said of a folder that should be empty by now.
const STILL_THERE: &str = "objects are still under";

/// Removes the folder `name` once no object is left in it: only its empty folders, so what another Mac puts there meanwhile stays.
async fn remove_empty_folders(client: &RcClient, name: &str) -> Result<(), String> {
    let left = objects(client, name, Kind::Folder).await?.len();
    if left > 0 {
        return Err(format!("{left} {STILL_THERE} {name}"));
    }
    let _ = client
        .call(
            "operations/rmdirs",
            json!({ "fs": format!("{VAULT}:"), "remote": name }),
        )
        .await;
    Ok(())
}

/// The error a rename ends with when another Mac has taken it over.
const TAKEN_OVER: &str = "another Mac has taken this rename over and finishes it";

/// The error a rename, conversion or delete is refused with while an unfinished rename names the archive.
pub const PENDING_RECOVERY: &str = "pending recovery";

/// Moves the archive `name` to `new_name`.
///
/// Everything is copied first, and until it is, nothing under the old name is touched: a cancel or a failure only takes the copies away. From
/// the first delete on it goes forward and nothing else, because a delete that was sent cannot be called back; what cuts it short then
/// is ended by the next recovery.
pub async fn rename(
    backend: &Backend,
    reporter: &Reporter,
    cancel: &Arc<Cancel>,
    name: &str,
    new_name: &str,
) -> Result<Ended, String> {
    let client = backend.engine().await?.client().clone();
    let manifest = library::read(&client, name)
        .await
        .map_err(failed)?
        .ok_or("this archive is not in the library")?;
    // Another Mac may have begun something with either name, or taken the new one, since this was queued; nothing is there to undo yet.
    backend.ensure_not_recovering(&[name, new_name]).await?;
    if library::exists(&client, new_name).await.map_err(failed)? {
        return Err(NAME_EXISTS.into());
    }
    let under_from = objects(&client, name, manifest.kind).await?;
    let pending = Pending::new(
        name,
        new_name,
        Direction::Forward,
        &backend.owner,
        manifest.clone(),
        Stored::of(under_from.values()),
    );
    // Before the first object is copied, so whatever interrupts the rename can be finished or undone later.
    let lost = Arc::new(Cancel::new());
    let held = Held::start(&client, pending, backend.rhythm, &lost).await?;
    // A replacing upload moves its new archive into place with this too, as the last step of its own plan.
    if reporter.kind() == TransferKind::Rename {
        reporter.plan(&[(Step::Moving, 1)], manifest.size);
    }
    reporter.progress(Step::Moving, 0, manifest.size, None);
    // Two Macs that began at the same moment both wrote the marker: the one that did not write it last gives way.
    ensure_live(&held).await?;
    give_way(&held).await?;
    let ended = copy_and_settle(
        backend, reporter, cancel, &held, &manifest, under_from, &lost,
    )
    .await;
    // Taken over before anything was deleted, the copies under the new name are of no use to this Mac.
    if matches!(&ended, Err(error) if error == TAKEN_OVER) {
        drop_copies(&held, &manifest).await;
    }
    ended
}

/// Copies the archive `held` renames and, once all of it is under the new name, ends the rename; a cancel or a failure before that rolls it back.
async fn copy_and_settle(
    backend: &Backend,
    reporter: &Reporter,
    cancel: &Arc<Cancel>,
    held: &Held,
    manifest: &Manifest,
    under_from: Objects,
    lost: &Arc<Cancel>,
) -> Result<Ended, String> {
    let copied = copy_data(held, cancel, lost, reporter, manifest.kind).await;
    if !matches!(copied, Ok(true)) || cancel.is_cancelled() {
        return roll_back(held, manifest, copied, lost).await;
    }
    if let Err(error) = ensure_whole(&held.client, &held.pending(), manifest.kind).await {
        return roll_back(held, manifest, Err(error), lost).await;
    }
    let found = Found {
        copied: manifest.kind == Kind::File,
        under_from,
        under_to: Objects::new(),
    };
    let pending = held.pending();
    let settled = settle(held, manifest, &found, Equal::BySize, lost).await;
    backend.forget_archive(&pending.from);
    backend.forget_archive(&pending.to);
    match settled {
        Ok(()) => {
            let _ = held.clear().await;
            Ok(Ended::Done(None))
        }
        Err(error) if error == TAKEN_OVER => Err(error),
        Err(error) => Err(format!(
            "the rename was cut short ({error}); it will be finished by the next recovery"
        )),
    }
}

/// Fails with `NAME_EXISTS` and takes this rename's marker away when another rename that is alive names one of its names; with the error of
/// the removal when the marker cannot be taken away.
///
/// Two renames to one name that began at the same moment both wrote a marker before they looked, so each sees the other here, and both
/// give way; nothing was copied yet.
async fn give_way(held: &Held) -> Result<(), String> {
    let pending = held.pending();
    let in_the_way = list_pending(&held.client).await?.iter().any(|other| {
        other.from != pending.from
            && !other.is_stale()
            && (other.names(&pending.from) || other.names(&pending.to))
    });
    if in_the_way {
        // A marker that stays would have this Mac's next recovery finish the rename that gave way, so it is tried more than once.
        retry(MANIFEST_TRIES, Duration::from_millis(200), || held.clear()).await?;
        return Err(NAME_EXISTS.into());
    }
    Ok(())
}

/// Removes the copies under the new name of a rename that another Mac took over before it deleted anything.
///
/// They stay when a marker names the new name or an archive is listed under it, when something is stored there that the old name does not
/// hold too, and when the old name lacks something it began with: then they may be wanted.
async fn drop_copies(held: &Held, manifest: &Manifest) {
    let (client, pending) = (&held.client, held.pending());
    let Ok(markers) = list_pending(client).await else {
        return;
    };
    if markers.iter().any(|marker| marker.names(&pending.to))
        || !matches!(library::has_manifest(client, &pending.to).await, Ok(false))
    {
        return;
    }
    let Ok(found) = look(client, &pending, manifest).await else {
        return;
    };
    if Stored::of(found.under_from.values()) == pending.stored {
        let _ = library::remove_data(client, &pending.to, Some(manifest.kind)).await;
    }
}

/// Copies all of the archive that `held` renames to its new name; `Ok(false)` means that the owner or a takeover stopped it.
async fn copy_data(
    held: &Held,
    cancel: &Arc<Cancel>,
    lost: &Arc<Cancel>,
    reporter: &Reporter,
    kind: Kind,
) -> Result<bool, String> {
    let pending = held.pending();
    let (from, to) = (&pending.from, &pending.to);
    // An object that is there already and differs is not this rename's: it is never replaced.
    let config = json!({ "Immutable": true });
    let (method, params) = match kind {
        Kind::File => (
            "operations/copyfile",
            json!({
                "srcFs": format!("{VAULT}:"), "srcRemote": from,
                "dstFs": format!("{VAULT}:"), "dstRemote": to, "_config": config,
            }),
        ),
        Kind::Folder => (
            "sync/copy",
            json!({ "srcFs": format!("{VAULT}:{from}"), "dstFs": format!("{VAULT}:{to}"), "_config": config }),
        ),
    };
    let either = Arc::new(Cancel::new());
    let watch = tokio::spawn({
        let (cancel, lost, either) = (cancel.clone(), lost.clone(), either.clone());
        async move {
            tokio::select! {
                () = cancel.cancelled() => {}
                () = lost.cancelled() => {}
            }
            either.cancel();
        }
    });
    let copied = run_job(
        &held.client,
        &either,
        reporter,
        Step::Moving,
        method,
        params,
    )
    .await;
    watch.abort();
    copied
}

/// Runs `attempt` up to `tries` times, pausing `pause`, then twice that, and so on between failures.
///
/// Returns the first success, or the last failure.
pub(crate) async fn retry<T, F, Fut>(
    tries: u32,
    pause: Duration,
    mut attempt: F,
) -> Result<T, String>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
{
    let mut last = String::new();
    for round in 0..tries {
        match attempt().await {
            Ok(value) => return Ok(value),
            Err(error) => last = error,
        }
        if round + 1 < tries {
            tokio::time::sleep(pause * 2u32.pow(round)).await;
        }
    }
    Err(last)
}

/// Undoes a rename that did not copy everything and reports `outcome` (cancelled, or the failure that caused it).
///
/// If that fails, the marker stays (pointing back) so it is finished later: the archive is whole under its old name, and what is under
/// the new one are copies of it.
async fn roll_back(
    held: &Held,
    manifest: &Manifest,
    outcome: Result<bool, String>,
    lost: &Cancel,
) -> Result<Ended, String> {
    match take_copies_away(held, manifest, lost).await {
        Ok(()) => {
            let _ = held.clear().await;
            outcome.map(|_| Ended::Cancelled)
        }
        Err(error) if error == TAKEN_OVER => Err(error),
        Err(error) => Err(format!(
            "the rename could not be undone ({error}); it will be finished by the next recovery"
        )),
    }
}

/// Removes the copies that the rename `held` has made under the new name, unless another Mac has taken it over or finished it.
async fn take_copies_away(held: &Held, manifest: &Manifest, lost: &Cancel) -> Result<(), String> {
    held.turn_back().await?;
    ensure_live(held).await?;
    let pending = held.pending();
    if pending.stored.files == 0 {
        return Ok(());
    }
    let mut pause = Duration::from_millis(500);
    loop {
        let found = look(&held.client, &pending, manifest).await?;
        match settle(held, manifest, &found, Equal::BySize, lost).await {
            // A copy that was on its way when the copying was stopped has landed since: it goes too.
            Err(error) if error.contains(STILL_THERE) && pause < Duration::from_secs(10) => {
                tokio::time::sleep(pause).await;
                pause *= 2;
            }
            settled => return settled,
        }
    }
}

/// The rc parameters that move the file archive `from` to `to`.
fn move_file_params(from: &str, to: &str) -> serde_json::Value {
    json!({
        "srcFs": format!("{VAULT}:"), "srcRemote": from,
        "dstFs": format!("{VAULT}:"), "dstRemote": to,
        // An object that is there already and differs is not this rename's: it is never replaced.
        "_config": { "Immutable": true },
    })
}

/// The rc parameters that move the folder archive `from` to `to`.
fn move_folder_params(from: &str, to: &str, equal: Equal) -> serde_json::Value {
    let by_size = matches!(equal, Equal::BySize);
    json!({
        "srcFs": format!("{VAULT}:{from}"), "dstFs": format!("{VAULT}:{to}"),
        "deleteEmptySrcDirs": true,
        // As for a file. By size alone no request is made for each object to ask when it was written.
        "_config": { "Immutable": true, "SizeOnly": by_size },
    })
}

/// The rc method and parameters that move the archive `from` of kind `kind` to `to`.
fn move_params(
    from: &str,
    to: &str,
    kind: Kind,
    equal: Equal,
) -> (&'static str, serde_json::Value) {
    match kind {
        Kind::File => ("operations/movefile", move_file_params(from, to)),
        Kind::Folder => ("sync/move", move_folder_params(from, to, equal)),
    }
}

/// Moves whatever of `name` was moved to `new_name` back, leaving `name` whole and `new_name` empty.
///
/// When something is left under `new_name` it stays and the failure is returned, because it may be the only copy.
pub async fn restore_move(
    client: &RcClient,
    name: &str,
    new_name: &str,
    kind: Kind,
    stop: &Cancel,
) -> Result<(), String> {
    let (method, params) = move_params(new_name, name, kind, Equal::BySizeAndTime);
    moving(client, stop, method, params).await?;
    if kind == Kind::Folder {
        remove_empty_folders(client, new_name).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    /// A marker held by `owner` for the rename of a folder archive of one file of five bytes.
    fn marker(from: &str, to: &str, direction: Direction, owner: &str) -> Pending {
        let archive = Manifest::now(from, Kind::Folder, 5, "ab".repeat(32));
        Pending::new(
            from,
            to,
            direction,
            owner,
            archive,
            Stored { files: 1, bytes: 5 },
        )
    }

    #[tokio::test]
    async fn a_failure_is_tried_again_and_a_later_success_wins() {
        let calls = AtomicU32::new(0);
        let result = retry(3, Duration::from_millis(1), || async {
            match calls.fetch_add(1, Ordering::SeqCst) {
                0 | 1 => Err("not yet".to_string()),
                _ => Ok("done"),
            }
        })
        .await;
        assert_eq!(result, Ok("done"));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn a_failure_that_never_ends_is_tried_three_times_and_reported_with_its_last_error() {
        let calls = AtomicU32::new(0);
        let result: Result<(), String> = retry(3, Duration::from_millis(1), || async {
            Err(format!(
                "attempt {}",
                calls.fetch_add(1, Ordering::SeqCst) + 1
            ))
        })
        .await;
        assert_eq!(result, Err("attempt 3".to_string()));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn a_marker_names_both_archives_and_round_trips() {
        let pending = marker("a", "b", Direction::Back, "launch-1");
        assert!(pending.names("a") && pending.names("b") && !pending.names("c"));
        let json = serde_json::to_value(&pending).unwrap();
        assert_eq!(json["from"], "a");
        assert_eq!(json["direction"], "back");
        assert_eq!(json["owner"], "launch-1");
        assert_eq!(serde_json::from_value::<Pending>(json).unwrap(), pending);
    }

    #[test]
    fn a_heartbeat_is_stale_after_five_minutes_and_a_missing_one_always_is() {
        let mut pending = marker("a", "b", Direction::Forward, "x");
        assert!(!pending.is_stale());
        let ago = |seconds: i64| {
            (OffsetDateTime::now_utc() - time::Duration::seconds(seconds))
                .format(&Rfc3339)
                .unwrap()
        };
        pending.heartbeat = ago(240);
        assert!(!pending.is_stale(), "four minutes is still alive");
        pending.heartbeat = ago(360);
        assert!(pending.is_stale());
        pending.heartbeat = String::new();
        assert!(pending.is_stale());
        // A marker with no owner and no beat is stale.
        let mut bare = serde_json::to_value(&pending).unwrap();
        bare.as_object_mut().unwrap().remove("owner");
        bare.as_object_mut().unwrap().remove("heartbeat");
        let old: Pending = serde_json::from_value(bare).unwrap();
        assert!(old.is_stale());
    }

    #[test]
    fn only_a_marker_between_two_archive_names_under_the_first_ones_file_is_sound() {
        let sound = |from: &str, to: &str, file: &str| {
            marker(from, to, Direction::Forward, "x").is_sound(file)
        };
        assert!(sound("a", "b", ".pending-rename-a.json"));
        assert!(!sound("a", "b", ".pending-rename-b.json"));
        assert!(!sound("a", "a", ".pending-rename-a.json"));
        assert!(!sound(".rckeep", "b", ".pending-rename-.rckeep.json"));
        assert!(!sound("a/b", "c", ".pending-rename-a/b.json"));
        assert!(!sound("a", "../b", ".pending-rename-a.json"));
        for file in [".pending-rename-a.json", ".pending-rename-a-b.zip.json"] {
            assert!(renamed_by(file).is_some(), "{file}");
        }
        for file in [
            ".pending-rename-.json",
            ".pending-rename-..json",
            ".pending-rename-\\..\\x.json",
            ".pending-rename-a",
            "a.json",
        ] {
            assert!(renamed_by(file).is_none(), "{file}");
        }
    }

    #[test]
    fn a_takeover_is_the_same_rename_in_the_hands_of_another_launch_that_is_alive() {
        let mine = marker("a", "b", Direction::Forward, "me");
        let theirs = marker("a", "b", Direction::Back, "them");
        assert!(theirs.took_over(&mine, true) && theirs.took_over(&mine, false));
        assert!(!mine.took_over(&mine, true) && !mine.took_over(&mine, false));
        // A different rename of another launch is no less a loss.
        assert!(marker("a", "c", Direction::Back, "them").took_over(&mine, true));
        // An old marker put back is no takeover, unless this Mac was away long enough for one.
        let old = Pending {
            heartbeat: beat_of(SystemTime::now(), STALE_AFTER + Duration::from_secs(1)),
            ..theirs
        };
        assert!(!old.took_over(&mine, true) && old.took_over(&mine, false));
    }

    #[tokio::test]
    async fn a_takeover_stops_the_rename_and_an_old_marker_put_back_does_not() {
        let (client, _folder, _engine) = local_vault().await;
        let stop = Arc::new(Cancel::new());
        let held = Held::start(
            &client,
            marker("a", "b", Direction::Forward, "me"),
            every(Duration::from_millis(20)),
            &stop,
        )
        .await
        .unwrap();
        let mut theirs = marker("a", "b", Direction::Forward, "someone-else");
        theirs.heartbeat = beat_of(SystemTime::now(), STALE_AFTER * 2);
        {
            let _between_beats = held.io.lock().await;
            write_marker(&client, &theirs).await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!stop.is_cancelled(), "an old one");
        assert_eq!(held.turn_back().await, Ok(()), "an old one");

        theirs.heartbeat = now();
        {
            let _between_beats = held.io.lock().await;
            write_marker(&client, &theirs).await.unwrap();
        }
        eventually("the stop", || async { stop.is_cancelled().then_some(()) }).await;
        assert_eq!(held.turn_back().await, Err(TAKEN_OVER.to_string()));
        let stored = eventually("a marker", || stored_marker(&client)).await;
        assert_eq!(
            (stored.owner.as_str(), stored.direction),
            ("someone-else", Direction::Forward)
        );
    }

    /// A rename of `a` to `b` that `me` holds and that last saw its marker `recently` or long ago, with a beat that never comes.
    async fn held_by_me(client: &RcClient, recently: bool) -> Held {
        let rhythm = Rhythm {
            every: Duration::from_secs(3600),
            recent_for: if recently {
                STALE_AFTER
            } else {
                Duration::ZERO
            },
        };
        let pending = marker("a", "b", Direction::Forward, "me");
        Held::start(client, pending, rhythm, &Arc::new(Cancel::new()))
            .await
            .unwrap()
    }

    /// Who owns the marker on the storage, and where it renames to.
    async fn owner_and_target(client: &RcClient) -> Option<(String, String)> {
        let marker = list_pending(client).await.unwrap().pop()?;
        Some((marker.owner, marker.to))
    }

    #[tokio::test]
    async fn a_marker_is_still_this_macs_unless_another_one_is_alive_or_had_the_time_to_take_over()
    {
        let (client, _folder, _engine) = local_vault().await;
        let mine = Some(("me".to_string(), "b".to_string()));
        let old = || Pending {
            heartbeat: beat_of(SystemTime::now(), STALE_AFTER * 2),
            ..marker("a", "c", Direction::Back, "them")
        };
        for recently in [true, false] {
            // Its own.
            let held = held_by_me(&client, recently).await;
            assert_eq!(held.still_mine().await, Ok(()));
            // Gone: whoever took it over has removed it, or somebody has while it was there just now.
            library::delete_file_in_manifest_dir(&client, ".pending-rename-a.json")
                .await
                .unwrap();
            let gone = held.still_mine().await;
            assert_eq!(gone.is_ok(), recently);
            let kept = owner_and_target(&client).await;
            assert_eq!(kept, mine.clone().filter(|_| recently));
            // An old one of somebody else.
            let held = held_by_me(&client, recently).await;
            write_marker(&client, &old()).await.unwrap();
            assert_eq!(held.still_mine().await.is_ok(), recently);
            let (owner, _) = owner_and_target(&client).await.unwrap();
            assert_eq!(owner, if recently { "me" } else { "them" });
            // One that is alive, of the same rename or of another.
            for to in ["b", "c"] {
                let held = held_by_me(&client, recently).await;
                let alive = marker("a", to, Direction::Back, "them");
                write_marker(&client, &alive).await.unwrap();
                for asked in [held.still_mine().await, held.turn_back().await] {
                    assert_eq!(asked, Err(TAKEN_OVER.to_string()));
                }
                let theirs = Some(("them".to_string(), to.to_string()));
                assert_eq!(owner_and_target(&client).await, theirs);
            }
        }
    }

    #[tokio::test]
    async fn a_marker_read_while_the_mac_slept_is_read_again() {
        let (client, _folder, _engine) = local_vault().await;
        let held = held_by_me(&client, true).await;
        let calls = std::sync::atomic::AtomicU32::new(0);
        // Every other look at the clocks, the one after a read, finds that the Mac slept; `times` reads in a row.
        let asleep = |times: u32| {
            calls.store(0, Ordering::SeqCst);
            let calls = &calls;
            move || {
                let call = calls.fetch_add(1, Ordering::SeqCst);
                let slept = match call % 2 == 1 && call / 2 < times {
                    true => STALE_AFTER,
                    false => Duration::ZERO,
                };
                let (wall, mono) = clocks();
                (wall + slept, mono)
            }
        };
        assert_eq!(held.ensure_mine_by(asleep(0)).await, Ok(()));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(held.ensure_mine_by(asleep(1)).await, Ok(()));
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        assert_eq!(
            held.ensure_mine_by(asleep(2)).await,
            Err(TAKEN_OVER.to_string())
        );
    }

    #[tokio::test]
    async fn a_marker_that_went_while_a_read_took_long_is_not_written_back() {
        let (client, _folder, _engine) = local_vault().await;
        let rhythm = Rhythm {
            every: Duration::from_secs(3600),
            recent_for: Duration::from_millis(200),
        };
        let pending = marker("a", "b", Direction::Forward, "me");
        let held = Held::start(&client, pending, rhythm, &Arc::new(Cancel::new()))
            .await
            .unwrap();
        // Another Mac took the rename over and finished it.
        library::delete_file_in_manifest_dir(&client, ".pending-rename-a.json")
            .await
            .unwrap();
        // The read is over only after more than this Mac may trust that it saw its own marker.
        let looks = AtomicU32::new(0);
        let slow = || {
            if looks.fetch_add(1, Ordering::SeqCst) == 1 {
                std::thread::sleep(Duration::from_millis(400));
            }
            clocks()
        };
        assert_eq!(held.ensure_mine_by(slow).await, Err(TAKEN_OVER.to_string()));
        assert!(list_pending(&client).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_beat_that_finds_its_marker_gone_stops_the_rename_or_writes_it_again() {
        for recently in [true, false] {
            let (client, _folder, _engine) = local_vault().await;
            let stop = Arc::new(Cancel::new());
            let rhythm = Rhythm {
                every: Duration::from_millis(20),
                recent_for: if recently {
                    STALE_AFTER
                } else {
                    Duration::ZERO
                },
            };
            let pending = marker("a", "b", Direction::Forward, "me");
            let held = Held::start(&client, pending, rhythm, &stop).await.unwrap();
            {
                let _between_beats = held.io.lock().await;
                library::delete_file_in_manifest_dir(&client, ".pending-rename-a.json")
                    .await
                    .unwrap();
            }
            if recently {
                eventually("the marker again", || stored_marker(&client)).await;
            } else {
                eventually("the stop", || async { stop.is_cancelled().then_some(()) }).await;
                assert!(list_pending(&client).await.unwrap().is_empty());
            }
            assert_eq!(stop.is_cancelled(), !recently);
        }
    }

    #[tokio::test]
    async fn nothing_moves_back_before_the_marker_says_so() {
        use std::os::unix::fs::PermissionsExt;
        let (client, folder, _engine) = local_vault().await;
        let held = held_by_me(&client, true).await;
        let records = folder.path().join(MANIFEST_DIR);
        let marker = records.join(marker_file("a"));
        let allow = |folder, file| {
            std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(file)).unwrap();
            std::fs::set_permissions(&records, std::fs::Permissions::from_mode(folder)).unwrap();
        };
        allow(0o555, 0o444);
        assert!(held.turn_back().await.is_err());
        allow(0o755, 0o644);
        let stored = stored_marker(&client).await.unwrap();
        assert_eq!(stored.direction, Direction::Forward);
        assert_eq!(held.turn_back().await, Ok(()));
        let stored = stored_marker(&client).await.unwrap();
        assert_eq!(stored.direction, Direction::Back);
    }

    #[tokio::test]
    async fn the_old_name_is_unlisted_only_while_it_lists_what_was_moved() {
        let (client, _folder, _engine) = local_vault().await;
        let moved = Manifest::now("a", Kind::Folder, 5, "ab".repeat(32));
        let newer = Manifest::now("a", Kind::Folder, 6, "cd".repeat(32));
        let held = held_by_me(&client, true).await;
        library::write(&client, "a", &newer).await.unwrap();
        assert_eq!(unlist_old(&held, &moved).await, Err(TAKEN_OVER.to_string()));
        assert!(library::has_manifest(&client, "a").await.unwrap());
        library::write(&client, "a", &moved).await.unwrap();
        assert_eq!(unlist_old(&held, &moved).await, Ok(()));
        assert!(!library::has_manifest(&client, "a").await.unwrap());
        assert_eq!(unlist_old(&held, &moved).await, Ok(()), "already gone");
        // Not while the rename is another Mac's.
        library::write(&client, "a", &moved).await.unwrap();
        let theirs = marker("a", "b", Direction::Forward, "them");
        write_marker(&client, &theirs).await.unwrap();
        assert_eq!(unlist_old(&held, &moved).await, Err(TAKEN_OVER.to_string()));
        assert!(library::has_manifest(&client, "a").await.unwrap());
    }

    #[tokio::test]
    async fn what_was_moved_is_whole_when_it_is_all_that_there_was() {
        let (client, folder, _engine) = local_vault().await;
        std::fs::create_dir(folder.path().join("b")).unwrap();
        std::fs::write(folder.path().join("b/x"), "12345").unwrap();
        let mut pending = marker("a", "b", Direction::Forward, "me");
        for (files, bytes, whole) in [(1, 5, true), (2, 5, false), (1, 6, false), (1, 4, false)] {
            pending.stored = Stored { files, bytes };
            let found = ensure_whole(&client, &pending, Kind::Folder).await;
            assert_eq!(found.is_ok(), whole, "{files} {bytes}");
        }
    }

    #[tokio::test]
    async fn a_folder_with_an_object_in_it_is_not_removed() {
        let (client, folder, _engine) = local_vault().await;
        std::fs::create_dir_all(folder.path().join("a/empty")).unwrap();
        std::fs::write(folder.path().join("a/kept.txt"), "kept").unwrap();
        assert_eq!(
            remove_empty_folders(&client, "a").await,
            Err("1 objects are still under a".to_string())
        );
        assert!(folder.path().join("a/kept.txt").exists());
        std::fs::remove_file(folder.path().join("a/kept.txt")).unwrap();
        assert_eq!(remove_empty_folders(&client, "a").await, Ok(()));
        assert!(!folder.path().join("a").exists());
    }

    /// A client for a throwaway rclone whose `vault:` is a plain temporary folder, so markers can be tested without a bucket.
    async fn local_vault() -> (RcClient, tempfile::TempDir, crate::engine::Engine) {
        let (engine, client) = crate::engine::tests::started().await;
        let folder = tempfile::tempdir().unwrap();
        client
            .create_remote(
                "vault",
                "alias",
                &[("remote", folder.path().to_string_lossy().into_owned())],
            )
            .await
            .unwrap();
        (client, folder, engine)
    }

    /// The rhythm of a rename whose beat comes every `every`.
    fn every(every: Duration) -> Rhythm {
        Rhythm {
            every,
            ..Rhythm::default()
        }
    }

    /// Asks `check` every 20 ms until it returns `Some`, for at most ten seconds, so a busy machine only makes the test slower.
    async fn eventually<T, F, Fut>(what: &str, mut check: F) -> T
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Option<T>>,
    {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(found) = check().await {
                return found;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "gave up waiting for {what}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The marker on the storage while a beat may be rewriting it. A folder, unlike S3, can be read half-written, and then
    /// there is no answer yet.
    async fn stored_marker(client: &RcClient) -> Option<Pending> {
        list_pending(client).await.ok()?.pop()
    }

    /// The `from` names of every marker on the storage, sorted.
    async fn marker_names(client: &RcClient) -> Vec<String> {
        let mut names: Vec<String> = list_pending(client)
            .await
            .unwrap()
            .into_iter()
            .map(|marker| marker.from)
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn a_held_marker_beats_while_it_lives_and_clears_only_what_is_its_own() {
        let (client, _folder, _engine) = local_vault().await;
        let held = Held::start(
            &client,
            marker("a", "b", Direction::Forward, "me"),
            every(Duration::from_millis(50)),
            &Arc::new(Cancel::new()),
        )
        .await
        .unwrap();
        let first = eventually("the marker", || stored_marker(&client)).await;
        // However late the beats come on a busy machine, one with a newer heartbeat does come.
        let later = eventually("a newer heartbeat", || async {
            stored_marker(&client)
                .await
                .filter(|marker| marker.heartbeat != first.heartbeat)
        })
        .await;
        assert_eq!(later.owner, "me");

        // Someone else takes the marker over: the beat must not overwrite it, and clearing mine must not remove it.
        // Between two beats: two writers of one file in a folder corrupt each other's copy, which S3 cannot do.
        {
            let _between_beats = held.io.lock().await;
            write_marker(&client, &marker("a", "b", Direction::Back, "someone-else"))
                .await
                .unwrap();
        }
        // Three beats' time, then it must still be theirs.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let theirs = eventually("their marker", || stored_marker(&client)).await;
        assert_eq!(
            (theirs.owner.as_str(), theirs.direction),
            ("someone-else", Direction::Back)
        );
        held.clear().await.unwrap();
        assert_eq!(marker_names(&client).await, ["a"]);
        assert_eq!(
            list_pending(&client).await.unwrap()[0].owner,
            "someone-else"
        );

        // Mine is removed, and the marker of another rename is not touched by it.
        let other = Held::start(
            &client,
            marker("c", "d", Direction::Forward, "me"),
            every(Duration::from_secs(60)),
            &Arc::new(Cancel::new()),
        )
        .await
        .unwrap();
        let mine = Held::start(
            &client,
            marker("e", "f", Direction::Forward, "me"),
            every(Duration::from_secs(60)),
            &Arc::new(Cancel::new()),
        )
        .await
        .unwrap();
        mine.clear().await.unwrap();
        assert_eq!(marker_names(&client).await, ["a", "c"]);
        other.clear().await.unwrap();
    }

    #[tokio::test]
    async fn a_change_of_direction_made_while_the_beat_is_half_way_is_not_undone_by_it() {
        let (client, _folder, _engine) = local_vault().await;
        let pause = Pause::new();
        let held = Arc::new(
            Held::start_inner(
                &client,
                marker("a", "b", Direction::Forward, "me"),
                every(Duration::from_millis(20)),
                &Arc::new(Cancel::new()),
                Some(pause.clone()),
            )
            .await
            .unwrap(),
        );
        // The beat has read the marker and is about to write its copy of it.
        pause.reached.notified().await;
        let rolling_back = tokio::spawn({
            let held = held.clone();
            async move { held.turn_back().await }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        pause.resume.notify_one();
        rolling_back.await.unwrap().unwrap();

        // However many beats follow, the marker says the rename is being rolled back.
        for _ in 0..5 {
            tokio::time::sleep(Duration::from_millis(40)).await;
            let stored = eventually("the marker", || stored_marker(&client)).await;
            assert_eq!(stored.direction, Direction::Back);
        }
    }

    #[tokio::test]
    async fn the_beat_repairs_a_direction_change_whose_write_failed() {
        let (client, _folder, _engine) = local_vault().await;
        let held = Held::start_inner(
            &client,
            marker("a", "b", Direction::Forward, "me"),
            every(Duration::from_millis(20)),
            &Arc::new(Cancel::new()),
            None,
        )
        .await
        .unwrap();
        held.turn_back().await.unwrap();
        // As if that write had failed: the storage still says forward, from this same owner.
        {
            let _between_beats = held.io.lock().await;
            write_marker(&client, &marker("a", "b", Direction::Forward, "me"))
                .await
                .unwrap();
        }

        let repaired = eventually("the marker rolled back", || async {
            stored_marker(&client)
                .await
                .filter(|stored| stored.direction == Direction::Back)
        })
        .await;
        assert_eq!(repaired.direction, Direction::Back);
        drop(held);
    }

    #[test]
    fn a_sleep_is_the_wall_clock_getting_ahead_of_the_monotonic_one_or_going_back() {
        let (wall, mono) = clocks();
        let limit = STALE_AFTER / 3;
        let ms = Duration::from_millis(1);
        assert!(!slept_since(wall, mono, wall, mono));
        // Both clocks alike, however long: a slow read, which is not a sleep.
        assert!(!slept_since(
            wall,
            mono,
            wall + STALE_AFTER,
            mono + STALE_AFTER
        ));
        // The wall clock ahead by the limit is not too much, and a millisecond more is.
        assert!(!slept_since(wall, mono, wall + limit, mono));
        assert!(slept_since(wall, mono, wall + limit + ms, mono));
        assert!(!slept_since(
            wall,
            mono,
            wall + limit + STALE_AFTER,
            mono + STALE_AFTER
        ));
        assert!(slept_since(
            wall,
            mono,
            wall + limit + ms + STALE_AFTER,
            mono + STALE_AFTER
        ));
        // The monotonic clock ahead of the wall clock is nothing to give up for.
        assert!(!slept_since(wall, mono, wall, mono + STALE_AFTER));
        // A wall clock that went back.
        assert!(slept_since(wall, mono, wall - ms, mono));
        assert!(slept_since(wall, mono, wall - ms, mono + STALE_AFTER));
    }

    #[tokio::test]
    async fn a_beat_that_slept_between_its_read_and_its_write_leaves_a_takeover_alone() {
        let (client, _folder, _engine) = local_vault().await;
        let pause = Pause::new();
        let held = Held::start_inner(
            &client,
            marker("a", "b", Direction::Forward, "me"),
            every(Duration::from_millis(20)),
            &Arc::new(Cancel::new()),
            Some(pause.clone()),
        )
        .await
        .unwrap();
        // The beat has read its own marker; then the Mac sleeps past the limit, and another Mac takes the rename over.
        pause.reached.notified().await;
        write_marker(&client, &marker("a", "b", Direction::Back, "someone-else"))
            .await
            .unwrap();
        pause.shift(
            Shift {
                slept: STALE_AFTER / 3 + Duration::from_secs(1),
                ..Shift::default()
            },
            1,
        );
        pause.resume.notify_one();

        // However many beats follow, the takeover stays: the late one gave up, and the next ones read it and leave it.
        for _ in 0..8 {
            tokio::time::sleep(Duration::from_millis(40)).await;
            let stored = eventually("a marker", || stored_marker(&client)).await;
            assert_eq!(
                (stored.owner.as_str(), stored.direction),
                ("someone-else", Direction::Back)
            );
        }
        drop(held);
    }

    #[tokio::test]
    async fn an_ordinary_beat_still_rewrites_its_heartbeat() {
        let (client, _folder, _engine) = local_vault().await;
        let held = Held::start(
            &client,
            marker("a", "b", Direction::Forward, "me"),
            every(Duration::from_millis(20)),
            &Arc::new(Cancel::new()),
        )
        .await
        .unwrap();
        let first = eventually("the first marker", || stored_marker(&client))
            .await
            .heartbeat;
        let later = eventually("a newer heartbeat", || async {
            stored_marker(&client)
                .await
                .filter(|stored| stored.heartbeat != first)
        })
        .await;
        assert_eq!(
            (later.owner.as_str(), later.direction),
            ("me", Direction::Forward)
        );
        drop(held);
    }

    /// A rename whose beat, every two seconds, has read its own marker and is held there, with the heartbeat the marker started with.
    async fn held_after_its_read(client: &RcClient) -> (Held, Arc<Pause>, String) {
        let pause = Pause::new();
        let held = Held::start_inner(
            client,
            marker("a", "b", Direction::Forward, "me"),
            every(Duration::from_secs(2)),
            &Arc::new(Cancel::new()),
            Some(pause.clone()),
        )
        .await
        .unwrap();
        let first = eventually("the first marker", || stored_marker(client))
            .await
            .heartbeat;
        pause.reached.notified().await;
        (held, pause, first)
    }

    /// Waits for the heartbeat to change from `first`, and says how many reads the beat had made by then.
    async fn reads_until_the_heartbeat_changes(
        client: &RcClient,
        pause: &Pause,
        first: &str,
    ) -> usize {
        eventually("a newer heartbeat", || async {
            stored_marker(client)
                .await
                .filter(|stored| stored.heartbeat != first)
        })
        .await;
        pause.reads.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[tokio::test]
    async fn a_slow_read_does_not_stop_the_beat() {
        let (client, _folder, _engine) = local_vault().await;
        let (held, pause, first) = held_after_its_read(&client).await;
        // The read took nearly two minutes, and the Mac was awake all along: both clocks moved alike, and the marker is still fresh.
        pause.shift(
            Shift {
                both: Duration::from_secs(110),
                ..Shift::default()
            },
            1,
        );
        pause.resume.notify_one();
        assert_eq!(
            reads_until_the_heartbeat_changes(&client, &pause, &first).await,
            1
        );
        drop(held);
    }

    #[tokio::test]
    async fn after_a_sleep_the_beat_gives_up_its_write_and_reads_again_at_once() {
        let (client, _folder, _engine) = local_vault().await;
        let (held, pause, first) = held_after_its_read(&client).await;
        pause.shift(
            Shift {
                slept: STALE_AFTER / 3 + Duration::from_secs(1),
                ..Shift::default()
            },
            1,
        );
        let resumed = std::time::Instant::now();
        pause.resume.notify_one();
        // The second read wrote, and that came before the beat's two seconds were up.
        assert_eq!(
            reads_until_the_heartbeat_changes(&client, &pause, &first).await,
            2
        );
        assert!(
            resumed.elapsed() < Duration::from_secs(2),
            "{:?}",
            resumed.elapsed()
        );
        drop(held);
    }

    #[tokio::test]
    async fn a_clock_set_back_makes_the_beat_give_up_its_write_too() {
        let (client, _folder, _engine) = local_vault().await;
        let (held, pause, first) = held_after_its_read(&client).await;
        pause.shift(
            Shift {
                back: Duration::from_secs(5),
                ..Shift::default()
            },
            1,
        );
        pause.resume.notify_one();
        assert_eq!(
            reads_until_the_heartbeat_changes(&client, &pause, &first).await,
            2
        );
        drop(held);
    }

    #[tokio::test]
    async fn a_beat_that_keeps_finding_it_slept_reads_once_more_and_then_waits_its_turn() {
        let (client, _folder, _engine) = local_vault().await;
        let (held, pause, first) = held_after_its_read(&client).await;
        pause.shift(
            Shift {
                slept: STALE_AFTER,
                ..Shift::default()
            },
            1000,
        );
        pause.resume.notify_one();
        // The read at once, and then nothing until the next beat, two seconds away: no loop, and nothing written.
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(pause.reads.load(std::sync::atomic::Ordering::SeqCst), 2);
        let stored = eventually("the marker", || stored_marker(&client)).await;
        assert_eq!(stored.heartbeat, first);
        drop(held);
    }

    #[tokio::test]
    async fn a_read_that_stays_slow_until_the_marker_is_stale_does_not_overwrite_a_takeover() {
        let (client, _folder, _engine) = local_vault().await;
        let (held, pause, _) = held_after_its_read(&client).await;
        // Another Mac takes the rename over while the read is still going on, and the Mac is awake: both clocks move 301 s.
        write_marker(&client, &marker("a", "b", Direction::Back, "someone-else"))
            .await
            .unwrap();
        pause.shift(
            Shift {
                both: STALE_AFTER + Duration::from_secs(1),
                ..Shift::default()
            },
            1,
        );
        pause.resume.notify_one();
        for _ in 0..8 {
            tokio::time::sleep(Duration::from_millis(40)).await;
            let stored = eventually("a marker", || stored_marker(&client)).await;
            assert_eq!(
                (stored.owner.as_str(), stored.direction),
                ("someone-else", Direction::Back)
            );
        }
        drop(held);
    }

    #[tokio::test]
    async fn an_owner_whose_marker_went_stale_during_a_slow_read_renews_it_after_a_quick_one() {
        let (client, _folder, _engine) = local_vault().await;
        let (held, pause, first) = held_after_its_read(&client).await;
        // Nobody took it over: the second read, quick, finds the marker still its own, and renews it at once.
        pause.shift(
            Shift {
                both: STALE_AFTER + Duration::from_secs(1),
                ..Shift::default()
            },
            1,
        );
        let resumed = std::time::Instant::now();
        pause.resume.notify_one();
        assert_eq!(
            reads_until_the_heartbeat_changes(&client, &pause, &first).await,
            2
        );
        assert!(resumed.elapsed() < Duration::from_secs(2));
        drop(held);
    }

    #[tokio::test]
    async fn a_quick_read_of_a_stale_marker_of_its_own_is_renewed() {
        let (client, _folder, _engine) = local_vault().await;
        // An owner that woke up: its marker's heartbeat is older than the stale time, and the read is quick.
        let mut old = marker("a", "b", Direction::Forward, "me");
        old.heartbeat = (OffsetDateTime::now_utc() - STALE_AFTER - Duration::from_secs(100))
            .format(&Rfc3339)
            .unwrap();
        let pause = Pause::new();
        let held = Held::start_inner(
            &client,
            old.clone(),
            every(Duration::from_secs(2)),
            &Arc::new(Cancel::new()),
            Some(pause.clone()),
        )
        .await
        .unwrap();
        pause.reached.notified().await;
        pause.resume.notify_one();
        assert_eq!(
            reads_until_the_heartbeat_changes(&client, &pause, &old.heartbeat).await,
            1
        );
        drop(held);
    }

    /// A heartbeat of `age` before `now`.
    fn beat_of(now: SystemTime, age: Duration) -> String {
        (OffsetDateTime::from(now) - age).format(&Rfc3339).unwrap()
    }

    #[test]
    fn a_heartbeat_counts_as_stale_after_a_read_only_when_it_is_old_and_the_read_was_slow() {
        let (wall, mono) = clocks();
        let ms = Duration::from_millis(1);
        let went = |age: Duration, wall_took: Duration, mono_took: Duration| {
            let now = wall + wall_took;
            read_went_stale(&beat_of(now, age), wall, mono, now, mono + mono_took, false)
        };
        let went_again = |age: Duration, wall_took: Duration, mono_took: Duration| {
            let now = wall + wall_took;
            read_went_stale(&beat_of(now, age), wall, mono, now, mono + mono_took, true)
        };
        let (slow, quick) = (SLOW_READ + ms, SLOW_READ);
        let (old, not_old) = (STALE_AFTER + ms, STALE_AFTER);
        // Old and slow, on either clock: given up.
        assert!(went(old, slow, slow));
        assert!(went(old, slow, quick));
        assert!(went(old, quick, slow));
        // Old but quick, exactly at the limit of what is quick, however old: renewed.
        assert!(!went(old, quick, quick));
        assert!(!went(STALE_AFTER * 10, quick, quick));
        // Slow but not old, exactly at the limit of what is old: written.
        assert!(!went(not_old, slow, slow));
        assert!(!went(Duration::ZERO, slow, slow));
        // A heartbeat that is not a time is as old as can be: only a slow read gives it up.
        let now = wall + slow;
        assert!(read_went_stale(
            "not a time",
            wall,
            mono,
            now,
            mono + slow,
            false
        ));
        assert!(!read_went_stale(
            "not a time",
            wall,
            mono,
            wall,
            mono,
            false
        ));
        // A heartbeat from the future is not old.
        assert!(!read_went_stale(
            &beat_of(wall + STALE_AFTER * 2, Duration::ZERO),
            wall,
            mono,
            now,
            mono + slow,
            false
        ));
        // The read that follows a give-up may take longer: a third of the stale time, since it has just found the marker still its own.
        let (again, again_quick) = (STALE_AFTER / 3 + ms, STALE_AFTER / 3);
        assert!(!went_again(old, slow, slow));
        assert!(!went_again(
            old,
            Duration::from_secs(6),
            Duration::from_secs(6)
        ));
        assert!(!went_again(old, again_quick, again_quick));
        assert!(went_again(old, again, again));
        assert!(went_again(old, again, quick));
        assert!(went_again(old, quick, again));
        assert!(!went_again(not_old, again, again));
        // Only a re-read gets the longer allowance.
        assert!(went(old, Duration::from_secs(6), Duration::from_secs(6)));
        assert!(went(old, again_quick, again_quick));
    }

    #[tokio::test]
    async fn it_is_the_heartbeat_found_on_the_storage_that_counts_not_the_one_the_beat_remembers() {
        let (client, _folder, _engine) = local_vault().await;
        let pause = Pause::new();
        let held = Held::start_inner(
            &client,
            marker("a", "b", Direction::Forward, "me"),
            every(Duration::from_millis(300)),
            &Arc::new(Cancel::new()),
            Some(pause.clone()),
        )
        .await
        .unwrap();
        // The beat remembers a fresh heartbeat, but what the storage holds is old, as after a long stop.
        let mut old = marker("a", "b", Direction::Forward, "me");
        old.heartbeat = (OffsetDateTime::now_utc() - STALE_AFTER - Duration::from_secs(100))
            .format(&Rfc3339)
            .unwrap();
        write_marker(&client, &old).await.unwrap();
        pause.reached.notified().await;
        // The read went on for ten seconds, so what it found is not to be written over.
        pause.shift(
            Shift {
                both: Duration::from_secs(10),
                ..Shift::default()
            },
            1,
        );
        pause.resume.notify_one();
        assert_eq!(
            reads_until_the_heartbeat_changes(&client, &pause, &old.heartbeat).await,
            2
        );
        drop(held);
    }

    #[tokio::test]
    async fn an_owner_with_a_stale_marker_whose_every_read_takes_six_seconds_still_renews_it() {
        let (client, _folder, _engine) = local_vault().await;
        let mut old = marker("a", "b", Direction::Forward, "me");
        old.heartbeat = (OffsetDateTime::now_utc() - Duration::from_secs(400))
            .format(&Rfc3339)
            .unwrap();
        let pause = Pause::new();
        let held = Held::start_inner(
            &client,
            old.clone(),
            every(Duration::from_secs(2)),
            &Arc::new(Cancel::new()),
            Some(pause.clone()),
        )
        .await
        .unwrap();
        pause.reached.notified().await;
        // The first read, six seconds, is given up; the re-read, six seconds again, finds the marker still its own and renews it.
        pause.shift(
            Shift {
                both: Duration::from_secs(6),
                ..Shift::default()
            },
            2,
        );
        pause.resume.notify_one();
        assert_eq!(
            reads_until_the_heartbeat_changes(&client, &pause, &old.heartbeat).await,
            2
        );
        drop(held);
    }

    #[tokio::test]
    async fn a_read_of_two_hundred_and_ninety_seconds_of_a_fresh_marker_is_written_at_once() {
        let (client, _folder, _engine) = local_vault().await;
        let (held, pause, first) = held_after_its_read(&client).await;
        pause.shift(
            Shift {
                both: Duration::from_secs(290),
                ..Shift::default()
            },
            1,
        );
        pause.resume.notify_one();
        assert_eq!(
            reads_until_the_heartbeat_changes(&client, &pause, &first).await,
            1
        );
        drop(held);
    }
}
