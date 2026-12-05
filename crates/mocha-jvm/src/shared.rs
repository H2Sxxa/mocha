use std::sync::atomic::{AtomicI32, AtomicI64, AtomicU8, AtomicU32, AtomicU64, Ordering};

use jni::{
    JNIEnv,
    objects::{JObject, JValue},
};

use crate::NativeError;

/// Lock-free, zero-JNI shared memory region accessible from both Rust (via
/// atomic loads/stores) and JVM bytecode (via a native-endian `DirectByteBuffer`).
///
/// Backing storage is 8-byte aligned and process-lifetime (`'static`), so the
/// pointer exposed to `NewDirectByteBuffer` can never dangle.
#[derive(Clone, Copy, Debug)]
pub struct SharedState {
    words: &'static [AtomicU64],
    byte_len: usize,
}

impl SharedState {
    /// Allocates a zero-initialized, 8-byte-aligned shared memory region of at
    /// least `byte_len` bytes.
    pub fn new(byte_len: usize) -> Self {
        let word_count = byte_len.max(8).div_ceil(8);
        let boxed = (0..word_count)
            .map(|_| AtomicU64::new(0))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let words: &'static [AtomicU64] = Box::leak(boxed);
        Self {
            words,
            byte_len: word_count * 8,
        }
    }

    /// Total byte capacity of the backing buffer.
    pub fn byte_len(&self) -> usize {
        self.byte_len
    }

    /// Raw pointer to the start of the backing memory.
    pub fn as_ptr(&self) -> *mut u8 {
        self.words.as_ptr() as *mut u8
    }

    /// Wraps this shared memory region in a `java.nio.ByteBuffer` configured
    /// with `ByteOrder.nativeOrder()` so JVM and Rust read identical values.
    pub fn to_java_buffer<'local>(
        &self,
        env: &mut JNIEnv<'local>,
    ) -> Result<JObject<'local>, NativeError> {
        // SAFETY: `self.words` is `'static`, 8-byte aligned, and `self.byte_len`
        // bytes long, so the pointer remains valid for the entire JVM lifetime.
        let buffer = unsafe { env.new_direct_byte_buffer(self.as_ptr(), self.byte_len) }?;
        let native_order = env
            .call_static_method(
                "java/nio/ByteOrder",
                "nativeOrder",
                "()Ljava/nio/ByteOrder;",
                &[],
            )?
            .l()?;
        let ordered = env
            .call_method(
                &buffer,
                "order",
                "(Ljava/nio/ByteOrder;)Ljava/nio/ByteBuffer;",
                &[JValue::Object(&native_order)],
            )?
            .l()?;
        Ok(ordered)
    }

    pub fn get_bool(&self, offset: usize) -> bool {
        self.atomic_u8(offset).load(Ordering::Acquire) != 0
    }

    pub fn set_bool(&self, offset: usize, value: bool) {
        self.atomic_u8(offset)
            .store(u8::from(value), Ordering::Release);
    }

    pub fn get_i32(&self, offset: usize) -> i32 {
        self.atomic_i32(offset).load(Ordering::Acquire)
    }

    pub fn set_i32(&self, offset: usize, value: i32) {
        self.atomic_i32(offset).store(value, Ordering::Release);
    }

    pub fn get_f32(&self, offset: usize) -> f32 {
        f32::from_bits(self.atomic_u32(offset).load(Ordering::Acquire))
    }

    pub fn set_f32(&self, offset: usize, value: f32) {
        self.atomic_u32(offset)
            .store(value.to_bits(), Ordering::Release);
    }

    pub fn get_i64(&self, offset: usize) -> i64 {
        self.atomic_i64(offset).load(Ordering::Acquire)
    }

    pub fn set_i64(&self, offset: usize, value: i64) {
        self.atomic_i64(offset).store(value, Ordering::Release);
    }

    pub fn get_f64(&self, offset: usize) -> f64 {
        f64::from_bits(self.atomic_u64(offset).load(Ordering::Acquire))
    }

    pub fn set_f64(&self, offset: usize, value: f64) {
        self.atomic_u64(offset)
            .store(value.to_bits(), Ordering::Release);
    }

    fn atomic_u8(&self, offset: usize) -> &AtomicU8 {
        assert!(
            offset < self.byte_len,
            "SharedState u8 offset {offset} out of bounds (len {})",
            self.byte_len
        );
        // SAFETY: `offset < self.byte_len` and `AtomicU8` has alignment 1.
        unsafe { &*(self.as_ptr().add(offset) as *const AtomicU8) }
    }

    fn atomic_i32(&self, offset: usize) -> &AtomicI32 {
        assert!(
            offset + 4 <= self.byte_len && offset.is_multiple_of(4),
            "SharedState i32 offset {offset} must be 4-byte aligned within len {}",
            self.byte_len
        );
        // SAFETY: `self.as_ptr()` is 8-byte aligned, `offset` is 4-byte aligned, and in bounds.
        unsafe { &*(self.as_ptr().add(offset) as *const AtomicI32) }
    }

    fn atomic_u32(&self, offset: usize) -> &AtomicU32 {
        assert!(
            offset + 4 <= self.byte_len && offset.is_multiple_of(4),
            "SharedState f32 offset {offset} must be 4-byte aligned within len {}",
            self.byte_len
        );
        // SAFETY: `self.as_ptr()` is 8-byte aligned, `offset` is 4-byte aligned, and in bounds.
        unsafe { &*(self.as_ptr().add(offset) as *const AtomicU32) }
    }

    fn atomic_i64(&self, offset: usize) -> &AtomicI64 {
        assert!(
            offset + 8 <= self.byte_len && offset.is_multiple_of(8),
            "SharedState i64 offset {offset} must be 8-byte aligned within len {}",
            self.byte_len
        );
        // SAFETY: `self.as_ptr()` is 8-byte aligned, `offset` is 8-byte aligned, and in bounds.
        unsafe { &*(self.as_ptr().add(offset) as *const AtomicI64) }
    }

    fn atomic_u64(&self, offset: usize) -> &AtomicU64 {
        assert!(
            offset + 8 <= self.byte_len && offset.is_multiple_of(8),
            "SharedState f64 offset {offset} must be 8-byte aligned within len {}",
            self.byte_len
        );
        // SAFETY: `self.as_ptr()` is 8-byte aligned, `offset` is 8-byte aligned, and in bounds.
        unsafe { &*(self.as_ptr().add(offset) as *const AtomicU64) }
    }
}

/// Internal JNI thunk helper invoked by `#[mocha_shared]`'s `<clinit>` native binder.
///
/// # Safety
///
/// `raw_env` must be a valid `JNIEnv` pointer supplied by the JVM.
#[doc(hidden)]
pub unsafe fn bind_shared_state_thunk(
    raw_env: *mut jni::sys::JNIEnv,
    state: SharedState,
) -> jni::sys::jobject {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: Caller guarantees `raw_env` is a live JNIEnv for the current thread.
        let mut env = unsafe { JNIEnv::from_raw(raw_env) }.map_err(NativeError::from)?;
        let buffer = state.to_java_buffer(&mut env)?;
        Ok::<_, NativeError>(buffer.into_raw())
    }));
    match result {
        Ok(Ok(raw)) => raw,
        Ok(Err(error)) => {
            // SAFETY: `raw_env` is valid for throwing the Java exception.
            unsafe { crate::__private::throw(raw_env, &error) };
            std::ptr::null_mut()
        }
        Err(payload) => {
            let error = crate::__private::panic_error(payload);
            // SAFETY: `raw_env` is valid for throwing the Java exception.
            unsafe { crate::__private::throw(raw_env, &error) };
            std::ptr::null_mut()
        }
    }
}
