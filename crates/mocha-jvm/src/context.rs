use std::marker::PhantomData;

use jni::JNIEnv;

use crate::NativeError;

/// JNI access available to a native handler.
///
/// Handler parameters do not need to name `JNIEnv` unless they need advanced
/// JNI operations. Calling [`NativeContext::env`] borrows the current JVM
/// environment for the duration of the returned value.
pub struct NativeContext {
    raw: *mut jni::sys::JNIEnv,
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
            raw,
            _not_send: PhantomData,
        })
    }

    pub fn env(&mut self) -> Result<JNIEnv<'_>, NativeError> {
        unsafe { JNIEnv::from_raw(self.raw) }.map_err(Into::into)
    }
}
