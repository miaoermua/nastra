//! `nastra` CLI entry point.

mod client;
mod commands;

use clap::Parser;
use client::{CurlClient, exit_code_for};
use commands::{Cli, run};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut cli = Cli::parse();
    // Default host/token come from `nastra login`; explicit flags win.
    if cli.host == crate::commands::DEFAULT_HOST
        && let Some((host, token)) = client::stored_login()
    {
        cli.host = host;
        cli.token = Some(token);
    }
    let host = cli.host.clone();
    let client = CurlClient::new(host).with_token(cli.token.clone());
    let mut out = std::io::stdout();
    match run(&cli, &client, &mut out) {
        Ok(code) => ExitCode::from(u8::from(code)),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(u8::from(exit_code_for(&e)))
        }
    }
}
