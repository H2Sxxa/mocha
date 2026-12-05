use std::sync::OnceLock;

use mocha_core::model::PatchPackage;

use crate::{
    ffi::{self, JavaVm, JvmtiEnv, get_jvmti_env},
    hook, java, jvmti,
};

pub(crate) struct StartupState {
    vm: usize,
    pub(crate) endpoint: String,
}

impl StartupState {
    pub(crate) fn vm(&self) -> *mut JavaVm {
        self.vm as *mut JavaVm
    }
}

static STARTUP: OnceLock<StartupState> = OnceLock::new();
static PRIMARY_JVMTI: OnceLock<usize> = OnceLock::new();

pub(crate) fn record_startup(vm: *mut JavaVm, endpoint: String) -> Result<(), &'static str> {
    STARTUP
        .set(StartupState {
            vm: vm as usize,
            endpoint,
        })
        .map_err(|_| "startup state was already initialized")
}

pub(crate) fn startup_state() -> Option<&'static StartupState> {
    STARTUP.get()
}

pub(crate) fn is_startup_mode() -> bool {
    STARTUP.get().is_some()
}

pub(crate) fn primary_jvmti() -> Option<JvmtiEnv> {
    PRIMARY_JVMTI.get().map(|&ptr| ptr as JvmtiEnv)
}

pub(crate) fn agent_mode() -> &'static str {
    if is_startup_mode() {
        "startup"
    } else {
        "attach"
    }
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
    let current = unsafe { get_jvmti_env(vm) }?;
    let primary = *PRIMARY_JVMTI.get_or_init(|| current as usize) as JvmtiEnv;
    // SAFETY: `primary` is a live `JvmtiEnv` obtained from `vm`.
    unsafe { jvmti::add_capabilities(primary) }?;
    // SAFETY: `primary` is a live `JvmtiEnv` and `vm_init`, when `Some`, is a valid callback.
    unsafe { hook::install(primary, vm_init) }?;
    Ok(primary)
}

pub(crate) fn publish_state(vm: *mut JavaVm, package: &PatchPackage) -> Result<(), String> {
    let persistent = if is_startup_mode() { "true" } else { "false" };
    java::set_system_properties(
        vm,
        &[
            ("mocha.agent.mode", agent_mode()),
            ("mocha.agent.persistent", persistent),
            ("mocha.agent.status", "ok"),
            ("mocha.agent.patch_id", package.id.as_str()),
            ("mocha.agent.patch_hash", package.content_hash.as_str()),
            ("mocha.agent.version", env!("CARGO_PKG_VERSION")),
        ],
    )
}

pub(crate) fn publish_failure(vm: *mut JavaVm) {
    let persistent = if is_startup_mode() { "true" } else { "false" };
    let _ = java::set_system_properties(
        vm,
        &[
            ("mocha.agent.mode", agent_mode()),
            ("mocha.agent.persistent", persistent),
            ("mocha.agent.status", "error"),
            ("mocha.agent.patch_id", ""),
            ("mocha.agent.patch_hash", ""),
        ],
    );
}
