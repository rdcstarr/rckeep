//! The client of the account service: typed calls over HTTPS, the errors the screens tell apart, and the flows that use the keys.

pub mod approvals;
pub mod client;
pub mod commands;
pub mod edits;
pub mod error;
pub mod failure;
pub mod flows;
pub mod hub;
pub mod keep;
pub mod oauth;
pub mod provider;
pub mod session;
pub mod settings;
pub mod signin;
pub mod state;
pub mod sync;
pub mod wire;

pub use client::{Client, Expect, NewPassword};
pub use error::Error;
pub use failure::AccountError;
pub use hub::{ACCOUNT_EVENT, APPROVALS_EVENT, HOSTED, Hub, OAUTH_EVENT};

/// The protocol number this build speaks; a service that reports another one is refused before anything secret is sent.
pub const PROTOCOL: u32 = 2;
