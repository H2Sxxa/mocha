use std::ffi::c_void;

use mocha_plugin_abi::versions::v1::{
    ABI_VERSION, MochaAsset, MochaBuffer, MochaEngineProvider, MochaHostApi, MochaModuleContext,
    MochaSlice, MochaTransformRequest, MochaValue, SCOPE_GLOBAL, STATUS_ERROR, STATUS_OK,
    buffer_from_string, buffer_from_vec,
};

pub(super) fn provider() -> MochaEngineProvider {
    MochaEngineProvider {
        abi_version: ABI_VERSION,
        id: MochaSlice::from_static(b"example"),
        version: MochaSlice::from_static(b"0.1.0"),
        create: Some(create),
        targets: Some(targets),
        transform: Some(transform),
        destroy: Some(destroy),
        last_error: Some(last_error),
    }
}

struct EngineState {
    host: *const MochaHostApi,
    last_error: String,
}

unsafe extern "C" fn create(
    host: *const MochaHostApi,
    _context: *const MochaModuleContext,
    _stage_json: MochaSlice,
    _assets: *const MochaAsset,
    _asset_count: usize,
) -> *mut c_void {
    let Some(host) = (unsafe { host.as_ref() }) else {
        return std::ptr::null_mut();
    };
    verify_module(host);
    Box::into_raw(Box::new(EngineState {
        host,
        last_error: String::new(),
    }))
    .cast()
}

unsafe extern "C" fn targets(instance: *mut c_void, output: *mut MochaBuffer) -> i32 {
    if instance.is_null() || output.is_null() {
        return STATUS_ERROR;
    }
    unsafe {
        *output = buffer_from_string("[]".to_string());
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
    match super::classfile::patch_service(input) {
        Ok(bytes) => {
            query_class(state.host);
            unsafe {
                *output = buffer_from_vec(bytes);
            }
            STATUS_OK
        }
        Err(error) => {
            state.last_error = error;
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

fn query_class(host: *const MochaHostApi) {
    let Some(host) = (unsafe { host.as_ref() }) else {
        return;
    };
    let (Some(resolve), Some(call), Some(release)) =
        (host.resolve_module, host.call_module, host.release_value)
    else {
        plugin_log(host, 2, b"host does not expose module calls");
        return;
    };
    let mut handle = 0;
    let status = unsafe {
        resolve(
            host.host_data,
            MochaSlice::from_static(b"loader/item"),
            SCOPE_GLOBAL,
            &mut handle,
        )
    };
    if status != STATUS_OK {
        plugin_log(host, 2, b"loader/item module is unavailable");
        return;
    }
    let arguments = [MochaValue::bytes(b"com.example.Service")];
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
    if status == STATUS_OK {
        if let Some(bytes) = unsafe { value.as_bytes() } {
            unsafe { plugin_log_bytes(host, 1, bytes) };
        }
    } else {
        plugin_log(host, 2, b"loader/item class query failed");
    }
    unsafe { release(host.host_data, &mut value) };
}

fn verify_module(host: &MochaHostApi) {
    let Some(resolve) = host.resolve_module else {
        plugin_log(host, 2, b"host does not expose resolve_module");
        return;
    };
    let Some(call) = host.call_module else {
        plugin_log(host, 2, b"host does not expose call_module");
        return;
    };

    let mut handle = 0;
    let status = unsafe {
        resolve(
            host.host_data,
            MochaSlice::from_static(b"loader/item"),
            SCOPE_GLOBAL,
            &mut handle,
        )
    };
    if status != STATUS_OK {
        plugin_log(host, 2, b"loader/item module is unavailable");
        return;
    }

    let mut value = MochaValue::null();
    let status = unsafe {
        call(
            host.host_data,
            handle,
            MochaSlice::from_static(b"echo"),
            std::ptr::null(),
            0,
            &mut value,
        )
    };
    if status != STATUS_OK {
        plugin_log(host, 2, b"loader/item echo call failed");
        return;
    }
    if let Some(release) = host.release_value {
        unsafe { release(host.host_data, &mut value) };
    }
    plugin_log(host, 1, b"loader/item echo succeeded");
}

fn plugin_log(host: &MochaHostApi, level: u32, message: &'static [u8]) {
    if let Some(log) = host.log {
        unsafe { log(host.host_data, level, MochaSlice::from_static(message)) };
    }
}

unsafe fn plugin_log_bytes(host: &MochaHostApi, level: u32, message: &[u8]) {
    if let Some(log) = host.log {
        let message = MochaSlice {
            ptr: message.as_ptr(),
            len: message.len(),
        };
        unsafe { log(host.host_data, level, message) };
    }
}
