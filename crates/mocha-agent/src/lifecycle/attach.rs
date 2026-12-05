use std::ffi::{CStr, c_char};

use mocha_core::model::PatchPackage;

use crate::{
    JNI_ERR,
    error::AgentError,
    jvm::{
        ffi::{JNI_OK, JavaVm},
        state,
    },
    plugin,
    transform::{apply, hook},
};

use super::{bootstrap, control};

/// Handles `Agent_OnAttach` live-attach invocation and applies the requested patch.
///
/// # Safety
///
/// `vm` and `options` must be the pointers supplied by the JVM to `Agent_OnAttach`.
pub(crate) unsafe fn on_attach(vm: *mut JavaVm, options: *mut c_char) -> i32 {
    if vm.is_null() {
        eprintln!("mocha-agent: JavaVM pointer is null");
        return JNI_ERR;
    }
    if options.is_null() {
        eprintln!("mocha-agent: missing agent option");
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
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: `vm` was checked non-null and is valid for the duration of `Agent_OnAttach`.
        let jvmti = unsafe { hook::prepare_jvmti(vm, None) }?;
        let persistent = state::is_startup_mode();
        if let Some(endpoint) = parsed.control.as_deref() {
            // SAFETY: `vm` and `jvmti` are live and valid on the attach thread.
            unsafe { control::run(vm, jvmti, endpoint, persistent, false) }.map(|_| ())
        } else if let Some(patch_path) = parsed.patch.as_deref() {
            let package = PatchPackage::load(patch_path, None)?;
            // SAFETY: `vm` and `jvmti` are live and valid on the attach thread.
            unsafe { apply::apply_package(vm, jvmti, &package, persistent, false) }?;
            let _ = state::publish_state(vm, &package);
            Ok(())
        } else {
            plugin::set_java_vm(vm)?;
            let _ = plugin::registry()?;
            let _ = state::publish_ready(vm);
            Ok(())
        }
    }))
    .unwrap_or(Err(AgentError::Panic("native agent panicked")));

    match outcome {
        Ok(()) => JNI_OK,
        Err(error) => {
            state::publish_failure(vm);
            eprintln!("mocha-agent: {error}");
            JNI_ERR
        }
    }
}
