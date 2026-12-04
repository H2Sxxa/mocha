use std::{
    collections::BTreeMap,
    fmt,
    path::{Path, PathBuf},
    str::FromStr,
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::classfile::ClassFileInfo;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackendKind {
    Jdwp,
    NativeAgent,
    Mock,
}

impl BackendKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Jdwp => "jdwp",
            Self::NativeAgent => "native-agent",
            Self::Mock => "mock",
        }
    }
}

impl fmt::Display for BackendKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for BackendKind {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "jdwp" => Ok(Self::Jdwp),
            "native-agent" | "native_agent" => Ok(Self::NativeAgent),
            "mock" => Ok(Self::Mock),
            other => Err(format!(
                "unknown backend `{other}`; expected jdwp, native-agent, or mock"
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JdwpEndpoint {
    pub host: String,
    pub port: u16,
}

impl fmt::Display for JdwpEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.host, self.port)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JmxEndpoint {
    pub host: String,
    pub port: Option<u16>,
    pub address: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JvmProcess {
    pub pid: u32,
    pub main_class: Option<String>,
    pub arguments: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JvmSnapshot {
    pub pid: u32,
    pub main_class: Option<String>,
    pub jcmd: Option<PathBuf>,
    pub java_version: Option<String>,
    pub vm_name: Option<String>,
    pub vm_vendor: Option<String>,
    pub jdwp: Option<JdwpEndpoint>,
    pub jmx: Option<JmxEndpoint>,
    pub jmx_startable: bool,
    pub attach: bool,
    pub native_agent: bool,
    pub agent_lib_available: bool,
    pub agent: Option<AgentState>,
    pub jvm_args: Vec<String>,
    pub available_backends: Vec<BackendKind>,
    pub probe_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentMode {
    Startup,
    Attach,
}

impl AgentMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Startup => "startup",
            Self::Attach => "attach",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "startup" => Some(Self::Startup),
            "attach" => Some(Self::Attach),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentState {
    pub mode: AgentMode,
    pub persistent: bool,
    pub status: Option<String>,
    pub patch_id: Option<String>,
    pub patch_hash: Option<String>,
    pub version: Option<String>,
}

impl JvmSnapshot {
    pub fn empty(pid: u32, main_class: Option<String>, agent_lib_available: bool) -> Self {
        Self {
            pid,
            main_class,
            jcmd: None,
            java_version: None,
            vm_name: None,
            vm_vendor: None,
            jdwp: None,
            jmx: None,
            jmx_startable: false,
            attach: false,
            native_agent: false,
            agent_lib_available,
            agent: None,
            jvm_args: Vec::new(),
            available_backends: Vec::new(),
            probe_error: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct BackendProbe {
    pub kind: BackendKind,
    pub available: bool,
    pub detail: String,
}

impl BackendProbe {
    pub fn available(kind: BackendKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            available: true,
            detail: detail.into(),
        }
    }

    pub fn unavailable(kind: BackendKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            available: false,
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyReport {
    pub backend: BackendKind,
    pub patch_id: String,
    pub applied: Vec<String>,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct ClassPatch {
    pub internal_name: String,
    pub binary_name: String,
    pub bytes: Arc<[u8]>,
    pub sha256: String,
    pub class_file: ClassFileInfo,
}

#[derive(Debug, Clone)]
pub struct PatchFile {
    pub relative: PathBuf,
    pub bytes: Arc<[u8]>,
}

#[derive(Debug, Clone)]
pub struct PatchPackage {
    pub id: String,
    pub content_hash: String,
    pub manifest: PatchManifest,
    pub classes: Vec<ClassPatch>,
    pub(crate) files: Arc<[PatchFile]>,
}

fn default_schema() -> String {
    "mocha.patch/v1".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchManifest {
    #[serde(default = "default_schema")]
    pub schema: String,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub stages: Vec<StageSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageSpec {
    pub id: String,
    #[serde(default)]
    pub order: i32,
    pub engine: String,
    #[serde(default)]
    pub entry: Option<PathBuf>,
    #[serde(default)]
    pub mode: StageMode,
    #[serde(default)]
    pub targets: Vec<String>,
    #[serde(default)]
    pub imports: BTreeMap<String, String>,
    #[serde(default)]
    pub options: serde_json::Value,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StageMode {
    #[default]
    Runtime,
    Precompiled,
    Provision,
}

impl StageMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Runtime => "runtime",
            Self::Precompiled => "precompiled",
            Self::Provision => "provision",
        }
    }
}

impl PatchPackage {
    pub fn files(&self) -> Arc<[PatchFile]> {
        Arc::clone(&self.files)
    }

    pub fn entry_bytes(&self, relative: &Path) -> Option<&[u8]> {
        self.files
            .iter()
            .find(|file| file.relative.as_path() == relative)
            .map(|file| file.bytes.as_ref())
    }

    pub fn has_stages(&self) -> bool {
        !self.manifest.stages.is_empty()
    }

    pub fn target_names(&self) -> std::collections::BTreeSet<String> {
        let mut targets = std::collections::BTreeSet::new();
        for stage in &self.manifest.stages {
            for target in &stage.targets {
                targets.insert(normalize_class_name(target));
            }
        }
        for class in &self.classes {
            targets.insert(class.internal_name.clone());
        }
        targets
    }
}

pub fn normalize_class_name(name: &str) -> String {
    name.trim().replace('.', "/")
}
