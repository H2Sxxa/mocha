use std::{path::PathBuf, time::Duration};

use mocha_core::{
    backend::{HotfixBackend, jdwp::JdwpBackend, mock::MockBackend},
    discovery,
    error::MochaError,
    model::{BackendKind, JdwpEndpoint, JvmProcess, JvmSnapshot, PatchPackage},
};

use crate::{cli::BackendArg, context::CliContext};

pub(crate) fn run(
    context: &CliContext,
    pid: u32,
    patch: PathBuf,
    backend: BackendArg,
    jdwp: Option<String>,
    timeout_ms: u64,
) -> Result<(), MochaError> {
    let package = PatchPackage::load(patch, None)?;
    let process = JvmProcess {
        pid,
        main_class: None,
        arguments: String::new(),
    };
    let snapshot = discovery::sniff(&context.tools, process, context.agent_lib_available);

    if let Some(error) = &snapshot.probe_error {
        eprintln!("warning: {error}");
    }

    if matches!(backend, BackendArg::Auto | BackendArg::NativeAgent) {
        if let Some(agent) = &snapshot.agent {
            if agent.status.as_deref() == Some("ok")
                && agent.patch_hash.as_deref() == Some(package.content_hash.as_str())
            {
                println!(
                    "patch `{}` is already applied to pid {} via native-agent {} mode; reusing the loaded agent",
                    package.id,
                    pid,
                    agent.mode.as_str()
                );
                return Ok(());
            }
        }
    }

    let jdwp_endpoint = jdwp.as_deref().map(parse_cli_jdwp).transpose()?;
    let jdwp_backend = JdwpBackend::new(jdwp_endpoint, Duration::from_millis(timeout_ms.max(1)));
    let mock_backend = MockBackend;
    let backends: [&dyn HotfixBackend; 3] = [&context.native, &jdwp_backend, &mock_backend];
    let selected = select_backend(backend, &snapshot, &package, &backends)?;

    let report = selected.apply(&snapshot, &package)?;
    println!(
        "applied patch `{}` to pid {} via {}",
        report.patch_id, pid, report.backend
    );
    for class in &report.applied {
        println!("  {class}");
    }
    println!("{}", report.message);
    Ok(())
}

fn select_backend<'a>(
    requested: BackendArg,
    target: &JvmSnapshot,
    package: &PatchPackage,
    backends: &[&'a dyn HotfixBackend],
) -> Result<&'a dyn HotfixBackend, MochaError> {
    match requested.kind() {
        None => {
            let mut details = Vec::new();
            for kind in [BackendKind::NativeAgent, BackendKind::Jdwp] {
                if let Some(backend) = backends.iter().copied().find(|item| item.kind() == kind) {
                    if package.has_stages() && !backend.supports_stages() {
                        details.push(format!("{kind}: patch stages are not supported"));
                        continue;
                    }
                    let probe = backend.probe(target);
                    if probe.available {
                        return Ok(backend);
                    }
                    details.push(format!("{kind}: {}", probe.detail));
                }
            }

            Err(MochaError::BackendUnavailable {
                backend: "auto".to_string(),
                reason: format!("no backend is available ({})", details.join("; ")),
            })
        }
        Some(kind) => {
            let backend = backends
                .iter()
                .copied()
                .find(|item| item.kind() == kind)
                .ok_or_else(|| MochaError::BackendUnavailable {
                    backend: kind.to_string(),
                    reason: "backend is not registered".to_string(),
                })?;
            if package.has_stages() && !backend.supports_stages() {
                return Err(MochaError::BackendUnavailable {
                    backend: kind.to_string(),
                    reason: "patch stages require the native-agent backend".to_string(),
                });
            }
            let probe = backend.probe(target);
            if probe.available {
                Ok(backend)
            } else {
                Err(MochaError::BackendUnavailable {
                    backend: kind.to_string(),
                    reason: probe.detail,
                })
            }
        }
    }
}

fn parse_cli_jdwp(value: &str) -> Result<JdwpEndpoint, MochaError> {
    let value = value.trim();
    let (host, port) = if let Some(rest) = value.strip_prefix('[') {
        let (host, rest) = rest
            .split_once(']')
            .ok_or_else(|| MochaError::Jdwp(format!("invalid JDWP endpoint `{value}`")))?;
        let port = rest
            .strip_prefix(':')
            .ok_or_else(|| MochaError::Jdwp(format!("invalid JDWP endpoint `{value}`")))?;
        (host.to_string(), port)
    } else {
        let (host, port) = value.rsplit_once(':').ok_or_else(|| {
            MochaError::Jdwp(format!(
                "invalid JDWP endpoint `{value}`; expected HOST:PORT"
            ))
        })?;
        (host.to_string(), port)
    };

    let port = port
        .parse::<u16>()
        .map_err(|_| MochaError::Jdwp(format!("invalid JDWP port in `{value}`")))?;

    Ok(JdwpEndpoint {
        host: host.to_string(),
        port,
    })
}
