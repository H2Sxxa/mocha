use std::{ffi::OsString, path::PathBuf, process::Command as ProcessCommand, time::Duration};

use mocha_core::{
    control::{ControlResult, ControlServer},
    error::MochaError,
    model::PatchPackage,
};

use crate::context::CliContext;

pub(crate) fn run(
    context: &CliContext,
    patch: Option<PathBuf>,
    wait_result_ms: u64,
    args: Vec<OsString>,
) -> Result<(), MochaError> {
    let agent_lib = std::path::absolute(context.native.resolve_agent_lib()?)?;

    let Some(patch) = patch else {
        if context.plugins.is_empty() {
            return Err(MochaError::InvalidInput(
                "launch requires a patch directory or at least one --plugin".to_string(),
            ));
        }
        let plugin_list = std::env::join_paths(&context.plugins)
            .map_err(|error| MochaError::InvalidInput(format!("invalid plugin path: {error}")))?;
        let agent_option = format!(
            "-agentpath:{}=plugin={}",
            agent_lib.display(),
            plugin_list.to_string_lossy()
        );
        let mut command = ProcessCommand::new(&context.java);
        command.arg(agent_option).args(&args);
        let mut child = command.spawn().map_err(|source| MochaError::Spawn {
            program: context.java.display().to_string(),
            source,
        })?;
        println!(
            "launched pid {} with {} plugin path(s) through {}",
            child.id(),
            context.plugins.len(),
            agent_lib.display()
        );
        let status = child.wait()?;
        if !status.success() {
            return Err(MochaError::CommandFailed {
                program: context.java.display().to_string(),
                status: status.to_string(),
                stderr: String::new(),
            });
        }
        return Ok(());
    };

    let package = PatchPackage::load(patch, None)?;
    let timeout = Duration::from_millis(wait_result_ms.max(1));
    let control = ControlServer::start(package.files(), timeout)?;

    let agent_option = format!(
        "-agentpath:{}={}",
        agent_lib.display(),
        context.native.agent_options(control.option())
    );

    let mut command = ProcessCommand::new(&context.java);
    command.arg(agent_option).args(&args);
    let mut child = command.spawn().map_err(|source| MochaError::Spawn {
        program: context.java.display().to_string(),
        source,
    })?;

    println!(
        "launched pid {} with patch `{}` through {}",
        child.id(),
        package.id,
        agent_lib.display()
    );

    let control_result = control.wait();
    let status = child.wait()?;
    let control_result = control_result.map_err(|error| MochaError::Backend {
        backend: "native-agent".to_string(),
        reason: format!("control channel failed: {error}"),
    })?;
    print_control_result(&control_result);
    if !control_result.is_success() {
        return Err(MochaError::Backend {
            backend: "native-agent".to_string(),
            reason: control_result.error,
        });
    }
    if !status.success() {
        return Err(MochaError::CommandFailed {
            program: context.java.display().to_string(),
            status: status.to_string(),
            stderr: String::new(),
        });
    }
    Ok(())
}

fn print_control_result(result: &ControlResult) {
    for class in &result.applied {
        println!("  {class}");
    }
    if let Some(message) = result.non_empty_message() {
        println!("{message}");
    }
    if let Some(error) = result.non_empty_error() {
        eprintln!("mocha-agent: {error}");
    }
}
