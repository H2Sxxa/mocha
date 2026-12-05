mod abi;
pub(crate) mod query;
pub(crate) mod runtime;

use mocha_plugin_abi::MochaModuleProvider;

/// Returns all built-in `mocha/*` module providers registered into the plugin host.
pub(crate) fn providers() -> [MochaModuleProvider; 2] {
    [query::provider(), runtime::provider()]
}
