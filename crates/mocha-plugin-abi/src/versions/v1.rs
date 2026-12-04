use std::{
    ffi::c_void,
    slice,
    str::{self, Utf8Error},
};

use serde::{Deserialize, Serialize};

pub const ABI_VERSION: u32 = 1;

pub const SCOPE_GLOBAL: u32 = 0;
pub const SCOPE_LOADER: u32 = 1;
pub const SCOPE_MOD: u32 = 2;
pub const SCOPE_CLASSLOADER: u32 = 3;

pub const VALUE_NULL: u32 = 0;
pub const VALUE_BOOL: u32 = 1;
pub const VALUE_I64: u32 = 2;
pub const VALUE_F64: u32 = 3;
pub const VALUE_BYTES: u32 = 4;
pub const VALUE_JSON: u32 = 5;
pub const VALUE_HANDLE: u32 = 6;

pub const STATUS_OK: i32 = 0;
pub const STATUS_ERROR: i32 = 1;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct MochaSlice {
    pub ptr: *const u8,
    pub len: usize,
}

impl MochaSlice {
    pub const fn empty() -> Self {
        Self {
            ptr: std::ptr::null(),
            len: 0,
        }
    }

    pub const fn from_static(bytes: &'static [u8]) -> Self {
        Self {
            ptr: bytes.as_ptr(),
            len: bytes.len(),
        }
    }

    /// # Safety
    ///
    /// If `len` is non-zero, `ptr` must point to `len` initialized bytes that
    /// remain valid for the returned slice's lifetime.
    pub unsafe fn as_bytes(&self) -> &[u8] {
        if self.ptr.is_null() || self.len == 0 {
            &[]
        } else {
            unsafe { slice::from_raw_parts(self.ptr, self.len) }
        }
    }

    /// # Safety
    ///
    /// The slice must satisfy the requirements of [`MochaSlice::as_bytes`] and
    /// contain valid UTF-8.
    pub unsafe fn as_str(&self) -> Result<&str, Utf8Error> {
        str::from_utf8(unsafe { self.as_bytes() })
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MochaBuffer {
    pub ptr: *mut u8,
    pub len: usize,
    pub capacity: usize,
    pub release: Option<unsafe extern "C" fn(MochaBuffer)>,
}

impl MochaBuffer {
    pub const fn empty() -> Self {
        Self {
            ptr: std::ptr::null_mut(),
            len: 0,
            capacity: 0,
            release: None,
        }
    }

    /// # Safety
    ///
    /// If `len` is non-zero, `ptr` must point to `len` initialized bytes that
    /// remain valid for the returned slice's lifetime.
    pub unsafe fn as_bytes(&self) -> &[u8] {
        if self.ptr.is_null() || self.len == 0 {
            &[]
        } else {
            unsafe { slice::from_raw_parts(self.ptr, self.len) }
        }
    }

    pub fn into_vec(self) -> Vec<u8> {
        let bytes = unsafe { self.as_bytes() }.to_vec();
        self.release();
        bytes
    }

    pub fn release(self) {
        if let Some(release) = self.release {
            unsafe { release(self) };
        }
    }
}

pub fn buffer_from_vec(bytes: Vec<u8>) -> MochaBuffer {
    let mut bytes = bytes.into_boxed_slice();
    let buffer = MochaBuffer {
        ptr: bytes.as_mut_ptr(),
        len: bytes.len(),
        capacity: bytes.len(),
        release: Some(release_buffer),
    };
    std::mem::forget(bytes);
    buffer
}

pub fn buffer_from_string(value: String) -> MochaBuffer {
    buffer_from_vec(value.into_bytes())
}

/// # Safety
///
/// `buffer` must be an unreleased buffer created by Mocha's allocation helpers,
/// and it must not be released again after this call.
pub unsafe extern "C" fn release_buffer(buffer: MochaBuffer) {
    if buffer.ptr.is_null() {
        return;
    }
    let slice = std::ptr::slice_from_raw_parts_mut(buffer.ptr, buffer.len);
    unsafe {
        drop(Box::from_raw(slice));
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union MochaValueData {
    pub boolean: u32,
    pub integer: i64,
    pub float: f64,
    pub bytes: MochaSlice,
    pub handle: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MochaValue {
    pub kind: u32,
    pub _pad: u32,
    pub data: MochaValueData,
}

impl MochaValue {
    pub const fn null() -> Self {
        Self {
            kind: VALUE_NULL,
            _pad: 0,
            data: MochaValueData { integer: 0 },
        }
    }

    pub fn boolean(value: bool) -> Self {
        Self {
            kind: VALUE_BOOL,
            _pad: 0,
            data: MochaValueData {
                boolean: value as u32,
            },
        }
    }

    pub fn integer(value: i64) -> Self {
        Self {
            kind: VALUE_I64,
            _pad: 0,
            data: MochaValueData { integer: value },
        }
    }

    pub fn float(value: f64) -> Self {
        Self {
            kind: VALUE_F64,
            _pad: 0,
            data: MochaValueData { float: value },
        }
    }

    pub fn bytes(value: &[u8]) -> Self {
        Self {
            kind: VALUE_BYTES,
            _pad: 0,
            data: MochaValueData {
                bytes: MochaSlice {
                    ptr: value.as_ptr(),
                    len: value.len(),
                },
            },
        }
    }

    pub fn json(value: &[u8]) -> Self {
        Self {
            kind: VALUE_JSON,
            _pad: 0,
            data: MochaValueData {
                bytes: MochaSlice {
                    ptr: value.as_ptr(),
                    len: value.len(),
                },
            },
        }
    }

    pub fn handle(value: u64) -> Self {
        Self {
            kind: VALUE_HANDLE,
            _pad: 0,
            data: MochaValueData { handle: value },
        }
    }

    /// # Safety
    ///
    /// When this value carries bytes or JSON, its payload must satisfy the
    /// requirements of [`MochaSlice::as_bytes`].
    pub unsafe fn as_bytes(&self) -> Option<&[u8]> {
        match self.kind {
            VALUE_BYTES | VALUE_JSON => Some(unsafe { self.data.bytes.as_bytes() }),
            _ => None,
        }
    }
}

impl Default for MochaValue {
    fn default() -> Self {
        Self::null()
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MochaModuleContext {
    pub host: *const MochaHostApi,
    pub scope_id: u64,
    pub loader_id: u64,
    pub jni_env: *mut c_void,
    pub java_vm: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MochaModuleProvider {
    pub abi_version: u32,
    pub id: MochaSlice,
    pub version: MochaSlice,
    pub scope: u32,
    pub create: Option<unsafe extern "C" fn(*const MochaModuleContext) -> *mut c_void>,
    pub destroy: Option<unsafe extern "C" fn(*mut c_void)>,
    pub call: Option<
        unsafe extern "C" fn(
            *mut c_void,
            MochaSlice,
            *const MochaValue,
            usize,
            *mut MochaValue,
        ) -> i32,
    >,
    pub last_error: Option<unsafe extern "C" fn(*mut c_void, *mut MochaBuffer)>,
    pub release_value: Option<unsafe extern "C" fn(*mut MochaValue)>,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MochaAsset {
    pub path: MochaSlice,
    pub bytes: MochaSlice,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MochaTransformRequest {
    pub class_name: MochaSlice,
    pub loader_id: u64,
    pub jni_env: *mut c_void,
    pub bytes: MochaSlice,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MochaEngineProvider {
    pub abi_version: u32,
    pub id: MochaSlice,
    pub version: MochaSlice,
    pub create: Option<
        unsafe extern "C" fn(
            *const MochaHostApi,
            *const MochaModuleContext,
            MochaSlice,
            *const MochaAsset,
            usize,
        ) -> *mut c_void,
    >,
    pub targets: Option<unsafe extern "C" fn(*mut c_void, *mut MochaBuffer) -> i32>,
    pub transform: Option<
        unsafe extern "C" fn(*mut c_void, *const MochaTransformRequest, *mut MochaBuffer) -> i32,
    >,
    pub destroy: Option<unsafe extern "C" fn(*mut c_void)>,
    pub last_error: Option<unsafe extern "C" fn(*mut c_void, *mut MochaBuffer)>,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MochaHostApi {
    pub abi_version: u32,
    pub host_data: *mut c_void,
    pub java_vm: Option<unsafe extern "C" fn(*mut c_void) -> *mut c_void>,
    pub jni_env: Option<unsafe extern "C" fn(*mut c_void) -> *mut c_void>,
    pub register_module:
        Option<unsafe extern "C" fn(*mut c_void, *const MochaModuleProvider) -> i32>,
    pub register_engine:
        Option<unsafe extern "C" fn(*mut c_void, *const MochaEngineProvider) -> i32>,
    pub register_native: Option<
        unsafe extern "C" fn(*mut c_void, MochaSlice, MochaSlice, MochaSlice, *mut c_void) -> i32,
    >,
    pub resolve_module: Option<unsafe extern "C" fn(*mut c_void, MochaSlice, u32, *mut u64) -> i32>,
    pub call_module: Option<
        unsafe extern "C" fn(
            *mut c_void,
            u64,
            MochaSlice,
            *const MochaValue,
            usize,
            *mut MochaValue,
        ) -> i32,
    >,
    pub release_value: Option<unsafe extern "C" fn(*mut c_void, *mut MochaValue)>,
    pub log: Option<unsafe extern "C" fn(*mut c_void, u32, MochaSlice)>,
    pub last_error: Option<unsafe extern "C" fn(*mut c_void, *mut MochaBuffer)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginDescriptor {
    pub id: String,
    #[serde(default = "default_abi")]
    pub abi: u32,
    #[serde(default)]
    pub provides: PluginCapabilities,
    #[serde(default)]
    pub requires: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PluginCapabilities {
    #[serde(default)]
    pub engines: Vec<String>,
    #[serde(default)]
    pub modules: Vec<String>,
}

fn default_abi() -> u32 {
    ABI_VERSION
}

pub type PluginDescriptorFn = unsafe extern "C" fn() -> MochaSlice;
pub type PluginInitFn = unsafe extern "C" fn(*const MochaHostApi) -> i32;
pub type PluginShutdownFn = unsafe extern "C" fn();

/// Registers a Rust native handler through the host API.
///
/// Returns [`STATUS_OK`] on success and [`STATUS_ERROR`] when the callback is
/// unavailable or the host rejects the registration.
///
/// # Safety
///
/// `function` must remain valid for the lifetime of the target JVM and must use
/// the exact JNI signature named by `class`, `name`, and `descriptor`.
pub unsafe fn register_native_handler(
    host: &MochaHostApi,
    class: &str,
    name: &str,
    descriptor: &str,
    function: *mut c_void,
) -> i32 {
    let Some(register) = host.register_native else {
        return STATUS_ERROR;
    };
    unsafe {
        register(
            host.host_data,
            MochaSlice {
                ptr: class.as_ptr(),
                len: class.len(),
            },
            MochaSlice {
                ptr: name.as_ptr(),
                len: name.len(),
            },
            MochaSlice {
                ptr: descriptor.as_ptr(),
                len: descriptor.len(),
            },
            function,
        )
    }
}

/// Registers several native handlers with one call.
///
/// ```ignore
/// let status = mocha_plugin_abi::register_natives!(host, "mocha/generated/Bridge" => {
///     "hello" => "()Ljava/lang/String;" => hello,
///     "add" => "(II)I" => add,
/// });
/// ```
#[macro_export]
macro_rules! register_natives {
    ($host:expr, $class:expr => { $($name:literal => $descriptor:literal => $handler:expr),* $(,)? }) => {{
        let mut status = $crate::versions::v1::STATUS_OK;
        $(
            if unsafe {
                $crate::versions::v1::register_native_handler(
                    $host,
                    $class,
                    $name,
                    $descriptor,
                    $handler as *mut ::std::ffi::c_void,
                )
            } != $crate::versions::v1::STATUS_OK {
                status = $crate::versions::v1::STATUS_ERROR;
            }
        )*
        status
    }};
}
