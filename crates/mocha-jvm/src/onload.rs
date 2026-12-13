use std::{
    cell::RefCell,
    ffi::{CString, c_void},
    panic::{AssertUnwindSafe, catch_unwind},
};

use jni::{
    JNIEnv, JavaVM, NativeMethod,
    sys::{JNI_ERR, JNI_VERSION_1_8, JavaVM as RawJavaVM, jint},
};

use crate::{NativeError, NativeRegistrar};

/// Standalone JNI registrar used inside `JNI_OnLoad` to bind `#[mocha_native]`,
/// `#[mocha_shared]`, and `#[mocha_inject]` methods directly via standard JNI
/// `RegisterNatives` — with zero dependency on `mocha-agent`.
pub struct JniRegistrar<'local> {
    env: RefCell<JNIEnv<'local>>,
}

impl<'local> JniRegistrar<'local> {
    pub fn new(env: JNIEnv<'local>) -> Self {
        Self {
            env: RefCell::new(env),
        }
    }
}

impl NativeRegistrar for JniRegistrar<'_> {
    unsafe fn register_native_raw(
        &self,
        class: &str,
        name: &str,
        descriptor: &str,
        function: *mut c_void,
    ) -> Result<(), NativeError> {
        let internal_class = class.replace('.', "/");
        let name_c = CString::new(name)
            .map_err(|_| NativeError::runtime(format!("native method name contains NUL: {name}")))?;
        let desc_c = CString::new(descriptor).map_err(|_| {
            NativeError::runtime(format!("native descriptor contains NUL: {descriptor}"))
        })?;

        let mut env = self.env.borrow_mut();
        let jclass = find_class_without_init(&mut env, &internal_class)?;
        let method = NativeMethod {
            name: name_c.to_string_lossy().into_owned().into(),
            sig: desc_c.to_string_lossy().into_owned().into(),
            fn_ptr: function,
        };
        env.register_native_methods(&jclass, &[method])
            .map_err(|error| {
                NativeError::runtime(format!(
                    "JNI_OnLoad RegisterNatives failed for `{internal_class}.{name}{descriptor}`: {error}"
                ))
            })?;
        Ok(())
    }

    unsafe fn register_native_ffm(
        &self,
        class: &str,
        name: &str,
        descriptor: &str,
        jni_function: *mut c_void,
        _ffm_symbol: &str,
    ) -> Result<(), NativeError> {
        let jni_name = format!("__jni_{name}");
        // Try the generated FFM-bridge private native fallback method first; if the
        // target class is a custom non-FFM bridge class, clear any NoSuchMethodError
        // and fall back to registering `name` directly.
        if unsafe { self.register_native_raw(class, &jni_name, descriptor, jni_function) }.is_ok() {
            return Ok(());
        }
        {
            let env = self.env.borrow_mut();
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
        }
        unsafe { self.register_native_raw(class, name, descriptor, jni_function) }
    }
}

/// Resolves a `JClass` without running its `<clinit>` (`Class.forName(name, false, loader)`),
/// preventing re-entrant static initializers from calling unbound native methods during `JNI_OnLoad`.
fn find_class_without_init<'local>(
    env: &mut JNIEnv<'local>,
    internal_class: &str,
) -> Result<jni::objects::JClass<'local>, NativeError> {
    use jni::objects::{JClass, JValue};

    let dot_name = env.new_string(internal_class.replace('/', "."))?;
    let thread = env
        .call_static_method(
            "java/lang/Thread",
            "currentThread",
            "()Ljava/lang/Thread;",
            &[],
        )?
        .l()?;
    let loader = env
        .call_method(
            &thread,
            "getContextClassLoader",
            "()Ljava/lang/ClassLoader;",
            &[],
        )?
        .l()?;
    if !loader.is_null()
        && let Ok(val) = env.call_static_method(
            "java/lang/Class",
            "forName",
            "(Ljava/lang/String;ZLjava/lang/ClassLoader;)Ljava/lang/Class;",
            &[
                JValue::Object(&dot_name),
                JValue::Bool(0),
                JValue::Object(&loader),
            ],
        )
        && let Ok(obj) = val.l()
    {
        return Ok(JClass::from(obj));
    }
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    env.find_class(internal_class).map_err(|error| {
        NativeError::runtime(format!(
            "JNI_OnLoad failed to find class `{internal_class}`: {error}"
        ))
    })
}

/// Entry-point helper invoked by [`mocha_jni_onload!`](crate::mocha_jni_onload).
///
/// # Safety
///
/// `vm` must be the valid `JavaVM*` supplied by the JVM to `JNI_OnLoad`.
pub unsafe fn run_jni_onload<F>(vm: *mut RawJavaVM, register: F) -> jint
where
    F: FnOnce(&JniRegistrar<'_>) -> Result<(), NativeError>,
{
    if vm.is_null() {
        return JNI_ERR;
    }
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<jint, NativeError> {
        // SAFETY: Caller guarantees `vm` is the live `JavaVM*` from `JNI_OnLoad`.
        let _ = unsafe { crate::vm::JavaVm::init_global(vm) };
        let jvm = unsafe { JavaVM::from_raw(vm) }?;
        let env = jvm.get_env()?;
        let registrar = JniRegistrar::new(env);
        register(&registrar)?;
        Ok(JNI_VERSION_1_8)
    }));
    match outcome {
        Ok(Ok(version)) => version,
        Ok(Err(error)) => {
            eprintln!("[mocha-jvm] JNI_OnLoad failed: {error}");
            JNI_ERR
        }
        Err(_) => {
            eprintln!("[mocha-jvm] JNI_OnLoad panicked");
            JNI_ERR
        }
    }
}

/// Exports a standard `JNI_OnLoad` symbol (and the Panama FFM upcall handshake
/// symbol `__mocha_ffm_init_upcalls`) for a standalone Rust `cdylib` that runs
/// without `mocha-agent`.
///
/// # Example
/// ```ignore
/// mocha_jvm::mocha_jni_onload!(|reg| {
///     mocha_jvm::register_natives!(reg, hello, add)?;
///     TickState::register(reg)?;
///     Ok(())
/// });
/// ```
#[macro_export]
macro_rules! mocha_jni_onload {
    (|$reg:ident| $body:block) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "system" fn JNI_OnLoad(
            vm: *mut $crate::jni::sys::JavaVM,
            _reserved: *mut ::core::ffi::c_void,
        ) -> $crate::jni::sys::jint {
            // SAFETY: Invoked by the JVM with a live `JavaVM*`.
            unsafe {
                $crate::run_jni_onload(vm, |$reg: &$crate::JniRegistrar<'_>| -> ::core::result::Result<(), $crate::NativeError> {
                    $body
                })
            }
        }

        #[unsafe(no_mangle)]
        #[allow(clippy::too_many_arguments)]
        pub extern "C" fn __mocha_ffm_init_upcalls(
            register_fn: usize,
            handle_release_fn: usize,
            handle_release_batch_fn: usize,
            take_exc_fn: usize,
            tramp_void_i64: usize,
            tramp_i32_i64: usize,
            tramp_i64_i64: usize,
            tramp_void_i64_i32: usize,
            tramp_i32_i64_i32: usize,
        ) {
            $crate::upcall::init_upcalls(
                register_fn,
                handle_release_fn,
                handle_release_batch_fn,
                take_exc_fn,
                tramp_void_i64,
                tramp_i32_i64,
                tramp_i64_i64,
                tramp_void_i64_i32,
                tramp_i32_i64_i32,
            );
        }
    };
}
