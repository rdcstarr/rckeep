//! The account part of the Keychain item and the session it stands for.

use uuid::Uuid;

use super::flows::SignedIn;
use super::hub::HOSTED;
use super::wire::Token;
use crate::keys::AccountKey;
use crate::storages::{Account, Item};

/// Writes bytes as lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Reads the 32 bytes of the account key from lowercase or uppercase hex.
fn unhex(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut bytes = [0u8; 32];
    for (at, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[at * 2..at * 2 + 2], 16).ok()?;
    }
    Some(bytes)
}

/// The account key kept in `account`, or none when what is kept is not one.
pub fn account_key(account: &Account) -> Option<AccountKey> {
    unhex(&account.ak).map(AccountKey::from_bytes)
}

/// The id kept in `account`, or none when what is kept is not one.
pub fn account_id(account: &Account) -> Option<Uuid> {
    Uuid::parse_str(&account.account_id).ok()
}

/// What `account` holds as a session, or none when it has ended or what is kept is damaged.
pub fn session(account: &Account) -> Option<SignedIn> {
    Some(SignedIn {
        token: Token::new(account.token.clone()?),
        account_id: account_id(account)?,
        account_key: account_key(account)?,
    })
}

/// Whether `item` still holds the account and the session of `signed`: what was asked for it may only be written while it does.
pub fn holds(item: &Item, signed: &SignedIn) -> bool {
    item.account.as_ref().is_some_and(|account| {
        account_id(account) == Some(signed.account_id)
            && account.token.as_deref() == Some(signed.token.as_str())
    })
}

/// The account service this Mac uses: the account's own, or the one chosen for signing in, or the hosted one.
pub fn server(item: Option<&Item>) -> String {
    item.and_then(|item| {
        item.account
            .as_ref()
            .map(|account| &account.server)
            .or(item.server.as_ref())
    })
    .cloned()
    .unwrap_or_else(|| HOSTED.to_string())
}

/// The choice of `server` as the Keychain item keeps it, where none stands for the hosted one.
pub fn choice(server: &str) -> Option<String> {
    (server != HOSTED).then(|| server.to_string())
}

/// The account part for a session that was just made, with the words that open the account.
pub fn account_of(
    server: &str,
    email: &str,
    signed: &SignedIn,
    words: &str,
    has_password: bool,
    google_connected: bool,
    github_connected: bool,
) -> Account {
    Account {
        server: server.to_string(),
        email: email.to_string(),
        account_id: signed.account_id.hyphenated().to_string(),
        token: Some(signed.token.as_str().to_string()),
        ak: hex(signed.account_key.as_bytes()),
        words: words.to_string(),
        has_password,
        google_connected,
        github_connected,
    }
}
