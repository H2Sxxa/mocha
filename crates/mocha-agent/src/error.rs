use thiserror::Error;

/// Convenience result alias for `mocha-agent` orchestration paths.
pub(crate) type AgentResult<T> = Result<T, AgentError>;

/// Typed error carrying structured context across agent startup, attach,
/// control-channel framing, pipeline preparation, and class transformation.
#[derive(Debug, Error)]
pub(crate) enum AgentError {
    #[error("control channel ({action}) failed: {detail}")]
    Control {
        action: &'static str,
        detail: String,
    },

    #[error("failed to load patch package: {0}")]
    Package(#[from] mocha_core::error::MochaError),

    #[error("class `{class}` is loaded by more than one class loader")]
    ClassAmbiguous { class: String },

    #[error("class `{class}` is not loaded in the target JVM")]
    ClassNotLoaded { class: String },

    #[error("stage `{stage}` (engine `{engine}`) failed transforming `{class}`: {detail}")]
    StageTransform {
        stage: String,
        engine: String,
        class: String,
        detail: String,
    },

    #[error("class transform failed: {detail}")]
    TransformFailed { detail: String },

    #[error("RetransformClasses completed without invoking ClassFileLoadHook for any target")]
    RetransformMissed,

    #[error("startup state is missing")]
    StartupStateMissing,

    #[error("{0}")]
    Panic(&'static str),

    #[error("{0}")]
    Runtime(String),
}

impl AgentError {
    pub(crate) fn control(action: &'static str, detail: impl ToString) -> Self {
        Self::Control {
            action,
            detail: detail.to_string(),
        }
    }
}

impl From<String> for AgentError {
    fn from(message: String) -> Self {
        Self::Runtime(message)
    }
}
