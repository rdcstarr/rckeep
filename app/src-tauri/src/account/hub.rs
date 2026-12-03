//! What this Mac's side of the account shares: the flow under way, what the last sync found, the timers and the doors to the outside.

use std::collections::HashSet;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::task::JoinHandle;

use super::client::Client;
use super::error::Error;
use super::session::Session;
use super::state::{AccountNotice, ApprovalRequest, NoticeKind};

/// The account service the app uses unless the owner names another.
pub const HOSTED: &str = "https://api.rckeep.com";

/// Emitted with `AccountState` when anything in it changed.
pub const ACCOUNT_EVENT: &str = "account://changed";

/// Emitted with `ApprovalRequest[]` when the waiting requests changed.
pub const APPROVALS_EVENT: &str = "account://approvals";

/// Emitted with `AccountStep` or `AccountError` when a wait started by `oauthStart` moves on by itself.
pub const OAUTH_EVENT: &str = "account://oauth";

/// Reaches an account service and checks its protocol.
pub type Connect = Arc<
    dyn Fn(String) -> Pin<Box<dyn Future<Output = Result<Client, Error>> + Send>> + Send + Sync,
>;

/// Receives every event the account emits, by name.
pub type Events = Arc<dyn Fn(&str, Value) + Send + Sync>;

/// Opens an address in the system browser.
pub type Browser = Arc<dyn Fn(&str) -> io::Result<()> + Send + Sync>;

/// How long each wait lasts; tests shorten them.
#[derive(Clone, Copy)]
pub struct Timing {
    /// How long the browser part waits for the owner.
    pub browser_wait: Duration,
    /// How long the first retry of an unreachable service waits; each next one waits twice as long.
    pub retry_base: Duration,
    /// The longest a retry waits.
    pub retry_cap: Duration,
    /// How often a change that waits for the transfers is tried again.
    pub idle_every: Duration,
    /// How often a new Mac asks whether its browser sign-in was approved.
    pub oauth_poll: Duration,
}

impl Default for Timing {
    /// The times the app runs with.
    fn default() -> Self {
        Self {
            browser_wait: Duration::from_secs(300),
            retry_base: Duration::from_secs(5),
            retry_cap: Duration::from_secs(300),
            idle_every: Duration::from_millis(500),
            oauth_poll: super::flows::POLL_INTERVAL,
        }
    }
}

/// A notice as the last sync found it, with what answering it needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// What it is about.
    pub kind: NoticeKind,
    /// The storage it is about.
    pub storage: uuid::Uuid,
    /// The bucket, when this Mac knows it.
    pub bucket: Option<String>,
    /// The revision that tells this notice from the next one of its kind.
    pub revision: u64,
}

impl Found {
    /// The id the screens dismiss it by.
    pub fn id(&self) -> String {
        format!("{}:{}:{}", self.kind.name(), self.storage, self.revision)
    }

    /// Whether this Mac's copy can be saved again over the account's.
    pub fn can_save_again(&self) -> bool {
        matches!(
            self.kind,
            NoticeKind::OldData | NoticeKind::ConflictingData | NoticeKind::Missing
        )
    }

    /// The notice as the screens read it.
    pub fn notice(&self) -> AccountNotice {
        AccountNotice {
            id: self.id(),
            kind: self.kind,
            bucket: self.bucket.clone(),
            can_save_again: self.can_save_again(),
        }
    }
}

/// The background work that belongs to one part of the account, so a second copy of it is never started.
#[derive(Default)]
pub struct Tasks {
    /// Tries the service again after it could not be reached.
    pub retry: Option<JoinHandle<()>>,
    /// Applies a change once the transfers have ended.
    pub idle: Option<JoinHandle<()>>,
}

/// What changes while the app runs and is not in the Keychain.
#[derive(Default)]
pub struct Inner {
    /// Whether the service has a Google client, once asked.
    pub google_available: Option<bool>,
    /// Whether the service has a GitHub client, once asked.
    pub github_available: Option<bool>,
    /// The service could not be reached the last time it was asked.
    pub offline: bool,
    /// The service refuses this version of the app.
    pub upgrade_required: bool,
    /// What the last sync found.
    pub found: Vec<Found>,
    /// The notices the owner dismissed.
    pub dismissed: HashSet<String>,
    /// The state the window has, emitted to it or read by it, so that only a change is emitted.
    pub last_state: Option<Value>,
    /// The approvals last emitted.
    pub last_approvals: Option<Vec<ApprovalRequest>>,
    /// Numbers the listings of the approvals and the commands that change them, in the order they began or ended.
    pub approvals_clock: u64,
    /// The number of the last answer or denial that was answered: a listing that began before it shows what is gone.
    pub approvals_changed_at: u64,
    /// The number of the newest listing that was taken, which an older one that answers later does not replace.
    pub approvals_newest: u64,
    /// The background work.
    pub tasks: Tasks,
    /// How many times the account was left (log out), so that a sync that began before cannot put anything back after.
    pub epoch: u64,
    /// The connection to the service last reached, so that polling does not ask its health every time.
    pub client: Option<(String, Client)>,
}

/// The browser a hub has until the app gives it one: none, so that nothing opens an address by accident.
fn no_browser(_address: &str) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "no browser was given",
    ))
}

/// Reaches the hosted or a self-hosted service with the system's trust and nobody else's.
fn connect_for_real(
    address: String,
) -> Pin<Box<dyn Future<Output = Result<Client, Error>> + Send>> {
    Box::pin(async move { Client::connect(&address).await })
}

/// The longest name the service accepts for a Mac, in characters.
const MAC_NAME_LIMIT: usize = 100;

/// The name the service shows for a Mac that has none it accepts.
const MAC_NAME_DEFAULT: &str = "Mac";

/// Whether the service's `CleanText` rule refuses the character: a control, format or private use character, or a noncharacter.
fn is_refused(c: char) -> bool {
    let code = c as u32;
    c.is_control()
        || matches!(
            code,
            0xAD | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x890..=0x891 | 0x8E2 | 0x180E
                | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F
                | 0xFEFF | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD | 0x13430..=0x1343F
                | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F
                | 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD
                | 0xFDD0..=0xFDEF
        )
        || code & 0xFFFE == 0xFFFE
}

/// A host name as the service accepts it: without the characters its text rule refuses, trimmed, at most 100 characters, `Mac` when nothing
/// is left. Unassigned code points are not recognised, as no table of them is at hand and a Mac's host name is ASCII in practice.
fn clean_mac_name(raw: &str) -> String {
    let kept: String = raw.chars().filter(|c| !is_refused(*c)).collect();
    let cut: String = kept.trim().chars().take(MAC_NAME_LIMIT).collect();
    match cut.trim() {
        "" => MAC_NAME_DEFAULT.to_string(),
        name => name.to_string(),
    }
}

/// This Mac's side of the account.
pub struct Hub {
    /// Reaches a service.
    pub(crate) connect: Connect,
    /// Receives the events.
    pub(crate) events: Events,
    /// Opens the browser.
    pub(crate) browser: Browser,
    /// This Mac's name as it was given, which `sent_name` makes fit for the service.
    pub(crate) mac_name: Arc<str>,
    /// The waits.
    pub(crate) timing: Timing,
    /// The flow under way.
    pub(crate) session: Session,
    /// One sync at a time.
    pub(crate) sync_gate: tokio::sync::Mutex<()>,
    /// Held while a state is computed, compared and emitted, so that the states leave in the order they were read.
    pub(crate) publishing: Mutex<()>,
    /// What changes while the app runs.
    pub(crate) inner: Mutex<Inner>,
}

impl Hub {
    /// The hub the app runs with: the real service, no listener for events and no browser until the app gives one.
    pub fn new() -> Self {
        Self {
            connect: Arc::new(connect_for_real),
            events: Arc::new(|_, _| {}),
            browser: Arc::new(no_browser),
            mac_name: tauri_plugin_os::hostname().into(),
            timing: Timing::default(),
            session: Session::default(),
            sync_gate: tokio::sync::Mutex::new(()),
            publishing: Mutex::new(()),
            inner: Mutex::new(Inner::default()),
        }
    }

    /// This Mac's name as every request sends it: the one it was given, cleaned for the service.
    pub(crate) fn sent_name(&self) -> String {
        clean_mac_name(&self.mac_name)
    }

    /// Locks what changes while the app runs.
    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().expect("never held across a panic")
    }

    /// Reaches the service at `server`, reusing the connection of the last call to it.
    pub(crate) async fn client(&self, server: &str) -> Result<Client, Error> {
        if let Some((address, client)) = &self.lock().client
            && address == server
        {
            return Ok(client.clone());
        }
        let client = (self.connect)(server.to_string()).await?;
        self.lock().client = Some((server.to_string(), client.clone()));
        Ok(client)
    }

    /// Reaches the service at `server` afresh, asking its health again.
    pub(crate) async fn fresh_client(&self, server: &str) -> Result<Client, Error> {
        self.lock().client = None;
        self.client(server).await
    }

    /// Forgets the connection and what was learnt from the service, when this Mac leaves it.
    pub(crate) fn forget_service(&self) {
        let mut inner = self.lock();
        inner.client = None;
        inner.google_available = None;
        inner.github_available = None;
        inner.offline = false;
        inner.upgrade_required = false;
        inner.found.clear();
        inner.dismissed.clear();
        inner.last_approvals = None;
        inner.epoch += 1;
        if let Some(task) = inner.tasks.retry.take() {
            task.abort();
        }
        if let Some(task) = inner.tasks.idle.take() {
            task.abort();
        }
    }

    /// Tells whoever listens that something changed.
    pub(crate) fn emit(&self, name: &str, payload: Value) {
        (self.events)(name, payload);
    }
}

impl Default for Hub {
    /// The hub the app runs with.
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_name_keeps_what_the_service_accepts() {
        for name in ["MacBook Pro", "Mac-ul Ștefaniei", "花子のMac", "Ana's 💻"] {
            assert_eq!(clean_mac_name(name), name);
        }
    }

    #[test]
    fn a_host_name_loses_what_the_service_refuses() {
        for (name, kept) in [
            ("Ana\u{7}'s\tMac\r\n", "Ana'sMac"),
            // The joiner of an emoji is a format character, and the emoji falls apart without it.
            ("\u{1F468}\u{200D}\u{1F4BB}", "\u{1F468}\u{1F4BB}"),
            ("A\u{202E}B\u{FEFF}C\u{AD}D\u{2066}E\u{E0020}F", "ABCDEF"),
            ("A\u{E000}B\u{10FFFF}C\u{FDD0}D", "ABCD"),
            ("  Mac  ", "Mac"),
        ] {
            assert_eq!(clean_mac_name(name), kept, "{name:?}");
        }
    }

    #[test]
    fn a_host_name_is_cut_to_a_hundred_characters_and_never_inside_one() {
        assert_eq!(clean_mac_name(&"é".repeat(100)), "é".repeat(100));
        assert_eq!(clean_mac_name(&"é".repeat(101)), "é".repeat(100));
        assert_eq!(
            clean_mac_name(&"\u{1F4BB}".repeat(300)).chars().count(),
            100
        );
        // A space left at the end by the cut is trimmed too.
        let name = format!("{} tail", "a".repeat(99));
        assert_eq!(clean_mac_name(&name), "a".repeat(99));
    }

    #[test]
    fn a_host_name_with_nothing_left_is_the_default() {
        for name in ["", "   ", "\u{200B}\u{200D}", "\u{7}\n"] {
            assert_eq!(clean_mac_name(name), "Mac", "{name:?}");
        }
    }
}
