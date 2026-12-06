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
#[cfg(all(feature = "pack", not(mocha_runtime)))]
mod ffm;
#[cfg(all(feature = "pack", not(mocha_runtime)))]
mod inject;
#[cfg(all(feature = "pack", not(mocha_runtime)))]
mod jar;
mod jvm;
#[cfg(all(feature = "pack", not(mocha_runtime)))]
mod loader;
mod onload;
#[cfg(all(feature = "pack", not(mocha_runtime)))]
mod pack;
mod registrar;
mod registry;
mod shared;

pub use context::NativeContext;
pub use error::NativeError;
#[cfg(all(feature = "pack", not(mocha_runtime)))]
pub use inject::{
    InjectAction, InjectHook, InjectPoint, apply_inject_hook, apply_inject_hooks_to_bytes,
    register_inject_natives,
};
#[cfg(all(feature = "pack", not(mocha_runtime)))]
pub use jar::JvmJarBuilder;
pub use jvm::{
    JniPrimitiveElem, JvmObject, JvmType, with_array_critical, with_array_critical_mut,
    with_direct_buffer, with_direct_buffer_mut, with_two_arrays_critical,
};
#[cfg(all(feature = "pack", not(mocha_runtime)))]
pub use ffm::{build_ffm_binder_class, ffm_binder_class_name};
#[cfg(all(feature = "pack", not(mocha_runtime)))]
pub use loader::{build_native_loader_class, emit_native_loader_call, native_loader_class_name};
pub use onload::{JniRegistrar, run_jni_onload};
#[cfg(all(feature = "pack", not(mocha_runtime)))]
pub use pack::{MochaPackBuffer, free_mocha_pack_buffer, run_mocha_pack};
pub use registrar::{NativeRegistrar, NativeRegistrarFn};
#[cfg(all(feature = "pack", not(mocha_runtime)))]
pub use registrar::{NativeManifest, NativeSignature};
pub use registry::{AutoItem, register_all_natives};
#[cfg(all(feature = "pack", not(mocha_runtime)))]
pub use registry::{build_auto_jar, collect_all_inject_hooks};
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
#[cfg(all(feature = "pack", not(mocha_runtime)))]
pub use mocha_bytecode::{self, CompressionMethod, JarBuilder, JarError};
pub use mocha_jvm_macros::{
    inject_hooks, mocha_annotation, mocha_bind, mocha_class, mocha_fn, mocha_inject, mocha_java,
    mocha_jvm, mocha_jvm_class, mocha_jvm_inject, mocha_native, mocha_shared, register_injects,
    register_natives,
};

/// Expands its tokens only when `mocha-jvm` is compiled with build-time
/// bytecode generation enabled (`feature = "pack"` and not `cfg(mocha_runtime)`).
///
/// Downstream crates that need to touch pack-only APIs can gate them with
/// `mocha_jvm::if_pack! { ... }` without configuring `check-cfg` for
/// `cfg(mocha_runtime)`.
#[cfg(all(feature = "pack", not(mocha_runtime)))]
#[macro_export]
macro_rules! if_pack {
    ($($tt:tt)*) => {
        $($tt)*
    };
}

/// Expands to nothing in runtime-only builds (`--no-default-features` or
/// `--cfg mocha_runtime`).
#[cfg(not(all(feature = "pack", not(mocha_runtime))))]
#[macro_export]
macro_rules! if_pack {
    ($($tt:tt)*) => {};
}

/// Expands its tokens only in runtime-only builds (`--no-default-features` or
/// `--cfg mocha_runtime`).
#[cfg(not(all(feature = "pack", not(mocha_runtime))))]
#[macro_export]
macro_rules! if_runtime {
    ($($tt:tt)*) => {
        $($tt)*
    };
}

/// Expands to nothing when build-time bytecode generation is enabled.
#[cfg(all(feature = "pack", not(mocha_runtime)))]
#[macro_export]
macro_rules! if_runtime {
    ($($tt:tt)*) => {};
}

/// Internal macro alias used by `mocha-jvm-macros` expansions.
#[cfg(all(feature = "pack", not(mocha_runtime)))]
#[doc(hidden)]
#[macro_export]
macro_rules! __if_pack {
    ($($tt:tt)*) => {
        $($tt)*
    };
}

/// Expands to nothing in runtime-only builds (`--no-default-features` or
/// `--cfg mocha_runtime`).
#[cfg(not(all(feature = "pack", not(mocha_runtime))))]
#[doc(hidden)]
#[macro_export]
macro_rules! __if_pack {
    ($($tt:tt)*) => {};
}

/// Implementation details used by generated macro code.
#[doc(hidden)]
pub mod __private {
    use std::any::Any;
    use std::sync::OnceLock;

    use jni::JNIEnv;
    use jni::objects::{GlobalRef, JClass, JFieldID, JMethodID, JStaticFieldID, JStaticMethodID};
    use jni::signature::{Primitive, ReturnType};

    pub use jni::sys::{
        JNIEnv as RawJniEnv, jarray, jboolean, jbyte, jchar, jdouble, jfloat, jint, jlong,
        jobject, jshort, jstring,
    };
    pub use crate::registry::{AutoItem, RegistryNode, submit as submit_registry_node};
    pub use crate::shared::bind_shared_state_thunk;

    use crate::NativeError;

    /// Process-lifetime cached `GlobalRef` to a JVM `Class` for `#[mocha_java]` runtime JNI calls.
    pub struct CachedClass(OnceLock<GlobalRef>);

    impl CachedClass {
        pub const fn new() -> Self {
            Self(OnceLock::new())
        }

        pub fn get<'a>(
            &'a self,
            env: &mut JNIEnv<'_>,
            internal_name: &str,
        ) -> Result<&'a GlobalRef, NativeError> {
            if let Some(cls) = self.0.get() {
                return Ok(cls);
            }
            let local = env.find_class(internal_name)?;
            let global = env.new_global_ref(&local)?;
            let _ = self.0.set(global);
            self.0
                .get()
                .ok_or_else(|| NativeError::runtime("failed to cache GlobalRef"))
        }
    }

    /// Process-lifetime cached `jfieldID` stored as `usize` (`Send + Sync`).
    pub struct CachedFieldId(OnceLock<usize>);

    impl CachedFieldId {
        pub const fn new() -> Self {
            Self(OnceLock::new())
        }

        pub fn get_instance(
            &self,
            env: &mut JNIEnv<'_>,
            cls: &JClass<'_>,
            name: &str,
            descriptor: &str,
        ) -> Result<JFieldID, NativeError> {
            if let Some(&raw) = self.0.get() {
                // SAFETY: Cached raw `jfieldID` from `get_field_id` on the declaring class.
                return Ok(unsafe { JFieldID::from_raw(raw as jni::sys::jfieldID) });
            }
            let id = env.get_field_id(cls, name, descriptor)?;
            let raw = id.into_raw();
            let _ = self.0.set(raw as usize);
            Ok(unsafe { JFieldID::from_raw(raw) })
        }

        pub fn get_static(
            &self,
            env: &mut JNIEnv<'_>,
            cls: &JClass<'_>,
            name: &str,
            descriptor: &str,
        ) -> Result<JStaticFieldID, NativeError> {
            if let Some(&raw) = self.0.get() {
                return Ok(unsafe { JStaticFieldID::from_raw(raw as jni::sys::jfieldID) });
            }
            let id = env.get_static_field_id(cls, name, descriptor)?;
            let raw = id.into_raw();
            let _ = self.0.set(raw as usize);
            Ok(unsafe { JStaticFieldID::from_raw(raw) })
        }
    }

    /// Process-lifetime cached `jmethodID` stored as `usize` (`Send + Sync`).
    pub struct CachedMethodId(OnceLock<usize>);

    impl CachedMethodId {
        pub const fn new() -> Self {
            Self(OnceLock::new())
        }

        pub fn get_instance(
            &self,
            env: &mut JNIEnv<'_>,
            cls: &JClass<'_>,
            name: &str,
            descriptor: &str,
        ) -> Result<JMethodID, NativeError> {
            if let Some(&raw) = self.0.get() {
                return Ok(unsafe { JMethodID::from_raw(raw as jni::sys::jmethodID) });
            }
            let id = env.get_method_id(cls, name, descriptor)?;
            let raw = id.into_raw();
            let _ = self.0.set(raw as usize);
            Ok(unsafe { JMethodID::from_raw(raw) })
        }

        pub fn get_static(
            &self,
            env: &mut JNIEnv<'_>,
            cls: &JClass<'_>,
            name: &str,
            descriptor: &str,
        ) -> Result<JStaticMethodID, NativeError> {
            if let Some(&raw) = self.0.get() {
                return Ok(unsafe { JStaticMethodID::from_raw(raw as jni::sys::jmethodID) });
            }
            let id = env.get_static_method_id(cls, name, descriptor)?;
            let raw = id.into_raw();
            let _ = self.0.set(raw as usize);
            Ok(unsafe { JStaticMethodID::from_raw(raw) })
        }
    }

    /// Maps a JVM field or return-type descriptor to `jni::signature::ReturnType`.
    pub fn jni_ret_type(desc: &str) -> ReturnType {
        match desc.as_bytes().first().copied() {
            Some(b'Z') => ReturnType::Primitive(Primitive::Boolean),
            Some(b'B') => ReturnType::Primitive(Primitive::Byte),
            Some(b'S') => ReturnType::Primitive(Primitive::Short),
            Some(b'C') => ReturnType::Primitive(Primitive::Char),
            Some(b'I') => ReturnType::Primitive(Primitive::Int),
            Some(b'J') => ReturnType::Primitive(Primitive::Long),
            Some(b'F') => ReturnType::Primitive(Primitive::Float),
            Some(b'D') => ReturnType::Primitive(Primitive::Double),
            Some(b'V') => ReturnType::Primitive(Primitive::Void),
            Some(b'[') => ReturnType::Array,
            _ => ReturnType::Object,
        }
    }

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

    #[cfg(all(feature = "pack", not(mocha_runtime)))]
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

    #[cfg(all(feature = "pack", not(mocha_runtime)))]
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

    /// RAII guard for a JVM primitive array pinned via `GetPrimitiveArrayCritical`.
    ///
    /// Used by `#[mocha_native]` JNI fallback thunks for `&[T]` / `&mut [T]` parameters
    /// on functions without `NativeContext` (guaranteeing zero JNI calls while pinned).
    pub struct CriticalArrayGuard<T> {
        env: *mut RawJniEnv,
        array: jarray,
        ptr: *mut T,
        len: usize,
        copy_back: bool,
    }

    impl<T> CriticalArrayGuard<T> {
        /// # Safety
        ///
        /// `env` must be the active thread's valid `JNIEnv`, `array` must be a valid
        /// JVM primitive array whose element layout matches `T`, and no JNI calls may
        /// occur while this guard is alive.
        pub unsafe fn acquire(
            env: *mut RawJniEnv,
            array: jarray,
            copy_back: bool,
        ) -> Result<Self, NativeError> {
            if array.is_null() {
                return Err(NativeError::java(
                    "java/lang/NullPointerException",
                    "native primitive array argument was null",
                ));
            }
            let vtable = unsafe { **env };
            let get_len = vtable.GetArrayLength.ok_or_else(|| {
                NativeError::runtime("JNIEnv.GetArrayLength is unavailable")
            })?;
            let raw_len = unsafe { get_len(env, array) };
            let len = usize::try_from(raw_len).unwrap_or(0);
            if len == 0 {
                return Ok(Self {
                    env,
                    array,
                    ptr: ::core::ptr::NonNull::<T>::dangling().as_ptr(),
                    len: 0,
                    copy_back,
                });
            }
            let get_crit = vtable.GetPrimitiveArrayCritical.ok_or_else(|| {
                NativeError::runtime("JNIEnv.GetPrimitiveArrayCritical is unavailable")
            })?;
            let raw_ptr = unsafe { get_crit(env, array, ::core::ptr::null_mut()) };
            if raw_ptr.is_null() {
                return Err(NativeError::runtime(
                    "GetPrimitiveArrayCritical returned null",
                ));
            }
            Ok(Self {
                env,
                array,
                ptr: raw_ptr.cast::<T>(),
                len,
                copy_back,
            })
        }

        pub fn as_slice(&self) -> &[T] {
            if self.len == 0 {
                &[]
            } else {
                unsafe { ::core::slice::from_raw_parts(self.ptr, self.len) }
            }
        }

        pub fn as_mut_slice(&mut self) -> &mut [T] {
            if self.len == 0 {
                &mut []
            } else {
                unsafe { ::core::slice::from_raw_parts_mut(self.ptr, self.len) }
            }
        }
    }

    impl<T> Drop for CriticalArrayGuard<T> {
        fn drop(&mut self) {
            if self.len == 0 || self.ptr.is_null() || self.env.is_null() {
                return;
            }
            unsafe {
                let vtable = **self.env;
                if let Some(release) = vtable.ReleasePrimitiveArrayCritical {
                    let mode = if self.copy_back { 0 } else { jni::sys::JNI_ABORT };
                    release(self.env, self.array, self.ptr.cast(), mode);
                }
            }
        }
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
