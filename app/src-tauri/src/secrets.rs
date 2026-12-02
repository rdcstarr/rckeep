//! The one Keychain item that holds the account, the connection and the recovery text.

use std::sync::Arc;

use keyring::Entry;

use crate::storages::{Item, ItemError, Storage};

/// The Keychain service name of the item.
const SERVICE: &str = "Rckeep";

/// The Keychain account name of the item.
const ACCOUNT: &str = "connection";

/// A handle to the Keychain item; clones share the same item.
#[derive(Clone)]
pub struct Secrets {
    entry: Arc<Entry>,
}

impl Secrets {
    /// Opens the item in the platform store: the macOS Keychain, or the Secret Service on Linux.
    pub fn system() -> Result<Self, String> {
        Entry::new(SERVICE, ACCOUNT)
            .map(Self::with_entry)
            .map_err(|error| error.to_string())
    }

    /// Wraps an already built entry, which is how tests bring keyring's mock store.
    pub fn with_entry(entry: Entry) -> Self {
        Self {
            entry: Arc::new(entry),
        }
    }

    /// Reads the item, or `None` when this Mac has not saved anything yet.
    pub fn load(&self) -> Result<Option<Item>, String> {
        match self.entry.get_password() {
            Ok(json) => Item::parse(&json)
                .map(Some)
                .map_err(|error| error.to_string()),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Reads the storage this Mac is connected to, the first of the item.
    pub fn storage(&self) -> Result<Option<Storage>, String> {
        Ok(self
            .load()?
            .and_then(|item| item.storages.into_iter().next()))
    }

    /// Deletes the item; an item that is not there is fine, and one written by a newer app is left alone.
    pub fn clear(&self) -> Result<(), String> {
        self.refuse_newer()?;
        match self.entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Replaces the item with `item` as version 2, unless a newer app wrote the one that is there; an empty one is deleted.
    pub fn save(&self, item: &Item) -> Result<(), String> {
        if item.is_empty() {
            return self.clear();
        }
        self.refuse_newer()?;
        self.entry
            .set_password(&item.to_json()?)
            .map_err(|error| error.to_string())
    }

    /// Changes the connected storage with `change` and saves the item, keeping its account and its other storages.
    pub fn update_storage(&self, change: impl FnOnce(&mut Storage)) -> Result<Storage, String> {
        let mut item = self.load()?.ok_or("no connection")?;
        let storage = item.storages.first_mut().ok_or("no connection")?;
        change(storage);
        let changed = storage.clone();
        self.save(&item)?;
        Ok(changed)
    }

    /// Changes the whole item with `change` and saves it in one write, so a crash leaves the old item or the new one and nothing between.
    ///
    /// `change` may refuse by returning an error, which leaves the item as it was; an item that is not there is an empty one.
    pub fn update_item<T>(
        &self,
        change: impl FnOnce(&mut Item) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut item = self.load()?.unwrap_or_default();
        let result = change(&mut item)?;
        self.save(&item)?;
        Ok(result)
    }

    /// Fails when the item is in a format this app does not know, so it is never overwritten or deleted.
    fn refuse_newer(&self) -> Result<(), String> {
        match self.entry.get_password() {
            Ok(json) => match Item::parse(&json) {
                Err(error @ ItemError::Unsupported(_)) => Err(error.to_string()),
                _ => Ok(()),
            },
            Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }
}
