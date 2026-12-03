//! Everything the account service, the network or the keys can refuse, each with a stable code the screens translate.

use thiserror::Error;

use super::wire::Item;
use crate::keys::{KeysError, WeakPassword};

/// Why a call to the account service, or the key work around it, did not finish; no variant carries a secret, a URL or a network error's text.
#[derive(Debug, Error)]
pub enum Error {
    /// The email or the password (or the words, or the Google challenge's words) is wrong; the service never says which.
    #[error("the credentials are wrong")]
    WrongCredentials,
    /// The mailed code is wrong, expired, used up or for another purpose.
    #[error("the code does not work")]
    InvalidCode,
    /// The registration or password grant is unknown, used, expired or ended by a revocation.
    #[error("the grant does not work")]
    InvalidGrant,
    /// The Google challenge or its secret is unknown, ended or expired.
    #[error("the sign-in attempt is unknown or over")]
    InvalidChallenge,
    /// Sign-up is not open for this address.
    #[error("sign-up is not open for this address")]
    RegistrationClosed,
    /// The Google account's address already has a Rckeep account that is not connected to it.
    #[error("the address already has an account")]
    AddressHasAccount,
    /// An account was created for the address, or with the id, in the meantime.
    #[error("the account already exists")]
    AccountExists,
    /// Another Mac changed the item first; the service's copy comes with the refusal.
    #[error("the item was changed elsewhere")]
    Conflict(Box<Item>),
    /// The session was ended: a 401 means that and nothing else.
    #[error("the session has ended")]
    SessionEnded,
    /// This version of the app is below the service's minimum.
    #[error("the app is too old for this service")]
    UpgradeRequired,
    /// Too many attempts; the service says for how long, in seconds, when it says.
    #[error("too many attempts")]
    TooManyAttempts {
        /// The seconds to wait, from `Retry-After`.
        retry_after: Option<u64>,
    },
    /// The address does not answer as an account service this app can talk to.
    #[error("the server is not a compatible account service")]
    IncompatibleServer {
        /// The protocol it reported, when it reported one.
        protocol: Option<u32>,
    },
    /// The service says that it is at another address than the one it was reached at.
    #[error("the service is set up for another address")]
    OtherAddress,
    /// There is no such item, approval or account.
    #[error("not found")]
    NotFound,
    /// Another signed-in Mac answered or denied the approval first.
    #[error("the request was already answered")]
    AlreadyAnswered,
    /// The account already has its one live storage.
    #[error("the account has its one storage already")]
    StorageLimit,
    /// The account holds as many items as it may.
    #[error("the account holds as many items as it may")]
    ItemLimit,
    /// The account already has its phrase item.
    #[error("the account has its words already")]
    PhraseExists,
    /// The revision the Mac named is not above the service's.
    #[error("the revision is not higher than the stored one")]
    RevisionNotHigher,
    /// The service has no Google client.
    #[error("Google sign-in is not set up on this service")]
    GoogleNotConfigured,
    /// What Google returned was not made for this client, has expired or carries another nonce.
    #[error("Google's answer is not valid")]
    GoogleTokenInvalid,
    /// Google refused the code.
    #[error("Google refused the code")]
    GoogleRefused,
    /// The service could not reach Google.
    #[error("the service could not reach Google")]
    GoogleUnreachable,
    /// The account has a Google account connected already.
    #[error("a Google account is connected already")]
    GoogleConnected,
    /// The Google account is connected to another Rckeep account.
    #[error("the Google account belongs to another account")]
    GoogleInUse,
    /// The account has no Google account connected.
    #[error("no Google account is connected")]
    GoogleNotConnected,
    /// The service has no GitHub client.
    #[error("GitHub sign-in is not set up on this service")]
    GitHubNotConfigured,
    /// GitHub refused the code.
    #[error("GitHub refused the code")]
    GitHubRefused,
    /// The service could not reach GitHub.
    #[error("the service could not reach GitHub")]
    GitHubUnreachable,
    /// The GitHub account has no primary address that GitHub has verified.
    #[error("the GitHub account has no verified primary address")]
    GitHubNoEmail,
    /// The account has a GitHub account connected already.
    #[error("a GitHub account is connected already")]
    GitHubConnected,
    /// The GitHub account is connected to another Rckeep account.
    #[error("the GitHub account belongs to another account")]
    GitHubInUse,
    /// The account has no GitHub account connected.
    #[error("no GitHub account is connected")]
    GitHubNotConnected,
    /// The service refused the shape of the request, which only a bug or another protocol explains.
    #[error("the service refused the request")]
    Rejected,
    /// The service failed.
    #[error("the service failed")]
    Server,
    /// The service could not be reached: nothing was sent.
    #[error("the service cannot be reached")]
    Unreachable,
    /// The request may have arrived but no answer came back in time.
    #[error("no answer came back")]
    NoAnswer,
    /// The address is not a plain `https://host[:port]`.
    #[error("the address is not valid")]
    InvalidAddress,
    /// The address is not HTTPS.
    #[error("the address is not secure")]
    NotHttps,
    /// The server's certificate is not valid for its name.
    #[error("the certificate is not valid")]
    InvalidCertificate,
    /// The server sent the app to another origin, to HTTP, or answered a write with a redirect.
    #[error("the redirect was refused")]
    RedirectRefused,
    /// The answer is not in the shape the contract gives, or is too large.
    #[error("the answer is not understood")]
    Malformed,
    /// The Keychain refused to read or write the item.
    #[error("the Keychain refused")]
    Keychain,
    /// rclone refused to take the remotes of a changed connection.
    #[error("rclone refused the connection")]
    Engine,
    /// The password is below the floor.
    #[error("the password is too weak")]
    WeakPassword(WeakPassword),
    /// A key operation failed, such as parameters outside the accepted range or a slot that does not open.
    #[error("key operation failed")]
    Keys(KeysError),
}

impl Error {
    /// The stable code the screens translate.
    pub fn code(&self) -> &'static str {
        match self {
            Error::WrongCredentials => "wrong_credentials",
            Error::InvalidCode => "invalid_code",
            Error::InvalidGrant => "invalid_grant",
            Error::InvalidChallenge => "invalid_challenge",
            Error::RegistrationClosed => "registration_closed",
            Error::AddressHasAccount => "address_has_account",
            Error::AccountExists => "account_exists",
            Error::Conflict(_) => "conflict",
            Error::SessionEnded => "session_ended",
            Error::UpgradeRequired => "upgrade_required",
            Error::TooManyAttempts { .. } => "too_many_attempts",
            Error::IncompatibleServer { .. } => "incompatible_server",
            Error::OtherAddress => "other_address",
            Error::NotFound => "not_found",
            Error::AlreadyAnswered => "already_answered",
            Error::StorageLimit => "storage_limit",
            Error::ItemLimit => "item_limit",
            Error::PhraseExists => "phrase_exists",
            Error::RevisionNotHigher => "revision_not_higher",
            Error::GoogleNotConfigured => "google_not_configured",
            Error::GoogleTokenInvalid => "google_token_invalid",
            Error::GoogleRefused => "google_refused",
            Error::GoogleUnreachable => "google_unreachable",
            Error::GoogleConnected => "google_connected",
            Error::GoogleInUse => "google_in_use",
            Error::GoogleNotConnected => "google_not_connected",
            Error::GitHubNotConfigured => "github_not_configured",
            Error::GitHubRefused => "github_refused",
            Error::GitHubUnreachable => "github_unreachable",
            Error::GitHubNoEmail => "github_no_email",
            Error::GitHubConnected => "github_connected",
            Error::GitHubInUse => "github_in_use",
            Error::GitHubNotConnected => "github_not_connected",
            Error::Rejected => "request_rejected",
            Error::Server => "server_error",
            Error::Unreachable => "unreachable",
            Error::NoAnswer => "no_answer",
            Error::InvalidAddress => "invalid_address",
            Error::NotHttps => "not_https",
            Error::InvalidCertificate => "invalid_certificate",
            Error::RedirectRefused => "redirect_refused",
            Error::Malformed => "malformed_answer",
            Error::Keychain => "keychain",
            Error::Engine => "engine_failed",
            Error::WeakPassword(WeakPassword::TooShort) => "password_too_short",
            Error::WeakPassword(WeakPassword::TooGuessable) => "password_too_guessable",
            Error::Keys(KeysError::ParamsOutOfRange) => "kdf_out_of_range",
            Error::Keys(KeysError::InvalidWords) => "invalid_words",
            Error::Keys(KeysError::Decrypt) => "decrypt_failed",
            Error::Keys(_) => "key_error",
        }
    }

    /// Turns the code of a refusal into the error it stands for, whatever the status, or `None` for a code the contract does not have.
    fn from_code(code: &str, item: Option<Item>, retry_after: Option<u64>) -> Option<Self> {
        Some(match code {
            "invalid_credentials" => Error::WrongCredentials,
            "invalid_code" => Error::InvalidCode,
            "invalid_grant" => Error::InvalidGrant,
            "invalid_challenge" => Error::InvalidChallenge,
            "registration_closed" => Error::RegistrationClosed,
            "address_has_account" => Error::AddressHasAccount,
            "account_exists" => Error::AccountExists,
            "revision_conflict" => Error::Conflict(Box::new(item?)),
            "unauthenticated" => Error::SessionEnded,
            "upgrade_required" => Error::UpgradeRequired,
            "too_many_attempts" => Error::TooManyAttempts { retry_after },
            "not_found" => Error::NotFound,
            "already_answered" => Error::AlreadyAnswered,
            "storage_limit" => Error::StorageLimit,
            "item_limit" => Error::ItemLimit,
            "phrase_exists" => Error::PhraseExists,
            "revision_not_higher" => Error::RevisionNotHigher,
            "google_not_configured" => Error::GoogleNotConfigured,
            "google_token_invalid" => Error::GoogleTokenInvalid,
            "google_refused" => Error::GoogleRefused,
            "google_unreachable" => Error::GoogleUnreachable,
            "google_connected" => Error::GoogleConnected,
            "google_in_use" => Error::GoogleInUse,
            "google_not_connected" => Error::GoogleNotConnected,
            "github_not_configured" => Error::GitHubNotConfigured,
            "github_refused" => Error::GitHubRefused,
            "github_unreachable" => Error::GitHubUnreachable,
            "github_no_email" => Error::GitHubNoEmail,
            "github_connected" => Error::GitHubConnected,
            "github_in_use" => Error::GitHubInUse,
            "github_not_connected" => Error::GitHubNotConnected,
            "validation_failed"
            | "unsupported_media_type"
            | "precondition_required"
            | "invalid_redirect"
            | "method_not_allowed"
            | "payload_too_large"
            | "http_error" => Error::Rejected,
            "server_error" => Error::Server,
            _ => return None,
        })
    }

    /// Reads a refusal by its `error` code when the contract knows it; without one only a 429 or a 5xx is read by its status, since a proxy in front of the service answers 401, 404 and 426 too.
    pub(super) fn from_refusal(status: u16, retry_after: Option<u64>, body: &[u8]) -> Self {
        /// The body of a refusal.
        #[derive(serde::Deserialize)]
        struct Refusal {
            /// The stable code.
            error: String,
            /// The service's copy of an item, with a conflict.
            item: Option<Item>,
        }
        if let Some(error) = serde_json::from_slice::<Refusal>(body)
            .ok()
            .and_then(|refusal| Self::from_code(&refusal.error, refusal.item, retry_after))
        {
            return error;
        }
        match status {
            429 => Error::TooManyAttempts { retry_after },
            500..=599 => Error::Server,
            _ => Error::Malformed,
        }
    }
}

impl From<KeysError> for Error {
    /// Wraps a failed key operation.
    fn from(error: KeysError) -> Self {
        Error::Keys(error)
    }
}

impl From<WeakPassword> for Error {
    /// Wraps a password below the floor.
    fn from(error: WeakPassword) -> Self {
        Error::WeakPassword(error)
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;
    use crate::account::wire::ItemKind;

    /// One value of every variant.
    fn every_error() -> Vec<Error> {
        vec![
            Error::WrongCredentials,
            Error::InvalidCode,
            Error::InvalidGrant,
            Error::InvalidChallenge,
            Error::RegistrationClosed,
            Error::AddressHasAccount,
            Error::AccountExists,
            Error::Conflict(Box::new(Item {
                id: Uuid::nil(),
                kind: ItemKind::Storage,
                revision: 1,
                deleted: false,
                ciphertext: vec![],
            })),
            Error::SessionEnded,
            Error::UpgradeRequired,
            Error::TooManyAttempts { retry_after: None },
            Error::IncompatibleServer { protocol: None },
            Error::OtherAddress,
            Error::NotFound,
            Error::AlreadyAnswered,
            Error::StorageLimit,
            Error::ItemLimit,
            Error::PhraseExists,
            Error::RevisionNotHigher,
            Error::GoogleNotConfigured,
            Error::GoogleTokenInvalid,
            Error::GoogleRefused,
            Error::GoogleUnreachable,
            Error::GoogleConnected,
            Error::GoogleInUse,
            Error::GoogleNotConnected,
            Error::GitHubNotConfigured,
            Error::GitHubRefused,
            Error::GitHubUnreachable,
            Error::GitHubNoEmail,
            Error::GitHubConnected,
            Error::GitHubInUse,
            Error::GitHubNotConnected,
            Error::Rejected,
            Error::Server,
            Error::Unreachable,
            Error::NoAnswer,
            Error::InvalidAddress,
            Error::NotHttps,
            Error::InvalidCertificate,
            Error::RedirectRefused,
            Error::Malformed,
            Error::Keychain,
            Error::Engine,
            Error::WeakPassword(WeakPassword::TooShort),
            Error::WeakPassword(WeakPassword::TooGuessable),
            Error::Keys(KeysError::ParamsOutOfRange),
            Error::Keys(KeysError::InvalidWords),
            Error::Keys(KeysError::Decrypt),
            Error::Keys(KeysError::Malformed),
        ]
    }

    #[test]
    fn every_code_is_distinct_snake_case_text() {
        let codes: Vec<&str> = every_error().iter().map(Error::code).collect();
        let mut unique = codes.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), codes.len());
        for code in codes {
            assert!(
                code.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{code}"
            );
        }
    }

    #[test]
    fn a_code_the_contract_does_not_have_is_read_by_the_status() {
        assert_eq!(
            Error::from_refusal(403, None, br#"{"error":"new_thing"}"#).code(),
            "malformed_answer"
        );
        assert_eq!(
            Error::from_refusal(503, None, b"<html>").code(),
            "server_error"
        );
        assert_eq!(
            Error::from_refusal(429, Some(9), b"").code(),
            "too_many_attempts"
        );
    }
}
