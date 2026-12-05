//! Standalone Rust ↔ JVM hybrid authoring, zero-JNI bytecode compilation,
//! safe JNI bindings, and `.jar` packaging toolkit.
//!
//! `mocha-jvm` has **zero dependency** on `mocha-agent` or `mocha-plugin-abi`:
//! - Compile Rust subsets directly into verified JVM bytecode
//!   ([`mocha_jvm`], [`mocha_jvm_class`], [`mocha_java`]).
//! - Author panic-safe native JNI handlers ([`mocha_native`], [`NativeContext`],
//!   [`JvmObject`]) and lock-free off-heap shared state ([`mocha_shared`],
//!   [`SharedState`]).
//! - Bind natives in standalone `cdylib` libraries via [`mocha_jni_onload!`].
//! - Package pure-JVM classes, native bridge classes, and offline AOT
//!   [`mocha_inject`] / [`mocha_jvm_inject`] patches directly into standard
//!   `.jar` archives with [`JvmJarBuilder`].

extern crate self as mocha_jvm;

mod context;
mod error;
mod inject;
mod jar;
mod jvm;
mod loader;
mod onload;
mod pack;
mod registrar;
mod registry;
mod shared;

pub use context::NativeContext;
pub use error::NativeError;
pub use inject::{
    InjectAction, InjectHook, InjectPoint, apply_inject_hook, apply_inject_hooks_to_bytes,
    register_inject_natives,
};
pub use jar::JvmJarBuilder;
pub use jvm::{JvmObject, JvmType};
pub use loader::{build_native_loader_class, emit_native_loader_call, native_loader_class_name};
pub use onload::{JniRegistrar, run_jni_onload};
pub use pack::{MochaPackBuffer, free_mocha_pack_buffer, run_mocha_pack};
pub use registrar::{NativeManifest, NativeRegistrar, NativeRegistrarFn, NativeSignature};
pub use registry::{
    AutoItem, build_auto_jar, collect_all_inject_hooks, register_all_natives,
};
pub use shared::SharedState;

/// Zero-sized marker type representing `java.lang.Object` in `#[mocha_jvm]`
/// and generated binding signatures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Object;

impl Object {
    pub const CLASS_NAME: &'static str = "java/lang/Object";
}

/// Zero-sized marker type representing a Java array (`T[]`) in `#[mocha_jvm]`
/// and generated binding signatures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Array<T>(::core::marker::PhantomData<T>);

pub use jni;
pub use mocha_bytecode::{self, JarBuilder, JarError};
pub use mocha_jvm_macros::{
    inject_hooks, mocha_annotation, mocha_inject, mocha_java, mocha_jvm, mocha_jvm_class,
    mocha_jvm_inject, mocha_native, mocha_shared, register_injects, register_natives,
};

/// Implementation details used by generated macro code.
#[doc(hidden)]
pub mod __private {
    use std::any::Any;

    use jni::JNIEnv;

    pub use jni::sys::{
        JNIEnv as RawJniEnv, jboolean, jbyte, jchar, jdouble, jfloat, jint, jlong, jobject, jshort,
        jstring,
    };
    pub use crate::registry::{AutoItem, RegistryNode, submit as submit_registry_node};
    pub use crate::shared::bind_shared_state_thunk;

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

    pub fn panic_message(payload: Box<dyn Any + Send>) -> String {
        if let Some(message) = payload.downcast_ref::<&str>() {
            (*message).to_string()
        } else if let Some(message) = payload.downcast_ref::<String>() {
            message.clone()
        } else {
            "unknown panic payload".to_string()
        }
    }

    pub fn panic_error(payload: Box<dyn Any + Send>) -> NativeError {
        let message = panic_message(payload);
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
