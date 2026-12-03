//! The flows a screen calls: the keys of `keys.rs` joined to the calls of the client, with the slow derivations off the async threads.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use tokio::task::spawn_blocking;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::client::{Client, NewPassword};
use super::error::Error;
use super::provider::Provider;
use super::wire::{
    Challenge, ChallengeSecret, EndedReason, Grant, Item, ItemKind, Kdf, OAuthCode, OAuthResult,
    PhraseItem, RegisterRequest, Registered, Token,
};
use crate::keys::{
    AccountKey, ApprovalKeys, ApprovalWords, AuthKey, ItemContext, KdfParams, KeysError,
    PasswordKey, RecoveryPhrase, check_password, open_item, seal_item, unwrap_account_key,
    wrap_account_key,
};
use crate::storages::new_id;

/// How often a new Mac asks whether it was approved; waiting costs it nothing on the service.
pub const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// The longest a sign-in challenge lives, whatever the service says: the contract's ten minutes.
const MAX_LIFETIME: Duration = Duration::from_secs(600);

/// What a Mac holds once it is in an account, by whichever way it got in.
#[derive(Debug)]
pub struct SignedIn {
    /// This Mac's session.
    pub token: Token,
    /// The account's id.
    pub account_id: Uuid,
    /// The account key, opened on this Mac.
    pub account_key: AccountKey,
}

/// Stretches a password with Argon2id on a blocking thread, wiping the copy it needed.
async fn stretch_password(password: &str, params: KdfParams) -> Result<PasswordKey, Error> {
    let password = Zeroizing::new(password.to_owned());
    spawn_blocking(move || PasswordKey::derive(&password, &params))
        .await
        .map_err(|_| Error::Keys(KeysError::Derivation))?
        .map_err(Error::from)
}

/// Stretches the six words for one challenge on a blocking thread.
async fn stretch_approval(
    words: &ApprovalWords,
    challenge_id: &str,
    server: &str,
) -> Result<ApprovalKeys, Error> {
    let text = words.text();
    let challenge_id = challenge_id.to_owned();
    let server = server.to_owned();
    spawn_blocking(move || ApprovalWords::parse(&text)?.derive(&challenge_id, &server))
        .await
        .map_err(|_| Error::Keys(KeysError::Derivation))?
        .map_err(Error::from)
}

/// Looks up the account's parameters and stretches `password` with them into the key that proves it to this service.
pub async fn current_auth_key(
    client: &Client,
    email: &str,
    password: &str,
) -> Result<AuthKey, Error> {
    let params = lookup(client, email).await?;
    Ok(stretch_password(password, params)
        .await?
        .auth_key(client.server()))
}

/// Looks up the parameters of `email`, which writes nothing, so a lookup that was not heard back from changed nothing.
async fn lookup(client: &Client, email: &str) -> Result<KdfParams, Error> {
    match client.params(email).await {
        Err(Error::NoAnswer) => Err(Error::Unreachable),
        answer => Ok(answer?.params(client.server(), email)?),
    }
}

/// Reads the answer to a write that was sent: an answer that is no verdict leaves its outcome unknown.
fn after_write<T>(answer: Result<T, Error>) -> Result<T, Error> {
    match answer {
        Err(Error::Server | Error::Malformed) => Err(Error::NoAnswer),
        answer => answer,
    }
}

/// Seals the account's words as the content of its phrase item at `revision`.
pub fn seal_phrase(
    phrase: &RecoveryPhrase,
    account_key: &AccountKey,
    account_id: Uuid,
    item_id: Uuid,
    revision: u64,
) -> Result<Vec<u8>, Error> {
    let context = ItemContext {
        account_id,
        item_id,
        kind: ItemKind::Phrase.as_str(),
        revision,
    };
    Ok(seal_item(
        &account_key.item_key(),
        &context,
        phrase.text().as_bytes(),
    )?)
}

/// Opens a phrase item into the account's words.
pub fn open_phrase(
    item: &Item,
    account_key: &AccountKey,
    account_id: Uuid,
) -> Result<RecoveryPhrase, Error> {
    let context = ItemContext {
        account_id,
        item_id: item.id,
        kind: ItemKind::Phrase.as_str(),
        revision: item.revision,
    };
    let plain = open_item(&account_key.item_key(), &context, &item.ciphertext)?;
    let text = std::str::from_utf8(&plain).map_err(|_| Error::Malformed)?;
    Ok(RecoveryPhrase::parse(text)?)
}

/// Reads the account's words from its vault, which every signed-in Mac holds.
pub async fn load_phrase(client: &Client, session: &SignedIn) -> Result<RecoveryPhrase, Error> {
    let vault = client.vault(&session.token).await?;
    let item = vault
        .items
        .iter()
        .find(|item| item.kind == ItemKind::Phrase && !item.deleted)
        .ok_or(Error::NotFound)?;
    open_phrase(item, &session.account_key, session.account_id)
}

/// An account made on this Mac and not yet accepted by the service; it can be sent again unchanged.
pub struct NewAccount {
    /// The id the Mac made for the account.
    account_id: Uuid,
    /// The account key, made here and never sent.
    account_key: AccountKey,
    /// The 24 words that open the account.
    phrase: RecoveryPhrase,
    /// What the password adds, or nothing for an account made with a browser sign-in.
    password: Option<PasswordPart>,
    /// The key that proves the 24 words.
    rec_auth: AuthKey,
    /// The account key wrapped under the 24 words.
    recovery_slot: Vec<u8>,
    /// The id of the phrase item.
    phrase_item_id: Uuid,
    /// The phrase item, sealed once so that a repeat is the same request.
    phrase_ciphertext: Vec<u8>,
}

/// What a password adds to an account: its parameters, the key that proves it and the account key wrapped under it.
struct PasswordPart {
    /// The parameters the password is stretched with.
    kdf: Kdf,
    /// The key that proves the password.
    auth_key: AuthKey,
    /// The account key wrapped under the password.
    slot: Vec<u8>,
}

impl PasswordPart {
    /// Wraps the account key under a stretched password, and proves the password to `server`.
    fn new(
        key: &PasswordKey,
        server: &str,
        account_key: &AccountKey,
        account_id: Uuid,
    ) -> Result<Self, Error> {
        Ok(Self {
            kdf: Kdf::from(key.params()),
            auth_key: key.auth_key(server),
            slot: wrap_account_key(account_key, &key.wrap_key(), account_id)?,
        })
    }

    /// Stretches `password` for `email` at `server`, after checking that it meets the floor.
    async fn fresh(
        server: &str,
        email: &str,
        password: &str,
        account_key: &AccountKey,
        account_id: Uuid,
    ) -> Result<Self, Error> {
        check_password(password, email.trim())?;
        let params = KdfParams::for_new_password(server, email);
        let key = stretch_password(password, params).await?;
        Self::new(&key, server, account_key, account_id)
    }

    /// The parts as a request takes them.
    fn request(&self) -> NewPassword<'_> {
        NewPassword {
            kdf: self.kdf.clone(),
            auth_key: &self.auth_key,
            password_slot: &self.slot,
        }
    }
}

impl NewAccount {
    /// Makes an account at `server` that opens with `password` and, once, with `phrase`; the password must meet the floor.
    pub async fn with_password(
        server: &str,
        email: &str,
        password: &str,
        phrase: RecoveryPhrase,
    ) -> Result<Self, Error> {
        check_password(password, email.trim())?;
        let params = KdfParams::for_new_password(server, email);
        let key = stretch_password(password, params).await?;
        Self::build(server, phrase, Some(&key))
    }

    /// Makes an account at `server` that opens with its words only, as an account made with a browser sign-in does.
    pub fn without_password(server: &str, phrase: RecoveryPhrase) -> Result<Self, Error> {
        Self::build(server, phrase, None)
    }

    /// Makes the keys, the two slots and the phrase item.
    fn build(
        server: &str,
        phrase: RecoveryPhrase,
        password: Option<&PasswordKey>,
    ) -> Result<Self, Error> {
        let account_id = new_id();
        let account_key = AccountKey::generate()?;
        let password = password
            .map(|key| PasswordPart::new(key, server, &account_key, account_id))
            .transpose()?;
        let phrase_item_id = new_id();
        Ok(Self {
            rec_auth: phrase.auth_key(server),
            recovery_slot: wrap_account_key(&account_key, &phrase.wrap_key(), account_id)?,
            phrase_ciphertext: seal_phrase(&phrase, &account_key, account_id, phrase_item_id, 1)?,
            phrase_item_id,
            account_id,
            account_key,
            phrase,
            password,
        })
    }

    /// The id the account will have.
    pub fn account_id(&self) -> Uuid {
        self.account_id
    }

    /// Asks the service to create the account, trying once more when no answer came back, which the service answers as the first time.
    pub async fn submit(
        &self,
        client: &Client,
        grant: &Grant,
        mac_name: &str,
    ) -> Result<Registered, Error> {
        let request = RegisterRequest {
            grant,
            name: mac_name,
            account_id: self.account_id,
            kdf: self.password.as_ref().map(|part| part.kdf.clone()),
            auth_key: self.password.as_ref().map(|part| &part.auth_key),
            password_slot: self.password.as_ref().map(|part| part.slot.as_slice()),
            rec_auth: &self.rec_auth,
            recovery_slot: &self.recovery_slot,
            phrase_item: PhraseItem {
                id: self.phrase_item_id,
                revision: 1,
                ciphertext: &self.phrase_ciphertext,
            },
        };
        // A first answer that is no verdict is as good as none: the contract says that the very same request may be sent again.
        match after_write(client.register(&request).await) {
            Err(Error::NoAnswer) => match client.register(&request).await {
                // The first request may have created the account, so a repeat that settles nothing leaves it unknown.
                Err(
                    Error::Unreachable
                    | Error::Server
                    | Error::TooManyAttempts { .. }
                    | Error::Malformed
                    | Error::InvalidCertificate
                    | Error::RedirectRefused,
                ) => Err(Error::NoAnswer),
                answer => answer,
            },
            answer => answer,
        }
    }

    /// Turns the accepted account into this Mac's session and the words to keep with it.
    pub fn accepted(self, registered: Registered) -> Result<(SignedIn, RecoveryPhrase), Error> {
        if registered.account_id != self.account_id {
            return Err(Error::Malformed);
        }
        let session = SignedIn {
            token: registered.token,
            account_id: self.account_id,
            account_key: self.account_key,
        };
        Ok((session, self.phrase))
    }
}

/// A sign-in that proved the password and waits for the mailed code.
pub struct PendingLogin {
    /// The sign-in the code is asked against.
    challenge: Challenge,
    /// The stretched password, kept so that the slot can be opened without asking for it again.
    key: PasswordKey,
}

/// Stretches the password with the account's parameters and proves it; the service then mails the code.
pub async fn login(client: &Client, email: &str, password: &str) -> Result<PendingLogin, Error> {
    let params = client.params(email).await?.params(client.server(), email)?;
    let key = stretch_password(password, params).await?;
    let challenge = client.login(email, &key.auth_key(client.server())).await?;
    Ok(PendingLogin { challenge, key })
}

impl PendingLogin {
    /// Gives the mailed code, and opens the account key with the password; a wrong code may be tried again.
    pub async fn verify(
        &self,
        client: &Client,
        code: &str,
        mac_name: &str,
    ) -> Result<SignedIn, Error> {
        let answer = client.login_verify(&self.challenge, code, mac_name).await?;
        // The slot is bound to the parameters, so a service that swapped them could not have a slot that opens.
        if answer.kdf != Kdf::from(self.key.params()) {
            return Err(Error::Malformed);
        }
        let account_key = unwrap_account_key(
            answer.password_slot.as_bytes(),
            &self.key.wrap_key(),
            answer.account_id,
        )?;
        Ok(SignedIn {
            token: answer.token,
            account_id: answer.account_id,
            account_key,
        })
    }
}

/// A recovery that proved the 24 words and waits for the mailed code.
pub struct PendingRecovery {
    /// The recovery the code is asked against.
    challenge: Challenge,
    /// The words that were proved, which open the recovery slot.
    phrase: RecoveryPhrase,
}

/// Proves the 24 words typed as `words`; the service then mails the code.
pub async fn recover(client: &Client, email: &str, words: &str) -> Result<PendingRecovery, Error> {
    let phrase = RecoveryPhrase::parse(words)?;
    let challenge = client
        .recover(email, &phrase.auth_key(client.server()))
        .await?;
    Ok(PendingRecovery { challenge, phrase })
}

impl PendingRecovery {
    /// Gives the mailed code, and opens the account key with the words; a wrong code may be tried again.
    pub async fn verify(&self, client: &Client, code: &str) -> Result<RecoveredAccount, Error> {
        let answer = client.recover_verify(&self.challenge, code).await?;
        let account_key = unwrap_account_key(
            answer.recovery_slot.as_bytes(),
            &self.phrase.wrap_key(),
            answer.account_id,
        )?;
        Ok(RecoveredAccount {
            grant: answer.grant,
            account_id: answer.account_id,
            account_key,
        })
    }
}

/// An account opened with its words, which can set a new password once.
pub struct RecoveredAccount {
    /// The single-use grant that sets a new password.
    grant: Grant,
    /// The account's id.
    account_id: Uuid,
    /// The account key, opened with the words.
    account_key: AccountKey,
}

impl RecoveredAccount {
    /// Sets `password`, which must meet the floor, ending every other session, and signs this Mac in.
    pub async fn set_password(
        &self,
        client: &Client,
        email: &str,
        password: &str,
        mac_name: &str,
    ) -> Result<SignedIn, Error> {
        let part = PasswordPart::fresh(
            client.server(),
            email,
            password,
            &self.account_key,
            self.account_id,
        )
        .await?;
        let token = after_write(
            client
                .reset_password(&self.grant, &part.request(), mac_name)
                .await,
        )?;
        Ok(SignedIn {
            token,
            account_id: self.account_id,
            account_key: AccountKey::from_bytes(*self.account_key.as_bytes()),
        })
    }
}

/// Changes the password of a signed-in account after proving the current one; returns the new session, as every other ends.
pub async fn change_password(
    client: &Client,
    session: &SignedIn,
    email: &str,
    current_password: &str,
    new_password: &str,
    mac_name: &str,
) -> Result<Token, Error> {
    let part = PasswordPart::fresh(
        client.server(),
        email,
        new_password,
        &session.account_key,
        session.account_id,
    )
    .await?;
    let current = current_auth_key(client, email, current_password).await?;
    after_write(
        client
            .change_password(&session.token, &current, &part.request(), mac_name)
            .await,
    )
}

/// Answers a new Mac's approval with the six words typed here, wrapping the account key under them.
pub async fn approve(
    client: &Client,
    session: &SignedIn,
    approval: &super::wire::Approval,
    words: &ApprovalWords,
) -> Result<(), Error> {
    let keys = stretch_approval(words, &approval.id, client.server()).await?;
    let ciphertext = wrap_account_key(&session.account_key, &keys.wrap, session.account_id)?;
    let digest = Sha256::digest(keys.auth.as_bytes());
    let mut proof_hash = [0u8; 32];
    proof_hash.copy_from_slice(&digest);
    client
        .answer_approval(&session.token, approval, &ciphertext, &proof_hash)
        .await
}

/// What a new Mac learns each time it asks about its browser sign-in.
#[derive(Debug)]
pub enum Progress {
    /// Nobody has answered, or the last words did not match.
    Waiting {
        /// Whether the last words did not match.
        mismatch: bool,
        /// How many wrong answers are left.
        tries_left: u32,
    },
    /// A signed-in Mac approved it and this Mac holds the account key.
    Approved(SignedIn),
    /// It ended without an approval.
    Ended(EndedReason),
}

/// A new Mac that shows six words and asks whether a signed-in Mac approved them.
pub struct ApprovalWait {
    /// The provider whose sign-in is awaited.
    provider: Provider,
    /// The sign-in attempt whose approval is awaited.
    challenge: Challenge,
    /// What proves that this Mac started it.
    secret: ChallengeSecret,
    /// The keys the six words give for this challenge, stretched once.
    keys: ApprovalKeys,
    /// When the challenge is over, counted from when the words were stretched: a little after the service's own end, which it reports itself while it can be reached.
    deadline: Instant,
    /// Set when nobody awaits the answer any more: the wait stops asking, after the request it has out has come back.
    stop: Option<Arc<AtomicBool>>,
}

impl ApprovalWait {
    /// Stretches the six words shown for this challenge of `provider` at `server` once, so that every question only reuses the result.
    pub async fn new(
        provider: Provider,
        server: &str,
        challenge: Challenge,
        secret: ChallengeSecret,
        lifetime: Duration,
        words: &ApprovalWords,
    ) -> Result<Self, Error> {
        let keys = stretch_approval(words, challenge.as_str(), server).await?;
        Ok(Self {
            provider,
            challenge,
            secret,
            keys,
            // The service names the lifetime, so it is bounded before it is added to a clock that panics on overflow.
            deadline: Instant::now() + lifetime.min(MAX_LIFETIME),
            stop: None,
        })
    }

    /// Makes the wait stop asking once `stop` is set.
    pub fn stopped_by(mut self, stop: Arc<AtomicBool>) -> Self {
        self.stop = Some(stop);
        self
    }

    /// When the wait gives up on a service that cannot be reached: at most ten minutes after the words were stretched, whatever lifetime the service named.
    pub fn ends_at(&self) -> Instant {
        self.deadline
    }

    /// Asks once. A refusal other than waiting is final, and an approved answer is given out only once, so it is never asked again by itself.
    pub async fn poll(&self, client: &Client) -> Result<Progress, Error> {
        Ok(
            match client
                .oauth_result(
                    self.provider,
                    &self.challenge,
                    &self.secret,
                    &self.keys.auth,
                )
                .await?
            {
                OAuthResult::Waiting {
                    mismatch,
                    tries_left,
                } => Progress::Waiting {
                    mismatch,
                    tries_left,
                },
                OAuthResult::Ended { reason } => Progress::Ended(reason),
                OAuthResult::Approved {
                    ciphertext,
                    token,
                    account_id,
                } => Progress::Approved(SignedIn {
                    account_key: unwrap_account_key(
                        ciphertext.as_bytes(),
                        &self.keys.wrap,
                        account_id,
                    )?,
                    token,
                    account_id,
                }),
            },
        )
    }

    /// Asks every `interval` (`POLL_INTERVAL` in the app) until the answer is not waiting, telling `on_waiting` each time.
    ///
    /// A failure that may pass is asked through again (a `Retry-After` is waited for) until the challenge's lifetime is over, which ends as expired; a verdict stops it, and so does dropping the future.
    pub async fn until_settled(
        &self,
        client: &Client,
        interval: Duration,
        mut on_waiting: impl FnMut(bool, u32),
    ) -> Result<Progress, Error> {
        let stopped = || {
            self.stop
                .as_ref()
                .is_some_and(|stop| stop.load(Ordering::SeqCst))
        };
        // Nothing is asked once nobody awaits the answer, but a request that is out is let to come back.
        while !stopped() {
            let pause = match self.poll(client).await {
                Ok(Progress::Waiting {
                    mismatch,
                    tries_left,
                }) => {
                    on_waiting(mismatch, tries_left);
                    interval
                }
                Ok(settled) => return Ok(settled),
                Err(
                    Error::NoAnswer
                    | Error::Unreachable
                    | Error::Server
                    | Error::InvalidCertificate
                    | Error::RedirectRefused
                    | Error::Malformed
                    | Error::TooManyAttempts { retry_after: None },
                ) => interval,
                Err(Error::TooManyAttempts {
                    retry_after: Some(seconds),
                }) => interval.max(Duration::from_secs(seconds)),
                Err(verdict) => return Err(verdict),
            };
            let left = self.deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(Progress::Ended(EndedReason::Expired));
            }
            // Never sleep past the end of the challenge: the service may be the one that has gone quiet.
            tokio::time::sleep(pause.min(left)).await;
        }
        Ok(Progress::Waiting {
            mismatch: false,
            tries_left: 0,
        })
    }
}

/// Opens a `provider` challenge with the account's 24 words, without a mailed code.
pub async fn oauth_recover(
    client: &Client,
    provider: Provider,
    challenge: &Challenge,
    secret: &ChallengeSecret,
    words: &str,
) -> Result<SignedIn, Error> {
    let phrase = RecoveryPhrase::parse(words)?;
    let answer = client
        .oauth_recover(
            provider,
            challenge,
            secret,
            &phrase.auth_key(client.server()),
        )
        .await?;
    Ok(SignedIn {
        account_key: unwrap_account_key(
            answer.recovery_slot.as_bytes(),
            &phrase.wrap_key(),
            answer.account_id,
        )?,
        token: answer.token,
        account_id: answer.account_id,
    })
}

/// Connects the provider account of `exchange` to the account, proving the current password.
pub async fn connect_oauth(
    client: &Client,
    session: &SignedIn,
    email: &str,
    password: &str,
    exchange: &OAuthCode<'_>,
) -> Result<(), Error> {
    let current = current_auth_key(client, email, password).await?;
    client
        .connect_oauth(&session.token, &current, exchange)
        .await
}

/// Disconnects the `provider` account, proving the current password.
pub async fn disconnect_oauth(
    client: &Client,
    provider: Provider,
    session: &SignedIn,
    email: &str,
    password: &str,
) -> Result<(), Error> {
    let current = current_auth_key(client, email, password).await?;
    client
        .disconnect_oauth(provider, &session.token, &current)
        .await
}
