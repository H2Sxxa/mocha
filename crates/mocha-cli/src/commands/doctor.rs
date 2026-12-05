use std::{path::Path, process::Command};

use mocha_core::error::MochaError;

use crate::context::CliContext;

pub(crate) fn run(context: &CliContext) -> Result<(), MochaError> {
    println!("mocha doctor (v{})", env!("CARGO_PKG_VERSION"));
    println!();

    check_tool("java", &context.java, &["-version"]);
    check_tool("jps", &context.tools.jps, &["-V"]);
    check_tool("jcmd", &context.tools.jcmd, &["-h"]);

    match context.native.resolve_agent_lib() {
        Ok(path) => println!("  [ok]   agent-lib : {}", path.display()),
        Err(error) => println!("  [miss] agent-lib : {error}"),
    }

    if let Some(env_agent) = std::env::var_os("MOCHA_AGENT_LIB") {
        println!("  [env]  MOCHA_AGENT_LIB = {}", env_agent.to_string_lossy());
    }
    if let Some(env_plugins) = std::env::var_os("MOCHA_PLUGINS") {
        println!("  [env]  MOCHA_PLUGINS   = {}", env_plugins.to_string_lossy());
    }

    if context.plugins.is_empty() {
        println!("  [info] plugins   : none configured (pass -p/--plugin or set MOCHA_PLUGINS)");
    } else {
        for path in &context.plugins {
            let status = if path.exists() { "ok" } else { "miss" };
            println!("  [{status:<4}] plugin    : {}", path.display());
        }
    }

    Ok(())
}

fn check_tool(label: &str, path: &Path, probe_args: &[&str]) {
    match Command::new(path).args(probe_args).output() {
        Ok(output) => {
            let summary = first_non_empty_line(&output.stderr)
                .or_else(|| first_non_empty_line(&output.stdout))
                .unwrap_or_else(|| format!("exit {}", output.status));
            println!("  [ok]   {label:<9} : {} ({summary})", path.display());
        }
        Err(error) => {
            println!("  [miss] {label:<9} : {} ({error})", path.display());
        }
    }
}

fn first_non_empty_line(bytes: &[u8]) -> Option<String> {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
}
