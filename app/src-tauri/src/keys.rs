//! The account's keys: password and word stretching, key derivation, key wrapping and sealed items.
//!
//! Pure functions over bytes: no I/O, no network, no Tauri. Every secret type defined here wipes itself
//! on drop, prints nothing when debugged and compares in constant time. zxcvbn keeps unwiped copies of
//! the password inside its own call, which this module cannot change.

use std::fmt;
use std::ops::RangeInclusive;

use argon2::{Algorithm, Argon2, Block, Params, Version};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bip39::{Language, Mnemonic};
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305};
use hkdf::Hkdf;
use rand::TryRng;
use rand::rngs::SysRng;
use reqwest::Url;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use thiserror::Error;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;
use uuid::Uuid;
use zeroize::Zeroizing;

/// The version byte in front of every wrapped key and sealed item.
const FORMAT_VERSION: u8 = 1;

/// The label that opens every AAD, naming this construction.
const AAD_LABEL: &[u8] = b"ck1";

/// How many bytes a secret key has.
const KEY_LEN: usize = 32;

/// How many bytes the XChaCha20-Poly1305 nonce has.
const NONCE_LEN: usize = 24;

/// How many bytes the Poly1305 tag has.
const TAG_LEN: usize = 16;

/// The accepted Argon2id memory, in KiB: 256 MiB at the floor, 1 GiB at the ceiling.
const MEMORY_KIB: RangeInclusive<u32> = 262_144..=1_048_576;

/// The accepted Argon2id passes.
const PASSES: RangeInclusive<u32> = 3..=10;

/// The accepted Argon2id lanes.
const LANES: RangeInclusive<u32> = 4..=8;

/// The plaintext of an item is padded to a multiple of this many bytes, length prefix included.
const PAD_BLOCK: usize = 512;

/// How many bytes the plaintext length prefix of an item takes.
const LENGTH_PREFIX_LEN: usize = 4;

/// The fewest characters a password may have.
const MIN_PASSWORD_CHARS: usize = 12;

/// The fewest decimal digits of guesses zxcvbn must estimate a password needs.
const MIN_GUESSES_LOG10: f64 = 14.0;

/// How many words a generated passphrase has.
const PASSPHRASE_WORDS: usize = 6;

/// How many words the account's recovery phrase has.
const PHRASE_WORDS: usize = 24;

/// How many words an approval has.
const APPROVAL_WORDS: usize = 6;

/// Why a key operation was refused; none of the variants carries secret material.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum KeysError {
    /// A key-derivation parameter is outside the compiled floor and ceiling.
    #[error("key-derivation parameters outside the accepted range")]
    ParamsOutOfRange,
    /// Argon2id could not run, for instance because the memory could not be allocated.
    #[error("key derivation failed")]
    Derivation,
    /// The operating system gave no random bytes.
    #[error("no random bytes available")]
    Random,
    /// The words are not valid, or not the right number of them.
    #[error("invalid words")]
    InvalidWords,
    /// The blob is too short, or its contents have the wrong shape.
    #[error("malformed data")]
    Malformed,
    /// The blob was made by a newer format.
    #[error("unsupported format version {0}")]
    UnsupportedVersion(u8),
    /// The key or the context is wrong, or the blob was altered.
    #[error("could not decrypt")]
    Decrypt,
    /// The plaintext is longer than the format can carry.
    #[error("data too large")]
    TooLarge,
}

/// The rule a password failed; when both fail, the length is reported.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum WeakPassword {
    /// The password has fewer characters than the floor.
    #[error("the password is shorter than {MIN_PASSWORD_CHARS} characters")]
    TooShort,
    /// zxcvbn estimates the password can be guessed in too few tries.
    #[error("the password is too easy to guess")]
    TooGuessable,
}

/// Expands `ikm` with HKDF-SHA256 into a 32-byte key, `info` naming its use.
fn expand(ikm: &[u8], info: &[u8]) -> Zeroizing<[u8; KEY_LEN]> {
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    // No salt: the input is already uniformly random, and the label separates the uses.
    Hkdf::<Sha256>::new(None, ikm)
        .expand(info, key.as_mut_slice())
        .expect("32 bytes is below the HKDF-SHA256 output limit");
    key
}

/// The proof of `ikm` that is sent to `server`, an origin, and opens nothing at any other.
fn proof(ikm: &[u8], label: &str, server: &str) -> AuthKey {
    AuthKey(expand(
        ikm,
        &length_prefixed(&[label.as_bytes(), server.as_bytes()]),
    ))
}

/// The nonce a Google sign-in for `server` is asked with, which that server computes again from the same `seed`.
pub fn google_nonce(server: &str, seed: &str) -> String {
    let fields = length_prefixed(&[b"ck1/google", server.as_bytes(), seed.as_bytes()]);
    URL_SAFE_NO_PAD.encode(Sha256::digest(fields))
}

/// The PKCE verifier a GitHub sign-in for `server` is made with, which that server computes again from the same `seed`.
pub fn github_verifier(server: &str, seed: &str) -> String {
    let fields = length_prefixed(&[b"ck1/github", server.as_bytes(), seed.as_bytes()]);
    URL_SAFE_NO_PAD.encode(Sha256::digest(fields))
}

/// Whether `character` may be in an address: a letter, a mark, a digit, or one of the signs a name may hold.
fn is_of_address(character: char) -> bool {
    // Letters and marks that draw nothing are no part of one at its ends.
    let blank = matches!(
        character,
        '\u{034F}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}' | '\u{3164}' | '\u{FFA0}'
    );
    !blank && is_letter_or_sign(character)
}

/// Whether `character` is a letter, a mark, a digit or a sign of a name.
fn is_letter_or_sign(character: char) -> bool {
    character.is_alphanumeric()
        || is_combining_mark(character)
        || "!#$%&'*+/=?^_`{|}~-".contains(character)
}

/// The one spelling of an address: the one that is sent to the service and that a password's salt is made from, whichever way the owner types it.
///
/// Macs must agree on it or a right password fails on the other one, so it collapses what the service does: whatever cannot be at the
/// ends of an address, composition, case, and a domain in Unicode or in ASCII.
pub fn canonical_email(email: &str) -> String {
    let composed: String = email
        .trim_matches(|character| !is_of_address(character))
        .nfc()
        .collect();
    let (local, domain) = composed.rsplit_once('@').unwrap_or((&composed, ""));
    // Only a bare name is read as one: an address with more in it is left for the service to refuse.
    let ascii = Some(domain)
        .filter(|domain| !domain.contains(['/', '\\', ':', '?', '#', '%']))
        .and_then(|domain| Url::parse(&format!("https://{domain}")).ok())
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_else(|| domain.to_lowercase());
    // Small letters may compose where the capitals did not.
    let local: String = local.to_lowercase().nfc().collect();
    format!("{local}@{ascii}")
}

/// Defines a 32-byte secret that wipes itself on drop, prints nothing and compares in constant time.
macro_rules! secret_key {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        pub struct $name(Zeroizing<[u8; KEY_LEN]>);

        impl $name {
            /// Takes ownership of raw key bytes.
            pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
                Self(Zeroizing::new(bytes))
            }

            /// The raw key bytes, for the places that must send or store the key.
            pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
                &self.0
            }
        }

        impl fmt::Debug for $name {
            /// Names the type and nothing of its content.
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($name)).finish_non_exhaustive()
            }
        }

        impl PartialEq for $name {
            /// Compares in constant time.
            fn eq(&self, other: &Self) -> bool {
                self.0.as_slice().ct_eq(other.0.as_slice()).into()
            }
        }

        impl Eq for $name {}
    };
}

secret_key! {
    /// A key sent to the server to prove a password, the 24 words or an approval.
    AuthKey
}

secret_key! {
    /// The random key that opens every item of the account.
    AccountKey
}

secret_key! {
    /// The key one account's items are sealed under, derived from the account key.
    ItemKey
}

/// The Argon2id cost and salt a password is stretched with, always inside the accepted range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KdfParams {
    /// The salt.
    salt: [u8; 16],
    /// The memory, in KiB.
    m_kib: u32,
    /// The number of passes.
    t: u32,
    /// The number of lanes.
    p: u32,
}

impl KdfParams {
    /// Checks the cost against the compiled floor and ceiling, before anything is hashed.
    fn new(salt: [u8; 16], m_kib: u32, t: u32, p: u32) -> Result<Self, KeysError> {
        if MEMORY_KIB.contains(&m_kib) && PASSES.contains(&t) && LANES.contains(&p) {
            Ok(Self { salt, m_kib, t, p })
        } else {
            Err(KeysError::ParamsOutOfRange)
        }
    }

    /// The salt of the password of `email` at `server`, which no server chooses and no two accounts share.
    fn salt_of(server: &str, email: &str) -> [u8; 16] {
        let email = canonical_email(email);
        let digest = Sha256::digest(length_prefixed(&[
            b"ck1/salt",
            server.as_bytes(),
            email.as_bytes(),
        ]));
        let mut salt = [0u8; 16];
        salt.copy_from_slice(&digest[..16]);
        salt
    }

    /// The parameters of the password of `email` at `server`, with the cost the server names when it is in the accepted range.
    pub fn of_account(
        server: &str,
        email: &str,
        m_kib: u32,
        t: u32,
        p: u32,
    ) -> Result<Self, KeysError> {
        Self::new(Self::salt_of(server, email), m_kib, t, p)
    }

    /// The parameters of a new password of `email` at `server`: the floor cost.
    pub fn for_new_password(server: &str, email: &str) -> Self {
        Self::floor(Self::salt_of(server, email))
    }

    /// The floor cost with the given salt.
    fn floor(salt: [u8; 16]) -> Self {
        Self {
            salt,
            m_kib: *MEMORY_KIB.start(),
            t: *PASSES.start(),
            p: *LANES.start(),
        }
    }

    /// The salt.
    pub fn salt(&self) -> &[u8; 16] {
        &self.salt
    }

    /// The memory, in KiB.
    pub fn m_kib(&self) -> u32 {
        self.m_kib
    }

    /// The number of passes.
    pub fn t(&self) -> u32 {
        self.t
    }

    /// The number of lanes.
    pub fn p(&self) -> u32 {
        self.p
    }

    /// The salt followed by the three costs as big-endian `u32`, which is what the password slot binds.
    fn encode(&self) -> Vec<u8> {
        let mut bytes = self.salt.to_vec();
        for cost in [self.m_kib, self.t, self.p] {
            bytes.extend_from_slice(&cost.to_be_bytes());
        }
        bytes
    }
}

/// Which wrapper of the account key a wrap key is for, which the wrapped blob is bound to.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Slot {
    /// Wrapped under the password, bound to the parameters it was stretched with.
    Password(KdfParams),
    /// Wrapped under the 24 words.
    Recovery,
    /// Wrapped for one new Mac under the six approval words, bound to its challenge id as the server sent it.
    Approval(String),
}

impl Slot {
    /// The AAD of this slot of `account_id`.
    fn aad(&self, account_id: Uuid) -> Vec<u8> {
        let account = account_id.as_bytes();
        match self {
            Slot::Password(params) => {
                length_prefixed(&[AAD_LABEL, account, b"password", &params.encode()])
            }
            Slot::Recovery => length_prefixed(&[AAD_LABEL, account, b"recovery"]),
            Slot::Approval(challenge_id) => {
                length_prefixed(&[AAD_LABEL, account, b"approval", challenge_id.as_bytes()])
            }
        }
    }
}

/// A key that wraps the account key in one slot, and carries what it was derived for so it cannot be paired wrongly.
pub struct WrapKey {
    /// The key bytes.
    key: Zeroizing<[u8; KEY_LEN]>,
    /// The slot the key was derived for.
    slot: Slot,
}

impl WrapKey {
    /// Binds key bytes to the slot they were derived for.
    fn bound(key: Zeroizing<[u8; KEY_LEN]>, slot: Slot) -> Self {
        Self { key, slot }
    }

    /// The raw key bytes, for tests and known answers.
    pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.key
    }
}

impl fmt::Debug for WrapKey {
    /// Names the type and nothing of its content.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WrapKey").finish_non_exhaustive()
    }
}

impl PartialEq for WrapKey {
    /// Compares the key in constant time, and the slot it is for.
    fn eq(&self, other: &Self) -> bool {
        bool::from(self.key.as_slice().ct_eq(other.key.as_slice())) && self.slot == other.slot
    }
}

impl Eq for WrapKey {}

/// What the password and its salt stretch to, from which the sign-in key and the wrapping key come.
pub struct PasswordKey {
    /// The stretched password.
    key: Zeroizing<[u8; KEY_LEN]>,
    /// The parameters it was stretched with, which the password slot is bound to.
    params: KdfParams,
}

impl fmt::Debug for PasswordKey {
    /// Names the type and nothing of its content.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PasswordKey").finish_non_exhaustive()
    }
}

impl PartialEq for PasswordKey {
    /// Compares the key in constant time, and the parameters.
    fn eq(&self, other: &Self) -> bool {
        bool::from(self.key.as_slice().ct_eq(other.key.as_slice())) && self.params == other.params
    }
}

impl Eq for PasswordKey {}

/// Stretches `secret` with Argon2id v1.3 into 32 bytes.
fn stretch(secret: &[u8], params: &KdfParams) -> Result<Zeroizing<[u8; KEY_LEN]>, KeysError> {
    let cost = Params::new(params.m_kib, params.t, params.p, Some(KEY_LEN))
        .map_err(|_| KeysError::Derivation)?;
    // The working memory is ours, not the crate's, so that it is wiped when the derivation ends.
    let blocks = cost.block_count();
    let mut memory = Zeroizing::new(Vec::<Block>::new());
    memory
        .try_reserve_exact(blocks)
        .map_err(|_| KeysError::Derivation)?;
    memory.resize(blocks, Block::default());
    let mut out = Zeroizing::new([0u8; KEY_LEN]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, cost)
        .hash_password_into_with_memory(
            secret,
            &params.salt,
            out.as_mut_slice(),
            memory.as_mut_slice(),
        )
        .map_err(|_| KeysError::Derivation)?;
    Ok(out)
}

/// Fills `N` bytes from the operating system's generator.
fn random<const N: usize>() -> Result<Zeroizing<[u8; N]>, KeysError> {
    let mut bytes = Zeroizing::new([0u8; N]);
    SysRng
        .try_fill_bytes(bytes.as_mut_slice())
        .map_err(|_| KeysError::Random)?;
    Ok(bytes)
}

/// Draws `N` indexes into the BIP39 list, 11 random bits each, so every word is equally likely.
fn random_word_indexes<const N: usize>() -> Result<Zeroizing<[u16; N]>, KeysError> {
    let mut indexes = Zeroizing::new([0u16; N]);
    for index in indexes.iter_mut() {
        *index = u16::from_be_bytes(*random::<2>()?) & 0x7FF;
    }
    Ok(indexes)
}

/// The BIP39 English word at `index`, which is below 2048.
fn word_at(index: u16) -> &'static str {
    Language::English.word_list()[usize::from(index)]
}

/// Joins `count` BIP39 words by single spaces into one string sized for the longest words, so it is never regrown.
fn joined<'a>(words: impl Iterator<Item = &'a str>, count: usize) -> Zeroizing<String> {
    // Eight letters is the longest BIP39 word, and one space follows each word but the last.
    let mut text = Zeroizing::new(String::with_capacity(count * 9));
    for (at, word) in words.enumerate() {
        if at > 0 {
            text.push(' ');
        }
        text.push_str(word);
    }
    text
}

/// Lowercases `text` and puts single spaces between its words, whatever the spacing it came with.
fn canonical_words(text: &str) -> Zeroizing<String> {
    let lowercase = Zeroizing::new(text.to_lowercase());
    Zeroizing::new(lowercase.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Puts a password in Unicode NFC, so the same text typed or pasted in another form gives the same key.
fn normalized_password(password: &str) -> Zeroizing<String> {
    // NFC grows a text at most threefold, so this one allocation always suffices and no copy is left behind by a regrowth.
    let mut text = Zeroizing::new(String::with_capacity(password.len() * 3));
    text.extend(password.nfc());
    text
}

impl PasswordKey {
    /// Stretches the password, normalised to NFC, with the account's parameters; this is the slow step.
    pub fn derive(password: &str, params: &KdfParams) -> Result<Self, KeysError> {
        let key = stretch(normalized_password(password).as_bytes(), params)?;
        Ok(Self {
            key,
            params: *params,
        })
    }

    /// The parameters the password was stretched with.
    pub fn params(&self) -> &KdfParams {
        &self.params
    }

    /// The raw key bytes, for tests and known answers.
    pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.key
    }

    /// The key that proves the password to `server`, an origin.
    pub fn auth_key(&self, server: &str) -> AuthKey {
        proof(self.key.as_slice(), "ck1/auth", server)
    }

    /// The key that wraps the account key in the password slot, bound to these parameters.
    pub fn wrap_key(&self) -> WrapKey {
        WrapKey::bound(
            expand(self.key.as_slice(), b"ck1/wrap"),
            Slot::Password(self.params),
        )
    }
}

/// The account's 24 BIP39 words: 256 random bits that unlock the account and every storage in it.
pub struct RecoveryPhrase(Zeroizing<[u8; KEY_LEN]>);

impl RecoveryPhrase {
    /// Makes a new phrase from 256 random bits.
    pub fn generate() -> Result<Self, KeysError> {
        random::<KEY_LEN>().map(Self)
    }

    /// Reads typed words: any case and spacing, all 24 valid and the checksum right.
    pub fn parse(text: &str) -> Result<Self, KeysError> {
        let mnemonic = Mnemonic::parse_in_normalized(Language::English, &canonical_words(text))
            .map_err(|_| KeysError::InvalidWords)?;
        if mnemonic.word_count() != PHRASE_WORDS {
            return Err(KeysError::InvalidWords);
        }
        let (entropy, len) = mnemonic.to_entropy_array();
        let entropy = Zeroizing::new(entropy);
        let mut bytes = Zeroizing::new([0u8; KEY_LEN]);
        bytes.copy_from_slice(&entropy[..len]);
        Ok(Self(bytes))
    }

    /// The phrase as a mnemonic, which wipes itself on drop.
    fn mnemonic(&self) -> Mnemonic {
        Mnemonic::from_entropy_in(Language::English, self.0.as_slice())
            .expect("32 bytes is a valid BIP39 entropy length")
    }

    /// The 24 words in order, in a container that wipes itself.
    pub fn words(&self) -> Zeroizing<Vec<String>> {
        let mut words = Zeroizing::new(Vec::with_capacity(PHRASE_WORDS));
        words.extend(self.mnemonic().words().map(str::to_owned));
        words
    }

    /// The 24 words joined by single spaces, which is also the rclone-crypt password.
    pub fn text(&self) -> Zeroizing<String> {
        joined(self.mnemonic().words(), PHRASE_WORDS)
    }

    /// The key that proves the words to `server`, an origin.
    pub fn auth_key(&self, server: &str) -> AuthKey {
        proof(self.0.as_slice(), "ck1/rec-auth", server)
    }

    /// The key that wraps the account key in the recovery slot.
    pub fn wrap_key(&self) -> WrapKey {
        WrapKey::bound(expand(self.0.as_slice(), b"ck1/rec-wrap"), Slot::Recovery)
    }
}

impl fmt::Debug for RecoveryPhrase {
    /// Names the type and nothing of its content.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RecoveryPhrase").finish_non_exhaustive()
    }
}

impl PartialEq for RecoveryPhrase {
    /// Compares in constant time.
    fn eq(&self, other: &Self) -> bool {
        self.0.as_slice().ct_eq(other.0.as_slice()).into()
    }
}

impl Eq for RecoveryPhrase {}

/// The two keys six approval words give, for one challenge.
pub struct ApprovalKeys {
    /// Wraps the account key, once.
    pub wrap: WrapKey,
    /// Proves the words to the server.
    pub auth: AuthKey,
}

/// Six random BIP39 words (66 bits) a new Mac shows and a signed-in Mac types.
pub struct ApprovalWords(Zeroizing<[u16; APPROVAL_WORDS]>);

impl ApprovalWords {
    /// Draws six different words from the operating system's generator.
    pub fn generate() -> Result<Self, KeysError> {
        loop {
            let words = Self(random_word_indexes::<APPROVAL_WORDS>()?);
            if words.differ() {
                return Ok(words);
            }
        }
    }

    /// Whether no word is there twice: one word said six times is words that somebody can be told in a name.
    fn differ(&self) -> bool {
        (1..APPROVAL_WORDS).all(|at| !self.0[..at].contains(&self.0[at]))
    }

    /// Reads typed words: surrounding and repeated spaces and any case are fine, and exactly six different ones of the list.
    pub fn parse(text: &str) -> Result<Self, KeysError> {
        let canonical = canonical_words(text);
        let mut indexes = Zeroizing::new([0u16; APPROVAL_WORDS]);
        let mut words = canonical.split(' ');
        for index in indexes.iter_mut() {
            let word = words.next().ok_or(KeysError::InvalidWords)?;
            *index = Language::English
                .find_word(word)
                .ok_or(KeysError::InvalidWords)?;
        }
        let typed = Self(indexes);
        if words.next().is_some() || !typed.differ() {
            return Err(KeysError::InvalidWords);
        }
        Ok(typed)
    }

    /// The six words joined by single spaces.
    pub fn text(&self) -> Zeroizing<String> {
        joined(self.0.iter().map(|&index| word_at(index)), APPROVAL_WORDS)
    }

    /// Stretches the words with the floor cost and a salt from the challenge id (opaque bytes), then splits the result;
    /// the proof is for `server`, an origin.
    pub fn derive(&self, challenge_id: &str, server: &str) -> Result<ApprovalKeys, KeysError> {
        let digest = Sha256::digest(challenge_id.as_bytes());
        let mut salt = [0u8; 16];
        salt.copy_from_slice(&digest[..16]);
        let stretched = stretch(self.text().as_bytes(), &KdfParams::floor(salt))?;
        Ok(ApprovalKeys {
            wrap: WrapKey::bound(
                expand(stretched.as_slice(), b"ck1/appr-wrap"),
                Slot::Approval(challenge_id.to_owned()),
            ),
            auth: proof(stretched.as_slice(), "ck1/appr-auth", server),
        })
    }
}

impl fmt::Debug for ApprovalWords {
    /// Names the type and nothing of its content.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApprovalWords").finish_non_exhaustive()
    }
}

impl PartialEq for ApprovalWords {
    /// Compares in constant time.
    fn eq(&self, other: &Self) -> bool {
        self.0.as_slice().ct_eq(other.0.as_slice()).into()
    }
}

impl Eq for ApprovalWords {}

impl AccountKey {
    /// Makes a new account key from 256 random bits.
    pub fn generate() -> Result<Self, KeysError> {
        random::<KEY_LEN>().map(Self)
    }

    /// The key every item of the account is sealed under.
    pub fn item_key(&self) -> ItemKey {
        ItemKey(expand(self.as_bytes(), b"ck1/items"))
    }
}

/// Where an item belongs: what its ciphertext is bound to, so it cannot be moved or replayed.
#[derive(Clone, Copy, Debug)]
pub struct ItemContext<'a> {
    /// The account the item is in.
    pub account_id: Uuid,
    /// The item's own id.
    pub item_id: Uuid,
    /// What the item holds, such as `storage` or `phrase`.
    pub kind: &'a str,
    /// The revision this ciphertext is.
    pub revision: u64,
}

impl ItemContext<'_> {
    /// The AAD of this item.
    fn aad(&self) -> Vec<u8> {
        length_prefixed(&[
            AAD_LABEL,
            self.account_id.as_bytes(),
            self.item_id.as_bytes(),
            self.kind.as_bytes(),
            &self.revision.to_be_bytes(),
        ])
    }
}

/// Joins fields, each behind its length as a big-endian `u32`, so no two field lists give the same bytes.
fn length_prefixed(fields: &[&[u8]]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for field in fields {
        let len = u32::try_from(field.len()).expect("an AAD field is far below 4 GiB");
        bytes.extend_from_slice(&len.to_be_bytes());
        bytes.extend_from_slice(field);
    }
    bytes
}

/// Seals `plaintext` as version byte, `nonce`, then the XChaCha20-Poly1305 ciphertext.
fn seal_with_nonce(
    key: &[u8; KEY_LEN],
    nonce: &[u8; NONCE_LEN],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, KeysError> {
    let ciphertext = XChaCha20Poly1305::new(key.into())
        .encrypt(
            &(*nonce).into(),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| KeysError::TooLarge)?;
    let mut sealed = Vec::with_capacity(1 + NONCE_LEN + ciphertext.len());
    sealed.push(FORMAT_VERSION);
    sealed.extend_from_slice(nonce);
    sealed.extend_from_slice(&ciphertext);
    Ok(sealed)
}

/// Opens what `seal_with_nonce` made, refusing anything short, of another version or altered.
fn open_sealed(
    key: &[u8; KEY_LEN],
    aad: &[u8],
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>, KeysError> {
    if sealed.len() < 1 + NONCE_LEN + TAG_LEN {
        return Err(KeysError::Malformed);
    }
    if sealed[0] != FORMAT_VERSION {
        return Err(KeysError::UnsupportedVersion(sealed[0]));
    }
    let (nonce, ciphertext) = sealed[1..].split_at(NONCE_LEN);
    let nonce: [u8; NONCE_LEN] = nonce.try_into().expect("split at the nonce length");
    XChaCha20Poly1305::new(key.into())
        .decrypt(
            &nonce.into(),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| KeysError::Decrypt)
}

/// Wraps the account key under `wrap_key`, for the slot that key was derived for.
pub fn wrap_account_key(
    account_key: &AccountKey,
    wrap_key: &WrapKey,
    account_id: Uuid,
) -> Result<Vec<u8>, KeysError> {
    wrap_with_nonce(account_key, wrap_key, account_id, &*random::<NONCE_LEN>()?)
}

/// Wraps the account key with the given nonce, which tests fix and callers never choose.
fn wrap_with_nonce(
    account_key: &AccountKey,
    wrap_key: &WrapKey,
    account_id: Uuid,
    nonce: &[u8; NONCE_LEN],
) -> Result<Vec<u8>, KeysError> {
    seal_with_nonce(
        wrap_key.as_bytes(),
        nonce,
        &wrap_key.slot.aad(account_id),
        account_key.as_bytes(),
    )
}

/// Opens a wrapped account key; the wrong key, account or slot all fail the same way.
pub fn unwrap_account_key(
    wrapped: &[u8],
    wrap_key: &WrapKey,
    account_id: Uuid,
) -> Result<AccountKey, KeysError> {
    let plain = open_sealed(wrap_key.as_bytes(), &wrap_key.slot.aad(account_id), wrapped)?;
    if plain.len() != KEY_LEN {
        return Err(KeysError::Malformed);
    }
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    key.copy_from_slice(&plain);
    Ok(AccountKey(key))
}

/// Seals an item's plaintext, padded so its length hides within a 512-byte step.
pub fn seal_item(
    key: &ItemKey,
    context: &ItemContext<'_>,
    plaintext: &[u8],
) -> Result<Vec<u8>, KeysError> {
    seal_item_with_nonce(key, context, plaintext, &*random::<NONCE_LEN>()?)
}

/// Seals an item with the given nonce, which tests fix and callers never choose.
fn seal_item_with_nonce(
    key: &ItemKey,
    context: &ItemContext<'_>,
    plaintext: &[u8],
    nonce: &[u8; NONCE_LEN],
) -> Result<Vec<u8>, KeysError> {
    let len = u32::try_from(plaintext.len()).map_err(|_| KeysError::TooLarge)?;
    let padded_len = (LENGTH_PREFIX_LEN + plaintext.len()).next_multiple_of(PAD_BLOCK);
    let mut padded = Zeroizing::new(Vec::with_capacity(padded_len));
    padded.extend_from_slice(&len.to_be_bytes());
    padded.extend_from_slice(plaintext);
    padded.resize(padded_len, 0);
    seal_with_nonce(key.as_bytes(), nonce, &context.aad(), &padded)
}

/// Opens a sealed item and strips its padding; a wrong key, context or byte fails, and never panics.
pub fn open_item(
    key: &ItemKey,
    context: &ItemContext<'_>,
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>, KeysError> {
    let padded = open_sealed(key.as_bytes(), &context.aad(), sealed)?;
    let prefix: [u8; LENGTH_PREFIX_LEN] = padded
        .get(..LENGTH_PREFIX_LEN)
        .and_then(|prefix| prefix.try_into().ok())
        .ok_or(KeysError::Malformed)?;
    let len = usize::try_from(u32::from_be_bytes(prefix)).map_err(|_| KeysError::Malformed)?;
    let end = LENGTH_PREFIX_LEN
        .checked_add(len)
        .ok_or(KeysError::Malformed)?;
    // Only the padding this module writes is accepted: the minimal one, all zeros.
    if end.next_multiple_of(PAD_BLOCK) != padded.len() || padded[end..].iter().any(|&b| b != 0) {
        return Err(KeysError::Malformed);
    }
    Ok(Zeroizing::new(padded[LENGTH_PREFIX_LEN..end].to_vec()))
}

/// Applies the password floor to a password's length in characters and its zxcvbn estimate.
fn judge_password(chars: usize, guesses_log10: f64) -> Result<(), WeakPassword> {
    if chars < MIN_PASSWORD_CHARS {
        Err(WeakPassword::TooShort)
    } else if guesses_log10 < MIN_GUESSES_LOG10 {
        Err(WeakPassword::TooGuessable)
    } else {
        Ok(())
    }
}

/// What no password may be built from besides the account's own address: the product's names.
const PRODUCT_WORDS: [&str; 2] = ["rckeep", "rckeep.com"];

/// The longest an email address can be, in bytes: what is read of an address, from the service or from the Keychain, never goes past it.
pub const MAX_ADDRESS: usize = 254;

/// The words zxcvbn scores a password against: the address in its likely variants and the product's names, in lowercase.
///
/// The variants are the part before the `@` as typed, without a `+tag` and without dots, and each of them
/// at the domain and at every parent domain down to two labels, besides the domains and their first labels.
/// Only the first `MAX_ADDRESS` bytes of the address are looked at, so a huge one costs no more than the longest real one.
fn personal_words(email: &str) -> Vec<String> {
    let email = email.trim();
    let email = &email[..email.floor_char_boundary(MAX_ADDRESS)];
    let email: String = email.nfc().collect::<String>().to_lowercase();
    let (local, domain) = email.rsplit_once('@').unwrap_or((&email, ""));
    let untagged = local.split('+').next().unwrap_or_default();
    let locals = [local, untagged, &untagged.replace('.', "")];
    let mut domains = vec![];
    let mut rest = domain;
    while rest.contains('.') {
        domains.push(rest);
        rest = rest.split_once('.').map_or("", |(_, parent)| parent);
    }
    if domains.is_empty() {
        domains.push(domain);
    }

    let mut words = vec![email.clone()];
    words.extend(locals.iter().map(|local| local.to_string()));
    for domain in domains {
        words.push(domain.to_owned());
        words.push(domain.split('.').next().unwrap_or_default().to_owned());
        if !domain.is_empty() {
            words.extend(locals.iter().map(|local| format!("{local}@{domain}")));
        }
    }
    words.extend(PRODUCT_WORDS.map(str::to_owned));
    let mut seen = std::collections::HashSet::new();
    words.retain(|word| !word.is_empty() && seen.insert(word.clone()));
    words
}

/// Checks a password, normalised to NFC, against the floor: 12 characters and zxcvbn's estimate of 10^14 guesses.
///
/// The account's `email` and the product's names count as guessed words, so a password made of them is weak.
pub fn check_password(password: &str, email: &str) -> Result<(), WeakPassword> {
    let password = normalized_password(password);
    let words = personal_words(email);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    // zxcvbn only scores the first 100 characters, which can only under-estimate a longer password.
    judge_password(
        password.chars().count(),
        zxcvbn::zxcvbn(&password, &words).guesses_log10(),
    )
}

/// Makes a passphrase of random BIP39 words that passes the floor for `email`, drawing again on the rare one that does not.
pub fn generate_passphrase(email: &str) -> Result<Zeroizing<String>, KeysError> {
    loop {
        let indexes = random_word_indexes::<PASSPHRASE_WORDS>()?;
        let passphrase = Zeroizing::new(
            indexes
                .iter()
                .map(|&index| word_at(index))
                .collect::<Vec<_>>()
                .join("-"),
        );
        if check_password(&passphrase, email).is_ok() {
            return Ok(passphrase);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;

    use argon2::{AssociatedData, ParamsBuilder};

    use super::*;

    // The expected values come from an independent Python script written from the design text: hashlib and
    // hmac, `cryptography` for Argon2id and ChaCha20-Poly1305, and a hand-written HChaCha20 checked against the draft vector.
    const SERVER: &str = "https://keep.example.test:8443";
    const PASSWORD: &str = "correct horse battery staple";
    const EMAIL: &str = "kzrvqmtjwhxbnpl@wqjxvkzmplhgbfd.org";
    const TAGGED_EMAIL: &str = "kzrvq.mtjwhxbnpl+news@mail.wqjxvkzmplhgbfd.org";
    const MIXED_CHALLENGE_ID: &str = "Challenge_AbC-123/Xy";
    const CHALLENGE_ID: &str = "9f1c2e4a-5b6d-4e7f-8a9b-0c1d2e3f4a5b";
    const KAT_PK: &str = "446539bd5c5b1ecce56f2120d87c64925395b4bb2016d9369e17e67a0a2cd8db";
    const KAT_AUTH: &str = "4db459b718be4a08af38a686ccae89cdd538ba5da7d73824fab704bf139c16d5";
    const KAT_WRAP: &str = "88c8a20fcfbab6c7085fdc4eaab6a2ea5404f252d3b03df105d4863672f2fcc4";
    const KAT_PHRASE: &str = "abandon amount liar amount expire adjust cage candy arch gather drum bullet absurd math era live bid rhythm alien crouch range attend journey unaware";
    const KAT_REC_AUTH: &str = "36ce070280b4c439a226b40a84876c7d8cdecf77d92f026b55189e3b9b4c3ecb";
    const KAT_REC_WRAP: &str = "dbda4d1ef95f1756957b03df7e322aeba2e67ee961f6e16fb967def875e8abb0";
    const KAT_APPROVAL_TEXT: &str = "abandon ability zoo length abstract direct";
    const KAT_APPROVAL_WRAP: &str =
        "bd35726ded9b91167dff5f20fd2e70f83d54dfef3ab3a81eaadec0a82e6288e2";
    const KAT_APPROVAL_AUTH: &str =
        "4f52384cfd069f266fc305f4e3f7a57c8bc1980e84998f7cdd5b42f8d2810c3b";
    const KAT_WRAPPED_PASSWORD: &str = "01c0c1c2c3c4c5c6c7c8c9cacbcccdcecfd0d1d2d3d4d5d6d73a8f07ade0168f5ae04e868166007b85cba202279ff0c16083e9d60f5be30e51d7d4bde790a7f44abe6e69e374666311";
    const KAT_WRAPPED_RECOVERY: &str = "01c0c1c2c3c4c5c6c7c8c9cacbcccdcecfd0d1d2d3d4d5d6d7eadfbc7486c0fba5e178a68bd151d63fe4d9f78000814eb748bd11945399d27f52d2c296e96de70c92f4d941cf0a7f87";
    const KAT_WRAPPED_APPROVAL: &str = "01c0c1c2c3c4c5c6c7c8c9cacbcccdcecfd0d1d2d3d4d5d6d701170b18aa7cda964c99d5b948bc374826252fc85bd1846079973f553ef55171abed88901481ad8d43e807548ddc6994";
    const KAT_NFC_PK: &str = "22638b5fd0c4f0ac14143909d0bf50a337c29f40aef38032b8501814c24b16b8";
    const KAT_NFC_AUTH: &str = "70c5b352693f0872d9021c1247514821a058d5e0be5366d487a0e8c2ed38766c";
    const KAT_NFC_WRAP: &str = "568f7e813d6aa37e1b858cdc114be3aaf67fde019f9f68fdb6a613bd02a21f58";
    const KAT_OFF_PK: &str = "085e3100eea87d0701b3da0e38a8cbd5672e1af4210b10155e961bb7e08b1e9b";
    const KAT_OFF_AUTH: &str = "38f663c281ee1149bf5dcb0bbc0194dcc0864d5d2eb080b2585ef9c9b54bdc79";
    const KAT_OFF_WRAPPED: &str = "01c0c1c2c3c4c5c6c7c8c9cacbcccdcecfd0d1d2d3d4d5d6d7d5aef199566f37c73df8ab6a550fc36b91a629a130638d16c34e677bc7970e876c077b66f03b79d524ec66339c166c8e";
    const KAT_SP_PK: &str = "d53c10162ab7c5c7ad4a8fbd320ba08b93d807363cccc518361aacc61a5ce081";
    const KAT_SP_AUTH: &str = "caadcb77f29372edc2e1d2003fd544ffded4aa1a352ac34e529a876b7d397e1a";
    const KAT_SP_WRAP: &str = "53cabf7a6545713023e0ab71df12f97d8500c966dd75140a70a4b426f43fafae";
    const KAT_REV_ITEM_SHA256: &str =
        "d2fca29d15b180b52a9c128eb24622ef2ac4d2b62264ff0bc84f0b813f6dd1b6";
    const KAT_MIXED_WRAP: &str = "a67ed6eda2aee4b0b86e3cf0df6cb0a8e6270d121a3a99c9355dd5f84990abdf";
    const KAT_MIXED_AUTH: &str = "dccc53f51aa8a13f24a294fc5d32e471915592bc3343bb1fcc5e0038afd29ba9";
    const KAT_MIXED_WRAPPED: &str = "01c0c1c2c3c4c5c6c7c8c9cacbcccdcecfd0d1d2d3d4d5d6d7c84101ec0fb50aa3a169282c2a472ff44089ad1ad36887d6c6c169e197af48f5d73996b2269a452bc49b3481e1de5cf6";
    const KAT_ITEM_KEY: &str = "78fe50394c6b41c817f4c8f1b5fa6bc040c7ec5f0de9d2856d5064a9e59f1772";
    const KAT_DRAFT_SEALED: &str = "01404142434445464748494a4b4c4d4e4f5051525354555657bd6d179d3e83d43b9576579493c0e939572a1700252bfaccbed2902c21396cbb731c7f1b0b4aa6440bf3a82f4eda7e39ae64c6708c54c216cb96b72e1213b4522f8c9ba40db5d945b11b69b982c1bb9e3f3fac2bc369488f76b2383565d3fff921f9664c97637da9768812f615c68b13b52ec0875924c1c7987947deafd8780acf49";
    const KAT_ITEM_SHORT_SHA256: &str =
        "96119ea3675dfd014351eea5b53c70adfa18d4fa9f5eb6203d2c2f8144ad2055";
    const KAT_ITEM_LONG_SHA256: &str =
        "75ac9394cdda1049060b6250378c8b7d32af2b028f650a1569eb2e1b20603007";

    /// Decodes lowercase hex.
    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
            .collect()
    }

    /// Encodes lowercase hex.
    fn to_hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// Decodes hex that must be exactly a 32-byte key.
    fn key32(text: &str) -> [u8; 32] {
        hex(text).try_into().unwrap()
    }

    /// The account the known-answer values were made for.
    fn account_id() -> Uuid {
        Uuid::parse_str("11111111-2222-4333-8444-555555555555").unwrap()
    }

    /// The item the known-answer values were made for.
    fn item_id() -> Uuid {
        Uuid::parse_str("aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee").unwrap()
    }

    /// The context the known-answer items were sealed in.
    fn context() -> ItemContext<'static> {
        ItemContext {
            account_id: account_id(),
            item_id: item_id(),
            kind: "storage",
            revision: 7,
        }
    }

    /// The salt 00 01 .. 0f.
    fn salt() -> [u8; 16] {
        core::array::from_fn(|i| i as u8)
    }

    /// The nonce c0 c1 .. d7.
    fn nonce() -> [u8; 24] {
        core::array::from_fn(|i| 0xC0 + i as u8)
    }

    /// The account key 40 41 .. 5f.
    fn account_key() -> AccountKey {
        AccountKey::from_bytes(core::array::from_fn(|i| 0x40 + i as u8))
    }

    /// The parameters at the compiled floor, with the known salt.
    fn floor_params() -> KdfParams {
        KdfParams::new(salt(), 262_144, 3, 4).unwrap()
    }

    /// The password key of the known-answer values, derived once for every test that needs it.
    fn password_key() -> &'static PasswordKey {
        static KEY: OnceLock<PasswordKey> = OnceLock::new();
        KEY.get_or_init(|| PasswordKey::derive(PASSWORD, &floor_params()).unwrap())
    }

    /// The approval keys of the known-answer values, derived once.
    fn approval_keys() -> &'static ApprovalKeys {
        static KEYS: OnceLock<ApprovalKeys> = OnceLock::new();
        KEYS.get_or_init(|| {
            ApprovalWords::parse(KAT_APPROVAL_TEXT)
                .unwrap()
                .derive(CHALLENGE_ID, SERVER)
                .unwrap()
        })
    }

    /// The item key of the known-answer values.
    fn item_key() -> ItemKey {
        account_key().item_key()
    }

    /// The long plaintext of the known-answer values.
    fn long_plaintext() -> Vec<u8> {
        (0..600).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn argon2id_matches_the_rfc_9106_vector() {
        let data = AssociatedData::new(&[4u8; 12]).unwrap();
        let params = ParamsBuilder::new()
            .m_cost(32)
            .t_cost(3)
            .p_cost(4)
            .data(data)
            .output_len(32)
            .build()
            .unwrap();
        let secret = [3u8; 8];
        let argon2 =
            Argon2::new_with_secret(&secret, Algorithm::Argon2id, Version::V0x13, params).unwrap();
        let mut tag = [0u8; 32];
        argon2
            .hash_password_into(&[1u8; 32], &[2u8; 16], &mut tag)
            .unwrap();
        assert_eq!(
            to_hex(&tag),
            "0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659"
        );
    }

    #[test]
    fn xchacha20_poly1305_matches_the_draft_vector() {
        let key: [u8; 32] = core::array::from_fn(|i| 0x80 + i as u8);
        let nonce: [u8; 24] = core::array::from_fn(|i| 0x40 + i as u8);
        let aad = hex("50515253c0c1c2c3c4c5c6c7");
        let plaintext = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let sealed = seal_with_nonce(&key, &nonce, &aad, plaintext).unwrap();
        assert_eq!(to_hex(&sealed), KAT_DRAFT_SEALED);
        assert_eq!(
            open_sealed(&key, &aad, &sealed).unwrap().as_slice(),
            plaintext
        );
    }

    #[test]
    fn kdf_params_accept_the_floor_and_the_ceiling() {
        for (m, t, p) in [
            (262_144, 3, 4),
            (1_048_576, 10, 8),
            (262_144, 10, 4),
            (1_048_576, 3, 8),
        ] {
            let params = KdfParams::new(salt(), m, t, p).unwrap();
            assert_eq!((params.m_kib(), params.t(), params.p()), (m, t, p));
            assert_eq!(params.salt, salt());
        }
    }

    #[test]
    fn kdf_params_reject_each_value_outside_its_bound() {
        for (m, t, p) in [
            (262_143, 3, 4),
            (0, 3, 4),
            (1_048_577, 3, 4),
            (u32::MAX, 3, 4),
            (262_144, 2, 4),
            (262_144, 0, 4),
            (262_144, 11, 4),
            (262_144, u32::MAX, 4),
            (262_144, 3, 3),
            (262_144, 3, 0),
            (262_144, 3, 9),
            (262_144, 3, u32::MAX),
        ] {
            assert_eq!(
                KdfParams::new(salt(), m, t, p),
                Err(KeysError::ParamsOutOfRange),
                "m {m} t {t} p {p}"
            );
        }
    }

    #[test]
    fn a_new_password_is_stretched_at_the_floor_with_the_known_salt() {
        let params = KdfParams::for_new_password(SERVER, "ana@example.com");
        assert_eq!(to_hex(&params.salt), "3c96d0e490a05b63aba36efb364882d6");
        assert_eq!((params.m_kib(), params.t(), params.p()), (262_144, 3, 4));
        let signing_in = KdfParams::of_account(SERVER, "ana@example.com", 262_144, 3, 4);
        assert_eq!(signing_in, Ok(params));
    }

    #[test]
    fn the_salt_is_another_for_another_address_and_another_server() {
        let hex = |server: &str, email: &str| to_hex(&KdfParams::salt_of(server, email));
        assert_eq!(
            hex(SERVER, "ana@münchen.example"),
            "45558d633917567ce9852b27b5f4cd7f"
        );
        assert_eq!(
            hex("https://api.rckeep.com", "ana@example.com"),
            "c9b6b24da6857595eb096b502d6ea86e"
        );
        // A part moved from one field to the next is another salt too.
        assert_ne!(
            hex(SERVER, "a@b.example"),
            hex(&SERVER[..29], "a@b.example")
        );
    }

    /// Reads a file of vectors that the service's tests read too.
    fn vectors(name: &str) -> Vec<std::collections::HashMap<String, String>> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../api/tests/vectors")
            .join(name);
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn every_spelling_the_service_takes_for_one_address_is_stretched_with_one_salt() {
        for vector in vectors("emails.json") {
            let (typed, canonical) = (&vector["typed"], &vector["canonical"]);
            assert_eq!(&canonical_email(typed), canonical);
            assert_eq!(&canonical_email(canonical), canonical);
            assert_eq!(
                KdfParams::for_new_password(SERVER, typed),
                KdfParams::for_new_password(SERVER, canonical)
            );
        }
    }

    #[test]
    fn an_address_that_is_none_still_has_a_spelling() {
        for (typed, canonical) in [
            ("", "@"),
            ("Ana", "ana@"),
            ("a@", "a@"),
            ("a@b.example/c", "a@b.example/c"),
            ("a@B.example:80", "a@b.example:80"),
            ("a@b@C.example", "a@b@c.example"),
            ("a@b c", "a@b c"),
        ] {
            assert_eq!(canonical_email(typed), canonical, "{typed:?}");
        }
    }

    #[test]
    fn what_cannot_be_at_the_ends_of_an_address_is_no_part_of_it() {
        for around in [
            "\u{200b}", "\u{2060}", "\u{feff}", "\u{ad}", "\u{200e}", "\u{a0}", " \t\n", "<", ">",
            "\"", "\u{202e}", "\u{34f}", "\u{115f}", "\u{1160}", "\u{17b4}", "\u{17b5}",
            "\u{3164}", "\u{ffa0}",
        ] {
            for typed in [
                format!("{around}ana@example.com"),
                format!("ana@example.com{around}"),
                format!("{around}Ana@example.com{around}"),
            ] {
                assert_eq!(canonical_email(&typed), "ana@example.com", "{typed:?}");
            }
        }
        // What a name may begin with stays.
        for kept in [
            "_ana@example.com",
            "+ana@example.com",
            "e\u{301}va@example.com",
        ] {
            let composed: String = kept.nfc().collect();
            assert_eq!(canonical_email(kept), composed);
        }
    }

    #[test]
    fn google_is_asked_with_the_nonce_the_service_computes() {
        for vector in vectors("google-nonces.json") {
            assert_eq!(
                google_nonce(&vector["server"], &vector["seed"]),
                vector["nonce"]
            );
        }
    }

    #[test]
    fn github_is_asked_with_the_verifier_the_service_computes() {
        for vector in vectors("github-verifiers.json") {
            let verifier = github_verifier(&vector["server"], &vector["seed"]);
            assert_eq!(verifier, vector["verifier"]);
            assert_eq!(verifier.len(), 43);
        }
    }

    #[test]
    fn a_proof_is_another_at_another_server_and_for_another_use() {
        let other = "https://api.rckeep.com";
        let phrase = RecoveryPhrase::parse(KAT_PHRASE).unwrap();
        let words = ApprovalWords::parse(KAT_APPROVAL_TEXT).unwrap();
        let elsewhere = words.derive(CHALLENGE_ID, other).unwrap();
        assert_ne!(
            password_key().auth_key(SERVER),
            password_key().auth_key(other)
        );
        assert_ne!(phrase.auth_key(SERVER), phrase.auth_key(other));
        assert_ne!(elsewhere.auth, approval_keys().auth);
        // The key that wraps goes to no server, so it is the same everywhere.
        assert_eq!(elsewhere.wrap, approval_keys().wrap);
        assert_ne!(
            proof(&[1; 32], "ck1/auth", SERVER),
            proof(&[1; 32], "ck1/rec-auth", SERVER)
        );
        assert_ne!(proof(&[1; 32], "ab", "c"), proof(&[1; 32], "a", "bc"));
    }

    #[test]
    fn the_password_gives_the_known_keys() {
        let key = password_key();
        assert_eq!(key.as_bytes(), &key32(KAT_PK));
        assert_eq!(key.auth_key(SERVER).as_bytes(), &key32(KAT_AUTH));
        assert_eq!(key.wrap_key().as_bytes(), &key32(KAT_WRAP));
    }

    #[test]
    fn another_password_gives_another_key() {
        let other = PasswordKey::derive("correct horse battery stapl3", &floor_params()).unwrap();
        assert_ne!(&other, password_key());
    }

    #[test]
    fn a_password_in_nfd_and_in_nfc_gives_the_same_known_keys() {
        // The same text with its diacritics composed (NFC) and split into combining marks (NFD).
        let nfc = "parol\u{103}-\u{15f}i-\u{163}ar\u{103}-Zx9";
        let nfd = "parola\u{306}-s\u{327}i-t\u{327}ara\u{306}-Zx9";
        assert_ne!(nfc, nfd);
        for password in [nfc, nfd] {
            let key = PasswordKey::derive(password, &floor_params()).unwrap();
            assert_eq!(key.as_bytes(), &key32(KAT_NFC_PK));
            assert_eq!(key.auth_key(SERVER).as_bytes(), &key32(KAT_NFC_AUTH));
            assert_eq!(key.wrap_key().as_bytes(), &key32(KAT_NFC_WRAP));
        }
    }

    #[test]
    fn the_floor_reads_a_password_the_same_in_nfd_and_nfc() {
        for nfc in [
            "\u{e9}\u{e0}\u{fc}\u{f6}\u{e7}\u{f1}\u{df}\u{f8}\u{e5}\u{e6}\u{153}",
            "\u{e9}\u{e0}\u{fc}\u{f6}\u{e7}\u{f1}\u{df}\u{f8}\u{e5}\u{e6}\u{153}k",
            "\u{e9}\u{e0}\u{fc}\u{f6}\u{e7}\u{f1}\u{df}\u{f8}\u{e5}\u{e6}\u{153}kx!",
            "parol\u{103}-\u{15f}i-\u{163}ar\u{103}-Zx9",
        ] {
            let nfd: String = nfc.nfd().collect();
            assert!(nfd.chars().count() > nfc.chars().count());
            assert_eq!(
                check_password(&nfd, EMAIL),
                check_password(nfc, EMAIL),
                "{nfc}"
            );
        }
    }

    #[test]
    fn the_words_give_the_known_keys() {
        let entropy: [u8; 32] = core::array::from_fn(|i| i as u8);
        let phrase = RecoveryPhrase(Zeroizing::new(entropy));
        assert_eq!(phrase.text().as_str(), KAT_PHRASE);
        assert_eq!(phrase.auth_key(SERVER).as_bytes(), &key32(KAT_REC_AUTH));
        assert_eq!(phrase.wrap_key().as_bytes(), &key32(KAT_REC_WRAP));
        assert_eq!(RecoveryPhrase::parse(KAT_PHRASE).unwrap(), phrase);
    }

    #[test]
    fn the_all_zero_phrase_is_the_published_bip39_one() {
        let phrase = RecoveryPhrase(Zeroizing::new([0u8; 32]));
        let expected = format!("{}art", "abandon ".repeat(23));
        assert_eq!(phrase.text().as_str(), expected);
    }

    #[test]
    fn a_generated_phrase_has_24_words_and_reads_back() {
        let phrase = RecoveryPhrase::generate().unwrap();
        assert_eq!(phrase.words().len(), 24);
        assert_eq!(RecoveryPhrase::parse(&phrase.text()).unwrap(), phrase);
        assert_ne!(RecoveryPhrase::generate().unwrap(), phrase);
    }

    #[test]
    fn a_typed_phrase_may_have_any_case_and_spacing() {
        let phrase = RecoveryPhrase::parse(KAT_PHRASE).unwrap();
        let messy = format!("  {}\n", KAT_PHRASE.to_uppercase().replace(' ', " \t "));
        assert_eq!(RecoveryPhrase::parse(&messy).unwrap(), phrase);
    }

    #[test]
    fn a_phrase_that_is_not_24_valid_words_is_refused() {
        let words: Vec<&str> = KAT_PHRASE.split(' ').collect();
        let swapped = [&words[1], &words[0]]
            .into_iter()
            .chain(&words[2..])
            .copied()
            .collect::<Vec<_>>()
            .join(" ");
        let unknown = KAT_PHRASE.replacen("abandon", "abandonn", 1);
        let twelve = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        for text in [
            "",
            "   ",
            &words[..23].join(" "),
            &format!("{KAT_PHRASE} art"),
            &swapped,
            &unknown,
            twelve,
        ] {
            assert_eq!(
                RecoveryPhrase::parse(text),
                Err(KeysError::InvalidWords),
                "{text}"
            );
        }
    }

    #[test]
    fn the_approval_words_give_the_known_keys() {
        let keys = approval_keys();
        assert_eq!(keys.wrap.as_bytes(), &key32(KAT_APPROVAL_WRAP));
        assert_eq!(keys.auth.as_bytes(), &key32(KAT_APPROVAL_AUTH));
    }

    #[test]
    fn another_challenge_gives_other_approval_keys() {
        let words = ApprovalWords::parse(KAT_APPROVAL_TEXT).unwrap();
        let other = words.derive("another-challenge", SERVER).unwrap();
        assert_ne!(other.wrap, approval_keys().wrap);
        assert_ne!(other.auth, approval_keys().auth);
    }

    #[test]
    fn generated_approval_words_are_six_listed_words_that_read_back() {
        for _ in 0..200 {
            let words = ApprovalWords::generate().unwrap();
            let text = words.text();
            let parts: Vec<&str> = text.split(' ').collect();
            assert_eq!(parts.len(), 6);
            for part in parts {
                assert!(Language::English.find_word(part).is_some(), "{part}");
            }
            assert_eq!(ApprovalWords::parse(&text).unwrap(), words);
        }
        assert_ne!(
            ApprovalWords::generate().unwrap(),
            ApprovalWords::generate().unwrap()
        );
    }

    #[test]
    fn typed_approval_words_may_have_any_case_and_spacing() {
        let expected = ApprovalWords::parse(KAT_APPROVAL_TEXT).unwrap();
        for text in [
            "ABANDON ABILITY ZOO LENGTH ABSTRACT DIRECT",
            "  abandon ability zoo length abstract direct  ",
            "abandon   ability\tzoo\nlength  abstract direct",
            "Abandon Ability Zoo Length Abstract Direct",
        ] {
            assert_eq!(ApprovalWords::parse(text).unwrap(), expected, "{text:?}");
        }
        assert_eq!(expected.text().as_str(), KAT_APPROVAL_TEXT);
    }

    #[test]
    fn mistyped_approval_words_are_refused() {
        for text in [
            "",
            "abandon ability zoo length abstract",
            "abandon ability zoo length abstract direct direct",
            "abandon ability zoo length abstract directt",
            "abandon ability zoo length abstract dirctn",
            "abandon ability zoo length abstract notaword",
            "abandonability zoo length abstract direct",
            "abandon,ability zoo length abstract direct",
            "zoo zoo zoo zoo zoo zoo",
            "abandon ability zoo length abstract abandon",
            "abandon abandon zoo length abstract direct",
            "abandon ability zoo length abstract 123456",
            KAT_PHRASE,
        ] {
            assert_eq!(
                ApprovalWords::parse(text),
                Err(KeysError::InvalidWords),
                "{text:?}"
            );
        }
    }

    /// The same key bytes bound to another slot, which no caller can build, to see what the slot is worth.
    fn with_slot(key: &WrapKey, slot: Slot) -> WrapKey {
        WrapKey::bound(Zeroizing::new(*key.as_bytes()), slot)
    }

    #[test]
    fn the_account_key_wraps_to_the_known_blob_in_each_slot() {
        let key = password_key().wrap_key();
        let phrase = RecoveryPhrase::parse(KAT_PHRASE).unwrap().wrap_key();
        let cases = [
            (&key, KAT_WRAPPED_PASSWORD),
            (&phrase, KAT_WRAPPED_RECOVERY),
            (&approval_keys().wrap, KAT_WRAPPED_APPROVAL),
        ];
        for (wrap_key, expected) in cases {
            let wrapped =
                wrap_with_nonce(&account_key(), wrap_key, account_id(), &nonce()).unwrap();
            assert_eq!(to_hex(&wrapped), expected, "{wrap_key:?}");
            let opened = unwrap_account_key(&hex(expected), wrap_key, account_id()).unwrap();
            assert_eq!(opened, account_key());
        }
    }

    #[test]
    fn a_wrap_key_knows_the_slot_it_was_derived_for() {
        assert_eq!(
            password_key().wrap_key().slot,
            Slot::Password(floor_params())
        );
        assert_eq!(password_key().params(), &floor_params());
        let phrase = RecoveryPhrase::parse(KAT_PHRASE).unwrap();
        assert_eq!(phrase.wrap_key().slot, Slot::Recovery);
        assert_eq!(
            approval_keys().wrap.slot,
            Slot::Approval(CHALLENGE_ID.to_owned())
        );
    }

    #[test]
    fn a_wrapped_key_opens_and_every_wrap_is_new() {
        let wrap_key = password_key().wrap_key();
        let ak = AccountKey::generate().unwrap();
        let first = wrap_account_key(&ak, &wrap_key, account_id()).unwrap();
        let second = wrap_account_key(&ak, &wrap_key, account_id()).unwrap();
        assert_ne!(first, second);
        assert_eq!(first.len(), 1 + 24 + 32 + 16);
        for wrapped in [first, second] {
            assert_eq!(
                unwrap_account_key(&wrapped, &wrap_key, account_id()).unwrap(),
                ak
            );
        }
    }

    #[test]
    fn a_wrapped_key_fails_when_any_bound_field_or_the_key_changes() {
        let wrap_key = password_key().wrap_key();
        let wrapped = hex(KAT_WRAPPED_PASSWORD);
        let open = |key: &WrapKey, account: Uuid| unwrap_account_key(&wrapped, key, account);
        assert!(open(&wrap_key, account_id()).is_ok());

        let mut changed = vec![];
        for (m, t, p) in [(262_145, 3, 4), (262_144, 4, 4), (262_144, 3, 5)] {
            changed.push(KdfParams::new(salt(), m, t, p).unwrap());
        }
        let mut other_salt = salt();
        other_salt[15] ^= 1;
        changed.push(KdfParams::new(other_salt, 262_144, 3, 4).unwrap());
        for params in changed {
            let other = with_slot(&wrap_key, Slot::Password(params));
            assert_eq!(open(&other, account_id()), Err(KeysError::Decrypt));
        }

        let other_account = Uuid::from_bytes([9; 16]);
        assert_eq!(open(&wrap_key, other_account), Err(KeysError::Decrypt));
        for slot in [Slot::Recovery, Slot::Approval(CHALLENGE_ID.to_owned())] {
            let other = with_slot(&wrap_key, slot);
            assert_eq!(open(&other, account_id()), Err(KeysError::Decrypt));
        }
        let wrong_key = WrapKey::bound(Zeroizing::new([7; 32]), wrap_key.slot.clone());
        assert_eq!(open(&wrong_key, account_id()), Err(KeysError::Decrypt));
    }

    #[test]
    fn a_wrapped_key_for_an_approval_is_bound_to_its_challenge() {
        let wrapped = hex(KAT_WRAPPED_APPROVAL);
        let wrap_key = &approval_keys().wrap;
        let with = |challenge_id: &str| {
            let other = with_slot(wrap_key, Slot::Approval(challenge_id.to_owned()));
            unwrap_account_key(&wrapped, &other, account_id())
        };
        assert!(with(CHALLENGE_ID).is_ok());
        for other in [
            "",
            "9f1c2e4a-5b6d-4e7f-8a9b-0c1d2e3f4a5c",
            "9F1C2E4A-5B6D-4E7F-8A9B-0C1D2E3F4A5B",
        ] {
            assert_eq!(with(other), Err(KeysError::Decrypt), "{other:?}");
        }
    }

    #[test]
    fn a_damaged_wrapped_key_is_an_error_never_a_panic() {
        let wrap_key = password_key().wrap_key();
        let wrapped = hex(KAT_WRAPPED_PASSWORD);
        let open = |blob: &[u8]| unwrap_account_key(blob, &wrap_key, account_id());

        for len in 0..wrapped.len() {
            assert!(open(&wrapped[..len]).is_err(), "truncated to {len}");
        }
        for byte in 1..wrapped.len() {
            for bit in 0..8 {
                let mut damaged = wrapped.clone();
                damaged[byte] ^= 1 << bit;
                assert!(open(&damaged).is_err(), "byte {byte} bit {bit}");
            }
        }
        let mut longer = wrapped.clone();
        longer.push(0);
        assert_eq!(open(&longer), Err(KeysError::Decrypt));
        let mut newer = wrapped.clone();
        newer[0] = 2;
        assert_eq!(open(&newer), Err(KeysError::UnsupportedVersion(2)));
        assert_eq!(open(&[]), Err(KeysError::Malformed));
    }

    #[test]
    fn a_key_that_opens_to_the_wrong_length_is_malformed() {
        let wrap_key = WrapKey::bound(Zeroizing::new([5; 32]), Slot::Recovery);
        let aad = wrap_key.slot.aad(account_id());
        let short = seal_with_nonce(wrap_key.as_bytes(), &nonce(), &aad, &[1u8; 31]).unwrap();
        assert_eq!(
            unwrap_account_key(&short, &wrap_key, account_id()),
            Err(KeysError::Malformed)
        );
    }

    #[test]
    fn the_item_key_is_the_known_one() {
        assert_eq!(item_key().as_bytes(), &key32(KAT_ITEM_KEY));
    }

    #[test]
    fn items_seal_to_the_known_blobs() {
        let cases = [
            (b"hello".to_vec(), 553, KAT_ITEM_SHORT_SHA256),
            (long_plaintext(), 1065, KAT_ITEM_LONG_SHA256),
        ];
        for (plaintext, len, digest) in cases {
            let sealed =
                seal_item_with_nonce(&item_key(), &context(), &plaintext, &nonce()).unwrap();
            assert_eq!(sealed.len(), len);
            assert_eq!(to_hex(&Sha256::digest(&sealed)), digest);
            assert_eq!(
                open_item(&item_key(), &context(), &sealed)
                    .unwrap()
                    .as_slice(),
                plaintext
            );
        }
    }

    #[test]
    fn items_pad_to_a_multiple_of_512_with_a_four_byte_prefix() {
        // (plaintext length, padded length): the prefix pushes 509 bytes into a second block.
        for (len, padded) in [
            (0, 512),
            (1, 512),
            (507, 512),
            (508, 512),
            (509, 1024),
            (4096, 4608),
        ] {
            let plaintext: Vec<u8> = (0..len).map(|i| (i % 256) as u8).collect();
            let sealed = seal_item(&item_key(), &context(), &plaintext).unwrap();
            assert_eq!(sealed.len(), 1 + 24 + padded + 16, "length {len}");
            assert_eq!(sealed[0], 1);
            let opened = open_item(&item_key(), &context(), &sealed).unwrap();
            assert_eq!(opened.as_slice(), plaintext, "length {len}");
        }
    }

    #[test]
    fn every_item_seal_uses_a_new_nonce() {
        let first = seal_item(&item_key(), &context(), b"same").unwrap();
        let second = seal_item(&item_key(), &context(), b"same").unwrap();
        assert_ne!(first[1..25], second[1..25]);
        assert_ne!(first, second);
    }

    #[test]
    fn an_item_fails_when_any_bound_field_or_the_key_changes() {
        let sealed = seal_item(&item_key(), &context(), b"secret").unwrap();
        let open = |key: &ItemKey, context: &ItemContext<'_>| open_item(key, context, &sealed);
        assert!(open(&item_key(), &context()).is_ok());

        let changed = [
            ItemContext {
                account_id: Uuid::from_bytes([1; 16]),
                ..context()
            },
            ItemContext {
                item_id: Uuid::from_bytes([1; 16]),
                ..context()
            },
            ItemContext {
                kind: "phrase",
                ..context()
            },
            ItemContext {
                kind: "Storage",
                ..context()
            },
            ItemContext {
                revision: 8,
                ..context()
            },
            ItemContext {
                revision: 6,
                ..context()
            },
        ];
        for other in &changed {
            assert_eq!(
                open(&item_key(), other),
                Err(KeysError::Decrypt),
                "{other:?}"
            );
        }
        let wrong = ItemKey::from_bytes([3; 32]);
        assert_eq!(open(&wrong, &context()), Err(KeysError::Decrypt));
    }

    #[test]
    fn a_damaged_item_is_an_error_never_a_panic() {
        let sealed = seal_item(&item_key(), &context(), b"secret").unwrap();
        let open = |blob: &[u8]| open_item(&item_key(), &context(), blob);

        for len in 0..sealed.len() {
            assert!(open(&sealed[..len]).is_err(), "truncated to {len}");
        }
        for byte in 1..sealed.len() {
            let mut damaged = sealed.clone();
            damaged[byte] ^= 1 << (byte % 8);
            assert!(open(&damaged).is_err(), "byte {byte}");
        }
        let mut longer = sealed.clone();
        longer.push(0);
        assert_eq!(open(&longer), Err(KeysError::Decrypt));
        let mut newer = sealed.clone();
        newer[0] = 0;
        assert_eq!(open(&newer), Err(KeysError::UnsupportedVersion(0)));
        assert_eq!(open(&[]), Err(KeysError::Malformed));
    }

    #[test]
    fn an_authentic_item_with_a_wrong_shape_is_malformed() {
        let aad = context().aad();
        let seal = |padded: Vec<u8>| {
            seal_with_nonce(item_key().as_bytes(), &nonce(), &aad, &padded).unwrap()
        };
        let block = |prefix: u32| {
            let mut padded = vec![0u8; 512];
            padded[..4].copy_from_slice(&prefix.to_be_bytes());
            padded
        };
        let mut dirty_padding = block(1);
        dirty_padding[300] = 1;
        let mut two_blocks = block(1);
        two_blocks.resize(1024, 0);
        for (name, padded) in [
            ("shorter than the prefix", vec![0, 0]),
            ("not a multiple of 512", vec![0; 500]),
            ("prefix beyond the data", block(509)),
            ("prefix far beyond the data", block(u32::MAX)),
            ("padding that is not zero", dirty_padding),
            ("more padding than needed", two_blocks),
            ("empty", vec![]),
        ] {
            assert_eq!(
                open_item(&item_key(), &context(), &seal(padded)),
                Err(KeysError::Malformed),
                "{name}"
            );
        }
        assert!(
            open_item(&item_key(), &context(), &seal(block(0)))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            open_item(&item_key(), &context(), &seal(block(508)))
                .unwrap()
                .len(),
            508
        );
    }

    #[test]
    fn the_password_floor_is_judged_at_its_edges() {
        assert_eq!(judge_password(12, 14.0), Ok(()));
        assert_eq!(judge_password(12, 13.999), Err(WeakPassword::TooGuessable));
        assert_eq!(judge_password(11, 14.0), Err(WeakPassword::TooShort));
        assert_eq!(judge_password(13, 20.0), Ok(()));
        assert_eq!(judge_password(0, 0.0), Err(WeakPassword::TooShort));
        // When both rules fail the length is the one reported.
        assert_eq!(judge_password(3, 2.0), Err(WeakPassword::TooShort));
    }

    #[test]
    fn real_passwords_fall_on_the_right_side_of_the_floor() {
        assert_eq!(check_password("", EMAIL), Err(WeakPassword::TooShort));
        assert_eq!(
            check_password("k7#Qm2$vL9@", EMAIL),
            Err(WeakPassword::TooShort)
        );
        // zxcvbn counts a random character as ten guesses, so twelve of them are only 10^12.
        assert_eq!(
            check_password("k7#Qm2$vL9@x", EMAIL),
            Err(WeakPassword::TooGuessable)
        );
        assert_eq!(
            check_password("k7#Qm2$vL9@xZ", EMAIL),
            Err(WeakPassword::TooGuessable)
        );
        assert_eq!(check_password("k7#Qm2$vL9@xZ4", EMAIL), Ok(()));
        assert_eq!(check_password("k7#Qm2$vL9@xZ4!r", EMAIL), Ok(()));
        assert_eq!(
            check_password("correct horse battery staple", EMAIL),
            Ok(())
        );
        for weak in [
            "passwordpassword",
            "123456789012",
            "qwertyuiopas",
            "aaaaaaaaaaaaaaaa",
        ] {
            assert_eq!(
                check_password(weak, EMAIL),
                Err(WeakPassword::TooGuessable),
                "{weak}"
            );
        }
    }

    #[test]
    fn the_length_floor_counts_characters_not_bytes() {
        // Eleven two-byte characters are 22 bytes, and still too short.
        assert_eq!(
            check_password("éàüöçñßøåæœ", EMAIL),
            Err(WeakPassword::TooShort)
        );
        assert_eq!(
            check_password("éàüöçñßøåæœk", EMAIL),
            Err(WeakPassword::TooGuessable)
        );
        assert_eq!(check_password("éàüöçñßøåæœkx!", EMAIL), Ok(()));
    }

    #[test]
    fn every_generated_passphrase_passes_the_floor() {
        for _ in 0..200 {
            let passphrase = generate_passphrase(EMAIL).unwrap();
            assert_eq!(
                check_password(&passphrase, EMAIL),
                Ok(()),
                "{}",
                passphrase.as_str()
            );
            let words: Vec<&str> = passphrase.split('-').collect();
            assert_eq!(words.len(), PASSPHRASE_WORDS);
            assert!(
                words
                    .iter()
                    .all(|word| Language::English.find_word(word).is_some())
            );
        }
        assert_ne!(
            generate_passphrase(EMAIL).unwrap(),
            generate_passphrase(EMAIL).unwrap()
        );
    }

    #[test]
    fn secrets_print_nothing_of_their_content() {
        let key = AccountKey::from_bytes([0xAB; 32]);
        let phrase = RecoveryPhrase::parse(KAT_PHRASE).unwrap();
        let words = ApprovalWords::parse(KAT_APPROVAL_TEXT).unwrap();
        let shown = [
            format!("{key:?}"),
            format!("{phrase:?}"),
            format!("{words:?}"),
            format!("{:?}", password_key()),
            format!("{:?}", approval_keys().auth),
        ];
        assert_eq!(shown[0], "AccountKey { .. }");
        assert_eq!(shown[1], "RecoveryPhrase { .. }");
        assert_eq!(shown[2], "ApprovalWords { .. }");
        for text in shown {
            assert!(!text.contains("171") && !text.contains("abandon") && !text.contains("ab"));
        }
    }

    #[test]
    fn secrets_compare_by_value() {
        let mut other = [0xAB; 32];
        assert_eq!(AuthKey::from_bytes(other), AuthKey::from_bytes([0xAB; 32]));
        other[31] ^= 1;
        assert_ne!(AuthKey::from_bytes(other), AuthKey::from_bytes([0xAB; 32]));
        other[31] ^= 1;
        other[0] ^= 1;
        assert_ne!(AuthKey::from_bytes(other), AuthKey::from_bytes([0xAB; 32]));
    }

    #[test]
    fn a_password_made_of_the_email_or_the_product_is_too_guessable() {
        // Each part is 14 or more random letters, so it passes for anybody else's address.
        for part in [
            "kzrvqmtjwhxbnpl@wqjxvkzmplhgbfd.org",
            "KzrvqMtjwhxbnpl@Wqjxvkzmplhgbfd.Org",
            "kzrvqmtjwhxbnpl",
            "wqjxvkzmplhgbfd.org",
            "wqjxvkzmplhgbfd",
        ] {
            assert_eq!(check_password(part, "x@y.org"), Ok(()), "{part}");
            assert_eq!(
                check_password(part, EMAIL),
                Err(WeakPassword::TooGuessable),
                "{part}"
            );
        }
        for weak in ["Rckeep-Rckeep-2026", "rckeep.com-2026", "rckeeprckeep"] {
            assert_eq!(
                check_password(weak, EMAIL),
                Err(WeakPassword::TooGuessable),
                "{weak}"
            );
        }
    }

    #[test]
    fn the_personal_words_are_the_address_its_variants_and_the_product() {
        let words = personal_words("  Owner.Name@Example-Mail.Org ");
        assert_eq!(
            words,
            [
                "owner.name@example-mail.org",
                "owner.name",
                "ownername",
                "example-mail.org",
                "example-mail",
                "ownername@example-mail.org",
                "rckeep",
                "rckeep.com"
            ]
        );
        assert_eq!(personal_words(""), ["rckeep", "rckeep.com"]);
        assert_eq!(
            personal_words("no-at-sign"),
            ["no-at-sign", "rckeep", "rckeep.com"]
        );
        let words = personal_words("A.B+tag@mail.shop.example.ro");
        for expected in [
            "a.b+tag@mail.shop.example.ro",
            "a.b",
            "ab",
            "mail.shop.example.ro",
            "shop.example.ro",
            "example.ro",
            "mail",
            "shop",
            "example",
            "ab@example.ro",
            "a.b@shop.example.ro",
        ] {
            assert!(words.iter().any(|word| word == expected), "{expected}");
        }
        assert!(!words.iter().any(|word| word == "ro"));
    }

    #[test]
    fn an_address_far_longer_than_one_can_be_costs_no_more_than_the_longest_address() {
        let long = format!("owner@{}example.org", "a.".repeat(5_000));
        let cut = personal_words(&long);
        let bytes: usize = cut.iter().map(String::len).sum();
        assert!(bytes < 100_000, "{bytes} bytes of words for one address");
        assert_eq!(personal_words(&"a".repeat(1_000))[0].len(), 254);
        // The cut falls between characters.
        let accented = format!("owner@{}.org", "é".repeat(300));
        assert!(
            personal_words(&accented)
                .iter()
                .all(|word| word.len() <= 3 * MAX_ADDRESS)
        );
    }

    #[test]
    fn the_address_is_guessed_without_dots_or_tag_and_at_any_parent_domain() {
        assert_eq!(
            check_password("ionpopescu1985@gmail.com", "ion.popescu1985@gmail.com"),
            Err(WeakPassword::TooGuessable)
        );
        assert_eq!(
            check_password(
                "office@popescu-consulting.ro",
                "office@mail.popescu-consulting.ro"
            ),
            Err(WeakPassword::TooGuessable)
        );
        // Made of random letters, each of these passes for another address.
        for variant in [
            "kzrvq.mtjwhxbnpl",
            "kzrvqmtjwhxbnpl",
            "kzrvq.mtjwhxbnpl@wqjxvkzmplhgbfd.org",
            "kzrvqmtjwhxbnpl@wqjxvkzmplhgbfd.org",
            "kzrvqmtjwhxbnpl@mail.wqjxvkzmplhgbfd.org",
            "mail.wqjxvkzmplhgbfd.org",
            "wqjxvkzmplhgbfd.org",
            "wqjxvkzmplhgbfd",
        ] {
            assert_eq!(check_password(variant, "x@y.org"), Ok(()), "{variant}");
            assert_eq!(
                check_password(variant, TAGGED_EMAIL),
                Err(WeakPassword::TooGuessable),
                "{variant}"
            );
        }
    }

    #[test]
    fn an_address_in_nfd_or_nfc_refuses_the_password_in_either_form() {
        let nfc = "kzrvqmtjwhxbnp\u{e9}@wqjxvkzmplhgbfd.org";
        let nfd = "kzrvqmtjwhxbnpe\u{301}@wqjxvkzmplhgbfd.org";
        assert_ne!(nfc, nfd);
        for password in [nfc, nfd] {
            assert_eq!(check_password(password, "x@y.org"), Ok(()));
            for email in [nfc, nfd] {
                assert_eq!(
                    check_password(password, email),
                    Err(WeakPassword::TooGuessable),
                    "{password:?} for {email:?}"
                );
            }
        }
    }

    #[test]
    fn a_strange_address_never_stops_the_check() {
        for email in ["", "@", "a@", "@b", "a@@b", "ünï@cødé.example"] {
            assert_eq!(check_password("k7#Qm2$vL9@xZ4", email), Ok(()), "{email}");
        }
    }

    #[test]
    fn the_normalised_password_is_allocated_once() {
        for password in [
            "",
            "plain",
            "parola\u{306}-s\u{327}i",
            "\u{344}\u{344}\u{344}",
            "\u{1d15e}\u{f73}",
        ] {
            let text = normalized_password(password);
            assert_eq!(text.capacity(), password.len() * 3, "{password:?}");
            assert_eq!(text.as_str(), password.nfc().collect::<String>());
        }
    }

    #[test]
    fn costs_off_the_floor_give_the_known_keys_and_blob() {
        let params = KdfParams::new(salt(), 600_000, 4, 5).unwrap();
        let key = PasswordKey::derive(PASSWORD, &params).unwrap();
        assert_eq!(key.as_bytes(), &key32(KAT_OFF_PK));
        assert_eq!(key.auth_key(SERVER).as_bytes(), &key32(KAT_OFF_AUTH));
        let wrapped =
            wrap_with_nonce(&account_key(), &key.wrap_key(), account_id(), &nonce()).unwrap();
        assert_eq!(to_hex(&wrapped), KAT_OFF_WRAPPED);
        assert_eq!(
            unwrap_account_key(&hex(KAT_OFF_WRAPPED), &key.wrap_key(), account_id()).unwrap(),
            account_key()
        );
        // The floor's wrapper is another blob, so the costs are what the slot is bound to.
        let at_floor = password_key().wrap_key();
        assert!(unwrap_account_key(&hex(KAT_OFF_WRAPPED), &at_floor, account_id()).is_err());
    }

    #[test]
    fn a_password_is_normalised_to_nfc_and_nothing_else() {
        // Leading, trailing and doubled spaces, a ligature, a full-width letter and a no-break space all stay.
        let password = "  parola\u{306}  \u{fb01}x \u{ff21}\u{a0}b  ";
        let key = PasswordKey::derive(password, &floor_params()).unwrap();
        assert_eq!(key.as_bytes(), &key32(KAT_SP_PK));
        assert_eq!(key.auth_key(SERVER).as_bytes(), &key32(KAT_SP_AUTH));
        assert_eq!(key.wrap_key().as_bytes(), &key32(KAT_SP_WRAP));
    }

    #[test]
    fn a_revision_above_32_bits_is_bound_whole() {
        let high = ItemContext {
            revision: 0x1_0000_0007,
            ..context()
        };
        let sealed = seal_item_with_nonce(&item_key(), &high, b"hello", &nonce()).unwrap();
        assert_eq!(to_hex(&Sha256::digest(&sealed)), KAT_REV_ITEM_SHA256);
        assert!(open_item(&item_key(), &high, &sealed).is_ok());
        // Its low 32 bits are another revision.
        let low = ItemContext {
            revision: 7,
            ..context()
        };
        assert_eq!(
            open_item(&item_key(), &low, &sealed),
            Err(KeysError::Decrypt)
        );
    }

    #[test]
    fn a_challenge_id_is_taken_exactly_as_sent() {
        let words = ApprovalWords::parse(KAT_APPROVAL_TEXT).unwrap();
        let keys = words.derive(MIXED_CHALLENGE_ID, SERVER).unwrap();
        assert_eq!(keys.wrap.as_bytes(), &key32(KAT_MIXED_WRAP));
        assert_eq!(keys.auth.as_bytes(), &key32(KAT_MIXED_AUTH));
        let wrapped = wrap_with_nonce(&account_key(), &keys.wrap, account_id(), &nonce()).unwrap();
        assert_eq!(to_hex(&wrapped), KAT_MIXED_WRAPPED);
    }

    /// Counts how many different values each of the `N` byte positions took over `draws`.
    fn distinct_per_position<const N: usize>(draws: &[[u8; N]]) -> [usize; N] {
        core::array::from_fn(|at| {
            let mut seen = [false; 256];
            for draw in draws {
                seen[usize::from(draw[at])] = true;
            }
            seen.iter().filter(|&&was| was).count()
        })
    }

    /// The fewest different byte values any single draw holds, which a generator repeating one byte cannot raise.
    fn fewest_distinct_within<const N: usize>(draws: &[[u8; N]]) -> usize {
        draws
            .iter()
            .map(|draw| draw.iter().collect::<std::collections::HashSet<_>>().len())
            .min()
            .unwrap()
    }

    #[test]
    fn random_bytes_vary_in_every_position_and_never_repeat() {
        let keys: Vec<[u8; 32]> = (0..4096).map(|_| *random::<32>().unwrap()).collect();
        let nonces: Vec<[u8; 24]> = (0..4096).map(|_| *random::<24>().unwrap()).collect();
        assert!(distinct_per_position(&keys).iter().all(|&n| n >= 200));
        assert!(distinct_per_position(&nonces).iter().all(|&n| n >= 200));
        assert_eq!(
            keys.iter().collect::<std::collections::HashSet<_>>().len(),
            4096
        );
        assert_eq!(
            nonces
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            4096
        );
    }

    #[test]
    fn word_indexes_use_every_bit_and_most_of_the_list_at_every_position() {
        let mut seen = [[[false; 2]; 11]; 6];
        let mut distinct = [
            std::collections::HashSet::new(),
            std::collections::HashSet::new(),
            std::collections::HashSet::new(),
            std::collections::HashSet::new(),
            std::collections::HashSet::new(),
            std::collections::HashSet::new(),
        ];
        for _ in 0..4096 {
            let indexes = random_word_indexes::<6>().unwrap();
            for (at, &index) in indexes.iter().enumerate() {
                assert!(index < 2048);
                for bit in 0..11 {
                    seen[at][bit][usize::from((index >> bit) & 1)] = true;
                }
                distinct[at].insert(index);
            }
        }
        assert_eq!(seen, [[[true; 2]; 11]; 6]);
        for (at, set) in distinct.iter().enumerate() {
            assert!(set.len() >= 1700, "position {at}: {} distinct", set.len());
        }
    }

    #[test]
    fn what_callers_get_is_random_in_every_byte() {
        let wrapped_nonces: Vec<[u8; 24]> = (0..4096)
            .map(|_| {
                let wrapped =
                    wrap_account_key(&account_key(), &password_key().wrap_key(), account_id())
                        .unwrap();
                wrapped[1..25].try_into().unwrap()
            })
            .collect();
        let sealed_nonces: Vec<[u8; 24]> = (0..4096)
            .map(|_| {
                let sealed = seal_item(&item_key(), &context(), b"x").unwrap();
                sealed[1..25].try_into().unwrap()
            })
            .collect();
        let account_keys: Vec<[u8; 32]> = (0..4096)
            .map(|_| *AccountKey::generate().unwrap().as_bytes())
            .collect();
        assert!(
            distinct_per_position(&wrapped_nonces)
                .iter()
                .all(|&n| n >= 200)
        );
        assert!(
            distinct_per_position(&sealed_nonces)
                .iter()
                .all(|&n| n >= 200)
        );
        assert!(
            distinct_per_position(&account_keys)
                .iter()
                .all(|&n| n >= 200)
        );
        assert!(fewest_distinct_within(&wrapped_nonces) >= 12);
        assert!(fewest_distinct_within(&sealed_nonces) >= 12);
        assert!(fewest_distinct_within(&account_keys) >= 16);
    }

    #[test]
    fn a_generated_phrase_does_not_repeat_one_byte_value() {
        for _ in 0..50 {
            let phrase = RecoveryPhrase::generate().unwrap();
            let distinct: std::collections::HashSet<u8> = phrase.0.iter().copied().collect();
            assert!(
                distinct.len() >= 16,
                "{} distinct byte values",
                distinct.len()
            );
        }
    }

    #[test]
    fn the_words_are_joined_into_one_allocation_and_listed_in_a_wiped_container() {
        let phrase = RecoveryPhrase::parse(KAT_PHRASE).unwrap();
        let text = phrase.text();
        assert_eq!(text.as_str(), KAT_PHRASE);
        assert_eq!(text.capacity(), 24 * 9);
        assert_eq!(phrase.words().join(" "), KAT_PHRASE);
        let approval = ApprovalWords::parse(KAT_APPROVAL_TEXT).unwrap().text();
        assert_eq!(approval.capacity(), 6 * 9);
    }
}
