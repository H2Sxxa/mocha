use std::{
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
    slice,
};

use mocha_plugin_abi::versions::v1::{
    ABI_VERSION, MochaAsset, MochaBuffer, MochaEngineProvider, MochaHostApi, MochaModuleContext,
    MochaSlice, MochaTransformRequest, STATUS_ERROR, STATUS_OK, buffer_from_string,
    buffer_from_vec,
};
use serde::Deserialize;
use serde_json::Value;

use crate::{HostClient, NativeContext, PluginError, host::panic_message};

/// Parsed stage metadata passed to [`Engine::prepare`].
#[derive(Debug, Clone, Deserialize)]
pub struct StageInfo {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub order: i32,
    #[serde(default)]
    pub engine: String,
    #[serde(default)]
    pub entry: Option<String>,
    #[serde(default)]
    pub targets: Vec<String>,
    #[serde(default)]
    pub options: Value,
}

impl StageInfo {
    /// Returns the stage's `entry` path or an error when omitted.
    pub fn require_entry(&self) -> Result<&str, PluginError> {
        self.entry.as_deref().ok_or_else(|| {
            PluginError::new(format!(
                "stage `{}` (engine `{}`) is missing required `entry` path",
                self.id, self.engine
            ))
        })
    }

    /// Returns `true` when `internal_class_name` matches the declared targets
    /// (or when the target list is empty).
    pub fn matches_target(&self, internal_class_name: &str) -> bool {
        self.targets.is_empty()
            || self
                .targets
                .iter()
                .any(|target| target.replace('.', "/") == internal_class_name)
    }
}

/// Read-only view of every file packaged with a patch.
pub struct StageAssets<'a> {
    assets: &'a [MochaAsset],
}

impl<'a> StageAssets<'a> {
    /// Looks up a package-relative asset by path (normalizing `\` to `/`).
    pub fn find(&self, path: &str) -> Option<&'a [u8]> {
        let normalized = path.replace('\\', "/");
        self.assets.iter().find_map(|asset| {
            // SAFETY: Each `MochaAsset` slice is provided by the host for the duration of `create`.
            let candidate = unsafe { asset.path.as_str() }.ok()?;
            // SAFETY: `asset.bytes` is valid for `'a`, the lifetime of the `create` callback.
            (candidate.replace('\\', "/") == normalized).then(|| unsafe { asset.bytes.as_bytes() })
        })
    }

    /// Looks up a required package-relative asset, returning a contextual error if missing.
    pub fn require(&self, path: &str) -> Result<&'a [u8], PluginError> {
        self.find(path)
            .ok_or_else(|| PluginError::new(format!("patch asset `{path}` was not found")))
    }
}

/// Host services available while preparing an [`Engine`].
pub struct EngineContext<'a> {
    host: HostClient<'a>,
    scope_id: u64,
    loader_id: u64,
}

impl<'a> EngineContext<'a> {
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

/// Class transform input passed to [`Engine::transform`].
pub struct TransformRequest<'a> {
    raw: &'a MochaTransformRequest,
}

impl<'a> TransformRequest<'a> {
    /// Internal JVM class name (e.g. `com/example/Service`).
    pub fn class_name(&self) -> Result<&'a str, PluginError> {
        // SAFETY: `raw.class_name` is provided by the host for the duration of `transform`.
        unsafe { self.raw.class_name.as_str() }.map_err(|error| {
            PluginError::new(format!("transform class name is not valid UTF-8: {error}"))
        })
    }

    pub fn loader_id(&self) -> u64 {
        self.raw.loader_id
    }

    /// Current classfile bytes entering this stage.
    pub fn bytes(&self) -> &'a [u8] {
        // SAFETY: `raw.bytes` is provided by the host for the duration of `transform`.
        unsafe { self.raw.bytes.as_bytes() }
    }

    /// Borrows a [`NativeContext`] when the host supplied a valid `JNIEnv`.
    pub fn native_context(&self) -> Option<NativeContext> {
        // SAFETY: `raw.jni_env` is either null or the active thread's `JNIEnv` for this call.
        unsafe { NativeContext::from_raw(self.raw.jni_env.cast()) }
    }
}

/// Safe trait for implementing a Mocha bytecode transformation engine.
///
/// Register an implementation during plugin init via
/// [`PluginContext::register_engine`](crate::PluginContext::register_engine),
/// or build a raw [`MochaEngineProvider`] with [`engine_provider`].
pub trait Engine: Sized + 'static {
    /// Engine identifier matching `mocha.json` stages and `#[mocha_plugin(engines = [...])]`.
    const ID: &'static str;
    /// Semantic version reported to the host.
    const VERSION: &'static str;

    /// Prepares an engine instance for one stage of a patch package.
    fn prepare(
        context: &EngineContext<'_>,
        stage: &StageInfo,
        assets: &StageAssets<'_>,
    ) -> Result<Self, PluginError>;

    /// Returns the list of target class names (or `["*"]` for all classes).
    fn targets(&self) -> Vec<String>;

    /// Transforms a classfile, returning `Ok(Some(bytes))` when modified or
    /// `Ok(None)` when the class should pass through unchanged.
    fn transform(&mut self, request: &TransformRequest<'_>)
    -> Result<Option<Vec<u8>>, PluginError>;
}

struct EngineInstance<E> {
    host: *const MochaHostApi,
    inner: E,
    last_error: String,
}

impl<E> EngineInstance<E> {
    fn record_error(&mut self, error: impl Into<String>) {
        self.last_error = error.into();
        // SAFETY: `self.host` is the stable host API pointer passed to `create`.
        if let Some(host) = unsafe { self.host.as_ref() } {
            HostClient::from_host(host).log_error(&self.last_error);
        }
    }
}

/// Builds a [`MochaEngineProvider`] backed by safe ABI trampolines for `E`.
pub fn engine_provider<E: Engine>() -> MochaEngineProvider {
    MochaEngineProvider {
        abi_version: ABI_VERSION,
        id: MochaSlice::from_static(E::ID.as_bytes()),
        version: MochaSlice::from_static(E::VERSION.as_bytes()),
        create: Some(engine_create::<E>),
        targets: Some(engine_targets::<E>),
        transform: Some(engine_transform::<E>),
        destroy: Some(engine_destroy::<E>),
        last_error: Some(engine_last_error::<E>),
    }
}

unsafe extern "C" fn engine_create<E: Engine>(
    host: *const MochaHostApi,
    context: *const MochaModuleContext,
    stage_json: MochaSlice,
    assets: *const MochaAsset,
    asset_count: usize,
) -> *mut c_void {
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: Host supplies a valid `MochaHostApi` pointer for the lifetime of the plugin host.
        let Some(host_ref) = (unsafe { host.as_ref() }) else {
            return std::ptr::null_mut();
        };
        let host_client = HostClient::from_host(host_ref);
        // SAFETY: `stage_json` is a valid slice for the duration of `create`.
        let stage: StageInfo = match serde_json::from_slice(unsafe { stage_json.as_bytes() }) {
            Ok(stage) => stage,
            Err(error) => {
                host_client.log_error(&format!(
                    "engine `{}` failed to parse stage JSON: {error}",
                    E::ID
                ));
                return std::ptr::null_mut();
            }
        };
        let assets_slice = if assets.is_null() || asset_count == 0 {
            &[]
        } else {
            // SAFETY: Host guarantees `assets` points to `asset_count` valid `MochaAsset`s.
            unsafe { slice::from_raw_parts(assets, asset_count) }
        };
        // SAFETY: `context` is either null or a valid `MochaModuleContext` for this call.
        let (scope_id, loader_id) = unsafe { context.as_ref() }
            .map(|ctx| (ctx.scope_id, ctx.loader_id))
            .unwrap_or((0, 0));
        let engine_ctx = EngineContext {
            host: host_client,
            scope_id,
            loader_id,
        };
        let stage_assets = StageAssets {
            assets: assets_slice,
        };
        match E::prepare(&engine_ctx, &stage, &stage_assets) {
            Ok(inner) => Box::into_raw(Box::new(EngineInstance {
                host,
                inner,
                last_error: String::new(),
            }))
            .cast(),
            Err(error) => {
                host_client.log_error(&format!(
                    "engine `{}` failed to prepare stage `{}`: {error}",
                    E::ID,
                    stage.id
                ));
                std::ptr::null_mut()
            }
        }
    }));

    match result {
        Ok(instance) => instance,
        Err(payload) => {
            // SAFETY: `host` is either null or the host API pointer passed to `create`.
            if let Some(host_ref) = unsafe { host.as_ref() } {
                HostClient::from_host(host_ref).log_error(&format!(
                    "engine `{}` panicked during prepare: {}",
                    E::ID,
                    panic_message(payload)
                ));
            }
            std::ptr::null_mut()
        }
    }
}

unsafe extern "C" fn engine_targets<E: Engine>(
    instance: *mut c_void,
    output: *mut MochaBuffer,
) -> i32 {
    if instance.is_null() || output.is_null() {
        return STATUS_ERROR;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `instance` was created by `engine_create::<E>` and is not yet destroyed.
        let state = unsafe { &mut *(instance as *mut EngineInstance<E>) };
        let targets = state.inner.targets();
        match serde_json::to_vec(&targets) {
            Ok(bytes) => {
                // SAFETY: `output` is a valid aligned out-pointer provided by the host.
                unsafe { *output = buffer_from_vec(bytes) };
                STATUS_OK
            }
            Err(error) => {
                state.record_error(format!(
                    "engine `{}` failed to serialize targets: {error}",
                    E::ID
                ));
                STATUS_ERROR
            }
        }
    }));

    match result {
        Ok(status) => status,
        Err(payload) => {
            // SAFETY: `instance` was checked non-null and belongs to `EngineInstance<E>`.
            let state = unsafe { &mut *(instance as *mut EngineInstance<E>) };
            state.record_error(format!(
                "engine `{}` panicked while reporting targets: {}",
                E::ID,
                panic_message(payload)
            ));
            STATUS_ERROR
        }
    }
}

unsafe extern "C" fn engine_transform<E: Engine>(
    instance: *mut c_void,
    request: *const MochaTransformRequest,
    output: *mut MochaBuffer,
) -> i32 {
    if instance.is_null() || request.is_null() || output.is_null() {
        return STATUS_ERROR;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: Host serializes transform calls per engine instance; `instance` is valid.
        let state = unsafe { &mut *(instance as *mut EngineInstance<E>) };
        // SAFETY: `request` is a valid non-null pointer for the duration of `transform`.
        let request = TransformRequest {
            raw: unsafe { &*request },
        };
        match state.inner.transform(&request) {
            Ok(Some(bytes)) => {
                // SAFETY: `output` is a valid aligned out-pointer provided by the host.
                unsafe { *output = buffer_from_vec(bytes) };
                STATUS_OK
            }
            Ok(None) => {
                // SAFETY: `output` is a valid aligned out-pointer provided by the host.
                unsafe { *output = MochaBuffer::empty() };
                STATUS_OK
            }
            Err(error) => {
                state.record_error(error.to_string());
                STATUS_ERROR
            }
        }
    }));

    match result {
        Ok(status) => status,
        Err(payload) => {
            // SAFETY: `instance` was checked non-null and belongs to `EngineInstance<E>`.
            let state = unsafe { &mut *(instance as *mut EngineInstance<E>) };
            state.record_error(format!(
                "engine `{}` panicked during transform: {}",
                E::ID,
                panic_message(payload)
            ));
            STATUS_ERROR
        }
    }
}

unsafe extern "C" fn engine_destroy<E: Engine>(instance: *mut c_void) {
    if instance.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `instance` was allocated by `Box::into_raw` in `engine_create::<E>`
        // and is destroyed at most once.
        unsafe {
            drop(Box::from_raw(instance as *mut EngineInstance<E>));
        }
    }));
}

unsafe extern "C" fn engine_last_error<E: Engine>(instance: *mut c_void, output: *mut MochaBuffer) {
    if instance.is_null() || output.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `instance` was created by `engine_create::<E>` and is not yet destroyed.
        let state = unsafe { &*(instance as *const EngineInstance<E>) };
        // SAFETY: `output` is a valid aligned out-pointer provided by the host.
        unsafe { *output = buffer_from_string(state.last_error.clone()) };
    }));
}
