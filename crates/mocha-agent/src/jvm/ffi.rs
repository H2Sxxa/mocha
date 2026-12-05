use std::{ffi::c_void, ptr};

pub const JNI_OK: i32 = 0;
pub(super) const JVMTI_VERSION_1_2: i32 = 0x3001_0200;
pub(super) const JVMTI_ERROR_NONE: i32 = 0;
pub(super) const JVMTI_ERROR_UNSUPPORTED_REDEFINITION_METHOD_ADDED: i32 = 63;
pub(super) const JVMTI_ERROR_UNSUPPORTED_REDEFINITION_SCHEMA_CHANGED: i32 = 64;
pub(super) const JVMTI_ERROR_UNSUPPORTED_REDEFINITION_HIERARCHY_CHANGED: i32 = 66;
pub(super) const JVMTI_ERROR_UNSUPPORTED_REDEFINITION_METHOD_DELETED: i32 = 67;
pub(super) const JVMTI_ERROR_UNSUPPORTED_REDEFINITION_CLASS_MODIFIERS_CHANGED: i32 = 70;
pub(super) const JVMTI_ERROR_UNSUPPORTED_REDEFINITION_METHOD_MODIFIERS_CHANGED: i32 = 71;
pub(super) const JVMTI_ERROR_UNSUPPORTED_REDEFINITION_CLASS_ATTRIBUTE_CHANGED: i32 = 72;
pub(super) const JVMTI_ERROR_NOT_AVAILABLE: i32 = 98;

pub const JVMTI_EVENT_VM_INIT: i32 = 50;
pub(super) const JVMTI_EVENT_CLASS_FILE_LOAD_HOOK: i32 = 54;
pub(super) const JVMTI_ENABLE: i32 = 1;
pub(super) const JVMTI_DISABLE: i32 = 0;

pub(super) const IDX_SET_EVENT_NOTIFICATION_MODE: usize = 1;
pub(super) const IDX_ALLOCATE: usize = 45;
pub(super) const IDX_DEALLOCATE: usize = 46;
pub(super) const IDX_GET_CLASS_SIGNATURE: usize = 47;
pub(super) const IDX_GET_CLASS_MODIFIERS: usize = 50;
pub(super) const IDX_GET_CLASS_METHODS: usize = 51;
pub(super) const IDX_GET_CLASS_FIELDS: usize = 52;
pub(super) const IDX_GET_IMPLEMENTED_INTERFACES: usize = 53;
pub(super) const IDX_GET_CLASS_LOADER: usize = 56;
pub(super) const IDX_GET_FIELD_NAME: usize = 59;
pub(super) const IDX_GET_FIELD_MODIFIERS: usize = 61;
pub(super) const IDX_GET_METHOD_NAME: usize = 63;
pub(super) const IDX_GET_METHOD_MODIFIERS: usize = 65;
pub(super) const IDX_GET_LOADED_CLASSES: usize = 77;
pub(super) const IDX_SET_EVENT_CALLBACKS: usize = 121;
pub(super) const IDX_GET_ERROR_NAME: usize = 127;
pub(super) const IDX_GET_SYSTEM_PROPERTY: usize = 130;
pub(super) const IDX_ADD_CAPABILITIES: usize = 141;
pub(super) const IDX_RETRANSFORM_CLASSES: usize = 151;

pub type JavaVm = *const JniInvokeInterface;
pub type JvmtiEnv = *const *const usize;
pub type JClass = *mut c_void;
pub type JObject = *mut c_void;
pub(super) type JFieldId = *mut c_void;
pub(super) type JMethodId = *mut c_void;
pub type JniEnv = *mut c_void;
pub type JThread = *mut c_void;

#[repr(C)]
pub struct JniInvokeInterface {
    reserved0: *mut c_void,
    reserved1: *mut c_void,
    reserved2: *mut c_void,
    destroy_java_vm: Option<unsafe extern "system" fn(*mut JavaVm) -> i32>,
    attach_current_thread:
        Option<unsafe extern "system" fn(*mut JavaVm, *mut *mut c_void, *mut c_void) -> i32>,
    detach_current_thread: Option<unsafe extern "system" fn(*mut JavaVm) -> i32>,
    get_env: Option<unsafe extern "system" fn(*mut JavaVm, *mut *mut c_void, i32) -> i32>,
    attach_current_thread_as_daemon:
        Option<unsafe extern "system" fn(*mut JavaVm, *mut *mut c_void, *mut c_void) -> i32>,
}

#[repr(C)]
pub(super) struct JvmtiCapabilities {
    pub(super) words: [u32; 4],
}

pub(super) type ClassFileLoadHook = unsafe extern "system" fn(
    JvmtiEnv,
    JniEnv,
    JClass,
    JObject,
    *const std::ffi::c_char,
    JObject,
    i32,
    *const u8,
    *mut i32,
    *mut *mut u8,
);

pub type VmInit = unsafe extern "system" fn(JvmtiEnv, JniEnv, JThread);

#[repr(C)]
pub(super) struct JvmtiEventCallbacks {
    pub(super) vm_init: Option<VmInit>,
    vm_death: usize,
    thread_start: usize,
    thread_end: usize,
    pub(super) class_file_load_hook: ClassFileLoadHook,
    rest: [usize; 30],
}

impl JvmtiEventCallbacks {
    pub(super) fn with_callbacks(
        class_file_load_hook: ClassFileLoadHook,
        vm_init: Option<VmInit>,
    ) -> Self {
        Self {
            vm_init,
            vm_death: 0,
            thread_start: 0,
            thread_end: 0,
            class_file_load_hook,
            rest: [0; 30],
        }
    }
}

pub(super) type AddCapabilitiesFn =
    unsafe extern "system" fn(JvmtiEnv, *const JvmtiCapabilities) -> i32;
pub(super) type GetLoadedClassesFn =
    unsafe extern "system" fn(JvmtiEnv, *mut i32, *mut *mut JClass) -> i32;
pub(super) type GetClassSignatureFn = unsafe extern "system" fn(
    JvmtiEnv,
    JClass,
    *mut *mut std::ffi::c_char,
    *mut *mut std::ffi::c_char,
) -> i32;
pub(super) type GetClassModifiersFn = unsafe extern "system" fn(JvmtiEnv, JClass, *mut i32) -> i32;
pub(super) type GetClassMethodsFn =
    unsafe extern "system" fn(JvmtiEnv, JClass, *mut i32, *mut *mut JMethodId) -> i32;
pub(super) type GetClassFieldsFn =
    unsafe extern "system" fn(JvmtiEnv, JClass, *mut i32, *mut *mut JFieldId) -> i32;
pub(super) type GetImplementedInterfacesFn =
    unsafe extern "system" fn(JvmtiEnv, JClass, *mut i32, *mut *mut JClass) -> i32;
pub(super) type GetClassLoaderFn = unsafe extern "system" fn(JvmtiEnv, JClass, *mut JObject) -> i32;
pub(super) type GetFieldNameFn = unsafe extern "system" fn(
    JvmtiEnv,
    JClass,
    JFieldId,
    *mut *mut std::ffi::c_char,
    *mut *mut std::ffi::c_char,
    *mut *mut std::ffi::c_char,
) -> i32;
pub(super) type GetFieldModifiersFn =
    unsafe extern "system" fn(JvmtiEnv, JClass, JFieldId, *mut i32) -> i32;
pub(super) type GetMethodNameFn = unsafe extern "system" fn(
    JvmtiEnv,
    JMethodId,
    *mut *mut std::ffi::c_char,
    *mut *mut std::ffi::c_char,
    *mut *mut std::ffi::c_char,
) -> i32;
pub(super) type GetMethodModifiersFn =
    unsafe extern "system" fn(JvmtiEnv, JMethodId, *mut i32) -> i32;
pub(super) type DeallocateFn = unsafe extern "system" fn(JvmtiEnv, *mut u8) -> i32;
pub(super) type AllocateFn = unsafe extern "system" fn(JvmtiEnv, i64, *mut *mut u8) -> i32;
pub(super) type RetransformClassesFn =
    unsafe extern "system" fn(JvmtiEnv, i32, *const JClass) -> i32;
pub(super) type GetErrorNameFn =
    unsafe extern "system" fn(JvmtiEnv, i32, *mut *mut std::ffi::c_char) -> i32;
pub(super) type GetSystemPropertyFn = unsafe extern "system" fn(
    JvmtiEnv,
    *const std::ffi::c_char,
    *mut *mut std::ffi::c_char,
) -> i32;
pub(super) type SetEventCallbacksFn =
    unsafe extern "system" fn(JvmtiEnv, *const JvmtiEventCallbacks, i32) -> i32;
pub(super) type SetEventNotificationModeFn =
    unsafe extern "system" fn(JvmtiEnv, i32, i32, JObject) -> i32;

pub(super) unsafe fn jvmti_function<T: Copy>(env: JvmtiEnv, index: usize) -> Result<T, String> {
    if env.is_null() {
        return Err("JVMTI environment is null".to_string());
    }

    let table = unsafe { *env };
    if table.is_null() {
        return Err("JVMTI function table is null".to_string());
    }
    let raw = unsafe { *table.add(index) };
    if raw == 0 {
        return Err(format!("JVMTI function at index {index} is null"));
    }

    Ok(unsafe { std::mem::transmute_copy::<usize, T>(&raw) })
}

pub unsafe fn get_jvmti_env(vm: *mut JavaVm) -> Result<JvmtiEnv, String> {
    let java_vm = unsafe { *vm };
    if java_vm.is_null() {
        return Err("JavaVM is null".to_string());
    }

    let interface = unsafe { &*java_vm };
    let get_env = interface
        .get_env
        .ok_or_else(|| "JavaVM.GetEnv is null".to_string())?;

    let mut environment: *mut c_void = ptr::null_mut();
    let result = unsafe { get_env(vm, &mut environment, JVMTI_VERSION_1_2) };
    if result != JNI_OK {
        return Err(format!("JavaVM.GetEnv failed with {result}"));
    }
    if environment.is_null() {
        return Err("JavaVM.GetEnv returned a null JVMTI environment".to_string());
    }

    Ok(environment as JvmtiEnv)
}
