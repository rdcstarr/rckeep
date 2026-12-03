//! What the owner does to the account once it is open on this Mac: its state, the service, the password, logging out and the notices.

use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::client::{Client, Expect};
use super::error::Error;
use super::failure::AccountError;
use super::flows;
use super::hub::{ACCOUNT_EVENT, Found, HOSTED};
use super::keep;
use super::provider::Provider;
use super::state::{AccountState, LoggedOut, NoticeKind};
use super::sync::seal_storage;
use crate::backend::Backend;
use crate::keys::{check_password, generate_passphrase};
use crate::storages::next_revision;
use crate::transfers::UPDATING;
use crate::vault::Stage;

/// What the service answered when it was asked for each provider's client.
struct Offers {
    /// The answer about Google.
    google: Result<Option<String>, Error>,
    /// The answer about GitHub; a service older than GitHub's sign-in refuses it.
    github: Result<Option<String>, Error>,
}

impl Offers {
    /// Asks `client` for both providers' clients at once.
    async fn ask(client: &Client) -> Self {
        let (google, github) = tokio::join!(
            client.oauth_client_id(Provider::Google),
            client.oauth_client_id(Provider::GitHub)
        );
        Self { google, github }
    }
}

impl Backend {
    /// The account as this Mac knows it, from the Keychain and from what the last call to the service found; it asks nothing.
    pub fn account_state(&self) -> Result<AccountState, AccountError> {
        let item = self.secrets.load().map_err(AccountError::keychain)?;
        let inner = self.account.lock();
        let account = item.as_ref().and_then(|item| item.account.as_ref());
        let server = keep::server(item.as_ref());
        let notices = inner
            .found
            .iter()
            .filter(|found| !inner.dismissed.contains(&found.id()))
            .map(Found::notice)
            .collect();
        Ok(AccountState {
            signed_in: account.is_some(),
            email: account
                .map(|account| account.email.clone())
                .filter(|email| !email.is_empty()),
            hosted_server: server == HOSTED,
            server,
            google_available: inner.google_available,
            github_available: inner.github_available,
            has_password: account.is_some_and(|account| account.has_password),
            google_connected: account.is_some_and(|account| account.google_connected),
            github_connected: account.is_some_and(|account| account.github_connected),
            sign_in_again: account.is_some_and(|account| account.token.is_none()),
            offline: inner.offline,
            upgrade_required: inner.upgrade_required,
            notices,
        })
    }

    /// The account's state for the window that asks, kept as what the window has, so that the next change is measured against it.
    pub fn account_state_for_the_window(&self) -> Result<AccountState, AccountError> {
        let _in_order = self
            .account
            .publishing
            .lock()
            .expect("never held across a panic");
        let state = self.account_state()?;
        self.account.lock().last_state = Some(json!(state));
        Ok(state)
    }

    /// Emits the state when it is not the one the window has; a Mac without an account says nothing before the window has asked.
    pub(crate) fn publish(&self) {
        let _in_order = self
            .account
            .publishing
            .lock()
            .expect("never held across a panic");
        let Ok(state) = self.account_state() else {
            return;
        };
        let value: Value = json!(state);
        let mut inner = self.account.lock();
        if inner.last_state.as_ref() == Some(&value) {
            return;
        }
        let silent = inner.last_state.is_none() && !state.signed_in;
        inner.last_state = Some(value.clone());
        drop(inner);
        if !silent {
            self.account.emit(ACCOUNT_EVENT, value);
        }
    }

    /// Uses another account service, or the hosted one; only while signed out.
    ///
    /// Another one is used only once it was reached and asked everything it is asked here, all at once and with the very
    /// connection that was checked: until then, and when it is refused, the one chosen before stays, shown and used.
    pub async fn account_set_server(
        &self,
        address: Option<String>,
    ) -> Result<AccountState, AccountError> {
        if self
            .secrets
            .load()
            .map_err(AccountError::keychain)?
            .is_some_and(|item| item.account.is_some())
        {
            return Err(AccountError::new("other"));
        }
        let (server, reached) = match address {
            Some(address) => {
                let client = (self.account.connect)(address.trim().to_string()).await?;
                (client.server().to_string(), Ok(client))
            }
            // The hosted service may be out of reach; the choice stands, and what is known of it is that it was not.
            None => {
                let reached = (self.account.connect)(HOSTED.to_string()).await;
                (HOSTED.to_string(), reached)
            }
        };
        let offers = match &reached {
            Ok(client) => Some(Offers::ask(client).await),
            Err(_) => None,
        };
        {
            let _flow = self.flow.lock().await;
            // Held from before the choice is kept, so that no answer of the server that is left is noted after it.
            let mut inner = self.account.lock();
            self.secrets
                .update_item(|item| {
                    // Signed in while the service was asked: the account's own server stays.
                    if item.account.is_some() {
                        return Err("other".to_string());
                    }
                    item.server = keep::choice(&server);
                    Ok(())
                })
                .map_err(|message| match message.as_str() {
                    "other" => AccountError::new("other"),
                    _ => AccountError::keychain(message),
                })?;
            // Another service is another answer: what the one that was left said, of Google and GitHub, of this version and of being reached, is not carried over.
            // A flow under way is with the server that was left, and the screens name the new one: it ends before it can take the lock.
            self.account.session.cancel();
            inner.google_available = None;
            inner.github_available = None;
            inner.upgrade_required = false;
            inner.offline = matches!(
                &reached,
                Err(Error::Unreachable | Error::NoAnswer | Error::Server)
            );
            inner.client = reached.ok().map(|client| (server.clone(), client));
        }
        if let Some(offers) = offers {
            self.note_offers(&server, offers);
        }
        self.publish();
        self.account_state()
    }

    /// The service this Mac uses, as the Keychain item says.
    fn server_chosen(&self) -> Result<String, AccountError> {
        let item = self.secrets.load().map_err(AccountError::keychain)?;
        Ok(keep::server(item.as_ref()))
    }

    /// Asks the service which providers it has, which the screens need to offer them; a failure leaves what was known.
    async fn learn_offers(&self) {
        let Ok(item) = self.secrets.load() else {
            return;
        };
        let server = keep::server(item.as_ref());
        if let Ok(client) = self.account.client(&server).await {
            self.note_offers(&server, Offers::ask(&client).await);
            self.publish();
        }
    }

    /// What is done at launch and whenever the window comes to the front: learn what the service offers, then sync.
    pub async fn account_refresh(&self) {
        self.learn_offers().await;
        let _ = self.sync_with(None).await;
    }

    /// Notes what `server` answered when it was asked for its clients: whether it has each, or that it refuses this version.
    fn note_offers(&self, server: &str, offers: Offers) {
        self.note(server, |inner| {
            for (answer, available) in [
                (offers.google, &mut inner.google_available),
                (offers.github, &mut inner.github_available),
            ] {
                match answer {
                    Ok(id) => *available = Some(id.is_some()),
                    Err(Error::UpgradeRequired) => inner.upgrade_required = true,
                    Err(_) => {}
                }
            }
        });
    }

    /// Writes something learnt from `server`, unless another one is used by now, about which it says nothing.
    fn note(&self, server: &str, change: impl FnOnce(&mut super::hub::Inner)) {
        let mut inner = self.account.lock();
        if self.server_chosen().is_ok_and(|chosen| chosen == server) {
            change(&mut inner);
        }
    }

    /// Asks the service now: the account's items when signed in, otherwise which providers it has.
    pub async fn account_sync_now(&self) -> Result<AccountState, AccountError> {
        let item = self.secrets.load().map_err(AccountError::keychain)?;
        match item.and_then(|item| item.account) {
            Some(_) => {
                // What the sync could not do is in the state it leaves.
                let _ = self.sync_with(None).await;
            }
            None => {
                let server = self.server_chosen()?;
                match self.account.client(&server).await {
                    Ok(client) => {
                        self.note(&server, |inner| inner.offline = false);
                        self.note_offers(&server, Offers::ask(&client).await);
                    }
                    Err(error) => {
                        let offline =
                            matches!(error, Error::Unreachable | Error::NoAnswer | Error::Server);
                        self.note(&server, |inner| inner.offline = offline);
                    }
                }
                self.publish();
            }
        }
        self.account_state()
    }

    /// Whether a password passes the floor for an email.
    pub fn account_check_password(&self, password: &str, email: &str) -> Option<&'static str> {
        check_password(password, email.trim())
            .err()
            .map(|weak| AccountError::from(weak).code)
    }

    /// A random passphrase that passes the floor for an email.
    pub fn account_generate_passphrase(&self, email: &str) -> Result<String, AccountError> {
        Ok(generate_passphrase(email.trim())?.to_string())
    }

    /// Changes the password after proving the current one; this Mac keeps its place and every other session ends.
    pub async fn account_change_password(
        &self,
        current: Zeroizing<String>,
        next: Zeroizing<String>,
    ) -> Result<AccountState, AccountError> {
        let (account, signed) = self.with_password()?;
        let client = self.account.client(&account.server).await?;
        match flows::change_password(
            &client,
            &signed,
            &account.email,
            &current,
            &next,
            &self.account.sent_name(),
        )
        .await
        {
            Ok(token) => {
                let _flow = self.flow.lock().await;
                self.secrets
                    .update_item(|item| {
                        if let Some(held) = &mut item.account
                            && keep::account_id(held) == Some(signed.account_id)
                        {
                            held.token = Some(token.as_str().to_string());
                            // The service ends the Google and GitHub connections with the old password.
                            held.google_connected = false;
                            held.github_connected = false;
                        }
                        Ok(())
                    })
                    .map_err(AccountError::keychain)?;
            }
            Err(error) => {
                self.session_check(&account, &signed, &error).await;
                return Err(error.into());
            }
        }
        self.publish();
        self.account_state()
    }

    /// The account and session of a Mac whose account can be proved with a password, or `password_needed`.
    pub(crate) fn with_password(
        &self,
    ) -> Result<(crate::storages::Account, flows::SignedIn), AccountError> {
        let Some((account, signed)) = self.held_session()? else {
            return Err(AccountError::new("session_ended"));
        };
        if !account.has_password || account.email.is_empty() {
            return Err(AccountError::new("password_needed"));
        }
        Ok((account, signed))
    }

    /// Drops the session when a call says it has ended.
    pub(crate) async fn session_check(
        &self,
        account: &crate::storages::Account,
        signed: &flows::SignedIn,
        error: &Error,
    ) {
        if matches!(error, Error::SessionEnded) {
            let _ = self.end_session(account, signed).await;
        }
    }

    /// Drops the session when a call says it has ended, for a caller that already holds the lock of the Keychain item.
    pub(crate) fn session_check_held(
        &self,
        account: &crate::storages::Account,
        signed: &flows::SignedIn,
        error: &Error,
    ) {
        if matches!(error, Error::SessionEnded) {
            let _ = self.end_session_held(account, signed);
        }
    }

    /// Ends the other Macs' sessions.
    pub async fn account_log_out_others(&self) -> Result<(), AccountError> {
        let Some((account, signed)) = self.held_session()? else {
            return Err(AccountError::new("session_ended"));
        };
        let client = self.account.client(&account.server).await?;
        match client.logout_others(&signed.token).await {
            Ok(()) => Ok(()),
            Err(error) => {
                self.session_check(&account, &signed, &error).await;
                Err(error.into())
            }
        }
    }

    /// Forgets the account on this Mac, with its storage and everything kept for it, and ends the session when the service can be told.
    ///
    /// Only the account's server stays, as the one Sign in uses next. Refused with `busy` while a transfer runs.
    pub async fn account_log_out(&self) -> Result<LoggedOut, AccountError> {
        let _flow = self.flow.lock().await;
        let ended = self
            .when_idle(UPDATING, async {
                let item = self.secrets.load()?;
                let Some(account) = item.and_then(|item| item.account) else {
                    return Err("no account".to_string());
                };
                let ended = match keep::session(&account) {
                    Some(signed) => match self.account.client(&account.server).await {
                        Ok(client) => matches!(
                            client.logout(&signed.token).await,
                            Ok(()) | Err(Error::SessionEnded)
                        ),
                        // The service could not be reached, so it was not told.
                        Err(_) => false,
                    },
                    // The session ended before: there is nothing left to tell the service.
                    None => true,
                };
                // The next sign-in is with the server this account is on, until the owner chooses another.
                self.forget_connection(keep::choice(&account.server))
                    .await?;
                // The account is gone from the Keychain, so what ran for it ends now.
                self.account.session.cancel();
                self.account.forget_service();
                Ok(ended)
            })
            .await
            .map_err(|message| match message.as_str() {
                "busy" | "updating" => AccountError::from_message(&message),
                "no account" => AccountError::new("other"),
                _ => AccountError::keychain(message),
            })?;
        self.publish();
        Ok(LoggedOut {
            session_ended: ended,
            stage: Stage::Connect,
        })
    }

    /// Remembers that the owner has seen a notice, until its condition changes.
    pub fn account_dismiss_notice(&self, id: &str) -> Result<AccountState, AccountError> {
        self.account.lock().dismissed.insert(id.to_string());
        self.publish();
        self.account_state()
    }

    /// Saves this Mac's copy of a storage again over the account's, as a version above both, after the service served older or other data.
    pub async fn account_save_again(&self, id: &str) -> Result<AccountState, AccountError> {
        let found = self
            .account
            .lock()
            .found
            .iter()
            .find(|found| found.id() == id && found.can_save_again())
            .cloned();
        // A notice that no longer holds says that the account changed under it: the current values are fetched.
        let Some(found) = found else {
            let _ = self.sync_with(None).await;
            return Err(AccountError::new("conflict"));
        };
        let (account, signed) = self
            .held_session()?
            .ok_or(AccountError::new("session_ended"))?;
        let client = self.account.client(&account.server).await?;
        let _flow = self.flow.lock().await;
        let item = self
            .secrets
            .load()
            .map_err(AccountError::keychain)?
            .unwrap_or_default();
        // The owner may have left this account while its service was being reached.
        if !keep::holds(&item, &signed) {
            return Err(AccountError::new("conflict"));
        }
        let storage = item
            .storages
            .iter()
            .find(|storage| storage.id == found.storage)
            .cloned()
            .ok_or(AccountError::new("conflict"))?;
        // What the notice was about is what is saved: a storage without its words, or of another bucket, would put something else over the account's.
        if storage.recovery.is_none()
            || found
                .bucket
                .as_deref()
                .is_some_and(|bucket| bucket != storage.connection.bucket)
        {
            return Err(AccountError::new("conflict"));
        }
        let (over, expect) = match found.kind {
            // The account lost the storage altogether: it is created again, above what this Mac holds.
            NoticeKind::Missing => (0, Expect::New),
            _ => (found.revision, Expect::Revision(found.revision)),
        };
        let revision = next_revision(&item.storages, &item.removed, storage.id, over);
        let sealed = seal_storage(&signed, &storage, revision)?;
        match client.put_item(&signed.token, &sealed, expect).await {
            Ok(_) => {}
            Err(error) => {
                if let Error::Conflict(current) = &error {
                    // Another Mac saved first: its values are taken in, and the warning that led here stays until a listing says otherwise.
                    self.take_in_when_idle(&signed, current).await;
                }
                self.session_check_held(&account, &signed, &error);
                return Err(error.into());
            }
        }
        let hash = crate::storages::content_hash(&sealed.ciphertext);
        self.secrets
            .update_item(|keychain| {
                if let Some(held) = keychain
                    .storages
                    .iter_mut()
                    .find(|held| held.id == storage.id)
                {
                    held.revision = revision;
                    held.hash = hash;
                }
                Ok(())
            })
            .map_err(AccountError::keychain)?;
        self.account.lock().found.retain(|held| held.id() != id);
        self.publish();
        self.account_state()
    }
}
