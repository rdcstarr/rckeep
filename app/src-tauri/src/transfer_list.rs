//! The list of this launch's transfers: stamped on their way to the window, kept for the preview, and summed into the percent beside the icon.

use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::transfers::{Step, TransferProgress};

/// How many finished transfers the list keeps; older ones are dropped as newer ones end.
const KEPT_FINISHED: usize = 20;

/// What the list holds behind its lock.
struct State {
    /// The `seq` stamped on the latest progress, 0 before the first.
    seq: u64,
    /// The last progress of every transfer, in the order each first appeared.
    items: Vec<TransferProgress>,
}

/// Every transfer of this launch with its last progress, and the title of the menu bar icon that follows them.
pub struct TransferList {
    state: Mutex<State>,
    last: Mutex<Option<String>>,
    show: Box<dyn Fn(Option<String>) + Send + Sync>,
}

impl TransferList {
    /// An empty list that calls `show` with the new title, or `None` to clear it, whenever the title changes.
    pub fn new(show: impl Fn(Option<String>) + Send + Sync + 'static) -> Self {
        Self {
            state: Mutex::new(State {
                seq: 0,
                items: Vec::new(),
            }),
            last: Mutex::new(None),
            show: Box::new(show),
        }
    }

    /// Stamps `progress` with its `seq` and, when it ends, its `finished_at`, keeps it as its transfer's last and updates the title.
    ///
    /// It runs before the event is emitted, so the event and the snapshot carry the same stamps.
    pub fn observe(&self, progress: &mut TransferProgress) {
        let title = {
            let mut state = self.state.lock().expect("never held across a panic");
            state.seq += 1;
            progress.seq = state.seq;
            let known = state.items.iter().position(|item| item.id == progress.id);
            if progress.step.is_finished() {
                progress.finished_at = known
                    .and_then(|index| state.items[index].finished_at)
                    .or_else(|| Some(now()));
            }
            match known {
                Some(index) => state.items[index] = progress.clone(),
                None => state.items.push(progress.clone()),
            }
            state.drop_old_finished();
            state.title()
        };
        let mut last = self.last.lock().expect("never held across a panic");
        if *last != title {
            (self.show)(title.clone());
            *last = title;
        }
    }

    /// The last progress of every transfer, in the order each first appeared.
    pub fn snapshot(&self) -> Vec<TransferProgress> {
        self.state
            .lock()
            .expect("never held across a panic")
            .items
            .clone()
    }

    /// Removes the finished transfers and returns the highest `seq` stamped so far, which every one of them is at or below.
    pub fn clear_finished(&self) -> u64 {
        let mut state = self.state.lock().expect("never held across a panic");
        state.items.retain(|item| !item.step.is_finished());
        state.seq
    }
}

impl State {
    /// Drops the finished transfers beyond the most recent `KEPT_FINISHED`.
    fn drop_old_finished(&mut self) {
        let mut ended: Vec<u64> = self
            .items
            .iter()
            .filter(|item| item.step.is_finished())
            .map(|item| item.seq)
            .collect();
        if ended.len() > KEPT_FINISHED {
            ended.sort_unstable();
            let oldest_kept = ended[ended.len() - KEPT_FINISHED];
            self.items
                .retain(|item| !item.step.is_finished() || item.seq >= oldest_kept);
        }
    }

    /// The icon's title: the bytes done of every unfinished transfer over the bytes they expect, or `None` when none has a size yet.
    fn title(&self) -> Option<String> {
        let (done, expected) = self
            .items
            .iter()
            .filter(|item| !item.step.is_finished())
            .fold((0u128, 0u128), |(done, expected), item| {
                // Verifying has sent everything and has no byte progress of its own.
                let shown = if item.step == Step::Verifying {
                    item.total_bytes
                } else {
                    item.bytes
                };
                (done + shown as u128, expected + item.total_bytes as u128)
            });
        (expected > 0).then(|| format!("{}%", (done * 100 / expected).min(100)))
    }
}

/// The current time in seconds since the Unix epoch.
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}
