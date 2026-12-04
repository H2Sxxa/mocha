use std::{error::Error, fmt};

/// An error that should be surfaced to Java as an exception.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeError {
    class: &'static str,
    message: String,
}

impl NativeError {
    pub fn java(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            message: message.into(),
        }
    }

    pub fn runtime(message: impl Into<String>) -> Self {
        Self::java("java/lang/RuntimeException", message)
    }

    pub fn class(&self) -> &'static str {
        self.class
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for NativeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.class, self.message)
    }
}

impl Error for NativeError {}

impl From<&str> for NativeError {
    fn from(message: &str) -> Self {
        Self::runtime(message)
    }
}

impl From<String> for NativeError {
    fn from(message: String) -> Self {
        Self::runtime(message)
    }
}

impl From<jni::errors::Error> for NativeError {
    fn from(error: jni::errors::Error) -> Self {
        Self::runtime(error.to_string())
    }
}

/// An error returned by a safe plugin [`Engine`](crate::Engine) or
/// [`Module`](crate::Module) implementation.
///
/// The SDK records this message in the instance's `last_error` slot and logs it
/// through the host API when an engine or module operation fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginError {
    message: String,
}

impl PluginError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for PluginError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl Error for PluginError {}

impl From<&str> for PluginError {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}

impl From<String> for PluginError {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

impl From<serde_json::Error> for PluginError {
    fn from(error: serde_json::Error) -> Self {
        Self::new(error.to_string())
    }
}

impl From<NativeError> for PluginError {
    fn from(error: NativeError) -> Self {
        Self::new(error.to_string())
    }
}

impl From<PluginError> for NativeError {
    fn from(error: PluginError) -> Self {
        Self::runtime(error.message)
    }
}
