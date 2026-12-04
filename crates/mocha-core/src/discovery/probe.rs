use std::collections::HashMap;

use crate::model::{
    AgentMode, AgentState, BackendKind, JdwpEndpoint, JmxEndpoint, JvmProcess, JvmSnapshot,
};

use super::tools::{ToolPaths, run};

pub fn sniff(tools: &ToolPaths, process: JvmProcess, agent_lib_available: bool) -> JvmSnapshot {
    let pid = process.pid;
    let tools = tools.for_pid(pid);
    let pid_arg = pid.to_string();
    let mut snapshot = JvmSnapshot::empty(pid, process.main_class, agent_lib_available);
    snapshot.jcmd = Some(tools.jcmd.clone());

    let command_line = match run(&tools.jcmd, &[&pid_arg, "VM.command_line"]) {
        Ok(output) => output,
        Err(error) => {
            snapshot.probe_error = Some(error.to_string());
            return snapshot;
        }
    };

    snapshot.attach = true;

    let (jvm_args, java_command) = parse_command_line(&command_line);
    snapshot.jvm_args = jvm_args;
    if snapshot.main_class.is_none() {
        snapshot.main_class = java_command;
    }

    if let Ok(output) = run(&tools.jcmd, &[&pid_arg, "VM.system_properties"]) {
        let properties = parse_properties(&output);
        snapshot.java_version = properties.get("java.version").cloned();
        snapshot.vm_name = properties.get("java.vm.name").cloned();
        snapshot.vm_vendor = properties.get("java.vm.vendor").cloned();
        snapshot.agent = detect_agent_state(&properties);

        if snapshot.main_class.is_none() {
            snapshot.main_class = properties
                .get("sun.java.command")
                .and_then(|value| value.split_whitespace().next())
                .map(str::to_string);
        }

        snapshot.jdwp = detect_jdwp(&snapshot.jvm_args);
        snapshot.jmx =
            detect_jmx(&snapshot.jvm_args).or_else(|| detect_jmx_properties(&properties));
    } else {
        snapshot.jdwp = detect_jdwp(&snapshot.jvm_args);
        snapshot.jmx = detect_jmx(&snapshot.jvm_args);
    }

    if let Ok(status) = run(&tools.jcmd, &[&pid_arg, "ManagementAgent.status"]) {
        snapshot.jmx_startable = true;
        if snapshot.jmx.is_none() {
            snapshot.jmx = parse_jmx_status(&status);
        }
    }

    if let Ok(help) = run(&tools.jcmd, &[&pid_arg, "help"]) {
        snapshot.native_agent = help.contains("JVMTI.agent_load");
    }

    if snapshot.attach && snapshot.agent_lib_available {
        snapshot.available_backends.push(BackendKind::NativeAgent);
    }
    if snapshot.jdwp.is_some() {
        snapshot.available_backends.push(BackendKind::Jdwp);
    }

    snapshot
}

pub(super) fn parse_command_line(output: &str) -> (Vec<String>, Option<String>) {
    let mut jvm_args = Vec::new();
    let mut java_command = None;

    for line in output.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("jvm_args:") {
            jvm_args.extend(split_args(rest));
        } else if let Some(rest) = line.strip_prefix("java_command:") {
            java_command = Some(rest.trim().to_string());
        }
    }

    (jvm_args, java_command)
}

pub(super) fn parse_properties(output: &str) -> HashMap<String, String> {
    let mut properties = HashMap::new();

    for line in output.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            properties.insert(key.trim().to_string(), value.to_string());
        }
    }

    properties
}

fn detect_jdwp(args: &[String]) -> Option<JdwpEndpoint> {
    for arg in args {
        let options = if let Some(value) = arg.strip_prefix("-agentlib:jdwp=") {
            value
        } else if let Some(value) = arg.strip_prefix("-Xrunjdwp:") {
            value
        } else {
            continue;
        };

        let server = options
            .split(',')
            .find_map(|part| part.strip_prefix("server="))
            .unwrap_or("y");
        if server == "n" {
            return None;
        }

        let address = options
            .split(',')
            .find_map(|part| part.strip_prefix("address="))?;
        return parse_jdwp_address(address);
    }

    None
}

fn parse_jdwp_address(address: &str) -> Option<JdwpEndpoint> {
    let address = address.trim();
    if address.is_empty() {
        return None;
    }

    let (host, port) = if let Some(rest) = address.strip_prefix('[') {
        let (host, rest) = rest.split_once(']')?;
        let port = rest.strip_prefix(':')?;
        (host.to_string(), port)
    } else if let Some((host, port)) = address.rsplit_once(':') {
        (host.to_string(), port)
    } else {
        ("127.0.0.1".to_string(), address)
    };

    let port = port.trim().parse::<u16>().ok()?;
    if port == 0 {
        return None;
    }

    Some(JdwpEndpoint {
        host: normalize_host(&host),
        port,
    })
}

fn detect_jmx(args: &[String]) -> Option<JmxEndpoint> {
    let mut port = None;
    let mut host = None;
    let mut local = false;

    for arg in args {
        if let Some(value) = arg.strip_prefix("-Dcom.sun.management.jmxremote.port=") {
            port = value.parse::<u16>().ok();
        } else if let Some(value) = arg.strip_prefix("-Djava.rmi.server.hostname=") {
            host = Some(value.to_string());
        } else if arg == "-Dcom.sun.management.jmxremote" {
            local = true;
        }
    }

    if let Some(port) = port {
        Some(JmxEndpoint {
            host: host.unwrap_or_else(|| "127.0.0.1".to_string()),
            port: Some(port),
            address: None,
        })
    } else if local {
        Some(JmxEndpoint {
            host: "local".to_string(),
            port: None,
            address: None,
        })
    } else {
        None
    }
}

fn detect_jmx_properties(properties: &HashMap<String, String>) -> Option<JmxEndpoint> {
    let port = properties
        .get("com.sun.management.jmxremote.port")
        .and_then(|value| value.parse::<u16>().ok());
    let host = properties
        .get("java.rmi.server.hostname")
        .cloned()
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let local = properties.contains_key("com.sun.management.jmxremote");

    if let Some(port) = port {
        Some(JmxEndpoint {
            host,
            port: Some(port),
            address: None,
        })
    } else if local {
        Some(JmxEndpoint {
            host: "local".to_string(),
            port: None,
            address: None,
        })
    } else {
        None
    }
}

fn detect_agent_state(properties: &HashMap<String, String>) -> Option<AgentState> {
    let mode = AgentMode::parse(properties.get("mocha.agent.mode")?)?;
    let persistent = properties
        .get("mocha.agent.persistent")
        .and_then(|value| value.parse::<bool>().ok())
        .unwrap_or(mode == AgentMode::Startup);

    Some(AgentState {
        mode,
        persistent,
        status: non_empty_property(properties, "mocha.agent.status"),
        patch_id: non_empty_property(properties, "mocha.agent.patch_id"),
        patch_hash: non_empty_property(properties, "mocha.agent.patch_hash"),
        version: non_empty_property(properties, "mocha.agent.version"),
    })
}

fn non_empty_property(properties: &HashMap<String, String>, key: &str) -> Option<String> {
    properties
        .get(key)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn parse_jmx_status(status: &str) -> Option<JmxEndpoint> {
    for line in status.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("Connector Address:") else {
            continue;
        };

        let address = rest.trim().to_string();
        if let Some((host, port)) = parse_jmx_address(&address) {
            return Some(JmxEndpoint {
                host,
                port: Some(port),
                address: Some(address),
            });
        }

        return Some(JmxEndpoint {
            host: "local".to_string(),
            port: None,
            address: Some(address),
        });
    }

    None
}

fn parse_jmx_address(address: &str) -> Option<(String, u16)> {
    for part in address.split('/') {
        if let Some((host, port)) = part.rsplit_once(':') {
            if let Ok(port) = port.parse::<u16>() {
                return Some((normalize_host(host), port));
            }
        }
    }
    None
}

fn normalize_host(host: &str) -> String {
    let host = host.trim();
    match host {
        "" | "*" | "0.0.0.0" => "127.0.0.1".to_string(),
        "::" | "[::]" => "::1".to_string(),
        other => other.trim_matches(['[', ']']).to_string(),
    }
}

fn split_args(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut escaped = false;

    for character in input.chars() {
        if escaped {
            current.push(character);
            escaped = false;
            continue;
        }

        if character == '\\' && quote != Some('\'') {
            escaped = true;
            continue;
        }

        if let Some(active_quote) = quote {
            if character == active_quote {
                quote = None;
            } else {
                current.push(character);
            }
            continue;
        }

        match character {
            '"' | '\'' => quote = Some(character),
            value if value.is_whitespace() => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            value => current.push(value),
        }
    }

    if !current.is_empty() {
        args.push(current);
    }

    args
}
