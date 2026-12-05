use std::{ffi::OsString, path::PathBuf, process::Command as ProcessCommand, time::Duration};

use mocha_core::{
    control::{ControlResult, ControlServer},
    error::MochaError,
    model::PatchPackage,
};

use crate::context::CliContext;

pub(crate) fn run(
    context: &CliContext,
    patch: PathBuf,
    wait_result_ms: u64,
    args: Vec<OsString>,
) -> Result<(), MochaError> {
    let package = PatchPackage::load(patch, None)?;
    let agent_lib = std::path::absolute(context.native.resolve_agent_lib()?)?;
    let timeout = Duration::from_millis(wait_result_ms.max(1));
    let control = ControlServer::start(package.files(), timeout)?;

    let agent_option = format!(
        "-agentpath:{}={}",
        agent_lib.display(),
        context.native.agent_options(&control.option().to_string())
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
