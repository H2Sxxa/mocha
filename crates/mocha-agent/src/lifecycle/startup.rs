use std::{
    ffi::{CStr, c_char},
    io::Write,
};

use crate::{
    JNI_ERR,
    error::{AgentError, AgentResult},
    jvm::{
        ffi::{self, JNI_OK, JavaVm, JvmtiEnv},
        jvmti, state,
    },
    plugin,
    transform::{apply::AgentReport, hook},
};

use super::{bootstrap, control};

/// Handles `Agent_OnLoad` startup initialization and arms the `VMInit` hook.
///
/// # Safety
///
/// `vm` and `options` must be the pointers supplied by the JVM to `Agent_OnLoad`.
pub(crate) unsafe fn on_load(vm: *mut JavaVm, options: *mut c_char) -> i32 {
    if vm.is_null() {
        eprintln!("mocha-agent: JavaVM pointer is null");
        return JNI_ERR;
    }
    if options.is_null() {
        eprintln!("mocha-agent: missing bootstrap option");
        return JNI_ERR;
    }

    // SAFETY: `options` was checked non-null and is a NUL-terminated string from the JVM.
    let raw_options = unsafe { CStr::from_ptr(options) }
        .to_string_lossy()
        .into_owned();
    let parsed = match bootstrap::parse_options(&raw_options) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("mocha-agent: {error}");
            return JNI_ERR;
        }
    };
    if let Err(error) = plugin::set_search_paths(&parsed.plugins) {
        eprintln!("mocha-agent: {error}");
        return JNI_ERR;
    }

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: `vm` was checked non-null and is valid for the duration of `Agent_OnLoad`.
        let jvmti = unsafe { hook::prepare_jvmti(vm, Some(vm_init)) }?;
        // SAFETY: `jvmti` is the active `JvmtiEnv` returned by `prepare_jvmti`.
        unsafe { jvmti::set_event_enabled(jvmti, ffi::JVMTI_EVENT_VM_INIT, true) }?;
        Ok::<(), String>(())
    }));

    match result {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            eprintln!("mocha-agent: failed to initialize startup agent: {error}");
            return JNI_ERR;
        }
        Err(_) => {
            eprintln!("mocha-agent: startup agent initialization panicked");
            return JNI_ERR;
        }
    }

    if let Err(message) = state::record_startup(vm, parsed.control) {
        eprintln!("mocha-agent: {message}");
    }
    JNI_OK
}

unsafe extern "system" fn vm_init(jvmti: JvmtiEnv, _jni_env: ffi::JniEnv, _thread: ffi::JThread) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: `jvmti` is the live environment supplied by the JVM to `VMInit`.
        unsafe { vm_init_inner(jvmti) };
    }));
    if result.is_err() {
        let _ = std::io::stderr().write_all(b"mocha-agent: VMInit callback panicked\n");
    }
}

unsafe fn vm_init_inner(jvmti: JvmtiEnv) {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: `jvmti` is the active `JvmtiEnv` from `VMInit`.
        unsafe { run_startup(jvmti) }
    }))
    .unwrap_or(Err(AgentError::Panic("native agent VMInit panicked")));

    if let Err(error) = outcome {
        if let Some(startup) = state::startup_state() {
            state::publish_failure(startup.vm());
        }
        let _ = writeln!(std::io::stderr(), "mocha-agent: startup failed: {error}");
    }
}

unsafe fn run_startup(_jvmti: JvmtiEnv) -> AgentResult<AgentReport> {
    let startup = state::startup_state().ok_or(AgentError::StartupStateMissing)?;
    let vm = startup.vm();
    // SAFETY: `vm` is the process-lifetime `JavaVM` recorded in `Agent_OnLoad`.
    let jvmti = unsafe { hook::prepare_jvmti(vm, None) }?;
    // SAFETY: `vm` and `jvmti` are live and valid on the `VMInit` thread.
    unsafe { control::run(vm, jvmti, &startup.endpoint, true, true) }
}
