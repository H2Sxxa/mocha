use std::{io::BufReader, net::TcpStream, time::Duration};

use mocha_core::{
    control::{ControlResult, read_package, write_handshake, write_result},
    model::PatchPackage,
};

use crate::{
    bootstrap::AgentReport,
    ffi::{JavaVm, JvmtiEnv},
};

pub unsafe fn run(
    vm: *mut JavaVm,
    jvmti: JvmtiEnv,
    endpoint: &str,
    persistent: bool,
    allow_missing: bool,
) -> Result<AgentReport, String> {
    let (address, token) = parse_endpoint(endpoint)?;
    let mut stream = TcpStream::connect(&address)
        .map_err(|error| format!("failed to connect to control endpoint `{address}`: {error}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .map_err(|error| format!("failed to set control read timeout: {error}"))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(30)))
        .map_err(|error| format!("failed to set control write timeout: {error}"))?;

    write_handshake(&mut stream, &token)
        .map_err(|error| format!("failed to write control handshake: {error}"))?;

    let reader_stream = stream
        .try_clone()
        .map_err(|error| format!("failed to clone control stream: {error}"))?;
    let mut reader = BufReader::new(reader_stream);
    let files = read_package(&mut reader)
        .map_err(|error| format!("failed to read patch package: {error}"))?;

    let package = PatchPackage::from_files(None, files).map_err(|error| error.to_string())?;
    let outcome = unsafe { crate::apply_package(vm, jvmti, &package, persistent, allow_missing) };

    let result = match &outcome {
        Ok(report) => {
            let mut message = report.message.clone();
            if let Err(error) = crate::publish_state(vm, &package) {
                message = format!("{message}; failed to publish agent state: {error}");
            }
            ControlResult::success(report.applied.clone(), message)
        }
        Err(error) => {
            crate::publish_failure(vm);
            ControlResult::failure(error.clone())
        }
    };

    write_result(&mut stream, &result)
        .map_err(|error| format!("failed to write control result: {error}"))?;
    outcome
}

fn parse_endpoint(endpoint: &str) -> Result<(String, String), String> {
    let rest = endpoint.strip_prefix("tcp://").ok_or_else(|| {
        format!("unsupported control endpoint `{endpoint}`; expected tcp://host:port/token")
    })?;
    let (address, token) = rest.rsplit_once('/').ok_or_else(|| {
        format!("invalid control endpoint `{endpoint}`; expected tcp://host:port/token")
    })?;
    if address.is_empty() || token.is_empty() {
        return Err(format!(
            "invalid control endpoint `{endpoint}`; expected tcp://host:port/token"
        ));
    }
    Ok((address.to_string(), token.to_string()))
}
