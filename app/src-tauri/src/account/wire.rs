//! The account API's requests and answers as the contract files show them: binary values are base64url without padding.

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use super::error::Error;
use super::provider::Provider;
use crate::keys::{AuthKey, KdfParams, MAX_ADDRESS};

/// Reads and writes bytes as base64url without padding, and refuses any other spelling.
pub(super) mod b64u {
    use super::*;

    /// Writes `bytes` as base64url without padding.
    pub fn serialize<S: Serializer, T: AsRef<[u8]> + ?Sized>(
        bytes: &T,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&URL_SAFE_NO_PAD.encode(bytes))
    }

    /// Reads base64url without padding, and refuses padding, other alphabets and non-canonical endings.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        URL_SAFE_NO_PAD.decode(text).map_err(D::Error::custom)
    }
}

/// Writes `bytes` as base64url without padding.
pub(super) fn b64u_text(bytes: impl AsRef<[u8]>) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Writes a proving key as base64url, through a buffer that is wiped afterwards.
fn serialize_key<S: Serializer>(key: &AuthKey, serializer: S) -> Result<S::Ok, S::Error> {
    let text = Zeroizing::new(URL_SAFE_NO_PAD.encode(key.as_bytes()));
    serializer.serialize_str(&text)
}

/// Writes a proving key.
pub(super) fn key<S: Serializer>(key: &&AuthKey, serializer: S) -> Result<S::Ok, S::Error> {
    serialize_key(key, serializer)
}

/// Writes an optional proving key; a missing one is skipped by the field, so only a present key arrives here.
pub(super) fn optional_key<S: Serializer>(
    key: &Option<&AuthKey>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match key {
        Some(key) => serialize_key(key, serializer),
        None => serializer.serialize_none(),
    }
}

/// Reads a member that must be there even when it is `null`, which `Option` alone would accept missing.
pub(super) fn present<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(deserializer)
}

/// Reads an email address and refuses one longer than an address can be.
fn address<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let text = String::deserialize(deserializer)?;
    if text.len() > MAX_ADDRESS {
        return Err(D::Error::custom("too long"));
    }
    Ok(text)
}

/// Wrapped or sealed bytes the service hands back; they are what an offline guess would be tried against, so they print nothing.
#[derive(Clone, PartialEq, Eq)]
pub struct Sealed(Vec<u8>);

impl Sealed {
    /// The bytes as they were served.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for Sealed {
    /// Names the type and its length, nothing of its content.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sealed")
            .field("len", &self.0.len())
            .finish()
    }
}

impl<'de> Deserialize<'de> for Sealed {
    /// Reads base64url without padding.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        b64u::deserialize(deserializer).map(Self)
    }
}

/// Defines an opaque text the service hands out and takes back; it wipes itself on drop and prints nothing.
macro_rules! opaque {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, PartialEq, Eq)]
        pub struct $name(String);

        impl $name {
            /// Takes text the service gave earlier, such as one kept in the Keychain.
            pub fn new(text: String) -> Self {
                Self(text)
            }

            /// The text exactly as the service wrote it.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl Drop for $name {
            /// Wipes the text.
            fn drop(&mut self) {
                self.0.zeroize();
            }
        }

        impl fmt::Debug for $name {
            /// Names the type and nothing of its content.
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($name)).finish_non_exhaustive()
            }
        }

        impl Serialize for $name {
            /// Writes the text as it is.
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            /// Reads a text and refuses an empty one.
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = String::deserialize(deserializer)?;
                if text.is_empty() {
                    return Err(D::Error::custom("empty"));
                }
                Ok(Self(text))
            }
        }
    };
}

opaque! {
    /// A Mac's session token, sent as a bearer.
    Token
}

opaque! {
    /// A single-use grant to register an account or to set its password.
    Grant
}

opaque! {
    /// What a registration code is asked against.
    Handle
}

opaque! {
    /// The id of a sign-in attempt, kept exactly as served because the approval words are bound to it.
    Challenge
}

opaque! {
    /// What proves that the Mac which started a browser sign-in is the one asking.
    ChallengeSecret
}

/// The Argon2id cost an account's password is stretched with; the salt is computed on the Mac and never sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kdf {
    /// The memory in KiB.
    pub m: u32,
    /// The passes.
    pub t: u32,
    /// The lanes.
    pub p: u32,
}

impl Kdf {
    /// The parameters of the password of `email` at `server`, checked against the compiled floor and ceiling, so a hostile server cannot ask for anything it likes.
    pub fn params(&self, server: &str, email: &str) -> Result<KdfParams, Error> {
        Ok(KdfParams::of_account(
            server, email, self.m, self.t, self.p,
        )?)
    }
}

impl From<&KdfParams> for Kdf {
    /// Names the cost as the service takes it.
    fn from(params: &KdfParams) -> Self {
        Self {
            m: params.m_kib(),
            t: params.t(),
            p: params.p(),
        }
    }
}

/// What an item holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    /// A storage's connection and words.
    Storage,
    /// The account's 24 words.
    Phrase,
}

impl ItemKind {
    /// The name the item's AAD is bound to.
    pub fn as_str(self) -> &'static str {
        match self {
            ItemKind::Storage => "storage",
            ItemKind::Phrase => "phrase",
        }
    }
}

/// One sealed item as the account keeps it.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct Item {
    /// The id the Mac made for it.
    pub id: Uuid,
    /// What it holds.
    pub kind: ItemKind,
    /// Its revision, which only grows.
    pub revision: u64,
    /// Whether it is a removal, which the service can see.
    pub deleted: bool,
    /// The sealed content.
    #[serde(with = "b64u")]
    pub ciphertext: Vec<u8>,
}

impl fmt::Debug for Item {
    /// Shows everything but the sealed bytes, whose length stands for them.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Item")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("revision", &self.revision)
            .field("deleted", &self.deleted)
            .field("ciphertext_len", &self.ciphertext.len())
            .finish()
    }
}

/// What the service reports about itself.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Health {
    /// The protocol number, which must be the compiled one.
    pub protocol: u32,
    /// The address the service says it is at, which its mails and browser sign-ins are made for; null when it has none.
    #[serde(deserialize_with = "present")]
    pub server: Option<String>,
    /// The deployed commit, or null when none was written.
    #[serde(deserialize_with = "present")]
    pub commit: Option<String>,
}

/// Whose account the vault belongs to and how it is signed in to, as the service says it with every listing.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct VaultAccount {
    /// The address the account was made with.
    #[serde(deserialize_with = "address")]
    pub email: String,
    /// Whether the account opens with a password too.
    pub has_password: bool,
    /// Whether a Google account is connected to it.
    pub google: bool,
    /// Whether a GitHub account is connected to it; a service older than GitHub's sign-in does not say.
    #[serde(default)]
    pub github: bool,
}

/// The account's items and what the service says of the account itself.
#[derive(Clone, Debug, Deserialize)]
pub struct Vault {
    /// Whose account it is.
    pub account: VaultAccount,
    /// The items, removals included.
    pub items: Vec<Item>,
}

/// The answer to creating an account: its id and the first session.
#[derive(Debug, Deserialize)]
pub struct Registered {
    /// The id the Mac named.
    pub account_id: Uuid,
    /// This Mac's session.
    pub token: Token,
}

/// The answer to the mailed code at sign-in: the session and what opens the key with the password.
#[derive(Debug, Deserialize)]
pub struct LoggedIn {
    /// This Mac's session.
    pub token: Token,
    /// The account's id, which the wrapped key is bound to.
    pub account_id: Uuid,
    /// The parameters the password was stretched with.
    pub kdf: Kdf,
    /// The account key wrapped under the password.
    pub password_slot: Sealed,
}

/// The answer to the mailed code at recovery: the recovery slot and the grant that sets a new password.
#[derive(Debug, Deserialize)]
pub struct Recovered {
    /// The account's id, which the wrapped key is bound to.
    pub account_id: Uuid,
    /// The account key wrapped under the 24 words.
    pub recovery_slot: Sealed,
    /// The single-use grant that sets a new password.
    pub grant: Grant,
    /// The seconds the grant lives.
    pub expires_in: u64,
}

/// A registration grant and the seconds it lives.
#[derive(Debug, Deserialize)]
pub struct Granted {
    /// The grant.
    pub grant: Grant,
    /// The seconds it lives.
    pub expires_in: u64,
}

/// Where a request of a new Mac stands, as the signed-in Macs are told until it expires.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalState {
    /// Nobody has answered, or the last words did not match.
    Waiting,
    /// A signed-in Mac answered and the new Mac has not taken it yet.
    Answered,
    /// It ended on its fifth wrong proof.
    Failed,
    /// The new Mac took the answer and is in; the request stays listed, emptied, until its time is up.
    Taken,
}

/// A new Mac waiting for a signed-in Mac to approve it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Approval {
    /// The challenge's id, kept as served: the six words are bound to this text.
    pub id: String,
    /// Where the request stands.
    pub state: ApprovalState,
    /// The new Mac's name.
    pub name: String,
    /// When it asked, as the service wrote it (RFC 3339).
    pub created_at: String,
    /// When the request ends, as the service wrote it (RFC 3339).
    pub expires_at: String,
    /// Whether the last words typed did not match.
    pub mismatch: bool,
    /// How many wrong answers are left.
    pub tries_left: u32,
    /// Whether this very session answered the request.
    pub answered_here: bool,
}

/// What the service made of a provider's code.
#[derive(Debug, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum OAuthOutcome {
    /// The identity is connected to an account: a challenge and its secret, which release nothing alone.
    Challenge {
        /// The challenge's id.
        challenge: Challenge,
        /// The secret only this Mac has.
        secret: ChallengeSecret,
        /// The seconds it lives.
        expires_in: u64,
    },
    /// The identity is new and its address may register: a grant to create the account with.
    Registration {
        /// The registration grant.
        grant: Grant,
        /// The address the provider vouched for.
        #[serde(deserialize_with = "address")]
        email: String,
    },
    /// The provider does not vouch for the address: a mailed code turns the handle into a grant.
    Pending {
        /// What the code is asked against.
        handle: Handle,
        /// The address the code went to.
        #[serde(deserialize_with = "address")]
        email: String,
    },
}

/// Why a browser sign-in ended without an approval.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndedReason {
    /// A signed-in Mac denied it.
    Denied,
    /// Nobody answered in ten minutes.
    Expired,
    /// The fifth wrong words ended it.
    Failed,
}

/// What became of a sign-in challenge when its Mac asked.
#[derive(Debug, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum OAuthResult {
    /// Nobody has answered, or the last words did not match.
    Waiting {
        /// Whether the last words did not match.
        mismatch: bool,
        /// How many wrong answers are left.
        tries_left: u32,
    },
    /// A signed-in Mac approved it with the words this Mac showed.
    Approved {
        /// The account key wrapped under the six words.
        ciphertext: Sealed,
        /// This Mac's session.
        token: Token,
        /// The account's id.
        account_id: Uuid,
    },
    /// It ended without an approval.
    Ended {
        /// Why.
        reason: EndedReason,
    },
}

/// The answer to opening a challenge with the 24 words.
#[derive(Debug, Deserialize)]
pub struct OAuthRecovered {
    /// The account's id.
    pub account_id: Uuid,
    /// The account key wrapped under the 24 words.
    pub recovery_slot: Sealed,
    /// This Mac's session.
    pub token: Token,
}

/// What the browser part of a sign-in gave, in the body its provider's service routes take.
#[derive(Clone, Copy, Serialize)]
#[serde(untagged)]
pub enum OAuthCode<'a> {
    /// Google's: the code, its PKCE verifier, the loopback redirect and the nonce seed.
    Google {
        /// The authorization code.
        code: &'a str,
        /// The PKCE verifier.
        verifier: &'a str,
        /// The loopback redirect the code was issued for.
        redirect: &'a str,
        /// The nonce the browser part sent.
        nonce: &'a str,
        /// This Mac's name.
        name: &'a str,
    },
    /// GitHub's: the code, the seed its PKCE verifier is made from together with the server, and the loopback redirect.
    GitHub {
        /// The authorization code.
        code: &'a str,
        /// The seed of the verifier, which the service derives again.
        seed: &'a str,
        /// The loopback redirect the code was issued for.
        redirect: &'a str,
        /// This Mac's name.
        name: &'a str,
    },
}

impl OAuthCode<'_> {
    /// The provider whose service routes redeem this code.
    pub fn provider(&self) -> Provider {
        match self {
            Self::Google { .. } => Provider::Google,
            Self::GitHub { .. } => Provider::GitHub,
        }
    }
}

impl fmt::Debug for OAuthCode<'_> {
    /// Names the type and nothing of its content.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthCode").finish_non_exhaustive()
    }
}

/// Everything account creation sends; the password part is left out for an account made with a browser sign-in.
#[derive(Serialize)]
pub struct RegisterRequest<'a> {
    /// The grant the mailed code or a browser sign-in gave.
    pub grant: &'a Grant,
    /// This Mac's name.
    pub name: &'a str,
    /// The id the Mac made for the account.
    pub account_id: Uuid,
    /// The password's parameters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kdf: Option<Kdf>,
    /// The key that proves the password.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "optional_key"
    )]
    pub auth_key: Option<&'a AuthKey>,
    /// The account key wrapped under the password.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "optional_bytes"
    )]
    pub password_slot: Option<&'a [u8]>,
    /// The key that proves the 24 words.
    #[serde(serialize_with = "key")]
    pub rec_auth: &'a AuthKey,
    /// The account key wrapped under the 24 words.
    #[serde(with = "b64u")]
    pub recovery_slot: &'a [u8],
    /// The account's first item, which holds the words.
    pub phrase_item: PhraseItem<'a>,
}

/// The phrase item as account creation sends it, without a kind: the service knows it.
#[derive(Serialize)]
pub struct PhraseItem<'a> {
    /// The id the Mac made for it.
    pub id: Uuid,
    /// Its first revision.
    pub revision: u64,
    /// The sealed words.
    #[serde(with = "b64u")]
    pub ciphertext: &'a [u8],
}

/// Writes optional bytes; a missing value is skipped by the field.
fn optional_bytes<S: Serializer>(bytes: &Option<&[u8]>, serializer: S) -> Result<S::Ok, S::Error> {
    match bytes {
        Some(bytes) => b64u::serialize(bytes, serializer),
        None => serializer.serialize_none(),
    }
}
