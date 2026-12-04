use std::{
    ffi::OsStr,
    path::PathBuf,
    sync::{Mutex, OnceLock},
};

static CONFIGURED_PATHS: OnceLock<Mutex<Vec<PathBuf>>> = OnceLock::new();

pub(super) fn search_paths() -> Vec<PathBuf> {
    let configured = CONFIGURED_PATHS
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .map(|paths| paths.clone())
        .unwrap_or_default();
    merge_paths(
        std::env::var_os("MOCHA_PLUGIN_PATH").as_deref(),
        &configured,
    )
}

pub(super) fn prepare(paths: &[PathBuf]) -> Result<(Vec<PathBuf>, Vec<PathBuf>), String> {
    let configured = CONFIGURED_PATHS
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .map_err(|_| "plugin path configuration lock was poisoned".to_string())?;
    let mut merged = configured.clone();
    push_unique(&mut merged, paths);
    let requested = merge_paths(std::env::var_os("MOCHA_PLUGIN_PATH").as_deref(), &merged);
    Ok((merged, requested))
}

pub(super) fn commit(paths: Vec<PathBuf>) -> Result<(), String> {
    let mut configured = CONFIGURED_PATHS
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .map_err(|_| "plugin path configuration lock was poisoned".to_string())?;
    *configured = paths;
    Ok(())
}

pub(super) fn merge_paths(value: Option<&OsStr>, configured: &[PathBuf]) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(value) = value {
        for path in std::env::split_paths(value) {
            push_unique(&mut paths, std::slice::from_ref(&path));
        }
    }
    push_unique(&mut paths, configured);
    paths
}

fn push_unique(paths: &mut Vec<PathBuf>, values: &[PathBuf]) {
    for value in values {
        if !paths.contains(value) {
            paths.push(value.clone());
        }
    }
}
