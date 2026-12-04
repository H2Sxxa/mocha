use std::path::PathBuf;

use mocha_core::{backend::native_agent::NativeAgentBackend, discovery::ToolPaths};

use crate::java;

pub(crate) struct CliContext {
    pub(crate) tools: ToolPaths,
    pub(crate) java: PathBuf,
    pub(crate) native: NativeAgentBackend,
    pub(crate) agent_lib_available: bool,
}

impl CliContext {
    pub(crate) fn new(
        jps: Option<PathBuf>,
        jcmd: Option<PathBuf>,
        java: Option<PathBuf>,
        agent_lib: Option<PathBuf>,
        plugins: Vec<PathBuf>,
    ) -> Self {
        let plugins = plugins
            .into_iter()
            .map(|path| std::path::absolute(&path).unwrap_or(path))
            .collect();
        let tools = ToolPaths::resolve(jps, jcmd.clone());
        let java = java::resolve(java.as_deref(), jcmd.as_deref());
        let native = NativeAgentBackend::new(tools.jcmd.clone(), agent_lib, plugins);
        let agent_lib_available = native.agent_lib_available();

        Self {
            tools,
            java,
            native,
            agent_lib_available,
        }
    }
}
