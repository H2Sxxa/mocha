use std::{
    collections::HashMap,
    env,
    path::{Path, PathBuf},
    process::Command,
};

use crate::error::MochaError;

use super::platform;

#[derive(Debug, Clone)]
pub struct ToolPaths {
    pub jps: PathBuf,
    pub jcmd: PathBuf,
    pub jps_explicit: bool,
    pub jcmd_explicit: bool,
}

impl ToolPaths {
    pub fn resolve(jps: Option<PathBuf>, jcmd: Option<PathBuf>) -> Self {
        let java_home = env::var_os("JAVA_HOME").map(PathBuf::from);
        let jps_explicit = jps.is_some();
        let jcmd_explicit = jcmd.is_some();

        let jps = jps
            .or_else(|| {
                java_home
                    .as_ref()
                    .map(|home| home.join("bin").join(tool_name("jps")))
            })
            .unwrap_or_else(|| PathBuf::from(tool_name("jps")));

        let jcmd = jcmd
            .or_else(|| {
                java_home
                    .as_ref()
                    .map(|home| home.join("bin").join(tool_name("jcmd")))
            })
            .unwrap_or_else(|| PathBuf::from(tool_name("jcmd")));

        Self {
            jps,
            jcmd,
            jps_explicit,
            jcmd_explicit,
        }
    }

    pub(super) fn for_pid(&self, pid: u32) -> Self {
        if self.jcmd_explicit {
            return self.clone();
        }

        let Some(home) = process_java_home(pid).or_else(|| probe_java_home(self, pid)) else {
            return self.clone();
        };
        let Some(mut resolved) = tool_paths_in_home(&home) else {
            return self.clone();
        };

        if self.jps_explicit {
            resolved.jps = self.jps.clone();
            resolved.jps_explicit = true;
        }

        resolved
    }
}

fn process_java_home(pid: u32) -> Option<PathBuf> {
    let executable = platform::process_executable(pid)?;
    let bin = executable.parent()?;
    if bin.file_name()? != "bin" {
        return None;
    }
    bin.parent().map(Path::to_path_buf)
}

fn probe_java_home(tools: &ToolPaths, pid: u32) -> Option<PathBuf> {
    let pid_arg = pid.to_string();
    let output = run(&tools.jcmd, &[&pid_arg, "VM.system_properties"]).ok()?;
    parse_properties(&output)
        .get("java.home")
        .map(PathBuf::from)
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

fn tool_paths_in_home(home: &Path) -> Option<ToolPaths> {
    let mut candidates = vec![home.to_path_buf()];
    if let Some(parent) = home.parent() {
        candidates.push(parent.to_path_buf());
    }

    for root in candidates {
        let jcmd = root.join("bin").join(tool_name("jcmd"));
        if !jcmd.is_file() {
            continue;
        }

        return Some(ToolPaths {
            jps: root.join("bin").join(tool_name("jps")),
            jcmd,
            jps_explicit: false,
            jcmd_explicit: false,
        });
    }

    None
}

pub(super) fn run(program: &Path, args: &[&str]) -> Result<String, MochaError> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|source| MochaError::Spawn {
            program: program.display().to_string(),
            source,
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(MochaError::CommandFailed {
            program: format!("{} {}", program.display(), args.join(" ")),
            status: output.status.to_string(),
            stderr,
        });
    }

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn tool_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}
