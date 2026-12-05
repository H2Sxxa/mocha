use std::path::PathBuf;

use mocha_core::{backend::native_agent::NativeAgentBackend, discovery::ToolPaths};

use crate::java;

pub(crate) struct CliContext {
    pub(crate) tools: ToolPaths,
    pub(crate) java: PathBuf,
    pub(crate) native: NativeAgentBackend,
    pub(crate) agent_lib_available: bool,
    pub(crate) plugins: Vec<PathBuf>,
}

impl CliContext {
    pub(crate) fn new(
        jps: Option<PathBuf>,
        jcmd: Option<PathBuf>,
        java: Option<PathBuf>,
        agent_lib: Option<PathBuf>,
        mut plugins: Vec<PathBuf>,
    ) -> Self {
        let agent_lib = agent_lib.or_else(|| {
            std::env::var_os("MOCHA_AGENT_LIB")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        });
        if let Some(env_plugins) = std::env::var_os("MOCHA_PLUGINS") {
            for path in std::env::split_paths(&env_plugins) {
                if !path.as_os_str().is_empty() && !plugins.contains(&path) {
                    plugins.push(path);
                }
            }
        }
        let plugins = plugins
            .into_iter()
            .map(|path| std::path::absolute(&path).unwrap_or(path))
            .collect::<Vec<_>>();
        let tools = ToolPaths::resolve(jps, jcmd.clone());
        let java = java::resolve(java.as_deref(), jcmd.as_deref());
        let native = NativeAgentBackend::new(tools.jcmd.clone(), agent_lib, plugins.clone());
        let agent_lib_available = native.agent_lib_available();

        Self {
            tools,
            java,
            native,
            agent_lib_available,
            plugins,
        }
    }
}
