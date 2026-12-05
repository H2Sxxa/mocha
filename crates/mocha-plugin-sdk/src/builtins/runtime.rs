use serde::Deserialize;

use crate::{HostClient, ModuleValue, PluginError};

use super::call_builtin_json;

const MODULE_ID: &str = "mocha/runtime";

/// Typed shortcut client for the built-in `mocha/runtime` global module.
#[derive(Clone, Copy)]
pub struct RuntimeClient<'a> {
    host: HostClient<'a>,
}

/// Combined Mocha agent, OS process, and JVM runtime snapshot.
#[derive(Debug, Clone, Deserialize)]
pub struct RuntimeInfo {
    pub agent: AgentInfo,
    pub process: ProcessInfo,
    pub jvm: JvmInfo,
}

/// Mocha agent runtime state.
#[derive(Debug, Clone, Deserialize)]
pub struct AgentInfo {
    pub version: String,
    pub abi_version: u32,
    pub mode: String,
    pub persistent: bool,
    pub endpoint: Option<String>,
    pub status: Option<String>,
    pub patch_id: Option<String>,
    pub patch_hash: Option<String>,
}

/// Host OS process launch information (`pid`, executable path, working directory, command line).
#[derive(Debug, Clone, Deserialize)]
pub struct ProcessInfo {
    pub pid: u32,
    pub os: String,
    pub arch: String,
    pub executable: Option<String>,
    pub cwd: Option<String>,
    pub cmdline: Vec<String>,
}

/// Target JVM runtime properties fetched via JVMTI without JNI.
#[derive(Debug, Clone, Deserialize)]
pub struct JvmInfo {
    pub version: Option<String>,
    pub specification_version: Option<String>,
    pub vm_name: Option<String>,
    pub vm_vendor: Option<String>,
    pub vm_version: Option<String>,
    pub home: Option<String>,
    pub user_dir: Option<String>,
    pub command: Option<String>,
    pub class_path: Option<String>,
}

#[derive(Deserialize)]
struct KeyValueReply {
    value: Option<String>,
}

impl<'a> RuntimeClient<'a> {
    /// Creates a typed client for the built-in `mocha/runtime` module.
    pub fn new(host: HostClient<'a>) -> Self {
        Self { host }
    }

    /// Returns the combined agent, process, and JVM runtime snapshot.
    pub fn info(&self) -> Result<RuntimeInfo, PluginError> {
        call_builtin_json(self.host, MODULE_ID, "info", &[])
    }

    /// Returns Mocha agent version, mode, and active patch state.
    pub fn agent(&self) -> Result<AgentInfo, PluginError> {
        call_builtin_json(self.host, MODULE_ID, "agent", &[])
    }

    /// Returns OS process `pid`, `executable`, `cwd`, and `cmdline`.
    pub fn process(&self) -> Result<ProcessInfo, PluginError> {
        call_builtin_json(self.host, MODULE_ID, "process", &[])
    }

    /// Returns target JVM version, vendor, `sun.java.command`, and classpath.
    pub fn jvm(&self) -> Result<JvmInfo, PluginError> {
        call_builtin_json(self.host, MODULE_ID, "jvm", &[])
    }

    /// Reads a JVM system property by key (e.g. `"java.version"` or `"sun.java.command"`).
    pub fn property(&self, key: &str) -> Result<Option<String>, PluginError> {
        let reply: KeyValueReply = call_builtin_json(
            self.host,
            MODULE_ID,
            "property",
            &[ModuleValue::Bytes(key.as_bytes().to_vec())],
        )?;
        Ok(reply.value)
    }

    /// Reads an OS environment variable by key (e.g. `"JAVA_HOME"`).
    pub fn env(&self, key: &str) -> Result<Option<String>, PluginError> {
        let reply: KeyValueReply = call_builtin_json(
            self.host,
            MODULE_ID,
            "env",
            &[ModuleValue::Bytes(key.as_bytes().to_vec())],
        )?;
        Ok(reply.value)
    }
}
