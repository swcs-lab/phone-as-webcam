//! `wire-probe`: Phase 0 clean-room wire probe and fixture capture CLI for
//! compatible Android v2.9.7 peers.

#![forbid(unsafe_code)]

mod ack;
mod args;
mod block;
mod capture;
mod handshake;
mod hex;
mod media;
mod opus;
mod session;
mod summary;

use std::{
    env,
    process::ExitCode,
};

use args::{
    parse_args,
    Command,
    HELP,
};

fn main() -> ExitCode {
    let raw_args: Vec<String> = match env::args_os()
        .skip(1)
        .map(|arg| {
            arg.into_string()
                .map_err(|_| "arguments must be valid UTF-8".to_owned())
        })
        .collect()
    {
        Ok(args) => args,
        Err(err) => {
            eprintln!("error: {err}");
            eprintln!("Run 'wire-probe --help' for usage.");
            return ExitCode::from(2);
        }
    };
    let command = match parse_args(raw_args) {
        Ok(command) => command,
        Err(err) => {
            eprintln!("error: {err}");
            eprintln!("Run 'wire-probe --help' for usage.");
            return ExitCode::from(2);
        }
    };
    match command {
        Command::Help => {
            println!("{HELP}");
            ExitCode::SUCCESS
        }
        Command::Block(command_args) => match block::run_block(&command_args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::from(1)
            }
        },
        Command::Session(command_args) => match session::run_session(&command_args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::from(1)
            }
        },
    }
}
