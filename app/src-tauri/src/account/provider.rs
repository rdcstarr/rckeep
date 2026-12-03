//! The providers the browser sign-in works with, and everything that is particular to each of them.

use serde::Deserialize;

use super::error::Error;
use super::oauth::Authorized;
use super::wire::OAuthCode;
use crate::keys::{github_verifier, google_nonce};

/// An identity provider the owner can sign in with in the system browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    /// Google, which vouches for an address.
    Google,
    /// GitHub, which only proves who the owner is.
    GitHub,
}

impl Provider {
    /// Where the provider's consent page is.
    pub fn authorize_endpoint(self) -> &'static str {
        match self {
            Self::Google => "https://accounts.google.com/o/oauth2/v2/auth",
            Self::GitHub => "https://github.com/login/oauth/authorize",
        }
    }

    /// What the consent page asks the owner to share.
    pub fn scope(self) -> &'static str {
        match self {
            Self::Google => "openid email",
            Self::GitHub => "user:email",
        }
    }

    /// The parameters only this provider's consent page takes, made from the attempt's `seed` and the `server` the answer is for.
    pub fn authorize_parameters(self, server: &str, seed: &str) -> Vec<(&'static str, String)> {
        match self {
            Self::Google => vec![("nonce", google_nonce(server, seed))],
            Self::GitHub => Vec::new(),
        }
    }

    /// The PKCE verifier this provider's service computes again from the attempt's `seed` and the `server`, or none when the Mac makes a random one.
    pub fn derived_verifier(self, server: &str, seed: &str) -> Option<String> {
        match self {
            Self::Google => None,
            Self::GitHub => Some(github_verifier(server, seed)),
        }
    }

    /// The service route that redeems a code, and answers which client the service has.
    pub fn exchange_path(self) -> &'static str {
        match self {
            Self::Google => "auth/google",
            Self::GitHub => "auth/github",
        }
    }

    /// The service route a new Mac asks what became of its challenge at.
    pub fn result_path(self) -> &'static str {
        match self {
            Self::Google => "auth/google/result",
            Self::GitHub => "auth/github/result",
        }
    }

    /// The service route that opens a challenge with the 24 words.
    pub fn recover_path(self) -> &'static str {
        match self {
            Self::Google => "auth/google/recover",
            Self::GitHub => "auth/github/recover",
        }
    }

    /// The service route that connects or disconnects the provider's account.
    pub fn account_path(self) -> &'static str {
        match self {
            Self::Google => "account/google",
            Self::GitHub => "account/github",
        }
    }

    /// The body the service redeems a code with, for this attempt's `authorized` browser part and this Mac's `name`.
    pub fn exchange<'a>(self, authorized: &'a Authorized, name: &'a str) -> OAuthCode<'a> {
        match self {
            Self::Google => OAuthCode::Google {
                code: &authorized.code,
                verifier: &authorized.verifier,
                redirect: &authorized.redirect,
                nonce: &authorized.seed,
                name,
            },
            Self::GitHub => OAuthCode::GitHub {
                code: &authorized.code,
                seed: &authorized.seed,
                redirect: &authorized.redirect,
                name,
            },
        }
    }

    /// The refusal for a service that has no client for this provider.
    pub fn not_configured(self) -> Error {
        match self {
            Self::Google => Error::GoogleNotConfigured,
            Self::GitHub => Error::GitHubNotConfigured,
        }
    }
}
