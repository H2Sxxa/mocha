use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::Duration,
};

use crate::{
    control::ControlServer,
    error::MochaError,
    model::{ApplyReport, BackendKind, BackendProbe, JvmSnapshot, PatchPackage},
};

use super::HotfixBackend;

const ATTACH_HELPER: &[u8] = include_bytes!("../../assets/attach-helper.jar");

pub struct NativeAgentBackend {
    jcmd: PathBuf,
    agent_lib: Option<PathBuf>,
    plugins: Vec<PathBuf>,
}

impl NativeAgentBackend {
    pub fn new(jcmd: PathBuf, agent_lib: Option<PathBuf>, plugins: Vec<PathBuf>) -> Self {
        Self {
            jcmd,
            agent_lib,
            plugins,
        }
    }

    pub fn agent_options(&self, control: &str) -> String {
        let mut options = format!("control={control}");
        for plugin in &self.plugins {
            options.push_str(",plugin=");
            options.push_str(&plugin.to_string_lossy());
        }
        options
    }

    pub fn jcmd_options(&self, control: &str) -> String {
        let mut options = format!("control:{control}");
        for plugin in &self.plugins {
            options.push_str(",plugin:");
            options.push_str(&plugin.to_string_lossy());
        }
        options
    }

    pub fn resolve_agent_lib(&self) -> Result<PathBuf, MochaError> {
        if let Some(path) = &self.agent_lib {
            return existing_file(path, "explicit --agent-lib");
        }

        if let Some(path) = std::env::var_os("MOCHA_AGENT_LIB") {
            return existing_file(&PathBuf::from(path), "MOCHA_AGENT_LIB");
        }

        let executable = std::env::current_exe()?;
        let directory = executable
            .parent()
            .ok_or_else(|| MochaError::BackendUnavailable {
                backend: self.kind().to_string(),
                reason: format!(
                    "cannot determine the directory of `{}`",
                    executable.display()
                ),
            })?;

        for name in agent_library_names() {
            let candidate = directory.join(name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }

        Err(MochaError::BackendUnavailable {
            backend: self.kind().to_string(),
            reason: format!(
                "agent library not found next to `{}`; run `cargo build -p mocha-agent` or pass --agent-lib",
                executable.display()
            ),
        })
    }

    pub fn agent_lib_available(&self) -> bool {
        self.resolve_agent_lib().is_ok()
    }

    fn jcmd_for<'a>(&'a self, target: &'a JvmSnapshot) -> &'a Path {
        target.jcmd.as_deref().unwrap_or(&self.jcmd)
    }
}

impl HotfixBackend for NativeAgentBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::NativeAgent
    }

    fn probe(&self, target: &JvmSnapshot) -> BackendProbe {
        if !target.attach {
            return BackendProbe::unavailable(self.kind(), "the target JVM is not attachable");
        }

        match self.resolve_agent_lib() {
            Ok(path) => {
                let transport = if target.native_agent {
                    "jcmd JVMTI.agent_load"
                } else {
                    "Attach API"
                };
                BackendProbe::available(
                    self.kind(),
                    format!(
                        "native agent {} is available through {transport} with {} plugin path(s)",
                        path.display(),
                        self.plugins.len()
                    ),
                )
            }
            Err(error) => BackendProbe::unavailable(self.kind(), error.to_string()),
        }
    }

    fn supports_stages(&self) -> bool {
        true
    }

    fn apply(
        &self,
        target: &JvmSnapshot,
        package: &PatchPackage,
    ) -> Result<ApplyReport, MochaError> {
        if !target.attach {
            return Err(MochaError::BackendUnavailable {
                backend: self.kind().to_string(),
                reason: "the target JVM is not attachable".to_string(),
            });
        }
        if let Some(agent) = &target.agent {
            if agent.status.as_deref() == Some("ok")
                && agent.patch_hash.as_deref() == Some(package.content_hash.as_str())
            {
                return Ok(ApplyReport {
                    backend: self.kind(),
                    patch_id: package.id.clone(),
                    applied: Vec::new(),
                    message: format!(
                        "patch `{}` is already applied through the loaded {} agent; nothing to do",
                        package.id,
                        agent.mode.as_str()
                    ),
                });
            }
        }

        let agent_lib = std::fs::canonicalize(self.resolve_agent_lib()?)?;
        let control = ControlServer::start(package.files(), Duration::from_secs(30))?;
        let control_option = control.option().to_string();
        let attach_options = self.agent_options(&control_option);
        let jcmd_options = self.jcmd_options(&control_option);

        let pid = target.pid.to_string();
        let output = if target.native_agent {
            let jcmd = self.jcmd_for(target);
            Command::new(jcmd)
                .arg(&pid)
                .arg("JVMTI.agent_load")
                .arg(&agent_lib)
                .arg(&jcmd_options)
                .output()
                .map_err(|source| MochaError::Spawn {
                    program: jcmd.display().to_string(),
                    source,
                })?
        } else {
            self.run_attach(target, &agent_lib, &attach_options)?
        };

        let control_result = control.wait();
        if let Ok(result) = &control_result {
            if result.is_success() {
                let message = match &target.agent {
                    Some(agent) => {
                        format!(
                            "reused loaded {} agent; {}",
                            agent.mode.as_str(),
                            result.message
                        )
                    }
                    None => result.message.clone(),
                };
                return Ok(ApplyReport {
                    backend: self.kind(),
                    patch_id: package.id.clone(),
                    applied: result.applied.clone(),
                    message,
                });
            }
            return Err(MochaError::Backend {
                backend: self.kind().to_string(),
                reason: result.error.clone(),
            });
        }

        if !output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let program = if target.native_agent {
                format!(
                    "{} {} JVMTI.agent_load {} {}",
                    self.jcmd_for(target).display(),
                    pid,
                    agent_lib.display(),
                    jcmd_options
                )
            } else {
                format!(
                    "{} {} {}",
                    self.java_for(target)?.display(),
                    agent_lib.display(),
                    attach_options
                )
            };
            return Err(MochaError::CommandFailed {
                program,
                status: output.status.to_string(),
                stderr: if stderr.is_empty() { stdout } else { stderr },
            });
        }

        Err(MochaError::Backend {
            backend: self.kind().to_string(),
            reason: match control_result {
                Err(error) => format!("control channel failed: {error}"),
                Ok(result) => result.error,
            },
        })
    }
}

impl NativeAgentBackend {
    fn run_attach(
        &self,
        target: &JvmSnapshot,
        agent_lib: &Path,
        control_option: &str,
    ) -> Result<Output, MochaError> {
        let java = self.java_for(target)?;
        let helper_dir = tempfile::tempdir()?;
        let helper = helper_dir.path().join("mocha-attach-helper.jar");
        std::fs::write(&helper, ATTACH_HELPER)?;

        let mut command = Command::new(&java);
        let tools = jdk_home(self.jcmd_for(target)).map(|home| home.join("lib").join("tools.jar"));
        let uses_tools_jar = is_java_8(target.java_version.as_deref())
            || tools.as_ref().is_some_and(|path| path.is_file());
        if uses_tools_jar {
            let tools = tools.ok_or_else(|| MochaError::Backend {
                backend: self.kind().to_string(),
                reason: "cannot determine the target JDK home for tools.jar".to_string(),
            })?;
            if !tools.is_file() {
                return Err(MochaError::Backend {
                    backend: self.kind().to_string(),
                    reason: format!(
                        "JDK 8 Attach API requires `{}`, but it does not exist",
                        tools.display()
                    ),
                });
            }
            let classpath = std::env::join_paths([OsString::from(&helper), tools.into_os_string()])
                .map_err(|error| MochaError::Backend {
                    backend: self.kind().to_string(),
                    reason: format!("failed to build Attach API classpath: {error}"),
                })?;
            command.arg("-cp").arg(classpath);
        } else {
            command
                .arg("--add-modules")
                .arg("jdk.attach")
                .arg("-cp")
                .arg(&helper);
        }

        command
            .arg("mocha.attach.AttachHelper")
            .arg(target.pid.to_string())
            .arg(agent_lib)
            .arg(control_option)
            .output()
            .map_err(|source| MochaError::Spawn {
                program: java.display().to_string(),
                source,
            })
    }

    fn java_for(&self, target: &JvmSnapshot) -> Result<PathBuf, MochaError> {
        let jcmd = target.jcmd.as_deref().unwrap_or(&self.jcmd);
        let java = jcmd.with_file_name(java_executable());
        if java.is_file() {
            Ok(java)
        } else {
            Err(MochaError::Backend {
                backend: self.kind().to_string(),
                reason: format!(
                    "target JDK java executable `{}` does not exist",
                    java.display()
                ),
            })
        }
    }
}

fn existing_file(path: &Path, source: &str) -> Result<PathBuf, MochaError> {
    if path.is_file() {
        Ok(path.to_path_buf())
    } else {
        Err(MochaError::BackendUnavailable {
            backend: BackendKind::NativeAgent.to_string(),
            reason: format!(
                "agent library `{}` from {source} does not exist",
                path.display()
            ),
        })
    }
}

fn agent_library_names() -> &'static [&'static str] {
    #[cfg(target_os = "windows")]
    {
        &["mocha_agent.dll"]
    }
    #[cfg(target_os = "macos")]
    {
        &["libmocha_agent.dylib"]
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        &["libmocha_agent.so"]
    }
}

fn java_executable() -> &'static str {
    #[cfg(windows)]
    {
        "java.exe"
    }
    #[cfg(not(windows))]
    {
        "java"
    }
}

fn jdk_home(jcmd: &Path) -> Option<&Path> {
    jcmd.parent().and_then(Path::parent)
}

fn is_java_8(version: Option<&str>) -> bool {
    version.is_some_and(|version| version.starts_with("1.8"))
}
