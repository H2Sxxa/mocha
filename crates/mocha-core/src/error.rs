use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum MochaError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("failed to run `{program}`: {source}")]
    Spawn {
        program: String,
        #[source]
        source: std::io::Error,
    },

    #[error("`{program}` failed with {status}: {stderr}")]
    CommandFailed {
        program: String,
        status: String,
        stderr: String,
    },

    #[error("invalid class file `{path}`: {reason}")]
    ClassFile { path: PathBuf, reason: String },

    #[error("patch error: {0}")]
    Patch(String),

    #[error("backend `{backend}` is unavailable: {reason}")]
    BackendUnavailable { backend: String, reason: String },

    #[error("backend `{backend}` failed: {reason}")]
    Backend { backend: String, reason: String },

    #[error("JDWP protocol error: {0}")]
    Jdwp(String),

    #[error("JSON error: {0}")]
    Json(String),

    #[error("target JVM {pid} was not found")]
    TargetNotFound { pid: u32 },

    #[error("{0}")]
    InvalidInput(String),
}
