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
