//! The one flow under way (register, sign in, recover or a browser sign-in): held in memory only and wiped when it ends or is cancelled.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;
use zeroize::Zeroizing;

use super::client::Client;
use super::flows::{NewAccount, PendingLogin, PendingRecovery, RecoveredAccount};
use super::provider::Provider;
use super::wire::{Challenge, ChallengeSecret, Grant, Handle};

/// A mailed code is awaited to create an account.
pub struct RegisterCode {
    /// The service the code is asked of.
    pub client: Client,
    /// The address the code went to.
    pub email: String,
    /// The password the account will open with, or none for an account made with a browser sign-in.
    pub password: Option<Zeroizing<String>>,
    /// What the code is asked against.
    pub handle: Handle,
    /// The provider whose sign-in the handle came from, so the account joins that identity; none for a password sign-up.
    pub provider: Option<Provider>,
}

/// The account is made and its words are shown; three of them are awaited before it is created.
pub struct RegisterWords {
    /// The service the account is created on.
    pub client: Client,
    /// The address of the account.
    pub email: String,
    /// The grant that lets the account be created.
    pub grant: Grant,
    /// The account as it will be sent, built once so that pressing again sends the same bytes.
    pub account: NewAccount,
    /// The 24 words that were shown.
    pub words: Zeroizing<Vec<String>>,
    /// Whether the account opens with a password too.
    pub has_password: bool,
    /// The provider whose identity made the grant, which the account joins; none for a password sign-up.
    pub provider: Option<Provider>,
}

/// A mailed code is awaited to sign in.
pub struct SignInCode {
    /// The service the code is asked of.
    pub client: Client,
    /// The address signing in.
    pub email: String,
    /// The password, kept to ask for another code.
    pub password: Zeroizing<String>,
    /// The sign-in the code is asked against.
    pub pending: PendingLogin,
}

/// A mailed code is awaited to recover.
pub struct RecoverCode {
    /// The service the code is asked of.
    pub client: Client,
    /// The address recovering.
    pub email: String,
    /// The 24 words, kept to ask for another code.
    pub words: Zeroizing<String>,
    /// The recovery the code is asked against.
    pub pending: PendingRecovery,
}

/// The words and the code were right; the new password is awaited.
pub struct RecoverPassword {
    /// The service the password is set on.
    pub client: Client,
    /// The address recovering.
    pub email: String,
    /// The 24 words, which stay with the account.
    pub words: Zeroizing<String>,
    /// The account, opened with the words.
    pub recovered: RecoveredAccount,
}

/// A browser sign-in waits for a signed-in Mac to approve it, or for the 24 words.
pub struct OAuthWaiting {
    /// The provider that was signed in with.
    pub provider: Provider,
    /// The service asked.
    pub client: Client,
    /// The sign-in attempt.
    pub challenge: Challenge,
    /// What proves that this Mac started it.
    pub secret: ChallengeSecret,
    /// Tells the background wait that the flow is over, so it stops asking once the request it has out has come back.
    stop: Option<Arc<AtomicBool>>,
    /// Whether the 24 words are being tried, which is why the challenge may stop being there.
    pub claimed: bool,
    /// Whether the request ended without this Mac: denied, expired, failed, or used up.
    pub ended: bool,
    /// Whether the poll found the request gone while the 24 words were being tried, so that the try's own answer is not the whole story.
    pub gone_meanwhile: bool,
}

impl OAuthWaiting {
    /// A wait for `provider`'s sign-in whose background task is told through `stop` when the flow ends.
    pub fn new(
        provider: Provider,
        client: Client,
        challenge: Challenge,
        secret: ChallengeSecret,
        stop: Arc<AtomicBool>,
    ) -> Self {
        Self {
            provider,
            client,
            challenge,
            secret,
            stop: Some(stop),
            claimed: false,
            ended: false,
            gone_meanwhile: false,
        }
    }

    /// Lets the background task outlive the flow, for the task that is itself finishing it.
    pub fn disarm(&mut self) {
        self.stop = None;
    }
}

impl Drop for OAuthWaiting {
    /// Tells the background wait to stop; a request it has out is not cut short.
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::SeqCst);
        }
    }
}

/// Where the flow under way stands, and everything it holds.
pub enum Flow {
    /// The browser is open and the listener waits.
    Browser,
    /// A mailed code is awaited to create an account.
    RegisterCode(Box<RegisterCode>),
    /// The words are shown and three of them are awaited.
    RegisterWords(Box<RegisterWords>),
    /// A mailed code is awaited to sign in.
    SignInCode(Box<SignInCode>),
    /// A mailed code is awaited to recover.
    RecoverCode(Box<RecoverCode>),
    /// The new password is awaited.
    RecoverPassword(Box<RecoverPassword>),
    /// A browser sign-in awaits approval.
    OAuthWaiting(Box<OAuthWaiting>),
}

/// What the session holds under one lock.
#[derive(Default)]
struct Slot {
    /// Grows with every start and every cancel, so an operation that was overtaken can tell.
    generation: u64,
    /// The flow, or none while an operation has it out or nothing is under way.
    flow: Option<Flow>,
    /// Ends a browser wait that is under way.
    browser: Option<Arc<Notify>>,
}

/// The flow under way: at most one, and a new start or a cancel ends the one before.
#[derive(Default)]
pub struct Session {
    slot: Mutex<Slot>,
}

impl Session {
    /// Ends the flow under way and starts a new one, whose operations carry the returned ticket.
    pub fn begin(&self) -> u64 {
        let mut slot = self.slot.lock().expect("never held across a panic");
        Self::clear(&mut slot);
        slot.generation
    }

    /// Like `begin`, for a browser wait that `cancel` must be able to end.
    pub fn begin_browser(&self) -> (u64, Arc<Notify>) {
        let mut slot = self.slot.lock().expect("never held across a panic");
        Self::clear(&mut slot);
        let cancel = Arc::new(Notify::new());
        slot.flow = Some(Flow::Browser);
        slot.browser = Some(cancel.clone());
        (slot.generation, cancel)
    }

    /// Wipes whatever is held and moves to the next generation.
    fn clear(slot: &mut Slot) {
        slot.generation += 1;
        slot.flow = None;
        if let Some(browser) = slot.browser.take() {
            browser.notify_one();
        }
    }

    /// Leaves the flow under way and forgets everything it held.
    pub fn cancel(&self) {
        Self::clear(&mut self.slot.lock().expect("never held across a panic"));
    }

    /// Whether nothing has started or cancelled a flow since `ticket` was given.
    pub fn is_current(&self, ticket: u64) -> bool {
        self.slot
            .lock()
            .expect("never held across a panic")
            .generation
            == ticket
    }

    /// Holds `flow` for the operation of `ticket`; false, wiping it, when another start or a cancel came first.
    pub fn install(&self, ticket: u64, flow: Flow) -> bool {
        let mut slot = self.slot.lock().expect("never held across a panic");
        if slot.generation != ticket {
            return false;
        }
        slot.browser = None;
        slot.flow = Some(flow);
        true
    }

    /// Takes the flow out when `wanted` says it is the one a command is for; any other stays.
    pub fn take(&self, wanted: impl Fn(&Flow) -> bool) -> Option<(u64, Flow)> {
        let mut slot = self.slot.lock().expect("never held across a panic");
        if slot.flow.as_ref().is_some_and(wanted) {
            slot.flow.take().map(|flow| (slot.generation, flow))
        } else {
            None
        }
    }

    /// Takes the flow out when it is the one of `ticket` and `wanted` says it is the one a command is for.
    pub fn take_with(&self, ticket: u64, wanted: impl Fn(&Flow) -> bool) -> Option<Flow> {
        let mut slot = self.slot.lock().expect("never held across a panic");
        if slot.generation == ticket && slot.flow.as_ref().is_some_and(wanted) {
            slot.flow.take()
        } else {
            None
        }
    }

    /// Changes the browser sign-in wait that is held, when it is the one of `ticket` (or any, with none), and returns what the change says.
    pub fn update_waiting<T>(
        &self,
        ticket: Option<u64>,
        change: impl FnOnce(&mut OAuthWaiting) -> T,
    ) -> Option<(u64, T)> {
        let mut slot = self.slot.lock().expect("never held across a panic");
        let generation = slot.generation;
        if ticket.is_some_and(|ticket| ticket != generation) {
            return None;
        }
        match slot.flow.as_mut() {
            Some(Flow::OAuthWaiting(waiting)) => Some((generation, change(waiting))),
            _ => None,
        }
    }

    /// Reads from the flow without taking it, when `read` has something to say about it.
    pub fn peek<T>(&self, read: impl Fn(&Flow) -> Option<T>) -> Option<(u64, T)> {
        let slot = self.slot.lock().expect("never held across a panic");
        slot.flow
            .as_ref()
            .and_then(read)
            .map(|value| (slot.generation, value))
    }
}
