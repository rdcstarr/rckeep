//! Secrets on the clipboard: the recovery words and a generated passphrase are marked so that clipboard histories skip them, kept on this Mac,
//! and taken back after a minute and when the app quits, unless something else was copied meanwhile.
//!
//! The timing and the ownership of the copy live here and are tested against a fake pasteboard; the macOS pasteboard is in `native::appkit`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::{AppHandle, Runtime};

/// How long a secret stays on the clipboard.
pub const LIFETIME: Duration = Duration::from_secs(60);

/// The pasteboard of the system, as far as a secret needs it.
pub trait Pasteboard: Send + Sync {
    /// Replaces what is on the pasteboard with `text`, marked for no history and no other device, and returns the change count that left; `None` when it could not be written.
    fn write_secret(&self, text: &str) -> Option<isize>;

    /// The number that grows with every change of the pasteboard, `None` when it could not be read.
    fn change_count(&self) -> Option<isize>;

    /// Empties the pasteboard.
    fn clear(&self);
}

/// What the app put on the clipboard and has not taken back yet.
pub struct SecretClipboard {
    /// The system's pasteboard; `None` where the app has no such thing, which is a development build off macOS.
    pasteboard: Option<Arc<dyn Pasteboard>>,
    /// How long a copy stays.
    lifetime: Duration,
    /// The change count the last copy left, while it waits to be taken back.
    pending: Mutex<Option<isize>>,
}

impl SecretClipboard {
    /// A clipboard over `pasteboard` that takes a copy back after `lifetime`.
    pub fn new(pasteboard: Option<Arc<dyn Pasteboard>>, lifetime: Duration) -> Arc<Self> {
        Arc::new(Self {
            pasteboard,
            lifetime,
            pending: Mutex::new(None),
        })
    }

    /// The clipboard of this system: the macOS pasteboard, and none anywhere else.
    pub fn system<R: Runtime>(app: &AppHandle<R>) -> Arc<Self> {
        #[cfg(target_os = "macos")]
        let pasteboard: Option<Arc<dyn Pasteboard>> = Some(Arc::new(mac::General(app.clone())));
        #[cfg(not(target_os = "macos"))]
        let pasteboard: Option<Arc<dyn Pasteboard>> = {
            let _ = app;
            None
        };
        Self::new(pasteboard, LIFETIME)
    }

    /// Puts `text` on the clipboard as a secret and arranges for it to be taken back; false when this system has no pasteboard, so the caller copies as usual.
    ///
    /// It needs a Tokio runtime, where the minute is counted.
    pub fn copy(self: &Arc<Self>, text: &str) -> Result<bool, String> {
        let Some(pasteboard) = &self.pasteboard else {
            return Ok(false);
        };
        let count = pasteboard
            .write_secret(text)
            .ok_or("the clipboard could not be written")?;
        *self.pending.lock().expect("never held across a panic") = Some(count);
        let clipboard = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(clipboard.lifetime).await;
            // The pasteboard is asked on the main thread, which may be busy for a while.
            let _ = tokio::task::spawn_blocking(move || clipboard.take_back(Some(count))).await;
        });
        Ok(true)
    }

    /// Takes the secret back now if it is still there, which is what the app does when it quits.
    pub fn clear(&self) {
        self.take_back(None);
    }

    /// Empties the pasteboard when it still holds the copy that waits, and only that one: `only` names the copy a timer belongs to.
    fn take_back(&self, only: Option<isize>) {
        let Some(pasteboard) = &self.pasteboard else {
            return;
        };
        let count = {
            let mut pending = self.pending.lock().expect("never held across a panic");
            match *pending {
                Some(count) if only.is_none_or(|only| only == count) => pending.take(),
                _ => return,
            }
        };
        match pasteboard.change_count() {
            // Whatever was copied since has changed the count, and is not ours to remove.
            Some(now) if Some(now) == count => pasteboard.clear(),
            Some(_) => {}
            // Not known yet, so it waits for the next time it is asked, which is when the app quits.
            None => {
                let mut pending = self.pending.lock().expect("never held across a panic");
                *pending = pending.or(count);
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use tauri::{AppHandle, Runtime};

    use super::Pasteboard;
    use crate::native::appkit;

    /// The general pasteboard, reached on the main thread.
    pub struct General<R: Runtime>(pub AppHandle<R>);

    impl<R: Runtime> General<R> {
        /// Runs `job` on the main thread, directly when this already is it, and returns what it answered, however long that takes:
        /// a job that was given up on would still run, and put a secret on the pasteboard that nobody takes back.
        fn on_main<T: Send + 'static>(
            &self,
            job: impl FnOnce(objc2::MainThreadMarker) -> T + Send + 'static,
        ) -> Option<T> {
            if let Some(main) = objc2::MainThreadMarker::new() {
                return Some(job(main));
            }
            let (sender, answer) = std::sync::mpsc::channel();
            self.0
                .run_on_main_thread(move || {
                    if let Some(main) = objc2::MainThreadMarker::new() {
                        let _ = sender.send(job(main));
                    }
                })
                .ok()?;
            answer.recv().ok()
        }
    }

    impl<R: Runtime> Pasteboard for General<R> {
        /// Writes the secret through AppKit.
        fn write_secret(&self, text: &str) -> Option<isize> {
            let text = zeroize::Zeroizing::new(text.to_string());
            self.on_main(move |main| appkit::write_secret(main, &text))
                .flatten()
        }

        /// Reads the change count through AppKit.
        fn change_count(&self) -> Option<isize> {
            self.on_main(appkit::change_count)
        }

        /// Empties the pasteboard through AppKit.
        fn clear(&self) {
            let _ = self.on_main(appkit::clear);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a fake pasteboard holds.
    #[derive(Default)]
    struct Held {
        /// The text on it, if any.
        text: Option<String>,
        /// Whether it was written as a secret.
        secret: bool,
        /// How many times it has changed.
        changes: isize,
        /// Whether it does not say how many times, as when the main thread is gone.
        silent: bool,
    }

    /// A pasteboard that counts its changes like the real one.
    #[derive(Default)]
    struct Fake(Mutex<Held>);

    impl Fake {
        /// What another app copying `text` does.
        fn other_app_copies(&self, text: &str) {
            let mut held = self.0.lock().unwrap();
            held.changes += 1;
            held.text = Some(text.to_string());
            held.secret = false;
        }

        /// The text on the pasteboard.
        fn text(&self) -> Option<String> {
            self.0.lock().unwrap().text.clone()
        }
    }

    impl Pasteboard for Fake {
        /// Replaces the contents and remembers they are a secret.
        fn write_secret(&self, text: &str) -> Option<isize> {
            let mut held = self.0.lock().unwrap();
            held.changes += 1;
            held.text = Some(text.to_string());
            held.secret = true;
            Some(held.changes)
        }

        /// The number of changes so far.
        fn change_count(&self) -> Option<isize> {
            let held = self.0.lock().unwrap();
            (!held.silent).then_some(held.changes)
        }

        /// Empties it, which is a change too.
        fn clear(&self) {
            let mut held = self.0.lock().unwrap();
            held.changes += 1;
            held.text = None;
            held.secret = false;
        }
    }

    /// A clipboard over a fake pasteboard, with the real minute.
    fn clipboard() -> (Arc<SecretClipboard>, Arc<Fake>) {
        let fake = Arc::new(Fake::default());
        (SecretClipboard::new(Some(fake.clone()), LIFETIME), fake)
    }

    /// Lets `seconds` of the paused clock pass, and the timers that fall in them run.
    async fn wait(seconds: u64) {
        tokio::time::sleep(Duration::from_secs(seconds)).await;
        tokio::task::yield_now().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_secret_is_written_marked_and_pastes_as_plain_text_within_the_minute() {
        let (clipboard, fake) = clipboard();
        assert_eq!(clipboard.copy("alpha beta"), Ok(true));
        wait(59).await;
        assert_eq!(fake.text().as_deref(), Some("alpha beta"));
        assert!(fake.0.lock().unwrap().secret);
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_minute_with_nothing_else_copied_the_clipboard_is_empty() {
        let (clipboard, fake) = clipboard();
        clipboard.copy("alpha beta").unwrap();
        wait(61).await;
        assert_eq!(fake.text(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn something_else_copied_meanwhile_is_left_alone() {
        let (clipboard, fake) = clipboard();
        clipboard.copy("alpha beta").unwrap();
        wait(10).await;
        fake.other_app_copies("a shopping list");
        wait(60).await;
        assert_eq!(fake.text().as_deref(), Some("a shopping list"));
        clipboard.clear();
        assert_eq!(fake.text().as_deref(), Some("a shopping list"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_second_copy_replaces_the_pending_clear() {
        let (clipboard, fake) = clipboard();
        clipboard.copy("first").unwrap();
        wait(30).await;
        clipboard.copy("second").unwrap();
        // The first minute is over: its timer must not take the second copy.
        wait(40).await;
        assert_eq!(fake.text().as_deref(), Some("second"));
        // The second minute is over too: nothing is left.
        wait(30).await;
        assert_eq!(fake.text(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn quitting_takes_the_secret_back_and_leaves_a_later_copy_alone() {
        let (clipboard, fake) = clipboard();
        clipboard.copy("alpha beta").unwrap();
        clipboard.clear();
        assert_eq!(fake.text(), None);

        clipboard.copy("again").unwrap();
        fake.other_app_copies("later");
        clipboard.clear();
        assert_eq!(fake.text().as_deref(), Some("later"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_secret_already_taken_back_does_not_touch_what_comes_after() {
        let (clipboard, fake) = clipboard();
        clipboard.copy("alpha beta").unwrap();
        clipboard.clear();
        fake.other_app_copies("later");
        wait(61).await;
        assert_eq!(fake.text().as_deref(), Some("later"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_secret_that_could_not_be_looked_at_after_its_minute_is_taken_back_when_the_app_quits()
     {
        let (clipboard, fake) = clipboard();
        clipboard.copy("alpha beta").unwrap();
        fake.0.lock().unwrap().silent = true;
        wait(61).await;
        assert_eq!(fake.text().as_deref(), Some("alpha beta"));
        fake.0.lock().unwrap().silent = false;
        clipboard.clear();
        assert_eq!(fake.text(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn without_a_pasteboard_nothing_is_copied() {
        let clipboard = SecretClipboard::new(None, LIFETIME);
        assert_eq!(clipboard.copy("alpha beta"), Ok(false));
        clipboard.clear();
    }
}
