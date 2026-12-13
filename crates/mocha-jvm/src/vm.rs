use std::sync::OnceLock;

use jni::{AttachGuard, JNIEnv, JavaVM, sys::JavaVM as RawJavaVM};

use crate::{NativeContext, NativeError};

static GLOBAL_VM: OnceLock<JavaVM> = OnceLock::new();

/// Process-global handle to the host JVM captured during `JNI_OnLoad`.
///
/// Allows native worker threads or detached FFM handlers to obtain a thread-local
/// [`NativeContext`] / [`JNIEnv`] on demand without passing raw `JNIEnv*` pointers
/// across threads.
#[derive(Clone, Copy)]
pub struct JavaVm(&'static JavaVM);

impl std::fmt::Debug for JavaVm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JavaVm")
            .field("raw", &self.0.get_java_vm_pointer())
            .finish()
    }
}

impl JavaVm {
    /// Captures the global `JavaVM*` from `JNI_OnLoad` (idempotent).
    ///
    /// # Safety
    ///
    /// `vm` must be a live, valid `JavaVM*` supplied by the host JVM.
    pub unsafe fn init_global(vm: *mut RawJavaVM) -> Result<Self, NativeError> {
        if let Some(existing) = GLOBAL_VM.get() {
            return Ok(Self(existing));
        }
        if vm.is_null() {
            return Err(NativeError::runtime("cannot initialize JavaVm from null pointer"));
        }
        let wrapped = unsafe { JavaVM::from_raw(vm) }?;
        let _ = GLOBAL_VM.set(wrapped);
        GLOBAL_VM
            .get()
            .map(Self)
            .ok_or_else(|| NativeError::runtime("failed to store global JavaVM"))
    }

    /// Returns the process-global [`JavaVm`] previously captured in `JNI_OnLoad`.
    pub fn global() -> Result<Self, NativeError> {
        GLOBAL_VM.get().map(Self).ok_or_else(|| {
            NativeError::runtime(
                "global JavaVm is not initialized (JNI_OnLoad has not run in this library)",
            )
        })
    }

    /// Returns the underlying raw `JavaVM*` pointer.
    pub fn raw(&self) -> *mut RawJavaVM {
        self.0.get_java_vm_pointer()
    }

    /// Attaches the current thread to the JVM (re-entrant: if already attached,
    /// returns the existing `JNIEnv` and does not detach on drop).
    pub fn attach_current_thread(&self) -> Result<AttachGuard<'static>, NativeError> {
        self.0.attach_current_thread().map_err(Into::into)
    }

    /// Permanently attaches a long-lived native worker thread to the JVM.
    ///
    /// The thread remains attached until it exits, avoiding repeated attach/detach
    /// overhead on hot worker loops.
    pub fn attach_current_thread_permanently(&self) -> Result<JNIEnv<'static>, NativeError> {
        self.0
            .attach_current_thread_permanently()
            .map_err(Into::into)
    }

    /// Runs `f` with a [`NativeContext`] bound to the current thread's `JNIEnv`.
    ///
    /// Re-entrant: if the current thread is already attached, reuses its `JNIEnv`
    /// without detaching when `f` returns.
    pub fn with_env<R>(
        &self,
        f: impl FnOnce(&mut NativeContext) -> Result<R, NativeError>,
    ) -> Result<R, NativeError> {
        let guard = self.attach_current_thread()?;
        let raw = guard.get_raw();
        let mut ctx = unsafe { NativeContext::from_raw(raw) }
            .ok_or_else(|| NativeError::runtime("AttachCurrentThread returned null JNIEnv"))?;
        f(&mut ctx)
    }
}
