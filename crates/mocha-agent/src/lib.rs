mod builtins;
mod engine;
mod error;
mod jvm;
mod lifecycle;
mod plugin;
mod transform;

use std::ffi::{c_char, c_void};

pub(crate) const JNI_ERR: i32 = -1;

/// JVMTI startup entry point invoked when launched with `-agentpath`.
///
/// # Safety
///
/// Called by the JVM with valid `vm` and `options` pointers per the JVMTI specification.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Agent_OnLoad(
    vm: *mut jvm::ffi::JavaVm,
    options: *mut c_char,
    _reserved: *mut c_void,
) -> i32 {
    // SAFETY: Forwarded directly from the JVM's `Agent_OnLoad` entry point.
    unsafe { lifecycle::startup::on_load(vm, options) }
}

/// JVMTI attach entry point invoked when attaching to a running JVM.
///
/// # Safety
///
/// Called by the JVM with valid `vm` and `options` pointers per the JVMTI specification.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Agent_OnAttach(
    vm: *mut jvm::ffi::JavaVm,
    options: *mut c_char,
    _reserved: *mut c_void,
) -> i32 {
    // SAFETY: Forwarded directly from the JVM's `Agent_OnAttach` entry point.
    unsafe { lifecycle::attach::on_attach(vm, options) }
}
