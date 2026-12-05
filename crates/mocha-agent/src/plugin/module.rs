use std::{collections::HashMap, ffi::c_void};

use mocha_plugin_abi::{
    ABI_VERSION, MochaBuffer, MochaHostApi, MochaModuleContext, MochaModuleProvider, MochaSlice,
    MochaValue, SCOPE_GLOBAL, STATUS_OK, VALUE_JSON,
};

type ModuleDestroy = unsafe extern "C" fn(*mut c_void);
type ModuleCall =
    unsafe extern "C" fn(*mut c_void, MochaSlice, *const MochaValue, usize, *mut MochaValue) -> i32;
type ModuleLastError = unsafe extern "C" fn(*mut c_void, *mut MochaBuffer);
type ModuleReleaseValue = unsafe extern "C" fn(*mut MochaValue);

#[derive(Clone, Copy)]
pub struct ModuleEntry {
    instance: usize,
    destroy: Option<ModuleDestroy>,
    call: ModuleCall,
    last_error: Option<ModuleLastError>,
    release_value: Option<ModuleReleaseValue>,
}

impl ModuleEntry {
    pub fn call(&self, function: &[u8], args: &[MochaValue]) -> Result<MochaValue, String> {
        let mut output = MochaValue::null();
        let status = unsafe {
            (self.call)(
                self.instance as *mut c_void,
                MochaSlice {
                    ptr: function.as_ptr(),
                    len: function.len(),
                },
                args.as_ptr(),
                args.len(),
                &mut output,
            )
        };
        if status != STATUS_OK {
            return Err(self
                .error()
                .unwrap_or_else(|| format!("module call failed with status {status}")));
        }

        let copied = copy_value(output);
        if let Some(release) = self.release_value {
            unsafe { release(&mut output) };
        }
        Ok(copied)
    }

    fn error(&self) -> Option<String> {
        let last_error = self.last_error?;
        let mut buffer = MochaBuffer::empty();
        unsafe { last_error(self.instance as *mut c_void, &mut buffer) };
        let message = String::from_utf8_lossy(unsafe { buffer.as_bytes() }).into_owned();
        buffer.release();
        (!message.is_empty()).then_some(message)
    }
}

pub struct ReservedModule {
    handle: u64,
    provider: MochaModuleProvider,
}

pub struct ModuleRegistry {
    entries: HashMap<u64, ModuleEntry>,
    ids: HashMap<(String, u32), u64>,
    next_handle: u64,
}

impl ModuleRegistry {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
            ids: HashMap::new(),
            next_handle: 1,
        }
    }

    pub fn reserve(&mut self, provider: &MochaModuleProvider) -> Result<ReservedModule, String> {
        if provider.abi_version != ABI_VERSION {
            return Err(format!(
                "module ABI {} is incompatible with {ABI_VERSION}",
                provider.abi_version
            ));
        }
        let id = unsafe { provider.id.as_str() }
            .map_err(|error| format!("module id is not UTF-8: {error}"))?
            .to_string();
        unsafe { provider.version.as_str() }
            .map_err(|error| format!("module version is not UTF-8: {error}"))?;
        if id.trim().is_empty() {
            return Err("module id must not be empty".to_string());
        }
        if provider.call.is_none() {
            return Err(format!("module `{id}` does not export a call function"));
        }
        let key = (id.clone(), provider.scope);
        if self.ids.contains_key(&key) {
            return Err(format!(
                "module `{id}` scope {} is already registered",
                provider.scope
            ));
        }

        let handle = self.next_handle;
        self.next_handle += 1;
        self.ids.insert(key, handle);
        Ok(ReservedModule {
            handle,
            provider: *provider,
        })
    }

    pub fn complete(&mut self, reserved: ReservedModule, instance: *mut c_void) {
        let provider = reserved.provider;
        self.entries.insert(
            reserved.handle,
            ModuleEntry {
                instance: instance as usize,
                destroy: provider.destroy,
                call: provider.call.expect("reserved module has a call function"),
                last_error: provider.last_error,
                release_value: provider.release_value,
            },
        );
    }

    pub fn resolve(&self, id: &str, scope: u32) -> Option<u64> {
        self.ids
            .get(&(id.to_string(), scope))
            .copied()
            .or_else(|| self.ids.get(&(id.to_string(), SCOPE_GLOBAL)).copied())
    }

    pub fn entry(&self, handle: u64) -> Option<ModuleEntry> {
        self.entries.get(&handle).copied()
    }

    pub fn contains(&self, id: &str) -> bool {
        self.ids.keys().any(|(registered, _)| registered == id)
    }
}

impl Drop for ModuleRegistry {
    fn drop(&mut self) {
        for entry in self.entries.values() {
            if let Some(destroy) = entry.destroy {
                unsafe { destroy(entry.instance as *mut c_void) };
            }
        }
    }
}

pub fn module_context(host: *const MochaHostApi, java_vm: *mut c_void) -> MochaModuleContext {
    MochaModuleContext {
        host,
        scope_id: 0,
        loader_id: 0,
        jni_env: std::ptr::null_mut(),
        java_vm,
    }
}

fn copy_value(value: MochaValue) -> MochaValue {
    if value.kind != mocha_plugin_abi::VALUE_BYTES && value.kind != VALUE_JSON {
        return value;
    }
    let bytes = unsafe { value.data.bytes.as_bytes() };
    if bytes.is_empty() {
        return MochaValue {
            kind: value.kind,
            _pad: 0,
            data: mocha_plugin_abi::MochaValueData {
                bytes: MochaSlice::empty(),
            },
        };
    }
    let mut copied = bytes.to_vec().into_boxed_slice();
    let value = MochaValue {
        kind: value.kind,
        _pad: 0,
        data: mocha_plugin_abi::MochaValueData {
            bytes: MochaSlice {
                ptr: copied.as_mut_ptr(),
                len: copied.len(),
            },
        },
    };
    std::mem::forget(copied);
    value
}

pub unsafe fn release_host_value(value: *mut MochaValue) {
    if value.is_null() {
        return;
    }
    let value = unsafe { &mut *value };
    if value.kind == mocha_plugin_abi::VALUE_BYTES || value.kind == VALUE_JSON {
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
