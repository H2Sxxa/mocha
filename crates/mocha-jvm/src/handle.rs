use std::{
    marker::PhantomData,
    sync::{Mutex, OnceLock},
};

use jni::objects::{GlobalRef, JObject};

use crate::{JvmObject, NativeContext, NativeError};

/// Typed, generation-tagged handle to a JVM object (`(generation << 32) | index`).
///
/// Handle value `0` represents Java `null`.
///
/// - On Java 22+ with Panama FFM active, handles are backed by the Java-side
///   `FfmUpcallRuntime` handle table (zero JNI).
/// - On Java 8–21 (JNI fallback), handles are backed by a Rust-side `GlobalRef`
///   table with identical `(generation, index)` ABA protection.
#[repr(transparent)]
pub struct JvmHandle<T = JvmObject> {
    raw: u64,
    _marker: PhantomData<fn() -> T>,
}

impl<T> Clone for JvmHandle<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for JvmHandle<T> {}

impl<T> PartialEq for JvmHandle<T> {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}

impl<T> Eq for JvmHandle<T> {}

impl<T> std::hash::Hash for JvmHandle<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.raw.hash(state);
    }
}

impl<T> std::fmt::Debug for JvmHandle<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("JvmHandle")
            .field(&format_args!("0x{:016x}", self.raw))
            .finish()
    }
}

impl<T> Default for JvmHandle<T> {
    fn default() -> Self {
        Self::NULL
    }
}

impl<T> JvmHandle<T> {
    /// Represents a Java `null` reference.
    pub const NULL: Self = Self {
        raw: 0,
        _marker: PhantomData,
    };

    /// Wraps a raw `(generation << 32) | index` handle value.
    #[inline]
    pub const fn from_raw(raw: u64) -> Self {
        Self {
            raw,
            _marker: PhantomData,
        }
    }

    /// Returns the underlying raw 64-bit handle.
    #[inline]
    pub const fn raw(self) -> u64 {
        self.raw
    }

    /// Returns `true` if this handle is `null` (`0`).
    #[inline]
    pub const fn is_null(self) -> bool {
        self.raw == 0
    }

    /// Casts this handle to another phantom Java type tag without runtime overhead.
    #[inline]
    pub const fn cast<U>(self) -> JvmHandle<U> {
        JvmHandle {
            raw: self.raw,
            _marker: PhantomData,
        }
    }

    /// Registers a JNI local/global `JObject` and returns a handle to it.
    ///
    /// On Java 22+ when FFM upcalls are active, registers in the Java handle table
    /// only when invoked via JNI; on Java 8–21, stores a `GlobalRef` in the Rust
    /// fallback handle table.
    pub fn register_jobject(
        ctx: &mut NativeContext,
        obj: &JObject<'_>,
    ) -> Result<Self, NativeError> {
        if obj.is_null() {
            return Ok(Self::NULL);
        }
        let env = ctx.env()?;
        let global = env.new_global_ref(obj)?;
        Ok(Self::from_raw(jni_table().insert(global)))
    }

    /// Registers a `GlobalRef` directly into the JNI fallback handle table.
    #[doc(hidden)]
    pub fn from_global_ref(global: GlobalRef) -> Self {
        Self::from_raw(jni_table().insert(global))
    }

    /// Resolves this handle back to a `GlobalRef` in JNI fallback mode.
    ///
    /// Returns `Ok(None)` for `JvmHandle::NULL` and `Err(NativeError::stale_handle)`
    /// if the handle has already been released or is invalid.
    pub fn resolve_jni_ref(self) -> Result<Option<GlobalRef>, NativeError> {
        if self.raw == 0 {
            return Ok(None);
        }
        jni_table()
            .get(self.raw)
            .map(Some)
            .ok_or_else(|| NativeError::stale_handle(self.raw))
    }

    /// Releases this handle immediately in whichever backend owns it.
    pub fn release(self) {
        if self.raw == 0 {
            return;
        }
        if crate::upcall::is_ffm_available() {
            crate::upcall::release_handle_ffm(self.raw);
        } else {
            jni_table().release(self.raw);
        }
    }
}

/// Scoped owner that releases all tracked [`JvmHandle`] values in a single batch
/// when dropped.
#[derive(Default)]
pub struct HandleScope {
    handles: Vec<u64>,
}

impl HandleScope {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            handles: Vec::with_capacity(capacity),
        }
    }

    /// Tracks `handle` so it is automatically released when this scope drops.
    pub fn track<T>(&mut self, handle: JvmHandle<T>) -> JvmHandle<T> {
        if !handle.is_null() {
            self.handles.push(handle.raw());
        }
        handle
    }

    /// Releases all tracked handles immediately and empties the scope.
    pub fn clear(&mut self) {
        if self.handles.is_empty() {
            return;
        }
        if crate::upcall::is_ffm_available() {
            crate::upcall::release_handles_batch_ffm(&self.handles);
        } else {
            let table = jni_table();
            for &raw in &self.handles {
                table.release(raw);
            }
        }
        self.handles.clear();
    }
}

impl Drop for HandleScope {
    fn drop(&mut self) {
        self.clear();
    }
}

// ---------------------------------------------------------------------------
// Rust-side JNI fallback HandleTable (used on Java 8–21 when FFM is unavailable)
// ---------------------------------------------------------------------------

struct JniHandleSlot {
    generation: u32,
    value: Option<GlobalRef>,
}

struct JniHandleTable {
    inner: Mutex<JniHandleTableInner>,
}

struct JniHandleTableInner {
    slots: Vec<JniHandleSlot>,
    free_list: Vec<u32>,
}

impl JniHandleTable {
    fn new() -> Self {
        // Reserve slot 0 so valid indices start at 1 (0 is reserved for NULL).
        Self {
            inner: Mutex::new(JniHandleTableInner {
                slots: vec![JniHandleSlot {
                    generation: 0,
                    value: None,
                }],
                free_list: Vec::new(),
            }),
        }
    }

    fn insert(&self, value: GlobalRef) -> u64 {
        let Ok(mut guard) = self.inner.lock() else {
            return 0;
        };
        if let Some(idx) = guard.free_list.pop() {
            let slot = &mut guard.slots[idx as usize];
            if slot.generation == 0 {
                slot.generation = 1;
            }
            slot.value = Some(value);
            return (u64::from(slot.generation) << 32) | u64::from(idx);
        }
        let idx = guard.slots.len() as u32;
        guard.slots.push(JniHandleSlot {
            generation: 1,
            value: Some(value),
        });
        (1u64 << 32) | u64::from(idx)
    }

    fn get(&self, raw: u64) -> Option<GlobalRef> {
        let idx = (raw & 0xFFFF_FFFF) as usize;
        let generation = (raw >> 32) as u32;
        let Ok(guard) = self.inner.lock() else {
            return None;
        };
        let slot = guard.slots.get(idx)?;
        if slot.generation != generation {
            return None;
        }
        slot.value.clone()
    }

    fn release(&self, raw: u64) {
        let idx = (raw & 0xFFFF_FFFF) as usize;
        let generation = (raw >> 32) as u32;
        let Ok(mut guard) = self.inner.lock() else {
            return;
        };
        let Some(slot) = guard.slots.get_mut(idx) else {
            return;
        };
        if slot.generation == generation && slot.value.is_some() {
            slot.value = None;
            slot.generation = slot.generation.wrapping_add(1);
            if slot.generation == 0 {
                slot.generation = 1;
            }
            guard.free_list.push(idx as u32);
        }
    }
}

fn jni_table() -> &'static JniHandleTable {
    static TABLE: OnceLock<JniHandleTable> = OnceLock::new();
    TABLE.get_or_init(JniHandleTable::new)
}
