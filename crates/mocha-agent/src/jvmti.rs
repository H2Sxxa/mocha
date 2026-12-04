use std::{
    ffi::{CStr, c_char},
    ptr,
};

use crate::ffi::{
    AddCapabilitiesFn, AllocateFn, ClassFileLoadHook, DeallocateFn, GetClassSignatureFn,
    GetErrorNameFn, GetLoadedClassesFn, IDX_ADD_CAPABILITIES, IDX_ALLOCATE, IDX_DEALLOCATE,
    IDX_GET_CLASS_SIGNATURE, IDX_GET_ERROR_NAME, IDX_GET_LOADED_CLASSES, IDX_RETRANSFORM_CLASSES,
    IDX_SET_EVENT_CALLBACKS, IDX_SET_EVENT_NOTIFICATION_MODE, JClass, JVMTI_DISABLE, JVMTI_ENABLE,
    JVMTI_ERROR_NONE, JVMTI_ERROR_UNSUPPORTED_REDEFINITION_CLASS_ATTRIBUTE_CHANGED,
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
