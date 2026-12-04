mod abi;
mod api;
mod engine;
mod host;
mod loader;
mod paths;

use std::path::PathBuf;

pub use host::{registry, set_java_vm};

pub fn has_loaded_plugins() -> bool {
    host::loaded_host().is_some()
}

pub fn set_search_paths(paths: &[PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let (merged, requested) = paths::prepare(paths)?;
    if let Some(Ok(host)) = host::loaded_host()
        && host.paths() != requested.as_slice()
    {
        return Err(format!(
            "plugin search path is already fixed to {:?}; cannot change it to {:?}",
            host.paths(),
            requested
        ));
    }
    paths::commit(merged)
}
