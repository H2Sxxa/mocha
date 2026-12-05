use mocha_core::{
    discovery,
    error::MochaError,
    model::{AgentState, JmxEndpoint, JvmProcess, JvmSnapshot},
};

use crate::context::CliContext;

pub(crate) fn run(
    context: &CliContext,
    filter: Option<&str>,
    pid: Option<u32>,
    json: bool,
) -> Result<(), MochaError> {
    let mut processes = if let Some(pid) = pid {
        vec![JvmProcess {
            pid,
            main_class: None,
            arguments: String::new(),
        }]
    } else {
        discovery::list_processes(&context.tools)?
    };

    if let Some(keyword) = filter.map(str::trim).filter(|value| !value.is_empty()) {
        let needle = keyword.to_ascii_lowercase();
        processes.retain(|process| {
            process
                .main_class
                .as_deref()
                .is_some_and(|name| name.to_ascii_lowercase().contains(&needle))
                || process.arguments.to_ascii_lowercase().contains(&needle)
                || process.pid.to_string() == needle
        });
    }

    let snapshots = processes
        .into_iter()
        .map(|process| discovery::sniff(&context.tools, process, context.agent_lib_available))
        .collect::<Vec<_>>();

    if json {
        let output = serde_json::to_string_pretty(&snapshots)
            .map_err(|error| MochaError::Json(error.to_string()))?;
        println!("{output}");
    } else {
        print_snapshots(&snapshots);
    }
    Ok(())
}

fn print_snapshots(snapshots: &[JvmSnapshot]) {
    if snapshots.is_empty() {
        println!("no running JVMs found");
        return;
    }

    println!(
        "{:<8} {:<32} {:<12} {:<22} {:<18} {:<6} {:<6} {:<18} BACKENDS",
        "PID", "MAIN CLASS", "JAVA", "JDWP", "JMX", "ATTACH", "JVMTI", "MOCHA"
    );

    for snapshot in snapshots {
        let jdwp = snapshot
            .jdwp
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_else(|| "-".to_string());
        let jmx = snapshot
            .jmx
            .as_ref()
            .map(format_jmx)
            .unwrap_or_else(|| "-".to_string());
        let backends = if snapshot.available_backends.is_empty() {
            "-".to_string()
        } else {
            snapshot
                .available_backends
                .iter()
                .map(|backend| backend.as_str())
                .collect::<Vec<_>>()
                .join(",")
        };

        println!(
            "{:<8} {:<32} {:<12} {:<22} {:<18} {:<6} {:<6} {:<18} {}",
            snapshot.pid,
            snapshot.main_class.as_deref().unwrap_or("-"),
            snapshot.java_version.as_deref().unwrap_or("-"),
            jdwp,
            jmx,
            yes_no(snapshot.attach),
            yes_no(snapshot.native_agent),
            format_agent(snapshot.agent.as_ref()),
            backends
        );

        if let Some(agent) = &snapshot.agent {
            println!(
                "         mocha agent: {} mode, persistent={}, status={}, patch={} ({})",
                agent.mode.as_str(),
                agent.persistent,
                agent.status.as_deref().unwrap_or("-"),
                agent.patch_id.as_deref().unwrap_or("-"),
                agent.patch_hash.as_deref().map(short_hash).unwrap_or("-")
            );
        }
        if snapshot.native_agent && !snapshot.agent_lib_available {
            println!("         native-agent unavailable: build `mocha-agent` or pass --agent-lib");
        }
        if let Some(error) = &snapshot.probe_error {
            println!("         probe error: {error}");
        }
    }
}

fn format_jmx(jmx: &JmxEndpoint) -> String {
    match jmx.port {
        Some(port) => format!("{}:{port}", jmx.host),
        None => jmx.host.clone(),
    }
}

fn format_agent(agent: Option<&AgentState>) -> String {
    let Some(agent) = agent else {
        return "-".to_string();
    };
    if agent.status.as_deref() == Some("error") {
        return format!("{}:error", agent.mode.as_str());
    }
    let patch = agent.patch_id.as_deref().unwrap_or("-");
    let patch = short_hash(patch);
    if agent.persistent {
        format!("{}:{patch}+", agent.mode.as_str())
    } else {
        format!("{}:{patch}", agent.mode.as_str())
    }
}

fn short_hash(value: &str) -> &str {
    &value[..value.len().min(12)]
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}
