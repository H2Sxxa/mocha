use std::{borrow::Cow, error::Error, fmt};

/// An error that should be surfaced to Java as an exception or returned from a
/// native-to-Java binding call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeError {
    class: Cow<'static, str>,
    message: String,
}

impl NativeError {
    pub fn java(class: impl Into<Cow<'static, str>>, message: impl Into<String>) -> Self {
        Self {
            class: class.into(),
            message: message.into(),
        }
    }

    pub fn runtime(message: impl Into<String>) -> Self {
        Self::java("java/lang/RuntimeException", message)
    }

    pub fn stale_handle(handle: u64) -> Self {
        Self::java(
            "java/lang/IllegalStateException",
            format!("stale or invalid JVM object handle: 0x{handle:016x}"),
        )
    }

    pub fn method_not_registered(class: &str, name: &str, descriptor: &str) -> Self {
        Self::java(
            "java/lang/NoSuchMethodError",
            format!("FFM upcall method not registered: {class}.{name}{descriptor}"),
        )
    }

    pub fn unsupported_backend(reason: impl Into<String>) -> Self {
        Self::java("java/lang/UnsupportedOperationException", reason)
    }

    pub fn class(&self) -> &str {
        &self.class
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
