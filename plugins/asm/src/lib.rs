mod engine;
mod java;
mod spec;

use mocha_plugin_abi::versions::v1::{MochaHostApi, MochaSlice, STATUS_ERROR, STATUS_OK};

const DESCRIPTOR: &[u8] = br#"{
  "id": "mocha.asm",
  "abi": 1,
  "provides": {
    "engines": ["asm"]
  }
}"#;

/// # Safety
///
/// Called by the Mocha plugin loader per the v1 plugin ABI.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mocha_plugin_descriptor_v1() -> MochaSlice {
    MochaSlice::from_static(DESCRIPTOR)
}

/// # Safety
///
/// `host` must be either null or a valid [`MochaHostApi`] pointer supplied by
/// the Mocha plugin host for the lifetime of the loaded plugin.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mocha_plugin_init_v1(host: *const MochaHostApi) -> i32 {
    let Some(host) = (unsafe { host.as_ref() }) else {
        return STATUS_ERROR;
    };
    let Some(register_engine) = host.register_engine else {
        return STATUS_ERROR;
    };
    if unsafe { register_engine(host.host_data, &engine::provider()) } != STATUS_OK {
        return STATUS_ERROR;
    }
    STATUS_OK
}

/// # Safety
///
/// Called by the Mocha plugin host during shutdown per the v1 plugin ABI.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mocha_plugin_shutdown_v1() {}
