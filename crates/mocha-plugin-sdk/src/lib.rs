//! Safe authoring layer for Mocha plugins.
//!
//! The raw ABI lives in `mocha-plugin-abi`. This crate adds:
//! - typed native handlers with panic isolation, Java exception conversion, and
//!   generated `extern "system"` thunks ([`mocha_native`], [`mocha_plugin`],
//!   [`register_natives`]);
//! - safe [`Engine`] and [`Module`] traits backed by panic-isolated ABI
//!   trampolines ([`engine_provider`], [`module_provider`]); and
//! - RAII host value management through [`HostClient`], [`ModuleValue`], and
//!   [`ModuleValueRef`].

mod builtins;
mod context;
mod engine;
mod error;
mod host;
mod inject;
mod jvm;
mod module;
mod plugin;
mod shared;

pub use builtins::{
    AgentInfo, ClassQueryRecord, ClassQueryResult, ClassesQueryResult, FieldQueryResult, JvmInfo,
    MethodQueryResult, ProcessInfo, QueriedClassEntry, QueriedField, QueriedFieldMatch,
    QueriedMethod, QueriedMethodMatch, QueryClient, RuntimeClient, RuntimeInfo,
};
pub use context::NativeContext;
pub use engine::{
    Engine, EngineContext, StageAssets, StageInfo, TransformRequest, engine_provider,
};
pub use error::{NativeError, PluginError};
pub use host::{HostClient, ModuleHandle, ModuleScope, ModuleValue, ModuleValueRef};
pub use inject::{InjectAction, InjectHook, InjectPoint};
pub use jvm::{JvmObject, JvmType};
pub use module::{Module, ModuleContext, module_provider};
pub use plugin::PluginContext;
pub use shared::SharedState;

pub use jni;
pub use mocha_plugin_macros::{
    mocha_inject, mocha_java, mocha_jvm, mocha_jvm_class, mocha_jvm_inject, mocha_native,
    mocha_plugin, mocha_shared, register_injects, register_natives,
};

/// Builds a [`ModuleValue::Json`] from a `serde_json::json!` literal without
/// hand-writing raw JSON byte strings.
///
/// ```ignore
/// use mocha_plugin_sdk::module_json;
///
/// let value = module_json!({
///     "plugin": "mocha.template",
///     "module": "template/info",
/// })?;
/// ```
#[macro_export]
macro_rules! module_json {
    ($($json:tt)+) => {
        $crate::ModuleValue::from_json(&$crate::__private::serde_json::json!($($json)+))
    };
}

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
    pub use crate::shared::bind_shared_state_thunk;
    pub use serde_json;

    use crate::NativeError;

    /// Runtime return-kind tag used by `#[mocha_java]` cross-module bindings.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum JavaValueKind {
        Void,
        Int,
        Long,
        Float,
        Double,
        String,
        Object,
    }

    pub fn emit_pop_for_kind(code: &mut ::mocha_bytecode::CodeBuilder, kind: JavaValueKind) {
        match kind {
            JavaValueKind::Void => {}
            JavaValueKind::Long | JavaValueKind::Double => {
                code.raw(::mocha_bytecode::Instruction::Pop2);
            }
            JavaValueKind::Int
            | JavaValueKind::Float
            | JavaValueKind::String
            | JavaValueKind::Object => {
                code.pop();
            }
        }
    }

    pub fn emit_println_for_kind(code: &mut ::mocha_bytecode::CodeBuilder, kind: JavaValueKind) {
        let descriptor = match kind {
            JavaValueKind::Void => "()V",
            JavaValueKind::Int => "(I)V",
            JavaValueKind::Long => "(J)V",
            JavaValueKind::Float => "(F)V",
            JavaValueKind::Double => "(D)V",
            JavaValueKind::String => "(Ljava/lang/String;)V",
            JavaValueKind::Object => "(Ljava/lang/Object;)V",
        };
        code.invoke_virtual("java/io/PrintStream", "println", descriptor);
    }

    pub fn panic_error(payload: Box<dyn Any + Send>) -> NativeError {
        let message = crate::host::panic_message(payload);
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
        // SAFETY: Caller guarantees `raw_env` is the active thread's valid `JNIEnv`.
        let Ok(mut env) = (unsafe { JNIEnv::from_raw(raw_env) }) else {
            return;
        };
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        let _ = env.throw_new(error.class(), error.message());
    }
}
