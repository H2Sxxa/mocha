use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    sync::{
        RwLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use mocha_plugin_abi::MochaHostApi;

use super::{abi::EngineRegistration, module::ModuleRegistry};

pub(super) struct PluginHostState {
    pub(super) modules: RwLock<ModuleRegistry>,
    pub(super) engines: RwLock<Vec<EngineRegistration>>,
    pub(super) host_api: usize,
    pub(super) java_vm: AtomicUsize,
}

impl PluginHostState {
    pub(super) fn new() -> Self {
        Self {
            modules: RwLock::new(ModuleRegistry::new()),
            engines: RwLock::new(Vec::new()),
            host_api: 0,
            java_vm: AtomicUsize::new(0),
        }
    }

    pub(super) fn set_error(&self, message: impl Into<String>) {
        let message = message.into();
        LAST_HOST_ERROR.with(|slot| *slot.borrow_mut() = Some(message));
    }

    pub(super) fn take_error(&self) -> Option<String> {
        LAST_HOST_ERROR.with(|slot| slot.borrow_mut().take())
    }

    pub(super) fn host_api(&self) -> *const MochaHostApi {
        self.host_api as *const MochaHostApi
    }

    pub(super) fn java_vm(&self) -> *mut c_void {
        self.java_vm.load(Ordering::SeqCst) as *mut c_void
    }
}

thread_local! {
    static CURRENT_JNI_ENV: Cell<usize> = const { Cell::new(0) };
    static LAST_HOST_ERROR: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub(super) struct JniEnvScope {
    previous: usize,
}

impl Drop for JniEnvScope {
    fn drop(&mut self) {
        CURRENT_JNI_ENV.with(|current| current.set(self.previous));
    }
}

pub(super) fn enter_jni_env(env: *mut c_void) -> JniEnvScope {
    let previous = CURRENT_JNI_ENV.with(|current| current.replace(env as usize));
    JniEnvScope { previous }
}

pub(super) fn current_jni_env() -> *mut c_void {
    CURRENT_JNI_ENV.with(Cell::get) as *mut c_void
}
