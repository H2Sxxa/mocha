//! Panama FFM native → Java upcall runtime (Rust side).
//!
//! When running on Java 22+, `NativeLoader.load()` invokes
//! `FfmUpcallRuntime.init(LOADED_PATH)` which creates core upcall stubs and
//! pushes their function pointers into [`init_upcalls`] via the exported
//! `__mocha_ffm_init_upcalls` symbol.
//!
//! After initialization, `#[mocha_bind]` methods annotated with `#[ffm]` resolve
//! direct `Linker.upcallStub` function pointers on first call (or prewarm) and
//! invoke Java with **zero JNI calls** and **zero per-class bytecode generation**.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::NativeError;

/// Kind of Java member targeted by a [`BindingDescriptor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum BindingKind {
    StaticMethod = 0,
    InstanceMethod = 1,
    StaticFieldGetter = 2,
    StaticFieldSetter = 3,
    InstanceFieldGetter = 4,
    InstanceFieldSetter = 5,
    Constructor = 6,
}

/// Backend selection policy for a `#[mocha_bind]` declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingBackend {
    Auto,
    Ffm,
    FfmDynamic,
    Jni,
    Bytecode,
}

/// Read-only static metadata emitted for every `#[mocha_bind]` member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BindingDescriptor {
    pub class: &'static str,
    pub name: &'static str,
    pub descriptor: &'static str,
    pub kind: BindingKind,
    pub backend: BindingBackend,
}

// Core meta-upcall function pointer types pushed by `FfmUpcallRuntime.init`:
type RegisterMethodFn = unsafe extern "C" fn(
    err_flag: *mut u8,
    class_ptr: *const u8,
    class_len: i32,
    name_ptr: *const u8,
    name_len: i32,
    desc_ptr: *const u8,
    desc_len: i32,
    kind: i32,
    mode: i32,
) -> i64;

type HandleReleaseFn = unsafe extern "C" fn(handle: i64);
type HandleReleaseBatchFn = unsafe extern "C" fn(handles_ptr: *const u64, count: i32);
type TakeExceptionFn = unsafe extern "C" fn(
    class_buf: *mut u8,
    class_cap: i32,
    msg_buf: *mut u8,
    msg_cap: i32,
) -> i32;

// Dynamic trampoline signatures (P3):
pub type TrampolineVoidI64Fn = unsafe extern "C" fn(err_flag: *mut u8, id: i32, a: i64);
pub type TrampolineI32I64Fn = unsafe extern "C" fn(err_flag: *mut u8, id: i32, a: i64) -> i32;
pub type TrampolineI64I64Fn = unsafe extern "C" fn(err_flag: *mut u8, id: i32, a: i64) -> i64;
pub type TrampolineVoidI64I32Fn =
    unsafe extern "C" fn(err_flag: *mut u8, id: i32, a: i64, b: i32);
pub type TrampolineI32I64I32Fn =
    unsafe extern "C" fn(err_flag: *mut u8, id: i32, a: i64, b: i32) -> i32;

static REGISTER_METHOD_FN: AtomicUsize = AtomicUsize::new(0);
static HANDLE_RELEASE_FN: AtomicUsize = AtomicUsize::new(0);
static HANDLE_RELEASE_BATCH_FN: AtomicUsize = AtomicUsize::new(0);
static TAKE_EXCEPTION_FN: AtomicUsize = AtomicUsize::new(0);

static TRAMP_VOID_I64: AtomicUsize = AtomicUsize::new(0);
static TRAMP_I32_I64: AtomicUsize = AtomicUsize::new(0);
static TRAMP_I64_I64: AtomicUsize = AtomicUsize::new(0);
static TRAMP_VOID_I64_I32: AtomicUsize = AtomicUsize::new(0);
static TRAMP_I32_I64_I32: AtomicUsize = AtomicUsize::new(0);

/// Called by `FfmUpcallRuntime.init` (via `__mocha_ffm_init_upcalls`) on Java 22+
/// immediately after `System.load(...)`.
#[doc(hidden)]
pub fn init_upcalls(
    register_fn: usize,
    handle_release_fn: usize,
    handle_release_batch_fn: usize,
    take_exc_fn: usize,
    tramp_void_i64: usize,
    tramp_i32_i64: usize,
    tramp_i64_i64: usize,
    tramp_void_i64_i32: usize,
    tramp_i32_i64_i32: usize,
) {
    HANDLE_RELEASE_FN.store(handle_release_fn, Ordering::Release);
    HANDLE_RELEASE_BATCH_FN.store(handle_release_batch_fn, Ordering::Release);
    TAKE_EXCEPTION_FN.store(take_exc_fn, Ordering::Release);
    TRAMP_VOID_I64.store(tramp_void_i64, Ordering::Release);
    TRAMP_I32_I64.store(tramp_i32_i64, Ordering::Release);
    TRAMP_I64_I64.store(tramp_i64_i64, Ordering::Release);
    TRAMP_VOID_I64_I32.store(tramp_void_i64_i32, Ordering::Release);
    TRAMP_I32_I64_I32.store(tramp_i32_i64_i32, Ordering::Release);
    // Publish REGISTER_METHOD_FN last with Release so `is_ffm_available()` observes
    // all other function pointers initialized.
    REGISTER_METHOD_FN.store(register_fn, Ordering::Release);
}

/// Returns `true` if Panama FFM upcalls have been initialized by Java 22+.
#[inline]
pub fn is_ffm_available() -> bool {
    REGISTER_METHOD_FN.load(Ordering::Acquire) != 0
}

/// Registers a Java method/field/constructor and returns a direct C upcall
/// function pointer (`usize`) created by `Linker.upcallStub`.
pub fn register_direct_stub(
    class: &str,
    name: &str,
    descriptor: &str,
    kind: BindingKind,
) -> Result<usize, NativeError> {
    let reg_addr = REGISTER_METHOD_FN.load(Ordering::Acquire);
    if reg_addr == 0 {
        return Err(NativeError::unsupported_backend(
            "Panama FFM upcalls are not initialized (requires Java 22+)",
        ));
    }
    let reg_fn: RegisterMethodFn = unsafe { std::mem::transmute(reg_addr) };
    let mut err_flag: u8 = 0;
    let ptr = unsafe {
        reg_fn(
            &mut err_flag,
            class.as_ptr(),
            class.len() as i32,
            name.as_ptr(),
            name.len() as i32,
            descriptor.as_ptr(),
            descriptor.len() as i32,
            kind as i32,
            0, // mode = DirectStub
        )
    };
    if err_flag != 0 {
        return Err(take_pending_exception());
    }
    if ptr == 0 {
        return Err(NativeError::method_not_registered(class, name, descriptor));
    }
    Ok(ptr as usize)
}

/// Registers a Java method/field/constructor into the dynamic `METHODS[]` table
/// and returns its positive method ID for use with typed trampolines.
pub fn register_dynamic_method(
    class: &str,
    name: &str,
    descriptor: &str,
    kind: BindingKind,
) -> Result<i32, NativeError> {
    let reg_addr = REGISTER_METHOD_FN.load(Ordering::Acquire);
    if reg_addr == 0 {
        return Err(NativeError::unsupported_backend(
            "Panama FFM upcalls are not initialized (requires Java 22+)",
        ));
    }
    let reg_fn: RegisterMethodFn = unsafe { std::mem::transmute(reg_addr) };
    let mut err_flag: u8 = 0;
    let id = unsafe {
        reg_fn(
            &mut err_flag,
            class.as_ptr(),
            class.len() as i32,
            name.as_ptr(),
            name.len() as i32,
            descriptor.as_ptr(),
            descriptor.len() as i32,
            kind as i32,
            1, // mode = DynamicTrampoline
        )
    };
    if err_flag != 0 {
        return Err(take_pending_exception());
    }
    if id < 0 {
        return Err(NativeError::method_not_registered(class, name, descriptor));
    }
    Ok(id as i32)
}

/// Lazily resolves and caches a direct upcall stub pointer inside a static `AtomicUsize`.
#[inline]
pub fn get_or_register_direct(
    slot: &AtomicUsize,
    class: &str,
    name: &str,
    descriptor: &str,
    kind: BindingKind,
) -> Result<usize, NativeError> {
    get_or_register_direct_with(slot, class, name, || descriptor, kind)
}

/// Lazily resolves and caches a direct upcall stub pointer inside a static `AtomicUsize`.
///
/// On cache hits, `descriptor` is never evaluated, guaranteeing zero heap
/// allocations on the hot path.
#[inline]
pub fn get_or_register_direct_with<S: AsRef<str>>(
    slot: &AtomicUsize,
    class: &str,
    name: &str,
    descriptor: impl FnOnce() -> S,
    kind: BindingKind,
) -> Result<usize, NativeError> {
    let cached = slot.load(Ordering::Acquire);
    if cached != 0 {
        return Ok(cached);
    }
    let desc = descriptor();
    let addr = register_direct_stub(class, name, desc.as_ref(), kind)?;
    slot.store(addr, Ordering::Release);
    Ok(addr)
}

/// Invokes a dynamically registered `(long) -> void` method via the shared trampoline.
pub fn call_dynamic_void_i64(id: i32, a: i64) -> Result<(), NativeError> {
    let addr = TRAMP_VOID_I64.load(Ordering::Acquire);
    if addr == 0 {
        return Err(NativeError::unsupported_backend("FFM trampoline unavailable"));
    }
    let f: TrampolineVoidI64Fn = unsafe { std::mem::transmute(addr) };
    let mut err: u8 = 0;
    unsafe { f(&mut err, id, a) };
    if err != 0 {
        return Err(take_pending_exception());
    }
    Ok(())
}

/// Invokes a dynamically registered `(long) -> int` method via the shared trampoline.
pub fn call_dynamic_i32_i64(id: i32, a: i64) -> Result<i32, NativeError> {
    let addr = TRAMP_I32_I64.load(Ordering::Acquire);
    if addr == 0 {
        return Err(NativeError::unsupported_backend("FFM trampoline unavailable"));
    }
    let f: TrampolineI32I64Fn = unsafe { std::mem::transmute(addr) };
    let mut err: u8 = 0;
    let val = unsafe { f(&mut err, id, a) };
    if err != 0 {
        return Err(take_pending_exception());
    }
    Ok(val)
}

/// Invokes a dynamically registered `(long) -> long` method via the shared trampoline.
pub fn call_dynamic_i64_i64(id: i32, a: i64) -> Result<i64, NativeError> {
    let addr = TRAMP_I64_I64.load(Ordering::Acquire);
    if addr == 0 {
        return Err(NativeError::unsupported_backend("FFM trampoline unavailable"));
    }
    let f: TrampolineI64I64Fn = unsafe { std::mem::transmute(addr) };
    let mut err: u8 = 0;
    let val = unsafe { f(&mut err, id, a) };
    if err != 0 {
        return Err(take_pending_exception());
    }
    Ok(val)
}

/// Invokes a dynamically registered `(long, int) -> void` method via the shared trampoline.
pub fn call_dynamic_void_i64_i32(id: i32, a: i64, b: i32) -> Result<(), NativeError> {
    let addr = TRAMP_VOID_I64_I32.load(Ordering::Acquire);
    if addr == 0 {
        return Err(NativeError::unsupported_backend("FFM trampoline unavailable"));
    }
    let f: TrampolineVoidI64I32Fn = unsafe { std::mem::transmute(addr) };
    let mut err: u8 = 0;
    unsafe { f(&mut err, id, a, b) };
    if err != 0 {
        return Err(take_pending_exception());
    }
    Ok(())
}

/// Invokes a dynamically registered `(long, int) -> int` method via the shared trampoline.
pub fn call_dynamic_i32_i64_i32(id: i32, a: i64, b: i32) -> Result<i32, NativeError> {
    let addr = TRAMP_I32_I64_I32.load(Ordering::Acquire);
    if addr == 0 {
        return Err(NativeError::unsupported_backend("FFM trampoline unavailable"));
    }
    let f: TrampolineI32I64I32Fn = unsafe { std::mem::transmute(addr) };
    let mut err: u8 = 0;
    let val = unsafe { f(&mut err, id, a, b) };
    if err != 0 {
        return Err(take_pending_exception());
    }
    Ok(val)
}

/// Fetches and clears the pending Java `Throwable` recorded on the current thread
/// by an FFM upcall exception handler.
pub fn take_pending_exception() -> NativeError {
    let addr = TAKE_EXCEPTION_FN.load(Ordering::Acquire);
    if addr == 0 {
        return NativeError::runtime("Java exception occurred during FFM upcall");
    }
    let f: TakeExceptionFn = unsafe { std::mem::transmute(addr) };
    let mut class_buf = [0u8; 256];
    let mut msg_buf = [0u8; 1024];
    let status = unsafe {
        f(
            class_buf.as_mut_ptr(),
            class_buf.len() as i32,
            msg_buf.as_mut_ptr(),
            msg_buf.len() as i32,
        )
    };
    if status == 0 {
        return NativeError::runtime("Java exception occurred during FFM upcall");
    }
    let class_len = class_buf.iter().position(|&b| b == 0).unwrap_or(class_buf.len());
    let msg_len = msg_buf.iter().position(|&b| b == 0).unwrap_or(msg_buf.len());
    let class = String::from_utf8_lossy(&class_buf[..class_len]).into_owned();
    let message = String::from_utf8_lossy(&msg_buf[..msg_len]).into_owned();
    if class.is_empty() {
        NativeError::runtime(message)
    } else {
        NativeError::java(class, message)
    }
}

pub(crate) fn release_handle_ffm(handle: u64) {
    let addr = HANDLE_RELEASE_FN.load(Ordering::Acquire);
    if addr != 0 {
        let f: HandleReleaseFn = unsafe { std::mem::transmute(addr) };
        unsafe { f(handle as i64) };
    }
}

pub(crate) fn release_handles_batch_ffm(handles: &[u64]) {
    if handles.is_empty() {
        return;
    }
    let addr = HANDLE_RELEASE_BATCH_FN.load(Ordering::Acquire);
    if addr != 0 {
        let f: HandleReleaseBatchFn = unsafe { std::mem::transmute(addr) };
        unsafe { f(handles.as_ptr(), handles.len() as i32) };
    }
}
