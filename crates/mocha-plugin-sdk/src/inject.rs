//! Mocha Agent engine adapter for [`#[mocha_inject]`](crate::mocha_inject)
//! and [`#[mocha_jvm_inject]`](crate::mocha_jvm_inject) hooks.

use std::{
    collections::BTreeSet,
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Mutex, OnceLock},
};

use mocha_jvm::{InjectHook, apply_inject_hooks_to_bytes, register_inject_natives};
use mocha_plugin_abi::versions::v1::{
    ABI_VERSION, MochaAsset, MochaBuffer, MochaEngineProvider, MochaHostApi, MochaModuleContext,
    MochaSlice, MochaTransformRequest, STATUS_ERROR, STATUS_OK, buffer_from_string,
    buffer_from_vec,
};

use crate::{HostClient, NativeError, PluginContext, host::panic_message};

impl PluginContext<'_> {
    /// Registers one or more [`#[mocha_inject]`](crate::mocha_inject) /
    /// [`#[mocha_jvm_inject]`](crate::mocha_jvm_inject) hooks (both their
    /// native bindings and an automatic bytecode weaving engine).
    pub fn register_injects(
        &self,
        engine_id: &'static str,
        version: &'static str,
        hooks: Vec<InjectHook>,
    ) -> Result<(), NativeError> {
        register_inject_engine(self, engine_id, version, hooks)
    }
}

struct RegisteredInjectEngine {
    id: &'static str,
    hooks: Vec<InjectHook>,
}

fn inject_registry() -> &'static Mutex<Vec<RegisteredInjectEngine>> {
    static REGISTRY: OnceLock<Mutex<Vec<RegisteredInjectEngine>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Vec::new()))
}

struct InjectInstance {
    host: *const MochaHostApi,
    hooks: Vec<InjectHook>,
    targets: Vec<String>,
    last_error: String,
}

impl InjectInstance {
    fn record_error(&mut self, error: impl Into<String>) {
        self.last_error = error.into();
        // SAFETY: `self.host` is the stable host API pointer passed to `inject_create`.
        if let Some(host) = unsafe { self.host.as_ref() } {
            HostClient::from_host(host).log_error(&self.last_error);
        }
    }
}

pub(crate) fn register_inject_engine(
    context: &PluginContext<'_>,
    engine_id: &'static str,
    version: &'static str,
    hooks: Vec<InjectHook>,
) -> Result<(), NativeError> {
    register_inject_natives(context, &hooks)?;
    {
        let mut registry = inject_registry()
            .lock()
            .map_err(|_| NativeError::runtime("inject engine registry lock was poisoned"))?;
        registry.retain(|entry| entry.id != engine_id);
        registry.push(RegisteredInjectEngine {
            id: engine_id,
            hooks,
        });
    }
    let provider = MochaEngineProvider {
        abi_version: ABI_VERSION,
        id: MochaSlice::from_static(engine_id.as_bytes()),
        version: MochaSlice::from_static(version.as_bytes()),
        create: Some(inject_create),
        targets: Some(inject_targets),
        transform: Some(inject_transform),
        destroy: Some(inject_destroy),
        last_error: Some(inject_last_error),
    };
    context.register_engine_provider(&provider, engine_id)
}

unsafe extern "C" fn inject_create(
    host: *const MochaHostApi,
    _context: *const MochaModuleContext,
    stage_json: MochaSlice,
    _assets: *const MochaAsset,
    _asset_count: usize,
) -> *mut c_void {
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: Host supplies a valid `MochaHostApi` pointer.
        let Some(host_ref) = (unsafe { host.as_ref() }) else {
            return std::ptr::null_mut();
        };
        let client = HostClient::from_host(host_ref);
        // SAFETY: `stage_json` is valid for the duration of `create`.
        let stage: serde_json::Value =
            match serde_json::from_slice(unsafe { stage_json.as_bytes() }) {
                Ok(stage) => stage,
                Err(error) => {
                    client.log_error(&format!(
                        "inject engine failed to parse stage JSON: {error}"
                    ));
                    return std::ptr::null_mut();
                }
            };
        let Some(engine_id) = stage.get("engine").and_then(serde_json::Value::as_str) else {
            client.log_error("inject stage JSON is missing `engine`");
            return std::ptr::null_mut();
        };
        let hooks = match inject_registry().lock() {
            Ok(registry) => registry
                .iter()
                .find(|entry| entry.id == engine_id)
                .map(|entry| entry.hooks.clone()),
            Err(_) => None,
        };
        let Some(hooks) = hooks else {
            client.log_error(&format!(
                "no inject hooks registered for engine `{engine_id}`"
            ));
            return std::ptr::null_mut();
        };
        let targets = hooks
            .iter()
            .map(|hook| hook.target_class.replace('.', "/"))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();

        Box::into_raw(Box::new(InjectInstance {
            host,
            hooks,
            targets,
            last_error: String::new(),
        }))
        .cast()
    }));

    result.unwrap_or(std::ptr::null_mut())
}

unsafe extern "C" fn inject_targets(instance: *mut c_void, output: *mut MochaBuffer) -> i32 {
    if instance.is_null() || output.is_null() {
        return STATUS_ERROR;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `instance` was allocated by `inject_create` and is not yet destroyed.
        let state = unsafe { &mut *(instance as *mut InjectInstance) };
        match serde_json::to_vec(&state.targets) {
            Ok(bytes) => {
                // SAFETY: `output` is a valid out-pointer provided by the host.
                unsafe { *output = buffer_from_vec(bytes) };
                STATUS_OK
            }
            Err(error) => {
                state.record_error(format!("failed to serialize inject targets: {error}"));
                STATUS_ERROR
            }
        }
    }));
    result.unwrap_or(STATUS_ERROR)
}

unsafe extern "C" fn inject_transform(
    instance: *mut c_void,
    request: *const MochaTransformRequest,
    output: *mut MochaBuffer,
) -> i32 {
    if instance.is_null() || request.is_null() || output.is_null() {
        return STATUS_ERROR;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: Host serializes transform calls per engine instance.
        let state = unsafe { &mut *(instance as *mut InjectInstance) };
        // SAFETY: `request` is valid for the duration of `transform`.
        let request = unsafe { &*request };
        // SAFETY: `request.bytes` is valid for the duration of `transform`.
        let input = unsafe { request.bytes.as_bytes() };

        match apply_inject_hooks_to_bytes(input, &state.hooks) {
            Ok(Some(bytes)) => {
                // SAFETY: `output` is a valid out-pointer provided by the host.
                unsafe { *output = buffer_from_vec(bytes) };
                STATUS_OK
            }
            Ok(None) => {
                // SAFETY: `output` is a valid out-pointer provided by the host.
                unsafe { *output = MochaBuffer::empty() };
                STATUS_OK
            }
            Err(error) => {
                state.record_error(format!("inject engine: {error}"));
                STATUS_ERROR
            }
        }
    }));

    match result {
        Ok(status) => status,
        Err(payload) => {
            // SAFETY: `instance` was checked non-null and belongs to `InjectInstance`.
            let state = unsafe { &mut *(instance as *mut InjectInstance) };
            state.record_error(format!(
                "inject engine panicked during transform: {}",
                panic_message(payload)
            ));
            STATUS_ERROR
        }
    }
}

unsafe extern "C" fn inject_destroy(instance: *mut c_void) {
    if instance.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `instance` was allocated by `Box::into_raw` in `inject_create`.
        unsafe {
            drop(Box::from_raw(instance as *mut InjectInstance));
        }
    }));
}

unsafe extern "C" fn inject_last_error(instance: *mut c_void, output: *mut MochaBuffer) {
    if instance.is_null() || output.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `instance` was allocated by `inject_create` and is not yet destroyed.
        let state = unsafe { &*(instance as *const InjectInstance) };
        // SAFETY: `output` is a valid out-pointer provided by the host.
        unsafe { *output = buffer_from_string(state.last_error.clone()) };
    }));
}
