//! Keeping the Mac's copy and the account's items the same: fetch, merge, apply once idle, retry.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::error::Error;
use super::failure::AccountError;
use super::flows::SignedIn;
use super::hub::Found;
use super::keep;
use super::state::NoticeKind;
use super::wire::{Item, ItemKind, Vault, VaultAccount};
use crate::backend::{Backend, Words};
use crate::connection::Connection;
use crate::keys::{ItemContext, open_item, seal_item};
use crate::storages::{Account, Body, Notice, Offer, Storage, content_hash, merge};
use crate::transfers::UPDATING;

/// What a sync came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// There is no account with a session, so nothing was asked.
    Nothing,
    /// The account and this Mac agree, or now do.
    Done,
    /// A change waits for the transfers to end.
    Deferred,
}

/// The content of a storage item: the connection and the storage's own words.
#[derive(Serialize, Deserialize)]
struct Payload {
    /// The tested connection.
    #[serde(flatten)]
    connection: Connection,
    /// The words that open the archive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recovery: Option<String>,
}

/// The content of the item that removes a storage.
#[derive(Serialize, Deserialize)]
struct Tombstone {
    /// Always true; what matters is that it opened under the account key.
    removed: bool,
}

/// What identifies the connection a Mac works with: when it changes, the remotes must be defined again.
fn runtime_key(storage: Option<&Storage>) -> Option<(Uuid, &Connection, &Option<String>)> {
    storage.map(|storage| (storage.id, &storage.connection, &storage.recovery))
}

/// Seals the storage as the item at `revision`.
pub(crate) fn seal_storage(
    signed: &SignedIn,
    storage: &Storage,
    revision: u64,
) -> Result<Item, Error> {
    let payload = serde_json::to_vec(&Payload {
        connection: storage.connection.clone(),
        recovery: storage.recovery.clone(),
    })
    .map_err(|_| Error::Malformed)?;
    let context = ItemContext {
        account_id: signed.account_id,
        item_id: storage.id,
        kind: ItemKind::Storage.as_str(),
        revision,
    };
    Ok(Item {
        id: storage.id,
        kind: ItemKind::Storage,
        revision,
        deleted: false,
        ciphertext: seal_item(&signed.account_key.item_key(), &context, &payload)?,
    })
}

/// Opens the account's storage items; one that does not open is only reported as unreadable.
pub(crate) fn open_offers(items: &[Item], signed: &SignedIn) -> Vec<Offer> {
    items
        .iter()
        .filter(|item| item.kind == ItemKind::Storage)
        .map(|item| {
            let context = ItemContext {
                account_id: signed.account_id,
                item_id: item.id,
                kind: ItemKind::Storage.as_str(),
                revision: item.revision,
            };
            let opened = open_item(&signed.account_key.item_key(), &context, &item.ciphertext)
                .ok()
                .and_then(|plain| {
                    // A removal is a removal only when it says so under the key, and a storage only when it holds one.
                    if item.deleted {
                        serde_json::from_slice::<Tombstone>(&plain)
                            .ok()
                            .filter(|tombstone| tombstone.removed)
                            .map(|_| Body::Removed)
                    } else {
                        serde_json::from_slice::<Payload>(&plain)
                            .ok()
                            .map(|payload| Body::Storage {
                                connection: payload.connection,
                                recovery: payload.recovery,
                            })
                    }
                });
            Offer {
                id: item.id,
                revision: item.revision,
                hash: content_hash(&item.ciphertext),
                body: opened.unwrap_or(Body::Unreadable),
            }
        })
        .collect()
}

/// Whether a failure says the service is out of reach or failing, which is retried, and not that it refused something.
fn transient(error: &Error) -> bool {
    matches!(
        error,
        Error::Unreachable
            | Error::NoAnswer
            | Error::Server
            | Error::TooManyAttempts { .. }
            | Error::Malformed
            | Error::IncompatibleServer { .. }
            | Error::OtherAddress
            // A captive portal or a bad certificate in the way passes with the network the Mac is on.
            | Error::RedirectRefused
            | Error::InvalidCertificate
    )
}

impl Backend {
    /// The account this Mac holds and the session it has, or none when it holds no account or the session ended.
    pub(crate) fn held_session(&self) -> Result<Option<(Account, SignedIn)>, AccountError> {
        let item = self.secrets.load().map_err(AccountError::keychain)?;
        Ok(item
            .and_then(|item| item.account)
            .and_then(|account| keep::session(&account).map(|signed| (account, signed))))
    }

    /// Asks the service now and brings this Mac and the account together; the window being shown does the same.
    pub async fn sync_account(&self) -> Result<Outcome, AccountError> {
        self.sync_with(None).await
    }

    /// Syncs with the items already fetched, or fetches them; one at a time.
    pub(crate) async fn sync_with(
        &self,
        prefetched: Option<Vault>,
    ) -> Result<Outcome, AccountError> {
        let _gate = self.account.sync_gate.lock().await;
        let Some((account, signed)) = self.held_session()? else {
            return Ok(Outcome::Nothing);
        };
        let epoch = self.account.lock().epoch;
        let outcome = self.sync_held(&account, &signed, prefetched, epoch).await;
        // A sync that was running when the account was left puts nothing back: no notice, no flag, no timer.
        if self.account.lock().epoch == epoch {
            match &outcome {
                Ok(Outcome::Deferred) => self.when_idle_again(),
                Ok(_) => {
                    let mut inner = self.account.lock();
                    inner.offline = false;
                    inner.upgrade_required = false;
                }
                Err(error) => self.note_failure(&account, &signed, error).await,
            }
        }
        self.publish();
        outcome.map_err(AccountError::from)
    }

    /// Notes why a sync failed: an ended session is dropped, an old app is told, a service out of reach is tried again later.
    async fn note_failure(&self, account: &Account, signed: &SignedIn, error: &Error) {
        match error {
            Error::SessionEnded => {
                let _ = self.end_session(account, signed).await;
            }
            Error::UpgradeRequired => {
                self.account.lock().upgrade_required = true;
            }
            error if transient(error) => {
                self.account.lock().offline = true;
                self.retry_later();
            }
            _ => {}
        }
    }

    /// Fetches and merges, with the service's answers as far as they go.
    async fn sync_held(
        &self,
        account: &Account,
        signed: &SignedIn,
        prefetched: Option<Vault>,
        epoch: u64,
    ) -> Result<Outcome, Error> {
        let vault = match prefetched {
            Some(vault) => vault,
            None => {
                let client = self.account.client(&account.server).await?;
                client.vault(&signed.token).await?
            }
        };
        let offers = open_offers(&vault.items, signed);
        let found = match self.commit(signed, &vault.account, offers).await? {
            Committed::Deferred => return Ok(Outcome::Deferred),
            Committed::Stale => return Ok(Outcome::Nothing),
            Committed::Applied(found) => found,
        };
        let mut inner = self.account.lock();
        if inner.epoch != epoch {
            return Ok(Outcome::Nothing);
        }
        inner.found = found;
        Ok(Outcome::Done)
    }

    /// Merges what the account served into the Keychain item and, when a connection changed, redefines the remotes: all under the lock that keeps transfers from starting.
    async fn commit(
        &self,
        signed: &SignedIn,
        info: &VaultAccount,
        offers: Vec<Offer>,
    ) -> Result<Committed, Error> {
        let _flow = self.flow.lock().await;
        let Some(mut item) = self.secrets.load().ok().flatten() else {
            return Ok(Committed::Stale);
        };
        // A log out, another sign-in or a session that ended while the service was asked leaves nothing to merge into.
        if !keep::holds(&item, signed) {
            return Ok(Committed::Stale);
        }
        // What the service says of the account is kept first and alone: it holds whether or not a change must wait.
        if let Some(held) = &mut item.account
            && take_info(held, info)
        {
            self.secrets.save(&item).map_err(|_| Error::Keychain)?;
        }
        let before = item.to_json().map_err(|_| Error::Malformed)?;
        let first_before = item.storages.first().cloned();
        let merged = merge(item.storages.clone(), item.removed.clone(), &offers);
        let found = Self::without_repeats(
            merged
                .notices
                .iter()
                .map(|notice| Self::found_of(notice, &merged.storages, &offers))
                .collect(),
        );
        item.storages = merged.storages;
        item.removed = merged.removed;
        if item.to_json().map_err(|_| Error::Malformed)? == before {
            return Ok(Committed::Applied(found));
        }
        let runtime_changed =
            runtime_key(first_before.as_ref()) != runtime_key(item.storages.first());
        if !runtime_changed {
            self.secrets.save(&item).map_err(|_| Error::Keychain)?;
            return Ok(Committed::Applied(found));
        }
        let applied = self
            .when_idle(UPDATING, async {
                self.secrets.save(&item)?;
                self.connection_changed().await?;
                Ok::<(), String>(())
            })
            .await;
        match applied {
            Ok(()) => {
                // A storage that came in or changed is not something the state tells, so the screens are told it anyway.
                self.account.lock().last_state = None;
                Ok(Committed::Applied(found))
            }
            Err(message) if message == "busy" || message == UPDATING => Ok(Committed::Deferred),
            // The Keychain took the change and rclone did not take the remotes: they are defined again at the next use.
            Err(_) => Err(Error::Engine),
        }
    }

    /// The notices without the ones said twice, such as the other storage found by the merge and again by the service's refusal.
    pub(crate) fn without_repeats(found: Vec<Found>) -> Vec<Found> {
        let mut once: Vec<Found> = Vec::new();
        for notice in found {
            if !once
                .iter()
                .any(|held| held.kind == notice.kind && held.storage == notice.storage)
            {
                once.push(notice);
            }
        }
        once
    }

    /// Turns what the merge found into a notice, with the revision that tells it from the next one of its kind.
    pub(crate) fn found_of(notice: &Notice, storages: &[Storage], offers: &[Offer]) -> Found {
        let held = |id: Uuid| storages.iter().find(|storage| storage.id == id);
        let served = |id: Uuid| {
            offers
                .iter()
                .find(|offer| offer.id == id)
                .map_or(0, |offer| offer.revision)
        };
        let (kind, id, revision) = match *notice {
            Notice::OldData { id, served } => (NoticeKind::OldData, id, served),
            Notice::ConflictingData { id } => (NoticeKind::ConflictingData, id, served(id)),
            Notice::Unreadable { id } => (NoticeKind::Unreadable, id, served(id)),
            Notice::MissingFromAccount { id } => (
                NoticeKind::Missing,
                id,
                held(id).map_or(0, |storage| storage.revision),
            ),
        };
        Found {
            kind,
            storage: id,
            bucket: held(id).map(|storage| storage.connection.bucket.clone()),
            revision,
        }
    }

    /// Makes the running engine and the caches agree with a connection that changed, under the idle lock.
    ///
    /// The remotes are defined again for what the Keychain holds now, whenever the engine is up or the next time it is used;
    /// a definition that fails is the caller's to hear of.
    pub(crate) async fn connection_changed(&self) -> Result<(), String> {
        self.reset_words(Words::Unknown);
        self.markers_checked
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.zips.clear();
        self.manifests.clear();
        self.queue.clear_claims();
        *self.tested.lock().expect("never held across a panic") = None;
        self.clear_previews();
        let followed = self.connection_changed_under_engine().await;
        // A check that began before the remotes were defined asked the old ones, and what it found is not about this connection.
        self.reset_words(Words::Unknown);
        followed
    }

    /// Drops the session this Mac held, and nothing else, when the service says it ended.
    ///
    /// Takes the lock of the Keychain item itself, so it is for callers that do not hold it; `end_session_held` is for those that do.
    pub(crate) async fn end_session(
        &self,
        account: &Account,
        signed: &SignedIn,
    ) -> Result<(), AccountError> {
        let _flow = self.flow.lock().await;
        self.end_session_held(account, signed)
    }

    /// Drops the session like `end_session`, for a caller that already holds the lock of the Keychain item, which is never taken twice.
    pub(crate) fn end_session_held(
        &self,
        account: &Account,
        signed: &SignedIn,
    ) -> Result<(), AccountError> {
        self.secrets
            .update_item(|item| {
                if let Some(held) = &mut item.account
                    && keep::account_id(held) == keep::account_id(account)
                    && held.token.as_deref() == Some(signed.token.as_str())
                {
                    held.token = None;
                }
                Ok(())
            })
            .map_err(AccountError::keychain)?;
        self.publish();
        Ok(())
    }

    /// Tries the sync again, and again with longer waits, until the service answers.
    pub(crate) fn retry_later(&self) {
        let mut inner = self.account.lock();
        if inner
            .tasks
            .retry
            .as_ref()
            .is_some_and(|task| !task.is_finished())
        {
            return;
        }
        let backend = self.clone();
        let timing = self.account.timing;
        inner.tasks.retry = Some(tokio::spawn(async move {
            let mut wait = timing.retry_base;
            loop {
                tokio::time::sleep(wait).await;
                match backend.sync_with(None).await {
                    Err(error) if backend_offline(&error) => {
                        wait = (wait * 2).min(timing.retry_cap);
                    }
                    _ => return,
                }
            }
        }));
    }

    /// Tries a change that waits for the transfers again as soon as none is queued or running.
    pub(crate) fn when_idle_again(&self) {
        let mut inner = self.account.lock();
        if inner
            .tasks
            .idle
            .as_ref()
            .is_some_and(|task| !task.is_finished())
        {
            return;
        }
        let backend = self.clone();
        let every: Duration = self.account.timing.idle_every;
        inner.tasks.idle = Some(tokio::spawn(async move {
            loop {
                tokio::time::sleep(every).await;
                // Nothing is asked of the service while a transfer runs or an update is being installed, which is what the change waits for.
                let free = *backend.lock.lock().expect("never held across a panic")
                    == crate::transfers::Lock::Free;
                if !free || !backend.queue.is_empty() {
                    continue;
                }
                if !matches!(backend.sync_with(None).await, Ok(Outcome::Deferred)) {
                    return;
                }
            }
        }));
    }
}

/// Takes what the service says of the account into the account part, and says whether anything changed.
///
/// An address cannot change in Phase 1, so one that is known is never replaced, whatever the service names later.
fn take_info(held: &mut Account, info: &VaultAccount) -> bool {
    let mut changed = false;
    if held.has_password != info.has_password {
        held.has_password = info.has_password;
        changed = true;
    }
    if held.google_connected != info.google {
        held.google_connected = info.google;
        changed = true;
    }
    if held.github_connected != info.github {
        held.github_connected = info.github;
        changed = true;
    }
    if held.email.is_empty() && !info.email.is_empty() {
        held.email = info.email.clone();
        changed = true;
    }
    changed
}

/// Whether a failed sync says the service is out of reach, so that the retry goes on.
fn backend_offline(error: &AccountError) -> bool {
    matches!(
        error.code,
        "unreachable"
            | "no_answer"
            | "server_error"
            | "too_many_attempts"
            | "incompatible_server"
            | "other_address"
            | "redirect_refused"
            | "invalid_certificate"
    )
}

/// How a merge ended.
enum Committed {
    /// Nothing of this Mac's was changed in a way that needed the transfers to be idle, or it was changed; with what the owner is told.
    Applied(Vec<Found>),
    /// The change waits for the transfers.
    Deferred,
    /// The account this sync belonged to is gone.
    Stale,
}
