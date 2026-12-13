use std::marker::PhantomData;

use jni::{AttachGuard, JNIEnv};

use crate::{JavaVm, NativeError};

/// Execution context available to a native handler or native-to-Java binding call.
///
/// Supports two modes seamlessly:
/// - **JNI-attached**: created with a live `JNIEnv*` from a JNI entry point or
///   [`JavaVm::with_env`].
/// - **Detached (FFM)**: created with [`NativeContext::detached`] on Panama FFM
///   `Standard` downcalls or native worker threads, incurring zero JNI overhead
///   when only FFM upcalls are invoked. Calling [`NativeContext::env`] lazily
///   attaches to [`JavaVm::global`] on demand.
pub struct NativeContext {
    raw: Option<*mut jni::sys::JNIEnv>,
    _guard: Option<AttachGuard<'static>>,
    _not_send: PhantomData<*mut ()>,
}

impl NativeContext {
    /// # Safety
    ///
    /// `raw` must be the valid `JNIEnv` supplied by the JVM for the current
    /// native call.
    #[doc(hidden)]
    pub unsafe fn from_raw(raw: *mut jni::sys::JNIEnv) -> Option<Self> {
        if raw.is_null() {
            return None;
        }
        Some(Self {
            raw: Some(raw),
            _guard: None,
            _not_send: PhantomData,
        })
    }

    /// Creates a detached context with no active `JNIEnv*`.
    ///
    /// Used by Panama FFM `Standard` downcalls and native worker threads so pure
    /// FFM upcall paths pay zero JNI cost. Calling [`Self::env`] will lazily
    /// attach via [`JavaVm::global`].
    pub fn detached() -> Self {
        Self {
            raw: None,
            _guard: None,
            _not_send: PhantomData,
        }
    }

    /// Returns `true` if this context already holds a thread-local `JNIEnv*`.
    pub fn has_jni_env(&self) -> bool {
        self.raw.is_some()
    }

    /// Returns the process-global [`JavaVm`].
    pub fn vm(&self) -> Result<JavaVm, NativeError> {
        JavaVm::global()
    }

    /// Borrows the current thread's [`JNIEnv`], lazily attaching via
    /// [`JavaVm::global`] if this context was created in detached FFM mode.
    pub fn env(&mut self) -> Result<JNIEnv<'_>, NativeError> {
        if let Some(raw) = self.raw {
            return unsafe { JNIEnv::from_raw(raw) }.map_err(Into::into);
        }
        let guard = JavaVm::global()?.attach_current_thread()?;
        let raw = guard.get_raw();
        self.raw = Some(raw);
        self._guard = Some(guard);
        unsafe { JNIEnv::from_raw(raw) }.map_err(Into::into)
    }
}
