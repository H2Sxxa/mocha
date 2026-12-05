use std::{
    ffi::c_void,
    path::PathBuf,
    sync::{Arc, OnceLock, atomic::Ordering},
};

use libloading::Library;
use mocha_plugin_abi::{ABI_VERSION, MochaHostApi, PluginDescriptor, PluginShutdownFn, STATUS_OK};

use crate::{engine::EngineRegistry, jvm::ffi::JavaVm};

use super::{
    api,
    engine::PluginEngineFactory,
    loader::{LoadedPlugin, load_plugins, order_plugins},
    module::module_context,
    paths::search_paths,
    state::{PluginHostState, current_jni_env},
};

pub struct PluginHost {
    state: Box<PluginHostState>,
    host_api: Box<MochaHostApi>,
    _libraries: Vec<Library>,
    shutdowns: OnceLock<Vec<PluginShutdownFn>>,
    paths: Vec<PathBuf>,
}

// The host API contains raw pointers to stable, process-lifetime plugin host
// state. Libraries are kept alive for the lifetime of the agent.
unsafe impl Send for PluginHost {}
unsafe impl Sync for PluginHost {}

static PLUGIN_HOST: OnceLock<Result<Arc<PluginHost>, String>> = OnceLock::new();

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
            shutdowns: OnceLock::new(),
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
        let _ = host.shutdowns.set(initialized_shutdowns);

        validate_capabilities(&host.state, &descriptors)?;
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
        let host_api = self.host_api.as_ref() as *const MochaHostApi as usize;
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
                    host_api,
                    registration,
                }),
            );
        }
        Ok(registry)
    }

    pub(super) fn paths(&self) -> &[PathBuf] {
        &self.paths
    }
}

fn register_builtin_modules(
    state: &PluginHostState,
    host_api: &MochaHostApi,
) -> Result<(), String> {
    let mut modules = state
        .modules
        .write()
        .map_err(|_| "module registry lock was poisoned".to_string())?;
    for provider in crate::builtins::providers() {
        let reserved = modules.reserve(&provider)?;
        let mut context = module_context(host_api as *const MochaHostApi, std::ptr::null_mut());
        context.jni_env = current_jni_env();
        let instance = match provider.create {
            Some(create) => unsafe { create(&context) },
            None => std::ptr::null_mut(),
        };
        modules.complete(reserved, instance);
    }
    Ok(())
}

impl Drop for PluginHost {
    fn drop(&mut self) {
        if let Some(shutdowns) = self.shutdowns.get() {
            for shutdown in shutdowns {
                unsafe { shutdown() };
            }
        }
    }
}

fn validate_capabilities(
    state: &PluginHostState,
    descriptors: &[PluginDescriptor],
) -> Result<(), String> {
    let engines = state
        .engines
        .read()
        .map_err(|_| "engine registry lock was poisoned".to_string())?;
    let modules = state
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
