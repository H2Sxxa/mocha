use std::{
    cell::Cell,
    ffi::CStr,
    io::Write,
    sync::{
        Arc, Mutex, OnceLock, RwLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use jni::JNIEnv;

use crate::jvm::{
    ffi::{self, JClass, JObject, JavaVm, JniEnv as RawJniEnv, JvmtiEnv},
    hierarchy, jvmti, state,
};

use super::pipeline::Pipeline;

static PIPELINE: OnceLock<RwLock<Option<Arc<Pipeline>>>> = OnceLock::new();
static HOOK_ERROR: OnceLock<Mutex<Option<String>>> = OnceLock::new();
static HOOK_HITS: AtomicUsize = AtomicUsize::new(0);
static CALLBACKS_INSTALLED: AtomicBool = AtomicBool::new(false);

thread_local! {
    static IN_HOOK: Cell<bool> = const { Cell::new(false) };
}

fn pipeline_slot() -> &'static RwLock<Option<Arc<Pipeline>>> {
    PIPELINE.get_or_init(|| RwLock::new(None))
}

fn error_slot() -> &'static Mutex<Option<String>> {
    HOOK_ERROR.get_or_init(|| Mutex::new(None))
}

/// Acquires (or reuses) the primary `JvmtiEnv`, requests required capabilities,
/// and installs the agent's JVMTI event callbacks.
///
/// # Safety
///
/// `vm` must be the valid `JavaVM` pointer provided by the JVM to `Agent_OnLoad`,
/// `Agent_OnAttach`, or `VMInit`.
pub(crate) unsafe fn prepare_jvmti(
    vm: *mut JavaVm,
    vm_init: Option<ffi::VmInit>,
) -> Result<JvmtiEnv, String> {
    // SAFETY: Caller guarantees `vm` is a valid `JavaVM` pointer.
    let primary = unsafe { state::primary_jvmti_for(vm) }?;
    // SAFETY: `primary` is a live `JvmtiEnv` obtained from `vm`.
    unsafe { jvmti::add_capabilities(primary) }?;
    // SAFETY: `primary` is a live `JvmtiEnv` and `vm_init`, when `Some`, is a valid callback.
    unsafe { install(primary, vm_init) }?;
    Ok(primary)
}

pub unsafe fn install(env: JvmtiEnv, vm_init: Option<ffi::VmInit>) -> Result<(), String> {
    if CALLBACKS_INSTALLED
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Ok(());
    }

    let result = unsafe { jvmti::install_callbacks(env, class_file_load_hook, vm_init) };
    if result.is_err() {
        CALLBACKS_INSTALLED.store(false, Ordering::SeqCst);
    }
    result
}

pub fn configure(pipeline: Option<Arc<Pipeline>>) -> Result<(), String> {
    let mut slot = pipeline_slot()
        .write()
        .map_err(|_| "pipeline lock was poisoned".to_string())?;
    *slot = pipeline;
    HOOK_HITS.store(0, Ordering::SeqCst);
    if let Ok(mut slot) = error_slot().lock() {
        *slot = None;
    }

    Ok(())
}

pub unsafe fn set_enabled(env: JvmtiEnv, enabled: bool) -> Result<(), String> {
    unsafe { jvmti::set_class_file_hook_enabled(env, enabled) }
}

pub fn take_error() -> Option<String> {
    error_slot().lock().ok().and_then(|mut error| error.take())
}

pub fn hits() -> usize {
    HOOK_HITS.load(Ordering::SeqCst)
}

unsafe extern "system" fn class_file_load_hook(
    env: JvmtiEnv,
    jni_env: RawJniEnv,
    class_being_redefined: JClass,
    loader: JObject,
    name: *const std::ffi::c_char,
    _protection_domain: JObject,
    class_data_len: i32,
    class_data: *const u8,
    new_class_data_len: *mut i32,
    new_class_data: *mut *mut u8,
) {
    if IN_HOOK.with(|flag| flag.replace(true)) {
        return;
    }

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        transform_in_hook(
            env,
            jni_env,
            class_being_redefined,
            loader,
            name,
            class_data_len,
            class_data,
            new_class_data_len,
            new_class_data,
        )
    }));
    IN_HOOK.with(|flag| flag.set(false));

    if let Err(message) = result.unwrap_or_else(|_| Err("transform hook panicked".to_string())) {
        store_error(message);
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn transform_in_hook(
    env: JvmtiEnv,
    jni_env: RawJniEnv,
    _class_being_redefined: JClass,
    loader: JObject,
    name: *const std::ffi::c_char,
    class_data_len: i32,
    class_data: *const u8,
    new_class_data_len: *mut i32,
    new_class_data: *mut *mut u8,
) -> Result<(), String> {
    if name.is_null()
        || class_data.is_null()
        || class_data_len < 0
        || new_class_data_len.is_null()
        || new_class_data.is_null()
    {
        return Ok(());
    }

    let class_name = unsafe { CStr::from_ptr(name) }.to_string_lossy();
    let original = unsafe { std::slice::from_raw_parts(class_data, class_data_len as usize) };
    let loader_id = loader as usize as u64;
    hierarchy::record(mocha_core::classfile::parse_class_hierarchy(original).ok());
    let pipeline = {
        let guard = pipeline_slot()
            .read()
            .map_err(|_| "pipeline lock was poisoned".to_string())?;
        let Some(pipeline) = guard.as_ref() else {
            return Ok(());
        };
        if !pipeline.matches(class_name.as_ref()) {
            return Ok(());
        }
        Arc::clone(pipeline)
    };
    HOOK_HITS.fetch_add(1, Ordering::SeqCst);

    let output = match pipeline.transform(class_name.as_ref(), loader_id, jni_env, original) {
        Ok(Some(output)) => output,
        Ok(None) => return Ok(()),
        Err(error) => {
            let jni = unsafe { JNIEnv::from_raw(jni_env.cast()) }
                .map_err(|error| format!("failed to wrap JNI environment in hook: {error}"))?;
            let _ = jni.exception_describe();
            let _ = jni.exception_clear();
            return Err(error.to_string());
        }
    };
    if output == original {
        return Ok(());
    }
    crate::builtins::query::invalidate(class_name.as_ref());

    let output_len = i32::try_from(output.len())
        .map_err(|_| "transformed class exceeds the JVMTI size limit".to_string())?;
    let allocated = unsafe { jvmti::allocate(env, output.len())? };
    unsafe {
        std::ptr::copy_nonoverlapping(output.as_ptr(), allocated, output.len());
        *new_class_data_len = output_len;
        *new_class_data = allocated;
    }
    Ok(())
}

fn store_error(message: String) {
    let _ = writeln!(
        std::io::stderr(),
        "mocha-agent: class transform failed: {message}"
    );
    if let Ok(mut slot) = error_slot().lock()
        && slot.is_none()
    {
        *slot = Some(message);
    }
}
