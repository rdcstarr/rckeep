//! The shapes `src/lib/accountApi.ts` names: the state of the account, what a step of a flow shows, and the approvals waiting.

use serde::Serialize;
use serde_json::{Value, json};

use crate::vault::Stage;

/// Which flow a mailed code belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Purpose {
    /// Creating an account.
    Register,
    /// Signing in with a password.
    Login,
    /// Forgot password.
    Recover,
}

/// What to show after a step of signing in, signing up or recovering.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(
    tag = "step",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AccountStep {
    /// Type the mailed code.
    Code {
        /// The address the code went to.
        email: String,
        /// The server the code goes to, which is the flow's own and not the one that is chosen by now.
        server: String,
        /// The flow it belongs to.
        purpose: Purpose,
        /// Whether another code can be asked for: not for a sign-up through a provider, whose code was mailed once.
        can_resend: bool,
    },
    /// Show the account's 24 words, then ask three of them back.
    Words {
        /// The 24 words, in order.
        words: Vec<String>,
    },
    /// Recovery: choose the new password.
    NewPassword,
    /// A browser sign-in: six words to type on another Mac.
    Approval {
        /// The six words.
        words: Vec<String>,
        /// How long the request lives.
        expires_in_seconds: u64,
    },
    /// Signed in; where the app goes next.
    Done {
        /// The stage the app continues at.
        stage: Stage,
    },
}

/// The outcome of retyping the three words asked back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Confirmed {
    /// The account exists; this is what follows.
    Yes(AccountStep),
    /// These positions were typed wrong or not at all.
    Wrong(Vec<usize>),
}

impl Serialize for Confirmed {
    /// Writes the `{ ok: true, next }` or `{ ok: false, wrong }` union the screens read.
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Confirmed::Yes(next) => json!({ "ok": true, "next": next }),
            Confirmed::Wrong(wrong) => json!({ "ok": false, "wrong": wrong }),
        }
        .serialize(serializer)
    }
}

/// What logging out left behind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoggedOut {
    /// Whether the service was told; false when it could not be reached.
    pub session_ended: bool,
    /// Where the app goes next.
    pub stage: Stage,
}

/// What a notice is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    /// The service returned older data than this Mac has.
    OldData,
    /// The service returned other content for the version this Mac has.
    ConflictingData,
    /// The account stopped listing this storage without a removal.
    Missing,
    /// An item that does not decrypt.
    Unreadable,
}

impl NoticeKind {
    /// The name the notice's id starts with.
    pub fn name(self) -> &'static str {
        match self {
            NoticeKind::OldData => "old_data",
            NoticeKind::ConflictingData => "conflicting_data",
            NoticeKind::Missing => "missing",
            NoticeKind::Unreadable => "unreadable",
        }
    }
}

/// Something about the account's storages the owner should know, until he dismisses it or it no longer holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountNotice {
    /// Stable while the condition is the same, and different once it changes, so a dismissal holds exactly that long.
    pub id: String,
    /// What it is about.
    pub kind: NoticeKind,
    /// The bucket it is about.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bucket: Option<String>,
    /// Whether "Save this Mac's copy again" answers it.
    pub can_save_again: bool,
}

/// The account as this Mac knows it; never a secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountState {
    /// Whether this Mac holds an account.
    pub signed_in: bool,
    /// The address of the account, when this Mac knows it.
    pub email: Option<String>,
    /// The service this Mac uses.
    pub server: String,
    /// Whether that is the hosted one.
    pub hosted_server: bool,
    /// Null until the service was asked.
    pub google_available: Option<bool>,
    /// Whether the account opens with a password too.
    pub has_password: bool,
    /// Whether a Google account is connected.
    pub google_connected: bool,
    /// Null until the service was asked.
    pub github_available: Option<bool>,
    /// Whether a GitHub account is connected.
    pub github_connected: bool,
    /// The session ended elsewhere: the archive works from the cache until the owner signs in again.
    pub sign_in_again: bool,
    /// The service could not be reached the last time it was asked.
    pub offline: bool,
    /// The service refuses this version of the app.
    pub upgrade_required: bool,
    /// What the owner should know about the storages.
    pub notices: Vec<AccountNotice>,
}

/// A new Mac waiting to be approved on this one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequest {
    /// The request's id.
    pub id: String,
    /// Where it stands: waiting, answered and not taken yet, failed on its fifth wrong proof, or taken by the new Mac.
    pub state: super::wire::ApprovalState,
    /// The new Mac's name.
    pub name: String,
    /// When it asked, RFC 3339.
    pub created_at: String,
    /// When it ends, RFC 3339.
    pub expires_at: String,
    /// The six words typed before did not match, as the service says it.
    pub mismatch: bool,
    /// How many typings have failed so far; the request ends at five.
    pub failed_tries: u32,
    /// Whether this Mac's own session answered it, kept until a wrong six-word proof discards the answer.
    pub answered_here: bool,
}

/// What a wait that went on by itself ended with: a step or a failure, in the one shape `OAUTH_EVENT` carries.
pub fn oauth_event(outcome: &Result<AccountStep, super::failure::AccountError>) -> Value {
    match outcome {
        Ok(step) => json!(step),
        Err(error) => json!(error),
    }
}
