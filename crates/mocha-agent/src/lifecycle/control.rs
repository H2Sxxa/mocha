use std::{io::BufReader, net::TcpStream, time::Duration};

use mocha_core::{
    control::{ControlResult, read_package, write_handshake, write_result},
    model::PatchPackage,
};

use crate::{
    error::{AgentError, AgentResult},
    jvm::{
        ffi::{JavaVm, JvmtiEnv},
        state,
    },
    transform::apply::{self, AgentReport},
};

pub(crate) unsafe fn run(
    vm: *mut JavaVm,
    jvmti: JvmtiEnv,
    endpoint: &str,
    persistent: bool,
    allow_missing: bool,
) -> AgentResult<AgentReport> {
    let (address, token) = parse_endpoint(endpoint)?;
    let mut stream = TcpStream::connect(&address)
        .map_err(|error| AgentError::control("connect", format!("`{address}`: {error}")))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .map_err(|error| AgentError::control("set read timeout", error))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(30)))
        .map_err(|error| AgentError::control("set write timeout", error))?;

    write_handshake(&mut stream, &token)
        .map_err(|error| AgentError::control("write handshake", error))?;

    let reader_stream = stream
        .try_clone()
        .map_err(|error| AgentError::control("clone stream", error))?;
    let mut reader = BufReader::new(reader_stream);
    let files =
        read_package(&mut reader).map_err(|error| AgentError::control("read package", error))?;

    let package = PatchPackage::from_files(None, files)?;
    // SAFETY: Caller guarantees `vm` and `jvmti` are live and valid for this thread.
    let outcome =
        unsafe { apply::apply_package(vm, jvmti, &package, persistent, allow_missing) };

    let result = match &outcome {
        Ok(report) => {
            let mut message = report.message.clone();
            if let Err(error) = state::publish_state(vm, &package) {
                message = format!("{message}; failed to publish agent state: {error}");
            }
            ControlResult::success(report.applied.clone(), message)
        }
        Err(error) => {
            state::publish_failure(vm);
            ControlResult::failure(error.to_string())
        }
    };

    write_result(&mut stream, &result)
        .map_err(|error| AgentError::control("write result", error))?;
    outcome
}

fn parse_endpoint(endpoint: &str) -> AgentResult<(String, String)> {
    let rest = endpoint.strip_prefix("tcp://").ok_or_else(|| {
        AgentError::control(
            "parse endpoint",
            format!("unsupported endpoint `{endpoint}`; expected tcp://host:port/token"),
        )
    })?;
    let (address, token) = rest.rsplit_once('/').ok_or_else(|| {
        AgentError::control(
            "parse endpoint",
            format!("invalid endpoint `{endpoint}`; expected tcp://host:port/token"),
        )
    })?;
    if address.is_empty() || token.is_empty() {
        return Err(AgentError::control(
            "parse endpoint",
            format!("invalid endpoint `{endpoint}`; expected tcp://host:port/token"),
        ));
    }
    Ok((address.to_string(), token.to_string()))
}
