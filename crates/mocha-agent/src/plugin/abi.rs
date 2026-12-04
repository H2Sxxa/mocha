use std::ffi::c_void;

use mocha_plugin_abi::{
    MochaAsset, MochaBuffer, MochaHostApi, MochaModuleContext, MochaSlice, MochaTransformRequest,
};

pub(super) type EngineCreate = unsafe extern "C" fn(
    *const MochaHostApi,
    *const MochaModuleContext,
    MochaSlice,
    *const MochaAsset,
    usize,
) -> *mut c_void;
pub(super) type EngineTargets = unsafe extern "C" fn(*mut c_void, *mut MochaBuffer) -> i32;
pub(super) type EngineTransform =
    unsafe extern "C" fn(*mut c_void, *const MochaTransformRequest, *mut MochaBuffer) -> i32;
pub(super) type EngineDestroy = unsafe extern "C" fn(*mut c_void);
pub(super) type EngineLastError = unsafe extern "C" fn(*mut c_void, *mut MochaBuffer);

#[derive(Clone, Copy)]
pub(super) struct EngineCallbacks {
    pub(super) create: EngineCreate,
    pub(super) targets: EngineTargets,
    pub(super) transform: EngineTransform,
    pub(super) destroy: Option<EngineDestroy>,
    pub(super) last_error: Option<EngineLastError>,
}

#[derive(Clone)]
pub(super) struct EngineRegistration {
    pub(super) id: String,
    pub(super) version: String,
    pub(super) callbacks: EngineCallbacks,
}
