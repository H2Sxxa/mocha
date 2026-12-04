use std::{
    collections::HashSet,
    ffi::c_void,
    path::{Path, PathBuf},
};

use jni::JNIEnv;
use mocha_plugin_abi::versions::v1::{
    ABI_VERSION, MochaAsset, MochaBuffer, MochaEngineProvider, MochaHostApi, MochaModuleContext,
    MochaSlice, MochaTransformRequest, STATUS_ERROR, STATUS_OK, buffer_from_string,
    buffer_from_vec,
};
use serde::Deserialize;

use crate::{java::Transformer, spec::TransformSpec};

pub(super) fn provider() -> MochaEngineProvider {
    MochaEngineProvider {
        abi_version: ABI_VERSION,
        id: MochaSlice::from_static(b"asm"),
        version: MochaSlice::from_static(b"0.1.0"),
        create: Some(create),
        targets: Some(targets),
        transform: Some(transform),
        destroy: Some(destroy),
        last_error: Some(last_error),
    }
}

#[derive(Debug, Deserialize)]
struct Stage {
    #[serde(default)]
    entry: Option<PathBuf>,
}

struct EngineState {
    transformer: Transformer,
    targets: Vec<String>,
    last_error: String,
}

unsafe extern "C" fn create(
    host: *const MochaHostApi,
    context: *const MochaModuleContext,
    stage_json: MochaSlice,
    assets: *const MochaAsset,
    asset_count: usize,
) -> *mut c_void {
    let Some(context) = (unsafe { context.as_ref() }) else {
        return std::ptr::null_mut();
    };
    let host = unsafe { host.as_ref() };
    let host_data = host.map_or(std::ptr::null_mut(), |host| host.host_data);
    let result = (|| -> Result<EngineState, String> {
        let stage: Stage = serde_json::from_slice(unsafe { stage_json.as_bytes() })
            .map_err(|error| format!("failed to parse asm stage: {error}"))?;
        let entry = stage.entry.ok_or_else(|| {
            "asm stage requires an `entry` pointing at a transform spec".to_string()
        })?;
        let bytes = asset(assets, asset_count, &entry).ok_or_else(|| {
            format!(
                "asm entry `{}` is missing from the patch package",
                entry.display()
            )
        })?;
        let spec = TransformSpec::parse(bytes, &entry.display().to_string())?;
        let targets = spec
            .class_names()
            .map(normalize_class_name)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let protocol = spec.encode_protocol()?;
        let transformer = Transformer::load(context.java_vm, &protocol)?;
        if let Some(log) = host.and_then(|host| host.log) {
            unsafe {
                log(
                    host_data,
                    1,
                    MochaSlice::from_static(b"asm plugin is ready"),
                );
            }
        }
        Ok(EngineState {
            transformer,
            targets,
            last_error: String::new(),
        })
    })();
    match result {
        Ok(state) => Box::into_raw(Box::new(state)).cast(),
        Err(error) => {
            if let Some(log) = host.and_then(|host| host.log) {
                let message = error.into_bytes().into_boxed_slice();
                unsafe {
                    log(
                        host_data,
                        3,
                        MochaSlice {
                            ptr: message.as_ptr(),
                            len: message.len(),
                        },
                    );
                }
            }
            std::ptr::null_mut()
        }
    }
}

unsafe extern "C" fn targets(instance: *mut c_void, output: *mut MochaBuffer) -> i32 {
    if instance.is_null() || output.is_null() {
        return STATUS_ERROR;
    }
    let state = unsafe { &*(instance as *const EngineState) };
    match serde_json::to_string(&state.targets) {
        Ok(json) => {
            unsafe {
                *output = buffer_from_string(json);
            }
            STATUS_OK
        }
        Err(error) => {
            unsafe { set_error(instance, format!("failed to encode asm targets: {error}")) };
            STATUS_ERROR
        }
    }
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
    let mut env = match unsafe { JNIEnv::from_raw(request.jni_env.cast()) } {
        Ok(env) => env,
        Err(error) => {
            state.last_error = format!("failed to wrap JNI environment: {error}");
            return STATUS_ERROR;
        }
    };
    match state
        .transformer
        .transform(&mut env, unsafe { request.bytes.as_bytes() })
    {
        Ok(bytes) => {
            unsafe {
                *output = buffer_from_vec(bytes);
            }
            STATUS_OK
        }
        Err(error) => {
            state.last_error = format!(
                "asm transform failed for `{}` (loader {}): {error}",
                String::from_utf8_lossy(unsafe { request.class_name.as_bytes() }),
                request.loader_id
            );
            STATUS_ERROR
        }
    }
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

unsafe fn set_error(instance: *mut c_void, message: String) {
    let state = unsafe { &mut *(instance as *mut EngineState) };
    state.last_error = message;
}

fn asset<'a>(assets: *const MochaAsset, count: usize, entry: &Path) -> Option<&'a [u8]> {
    if assets.is_null() || count == 0 {
        return None;
    }
    let entry = normalize_path(entry);
    let assets = unsafe { std::slice::from_raw_parts(assets, count) };
    assets.iter().find_map(|asset| {
        let path = unsafe { asset.path.as_str() }.ok()?;
        (normalize_path(Path::new(path)) == entry).then(|| unsafe { asset.bytes.as_bytes() })
    })
}

fn normalize_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn normalize_class_name(name: &str) -> String {
    name.trim().replace('.', "/")
}
