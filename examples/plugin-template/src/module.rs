//! Plugin-provided module (`template/info`) exposed to other plugins via `HostClient`.
//!
//! Demonstrates both returning structured JSON (`info`) and resolving/calling
//! another registered module (`class`, which forwards to the host's built-in
//! `mocha/query` module).

use mocha_plugin_sdk::{
    HostClient, Module, ModuleContext, ModuleScope, ModuleValue, ModuleValueRef, PluginError,
    module_json,
};

const PLUGIN_ID: &str = "mocha.template";

pub(super) struct TemplateInfoModule;

impl Module for TemplateInfoModule {
    const ID: &'static str = "template/info";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");
    const SCOPE: ModuleScope = ModuleScope::Global;

    fn create(_context: &ModuleContext<'_>) -> Result<Self, PluginError> {
        Ok(Self)
    }

    fn call(
        &mut self,
        host: HostClient<'_>,
        function: &str,
        args: &[ModuleValueRef<'_>],
    ) -> Result<ModuleValue, PluginError> {
        match function {
            "info" => module_json!({
                "plugin": PLUGIN_ID,
                "module": Self::ID,
            }),
            "class" => query_class(host, args),
            _ => Err(PluginError::new(format!(
                "module `{}` does not provide `{function}`",
                Self::ID
            ))),
        }
    }
}

fn query_class(
    host: HostClient<'_>,
    args: &[ModuleValueRef<'_>],
) -> Result<ModuleValue, PluginError> {
    let name = args
        .first()
        .ok_or_else(|| PluginError::new("template/info.class requires a class name"))?
        .as_str()
        .map_err(|error| {
            PluginError::new(format!("template/info.class invalid class name: {error}"))
        })?;
    let request = module_json!({
        "query": "class",
        "arguments": { "class": name },
    })?;
    let query = host.resolve_module("mocha/query", ModuleScope::Global)?;
    host.call_module(query, "class", &[request])
}
