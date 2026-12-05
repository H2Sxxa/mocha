use std::ffi::c_void;

use mocha_plugin_abi::{
    ABI_VERSION, MochaEngineProvider, MochaHostApi, MochaModuleProvider, STATUS_OK,
};

use crate::{
    Engine, HostClient, InjectHook, Module, NativeError, engine_provider, host::str_slice,
    inject::register_inject_engine, module_provider,
};

/// Safe access to the host API during plugin initialization.
pub struct PluginContext<'a> {
    host: &'a MochaHostApi,
}

impl<'a> PluginContext<'a> {
    /// # Safety
    ///
    /// `host` must be the valid host API pointer supplied to
    /// `mocha_plugin_init_v1`.
    #[doc(hidden)]
    pub unsafe fn from_raw(host: *const MochaHostApi) -> Option<Self> {
        // SAFETY: Caller guarantees `host` is either null or a valid `MochaHostApi` pointer.
        let host = unsafe { host.as_ref() }?;
        if host.abi_version != ABI_VERSION {
            return None;
        }
        Some(Self { host })
    }

    /// Returns the raw [`MochaHostApi`] for advanced integrations.
    pub fn host(&self) -> &'a MochaHostApi {
        self.host
    }

    /// Returns a safe [`HostClient`] wrapper around the host API.
    pub fn client(&self) -> HostClient<'a> {
        HostClient::from_host(self.host)
    }

    /// Returns a typed shortcut client for the built-in `mocha/runtime` module.
    pub fn runtime(&self) -> crate::RuntimeClient<'a> {
        self.client().runtime()
    }

    /// Returns a typed shortcut client for the built-in `mocha/query` module.
    pub fn query(&self) -> crate::QueryClient<'a> {
        self.client().query()
    }

    /// Logs an error through the host agent.
    pub fn log_error(&self, error: &NativeError) {
        self.client().log_error(&error.to_string());
    }

    /// Registers a safe [`Engine`] implementation with the host.
    pub fn register_engine<E: Engine>(&self) -> Result<(), NativeError> {
        let provider = engine_provider::<E>();
        self.register_engine_provider(&provider, E::ID)
    }

    /// Registers one or more [`#[mocha_inject]`](crate::mocha_inject) hooks
    /// (both their native bindings and an automatic bytecode weaving engine).
    pub fn register_injects(
        &self,
        engine_id: &'static str,
        version: &'static str,
        hooks: Vec<InjectHook>,
    ) -> Result<(), NativeError> {
        register_inject_engine(self, engine_id, version, hooks)
    }

    /// Registers a raw [`MochaEngineProvider`] with the host.
    pub fn register_engine_provider(
        &self,
        provider: &MochaEngineProvider,
        id: &str,
    ) -> Result<(), NativeError> {
        let register = self
            .host
            .register_engine
            .ok_or_else(|| NativeError::runtime("host API does not support engine registration"))?;
        // SAFETY: `self.host.host_data` belongs to `self.host` and `provider` is valid for the call.
        let status = unsafe { register(self.host.host_data, provider) };
        if status == STATUS_OK {
            return Ok(());
        }
        Err(NativeError::runtime(
            self.client()
                .take_last_error()
                .unwrap_or_else(|| format!("host rejected engine `{id}`")),
        ))
    }

    /// Registers a safe [`Module`] implementation with the host.
    pub fn register_module<M: Module>(&self) -> Result<(), NativeError> {
        let provider = module_provider::<M>();
        self.register_module_provider(&provider, M::ID)
    }

    /// Registers a raw [`MochaModuleProvider`] with the host.
    pub fn register_module_provider(
        &self,
        provider: &MochaModuleProvider,
        id: &str,
    ) -> Result<(), NativeError> {
        let register = self
            .host
            .register_module
            .ok_or_else(|| NativeError::runtime("host API does not support module registration"))?;
        // SAFETY: `self.host.host_data` belongs to `self.host` and `provider` is valid for the call.
        let status = unsafe { register(self.host.host_data, provider) };
        if status == STATUS_OK {
            return Ok(());
        }
        Err(NativeError::runtime(
            self.client()
                .take_last_error()
                .unwrap_or_else(|| format!("host rejected module `{id}`")),
        ))
    }

    /// # Safety
    ///
    /// `function` must remain valid for the lifetime of the target JVM and must
    /// have the exact JNI signature named by `class`, `name`, and `descriptor`.
    #[doc(hidden)]
    pub unsafe fn register_native_raw(
        &self,
        class: &str,
        name: &str,
        descriptor: &str,
        function: *mut c_void,
    ) -> Result<(), NativeError> {
        let register = self
            .host
            .register_native
            .ok_or_else(|| NativeError::runtime("host API does not support native registration"))?;
        // SAFETY: `self.host.host_data` belongs to `self.host`, slices live for the call,
        // and caller guarantees `function` matches the JNI signature for the JVM's lifetime.
        let status = unsafe {
            register(
                self.host.host_data,
                str_slice(class),
                str_slice(name),
                str_slice(descriptor),
                function,
            )
        };
        if status == STATUS_OK {
            return Ok(());
        }
        Err(NativeError::runtime(
            self.client()
                .take_last_error()
                .unwrap_or_else(|| format!("host rejected native `{class}.{name}{descriptor}`")),
        ))
    }
}
