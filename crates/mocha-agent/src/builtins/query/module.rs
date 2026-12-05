use std::ffi::c_void;

use mocha_plugin_abi::{
    ABI_VERSION, MochaBuffer, MochaModuleContext, MochaModuleProvider, MochaSlice, MochaValue,
    MochaValueData, SCOPE_GLOBAL, STATUS_ERROR, STATUS_OK, VALUE_JSON, buffer_from_string,
};

use super::{
    request::{self, QueryEnvelope, QueryKind},
    response,
};

pub fn provider() -> MochaModuleProvider {
    MochaModuleProvider {
        abi_version: ABI_VERSION,
        id: MochaSlice::from_static(b"mocha/query"),
        version: MochaSlice::from_static(b"0.1.0"),
        scope: SCOPE_GLOBAL,
        create: Some(create),
        destroy: Some(destroy),
        call: Some(call),
        last_error: Some(last_error),
        release_value: Some(release_value),
    }
}

struct QueryState {
    last_error: String,
}

unsafe extern "C" fn create(_context: *const MochaModuleContext) -> *mut c_void {
    Box::into_raw(Box::new(QueryState {
        last_error: String::new(),
    }))
    .cast()
}

unsafe extern "C" fn destroy(instance: *mut c_void) {
    if !instance.is_null() {
        unsafe {
            drop(Box::from_raw(instance as *mut QueryState));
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
    let state = unsafe { &mut *(instance as *mut QueryState) };
    let function = unsafe { function.as_str() }.unwrap_or("");
    let result = (|| -> Result<String, String> {
        if function == "classes" {
            return response::classes();
        }
        let input = request::bytes(args, arg_count)?;
        let envelope: QueryEnvelope = serde_json::from_slice(input)
            .map_err(|error| format!("invalid mocha/query request: {error}"))?;
        match envelope.query {
            QueryKind::Class => response::class(&envelope.arguments),
            QueryKind::Method => response::method(&envelope.arguments),
            QueryKind::Field => response::field(&envelope.arguments),
            QueryKind::Classes => response::classes(),
        }
    })();

    match result {
        Ok(json) => {
            unsafe {
                *output = owned_json(json.into_bytes());
            }
            STATUS_OK
        }
        Err(error) => {
            state.last_error = error;
            STATUS_ERROR
        }
    }
}

unsafe extern "C" fn last_error(instance: *mut c_void, output: *mut MochaBuffer) {
    if instance.is_null() || output.is_null() {
        return;
    }
    let state = unsafe { &*(instance as *const QueryState) };
    unsafe {
        *output = buffer_from_string(state.last_error.clone());
    }
}

unsafe extern "C" fn release_value(value: *mut MochaValue) {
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

fn owned_json(bytes: Vec<u8>) -> MochaValue {
    let mut bytes = bytes.into_boxed_slice();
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
