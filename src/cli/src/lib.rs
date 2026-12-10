//! Interactive command-line client for the Users Service API.
//!
//! The binary (`users-cli`) is a thin wrapper around [`app::run`]; every piece of logic lives in
//! this library so the tests under `tests/` can exercise it with local fakes (a `wiremock` server
//! for the API and `aws-smithy-mocks` for Cognito), without calling AWS.

pub mod api;
pub mod app;
pub mod auth;
pub mod cli;
pub mod config;
pub mod error;
pub mod session;
pub mod shell;
pub mod ui;
