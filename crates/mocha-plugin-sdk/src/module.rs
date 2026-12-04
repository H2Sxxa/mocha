use std::{
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
    slice,
};

use mocha_plugin_abi::versions::v1::{
    ABI_VERSION, MochaBuffer, MochaHostApi, MochaModuleContext, MochaModuleProvider, MochaSlice,
    MochaValue, STATUS_ERROR, STATUS_OK, buffer_from_string,
};

use crate::{
    HostClient, ModuleScope, ModuleValue, ModuleValueRef, PluginError,
    host::{panic_message, release_owned_value},
};

/// Host services available while creating a [`Module`] instance.
pub struct ModuleContext<'a> {
    host: HostClient<'a>,
    scope_id: u64,
    loader_id: u64,
}

impl<'a> ModuleContext<'a> {
    pub fn host(&self) -> HostClient<'a> {
        self.host
    }

    pub fn scope_id(&self) -> u64 {
        self.scope_id
    }

    pub fn loader_id(&self) -> u64 {
        self.loader_id
    }
}

/// Safe trait for implementing a Mocha module provider.
///
/// Register an implementation during plugin init via
/// [`PluginContext::register_module`](crate::PluginContext::register_module),
/// or build a raw [`MochaModuleProvider`] with [`module_provider`].
pub trait Module: Sized + 'static {
    /// Module identifier matching `#[mocha_plugin(modules = [...])]`.
    const ID: &'static str;
    /// Semantic version reported to the host.
    const VERSION: &'static str;
    /// Scope under which the module is registered (defaults to global).
    const SCOPE: ModuleScope = ModuleScope::Global;

    /// Initializes the module instance when registered with the host.
    fn create(context: &ModuleContext<'_>) -> Result<Self, PluginError>;

    /// Handles a module function call and returns an owned [`ModuleValue`].
    fn call(
        &mut self,
        host: HostClient<'_>,
        function: &str,
        args: &[ModuleValueRef<'_>],
    ) -> Result<ModuleValue, PluginError>;
}

struct ModuleInstance<M> {
    host: *const MochaHostApi,
    inner: M,
    last_error: String,
}

/// Builds a [`MochaModuleProvider`] backed by safe ABI trampolines for `M`.
pub fn module_provider<M: Module>() -> MochaModuleProvider {
    MochaModuleProvider {
        abi_version: ABI_VERSION,
        id: MochaSlice::from_static(M::ID.as_bytes()),
        version: MochaSlice::from_static(M::VERSION.as_bytes()),
        scope: M::SCOPE.to_raw(),
        create: Some(module_create::<M>),
        destroy: Some(module_destroy::<M>),
        call: Some(module_call::<M>),
        last_error: Some(module_last_error::<M>),
        release_value: Some(release_owned_value),
    }
}

unsafe extern "C" fn module_create<M: Module>(context: *const MochaModuleContext) -> *mut c_void {
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: Host provides a valid `MochaModuleContext` for the duration of `create`.
        let Some(context_ref) = (unsafe { context.as_ref() }) else {
            return std::ptr::null_mut();
        };
        // SAFETY: `context_ref.host` is the stable host API pointer.
        let Some(host_ref) = (unsafe { context_ref.host.as_ref() }) else {
            return std::ptr::null_mut();
        };
        let host_client = HostClient::from_host(host_ref);
        let module_ctx = ModuleContext {
            host: host_client,
            scope_id: context_ref.scope_id,
            loader_id: context_ref.loader_id,
        };
        match M::create(&module_ctx) {
            Ok(inner) => Box::into_raw(Box::new(ModuleInstance {
                host: context_ref.host,
                inner,
                last_error: String::new(),
            }))
            .cast(),
            Err(error) => {
                host_client.log_error(&format!("module `{}` failed to create: {error}", M::ID));
                std::ptr::null_mut()
            }
        }
    }));

    match result {
        Ok(instance) => instance,
        Err(payload) => {
            // SAFETY: `context` and `context.host` are checked before dereferencing.
            if let Some(context_ref) = unsafe { context.as_ref() }
                && let Some(host_ref) = unsafe { context_ref.host.as_ref() }
            {
                HostClient::from_host(host_ref).log_error(&format!(
                    "module `{}` panicked during create: {}",
                    M::ID,
                    panic_message(payload)
                ));
            }
            std::ptr::null_mut()
        }
    }
}

unsafe extern "C" fn module_destroy<M: Module>(instance: *mut c_void) {
    if instance.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `instance` was allocated by `Box::into_raw` in `module_create::<M>`
        // and is destroyed at most once.
        unsafe {
            drop(Box::from_raw(instance as *mut ModuleInstance<M>));
        }
    }));
}

unsafe extern "C" fn module_call<M: Module>(
    instance: *mut c_void,
    function: MochaSlice,
    args: *const MochaValue,
    arg_count: usize,
    output: *mut MochaValue,
) -> i32 {
    if instance.is_null() || output.is_null() {
        return STATUS_ERROR;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: Host serializes calls per module entry; `instance` is valid.
        let state = unsafe { &mut *(instance as *mut ModuleInstance<M>) };
        // SAFETY: `state.host` is the stable host API pointer captured at `create`.
        let Some(host_ref) = (unsafe { state.host.as_ref() }) else {
            state.last_error = format!("module `{}` has no host API available", M::ID);
            return STATUS_ERROR;
        };
        // SAFETY: `function` slice is valid for the duration of `call`.
        let Ok(function) = (unsafe { function.as_str() }) else {
            state.last_error = format!("module `{}` received a non-UTF-8 function name", M::ID);
            return STATUS_ERROR;
        };
        let raw_args = if arg_count == 0 {
            &[]
        } else if args.is_null() {
            state.last_error = format!("module `{}` received null arguments pointer", M::ID);
            return STATUS_ERROR;
        } else {
            // SAFETY: Host guarantees `args` points to `arg_count` valid `MochaValue`s.
            unsafe { slice::from_raw_parts(args, arg_count) }
        };
        let mut parsed_args = Vec::with_capacity(raw_args.len());
        for raw in raw_args {
            // SAFETY: `raw` borrows from `raw_args` which outlives `M::call`.
            match unsafe { ModuleValueRef::from_raw(raw) } {
                Ok(parsed) => parsed_args.push(parsed),
                Err(error) => {
                    state.last_error = error.to_string();
                    return STATUS_ERROR;
                }
            }
        }
        match state
            .inner
            .call(HostClient::from_host(host_ref), function, &parsed_args)
        {
            Ok(value) => {
                // SAFETY: `output` is a valid aligned out-pointer provided by the host.
                unsafe { *output = value.into_raw_owned() };
                STATUS_OK
            }
            Err(error) => {
                state.last_error = error.to_string();
                STATUS_ERROR
            }
        }
    }));

    match result {
        Ok(status) => status,
        Err(payload) => {
            // SAFETY: `instance` was checked non-null and belongs to `ModuleInstance<M>`.
            let state = unsafe { &mut *(instance as *mut ModuleInstance<M>) };
            state.last_error = format!(
                "module `{}` panicked during call: {}",
                M::ID,
                panic_message(payload)
            );
            STATUS_ERROR
        }
    }
}

unsafe extern "C" fn module_last_error<M: Module>(instance: *mut c_void, output: *mut MochaBuffer) {
    if instance.is_null() || output.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `instance` was created by `module_create::<M>` and is not yet destroyed.
        let state = unsafe { &*(instance as *const ModuleInstance<M>) };
        // SAFETY: `output` is a valid aligned out-pointer provided by the host.
        unsafe { *output = buffer_from_string(state.last_error.clone()) };
    }));
}
