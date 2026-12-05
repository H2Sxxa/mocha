use std::{path::PathBuf, time::Duration};

use mocha_core::{
    backend::{HotfixBackend, jdwp::JdwpBackend, mock::MockBackend},
    discovery,
    error::MochaError,
    model::{BackendKind, JdwpEndpoint, JvmProcess, JvmSnapshot, PatchPackage},
};

use crate::{cli::BackendArg, context::CliContext};

pub(crate) struct ApplyOptions {
    pub(crate) target: Option<String>,
    pub(crate) pid: Option<u32>,
    pub(crate) patch: PathBuf,
    pub(crate) force: bool,
    pub(crate) backend: BackendArg,
    pub(crate) jdwp: Option<String>,
    pub(crate) timeout_ms: u64,
}

pub(crate) fn run(context: &CliContext, options: ApplyOptions) -> Result<(), MochaError> {
    let ApplyOptions {
        target,
        pid: pid_flag,
        patch,
        force,
        backend,
        jdwp,
        timeout_ms,
    } = options;
    let pid = resolve_target_pid(context, target.as_deref(), pid_flag)?;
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

    if !force
        && matches!(backend, BackendArg::Auto | BackendArg::NativeAgent)
        && let Some(agent) = &snapshot.agent
        && agent.status.as_deref() == Some("ok")
        && agent.patch_hash.as_deref() == Some(package.content_hash.as_str())
    {
        println!(
            "patch `{}` is already applied to pid {} via native-agent {} mode; reusing the loaded agent (pass -f/--force to re-apply)",
            package.id,
            pid,
            agent.mode.as_str()
        );
        return Ok(());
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

fn resolve_target_pid(
    context: &CliContext,
    target: Option<&str>,
    pid_flag: Option<u32>,
) -> Result<u32, MochaError> {
    if let Some(pid) = pid_flag {
        return Ok(pid);
    }
    let Some(target) = target.map(str::trim).filter(|value| !value.is_empty()) else {
        return Err(MochaError::InvalidInput(
            "missing target JVM: pass a PID or main-class keyword (e.g. `mocha apply 12345 ./patch` or `mocha apply App ./patch`)"
                .to_string(),
        ));
    };
    if let Ok(pid) = target.parse::<u32>() {
        return Ok(pid);
    }

    let needle = target.to_ascii_lowercase();
    let matches = discovery::list_processes(&context.tools)?
        .into_iter()
        .filter(|process| {
            process
                .main_class
                .as_deref()
                .is_some_and(|name| name.to_ascii_lowercase().contains(&needle))
                || process.arguments.to_ascii_lowercase().contains(&needle)
        })
        .collect::<Vec<_>>();

    match matches.as_slice() {
        [only] => Ok(only.pid),
        [] => Err(MochaError::InvalidInput(format!(
            "no running JVM matched `{target}`; run `mocha sniff` to list active JVMs"
        ))),
        many => {
            let summary = many
                .iter()
                .map(|process| {
                    format!(
                        "{} ({})",
                        process.pid,
                        process.main_class.as_deref().unwrap_or("-")
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            Err(MochaError::InvalidInput(format!(
                "target `{target}` matched multiple JVMs: {summary}; specify an exact PID"
            )))
        }
    }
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
