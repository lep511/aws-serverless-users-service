//! `users-cli`: an interactive client for the Users Service API. All logic lives in the library
//! (`users_cli`), so the tests under `tests/` can exercise it.

use std::process::ExitCode;

use clap::Parser;
use users_cli::cli::Cli;

#[tokio::main]
async fn main() -> ExitCode {
    users_cli::app::main(Cli::parse()).await
}
