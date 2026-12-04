mod platform;
mod probe;
mod tools;

use crate::{error::MochaError, model::JvmProcess};

pub use probe::sniff;
pub use tools::ToolPaths;

use tools::run;

pub fn list_processes(tools: &ToolPaths) -> Result<Vec<JvmProcess>, MochaError> {
    let mut errors = Vec::new();

    match platform::enumerate_java_processes() {
        Ok(pids) if !pids.is_empty() => {
            let processes = pids
                .into_iter()
                .map(|pid| {
                    discover_process(tools, pid).unwrap_or(JvmProcess {
                        pid,
                        main_class: None,
                        arguments: String::new(),
                    })
                })
                .collect::<Vec<_>>();
            return Ok(processes);
        }
        Ok(_) => {}
        Err(error) => errors.push(error),
    }

    match run(&tools.jps, &["-lv"]) {
        Ok(output) => {
            let processes = parse_process_list(&output);
            if !processes.is_empty() {
                return Ok(processes);
            }
        }
        Err(error) => errors.push(error),
    }

    match run(&tools.jcmd, &["-l"]) {
        Ok(output) => {
            let processes = parse_process_list(&output);
            if !processes.is_empty() {
                return Ok(processes);
            }
        }
        Err(error) => errors.push(error),
    }

    match errors.into_iter().next() {
        Some(error) => Err(error),
        None => Ok(Vec::new()),
    }
}

fn discover_process(tools: &ToolPaths, pid: u32) -> Option<JvmProcess> {
    let tools = tools.for_pid(pid);
    let pid_arg = pid.to_string();
    let output = run(&tools.jcmd, &[&pid_arg, "VM.command_line"]).ok()?;

    let (_, java_command) = probe::parse_command_line(&output);
    let (main_class, arguments) = match java_command.as_deref().and_then(split_first_token) {
        Some((main_class, arguments)) => {
            (Some(main_class.to_string()), arguments.trim().to_string())
        }
        None => (None, String::new()),
    };

    Some(JvmProcess {
        pid,
        main_class,
        arguments,
    })
}

fn parse_process_list(output: &str) -> Vec<JvmProcess> {
    let mut processes = Vec::new();

    for line in output.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        let Some((pid, rest)) = split_first_token(line) else {
            continue;
        };
        let Ok(pid) = pid.parse::<u32>() else {
            continue;
        };

        let rest = rest.trim();
        if rest.is_empty() || rest.starts_with("--") {
            continue;
        }

        let (main_class, arguments) = match split_first_token(rest) {
            Some((main_class, arguments)) => {
                (Some(main_class.to_string()), arguments.trim().to_string())
            }
            None => (Some(rest.to_string()), String::new()),
        };

        if main_class
            .as_deref()
            .is_some_and(|class| class.ends_with("Jps") || class.ends_with("jps"))
        {
            continue;
        }

        processes.push(JvmProcess {
            pid,
            main_class,
            arguments,
        });
    }

    processes
}

fn split_first_token(input: &str) -> Option<(&str, &str)> {
    let input = input.trim_start();
    if input.is_empty() {
        return None;
    }

    match input.find(char::is_whitespace) {
        Some(position) => Some((&input[..position], &input[position..])),
        None => Some((input, "")),
    }
}
