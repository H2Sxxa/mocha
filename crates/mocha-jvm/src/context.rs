use std::cell::Cell;
use std::marker::PhantomData;

use jni::{AttachGuard, JNIEnv};

use crate::{JavaVm, NativeError};

thread_local! {
    static NEXT_SCOPE_ID: Cell<u64> = const { Cell::new(0) };
    static ACTIVE_SCOPED_ENV: Cell<(*mut jni::sys::JNIEnv, u64)> =
        const { Cell::new((std::ptr::null_mut(), 0)) };
}

struct ScopedEnvGuard {
    prev: (*mut jni::sys::JNIEnv, u64),
}

impl Drop for ScopedEnvGuard {
    fn drop(&mut self) {
        ACTIVE_SCOPED_ENV.with(|slot| slot.set(self.prev));
    }
}

enum ContextBacking {
    Detached,
    Raw(*mut jni::sys::JNIEnv),
    Attached {
        raw: *mut jni::sys::JNIEnv,
        _guard: AttachGuard<'static>,
    },
    Scoped(u64),
}

/// Execution context available to a native handler or native-to-Java binding call.
///
/// Supports two modes seamlessly:
/// - **JNI-attached**: created with a live `JNIEnv*` from a JNI entry point,
///   [`NativeContext::with_env`], or [`JavaVm::with_env`].
/// - **Detached (FFM)**: created with [`NativeContext::detached`] on Panama FFM
///   `Standard` downcalls or native worker threads, incurring zero JNI overhead
///   when only FFM upcalls are invoked. Calling [`NativeContext::env`] lazily
///   attaches to [`JavaVm::global`] on demand.
pub struct NativeContext {
    backing: ContextBacking,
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
            backing: ContextBacking::Raw(raw),
            _not_send: PhantomData,
        })
    }

    /// Runs `f` with a [`NativeContext`] that safely reuses the caller's live
    /// [`JNIEnv`] for the duration of the closure.
    ///
    /// Prefer this entry point when you already hold `&mut JNIEnv` (for example
    /// in a custom JNI function or callback) and need to call `#[mocha_bind]`
    /// APIs or other [`NativeContext`]-taking helpers without manually checking
    /// `is_ffm_available()`, re-attaching via [`JavaVm::global`], or using
    /// `unsafe` [`NativeContext::from_raw`].
    ///
    /// If the passed `&mut NativeContext` is swapped out of the closure (e.g.
    /// via `std::mem::swap`), any subsequent [`Self::env`] call outside the
    /// active scope fails safely with [`NativeError`] instead of dereferencing
    /// a stale `JNIEnv*`.
    pub fn with_env<R>(
        env: &mut JNIEnv<'_>,
        f: impl FnOnce(&mut NativeContext) -> R,
    ) -> R {
        let scope_id = NEXT_SCOPE_ID.with(|next| {
            let mut id = next.get().wrapping_add(1);
            if id == 0 {
                id = 1;
            }
            next.set(id);
            id
        });
        let prev = ACTIVE_SCOPED_ENV.with(|slot| slot.replace((env.get_raw(), scope_id)));
        let _guard = ScopedEnvGuard { prev };
        let mut ctx = Self {
            backing: ContextBacking::Scoped(scope_id),
            _not_send: PhantomData,
        };
        f(&mut ctx)
    }

    /// Creates a detached context with no active `JNIEnv*`.
    ///
    /// Used by Panama FFM `Standard` downcalls and native worker threads so pure
    /// FFM upcall paths pay zero JNI cost. Calling [`Self::env`] will lazily
    /// attach via [`JavaVm::global`].
    pub fn detached() -> Self {
        Self {
            backing: ContextBacking::Detached,
            _not_send: PhantomData,
        }
    }

    /// Returns `true` if this context already holds a thread-local `JNIEnv*`.
    pub fn has_jni_env(&self) -> bool {
        match self.backing {
            ContextBacking::Detached => false,
            ContextBacking::Raw(_) | ContextBacking::Attached { .. } => true,
            ContextBacking::Scoped(id) => ACTIVE_SCOPED_ENV.with(|slot| {
                let (raw, active_id) = slot.get();
                active_id == id && !raw.is_null()
            }),
        }
    }

    /// Returns the process-global [`JavaVm`].
    pub fn vm(&self) -> Result<JavaVm, NativeError> {
        JavaVm::global()
    }

    /// Borrows the current thread's [`JNIEnv`], lazily attaching via
    /// [`JavaVm::global`] if this context was created in detached FFM mode.
    pub fn env(&mut self) -> Result<JNIEnv<'_>, NativeError> {
        match self.backing {
            ContextBacking::Raw(raw) | ContextBacking::Attached { raw, .. } => {
                // SAFETY: `raw` is a live thread-local `JNIEnv*` owned by the
                // current JNI frame or kept alive by `_guard`.
                unsafe { JNIEnv::from_raw(raw) }.map_err(Into::into)
            }
            ContextBacking::Scoped(id) => {
                let raw = ACTIVE_SCOPED_ENV.with(|slot| {
                    let (raw, active_id) = slot.get();
                    if active_id == id && !raw.is_null() {
                        Some(raw)
                    } else {
                        None
                    }
                });
                let Some(raw) = raw else {
                    return Err(NativeError::runtime(
                        "NativeContext created by `NativeContext::with_env` cannot be used outside its active scope",
                    ));
                };
                // SAFETY: `raw` is the live `JNIEnv*` exclusively borrowed by the
                // active `NativeContext::with_env` frame on this thread.
                unsafe { JNIEnv::from_raw(raw) }.map_err(Into::into)
            }
            ContextBacking::Detached => {
                let guard = JavaVm::global()?.attach_current_thread()?;
                let raw = guard.get_raw();
                self.backing = ContextBacking::Attached { raw, _guard: guard };
                // SAFETY: `raw` is valid for the lifetime of `_guard` stored in `self`.
                unsafe { JNIEnv::from_raw(raw) }.map_err(Into::into)
            }
        }
    }
}
