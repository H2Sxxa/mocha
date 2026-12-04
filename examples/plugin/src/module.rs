use std::ffi::c_void;

use mocha_plugin_abi::versions::v1::{
    ABI_VERSION, MochaBuffer, MochaHostApi, MochaModuleContext, MochaModuleProvider, MochaSlice,
    MochaValue, MochaValueData, SCOPE_GLOBAL, STATUS_ERROR, STATUS_OK, VALUE_JSON,
    buffer_from_string,
};

const ECHO_RESPONSE: &[u8] =
    br#"{"plugin":"mocha.example","module":"loader/item","function":"echo"}"#;

pub(super) fn provider() -> MochaModuleProvider {
    MochaModuleProvider {
        abi_version: ABI_VERSION,
        id: MochaSlice::from_static(b"loader/item"),
        version: MochaSlice::from_static(b"0.1.0"),
        scope: SCOPE_GLOBAL,
        create: Some(create),
        destroy: Some(destroy),
        call: Some(call),
        last_error: Some(last_error),
        release_value: Some(release_value),
    }
}

struct ModuleState {
    host: *const MochaHostApi,
    last_error: String,
}

unsafe extern "C" fn create(context: *const MochaModuleContext) -> *mut c_void {
    let host = unsafe { context.as_ref() }
        .map(|context| context.host)
        .unwrap_or(std::ptr::null());
    Box::into_raw(Box::new(ModuleState {
        host,
        last_error: String::new(),
    }))
    .cast()
}

unsafe extern "C" fn destroy(instance: *mut c_void) {
    if !instance.is_null() {
        unsafe {
            drop(Box::from_raw(instance as *mut ModuleState));
        }
    }
}

unsafe extern "C" fn call(
    instance: *mut c_void,
    function: MochaSlice,
    args: *const MochaValue,
    arg_count: usize,
    output: *mut MochaValue,
) -> i32 {
    if instance.is_null() || output.is_null() {
        return STATUS_ERROR;
    }
    let state = unsafe { &mut *(instance as *mut ModuleState) };
    let function = unsafe { function.as_str() }.unwrap_or("");
    match function {
        "echo" => {
            unsafe {
                *output = owned_json(ECHO_RESPONSE);
            }
            STATUS_OK
        }
        "class" => match class(state, args, arg_count) {
            Ok(json) => {
                unsafe {
                    *output = owned_json(&json);
                }
                STATUS_OK
            }
            Err(error) => {
                state.last_error = error;
                STATUS_ERROR
            }
        },
        _ => {
            state.last_error = format!("loader/item does not provide `{function}`");
            STATUS_ERROR
        }
    }
}

fn class(
    state: &ModuleState,
    args: *const MochaValue,
    arg_count: usize,
) -> Result<Vec<u8>, String> {
    if arg_count == 0 || args.is_null() {
        return Err("loader/item.class requires a class name".to_string());
    }
    let args = unsafe { std::slice::from_raw_parts(args, arg_count) };
    let name = unsafe { args[0].as_bytes() }
        .ok_or_else(|| "loader/item.class expects a bytes argument".to_string())?;
    let name =
        std::str::from_utf8(name).map_err(|error| format!("class name is not UTF-8: {error}"))?;
    let request = serde_json::json!({
        "query": "class",
        "arguments": { "class": name },
    })
    .to_string();
    call_query(state.host, request.as_bytes())
}

fn call_query(host: *const MochaHostApi, request: &[u8]) -> Result<Vec<u8>, String> {
    let host = unsafe { host.as_ref() }.ok_or_else(|| "host API is unavailable".to_string())?;
    let resolve = host
        .resolve_module
        .ok_or_else(|| "host does not support module resolution".to_string())?;
    let call = host
        .call_module
        .ok_or_else(|| "host does not support module calls".to_string())?;
    let release = host
        .release_value
        .ok_or_else(|| "host does not support value release".to_string())?;

    let mut handle = 0u64;
    if unsafe {
        resolve(
            host.host_data,
            MochaSlice::from_static(b"mocha/query"),
            SCOPE_GLOBAL,
            &mut handle,
        )
    } != STATUS_OK
    {
        return Err("mocha/query module is not registered".to_string());
    }

    let arguments = [MochaValue::json(request)];
    let mut value = MochaValue::null();
    let status = unsafe {
        call(
            host.host_data,
            handle,
            MochaSlice::from_static(b"class"),
            arguments.as_ptr(),
            arguments.len(),
            &mut value,
        )
    };
    let bytes = unsafe { value.as_bytes() }
        .map(<[u8]>::to_vec)
        .unwrap_or_default();
    unsafe { release(host.host_data, &mut value) };
    if status != STATUS_OK {
        return Err("mocha/query class lookup failed".to_string());
    }
    Ok(bytes)
}

unsafe extern "C" fn last_error(instance: *mut c_void, output: *mut MochaBuffer) {
    if instance.is_null() || output.is_null() {
        return;
    }
    let state = unsafe { &*(instance as *const ModuleState) };
    unsafe {
        *output = buffer_from_string(state.last_error.clone());
    }
}

unsafe extern "C" fn release_value(value: *mut MochaValue) {
    unsafe { release_owned_value(value) };
}

fn owned_json(bytes: &[u8]) -> MochaValue {
    let mut bytes = bytes.to_vec().into_boxed_slice();
    let value = MochaValue {
        kind: VALUE_JSON,
        _pad: 0,
        data: MochaValueData {
            bytes: MochaSlice {
                ptr: bytes.as_mut_ptr(),
                len: bytes.len(),
            },
        },
    };
    std::mem::forget(bytes);
    value
}

unsafe fn release_owned_value(value: *mut MochaValue) {
    if value.is_null() {
        return;
    }
    let value = unsafe { &mut *value };
    if value.kind == VALUE_JSON {
        let bytes = unsafe { value.data.bytes };
        if !bytes.ptr.is_null() {
            let slice = std::ptr::slice_from_raw_parts_mut(bytes.ptr.cast_mut(), bytes.len);
            unsafe {
                drop(Box::from_raw(slice));
            }
        }
    }
    *value = MochaValue::null();
}
