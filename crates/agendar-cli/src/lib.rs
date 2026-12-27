#![forbid(unsafe_code)]

pub mod annotations;
pub mod args;
pub mod board;
pub mod commands;
pub mod delivery;
pub mod diff;
pub mod evidence;
pub mod hooks;
pub mod link;
pub mod mail;
pub mod mcp;
pub mod osc7501;
pub mod output;
pub mod peer;
mod resource;
pub mod usage;
pub mod wake;

use clap::error::ErrorKind;

use agendar_core::error::{AgendarError, ErrorCode};

pub fn run() -> i32 {
    let cli = match args::parse() {
        Ok(cli) => cli,
        Err(error) => match error.kind() {
            ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
                let _ = error.print();
                return 0;
            }
            ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
                let _ = error.print();
                return 2;
            }
            _ => {
                let text = error.to_string();
                let lines: Vec<&str> = text
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .collect();
                let split = lines
                    .iter()
                    .position(|line| line.starts_with("Usage:") || line.starts_with("tip:"))
                    .unwrap_or(lines.len().min(1));
                let reason = lines[..split].join(" ");
                let reason = reason.strip_prefix("error: ").unwrap_or(&reason).to_owned();
                let reason = if reason.is_empty() {
                    "the command line could not be parsed.".to_owned()
                } else {
                    reason
                };
                let rest: Vec<&str> = lines[split..].to_vec();
                let hint = if rest.is_empty() {
                    "Run with --help for the command's arguments.".to_owned()
                } else {
                    rest.join(" ")
                };
                let usage =
                    AgendarError::new(ErrorCode::Usage, format!("Invalid argument: {reason}"))
                        .with_field("/args")
                        .with_detail("cli_parse")
                        .with_hint(hint);
                return output::error(&usage);
            }
        },
    };
    commands::dispatch(cli)
}
