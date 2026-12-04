use std::borrow::Cow;

use jni::{objects::JString, sys};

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

    /// # Safety
    ///
    /// `raw` must be a valid value of this JVM type for the current native call.
    unsafe fn from_jvm(ctx: &mut NativeContext, raw: Self::Raw) -> Result<Self, NativeError>;

    fn into_jvm(self, ctx: &mut NativeContext) -> Result<Self::Raw, NativeError>;
}

macro_rules! primitive_jvm_type {
    ($ty:ty, $raw:ty, $descriptor:literal) => {
        unsafe impl JvmType for $ty {
            type Raw = $raw;

            const DESCRIPTOR: &'static str = $descriptor;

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

primitive_jvm_type!(i8, sys::jbyte, "B");
primitive_jvm_type!(i16, sys::jshort, "S");
primitive_jvm_type!(i32, sys::jint, "I");
primitive_jvm_type!(i64, sys::jlong, "J");
primitive_jvm_type!(u16, sys::jchar, "C");
primitive_jvm_type!(f32, sys::jfloat, "F");
primitive_jvm_type!(f64, sys::jdouble, "D");

unsafe impl JvmType for bool {
    type Raw = sys::jboolean;

    const DESCRIPTOR: &'static str = "Z";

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
    }
}
