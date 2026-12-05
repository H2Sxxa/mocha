mod query;
mod runtime;

use serde::Deserialize;

use crate::{HostClient, ModuleScope, ModuleValue, PluginContext, PluginError};

pub use query::{
    ClassQueryRecord, ClassQueryResult, ClassesQueryResult, FieldQueryResult, MethodQueryResult,
    QueriedClassEntry, QueriedField, QueriedFieldMatch, QueriedMethod, QueriedMethodMatch,
    QueryClient,
};
pub use runtime::{AgentInfo, JvmInfo, ProcessInfo, RuntimeClient, RuntimeInfo};

impl<'a> PluginContext<'a> {
    /// Returns a typed shortcut client for the built-in `mocha/runtime` module.
    pub fn runtime(&self) -> RuntimeClient<'a> {
        RuntimeClient::new(self.client())
    }

    /// Returns a typed shortcut client for the built-in `mocha/query` module.
    pub fn query(&self) -> QueryClient<'a> {
        QueryClient::new(self.client())
    }
}

pub(crate) fn call_builtin_json<T: for<'de> Deserialize<'de>>(
    host: HostClient<'_>,
    module_id: &str,
    function: &str,
    args: &[ModuleValue],
) -> Result<T, PluginError> {
    let handle = host.resolve_module(module_id, ModuleScope::Global)?;
    let value = host.call_module(handle, function, args)?;
    serde_json::from_str(value.as_str()?).map_err(PluginError::from)
}
