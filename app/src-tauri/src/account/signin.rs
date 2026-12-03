//! The commands that create an account, sign in and recover: each step of the flow under way, and how a finished one reaches the Keychain.

use zeroize::Zeroizing;

use super::error::Error;
use super::failure::AccountError;
use super::flows::{self, NewAccount, SignedIn};
use super::keep;
use super::provider::Provider;
use super::session::{Flow, RecoverCode, RecoverPassword, RegisterCode, RegisterWords, SignInCode};
use super::state::{AccountStep, Confirmed, Purpose};
use super::wire::{Vault, VaultAccount};
use crate::backend::Backend;
use crate::keys::{RecoveryPhrase, check_password};
use crate::vault::{Stage, WordAnswer};

/// How many different words of the account must be retyped before it is created.
const ASKED: usize = 3;

/// Which flow wants to start, which decides what an account already on this Mac allows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Start {
    /// Creating an account.
    Register,
    /// Signing in or recovering the account this Mac already holds, or any.
    Enter,
    /// Signing in with a provider in the browser, which names no address.
    OAuth,
    /// Forgot password, or setting one: also for a Mac that holds the account and is signed in.
    Recover,
}

/// What a finished flow tells about the account it opened.
pub(crate) struct Joined {
    /// The address of the account, or empty when this Mac was not told it.
    pub email: String,
    /// The account's 24 words, when this Mac already has them; otherwise they are read from the vault.
    pub words: Option<Zeroizing<String>>,
    /// Whether the account opens with a password too.
    pub has_password: bool,
    /// Whether a Google account is connected to it.
    pub google_connected: bool,
    /// Whether a GitHub account is connected to it.
    pub github_connected: bool,
    /// Whether the flow set the password just now, which ends the Google and GitHub connections of an account that had a password to replace.
    pub sets_password: bool,
}

/// Whether a failed step leaves the flow where it was, so that the same step can be pressed again.
fn retryable(error: &Error) -> bool {
    matches!(
        error,
        Error::InvalidCode
            | Error::TooManyAttempts { .. }
            | Error::Unreachable
            | Error::NoAnswer
            | Error::Server
            | Error::Malformed
            | Error::UpgradeRequired
            // A captive portal or a bad certificate passes with the network the Mac is on.
            | Error::RedirectRefused
            | Error::InvalidCertificate
    )
}

impl Backend {
    /// The service a flow of this kind talks to, after checking that this Mac may start it.
    pub(crate) fn start_server(&self, start: Start, email: &str) -> Result<String, AccountError> {
        let item = self.secrets.load().map_err(AccountError::keychain)?;
        let server = keep::server(item.as_ref());
        match item.and_then(|item| item.account) {
            None => Ok(server),
            // A Mac that holds its account may only enter that one, with the address it knows: signing in again
            // once its session ended, or recovering, which is also how a password is set where there is none.
            Some(account)
                if start != Start::Register
                    && (account.token.is_none() || start == Start::Recover)
                    && (start == Start::OAuth
                        || account.email.is_empty()
                        || account.email.eq_ignore_ascii_case(email.trim())) =>
            {
                Ok(server)
            }
            Some(_) => Err(AccountError::new("other")),
        }
    }

    /// Holds `flow` for the operation of `ticket`, or says the step is over when another start or a cancel came first.
    pub(crate) fn hold(&self, ticket: u64, flow: Flow) -> Result<(), AccountError> {
        if self.account.session.install(ticket, flow) {
            Ok(())
        } else {
            Err(AccountError::new("code_expired"))
        }
    }

    /// Leaves the flow under way and forgets everything it held.
    pub fn account_cancel(&self) {
        self.account.session.cancel();
    }

    /// Starts creating an account: the password is judged first, then a code is mailed.
    pub async fn account_register(
        &self,
        email: String,
        password: Zeroizing<String>,
    ) -> Result<AccountStep, AccountError> {
        let email = email.trim().to_string();
        let server = self.start_server(Start::Register, &email)?;
        check_password(&password, &email)?;
        let ticket = self.account.session.begin();
        let client = self.account.fresh_client(&server).await?;
        let handle = client.register_start(&email).await?;
        let server = client.server().to_string();
        self.hold(
            ticket,
            Flow::RegisterCode(Box::new(RegisterCode {
                client,
                email: email.clone(),
                password: Some(password),
                handle,
                provider: None,
            })),
        )?;
        Ok(AccountStep::Code {
            email,
            server,
            purpose: Purpose::Register,
            can_resend: true,
        })
    }

    /// Starts signing in: the password is proved, then a code is mailed.
    pub async fn account_sign_in(
        &self,
        email: String,
        password: Zeroizing<String>,
    ) -> Result<AccountStep, AccountError> {
        let email = email.trim().to_string();
        let server = self.start_server(Start::Enter, &email)?;
        let ticket = self.account.session.begin();
        let client = self.account.fresh_client(&server).await?;
        let pending = flows::login(&client, &email, &password).await?;
        let server = client.server().to_string();
        self.hold(
            ticket,
            Flow::SignInCode(Box::new(SignInCode {
                client,
                email: email.clone(),
                password,
                pending,
            })),
        )?;
        Ok(AccountStep::Code {
            email,
            server,
            purpose: Purpose::Login,
            can_resend: true,
        })
    }

    /// Starts recovering with the 24 words: they are proved, then a code is mailed.
    pub async fn account_recover(
        &self,
        email: String,
        words: Zeroizing<String>,
    ) -> Result<AccountStep, AccountError> {
        let email = email.trim().to_string();
        let server = self.start_server(Start::Recover, &email)?;
        // Read before anything is sent, so that words that are not words never leave this Mac.
        let phrase = RecoveryPhrase::parse(&words).map_err(AccountError::from)?;
        let text = phrase.text();
        let ticket = self.account.session.begin();
        let client = self.account.fresh_client(&server).await?;
        let pending = flows::recover(&client, &email, &text)
            .await
            .map_err(|error| AccountError::about_words(&error))?;
        let server = client.server().to_string();
        self.hold(
            ticket,
            Flow::RecoverCode(Box::new(RecoverCode {
                client,
                email: email.clone(),
                words: text,
                pending,
            })),
        )?;
        Ok(AccountStep::Code {
            email,
            server,
            purpose: Purpose::Recover,
            can_resend: true,
        })
    }

    /// Gives the mailed code of whichever flow is under way.
    pub async fn account_submit_code(&self, code: String) -> Result<AccountStep, AccountError> {
        let waiting = |flow: &Flow| {
            matches!(
                flow,
                Flow::RegisterCode(_) | Flow::SignInCode(_) | Flow::RecoverCode(_)
            )
        };
        let Some((ticket, flow)) = self.account.session.take(waiting) else {
            return Err(AccountError::new("code_expired"));
        };
        match flow {
            Flow::RegisterCode(state) => self.register_code(ticket, state, &code).await,
            Flow::SignInCode(state) => self.sign_in_code(ticket, state, &code).await,
            Flow::RecoverCode(state) => self.recover_code(ticket, state, &code).await,
            other => {
                self.account.session.install(ticket, other);
                Err(AccountError::new("code_expired"))
            }
        }
    }

    /// Turns the code of a registration into a grant, and shows the account's words once it is made.
    async fn register_code(
        &self,
        ticket: u64,
        state: Box<RegisterCode>,
        code: &str,
    ) -> Result<AccountStep, AccountError> {
        let granted = match state.client.register_verify(&state.handle, code).await {
            Ok(granted) => granted,
            Err(error) => {
                if retryable(&error) {
                    let _ = self.hold(ticket, Flow::RegisterCode(state));
                }
                return Err(error.into());
            }
        };
        let RegisterCode {
            client,
            email,
            password,
            provider,
            ..
        } = *state;
        let step = self
            .show_words(ticket, client, email, granted.grant, password, provider)
            .await?;
        Ok(step)
    }

    /// Makes the account's keys and words for a grant, holds them, and returns the step that shows the words.
    pub(crate) async fn show_words(
        &self,
        ticket: u64,
        client: super::client::Client,
        email: String,
        grant: super::wire::Grant,
        password: Option<Zeroizing<String>>,
        provider: Option<Provider>,
    ) -> Result<AccountStep, AccountError> {
        let phrase = RecoveryPhrase::generate().map_err(AccountError::from)?;
        let words = phrase.words();
        let has_password = password.is_some();
        let account = match &password {
            Some(password) => {
                NewAccount::with_password(client.server(), &email, password, phrase).await?
            }
            None => NewAccount::without_password(client.server(), phrase)?,
        };
        let step = AccountStep::Words {
            words: words.to_vec(),
        };
        self.hold(
            ticket,
            Flow::RegisterWords(Box::new(RegisterWords {
                client,
                email,
                grant,
                account,
                words,
                has_password,
                provider,
            })),
        )?;
        Ok(step)
    }

    /// Gives the mailed code of a sign-in, and opens the account on this Mac.
    async fn sign_in_code(
        &self,
        ticket: u64,
        state: Box<SignInCode>,
        code: &str,
    ) -> Result<AccountStep, AccountError> {
        let signed = match state
            .pending
            .verify(&state.client, code, &self.account.sent_name())
            .await
        {
            Ok(signed) => signed,
            Err(error) => {
                if retryable(&error) {
                    let _ = self.hold(ticket, Flow::SignInCode(state));
                }
                return Err(error.into());
            }
        };
        let SignInCode { client, email, .. } = *state;
        let joined = Joined {
            email,
            words: None,
            has_password: true,
            google_connected: false,
            github_connected: false,
            sets_password: false,
        };
        let stage = self
            .establish(&client, signed, joined, None, ticket)
            .await?;
        Ok(AccountStep::Done { stage })
    }

    /// Gives the mailed code of a recovery, and asks for the new password.
    async fn recover_code(
        &self,
        ticket: u64,
        state: Box<RecoverCode>,
        code: &str,
    ) -> Result<AccountStep, AccountError> {
        let recovered = match state.pending.verify(&state.client, code).await {
            Ok(recovered) => recovered,
            Err(error) => {
                if retryable(&error) {
                    let _ = self.hold(ticket, Flow::RecoverCode(state));
                }
                return Err(error.into());
            }
        };
        let RecoverCode {
            client,
            email,
            words,
            ..
        } = *state;
        self.hold(
            ticket,
            Flow::RecoverPassword(Box::new(RecoverPassword {
                client,
                email,
                words,
                recovered,
            })),
        )?;
        Ok(AccountStep::NewPassword)
    }

    /// Asks again for the code of whichever flow is under way.
    pub async fn account_resend_code(&self) -> Result<AccountStep, AccountError> {
        let waiting = |flow: &Flow| {
            matches!(
                flow,
                Flow::RegisterCode(_) | Flow::SignInCode(_) | Flow::RecoverCode(_)
            )
        };
        let Some((ticket, flow)) = self.account.session.take(waiting) else {
            return Err(AccountError::new("code_expired"));
        };
        let (flow, step) = match flow {
            Flow::RegisterCode(mut state) if state.provider.is_none() => {
                match state.client.register_start(&state.email).await {
                    Ok(handle) => state.handle = handle,
                    Err(error) => {
                        let _ = self.hold(ticket, Flow::RegisterCode(state));
                        return Err(error.into());
                    }
                }
                let step = AccountStep::Code {
                    email: state.email.clone(),
                    server: state.client.server().to_string(),
                    purpose: Purpose::Register,
                    can_resend: true,
                };
                (Flow::RegisterCode(state), step)
            }
            Flow::SignInCode(mut state) => {
                match flows::login(&state.client, &state.email, &state.password).await {
                    Ok(pending) => state.pending = pending,
                    Err(error) => {
                        let _ = self.hold(ticket, Flow::SignInCode(state));
                        return Err(error.into());
                    }
                }
                let step = AccountStep::Code {
                    email: state.email.clone(),
                    server: state.client.server().to_string(),
                    purpose: Purpose::Login,
                    can_resend: true,
                };
                (Flow::SignInCode(state), step)
            }
            Flow::RecoverCode(mut state) => {
                match flows::recover(&state.client, &state.email, &state.words).await {
                    Ok(pending) => state.pending = pending,
                    Err(error) => {
                        let _ = self.hold(ticket, Flow::RecoverCode(state));
                        return Err(AccountError::about_words(&error));
                    }
                }
                let step = AccountStep::Code {
                    email: state.email.clone(),
                    server: state.client.server().to_string(),
                    purpose: Purpose::Recover,
                    can_resend: true,
                };
                (Flow::RecoverCode(state), step)
            }
            // The code of a browser sign-up was mailed once and cannot be asked for again: the flow and that code stay as they were.
            other => {
                let _ = self.hold(ticket, other);
                return Err(AccountError::new("other"));
            }
        };
        self.hold(ticket, flow)?;
        Ok(step)
    }

    /// Checks the three words asked back, and only then creates the account.
    pub async fn account_confirm_words(
        &self,
        answers: Vec<WordAnswer>,
    ) -> Result<Confirmed, AccountError> {
        let Some((ticket, Flow::RegisterWords(state))) = self
            .account
            .session
            .take(|flow| matches!(flow, Flow::RegisterWords(_)))
        else {
            return Err(AccountError::new("code_expired"));
        };
        // The screen picks the words it asks for; at least three different ones must be right before anything is created.
        let mut asked: Vec<usize> = answers.iter().map(|answer| answer.index).collect();
        asked.sort_unstable();
        asked.dedup();
        let wrong: Vec<usize> = asked
            .iter()
            .copied()
            .filter(|&at| {
                !answers.iter().any(|answer| {
                    answer.index == at
                        && state
                            .words
                            .get(at)
                            .is_some_and(|word| *word == answer.word.trim().to_lowercase())
                })
            })
            .collect();
        if asked.len() < ASKED {
            self.hold(ticket, Flow::RegisterWords(state))?;
            return Err(AccountError::new("other"));
        }
        if !wrong.is_empty() {
            self.hold(ticket, Flow::RegisterWords(state))?;
            return Ok(Confirmed::Wrong(wrong));
        }
        let registered = match state
            .account
            .submit(&state.client, &state.grant, &self.account.sent_name())
            .await
        {
            Ok(registered) => registered,
            Err(error) => {
                // The request is kept as it was built, so pressing again sends the same bytes.
                if matches!(
                    error,
                    Error::NoAnswer
                        | Error::Unreachable
                        | Error::Server
                        | Error::TooManyAttempts { .. }
                        | Error::Malformed
                        | Error::RedirectRefused
                        | Error::InvalidCertificate
                ) {
                    let _ = self.hold(ticket, Flow::RegisterWords(state));
                }
                return Err(error.into());
            }
        };
        let RegisterWords {
            client,
            email,
            account,
            has_password,
            provider,
            ..
        } = *state;
        let (signed, phrase) = account.accepted(registered)?;
        let joined = Joined {
            email,
            words: Some(phrase.text()),
            has_password,
            google_connected: provider == Some(Provider::Google),
            github_connected: provider == Some(Provider::GitHub),
            sets_password: false,
        };
        // The account holds nothing but its words yet, so there is nothing to fetch.
        let made = Vault {
            account: VaultAccount {
                email: joined.email.clone(),
                has_password: joined.has_password,
                google: joined.google_connected,
                github: joined.github_connected,
            },
            items: Vec::new(),
        };
        let stage = self
            .establish(&client, signed, joined, Some(made), ticket)
            .await?;
        Ok(Confirmed::Yes(AccountStep::Done { stage }))
    }

    /// Sets the new password of a recovery, which ends every other session, and opens the account on this Mac.
    pub async fn account_finish_recovery(
        &self,
        password: Zeroizing<String>,
    ) -> Result<AccountStep, AccountError> {
        let Some((ticket, Flow::RecoverPassword(state))) = self
            .account
            .session
            .take(|flow| matches!(flow, Flow::RecoverPassword(_)))
        else {
            return Err(AccountError::new("code_expired"));
        };
        let signed = match state
            .recovered
            .set_password(
                &state.client,
                &state.email,
                &password,
                &self.account.sent_name(),
            )
            .await
        {
            Ok(signed) => signed,
            Err(error) => {
                // A password below the floor, or a service that was not reached, leaves the grant unused: try again.
                if matches!(
                    error,
                    Error::WeakPassword(_) | Error::Unreachable | Error::TooManyAttempts { .. }
                ) {
                    let _ = self.hold(ticket, Flow::RecoverPassword(state));
                }
                return Err(error.into());
            }
        };
        let RecoverPassword {
            client,
            email,
            words,
            ..
        } = *state;
        let joined = Joined {
            email,
            words: Some(words),
            has_password: true,
            google_connected: false,
            github_connected: false,
            sets_password: true,
        };
        let stage = self
            .establish(&client, signed, joined, None, ticket)
            .await?;
        Ok(AccountStep::Done { stage })
    }

    /// Writes the account part of the Keychain item for a session just made and syncs for the first time.
    ///
    /// The account part is written in one write, so a crash leaves the item as it was or complete.
    pub(crate) async fn establish(
        &self,
        client: &super::client::Client,
        signed: SignedIn,
        joined: Joined,
        prefetched: Option<Vault>,
        ticket: u64,
    ) -> Result<Stage, AccountError> {
        let (words, items) = match (joined.words, prefetched) {
            (Some(words), items) => (words, items),
            (None, items) => {
                let vault = match items {
                    Some(vault) => vault,
                    None => self.vault_of(client, &signed).await?,
                };
                let phrase = vault
                    .items
                    .iter()
                    .find(|item| item.kind == super::wire::ItemKind::Phrase && !item.deleted)
                    .ok_or(Error::NotFound)
                    .and_then(|item| {
                        flows::open_phrase(item, &signed.account_key, signed.account_id)
                    });
                match phrase {
                    Ok(phrase) => (phrase.text(), Some(vault)),
                    Err(error) => {
                        self.drop_session(client, &signed).await;
                        return Err(error.into());
                    }
                }
            }
        };
        let account = keep::account_of(
            client.server(),
            &joined.email,
            &signed,
            &words,
            joined.has_password,
            joined.google_connected,
            joined.github_connected,
        );
        let written = {
            let _flow = self.flow.lock().await;
            // The owner may have left or logged out while the service was asked: then nothing is written and the session this Mac
            // made is ended. Logging out ends the flow under this lock, so what is seen here is final.
            if !self.account.session.is_current(ticket) {
                drop(_flow);
                self.drop_session(client, &signed).await;
                return Err(AccountError::new("code_expired"));
            }
            self.secrets.update_item(|item| {
                // Only the account this Mac holds can be signed in to again.
                if let Some(held) = &item.account
                    && keep::account_id(held) != Some(signed.account_id)
                {
                    return Err("other".to_string());
                }
                let mut account = account;
                if account.email.is_empty()
                    && let Some(held) = &item.account
                {
                    account.email = held.email.clone();
                }
                if let Some(held) = &item.account {
                    // What this Mac already knows about the account is not lost by signing in another way.
                    account.has_password |= held.has_password;
                    // A password that replaces one ends the connections, which the Mac must not bring back; a first password leaves them.
                    let replaced = joined.sets_password && held.has_password;
                    account.google_connected |= held.google_connected && !replaced;
                    account.github_connected |= held.github_connected && !replaced;
                }
                item.account = Some(account);
                // The account remembers its server from here on.
                item.server = None;
                Ok(())
            })
        };
        if let Err(message) = written {
            self.drop_session(client, &signed).await;
            return Err(match message.as_str() {
                "other" => AccountError::new("other"),
                _ => AccountError::keychain(message),
            });
        }
        {
            let mut inner = self.account.lock();
            inner.offline = false;
            inner.upgrade_required = false;
        }
        // The first sync is best effort: the account is open on this Mac whether or not the service answers it.
        let _ = self.sync_with(items).await;
        self.publish();
        self.stage()
            .await
            .map_err(|message| AccountError::from_message(&message))
    }

    /// Ends a session this Mac made and cannot keep, best effort.
    async fn drop_session(&self, client: &super::client::Client, signed: &SignedIn) {
        let _ = client.logout(&signed.token).await;
    }

    /// Reads the account's items with a session that is not in the Keychain yet.
    async fn vault_of(
        &self,
        client: &super::client::Client,
        signed: &SignedIn,
    ) -> Result<Vault, AccountError> {
        match client.vault(&signed.token).await {
            Ok(vault) => Ok(vault),
            Err(error) => {
                self.drop_session(client, signed).await;
                Err(error.into())
            }
        }
    }
}
