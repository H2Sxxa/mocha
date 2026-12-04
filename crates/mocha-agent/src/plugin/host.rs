use std::{
    cell::Cell,
    ffi::c_void,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock, RwLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use libloading::Library;
use mocha_plugin_abi::{ABI_VERSION, MochaHostApi, PluginDescriptor, PluginShutdownFn, STATUS_OK};

use crate::{
    engine::EngineRegistry,
    ffi::JavaVm,
    module::{ModuleRegistry, module_context},
};

use super::{
    abi::EngineRegistration,
    api,
    engine::PluginEngineFactory,
    loader::{LoadedPlugin, load_plugins, order_plugins},
    paths::search_paths,
};

pub(super) struct PluginHostState {
    pub(super) modules: RwLock<ModuleRegistry>,
    pub(super) engines: RwLock<Vec<EngineRegistration>>,
    error: Mutex<Option<String>>,
    host_api: usize,
    java_vm: AtomicUsize,
}

impl PluginHostState {
    fn new() -> Self {
        Self {
            modules: RwLock::new(ModuleRegistry::new()),
            engines: RwLock::new(Vec::new()),
            error: Mutex::new(None),
            host_api: 0,
            java_vm: AtomicUsize::new(0),
        }
    }

    pub(super) fn set_error(&self, message: impl Into<String>) {
        if let Ok(mut error) = self.error.lock() {
            *error = Some(message.into());
        }
    }

    pub(super) fn take_error(&self) -> Option<String> {
        self.error.lock().ok().and_then(|mut error| error.take())
    }

    pub(super) fn host_api(&self) -> *const MochaHostApi {
        self.host_api as *const MochaHostApi
    }

    pub(super) fn java_vm(&self) -> *mut c_void {
        self.java_vm.load(Ordering::SeqCst) as *mut c_void
    }
}

pub struct PluginHost {
    state: Box<PluginHostState>,
    host_api: Box<MochaHostApi>,
    _libraries: Vec<Library>,
    shutdowns: Mutex<Vec<PluginShutdownFn>>,
    paths: Vec<PathBuf>,
}

// The host API contains raw pointers to stable, process-lifetime plugin host
// state. Libraries are kept alive for the lifetime of the agent.
unsafe impl Send for PluginHost {}
unsafe impl Sync for PluginHost {}

static PLUGIN_HOST: OnceLock<Result<Arc<PluginHost>, String>> = OnceLock::new();

thread_local! {
    static CURRENT_JNI_ENV: Cell<usize> = const { Cell::new(0) };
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

pub(super) fn loaded_host() -> Option<&'static Result<Arc<PluginHost>, String>> {
    PLUGIN_HOST.get()
}

pub fn set_java_vm(vm: *mut JavaVm) -> Result<(), String> {
    if search_paths().is_empty() {
        return Ok(());
    }
    global()?.set_java_vm(vm);
    Ok(())
}

pub fn registry() -> Result<EngineRegistry, String> {
    if search_paths().is_empty() {
        return Ok(EngineRegistry::builtin());
    }
    global()?.engine_registry()
}

fn global() -> Result<Arc<PluginHost>, String> {
    let requested = search_paths();
    let host = PLUGIN_HOST
        .get_or_init(|| PluginHost::load(&requested))
        .as_ref()
        .map_err(Clone::clone)?;
    if host.paths != requested {
        return Err(format!(
            "plugin search path changed after plugins were loaded: loaded {:?}, requested {:?}",
            host.paths, requested
        ));
    }
    Ok(Arc::clone(host))
}

impl PluginHost {
    fn load(paths: &[PathBuf]) -> Result<Arc<Self>, String> {
        let loaded = order_plugins(load_plugins(paths)?)?;

        let mut state = Box::new(PluginHostState::new());
        let host_api = Box::new(MochaHostApi {
            abi_version: ABI_VERSION,
            host_data: state.as_mut() as *mut PluginHostState as *mut c_void,
            java_vm: Some(api::java_vm),
            jni_env: Some(api::jni_env),
            register_module: Some(api::register_module),
            register_engine: Some(api::register_engine),
            register_native: Some(api::register_native),
            resolve_module: Some(api::resolve_module),
            call_module: Some(api::call_module),
            release_value: Some(api::release_value),
            log: Some(api::log),
            last_error: Some(api::last_error),
        });
        state.host_api = host_api.as_ref() as *const MochaHostApi as usize;
        register_builtin_modules(&state, &host_api)?;

        let mut libraries = Vec::with_capacity(loaded.len());
        let mut inits = Vec::with_capacity(loaded.len());
        let mut descriptors = Vec::with_capacity(loaded.len());
        for plugin in loaded {
            let LoadedPlugin {
                id,
                descriptor,
                library,
                init,
                shutdown,
            } = plugin;
            libraries.push(library);
            inits.push((id, init, shutdown));
            descriptors.push(descriptor);
        }

        let host = Arc::new(Self {
            state,
            host_api,
            _libraries: libraries,
            shutdowns: Mutex::new(Vec::new()),
            paths: paths.to_vec(),
        });
        let mut initialized_shutdowns: Vec<PluginShutdownFn> = Vec::new();
        for (id, init, shutdown) in inits {
            let status = unsafe { init(host.host_api.as_ref()) };
            if status != STATUS_OK {
                for shutdown in initialized_shutdowns {
                    unsafe { shutdown() };
                }
                return Err(format!(
                    "plugin `{id}` initialization failed: {}",
                    host.state
                        .take_error()
                        .unwrap_or_else(|| "no error was reported".to_string())
                ));
            }
            if let Some(shutdown) = shutdown {
                initialized_shutdowns.push(shutdown);
            }
        }
        *host
            .shutdowns
            .lock()
            .map_err(|_| "plugin shutdown registry lock was poisoned".to_string())? =
            initialized_shutdowns;

        validate_capabilities(&host, &descriptors)?;
        Ok(host)
    }

    fn set_java_vm(&self, vm: *mut JavaVm) {
        self.state.java_vm.store(vm as usize, Ordering::SeqCst);
    }

    fn engine_registry(self: &Arc<Self>) -> Result<EngineRegistry, String> {
        let mut registry = EngineRegistry::builtin();
        let registrations = self
            .state
            .engines
            .read()
            .map_err(|_| "engine registry lock was poisoned".to_string())?
            .clone();
        for registration in registrations {
            if registry.contains(&registration.id) {
                return Err(format!(
                    "plugin engine `{}` conflicts with an existing engine",
                    registration.id
                ));
            }
            registry.register(
                registration.id.clone(),
                Arc::new(PluginEngineFactory {
                    host: Arc::clone(self),
                    registration,
                }),
            );
        }
        Ok(registry)
    }

    pub(super) fn host_api_ptr(&self) -> *const MochaHostApi {
        self.host_api.as_ref() as *const MochaHostApi
    }

    pub(super) fn paths(&self) -> &[PathBuf] {
        &self.paths
    }
}

fn register_builtin_modules(
    state: &PluginHostState,
    host_api: &MochaHostApi,
) -> Result<(), String> {
    let provider = crate::query::provider();
    let mut modules = state
        .modules
        .write()
        .map_err(|_| "module registry lock was poisoned".to_string())?;
    let reserved = modules.reserve(&provider)?;
    let mut context = module_context(host_api as *const MochaHostApi, std::ptr::null_mut());
    context.jni_env = current_jni_env();
    let instance = match provider.create {
        Some(create) => unsafe { create(&context) },
        None => std::ptr::null_mut(),
    };
    modules.complete(reserved, instance);
    Ok(())
}

impl Drop for PluginHost {
    fn drop(&mut self) {
        if let Ok(shutdowns) = self.shutdowns.lock() {
            for shutdown in shutdowns.iter() {
                unsafe { shutdown() };
            }
        }
    }
}

fn validate_capabilities(
    host: &PluginHost,
    descriptors: &[PluginDescriptor],
) -> Result<(), String> {
    let engines = host
        .state
        .engines
        .read()
        .map_err(|_| "engine registry lock was poisoned".to_string())?;
    let modules = host
        .state
        .modules
        .read()
        .map_err(|_| "module registry lock was poisoned".to_string())?;

    for descriptor in descriptors {
        for id in &descriptor.provides.engines {
            if !engines.iter().any(|engine| &engine.id == id) {
                return Err(format!(
                    "plugin `{}` declares engine `{id}` but did not register it",
                    descriptor.id
                ));
            }
        }
        for id in &descriptor.provides.modules {
            if !modules.contains(id) {
                return Err(format!(
                    "plugin `{}` declares module `{id}` but did not register it",
                    descriptor.id
                ));
            }
        }
    }
    Ok(())
}
