use std::ffi::c_void;

use mocha_plugin_abi::{
    ABI_VERSION, MochaModuleContext, MochaModuleProvider, MochaValue, VALUE_BYTES, VALUE_JSON,
};
use serde::Deserialize;
use serde_json::json;

use super::abi;

/// Built-in global module (`mocha/runtime`) exposing Mocha agent state,
/// OS process launch environment (`pid`, `executable`, `cwd`, `cmdline`),
/// JVM properties, and environment variables.
pub fn provider() -> MochaModuleProvider {
    abi::json_module_provider(
        b"mocha/runtime",
        env!("CARGO_PKG_VERSION").as_bytes(),
        create,
    )
}

unsafe extern "C" fn create(_context: *const MochaModuleContext) -> *mut c_void {
    abi::create_state(dispatch)
}

fn dispatch(function: &str, args: *const MochaValue, arg_count: usize) -> Result<String, String> {
    match function {
        "info" => Ok(json!({
            "agent": agent_json(),
            "process": process_json(),
            "jvm": jvm_json(),
        })
        .to_string()),
        "agent" => Ok(agent_json().to_string()),
        "process" => Ok(process_json().to_string()),
        "jvm" => Ok(jvm_json().to_string()),
        "property" => {
            let key = extract_key(args, arg_count, "property")?;
            let value = jvm_property(&key);
            Ok(json!({ "key": key, "value": value }).to_string())
        }
        "env" => {
            let key = extract_key(args, arg_count, "env")?;
            let value = std::env::var(&key).ok();
            Ok(json!({ "key": key, "value": value }).to_string())
        }
        other => Err(format!("unknown mocha/runtime function `{other}`")),
    }
}

fn agent_json() -> serde_json::Value {
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "abi_version": ABI_VERSION,
        "mode": crate::jvm::state::agent_mode(),
        "persistent": crate::jvm::state::is_startup_mode(),
        "endpoint": crate::jvm::state::startup_state().and_then(|state| state.endpoint.as_deref()),
        "status": jvm_property("mocha.agent.status"),
        "patch_id": jvm_property("mocha.agent.patch_id"),
        "patch_hash": jvm_property("mocha.agent.patch_hash"),
    })
}

fn process_json() -> serde_json::Value {
    let executable = std::env::current_exe()
        .ok()
        .map(|path| path.to_string_lossy().into_owned());
    let cwd = std::env::current_dir()
        .ok()
        .map(|path| path.to_string_lossy().into_owned());
    let cmdline = std::env::args_os()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>();

    json!({
        "pid": std::process::id(),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "executable": executable,
        "cwd": cwd,
        "cmdline": cmdline,
    })
}

fn jvm_json() -> serde_json::Value {
    json!({
        "version": jvm_property("java.version"),
        "specification_version": jvm_property("java.specification.version"),
        "vm_name": jvm_property("java.vm.name"),
        "vm_vendor": jvm_property("java.vm.vendor"),
        "vm_version": jvm_property("java.vm.version"),
        "home": jvm_property("java.home"),
        "user_dir": jvm_property("user.dir"),
        "command": jvm_property("sun.java.command"),
        "class_path": jvm_property("java.class.path"),
    })
}

fn jvm_property(key: &str) -> Option<String> {
    let jvmti = crate::jvm::state::primary_jvmti()?;
    // SAFETY: `jvmti` is the live primary `JvmtiEnv` recorded during agent setup.
    unsafe { crate::jvm::jvmti::get_system_property(jvmti, key) }
        .ok()
        .flatten()
}

#[derive(Deserialize)]
struct KeyObject {
    key: String,
}

fn extract_key(
    args: *const MochaValue,
    arg_count: usize,
    function: &str,
) -> Result<String, String> {
    if arg_count == 0 || args.is_null() {
        return Err(format!("mocha/runtime.{function} requires a key argument"));
    }
    // SAFETY: `arg_count > 0` and `args` is non-null per caller contract.
    let first = unsafe { &*args };
    if first.kind != VALUE_BYTES && first.kind != VALUE_JSON {
        return Err(format!(
            "mocha/runtime.{function} expects a bytes or JSON key argument"
        ));
    }
    // SAFETY: `first.kind` is `VALUE_BYTES` or `VALUE_JSON`.
    let bytes = unsafe { first.data.bytes.as_bytes() };
    let text = std::str::from_utf8(bytes)
        .map_err(|error| format!("mocha/runtime.{function} key is not UTF-8: {error}"))?;

    let key = if first.kind == VALUE_JSON {
        if let Ok(object) = serde_json::from_str::<KeyObject>(text) {
            object.key
        } else if let Ok(raw) = serde_json::from_str::<String>(text) {
            raw
        } else {
            return Err(format!(
                "mocha/runtime.{function} expects JSON string or `{{\"key\": \"...\"}}`"
            ));
        }
    } else {
        text.to_string()
    };

    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err(format!("mocha/runtime.{function} key must not be empty"));
    }
    Ok(trimmed.to_string())
}
