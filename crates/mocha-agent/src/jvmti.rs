use std::{
    ffi::{CStr, c_char},
    ptr,
};

use mocha_core::classfile::{ClassFileInfo, MemberInfo};

use crate::ffi::{
    AddCapabilitiesFn, AllocateFn, ClassFileLoadHook, DeallocateFn, GetClassFieldsFn,
    GetClassLoaderFn, GetClassMethodsFn, GetClassModifiersFn, GetClassSignatureFn, GetErrorNameFn,
    GetFieldModifiersFn, GetFieldNameFn, GetImplementedInterfacesFn, GetLoadedClassesFn,
    GetMethodModifiersFn, GetMethodNameFn, GetSystemPropertyFn, IDX_ADD_CAPABILITIES, IDX_ALLOCATE,
    IDX_DEALLOCATE, IDX_GET_CLASS_FIELDS, IDX_GET_CLASS_LOADER, IDX_GET_CLASS_METHODS,
    IDX_GET_CLASS_MODIFIERS, IDX_GET_CLASS_SIGNATURE, IDX_GET_ERROR_NAME, IDX_GET_FIELD_MODIFIERS,
    IDX_GET_FIELD_NAME, IDX_GET_IMPLEMENTED_INTERFACES, IDX_GET_LOADED_CLASSES,
    IDX_GET_METHOD_MODIFIERS, IDX_GET_METHOD_NAME, IDX_GET_SYSTEM_PROPERTY,
    IDX_RETRANSFORM_CLASSES, IDX_SET_EVENT_CALLBACKS, IDX_SET_EVENT_NOTIFICATION_MODE, JClass,
    JFieldId, JMethodId, JObject, JVMTI_DISABLE, JVMTI_ENABLE, JVMTI_ERROR_NONE,
    JVMTI_ERROR_NOT_AVAILABLE, JVMTI_ERROR_UNSUPPORTED_REDEFINITION_CLASS_ATTRIBUTE_CHANGED,
    JVMTI_ERROR_UNSUPPORTED_REDEFINITION_CLASS_MODIFIERS_CHANGED,
    JVMTI_ERROR_UNSUPPORTED_REDEFINITION_HIERARCHY_CHANGED,
    JVMTI_ERROR_UNSUPPORTED_REDEFINITION_METHOD_ADDED,
    JVMTI_ERROR_UNSUPPORTED_REDEFINITION_METHOD_DELETED,
    JVMTI_ERROR_UNSUPPORTED_REDEFINITION_METHOD_MODIFIERS_CHANGED,
    JVMTI_ERROR_UNSUPPORTED_REDEFINITION_SCHEMA_CHANGED, JVMTI_EVENT_CLASS_FILE_LOAD_HOOK,
    JvmtiCapabilities, JvmtiEnv, JvmtiEventCallbacks, RetransformClassesFn, SetEventCallbacksFn,
    SetEventNotificationModeFn, VmInit, jvmti_function,
};

pub struct LoadedClasses {
    env: JvmtiEnv,
    pointer: *mut JClass,
    count: usize,
}

impl LoadedClasses {
    pub fn as_slice(&self) -> &[JClass] {
        if self.pointer.is_null() || self.count == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(self.pointer, self.count) }
        }
    }
}

impl Drop for LoadedClasses {
    fn drop(&mut self) {
        if !self.pointer.is_null() {
            let _ = unsafe { deallocate(self.env, self.pointer.cast::<u8>()) };
        }
    }
}

pub unsafe fn add_capabilities(env: JvmtiEnv) -> Result<(), String> {
    let add_capabilities =
        unsafe { jvmti_function::<AddCapabilitiesFn>(env, IDX_ADD_CAPABILITIES)? };
    let mut capabilities = JvmtiCapabilities { words: [0; 4] };
    capabilities.words[0] = (1 << 9) | (1 << 26);
    // jvmtiCapabilities bitfield: can_retransform_classes is bit 37 overall.
    capabilities.words[1] = 1 << 5;

    let result = unsafe { add_capabilities(env, &capabilities) };
    if result == JVMTI_ERROR_NONE {
        Ok(())
    } else {
        Err(format!(
            "failed to enable redefine/retransform capabilities: {}",
            unsafe { error_name(env, result) }
        ))
    }
}

pub unsafe fn get_loaded_classes(env: JvmtiEnv) -> Result<LoadedClasses, String> {
    let get_loaded_classes =
        unsafe { jvmti_function::<GetLoadedClassesFn>(env, IDX_GET_LOADED_CLASSES)? };
    let mut count = 0i32;
    let mut pointer: *mut JClass = ptr::null_mut();

    let result = unsafe { get_loaded_classes(env, &mut count, &mut pointer) };
    if result != JVMTI_ERROR_NONE {
        return Err(format!("GetLoadedClasses failed: {}", unsafe {
            error_name(env, result)
        }));
    }
    if count < 0 {
        return Err(format!("GetLoadedClasses returned negative count {count}"));
    }

    Ok(LoadedClasses {
        env,
        pointer,
        count: count as usize,
    })
}

pub unsafe fn get_class_signature(env: JvmtiEnv, class: JClass) -> Result<String, String> {
    let get_class_signature =
        unsafe { jvmti_function::<GetClassSignatureFn>(env, IDX_GET_CLASS_SIGNATURE)? };
    let mut signature: *mut c_char = ptr::null_mut();
    let mut generic: *mut c_char = ptr::null_mut();

    let result = unsafe { get_class_signature(env, class, &mut signature, &mut generic) };
    if result != JVMTI_ERROR_NONE {
        return Err(format!("GetClassSignature failed: {}", unsafe {
            error_name(env, result)
        }));
    }

    let value = if signature.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(signature) }
            .to_string_lossy()
            .into_owned()
    };

    unsafe { deallocate(env, signature.cast::<u8>())? };
    unsafe { deallocate(env, generic.cast::<u8>())? };

    Ok(value)
}

pub unsafe fn retransform_classes(env: JvmtiEnv, classes: &[JClass]) -> Result<(), String> {
    let retransform_classes =
        unsafe { jvmti_function::<RetransformClassesFn>(env, IDX_RETRANSFORM_CLASSES)? };
    let result = unsafe { retransform_classes(env, classes.len() as i32, classes.as_ptr()) };

    if result == JVMTI_ERROR_NONE {
        Ok(())
    } else {
        let name = unsafe { error_name(env, result) };
        let hint = redefinition_hint(result);
        if hint.is_empty() {
            Err(format!("RetransformClasses failed: {name}"))
        } else {
            Err(format!("RetransformClasses failed: {name}; {hint}"))
        }
    }
}

fn redefinition_hint(code: i32) -> &'static str {
    match code {
        JVMTI_ERROR_UNSUPPORTED_REDEFINITION_METHOD_ADDED => {
            "the patch adds a method to an already-loaded class, which JVMTI retransformation cannot represent. \
             An inline `lambda` body generates a synthetic method; use `implementation` to reference an existing \
             method handle, or apply this patch at launch time."
        }
        JVMTI_ERROR_UNSUPPORTED_REDEFINITION_METHOD_DELETED => {
            "the patch removes a method from an already-loaded class; JVMTI only supports replacing method bodies."
        }
        JVMTI_ERROR_UNSUPPORTED_REDEFINITION_SCHEMA_CHANGED
        | JVMTI_ERROR_UNSUPPORTED_REDEFINITION_HIERARCHY_CHANGED
        | JVMTI_ERROR_UNSUPPORTED_REDEFINITION_CLASS_MODIFIERS_CHANGED
        | JVMTI_ERROR_UNSUPPORTED_REDEFINITION_METHOD_MODIFIERS_CHANGED
        | JVMTI_ERROR_UNSUPPORTED_REDEFINITION_CLASS_ATTRIBUTE_CHANGED => {
            "the patch changes class or member structure; JVMTI retransformation of a loaded class only permits \
             method body changes. Apply this patch at launch time."
        }
        _ => "",
    }
}

pub unsafe fn install_callbacks(
    env: JvmtiEnv,
    class_file_load_hook: ClassFileLoadHook,
    vm_init: Option<VmInit>,
) -> Result<(), String> {
    let set_callbacks =
        unsafe { jvmti_function::<SetEventCallbacksFn>(env, IDX_SET_EVENT_CALLBACKS)? };
    let callbacks = JvmtiEventCallbacks::with_callbacks(class_file_load_hook, vm_init);
    let result = unsafe {
        set_callbacks(
            env,
            &callbacks,
            std::mem::size_of::<JvmtiEventCallbacks>() as i32,
        )
    };

    if result == JVMTI_ERROR_NONE {
        Ok(())
    } else {
        Err(format!("SetEventCallbacks failed: {}", unsafe {
            error_name(env, result)
        }))
    }
}

pub unsafe fn set_event_enabled(env: JvmtiEnv, event: i32, enabled: bool) -> Result<(), String> {
    let set_mode = unsafe {
        jvmti_function::<SetEventNotificationModeFn>(env, IDX_SET_EVENT_NOTIFICATION_MODE)?
    };
    let mode = if enabled { JVMTI_ENABLE } else { JVMTI_DISABLE };
    let result = unsafe { set_mode(env, mode, event, ptr::null_mut()) };

    if result == JVMTI_ERROR_NONE {
        Ok(())
    } else {
        Err(format!(
            "SetEventNotificationMode({event}) failed: {}",
            unsafe { error_name(env, result) }
        ))
    }
}

pub unsafe fn set_class_file_hook_enabled(env: JvmtiEnv, enabled: bool) -> Result<(), String> {
    unsafe { set_event_enabled(env, JVMTI_EVENT_CLASS_FILE_LOAD_HOOK, enabled) }
}

pub unsafe fn allocate(env: JvmtiEnv, length: usize) -> Result<*mut u8, String> {
    let allocate = unsafe { jvmti_function::<AllocateFn>(env, IDX_ALLOCATE)? };
    let mut pointer: *mut u8 = ptr::null_mut();
    let result = unsafe { allocate(env, length as i64, &mut pointer) };

    if result == JVMTI_ERROR_NONE && !pointer.is_null() {
        Ok(pointer)
    } else if result != JVMTI_ERROR_NONE {
        Err(format!("JVMTI Allocate failed: {}", unsafe {
            error_name(env, result)
        }))
    } else {
        Err("JVMTI Allocate returned a null pointer".to_string())
    }
}

pub unsafe fn deallocate(env: JvmtiEnv, pointer: *mut u8) -> Result<(), String> {
    if pointer.is_null() {
        return Ok(());
    }

    let deallocate = unsafe { jvmti_function::<DeallocateFn>(env, IDX_DEALLOCATE)? };
    let result = unsafe { deallocate(env, pointer) };
    if result == JVMTI_ERROR_NONE {
        Ok(())
    } else {
        Err(format!("JVMTI Deallocate failed with error {result}"))
    }
}

pub unsafe fn error_name(env: JvmtiEnv, code: i32) -> String {
    let Ok(get_error_name) = (unsafe { jvmti_function::<GetErrorNameFn>(env, IDX_GET_ERROR_NAME) })
    else {
        return format!("JVMTI error {code}");
    };

    let mut pointer: *mut c_char = ptr::null_mut();
    let result = unsafe { get_error_name(env, code, &mut pointer) };
    if result != JVMTI_ERROR_NONE || pointer.is_null() {
        return format!("JVMTI error {code}");
    }

    let name = unsafe { CStr::from_ptr(pointer) }
        .to_string_lossy()
        .into_owned();
    let _ = unsafe { deallocate(env, pointer.cast::<u8>()) };
    name
}

/// Reads a JVM system property via JVMTI `GetSystemProperty` without JNI.
///
/// Returns `Ok(None)` when the property is not defined (`JVMTI_ERROR_NOT_AVAILABLE`).
///
/// # Safety
///
/// `env` must be a live `JvmtiEnv`.
pub unsafe fn get_system_property(env: JvmtiEnv, key: &str) -> Result<Option<String>, String> {
    let key = std::ffi::CString::new(key)
        .map_err(|_| "system property key contains interior NUL byte".to_string())?;
    // SAFETY: Caller guarantees `env` is a live `JvmtiEnv`.
    let get_prop =
        unsafe { jvmti_function::<GetSystemPropertyFn>(env, IDX_GET_SYSTEM_PROPERTY)? };
    let mut value_ptr: *mut c_char = ptr::null_mut();
    // SAFETY: `env` is live and `key` is a valid NUL-terminated string.
    let result = unsafe { get_prop(env, key.as_ptr(), &mut value_ptr) };
    if result == JVMTI_ERROR_NOT_AVAILABLE {
        return Ok(None);
    }
    if result != JVMTI_ERROR_NONE {
        // SAFETY: `env` is valid.
        return Err(format!("GetSystemProperty failed: {}", unsafe {
            error_name(env, result)
        }));
    }
    let value = if value_ptr.is_null() {
        None
    } else {
        // SAFETY: `value_ptr` is a NUL-terminated string allocated by JVMTI.
        let text = unsafe { CStr::from_ptr(value_ptr) }
            .to_string_lossy()
            .into_owned();
        // SAFETY: `value_ptr` was allocated by JVMTI.
        let _ = unsafe { deallocate(env, value_ptr.cast::<u8>()) };
        Some(text)
    };
    Ok(value)
}

/// Returns the raw `jobject` address of the class loader that defined `class`
/// (`0` for the bootstrap class loader).
///
/// # Safety
///
/// `env` must be a live `JvmtiEnv` and `class` must be a valid `jclass`.
pub unsafe fn get_class_loader_id(env: JvmtiEnv, class: JClass) -> Result<u64, String> {
    // SAFETY: Caller guarantees `env` is a live `JvmtiEnv`.
    let get_loader = unsafe { jvmti_function::<GetClassLoaderFn>(env, IDX_GET_CLASS_LOADER)? };
    let mut loader: JObject = ptr::null_mut();
    // SAFETY: `env` and `class` are valid per caller contract.
    let result = unsafe { get_loader(env, class, &mut loader) };
    if result != JVMTI_ERROR_NONE {
        // SAFETY: `env` is valid.
        return Err(format!("GetClassLoader failed: {}", unsafe {
            error_name(env, result)
        }));
    }
    Ok(loader as usize as u64)
}

/// Inspects a loaded `jclass` directly via JVMTI (`GetClassModifiers`,
/// `GetImplementedInterfaces`, `GetClassFields`, `GetClassMethods`).
///
/// # Safety
///
/// `env` must be a live `JvmtiEnv` and `class` must be a valid loaded `jclass`.
pub unsafe fn inspect_class_info(
    env: JvmtiEnv,
    class: JClass,
    internal_name: String,
    super_class_name: Option<String>,
) -> Result<ClassFileInfo, String> {
    // SAFETY: Caller guarantees `env` and `class` are live and valid.
    let access_flags = unsafe { get_class_modifiers(env, class) }?;
    // SAFETY: Caller guarantees `env` and `class` are live and valid.
    let interfaces = unsafe { get_implemented_interfaces(env, class) }?;
    // SAFETY: Caller guarantees `env` and `class` are live and valid.
    let fields = unsafe { get_class_fields(env, class) }?;
    // SAFETY: Caller guarantees `env` and `class` are live and valid.
    let methods = unsafe { get_class_methods(env, class) }?;
    let field_count = fields.len();
    let method_count = methods.len();
    Ok(ClassFileInfo {
        internal_name,
        major_version: 0,
        minor_version: 0,
        access_flags,
        super_class_name,
        interfaces,
        fields,
        methods,
        field_count,
        method_count,
    })
}

unsafe fn get_class_modifiers(env: JvmtiEnv, class: JClass) -> Result<u16, String> {
    // SAFETY: Caller guarantees `env` is live.
    let get_modifiers =
        unsafe { jvmti_function::<GetClassModifiersFn>(env, IDX_GET_CLASS_MODIFIERS)? };
    let mut modifiers = 0i32;
    // SAFETY: `env` and `class` are valid per caller contract.
    let result = unsafe { get_modifiers(env, class, &mut modifiers) };
    if result != JVMTI_ERROR_NONE {
        // SAFETY: `env` is valid.
        return Err(format!("GetClassModifiers failed: {}", unsafe {
            error_name(env, result)
        }));
    }
    Ok((modifiers as u32 & 0xFFFF) as u16)
}

unsafe fn get_implemented_interfaces(env: JvmtiEnv, class: JClass) -> Result<Vec<String>, String> {
    // SAFETY: Caller guarantees `env` is live.
    let get_interfaces = unsafe {
        jvmti_function::<GetImplementedInterfacesFn>(env, IDX_GET_IMPLEMENTED_INTERFACES)?
    };
    let mut count = 0i32;
    let mut pointer: *mut JClass = ptr::null_mut();
    // SAFETY: `env` and `class` are valid per caller contract.
    let result = unsafe { get_interfaces(env, class, &mut count, &mut pointer) };
    if result != JVMTI_ERROR_NONE {
        // SAFETY: `env` is valid.
        return Err(format!("GetImplementedInterfaces failed: {}", unsafe {
            error_name(env, result)
        }));
    }
    let slice = if pointer.is_null() || count <= 0 {
        &[]
    } else {
        // SAFETY: JVMTI populated `pointer` with `count` valid `jclass` entries.
        unsafe { std::slice::from_raw_parts(pointer, count as usize) }
    };
    let mut names = Vec::with_capacity(slice.len());
    for &iface in slice {
        // SAFETY: `env` is live and `iface` comes from `GetImplementedInterfaces`.
        if let Ok(sig) = unsafe { get_class_signature(env, iface) } {
            let name = sig
                .strip_prefix('L')
                .and_then(|s| s.strip_suffix(';'))
                .unwrap_or(&sig);
            if !name.is_empty() {
                names.push(name.to_string());
            }
        }
    }
    // SAFETY: `pointer` was allocated by JVMTI (or is null).
    let _ = unsafe { deallocate(env, pointer.cast::<u8>()) };
    Ok(names)
}

unsafe fn get_class_fields(env: JvmtiEnv, class: JClass) -> Result<Vec<MemberInfo>, String> {
    // SAFETY: Caller guarantees `env` is live.
    let get_fields = unsafe { jvmti_function::<GetClassFieldsFn>(env, IDX_GET_CLASS_FIELDS)? };
    // SAFETY: Caller guarantees `env` is live.
    let get_name = unsafe { jvmti_function::<GetFieldNameFn>(env, IDX_GET_FIELD_NAME)? };
    // SAFETY: Caller guarantees `env` is live.
    let get_mods = unsafe { jvmti_function::<GetFieldModifiersFn>(env, IDX_GET_FIELD_MODIFIERS)? };

    let mut count = 0i32;
    let mut pointer: *mut JFieldId = ptr::null_mut();
    // SAFETY: `env` and `class` are valid per caller contract.
    let result = unsafe { get_fields(env, class, &mut count, &mut pointer) };
    if result != JVMTI_ERROR_NONE {
        // SAFETY: `env` is valid.
        return Err(format!("GetClassFields failed: {}", unsafe {
            error_name(env, result)
        }));
    }
    let slice = if pointer.is_null() || count <= 0 {
        &[]
    } else {
        // SAFETY: JVMTI populated `pointer` with `count` valid `jfieldID` entries.
        unsafe { std::slice::from_raw_parts(pointer, count as usize) }
    };
    let mut fields = Vec::with_capacity(slice.len());
    for &field in slice {
        let mut name_ptr: *mut c_char = ptr::null_mut();
        let mut sig_ptr: *mut c_char = ptr::null_mut();
        let mut gen_ptr: *mut c_char = ptr::null_mut();
        // SAFETY: `env`, `class`, and `field` are valid.
        if unsafe { get_name(env, class, field, &mut name_ptr, &mut sig_ptr, &mut gen_ptr) }
            == JVMTI_ERROR_NONE
        {
            let name = if name_ptr.is_null() {
                String::new()
            } else {
                // SAFETY: `name_ptr` is a NUL-terminated string from JVMTI.
                unsafe { CStr::from_ptr(name_ptr) }
                    .to_string_lossy()
                    .into_owned()
            };
            let descriptor = if sig_ptr.is_null() {
                String::new()
            } else {
                // SAFETY: `sig_ptr` is a NUL-terminated string from JVMTI.
                unsafe { CStr::from_ptr(sig_ptr) }
                    .to_string_lossy()
                    .into_owned()
            };
            let mut mods = 0i32;
            // SAFETY: `env`, `class`, and `field` are valid.
            let _ = unsafe { get_mods(env, class, field, &mut mods) };
            fields.push(MemberInfo {
                name,
                descriptor,
                access_flags: (mods as u32 & 0xFFFF) as u16,
            });
        }
        // SAFETY: Pointers were allocated by JVMTI (or remain null).
        let _ = unsafe { deallocate(env, name_ptr.cast::<u8>()) };
        let _ = unsafe { deallocate(env, sig_ptr.cast::<u8>()) };
        let _ = unsafe { deallocate(env, gen_ptr.cast::<u8>()) };
    }
    // SAFETY: `pointer` was allocated by JVMTI (or is null).
    let _ = unsafe { deallocate(env, pointer.cast::<u8>()) };
    Ok(fields)
}

unsafe fn get_class_methods(env: JvmtiEnv, class: JClass) -> Result<Vec<MemberInfo>, String> {
    // SAFETY: Caller guarantees `env` is live.
    let get_methods = unsafe { jvmti_function::<GetClassMethodsFn>(env, IDX_GET_CLASS_METHODS)? };
    // SAFETY: Caller guarantees `env` is live.
    let get_name = unsafe { jvmti_function::<GetMethodNameFn>(env, IDX_GET_METHOD_NAME)? };
    // SAFETY: Caller guarantees `env` is live.
    let get_mods =
        unsafe { jvmti_function::<GetMethodModifiersFn>(env, IDX_GET_METHOD_MODIFIERS)? };

    let mut count = 0i32;
    let mut pointer: *mut JMethodId = ptr::null_mut();
    // SAFETY: `env` and `class` are valid per caller contract.
    let result = unsafe { get_methods(env, class, &mut count, &mut pointer) };
    if result != JVMTI_ERROR_NONE {
        // SAFETY: `env` is valid.
        return Err(format!("GetClassMethods failed: {}", unsafe {
            error_name(env, result)
        }));
    }
    let slice = if pointer.is_null() || count <= 0 {
        &[]
    } else {
        // SAFETY: JVMTI populated `pointer` with `count` valid `jmethodID` entries.
        unsafe { std::slice::from_raw_parts(pointer, count as usize) }
    };
    let mut methods = Vec::with_capacity(slice.len());
    for &method in slice {
        let mut name_ptr: *mut c_char = ptr::null_mut();
        let mut sig_ptr: *mut c_char = ptr::null_mut();
        let mut gen_ptr: *mut c_char = ptr::null_mut();
        // SAFETY: `env` and `method` are valid.
        if unsafe { get_name(env, method, &mut name_ptr, &mut sig_ptr, &mut gen_ptr) }
            == JVMTI_ERROR_NONE
        {
            let name = if name_ptr.is_null() {
                String::new()
            } else {
                // SAFETY: `name_ptr` is a NUL-terminated string from JVMTI.
                unsafe { CStr::from_ptr(name_ptr) }
                    .to_string_lossy()
                    .into_owned()
            };
            let descriptor = if sig_ptr.is_null() {
                String::new()
            } else {
                // SAFETY: `sig_ptr` is a NUL-terminated string from JVMTI.
                unsafe { CStr::from_ptr(sig_ptr) }
                    .to_string_lossy()
                    .into_owned()
            };
            let mut mods = 0i32;
            // SAFETY: `env` and `method` are valid.
            let _ = unsafe { get_mods(env, method, &mut mods) };
            methods.push(MemberInfo {
                name,
                descriptor,
                access_flags: (mods as u32 & 0xFFFF) as u16,
            });
        }
        // SAFETY: Pointers were allocated by JVMTI (or remain null).
        let _ = unsafe { deallocate(env, name_ptr.cast::<u8>()) };
        let _ = unsafe { deallocate(env, sig_ptr.cast::<u8>()) };
        let _ = unsafe { deallocate(env, gen_ptr.cast::<u8>()) };
    }
    // SAFETY: `pointer` was allocated by JVMTI (or is null).
    let _ = unsafe { deallocate(env, pointer.cast::<u8>()) };
    Ok(methods)
}
