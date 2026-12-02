//! Changes to the account's storage: the account's item is written first, and this Mac follows only when it took.

use super::client::Expect;
use super::error::Error;
use super::failure::AccountError;
use super::flows;
use super::hub::Found;
use super::keep;
use super::state::NoticeKind;
use super::sync::{open_offers, seal_storage};
use super::wire::Item as WireItem;
use crate::backend::{ACCOUNT_REQUIRED, Backend, SaveFailure};
use crate::connection::Connection;
use crate::storages::{Body, Item, Storage, content_hash, merge};

impl Backend {
    /// Adds `connection` as the account's storage: it is stored in the account and read back before this Mac saves it in `item`.
    ///
    /// Called under the lock that keeps the Keychain item and the transfers still. An account that holds a storage already
    /// answers `conflict`, and nothing is saved.
    pub(crate) async fn add_to_account(
        &self,
        item: &mut Item,
        connection: Connection,
    ) -> Result<(), SaveFailure> {
        let account = item.account.clone().ok_or(ACCOUNT_REQUIRED)?;
        let signed = keep::session(&account).ok_or(AccountError::new("session_ended"))?;
        let client = self.account.client(&account.server).await?;
        let mut storage = Storage::new(connection);
        // A new id has nothing before it in the account.
        storage.revision = 1;
        let sealed = seal_storage(&signed, &storage, storage.revision)?;
        match client.put_item(&signed.token, &sealed, Expect::New).await {
            Ok(_) => {}
            // The account keeps one storage, and another Mac added it first.
            Err(Error::StorageLimit) => return Err(AccountError::new("conflict").into()),
            Err(error) => {
                self.session_check_held(&account, &signed, &error);
                return Err(error.into());
            }
        }
        // Only what the service serves back, and this Mac can open, is the account's storage.
        let read = match client.vault(&signed.token).await {
            Ok(read) => read,
            Err(error) => {
                self.session_check_held(&account, &signed, &error);
                return Err(error.into());
            }
        };
        let sound = read.items.iter().any(|served| {
            served.id == sealed.id
                && served.ciphertext == sealed.ciphertext
                && open_offers(std::slice::from_ref(served), &signed)
                    .iter()
                    .any(|offer| {
                        matches!(&offer.body, Body::Storage { connection, recovery: None }
                            if *connection == storage.connection)
                    })
        });
        if !sound {
            return Err(AccountError::from(&Error::Malformed).into());
        }
        storage.hash = content_hash(&sealed.ciphertext);
        item.storages.push(storage);
        Ok(self.secrets.save(item)?)
    }

    /// Saves new keys for the account's storage of `item`: the account first, then the Keychain.
    ///
    /// Called under the lock that keeps the Keychain item and the transfers still. Another Mac's change
    /// comes back as `conflict` after it was taken in, so the screen shows the current values.
    pub(crate) async fn save_in_account(
        &self,
        item: &mut Item,
        connection: Connection,
    ) -> Result<(), SaveFailure> {
        let account = item
            .account
            .clone()
            .ok_or(AccountError::new("session_ended"))?;
        let signed = keep::session(&account).ok_or(AccountError::new("session_ended"))?;
        let client = self.account.client(&account.server).await?;
        let mut next = item.storages[0].clone();
        next.connection = connection;
        let revision = next.revision.saturating_add(1);
        let sealed = seal_storage(&signed, &next, revision)?;
        match client
            .put_item(&signed.token, &sealed, Expect::Revision(next.revision))
            .await
        {
            Ok(_) => {
                next.revision = revision;
                next.hash = content_hash(&sealed.ciphertext);
                item.storages[0] = next;
                Ok(self.secrets.save(item)?)
            }
            Err(Error::Conflict(current)) => {
                self.take_in_served(item, &signed, &current).await?;
                Err(AccountError::new("conflict").into())
            }
            Err(Error::SessionEnded) => {
                if let Some(held) = &mut item.account {
                    held.token = None;
                }
                let _ = self.secrets.save(item);
                self.publish();
                Err(AccountError::new("session_ended").into())
            }
            // The account no longer lists it: said as the account changing under this save, with the notice that tells why.
            Err(Error::NotFound) => {
                let missing = Found {
                    kind: NoticeKind::Missing,
                    storage: next.id,
                    bucket: Some(next.connection.bucket.clone()),
                    revision: next.revision,
                };
                {
                    let mut inner = self.account.lock();
                    let held = std::mem::take(&mut inner.found);
                    inner.found =
                        Self::without_repeats(std::iter::once(missing).chain(held).collect());
                }
                self.publish();
                Err(AccountError::new("conflict").into())
            }
            Err(error) => Err(AccountError::from(&error).into()),
        }
    }

    /// Takes in what the account serves of a storage after this Mac's own change lost to it, so the screens show the current values.
    ///
    /// Called under the lock that keeps the Keychain item and the transfers still, with the item the caller goes on with.
    pub(crate) async fn take_in_served(
        &self,
        item: &mut Item,
        signed: &flows::SignedIn,
        current: &WireItem,
    ) -> Result<(), SaveFailure> {
        let offers = open_offers(std::slice::from_ref(current), signed);
        let merged = merge(item.storages.clone(), item.removed.clone(), &offers);
        item.storages = merged.storages;
        item.removed = merged.removed;
        self.secrets.save(item)?;
        // What the account served says what it says, such as older data than this Mac's: it is shown, not dropped with the answer.
        let said: Vec<Found> = merged
            .notices
            .iter()
            .map(|notice| Self::found_of(notice, &item.storages, &offers))
            .collect();
        {
            let mut inner = self.account.lock();
            let held = std::mem::take(&mut inner.found);
            inner.found = Self::without_repeats(said.into_iter().chain(held).collect());
        }
        self.connection_changed().await?;
        self.publish();
        Ok(())
    }

    /// Like `take_in_served` for a caller that holds the lock of the Keychain item only: the change is applied when no transfer runs, and otherwise left to the next sync.
    pub(crate) async fn take_in_when_idle(&self, signed: &flows::SignedIn, current: &WireItem) {
        let _ = self
            .when_idle(crate::transfers::UPDATING, async {
                let mut item = self.secrets.load()?.unwrap_or_default();
                if !keep::holds(&item, signed) {
                    return Err("the account was left".to_string());
                }
                self.take_in_served(&mut item, signed, current)
                    .await
                    .map_err(|_| "not taken in".to_string())
            })
            .await;
    }

    /// Keeps the words that open the bucket: in the account's item first, then on this Mac.
    pub(crate) async fn keep_joined_words(
        &self,
        stored: &Storage,
        recovery: &str,
    ) -> Result<(), SaveFailure> {
        let item = self.secrets.load()?.unwrap_or_default();
        let account = item.account.ok_or(ACCOUNT_REQUIRED)?;
        let signed = keep::session(&account).ok_or(AccountError::new("session_ended"))?;
        let client = self.account.client(&account.server).await?;
        let mut next = stored.clone();
        next.recovery = Some(recovery.to_string());
        let revision = stored.revision.saturating_add(1);
        let sealed = seal_storage(&signed, &next, revision)?;
        if let Err(error) = client
            .put_item(&signed.token, &sealed, Expect::Revision(stored.revision))
            .await
        {
            if let Error::Conflict(current) = &error {
                self.take_in_when_idle(&signed, current).await;
            }
            // The lock of the Keychain item is held here, so the session is dropped under it and the lock is not taken again.
            self.session_check_held(&account, &signed, &error);
            return Err(error.into());
        }
        let hash = content_hash(&sealed.ciphertext);
        self.secrets.update_storage(|storage| {
            storage.replace_words(recovery.to_string());
            storage.revision = revision;
            storage.hash = hash;
        })?;
        Ok(())
    }
}
