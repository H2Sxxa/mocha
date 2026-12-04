use std::{ffi::c_void, slice};

use mocha_bytecode::{ClassPatcher, CodeBuilder};
use mocha_plugin_abi::versions::v1::{
    ABI_VERSION, MochaAsset, MochaBuffer, MochaEngineProvider, MochaHostApi, MochaModuleContext,
    MochaSlice, MochaTransformRequest, STATUS_ERROR, STATUS_OK, buffer_from_string,
    buffer_from_vec,
};
use serde::Deserialize;
use serde_json::Value;

pub(super) fn provider() -> MochaEngineProvider {
    MochaEngineProvider {
        abi_version: ABI_VERSION,
        id: MochaSlice::from_static(b"template"),
        version: MochaSlice::from_static(env!("CARGO_PKG_VERSION").as_bytes()),
        create: Some(create),
        targets: Some(targets),
        transform: Some(transform),
        destroy: Some(destroy),
        last_error: Some(last_error),
    }
}

#[derive(Debug, Deserialize)]
struct EngineConfig {
    method: String,
    descriptor: String,
    message: String,
}

struct EngineState {
    host: *const MochaHostApi,
    config: EngineConfig,
    targets: Vec<String>,
    last_error: String,
}

unsafe extern "C" fn create(
    host: *const MochaHostApi,
    _context: *const MochaModuleContext,
    stage_json: MochaSlice,
    assets: *const MochaAsset,
    asset_count: usize,
) -> *mut c_void {
    let Some(host) = (unsafe { host.as_ref() }) else {
        return std::ptr::null_mut();
    };
    let stage: Value = match serde_json::from_slice(unsafe { stage_json.as_bytes() }) {
        Ok(stage) => stage,
        Err(_) => return std::ptr::null_mut(),
    };
    let Some(entry) = stage.get("entry").and_then(Value::as_str) else {
        return std::ptr::null_mut();
    };
    let Some(entry_bytes) = (unsafe { find_asset(assets, asset_count, entry) }) else {
        return std::ptr::null_mut();
    };
    let Ok(config) = serde_json::from_slice::<EngineConfig>(entry_bytes) else {
        return std::ptr::null_mut();
    };
    let targets = stage
        .get("targets")
        .and_then(Value::as_array)
        .map(|targets| {
            targets
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    Box::into_raw(Box::new(EngineState {
        host,
        config,
        targets,
        last_error: String::new(),
    }))
    .cast()
}

unsafe extern "C" fn targets(instance: *mut c_void, output: *mut MochaBuffer) -> i32 {
    if instance.is_null() || output.is_null() {
        return STATUS_ERROR;
    }
    let state = unsafe { &*(instance as *const EngineState) };
    let bytes = serde_json::to_vec(&state.targets).unwrap_or_else(|_| b"[]".to_vec());
    unsafe {
        *output = buffer_from_vec(bytes);
    }
    STATUS_OK
}

unsafe extern "C" fn transform(
    instance: *mut c_void,
    request: *const MochaTransformRequest,
    output: *mut MochaBuffer,
) -> i32 {
    if instance.is_null() || request.is_null() || output.is_null() {
        return STATUS_ERROR;
    }

    let state = unsafe { &mut *(instance as *mut EngineState) };
    let request = unsafe { &*request };
    let input = unsafe { request.bytes.as_bytes() };
    let mut patcher = match ClassPatcher::parse(input) {
        Ok(patcher) => patcher,
        Err(error) => return fail(state, format!("failed to parse class bytes: {error}")),
    };
    let class_name = match patcher.class_name() {
        Ok(class_name) => class_name,
        Err(error) => return fail(state, format!("failed to read class name: {error}")),
    };
    if !matches_target(&state.targets, &class_name) {
        unsafe {
            *output = buffer_from_vec(input.to_vec());
        }
        return STATUS_OK;
    }

    let mut code = CodeBuilder::new();
    code.get_static("java/lang/System", "out", "Ljava/io/PrintStream;")
        .string(state.config.message.clone())
        .invoke_virtual("java/io/PrintStream", "println", "(Ljava/lang/String;)V");
    let inserted = match patcher.insert_head(
        &state.config.method,
        &state.config.descriptor,
        &code.to_insns(),
    ) {
        Ok(inserted) => inserted,
        Err(error) => return fail(state, format!("failed to insert instruction: {error}")),
    };
    if inserted == 0 {
        return fail(
            state,
            format!(
                "no insertion site matched {}{}",
                state.config.method, state.config.descriptor
            ),
        );
    }
    let bytes = match patcher.finish() {
        Ok(bytes) => bytes,
        Err(error) => return fail(state, format!("failed to serialize class: {error}")),
    };
    unsafe {
        *output = buffer_from_vec(bytes);
    }
    STATUS_OK
}

unsafe extern "C" fn destroy(instance: *mut c_void) {
    if !instance.is_null() {
        unsafe {
            drop(Box::from_raw(instance as *mut EngineState));
        }
    }
}

unsafe extern "C" fn last_error(instance: *mut c_void, output: *mut MochaBuffer) {
    if instance.is_null() || output.is_null() {
        return;
    }
    let state = unsafe { &*(instance as *const EngineState) };
    unsafe {
        *output = buffer_from_string(state.last_error.clone());
    }
}

fn fail(state: &mut EngineState, error: impl Into<String>) -> i32 {
    state.last_error = error.into();
    if let Some(host) = unsafe { state.host.as_ref() }
        && let Some(log) = host.log
    {
        unsafe {
            log(
                host.host_data,
                3,
                MochaSlice {
                    ptr: state.last_error.as_ptr(),
                    len: state.last_error.len(),
                },
            );
        }
    }
    STATUS_ERROR
}

fn matches_target(targets: &[String], class_name: &str) -> bool {
    targets.is_empty()
        || targets
            .iter()
            .any(|target| target.replace('.', "/") == class_name)
}

unsafe fn find_asset<'a>(
    assets: *const MochaAsset,
    asset_count: usize,
    path: &str,
) -> Option<&'a [u8]> {
    if assets.is_null() || asset_count == 0 {
        return None;
    }
    let assets = unsafe { slice::from_raw_parts(assets, asset_count) };
    assets
        .iter()
        .find(|asset| unsafe { asset.path.as_str() }.ok() == Some(path))
        .map(|asset| unsafe { asset.bytes.as_bytes() })
}
