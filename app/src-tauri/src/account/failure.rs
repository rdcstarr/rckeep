//! The failure an account command rejects with: a stable code the screens translate and, when the service said so, how long to wait.

use serde::Serialize;

use super::error::Error;
use crate::keys::{KeysError, WeakPassword};

/// What an account command rejects with; it carries a code and never a secret, an address or a network error's text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountError {
    /// A code of `AccountErrorCode` in `src/lib/accountApi.ts`.
    pub code: &'static str,
    /// The seconds to wait, with `too_many_attempts` when the service said how long.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after: Option<u64>,
}

impl AccountError {
    /// A failure with `code` and no time to wait.
    pub const fn new(code: &'static str) -> Self {
        Self {
            code,
            retry_after: None,
        }
    }

    /// The failure of a Keychain read or write, whose own text is dropped.
    pub fn keychain(_: String) -> Self {
        Self::new("keychain")
    }

    /// Turns the text a backend operation rejects with (`busy`, `updating`, `unreachable`) into its code.
    pub fn from_message(message: &str) -> Self {
        Self::new(match message {
            "busy" => "busy",
            "updating" => "updating",
            "unreachable" => "unreachable",
            _ => "other",
        })
    }

    /// Reads a refusal about the 24 words, where a wrong proof means they are not this account's.
    pub fn about_words(error: &Error) -> Self {
        match error {
            Error::WrongCredentials => Self::new("wrong_words"),
            other => Self::from(other),
        }
    }
}

impl From<&Error> for AccountError {
    /// Maps what the service, the network or the keys refused to the code the screens know.
    fn from(error: &Error) -> Self {
        let code = match error {
            Error::WrongCredentials => "wrong_credentials",
            Error::InvalidCode => "invalid_code",
            Error::InvalidGrant | Error::InvalidChallenge => "code_expired",
            Error::RegistrationClosed => "registration_closed",
            Error::AddressHasAccount | Error::AccountExists => "address_has_account",
            Error::Conflict(_) => "conflict",
            Error::SessionEnded => "session_ended",
            Error::UpgradeRequired => "upgrade_required",
            Error::TooManyAttempts { retry_after } => {
                return Self {
                    code: "too_many_attempts",
                    retry_after: *retry_after,
                };
            }
            Error::IncompatibleServer { .. }
            | Error::Malformed
            | Error::Keys(KeysError::ParamsOutOfRange) => "incompatible_server",
            Error::OtherAddress => "other_address",
            Error::AlreadyAnswered => "already_answered",
            Error::GoogleNotConfigured | Error::GitHubNotConfigured => "oauth_not_configured",
            Error::GoogleTokenInvalid
            | Error::GoogleRefused
            | Error::GoogleUnreachable
            | Error::GitHubRefused
            | Error::GitHubUnreachable => "oauth_failed",
            Error::GitHubNoEmail => "github_no_email",
            Error::GoogleInUse | Error::GitHubInUse => "oauth_in_use",
            Error::Keychain => "keychain",
            Error::Engine => "other",
            Error::Server => "server_error",
            Error::Unreachable => "unreachable",
            Error::NoAnswer => "no_answer",
            Error::InvalidAddress => "invalid_address",
            Error::NotHttps => "not_https",
            Error::InvalidCertificate => "invalid_certificate",
            Error::RedirectRefused => "redirect_refused",
            Error::WeakPassword(WeakPassword::TooShort) => "password_too_short",
            Error::WeakPassword(WeakPassword::TooGuessable) => "password_too_guessable",
            Error::Keys(KeysError::InvalidWords) => "invalid_words",
            Error::NotFound
            | Error::StorageLimit
            | Error::ItemLimit
            | Error::PhraseExists
            | Error::RevisionNotHigher
            | Error::GoogleConnected
            | Error::GoogleNotConnected
            | Error::GitHubConnected
            | Error::GitHubNotConnected
            | Error::Rejected
            | Error::Keys(_) => "other",
        };
        Self::new(code)
    }
}

impl From<Error> for AccountError {
    /// Maps an owned error as a borrowed one.
    fn from(error: Error) -> Self {
        Self::from(&error)
    }
}

impl From<WeakPassword> for AccountError {
    /// Names the rule a password failed.
    fn from(weak: WeakPassword) -> Self {
        Self::from(&Error::WeakPassword(weak))
    }
}

impl From<KeysError> for AccountError {
    /// Names a failed key operation.
    fn from(error: KeysError) -> Self {
        Self::from(&Error::Keys(error))
    }
}
