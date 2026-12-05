//! Safe authoring layer for Mocha Agent plugins.
//!
//! Built on top of [`mocha_jvm`] (all Rust ↔ JVM hybrid authoring macros,
//! safe JNI types, `SharedState`, and `InjectHook`) and `mocha-plugin-abi`,
//! adding:
//! - [`mocha_plugin`] and [`PluginContext`] for plugin lifecycle exports;
//! - safe [`Engine`] and [`Module`] traits backed by panic-isolated ABI
//!   trampolines ([`engine_provider`], [`module_provider`]);
//! - RAII host value management through [`HostClient`], [`ModuleValue`], and
//!   [`ModuleValueRef`]; and
//! - typed clients for built-in host modules ([`QueryClient`], [`RuntimeClient`]).

mod builtins;
mod engine;
mod error;
mod host;
mod inject;
mod module;
mod plugin;

pub use builtins::{
    AgentInfo, ClassQueryRecord, ClassQueryResult, ClassesQueryResult, FieldQueryResult, JvmInfo,
    MethodQueryResult, ProcessInfo, QueriedClassEntry, QueriedField, QueriedFieldMatch,
    QueriedMethod, QueriedMethodMatch, QueryClient, RuntimeClient, RuntimeInfo,
};
pub use engine::{
    Engine, EngineContext, StageAssets, StageInfo, TransformRequest, engine_provider,
};
pub use error::PluginError;
pub use host::{HostClient, ModuleHandle, ModuleScope, ModuleValue, ModuleValueRef};
pub use module::{Module, ModuleContext, module_provider};
pub use plugin::PluginContext;

pub use mocha_jvm::*;
pub use mocha_plugin_macros::mocha_plugin;

/// Builds a [`ModuleValue::Json`] from a `serde_json::json!` literal without
/// hand-writing raw JSON byte strings.
///
/// ```ignore
/// use mocha_plugin_sdk::module_json;
///
/// let value = module_json!({
///     "plugin": "mocha.template",
///     "module": "template/info",
/// })?;
/// ```
#[macro_export]
macro_rules! module_json {
    ($($json:tt)+) => {
        $crate::ModuleValue::from_json(&$crate::__private::serde_json::json!($($json)+))
    };
}

/// Implementation details used by generated code.
#[doc(hidden)]
pub mod __private {
    pub use mocha_jvm::__private::*;
    pub use mocha_plugin_abi::{
        ABI_VERSION, MochaHostApi, MochaSlice, PluginDescriptor, PluginDescriptorFn, PluginInitFn,
        PluginShutdownFn, STATUS_ERROR, STATUS_OK,
    };
    pub use serde_json;
}
