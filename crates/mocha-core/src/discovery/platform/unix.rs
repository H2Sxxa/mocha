use std::{path::PathBuf, process::Command};

use crate::error::MochaError;

pub(crate) fn enumerate_java_processes() -> Result<Vec<u32>, MochaError> {
    let output = Command::new("ps")
        .args(["-axo", "pid=,comm="])
        .output()
        .map_err(|source| MochaError::Spawn {
            program: "ps".to_string(),
            source,
        })?;

    if !output.status.success() {
        return Err(MochaError::CommandFailed {
            program: "ps -axo pid=,comm=".to_string(),
            status: output.status.to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }

    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let (pid, command) = split_first_token(line)?;
            let executable = command.rsplit('/').next()?;
            if !executable.starts_with("java") {
                return None;
            }
            pid.parse::<u32>().ok()
        })
        .collect())
}

pub(crate) fn process_executable(pid: u32) -> Option<PathBuf> {
    let output = Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "comm="])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if path.is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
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
