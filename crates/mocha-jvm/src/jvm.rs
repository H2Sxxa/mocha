use std::{borrow::Cow, mem::ManuallyDrop};

use jni::{
    objects::{JByteArray, JObject, JString},
    sys,
};

use crate::{NativeContext, NativeError};

/// Maps a Rust type to a JVM native-method type.
///
/// # Safety
///
/// Implementations must match the JVM ABI exactly: `Raw` must have the correct
/// size and calling convention for [`JvmType::DESCRIPTOR`].
pub unsafe trait JvmType: Sized {
    type Raw: Copy + Default;

    const DESCRIPTOR: &'static str;

    #[doc(hidden)]
    const JAVA_VALUE_KIND: crate::__private::JavaValueKind;

    /// # Safety
    ///
    /// `raw` must be a valid value of this JVM type for the current native call.
    unsafe fn from_jvm(ctx: &mut NativeContext, raw: Self::Raw) -> Result<Self, NativeError>;

    fn into_jvm(self, ctx: &mut NativeContext) -> Result<Self::Raw, NativeError>;
}

macro_rules! primitive_jvm_type {
    ($ty:ty, $raw:ty, $descriptor:literal, $kind:ident) => {
        unsafe impl JvmType for $ty {
            type Raw = $raw;

            const DESCRIPTOR: &'static str = $descriptor;
            const JAVA_VALUE_KIND: crate::__private::JavaValueKind =
                crate::__private::JavaValueKind::$kind;

            unsafe fn from_jvm(
                _ctx: &mut NativeContext,
                raw: Self::Raw,
            ) -> Result<Self, NativeError> {
                Ok(raw)
            }

            fn into_jvm(self, _ctx: &mut NativeContext) -> Result<Self::Raw, NativeError> {
                Ok(self)
            }
        }
    };
}

primitive_jvm_type!(i8, sys::jbyte, "B", Int);
primitive_jvm_type!(i16, sys::jshort, "S", Int);
primitive_jvm_type!(i32, sys::jint, "I", Int);
primitive_jvm_type!(i64, sys::jlong, "J", Long);
primitive_jvm_type!(u16, sys::jchar, "C", Int);
primitive_jvm_type!(f32, sys::jfloat, "F", Float);
primitive_jvm_type!(f64, sys::jdouble, "D", Double);

unsafe impl JvmType for bool {
    type Raw = sys::jboolean;

    const DESCRIPTOR: &'static str = "Z";
    const JAVA_VALUE_KIND: crate::__private::JavaValueKind = crate::__private::JavaValueKind::Int;

    unsafe fn from_jvm(_ctx: &mut NativeContext, raw: Self::Raw) -> Result<Self, NativeError> {
        Ok(raw != 0)
    }

    fn into_jvm(self, _ctx: &mut NativeContext) -> Result<Self::Raw, NativeError> {
        Ok(u8::from(self))
    }
}

unsafe impl JvmType for () {
    type Raw = ();

    const DESCRIPTOR: &'static str = "V";
    const JAVA_VALUE_KIND: crate::__private::JavaValueKind = crate::__private::JavaValueKind::Void;

    unsafe fn from_jvm(_ctx: &mut NativeContext, raw: Self::Raw) -> Result<Self, NativeError> {
        Ok(raw)
    }

    fn into_jvm(self, _ctx: &mut NativeContext) -> Result<Self::Raw, NativeError> {
        Ok(())
    }
}

unsafe impl JvmType for String {
    type Raw = sys::jstring;

    const DESCRIPTOR: &'static str = "Ljava/lang/String;";
    const JAVA_VALUE_KIND: crate::__private::JavaValueKind =
        crate::__private::JavaValueKind::String;

    unsafe fn from_jvm(ctx: &mut NativeContext, raw: Self::Raw) -> Result<Self, NativeError> {
        if raw.is_null() {
            return Err(NativeError::java(
                "java/lang/NullPointerException",
                "native String argument was null",
            ));
        }
        let value = unsafe { JString::from_raw(raw) };
        let mut env = ctx.env()?;
        let value = env.get_string(&value)?;
        Ok(Cow::<str>::from(&value).into_owned())
    }

    fn into_jvm(self, ctx: &mut NativeContext) -> Result<Self::Raw, NativeError> {
        let env = ctx.env()?;
        Ok(env.new_string(self)?.into_raw())
    }
}

unsafe impl JvmType for Vec<u8> {
    type Raw = sys::jbyteArray;

    const DESCRIPTOR: &'static str = "[B";
    const JAVA_VALUE_KIND: crate::__private::JavaValueKind =
        crate::__private::JavaValueKind::Object;

    unsafe fn from_jvm(ctx: &mut NativeContext, raw: Self::Raw) -> Result<Self, NativeError> {
        if raw.is_null() {
            return Err(NativeError::java(
                "java/lang/NullPointerException",
                "native byte[] argument was null",
            ));
        }
        // SAFETY: `raw` is a non-null JVM-owned `jbyteArray` local reference for the
        // current native call; `ManuallyDrop` avoids deleting the caller-owned local ref.
        let array = ManuallyDrop::new(unsafe { JByteArray::from_raw(raw) });
        let env = ctx.env()?;
        Ok(env.convert_byte_array(&*array)?)
    }

    fn into_jvm(self, ctx: &mut NativeContext) -> Result<Self::Raw, NativeError> {
        let env = ctx.env()?;
        Ok(env.byte_array_from_slice(&self)?.into_raw())
    }
}

/// Borrowed JVM object reference (`Ljava/lang/Object;`) passed to or returned
/// from a `#[mocha_native]` or `#[mocha_inject]` handler (including `this`).
///
/// Use [`JvmObject::with_jobject`] to safely inspect fields or invoke methods
/// via `JNIEnv` without deleting the JVM-owned parameter local reference.
#[derive(Clone, Copy, Debug)]
pub struct JvmObject(sys::jobject);

impl JvmObject {
    /// Creates a null [`JvmObject`] reference.
    pub fn null() -> Self {
        Self(std::ptr::null_mut())
    }

    /// Wraps a raw JNI `jobject` pointer.
    ///
    /// # Safety
    ///
    /// `raw` must be null or a valid JNI object reference for the current call.
    pub unsafe fn from_raw(raw: sys::jobject) -> Self {
        Self(raw)
    }

    /// Returns the underlying raw JNI `jobject` pointer.
    pub fn raw(&self) -> sys::jobject {
        self.0
    }

    /// Returns `true` when the reference is Java `null`.
    pub fn is_null(&self) -> bool {
        self.0.is_null()
    }

    /// Borrows this reference as a [`jni::objects::JObject`] without freeing
    /// the JVM-owned local reference on drop.
    pub fn with_jobject<R>(&self, f: impl FnOnce(&JObject<'_>) -> R) -> R {
        // SAFETY: `self.0` is a live JNI reference for the current native call,
        // and `ManuallyDrop` ensures we do not call `DeleteLocalRef` on it.
        let obj = ManuallyDrop::new(unsafe { JObject::from_raw(self.0) });
        f(&obj)
    }
}

unsafe impl JvmType for JvmObject {
    type Raw = sys::jobject;

    const DESCRIPTOR: &'static str = "Ljava/lang/Object;";
    const JAVA_VALUE_KIND: crate::__private::JavaValueKind =
        crate::__private::JavaValueKind::Object;

    unsafe fn from_jvm(_ctx: &mut NativeContext, raw: Self::Raw) -> Result<Self, NativeError> {
        Ok(Self(raw))
    }

    fn into_jvm(self, _ctx: &mut NativeContext) -> Result<Self::Raw, NativeError> {
        Ok(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::JvmType;

    #[test]
    fn maps_rust_types_to_jvm_descriptors() {
        assert_eq!(<() as JvmType>::DESCRIPTOR, "V");
        assert_eq!(<bool as JvmType>::DESCRIPTOR, "Z");
        assert_eq!(<i8 as JvmType>::DESCRIPTOR, "B");
        assert_eq!(<i16 as JvmType>::DESCRIPTOR, "S");
        assert_eq!(<i32 as JvmType>::DESCRIPTOR, "I");
        assert_eq!(<i64 as JvmType>::DESCRIPTOR, "J");
        assert_eq!(<u16 as JvmType>::DESCRIPTOR, "C");
        assert_eq!(<f32 as JvmType>::DESCRIPTOR, "F");
        assert_eq!(<f64 as JvmType>::DESCRIPTOR, "D");
        assert_eq!(
            <std::string::String as JvmType>::DESCRIPTOR,
            "Ljava/lang/String;"
        );
        assert_eq!(<Vec<u8> as JvmType>::DESCRIPTOR, "[B");
    }
}
