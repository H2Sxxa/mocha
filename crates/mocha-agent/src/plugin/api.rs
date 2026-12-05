use std::ffi::c_void;

use mocha_plugin_abi::{
    ABI_VERSION, MochaBuffer, MochaModuleProvider, MochaSlice, MochaValue, STATUS_ERROR, STATUS_OK,
    buffer_from_string,
};

use super::{
    abi::{EngineCallbacks, EngineRegistration},
    module::{module_context, release_host_value},
    state::{PluginHostState, current_jni_env},
};

pub(super) unsafe extern "C" fn java_vm(host_data: *mut c_void) -> *mut c_void {
    if host_data.is_null() {
        return std::ptr::null_mut();
    }
    let state = unsafe { &*(host_data as *const PluginHostState) };
    state.java_vm()
}

pub(super) unsafe extern "C" fn jni_env(host_data: *mut c_void) -> *mut c_void {
    let _ = host_data;
    current_jni_env()
}

pub(super) unsafe extern "C" fn register_module(
    host_data: *mut c_void,
    provider: *const MochaModuleProvider,
) -> i32 {
    if host_data.is_null() || provider.is_null() {
        return STATUS_ERROR;
    }
    let state = unsafe { &*(host_data as *const PluginHostState) };
    let provider = unsafe { &*provider };
    let reserved = match state
        .modules
        .write()
        .map_err(|_| "module registry lock was poisoned".to_string())
        .and_then(|mut modules| modules.reserve(provider))
    {
        Ok(reserved) => reserved,
        Err(error) => {
            state.set_error(error);
            return STATUS_ERROR;
        }
    };

    let host_api = state.host_api();
    let mut context = module_context(host_api, state.java_vm());
    context.jni_env = current_jni_env();
    let instance = match provider.create {
        Some(create) => unsafe { create(&context) },
        None => std::ptr::null_mut(),
    };
    match state.modules.write() {
        Ok(mut modules) => {
            modules.complete(reserved, instance);
            STATUS_OK
        }
        Err(_) => {
            state.set_error("module registry lock was poisoned");
            STATUS_ERROR
        }
    }
}

pub(super) unsafe extern "C" fn register_engine(
    host_data: *mut c_void,
    provider: *const mocha_plugin_abi::MochaEngineProvider,
) -> i32 {
    if host_data.is_null() || provider.is_null() {
        return STATUS_ERROR;
    }
    let state = unsafe { &*(host_data as *const PluginHostState) };
    let provider = unsafe { &*provider };
    if provider.abi_version != ABI_VERSION {
        state.set_error(format!(
            "engine ABI {} is incompatible with {ABI_VERSION}",
            provider.abi_version
        ));
        return STATUS_ERROR;
    }
    let Ok(id) = (unsafe { provider.id.as_str() }) else {
        state.set_error("engine id is not UTF-8");
        return STATUS_ERROR;
    };
    let Ok(version) = (unsafe { provider.version.as_str() }) else {
        state.set_error("engine version is not UTF-8");
        return STATUS_ERROR;
    };
    let (Some(create), Some(targets), Some(transform)) =
        (provider.create, provider.targets, provider.transform)
    else {
        state.set_error(format!("engine `{id}` is missing create/targets/transform"));
        return STATUS_ERROR;
    };
    let Ok(mut engines) = state.engines.write() else {
        state.set_error("engine registry lock was poisoned");
        return STATUS_ERROR;
    };
    if engines.iter().any(|engine| engine.id == id) {
        state.set_error(format!("engine `{id}` is already registered"));
        return STATUS_ERROR;
    }
    engines.push(EngineRegistration {
        id: id.to_string(),
        version: version.to_string(),
        callbacks: EngineCallbacks {
            create,
            targets,
            transform,
            destroy: provider.destroy,
            last_error: provider.last_error,
        },
    });
    STATUS_OK
}

pub(super) unsafe extern "C" fn register_native(
    host_data: *mut c_void,
    class: MochaSlice,
    name: MochaSlice,
    descriptor: MochaSlice,
    function: *mut c_void,
) -> i32 {
    if host_data.is_null() {
        return STATUS_ERROR;
    }
    let state = unsafe { &*(host_data as *const PluginHostState) };
    let (Ok(class), Ok(name), Ok(descriptor)) = (
        unsafe { class.as_str() },
        unsafe { name.as_str() },
        unsafe { descriptor.as_str() },
    ) else {
        state.set_error("native registration strings are not UTF-8");
        return STATUS_ERROR;
    };

    match crate::engine::natives::register(class, name, descriptor, function) {
        Ok(()) => STATUS_OK,
        Err(error) => {
            state.set_error(error);
            STATUS_ERROR
        }
    }
}

pub(super) unsafe extern "C" fn resolve_module(
    host_data: *mut c_void,
    id: MochaSlice,
    scope: u32,
    handle: *mut u64,
) -> i32 {
    if host_data.is_null() || handle.is_null() {
        return STATUS_ERROR;
    }
    let state = unsafe { &*(host_data as *const PluginHostState) };
    let Ok(id) = (unsafe { id.as_str() }) else {
        state.set_error("module id is not UTF-8");
        return STATUS_ERROR;
    };
    let resolved = state
        .modules
        .read()
        .map_err(|_| "module registry lock was poisoned".to_string())
        .and_then(|modules| {
            modules
                .resolve(id, scope)
                .ok_or_else(|| format!("module `{id}` is not registered for scope {scope}"))
        });
    match resolved {
        Ok(handle_value) => {
            unsafe { *handle = handle_value };
            STATUS_OK
        }
        Err(error) => {
            state.set_error(error);
            STATUS_ERROR
        }
    }
}

pub(super) unsafe extern "C" fn call_module(
    host_data: *mut c_void,
    handle: u64,
    function: MochaSlice,
    args: *const MochaValue,
    arg_count: usize,
    output: *mut MochaValue,
) -> i32 {
    if host_data.is_null() || output.is_null() {
        return STATUS_ERROR;
    }
    let state = unsafe { &*(host_data as *const PluginHostState) };
    let function = unsafe { function.as_bytes() };
    let args = if arg_count == 0 {
        &[]
    } else if args.is_null() {
        state.set_error("module args pointer is null");
        return STATUS_ERROR;
    } else {
        unsafe { std::slice::from_raw_parts(args, arg_count) }
    };
    let entry = state
        .modules
        .read()
        .map_err(|_| "module registry lock was poisoned".to_string())
        .and_then(|modules| {
            modules
                .entry(handle)
                .ok_or_else(|| format!("unknown module handle {handle}"))
        });
    let entry = match entry {
        Ok(entry) => entry,
        Err(error) => {
            state.set_error(error);
            return STATUS_ERROR;
        }
    };

    unsafe { *output = MochaValue::null() };
    match entry.call(function, args) {
        Ok(value) => {
            unsafe { *output = value };
            STATUS_OK
        }
        Err(error) => {
            state.set_error(error);
            STATUS_ERROR
        }
    }
}

pub(super) unsafe extern "C" fn release_value(host_data: *mut c_void, value: *mut MochaValue) {
    let _ = host_data;
    unsafe { release_host_value(value) };
}

pub(super) unsafe extern "C" fn log(host_data: *mut c_void, level: u32, message: MochaSlice) {
    let _ = host_data;
    let message = String::from_utf8_lossy(unsafe { message.as_bytes() });
    eprintln!("mocha-plugin[{level}]: {message}");
}

pub(super) unsafe extern "C" fn last_error(host_data: *mut c_void, output: *mut MochaBuffer) {
    if host_data.is_null() || output.is_null() {
        return;
    }
    let state = unsafe { &*(host_data as *const PluginHostState) };
    unsafe { *output = buffer_from_string(state.take_error().unwrap_or_default()) };
}
