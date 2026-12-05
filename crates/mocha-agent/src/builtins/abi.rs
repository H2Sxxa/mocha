use std::ffi::c_void;

use mocha_plugin_abi::{
    ABI_VERSION, MochaBuffer, MochaModuleContext, MochaModuleProvider, MochaSlice, MochaValue,
    MochaValueData, SCOPE_GLOBAL, STATUS_ERROR, STATUS_OK, VALUE_JSON, buffer_from_string,
};

pub(super) type JsonDispatchFn = fn(&str, *const MochaValue, usize) -> Result<String, String>;

struct BuiltinModuleState {
    dispatch: JsonDispatchFn,
    last_error: String,
}

/// Builds a global `MochaModuleProvider` backed by a pure-Rust JSON dispatcher,
/// sharing all C ABI lifecycle, error buffer, and owned-JSON memory management.
pub(super) fn json_module_provider(
    id: &'static [u8],
    version: &'static [u8],
    create_fn: unsafe extern "C" fn(*const MochaModuleContext) -> *mut c_void,
) -> MochaModuleProvider {
    MochaModuleProvider {
        abi_version: ABI_VERSION,
        id: MochaSlice::from_static(id),
        version: MochaSlice::from_static(version),
        scope: SCOPE_GLOBAL,
        create: Some(create_fn),
        destroy: Some(destroy),
        call: Some(call),
        last_error: Some(last_error),
        release_value: Some(release_value),
    }
}

pub(super) fn create_state(dispatch: JsonDispatchFn) -> *mut c_void {
    Box::into_raw(Box::new(BuiltinModuleState {
        dispatch,
        last_error: String::new(),
    }))
    .cast()
}

unsafe extern "C" fn destroy(instance: *mut c_void) {
    if !instance.is_null() {
        // SAFETY: `instance` was allocated by `create_state` via `Box::into_raw`.
        unsafe {
            drop(Box::from_raw(instance as *mut BuiltinModuleState));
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
    // SAFETY: `instance` is a live `BuiltinModuleState` created by `create_state`.
    let state = unsafe { &mut *(instance as *mut BuiltinModuleState) };
    // SAFETY: `function` is a valid slice passed by the host.
    let function = unsafe { function.as_str() }.unwrap_or("");
    match (state.dispatch)(function, args, arg_count) {
        Ok(json) => {
            // SAFETY: `output` is a valid caller-owned slot.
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
    // SAFETY: `instance` is a live `BuiltinModuleState` created by `create_state`.
    let state = unsafe { &*(instance as *const BuiltinModuleState) };
    // SAFETY: `output` is a valid caller-owned slot.
    unsafe {
        *output = buffer_from_string(state.last_error.clone());
    }
}

unsafe extern "C" fn release_value(value: *mut MochaValue) {
    if value.is_null() {
        return;
    }
    // SAFETY: `value` was returned by `call` via `owned_json`.
    let value = unsafe { &mut *value };
    if value.kind == VALUE_JSON {
        // SAFETY: `VALUE_JSON` stores its payload in `data.bytes`.
        let bytes = unsafe { value.data.bytes };
        if !bytes.ptr.is_null() {
            let slice = std::ptr::slice_from_raw_parts_mut(bytes.ptr.cast_mut(), bytes.len);
            // SAFETY: `slice` was leaked from `Box<[u8]>` in `owned_json`.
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
    let _ = Box::into_raw(bytes);
    value
}
