mod cli;
mod commands;
mod context;
mod java;

use std::process::ExitCode;

use clap::Parser;
use cli::{Cli, Command};
use context::CliContext;
use mocha_core::error::MochaError;

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), MochaError> {
    let Cli {
        jps,
        jcmd,
        java,
        agent_lib,
        plugins,
        command,
    } = cli;
    let context = CliContext::new(jps, jcmd, java, agent_lib, plugins);

    match command {
        Command::Sniff { pid, json } => commands::sniff::run(&context, pid, json),
        Command::Check { patch } => commands::check::run(patch),
        Command::Apply {
            pid,
            patch,
            backend,
            jdwp,
            timeout_ms,
        } => commands::apply::run(&context, pid, patch, backend, jdwp, timeout_ms),
        Command::Launch {
            patch,
            wait_result_ms,
            args,
        } => commands::launch::run(&context, patch, wait_result_ms, args),
    }
}
