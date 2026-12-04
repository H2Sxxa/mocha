use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    path::{Path, PathBuf},
};

use libloading::{Library, Symbol};
use mocha_plugin_abi::{
    ABI_VERSION, PluginDescriptor, PluginDescriptorFn, PluginInitFn, PluginShutdownFn,
};

pub(super) struct LoadedPlugin {
    pub(super) id: String,
    pub(super) descriptor: PluginDescriptor,
    pub(super) library: Library,
    pub(super) init: PluginInitFn,
    pub(super) shutdown: Option<PluginShutdownFn>,
}

pub(super) fn load_plugins(paths: &[PathBuf]) -> Result<Vec<LoadedPlugin>, String> {
    let mut paths = expand_paths(paths)?;
    paths.sort();
    paths.dedup();

    let mut plugins = Vec::new();
    let mut ids = HashSet::new();
    for path in paths {
        let library = unsafe { Library::new(&path) }
            .map_err(|error| format!("failed to load plugin `{}`: {error}", path.display()))?;
        let descriptor_fn: Symbol<PluginDescriptorFn> = unsafe {
            library
                .get(b"mocha_plugin_descriptor_v1\0")
                .map_err(|error| {
                    format!(
                        "plugin `{}` does not export mocha_plugin_descriptor_v1: {error}",
                        path.display()
                    )
                })?
        };
        let descriptor_slice = unsafe { descriptor_fn() };
        let descriptor: PluginDescriptor =
            serde_json::from_slice(unsafe { descriptor_slice.as_bytes() }).map_err(|error| {
                format!(
                    "plugin `{}` has an invalid descriptor: {error}",
                    path.display()
                )
            })?;
        if descriptor.abi != ABI_VERSION {
            return Err(format!(
                "plugin `{}` uses ABI {}, expected {ABI_VERSION}",
                descriptor.id, descriptor.abi
            ));
        }
        if descriptor.id.trim().is_empty() {
            return Err(format!(
                "plugin `{}` has an empty descriptor id",
                path.display()
            ));
        }
        if !ids.insert(descriptor.id.clone()) {
            return Err(format!(
                "plugin id `{}` is loaded more than once",
                descriptor.id
            ));
        }
        let init: Symbol<PluginInitFn> = unsafe {
            library.get(b"mocha_plugin_init_v1\0").map_err(|error| {
                format!("plugin `{}` has no init symbol: {error}", path.display())
            })?
        };
        let init = *init;
        let shutdown = unsafe { library.get::<PluginShutdownFn>(b"mocha_plugin_shutdown_v1\0") }
            .ok()
            .map(|symbol| *symbol);
        let _ = descriptor_fn;
        plugins.push(LoadedPlugin {
            id: descriptor.id.clone(),
            descriptor,
            library,
            init,
            shutdown,
        });
    }
    if plugins.is_empty() {
        return Err("plugin search path did not contain any plugin libraries".to_string());
    }
    Ok(plugins)
}

pub(super) fn order_plugins(plugins: Vec<LoadedPlugin>) -> Result<Vec<LoadedPlugin>, String> {
    let by_id = plugins
        .iter()
        .enumerate()
        .map(|(index, plugin)| (plugin.id.clone(), index))
        .collect::<HashMap<_, _>>();
    let mut states = vec![0u8; plugins.len()];
    let mut order = Vec::with_capacity(plugins.len());

    fn visit(
        index: usize,
        plugins: &[LoadedPlugin],
        by_id: &HashMap<String, usize>,
        states: &mut [u8],
        order: &mut Vec<usize>,
    ) -> Result<(), String> {
        match states[index] {
            2 => return Ok(()),
            1 => {
                return Err(format!(
                    "plugin dependency cycle involves `{}`",
                    plugins[index].id
                ));
            }
            _ => {}
        }
        states[index] = 1;
        for dependency in &plugins[index].descriptor.requires {
            let dependency_index = by_id.get(dependency).ok_or_else(|| {
                format!(
                    "plugin `{}` requires `{dependency}`, which is not loaded",
                    plugins[index].id
                )
            })?;
            visit(*dependency_index, plugins, by_id, states, order)?;
        }
        states[index] = 2;
        order.push(index);
        Ok(())
    }

    for index in 0..plugins.len() {
        visit(index, &plugins, &by_id, &mut states, &mut order)?;
    }

    let mut slots = plugins.into_iter().map(Some).collect::<Vec<_>>();
    Ok(order
        .into_iter()
        .map(|index| {
            slots[index]
                .take()
                .expect("plugin order contains each index once")
        })
        .collect())
}

fn expand_paths(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut expanded = Vec::new();
    for path in paths {
        if path.is_dir() {
            let entries = std::fs::read_dir(path).map_err(|error| {
                format!(
                    "failed to read plugin directory `{}`: {error}",
                    path.display()
                )
            })?;
            let mut found = false;
            for entry in entries {
                let entry = entry.map_err(|error| {
                    format!(
                        "failed to read plugin directory `{}`: {error}",
                        path.display()
                    )
                })?;
                let path = entry.path();
                if path.is_file() && is_plugin_library(&path) {
                    expanded.push(path);
                    found = true;
                }
            }
            if !found {
                return Err(format!(
                    "plugin directory `{}` does not contain a dll/so/dylib",
                    path.display()
                ));
            }
        } else if path.is_file() {
            if !is_plugin_library(path) {
                return Err(format!(
                    "plugin path `{}` is not a dll/so/dylib",
                    path.display()
                ));
            }
            expanded.push(path.clone());
        } else {
            return Err(format!("plugin path `{}` does not exist", path.display()));
        }
    }
    Ok(expanded)
}

fn is_plugin_library(path: &Path) -> bool {
    matches!(
        path.extension().and_then(OsStr::to_str),
        Some("dll" | "so" | "dylib")
    )
}
