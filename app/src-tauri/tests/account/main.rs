//! The account client against a mock service built from the API's contract files, and against a live one when asked.

mod adding;
mod approvals;
#[path = "../common/mod.rs"]
mod common;
mod contract;
mod crash;
mod endpoints;
mod fake;
mod flows;
mod former;
mod harness;
mod hostile;
mod legal;
mod live;
mod log_out;
mod mock;
mod oauth;
mod races;
mod relay;
mod review;
mod rollback;
mod server;
mod settings;
mod signin;
mod sync;
mod transport;
mod two_backends;
