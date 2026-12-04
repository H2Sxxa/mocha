use std::ffi::c_void;

use mocha_plugin_abi::{ABI_VERSION, MochaBuffer, MochaHostApi, MochaSlice, STATUS_OK};

use crate::NativeError;

const LOG_ERROR: u32 = 3;

/// Safe access to the host API during plugin initialization.
pub struct PluginContext<'a> {
    host: &'a MochaHostApi,
}

impl<'a> PluginContext<'a> {
    /// # Safety
    ///
    /// `host` must be the valid host API pointer supplied to
    /// `mocha_plugin_init_v1`.
    #[doc(hidden)]
    pub unsafe fn from_raw(host: *const MochaHostApi) -> Option<Self> {
        let host = unsafe { host.as_ref() }?;
        if host.abi_version != ABI_VERSION {
            return None;
        }
        Some(Self { host })
    }

    pub fn host(&self) -> &'a MochaHostApi {
        self.host
    }

    pub fn log_error(&self, error: &NativeError) {
        let Some(log) = self.host.log else {
            return;
        };
        let message = error.to_string();
        unsafe {
            log(
                self.host.host_data,
                LOG_ERROR,
                MochaSlice {
                    ptr: message.as_ptr(),
                    len: message.len(),
                },
            );
        }
    }

    /// # Safety
    ///
    /// `function` must remain valid for the lifetime of the target JVM and must
    /// have the exact JNI signature named by `class`, `name`, and `descriptor`.
    #[doc(hidden)]
    pub unsafe fn register_native_raw(
        &self,
        class: &str,
        name: &str,
        descriptor: &str,
        function: *mut c_void,
    ) -> Result<(), NativeError> {
        let register = self
            .host
            .register_native
            .ok_or_else(|| NativeError::runtime("host API does not support native registration"))?;
        let status = unsafe {
            register(
                self.host.host_data,
                slice(class),
                slice(name),
                slice(descriptor),
                function,
            )
        };
        if status == STATUS_OK {
            return Ok(());
        }
        Err(NativeError::runtime(self.take_host_error().unwrap_or_else(
            || format!("host rejected native `{class}.{name}{descriptor}`"),
        )))
    }

    fn take_host_error(&self) -> Option<String> {
        let last_error = self.host.last_error?;
        let mut buffer = MochaBuffer::empty();
        unsafe { last_error(self.host.host_data, &mut buffer) };
        if buffer.ptr.is_null() {
            return None;
        }
        let message = String::from_utf8(buffer.into_vec()).ok()?;
        (!message.is_empty()).then_some(message)
    }
}

fn slice(value: &str) -> MochaSlice {
    MochaSlice {
        ptr: value.as_ptr(),
        len: value.len(),
    }
}
