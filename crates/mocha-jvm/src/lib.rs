//! Standalone Rust ↔ JVM hybrid authoring, zero-JNI bytecode compilation,
//! safe JNI bindings, and `.jar` packaging toolkit.
//!
//! `mocha-jvm` has **zero dependency** on `mocha-agent` or `mocha-plugin-abi`:
//! - Compile Rust subsets directly into verified JVM bytecode
//!   ([`mocha_fn`], [`mocha_class`], [`mocha_bind`]).
//! - Author panic-safe native JNI handlers ([`mocha_native`], [`NativeContext`],
//!   [`JvmObject`]) and lock-free off-heap shared state ([`mocha_shared`],
//!   [`SharedState`]).
//! - Bind natives in standalone `cdylib` libraries via [`mocha_jni_onload!`].
//! - Package pure-JVM classes, native bridge classes, and offline AOT
//!   [`mocha_inject`] / [`mocha_jvm_inject`] patches directly into standard
//!   `.jar` archives with [`JvmJarBuilder`].

extern crate self as mocha_jvm;

mod cache;
mod context;
mod error;
#[cfg(all(feature = "pack", not(mocha_runtime)))]
mod ffm;
#[cfg(all(feature = "pack", not(mocha_runtime)))]
mod ffm_upcall;
mod handle;
#[cfg(all(feature = "pack", not(mocha_runtime)))]
mod inject;
#[cfg(all(feature = "pack", not(mocha_runtime)))]
mod jar;
mod jvm;
#[cfg(all(feature = "pack", not(mocha_runtime)))]
mod loader;
mod onload;
pub mod ops;
#[cfg(all(feature = "pack", not(mocha_runtime)))]
mod pack;
mod registrar;
mod registry;
mod shared;
pub mod txn;
pub mod upcall;
mod vm;

pub use cache::{CachedClass, CachedFieldId, CachedMethodId, IdentityCache};
pub use context::NativeContext;
pub use error::NativeError;
pub use handle::{HandleScope, JvmHandle};
pub use ops::{JvmRef, get_field, get_static, put_field, put_static};
pub use txn::{TXN_REPLAY_DESCRIPTOR, TxnContext, TxnEncoder, TxnStats};
pub use upcall::{BindingBackend, BindingDescriptor, BindingKind};
pub use vm::JavaVm;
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
pub use ffm::{build_ffm_binder_base_stub_class, build_ffm_binder_class, ffm_binder_class_name};
#[cfg(all(feature = "pack", not(mocha_runtime)))]
pub use ffm_upcall::{
    build_ffm_upcall_runtime_base_stub_class, build_ffm_upcall_runtime_class,
    ffm_upcall_runtime_class_name,
};

/// Disassembles compiled `.class` bytes with `javap -c -p` for bytecode
/// inspection and snapshot tests (M5).
///
/// Writes `class_bytes` to a temporary file and invokes `javap -c -p` on `PATH`.
#[cfg(all(feature = "pack", not(mocha_runtime)))]
pub fn javap_disassemble(class_bytes: &[u8]) -> std::io::Result<String> {
    let tmp = std::env::temp_dir().join(format!(
        "mocha_javap_{}_{}.class",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::write(&tmp, class_bytes)?;
    let output = std::process::Command::new("javap")
        .args(["-c", "-p"])
        .arg(&tmp)
        .output();
    let _ = std::fs::remove_file(&tmp);
    let output = output?;
    if !output.status.success() {
        return Err(std::io::Error::other(format!(
            "javap failed (status {}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Clears any pending JNI exception on `env` and returns `Ok(false)` (M7).
///
/// Project convention for optional fast paths: if an optional fast path fails
/// with a Java exception, clear the pending exception via this helper and fall
/// back cleanly without leaking an uncaught exception back to Java.
#[inline]
pub fn clear_pending_exception_for_fallback(env: &mut jni::JNIEnv<'_>) -> bool {
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
        true
    } else {
        false
    }
}
#[cfg(all(feature = "pack", not(mocha_runtime)))]
pub use loader::{build_native_loader_class, emit_native_loader_call, native_loader_class_name};
pub use onload::{JniRegistrar, run_jni_onload};
#[cfg(all(feature = "pack", not(mocha_runtime)))]
pub use pack::{MochaPackBuffer, free_mocha_pack_buffer, run_mocha_pack};
pub use registrar::{FfmMode, NativeRegistrar, NativeRegistrarFn};
#[cfg(all(feature = "pack", not(mocha_runtime)))]
pub use registrar::{NativeManifest, NativeSignature};
pub use registry::{AutoItem, register_all_natives};
#[cfg(all(feature = "pack", not(mocha_runtime)))]
pub use registry::{build_auto_jar, collect_all_inject_hooks};
pub use shared::SharedState;

/// Trait implemented by Rust types that represent a concrete JVM class.
///
/// This is used by bytecode-only typed helpers such as `JvmObject::cast::<T>()`
/// and by `#[mocha_class]` structs and generated bindings.
pub trait JvmClass {
    const CLASS_NAME: &'static str;
}

/// Declares a JVM `static` field as an associated constant inside a
/// `#[mocha_class_impl]` block.
///
/// ```ignore
/// #[mocha_class_impl]
/// impl SchedulerHost {
///     pub const LOCK: JvmStatic<JavaReentrantLock> = JvmStatic::new();
/// }
/// ```
///
/// Inside Mocha bytecode bodies, `Self::LOCK.get()` lowers to `getstatic` and
/// `Self::LOCK.set(value)` lowers to `putstatic`.
pub struct JvmStatic<T> {
    marker: ::core::marker::PhantomData<fn() -> T>,
}

impl<T> JvmStatic<T> {
    pub const fn new() -> Self {
        Self {
            marker: ::core::marker::PhantomData,
        }
    }

    #[allow(unused_variables)]
    pub fn get(&self) -> T {
        ::core::unreachable!("JvmStatic::get is only valid inside #[mocha_class_impl] / #[mocha_fn]")
    }

    #[allow(unused_variables)]
    pub fn set(&self, value: T) {
        ::core::unreachable!("JvmStatic::set is only valid inside #[mocha_class_impl] / #[mocha_fn]")
    }
}

/// Zero-sized marker type representing a Java array (`T[]`) in `#[mocha_class]`
/// / `#[mocha_fn]` bodies and generated binding signatures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Array<T>(::core::marker::PhantomData<T>);

impl<T> Array<T> {
    /// Allocates a new JVM object array (`anewarray`) of length `len` inside `#[mocha_class]` / `#[mocha_fn]`.
    #[inline]
    #[allow(unused_variables)]
    pub fn new(len: i32) -> Self {
        ::core::unreachable!("call inside #[mocha_fn] / #[mocha_class]")
    }
}

pub use jni;
#[cfg(all(feature = "pack", not(mocha_runtime)))]
pub use mocha_bytecode::{self, CompressionMethod, JarBuilder, JarError};
pub use mocha_jvm_macros::{
    inject_hooks, java_println, jvm, mocha_annotation, mocha_bind, mocha_class, mocha_class_impl,
    mocha_fn, mocha_inject, mocha_jvm_inject, mocha_native, mocha_shared, mocha_txn, native,
    register_injects, register_natives, try_catch,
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

    use jni::JNIEnv;
    use jni::objects::{GlobalRef, JClass, JValue, JValueOwned};
    use jni::signature::{JavaType, Primitive, ReturnType};

    pub use jni::sys::{
        JNIEnv as RawJniEnv, jarray, jboolean, jbyte, jchar, jdouble, jfloat, jint, jlong,
        jobject, jshort, jstring, jvalue,
    };
    pub use crate::cache::{CachedClass, CachedFieldId, CachedMethodId};
    pub use crate::registry::{AutoItem, RegistryNode, submit as submit_registry_node};
    pub use crate::shared::bind_shared_state_thunk;
    #[cfg(all(feature = "pack", not(mocha_runtime)))]
    pub use mocha_bytecode::AnnotationValue;
    #[cfg(not(all(feature = "pack", not(mocha_runtime))))]
    #[derive(Debug, Clone)]
    pub struct AnnotationValue;

    use crate::{JvmHandle, NativeError};

    pub fn jni_resolve_receiver(handle: u64) -> Result<GlobalRef, NativeError> {
        JvmHandle::<crate::JvmObject>::from_raw(handle)
            .resolve_jni_ref()?
            .ok_or_else(|| {
                NativeError::java("java/lang/NullPointerException", "null receiver handle")
            })
    }

    #[inline]
    pub fn jni_call_instance<'local, S: AsRef<str>>(
        env: &mut JNIEnv<'local>,
        cls_ref: &GlobalRef,
        cache: &CachedMethodId,
        receiver_handle: u64,
        name: &str,
        desc: impl FnOnce() -> S,
        ret_ty: ReturnType,
        args: &[jvalue],
    ) -> Result<JValueOwned<'local>, NativeError> {
        let self_ref = jni_resolve_receiver(receiver_handle)?;
        let cls: &JClass<'_> = cls_ref.as_obj().into();
        let mid = cache.get_instance_with(env, cls, name, desc)?;
        unsafe { env.call_method_unchecked(self_ref.as_obj(), mid, ret_ty, args) }
            .map_err(|e| take_jni_exception(env, e))
    }

    #[inline]
    pub fn jni_call_static<'local, S: AsRef<str>>(
        env: &mut JNIEnv<'local>,
        cls_ref: &GlobalRef,
        cache: &CachedMethodId,
        name: &str,
        desc: impl FnOnce() -> S,
        ret_ty: ReturnType,
        args: &[jvalue],
    ) -> Result<JValueOwned<'local>, NativeError> {
        let cls: &JClass<'_> = cls_ref.as_obj().into();
        let mid = cache.get_static_with(env, cls, name, desc)?;
        unsafe { env.call_static_method_unchecked(cls, mid, ret_ty, args) }
            .map_err(|e| take_jni_exception(env, e))
    }

    #[inline]
    pub fn jni_new_object_handle<T, S: AsRef<str>>(
        env: &mut JNIEnv<'_>,
        cls_ref: &GlobalRef,
        cache: &CachedMethodId,
        desc: impl FnOnce() -> S,
        args: &[jvalue],
    ) -> Result<JvmHandle<T>, NativeError> {
        let cls: &JClass<'_> = cls_ref.as_obj().into();
        let mid = cache.get_instance_with(env, cls, "<init>", desc)?;
        let obj = unsafe { env.new_object_unchecked(cls, mid, args) }
            .map_err(|e| take_jni_exception(env, e))?;
        if obj.is_null() {
            Ok(JvmHandle::NULL)
        } else {
            Ok(JvmHandle::from_global_ref(env.new_global_ref(&obj)?))
        }
    }

    /// Debug-only runtime receiver type guard before `get_field_unchecked` /
    /// `set_field_unchecked`. Zero cost in release builds.
    #[inline]
    pub fn debug_check_receiver(
        env: &mut JNIEnv<'_>,
        cls: &JClass<'_>,
        obj: &jni::objects::JObject<'_>,
        class_name: &str,
        member_name: &str,
    ) {
        #[cfg(debug_assertions)]
        {
            if !obj.is_null() {
                let ok = env.is_instance_of(obj, cls).unwrap_or(false);
                debug_assert!(
                    ok,
                    "mocha_bind receiver type mismatch for `{class_name}.{member_name}`: object is not an instance of `{class_name}`"
                );
            }
        }
        #[cfg(not(debug_assertions))]
        {
            let _ = (env, cls, obj, class_name, member_name);
        }
    }

    #[inline]
    pub fn jni_get_instance_field<'local, S: AsRef<str>>(
        env: &mut JNIEnv<'local>,
        cls_ref: &GlobalRef,
        cache: &CachedFieldId,
        receiver_handle: u64,
        class_name: &str,
        name: &str,
        desc: impl FnOnce() -> S,
        ret_ty: ReturnType,
    ) -> Result<JValueOwned<'local>, NativeError> {
        let self_ref = jni_resolve_receiver(receiver_handle)?;
        let cls: &JClass<'_> = cls_ref.as_obj().into();
        let fid = cache.get_instance_with(env, cls, name, desc)?;
        debug_check_receiver(env, cls, self_ref.as_obj(), class_name, name);
        env.get_field_unchecked(self_ref.as_obj(), fid, ret_ty)
            .map_err(|e| take_jni_exception(env, e))
    }

    #[inline]
    pub fn jni_set_instance_field<S: AsRef<str>>(
        env: &mut JNIEnv<'_>,
        cls_ref: &GlobalRef,
        cache: &CachedFieldId,
        receiver_handle: u64,
        class_name: &str,
        name: &str,
        desc: impl FnOnce() -> S,
        val: JValue<'_, '_>,
    ) -> Result<(), NativeError> {
        let self_ref = jni_resolve_receiver(receiver_handle)?;
        let cls: &JClass<'_> = cls_ref.as_obj().into();
        let fid = cache.get_instance_with(env, cls, name, desc)?;
        debug_check_receiver(env, cls, self_ref.as_obj(), class_name, name);
        env.set_field_unchecked(self_ref.as_obj(), fid, val)
            .map_err(|e| take_jni_exception(env, e))
    }

    #[inline]
    pub fn jni_get_static_field<'local, S: AsRef<str>>(
        env: &mut JNIEnv<'local>,
        cls_ref: &GlobalRef,
        cache: &CachedFieldId,
        name: &str,
        desc: impl FnOnce() -> S,
        java_ty: JavaType,
    ) -> Result<JValueOwned<'local>, NativeError> {
        let cls: &JClass<'_> = cls_ref.as_obj().into();
        let fid = cache.get_static_with(env, cls, name, desc)?;
        env.get_static_field_unchecked(cls, fid, java_ty)
            .map_err(|e| take_jni_exception(env, e))
    }

    #[inline]
    pub fn jni_set_static_field<S: AsRef<str>>(
        env: &mut JNIEnv<'_>,
        cls_ref: &GlobalRef,
        cache: &CachedFieldId,
        name: &str,
        desc: impl FnOnce() -> S,
        val: JValue<'_, '_>,
    ) -> Result<(), NativeError> {
        let cls: &JClass<'_> = cls_ref.as_obj().into();
        let fid = cache.get_static_with(env, cls, name, desc)?;
        env.set_static_field(cls, fid, val)
            .map_err(|e| take_jni_exception(env, e))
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

    /// Runtime return-kind tag used by `#[mocha_bind]` cross-module bindings.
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

    /// Converts a `jni::errors::Error` into a [`NativeError`], capturing and
    /// clearing any pending JVM exception's class name and message so callers can
    /// handle `Err(NativeError)` cleanly without leaving a dangling exception on
    /// the JVM thread.
    pub fn take_jni_exception(env: &mut JNIEnv<'_>, err: jni::errors::Error) -> NativeError {
        if !env.exception_check().unwrap_or(false) {
            return NativeError::from(err);
        }
        let Ok(exc) = env.exception_occurred() else {
            let _ = env.exception_clear();
            return NativeError::from(err);
        };
        let _ = env.exception_clear();

        let class_name = env
            .get_object_class(&exc)
            .ok()
            .and_then(|cls| {
                env.call_method(&cls, "getName", "()Ljava/lang/String;", &[])
                    .ok()
            })
            .and_then(|v| v.l().ok())
            .and_then(|obj| {
                if obj.is_null() {
                    None
                } else {
                    let js = jni::objects::JString::from(obj);
                    env.get_string(&js)
                        .ok()
                        .map(|s| String::from(s).replace('.', "/"))
                }
            })
            .unwrap_or_else(|| "java/lang/RuntimeException".to_string());

        let msg = env
            .call_method(&exc, "getMessage", "()Ljava/lang/String;", &[])
            .ok()
            .and_then(|v| v.l().ok())
            .and_then(|obj| {
                if obj.is_null() {
                    None
                } else {
                    let js = jni::objects::JString::from(obj);
                    env.get_string(&js).ok().map(String::from)
                }
            })
            .unwrap_or_else(|| err.to_string());

        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        NativeError::java(class_name, msg)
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
