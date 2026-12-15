use std::{borrow::Cow, mem::ManuallyDrop};

use jni::{
    JNIEnv,
    objects::{JByteArray, JByteBuffer, JObject, JString},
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

unsafe impl JvmType for Option<String> {
    type Raw = sys::jstring;

    const DESCRIPTOR: &'static str = "Ljava/lang/String;";
    const JAVA_VALUE_KIND: crate::__private::JavaValueKind =
        crate::__private::JavaValueKind::String;

    unsafe fn from_jvm(ctx: &mut NativeContext, raw: Self::Raw) -> Result<Self, NativeError> {
        if raw.is_null() {
            return Ok(None);
        }
        Ok(Some(unsafe { String::from_jvm(ctx, raw)? }))
    }

    fn into_jvm(self, ctx: &mut NativeContext) -> Result<Self::Raw, NativeError> {
        match self {
            Some(s) => s.into_jvm(ctx),
            None => Ok(std::ptr::null_mut()),
        }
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
    pub const CLASS_NAME: &'static str = "java/lang/Object";
    pub const DESCRIPTOR: &'static str = "Ljava/lang/Object;";

    /// Creates a null [`JvmObject`] reference.
    pub fn null() -> Self {
        Self(std::ptr::null_mut())
    }

    /// Converts a valid JNI local [`JObject`] into a [`JvmObject`] suitable for
    /// returning from a `#[mocha_native]` handler without `unsafe`.
    pub fn from_local(obj: JObject<'_>) -> Self {
        Self(obj.into_raw())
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

    /// Casts this JVM reference to a typed JVM class.
    ///
    /// This method is intended for use inside `#[mocha_class]` /
    /// `#[mocha_fn]` bodies, where it is lowered to a verifier-checked
    /// `checkcast` instruction.
    pub fn cast<T: crate::JvmClass>(self) -> T {
        let _ = self;
        ::core::unreachable!("JvmObject::cast is only valid inside #[mocha_class] / #[mocha_fn]")
    }

    /// Returns whether this JVM reference is an instance of `T`.
    ///
    /// This method is intended for use inside `#[mocha_class]` /
    /// `#[mocha_fn]` bodies, where it is lowered to `instanceof`.
    pub fn is_instance<T: crate::JvmClass>(&self) -> bool {
        let _ = self;
        ::core::unreachable!(
            "JvmObject::is_instance is only valid inside #[mocha_class] / #[mocha_fn]"
        )
    }
}

impl crate::JvmClass for JvmObject {
    const CLASS_NAME: &'static str = "java/lang/Object";
}

impl<'local> From<JObject<'local>> for JvmObject {
    fn from(obj: JObject<'local>) -> Self {
        Self::from_local(obj)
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

mod sealed {
    pub trait Sealed {}
}

/// Marker trait for Rust primitive element types whose memory layout matches a
/// JVM primitive array (`byte[]`, `short[]`, `char[]`, `int[]`, `long[]`,
/// `float[]`, `double[]`).
pub trait JniPrimitiveElem: Copy + sealed::Sealed {}

macro_rules! impl_jni_primitive_elem {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl sealed::Sealed for $ty {}
            impl JniPrimitiveElem for $ty {}
        )+
    };
}

impl_jni_primitive_elem!(u8, i8, i16, u16, i32, i64, u64, f32, f64);

/// Pins a JVM primitive array via `GetPrimitiveArrayCritical` (read-only,
/// `JNI_ABORT` on release) and passes a `&[T]` slice to `f`.
///
/// Because `env` is mutably borrowed by this function and not exposed to `f`,
/// the Rust borrow checker statically guarantees no JNI calls can occur inside
/// the critical section.
pub fn with_array_critical<T: JniPrimitiveElem, R>(
    env: &mut JNIEnv<'_>,
    array: &JObject<'_>,
    f: impl FnOnce(&[T]) -> R,
) -> Result<R, NativeError> {
    // SAFETY: `env` is borrowed mutably so `f` cannot perform JNI calls while
    // `guard` pins `array`; `CriticalArrayGuard` releases on drop even on panic.
    let guard = unsafe {
        crate::__private::CriticalArrayGuard::<T>::acquire(
            env.get_raw(),
            array.as_raw(),
            false,
        )?
    };
    Ok(f(guard.as_slice()))
}

/// Pins a JVM primitive array via `GetPrimitiveArrayCritical` (read-write,
/// commits changes on release) and passes a `&mut [T]` slice to `f`.
pub fn with_array_critical_mut<T: JniPrimitiveElem, R>(
    env: &mut JNIEnv<'_>,
    array: &JObject<'_>,
    f: impl FnOnce(&mut [T]) -> R,
) -> Result<R, NativeError> {
    let mut guard = unsafe {
        crate::__private::CriticalArrayGuard::<T>::acquire(
            env.get_raw(),
            array.as_raw(),
            true,
        )?
    };
    Ok(f(guard.as_mut_slice()))
}

/// Pins two JVM primitive arrays simultaneously (`read_array` as `&[A]` with
/// `JNI_ABORT`, `write_array` as `&mut [B]` with commit) for zero-copy
/// array-to-array transforms.
pub fn with_two_arrays_critical<A: JniPrimitiveElem, B: JniPrimitiveElem, R>(
    env: &mut JNIEnv<'_>,
    read_array: &JObject<'_>,
    write_array: &JObject<'_>,
    f: impl FnOnce(&[A], &mut [B]) -> R,
) -> Result<R, NativeError> {
    let raw_env = env.get_raw();
    let read_guard = unsafe {
        crate::__private::CriticalArrayGuard::<A>::acquire(raw_env, read_array.as_raw(), false)?
    };
    let mut write_guard = unsafe {
        crate::__private::CriticalArrayGuard::<B>::acquire(raw_env, write_array.as_raw(), true)?
    };
    Ok(f(read_guard.as_slice(), write_guard.as_mut_slice()))
}

/// Borrows a JVM `DirectByteBuffer` as a read-only `&[u8]` slice.
pub fn with_direct_buffer<R>(
    env: &JNIEnv<'_>,
    buf: &JObject<'_>,
    f: impl FnOnce(&[u8]) -> R,
) -> Result<R, NativeError> {
    if buf.is_null() {
        return Err(NativeError::java(
            "java/lang/NullPointerException",
            "DirectByteBuffer argument was null",
        ));
    }
    let jbuf = <&JByteBuffer>::from(buf);
    let ptr = env.get_direct_buffer_address(jbuf)?;
    let cap = env.get_direct_buffer_capacity(jbuf)?;
    if ptr.is_null() && cap > 0 {
        return Err(NativeError::java(
            "java/lang/IllegalArgumentException",
            "expected a direct ByteBuffer (use ByteBuffer.allocateDirect)",
        ));
    }
    let slice = if cap == 0 {
        &[]
    } else {
        // SAFETY: Valid direct buffer address and capacity returned by JNI.
        unsafe { std::slice::from_raw_parts(ptr, cap) }
    };
    Ok(f(slice))
}

/// Borrows a JVM `DirectByteBuffer` as a mutable `&mut [u8]` slice.
pub fn with_direct_buffer_mut<R>(
    env: &JNIEnv<'_>,
    buf: &JObject<'_>,
    f: impl FnOnce(&mut [u8]) -> R,
) -> Result<R, NativeError> {
    if buf.is_null() {
        return Err(NativeError::java(
            "java/lang/NullPointerException",
            "DirectByteBuffer argument was null",
        ));
    }
    let jbuf = <&JByteBuffer>::from(buf);
    let ptr = env.get_direct_buffer_address(jbuf)?;
    let cap = env.get_direct_buffer_capacity(jbuf)?;
    if ptr.is_null() && cap > 0 {
        return Err(NativeError::java(
            "java/lang/IllegalArgumentException",
            "expected a direct ByteBuffer (use ByteBuffer.allocateDirect)",
        ));
    }
    let slice = if cap == 0 {
        &mut []
    } else {
        // SAFETY: Valid direct buffer address and capacity returned by JNI.
        unsafe { std::slice::from_raw_parts_mut(ptr, cap) }
    };
    Ok(f(slice))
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
