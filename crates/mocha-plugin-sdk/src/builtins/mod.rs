mod query;
mod runtime;

use serde::Deserialize;

use crate::{HostClient, ModuleScope, ModuleValue, PluginError};

pub use query::{
    ClassQueryRecord, ClassQueryResult, ClassesQueryResult, FieldQueryResult, MethodQueryResult,
    QueriedClassEntry, QueriedField, QueriedFieldMatch, QueriedMethod, QueriedMethodMatch,
    QueryClient,
};
pub use runtime::{AgentInfo, JvmInfo, ProcessInfo, RuntimeClient, RuntimeInfo};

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
