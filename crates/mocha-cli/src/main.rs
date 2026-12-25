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
        Command::Sniff { filter, pid, json } => {
            commands::sniff::run(&context, filter.as_deref(), pid, json)
        }
        Command::Check { patch } => commands::check::run(patch),
        Command::Apply {
            target,
            patch_pos,
            pid,
            patch,
            force,
            backend,
            jdwp,
            timeout_ms,
        } => {
            let patch = patch.or(patch_pos).ok_or_else(|| {
                MochaError::InvalidInput(
                    "missing patch directory: pass positional PATCH or --patch <PATH>".to_string(),
                )
            })?;
            commands::apply::run(
                &context,
                commands::apply::ApplyOptions {
                    target,
                    pid,
                    patch,
                    force,
                    backend,
                    jdwp,
                    timeout_ms,
                },
            )
        }
        Command::Launch {
            patch_pos,
            patch,
            wait_result_ms,
            args,
        } => commands::launch::run(&context, patch.or(patch_pos), wait_result_ms, args),
        Command::Doctor => commands::doctor::run(&context),
        Command::Plugin { path, json } => commands::plugin::run(path, json),
        Command::Init { dir, id } => commands::init::run(dir, id),
        Command::Pack {
            path,
            output,
            release,
            extra_natives,
            offline,
            split_runtime,
            no_split_runtime,
            no_compress_natives,
        } => commands::pack::run(commands::pack::PackOptions {
            path,
            output_override: output,
            release,
            extra_natives,
            offline,
            split_override: if split_runtime {
                Some(commands::pack::RuntimeMode::Split)
            } else if no_split_runtime {
                Some(commands::pack::RuntimeMode::Single)
            } else {
                None
            },
            native_compression: if no_compress_natives {
                mocha_bytecode::CompressionMethod::Stored
            } else {
                mocha_bytecode::CompressionMethod::Deflated
            },
        }),
        Command::Bindgen {
            inputs,
            manifest,
            input_root,
            output,
            filters,
            crate_path,
            include_private,
            crate_name,
        } => commands::bindgen::run(commands::bindgen::BindgenOptions {
            inputs,
            manifest,
            input_root,
            output,
            filters,
            crate_path,
            include_private,
            crate_name,
        }),
    }
}
