//! `nastra` CLI entry point.

mod client;
mod commands;

use clap::Parser;
use client::{exit_code_for, CurlClient};
use commands::{run, Cli};
use std::process::ExitCode;

fn main() -> ExitCode {
    let cli = Cli::parse();
    let host = cli.host.clone();
    let client = CurlClient::new(host);
    let mut out = std::io::stdout();
    match run(&cli, &client, &mut out) {
        Ok(code) => ExitCode::from(u8::from(code)),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(u8::from(exit_code_for(&e)))
        }
    }
}
