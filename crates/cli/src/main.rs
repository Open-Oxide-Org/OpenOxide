//! `openoxide`: the remote command line of an OpenOxide panel.

mod args;
mod client;
mod commands;
mod config;
mod dotenv;
mod error;
mod output;

use std::process::ExitCode;

use clap::Parser;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match commands::run(args::Cli::parse()).await {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("error: {}", error.message);
            ExitCode::from(error.exit.code())
        }
    }
}
