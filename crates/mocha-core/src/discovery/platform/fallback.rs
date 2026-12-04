use std::path::PathBuf;

use crate::error::MochaError;

pub(crate) fn enumerate_java_processes() -> Result<Vec<u32>, MochaError> {
    Ok(Vec::new())
}

pub(crate) fn process_executable(_pid: u32) -> Option<PathBuf> {
    None
}
