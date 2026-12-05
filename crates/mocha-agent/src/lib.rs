mod apply;
mod attach;
mod bootstrap;
mod builtins;
mod control;
mod engine;
mod error;
mod ffi;
mod hook;
mod java;
mod jvmti;
mod module;
mod native;
mod pipeline;
mod plugin;
mod provision;
mod startup;
mod state;

use std::ffi::{c_char, c_void};

pub(crate) const JNI_ERR: i32 = -1;

/// JVMTI startup entry point invoked when launched with `-agentpath`.
///
/// # Safety
///
/// Called by the JVM with valid `vm` and `options` pointers per the JVMTI specification.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Agent_OnLoad(
    vm: *mut ffi::JavaVm,
    options: *mut c_char,
    _reserved: *mut c_void,
) -> i32 {
    // SAFETY: Forwarded directly from the JVM's `Agent_OnLoad` entry point.
    unsafe { startup::on_load(vm, options) }
}

/// JVMTI attach entry point invoked when attaching to a running JVM.
///
/// # Safety
///
/// Called by the JVM with valid `vm` and `options` pointers per the JVMTI specification.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Agent_OnAttach(
    vm: *mut ffi::JavaVm,
    options: *mut c_char,
    _reserved: *mut c_void,
) -> i32 {
    // SAFETY: Forwarded directly from the JVM's `Agent_OnAttach` entry point.
    unsafe { attach::on_attach(vm, options) }
}
