use std::any::Any;

use mocha_plugin_abi::versions::v1::{
    MochaBuffer, MochaHostApi, MochaSlice, MochaValue, MochaValueData, SCOPE_CLASSLOADER,
    SCOPE_GLOBAL, STATUS_OK, VALUE_BOOL, VALUE_BYTES, VALUE_F64, VALUE_HANDLE, VALUE_I64,
    VALUE_JSON, VALUE_NULL,
};
use serde::Serialize;

use crate::PluginError;

const LOG_ERROR: u32 = 3;

/// Domain-neutral scope under which a module is registered or resolved.
///
/// Mocha itself only models JVM-level scopes (`Global` and `ClassLoader`).
/// Application frameworks or domain-specific runtimes can define their own
/// numeric isolation domains via [`ModuleScope::Custom`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModuleScope {
    /// Process-wide module shared across the entire target JVM.
    Global,
    /// Module isolated per JVM `ClassLoader`.
    ClassLoader,
    /// Application- or framework-defined scope identifier.
    Custom(u32),
}

impl ModuleScope {
    pub const fn to_raw(self) -> u32 {
        match self {
            Self::Global => SCOPE_GLOBAL,
            Self::ClassLoader => SCOPE_CLASSLOADER,
            Self::Custom(id) => id,
        }
    }
}

/// Opaque handle identifying a resolved host module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ModuleHandle(u64);

impl ModuleHandle {
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// Owned value passed to or returned from a module function.
#[derive(Debug, Clone, PartialEq)]
pub enum ModuleValue {
    Null,
    Bool(bool),
    Integer(i64),
    Float(f64),
    Bytes(Vec<u8>),
    Json(Vec<u8>),
    Handle(u64),
}

impl ModuleValue {
    /// Serializes `value` as UTF-8 JSON bytes into [`ModuleValue::Json`].
    pub fn from_json<T: Serialize>(value: &T) -> Result<Self, PluginError> {
        Ok(Self::Json(serde_json::to_vec(value)?))
    }

    /// Creates a [`ModuleValue::Json`] from pre-encoded UTF-8 JSON bytes.
    pub fn json_bytes(bytes: impl Into<Vec<u8>>) -> Self {
        Self::Json(bytes.into())
    }

    /// Returns the payload bytes for [`ModuleValue::Bytes`] or [`ModuleValue::Json`].
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(bytes) | Self::Json(bytes) => Some(bytes.as_slice()),
            _ => None,
        }
    }

    /// Returns the payload bytes as UTF-8 text when carrying bytes or JSON.
    pub fn as_str(&self) -> Result<&str, PluginError> {
        let bytes = self
            .as_bytes()
            .ok_or_else(|| PluginError::new("expected a bytes or JSON module value"))?;
        std::str::from_utf8(bytes)
            .map_err(|error| PluginError::new(format!("module value is not valid UTF-8: {error}")))
    }

    /// Borrows this value as a raw ABI [`MochaValue`] for the duration of a call.
    pub(crate) fn as_raw_borrowed(&self) -> MochaValue {
        match self {
            Self::Null => MochaValue::null(),
            Self::Bool(value) => MochaValue::boolean(*value),
            Self::Integer(value) => MochaValue::integer(*value),
            Self::Float(value) => MochaValue::float(*value),
            Self::Bytes(bytes) => MochaValue::bytes(bytes),
            Self::Json(bytes) => MochaValue::json(bytes),
            Self::Handle(handle) => MochaValue::handle(*handle),
        }
    }

    /// Converts this value into a raw ABI [`MochaValue`] whose heap payloads
    /// are owned by the plugin and released via [`release_owned_value`].
    pub(crate) fn into_raw_owned(self) -> MochaValue {
        match self {
            Self::Null => MochaValue::null(),
            Self::Bool(value) => MochaValue::boolean(value),
            Self::Integer(value) => MochaValue::integer(value),
            Self::Float(value) => MochaValue::float(value),
            Self::Bytes(bytes) => alloc_owned_bytes(VALUE_BYTES, bytes),
            Self::Json(bytes) => alloc_owned_bytes(VALUE_JSON, bytes),
            Self::Handle(handle) => MochaValue::handle(handle),
        }
    }
}

/// Borrowed view of an incoming module argument.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ModuleValueRef<'a> {
    Null,
    Bool(bool),
    Integer(i64),
    Float(f64),
    Bytes(&'a [u8]),
    Json(&'a [u8]),
    Handle(u64),
}

impl<'a> ModuleValueRef<'a> {
    /// # Safety
    ///
    /// Any slice embedded in `value` must remain valid for `'a`.
    pub(crate) unsafe fn from_raw(value: &'a MochaValue) -> Result<Self, PluginError> {
        match value.kind {
            VALUE_NULL => Ok(Self::Null),
            // SAFETY: `kind == VALUE_BOOL` guarantees the `boolean` union field is active.
            VALUE_BOOL => Ok(Self::Bool(unsafe { value.data.boolean } != 0)),
            // SAFETY: `kind == VALUE_I64` guarantees the `integer` union field is active.
            VALUE_I64 => Ok(Self::Integer(unsafe { value.data.integer })),
            // SAFETY: `kind == VALUE_F64` guarantees the `float` union field is active.
            VALUE_F64 => Ok(Self::Float(unsafe { value.data.float })),
            // SAFETY: `kind == VALUE_BYTES` guarantees `data.bytes` is valid for `'a`.
            VALUE_BYTES => Ok(Self::Bytes(unsafe { value.data.bytes.as_bytes() })),
            // SAFETY: `kind == VALUE_JSON` guarantees `data.bytes` is valid for `'a`.
            VALUE_JSON => Ok(Self::Json(unsafe { value.data.bytes.as_bytes() })),
            // SAFETY: `kind == VALUE_HANDLE` guarantees the `handle` union field is active.
            VALUE_HANDLE => Ok(Self::Handle(unsafe { value.data.handle })),
            other => Err(PluginError::new(format!(
                "unsupported module value kind {other}"
            ))),
        }
    }

    pub fn as_bytes(&self) -> Option<&'a [u8]> {
        match self {
            Self::Bytes(bytes) | Self::Json(bytes) => Some(bytes),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Result<&'a str, PluginError> {
        let bytes = self
            .as_bytes()
            .ok_or_else(|| PluginError::new("expected a bytes or JSON argument"))?;
        std::str::from_utf8(bytes)
            .map_err(|error| PluginError::new(format!("argument is not valid UTF-8: {error}")))
    }

    pub fn to_owned_value(self) -> ModuleValue {
        match self {
            Self::Null => ModuleValue::Null,
            Self::Bool(value) => ModuleValue::Bool(value),
            Self::Integer(value) => ModuleValue::Integer(value),
            Self::Float(value) => ModuleValue::Float(value),
            Self::Bytes(bytes) => ModuleValue::Bytes(bytes.to_vec()),
            Self::Json(bytes) => ModuleValue::Json(bytes.to_vec()),
            Self::Handle(handle) => ModuleValue::Handle(handle),
        }
    }
}

/// Safe client for invoking host callbacks (module resolution, module calls,
/// logging, and error retrieval) from an engine or module.
#[derive(Clone, Copy)]
pub struct HostClient<'a> {
    host: &'a MochaHostApi,
}

impl<'a> HostClient<'a> {
    pub fn from_host(host: &'a MochaHostApi) -> Self {
        Self { host }
    }

    /// Returns the underlying raw [`MochaHostApi`] for advanced integrations.
    pub fn raw(&self) -> &'a MochaHostApi {
        self.host
    }

    /// Returns a typed shortcut client for the built-in `mocha/runtime` module.
    pub fn runtime(&self) -> crate::RuntimeClient<'a> {
        crate::RuntimeClient::new(*self)
    }

    /// Returns a typed shortcut client for the built-in `mocha/query` module.
    pub fn query(&self) -> crate::QueryClient<'a> {
        crate::QueryClient::new(*self)
    }

    /// Logs an error message through the host agent.
    pub fn log_error(&self, message: &str) {
        let Some(log) = self.host.log else {
            return;
        };
        // SAFETY: `self.host.host_data` is the opaque pointer paired with `self.host`,
        // and `message` remains valid for the duration of the synchronous callback.
        unsafe {
            log(self.host.host_data, LOG_ERROR, str_slice(message));
        }
    }

    /// Resolves a registered host or plugin module by ID and scope.
    pub fn resolve_module(
        &self,
        id: &str,
        scope: ModuleScope,
    ) -> Result<ModuleHandle, PluginError> {
        let resolve = self
            .host
            .resolve_module
            .ok_or_else(|| PluginError::new("host does not support module resolution"))?;
        let mut handle = 0u64;
        // SAFETY: `self.host.host_data` belongs to `self.host`, `id` lives for the call,
        // and `handle` is a valid aligned out-pointer.
        let status = unsafe {
            resolve(
                self.host.host_data,
                str_slice(id),
                scope.to_raw(),
                &mut handle,
            )
        };
        if status == STATUS_OK {
            return Ok(ModuleHandle(handle));
        }
        Err(PluginError::new(self.take_last_error().unwrap_or_else(
            || format!("module `{id}` is not registered in scope {scope:?}"),
        )))
    }

    /// Invokes `function` on a resolved module and copies any returned payload
    /// into an owned [`ModuleValue`], releasing the host value automatically.
    pub fn call_module(
        &self,
        handle: ModuleHandle,
        function: &str,
        args: &[ModuleValue],
    ) -> Result<ModuleValue, PluginError> {
        let call = self
            .host
            .call_module
            .ok_or_else(|| PluginError::new("host does not support module calls"))?;
        let raw_args = args
            .iter()
            .map(ModuleValue::as_raw_borrowed)
            .collect::<Vec<_>>();
        let mut guard = HostValueGuard {
            host: self.host,
            value: MochaValue::null(),
        };
        // SAFETY: `raw_args` borrows directly from `args` which outlives this call,
        // `function` outlives this call, and `guard.value` is a valid out-pointer.
        let status = unsafe {
            call(
                self.host.host_data,
                handle.0,
                str_slice(function),
                raw_args.as_ptr(),
                raw_args.len(),
                &mut guard.value,
            )
        };
        if status != STATUS_OK {
            return Err(PluginError::new(
                self.take_last_error()
                    .unwrap_or_else(|| format!("module call `{function}` failed")),
            ));
        }
        // SAFETY: `guard.value` was populated by the host and stays valid until `guard` drops.
        let value = unsafe { ModuleValueRef::from_raw(&guard.value) }?.to_owned_value();
        Ok(value)
    }

    /// Reads and clears the host's last error message, if any.
    pub fn take_last_error(&self) -> Option<String> {
        let last_error = self.host.last_error?;
        let mut buffer = MochaBuffer::empty();
        // SAFETY: `self.host.host_data` belongs to `self.host` and `buffer` is a valid out-pointer.
        unsafe { last_error(self.host.host_data, &mut buffer) };
        if buffer.ptr.is_null() {
            return None;
        }
        let message = String::from_utf8(buffer.into_vec()).ok()?;
        (!message.is_empty()).then_some(message)
    }
}

/// RAII guard ensuring a host-returned [`MochaValue`] is always released via
/// `host.release_value`, even on early return or panic.
struct HostValueGuard<'a> {
    host: &'a MochaHostApi,
    value: MochaValue,
}

impl Drop for HostValueGuard<'_> {
    fn drop(&mut self) {
        if let Some(release) = self.host.release_value {
            // SAFETY: `self.value` was produced by `self.host.call_module` (or is null)
            // and is released exactly once on drop.
            unsafe {
                release(self.host.host_data, &mut self.value);
            }
        }
    }
}

pub(crate) fn str_slice(value: &str) -> MochaSlice {
    MochaSlice {
        ptr: value.as_ptr(),
        len: value.len(),
    }
}

pub(crate) fn panic_message(payload: Box<dyn Any + Send>) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|message| (*message).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-string panic payload".to_string())
}

fn alloc_owned_bytes(kind: u32, bytes: Vec<u8>) -> MochaValue {
    let mut boxed = bytes.into_boxed_slice();
    let value = MochaValue {
        kind,
        _pad: 0,
        data: MochaValueData {
            bytes: MochaSlice {
                ptr: boxed.as_mut_ptr(),
                len: boxed.len(),
            },
        },
    };
    std::mem::forget(boxed);
    value
}

/// Releases a [`MochaValue`] allocated by [`ModuleValue::into_raw_owned`].
///
/// # Safety
///
/// `value` must be either null or a valid pointer to a [`MochaValue`] previously
/// created by [`ModuleValue::into_raw_owned`], and must not be released twice.
pub(crate) unsafe extern "C" fn release_owned_value(value: *mut MochaValue) {
    if value.is_null() {
        return;
    }
    // SAFETY: Caller guarantees `value` is non-null, aligned, and uniquely owned for release.
    let value = unsafe { &mut *value };
    if matches!(value.kind, VALUE_BYTES | VALUE_JSON) {
        // SAFETY: `kind` is `VALUE_BYTES` or `VALUE_JSON`, so `data.bytes` was produced by
        // `alloc_owned_bytes` from `Box<[u8]>`.
        let bytes = unsafe { value.data.bytes };
        if !bytes.ptr.is_null() {
            let slice = std::ptr::slice_from_raw_parts_mut(bytes.ptr.cast_mut(), bytes.len);
            // SAFETY: `slice` matches the exact pointer and length forgotten in `alloc_owned_bytes`.
            unsafe {
                drop(Box::from_raw(slice));
            }
        }
    }
    *value = MochaValue::null();
}
