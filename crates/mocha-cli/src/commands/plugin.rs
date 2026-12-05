use std::{
    collections::HashSet,
    ffi::OsStr,
    path::{Path, PathBuf},
};

use libloading::{Library, Symbol};
use mocha_core::error::MochaError;
use mocha_plugin_abi::{ABI_VERSION, PluginDescriptor, PluginDescriptorFn};
use serde::Serialize;

#[derive(Serialize)]
struct InspectedPlugin {
    path: String,
    id: String,
    abi: u32,
    abi_compatible: bool,
    engines: Vec<String>,
    modules: Vec<String>,
    requires: Vec<String>,
}

pub(crate) fn run(path: PathBuf, json: bool) -> Result<(), MochaError> {
    let files = collect_libraries(&path)?;
    let mut plugins = Vec::with_capacity(files.len());
    for file in files {
        plugins.push(inspect_library(&file)?);
    }

    let loaded_ids = plugins
        .iter()
        .map(|plugin| plugin.id.as_str())
        .collect::<HashSet<_>>();

    if json {
        let output = serde_json::to_string_pretty(&plugins)
            .map_err(|error| MochaError::Json(error.to_string()))?;
        println!("{output}");
        return Ok(());
    }

    println!(
        "{:<24} {:<6} {:<24} {:<24} REQUIRES",
        "ID", "ABI", "ENGINES", "MODULES"
    );
    for plugin in &plugins {
        let abi = if plugin.abi_compatible {
            format!("v{}", plugin.abi)
        } else {
            format!("v{}!", plugin.abi)
        };
        let engines = join_or_dash(&plugin.engines);
        let modules = join_or_dash(&plugin.modules);
        let requires = join_or_dash(&plugin.requires);
        println!(
            "{:<24} {:<6} {:<24} {:<24} {}",
            plugin.id, abi, engines, modules, requires
        );
        for req in &plugin.requires {
            if !loaded_ids.contains(req.as_str()) {
                println!("  warning: required plugin `{req}` not found in this path");
            }
        }
    }
    Ok(())
}

fn inspect_library(path: &Path) -> Result<InspectedPlugin, MochaError> {
    // SAFETY: Loading a plugin shared library solely to read its exported
    // static `mocha_plugin_descriptor_v1` metadata slice.
    let library = unsafe { Library::new(path) }.map_err(|error| {
        MochaError::InvalidInput(format!("failed to load `{}`: {error}", path.display()))
    })?;
    // SAFETY: `mocha_plugin_descriptor_v1` follows `PluginDescriptorFn` per ABI v1.
    let descriptor_fn: Symbol<PluginDescriptorFn> = unsafe {
        library.get(b"mocha_plugin_descriptor_v1\0").map_err(|error| {
            MochaError::InvalidInput(format!(
                "`{}` does not export mocha_plugin_descriptor_v1: {error}",
                path.display()
            ))
        })?
    };
    // SAFETY: `descriptor_fn` returns a static UTF-8 JSON slice owned by `library`.
    let slice = unsafe { descriptor_fn() };
    let bytes = unsafe { slice.as_bytes() };
    let descriptor: PluginDescriptor = serde_json::from_slice(bytes).map_err(|error| {
        MochaError::InvalidInput(format!(
            "`{}` returned invalid descriptor JSON: {error}",
            path.display()
        ))
    })?;
    Ok(InspectedPlugin {
        path: path.display().to_string(),
        id: descriptor.id,
        abi: descriptor.abi,
        abi_compatible: descriptor.abi == ABI_VERSION,
        engines: descriptor.provides.engines,
        modules: descriptor.provides.modules,
        requires: descriptor.requires,
    })
}

fn collect_libraries(path: &Path) -> Result<Vec<PathBuf>, MochaError> {
    if path.is_file() {
        return Ok(vec![path.to_path_buf()]);
    }
    if !path.is_dir() {
        return Err(MochaError::InvalidInput(format!(
            "plugin path `{}` does not exist",
            path.display()
        )));
    }
    let mut files = Vec::new();
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let candidate = entry.path();
        if candidate.is_file()
            && matches!(
                candidate.extension().and_then(OsStr::to_str),
                Some("dll" | "so" | "dylib")
            )
        {
            files.push(candidate);
        }
    }
    files.sort();
    if files.is_empty() {
        return Err(MochaError::InvalidInput(format!(
            "directory `{}` contains no plugin libraries (.dll/.so/.dylib)",
            path.display()
        )));
    }
    Ok(files)
}

fn join_or_dash(items: &[String]) -> String {
    if items.is_empty() {
        "-".to_string()
    } else {
        items.join(",")
    }
}
