//! Safe authoring layer for Mocha plugins.
//!
//! The raw ABI lives in `mocha-plugin-abi`. This crate adds typed native handlers,
//! panic isolation, Java exception conversion, and macros that generate the
//! required exports and `extern "system"` thunks.

mod context;
mod error;
mod jvm;
mod plugin;

pub use context::NativeContext;
pub use error::NativeError;
pub use jvm::JvmType;
pub use plugin::PluginContext;

pub use jni;
pub use mocha_plugin_macros::{mocha_native, mocha_plugin, register_natives};

/// Implementation details used by generated code.
#[doc(hidden)]
pub mod __private {
    use std::any::Any;

    use jni::JNIEnv;

    pub use jni::sys::{
        JNIEnv as RawJniEnv, jboolean, jbyte, jchar, jdouble, jfloat, jint, jlong, jobject, jshort,
        jstring,
    };
    pub use mocha_plugin_abi::{
        ABI_VERSION, MochaHostApi, MochaSlice, PluginDescriptor, PluginDescriptorFn, PluginInitFn,
        PluginShutdownFn, STATUS_ERROR, STATUS_OK,
    };

    use crate::NativeError;

    pub fn panic_error(payload: Box<dyn Any + Send>) -> NativeError {
        let message = payload
            .downcast_ref::<&str>()
            .map(|message| (*message).to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "non-string panic payload".to_string());
        NativeError::java(
            "java/lang/RuntimeException",
            format!("native handler panicked: {message}"),
        )
    }

    /// # Safety
    ///
    /// `raw_env` must be the valid JNI environment for the current native call.
    pub unsafe fn throw(raw_env: *mut RawJniEnv, error: &NativeError) {
        if raw_env.is_null() {
            return;
        }
        let Ok(mut env) = (unsafe { JNIEnv::from_raw(raw_env) }) else {
            return;
        };
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        let _ = env.throw_new(error.class(), error.message());
    }
}
