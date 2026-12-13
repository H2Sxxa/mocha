//! Process-lifetime JNI lookup caches and bounded Java object-identity caches.
//!
//! - [`CachedClass`], [`CachedFieldId`], and [`CachedMethodId`] eliminate repeated
//!   `FindClass` / `GetFieldID` / `GetMethodID` lookups for dynamic or manual JNI
//!   code (the same primitives powering `#[mocha_bind]`).
//! - [`IdentityCache`] caches Rust-side derived data keyed by Java object identity
//!   (`System.identityHashCode` + `IsSameObject` + `GlobalRef`) with a bounded
//!   capacity to prevent unbounded retention.

use std::sync::{OnceLock, RwLock};

use jni::{
    JNIEnv,
    objects::{GlobalRef, JClass, JFieldID, JMethodID, JObject, JStaticFieldID, JStaticMethodID, JValue},
};

use crate::NativeError;

/// Process-lifetime cached `GlobalRef` to a JVM `Class`.
///
/// # Classloader Contract
///
/// - **Resolution order**: tries `JNIEnv::FindClass` first (using the current
///   native call frame's classloader), then clears any `NoClassDefFoundError`
///   and falls back to `Class.forName(dotName, false,
///   Thread.currentThread().getContextClassLoader())` so classes loaded by
///   custom mod classloaders (Fabric Knot, NeoForge ModuleLayer, etc.) resolve
///   cleanly.
/// - **Lifetime**: cached entries are **process-lifetime** (`OnceLock<GlobalRef>`).
///   Mocha does not currently support unloading or hot-reloading classes across
///   distinct classloaders for the same `#[mocha_bind]` type within a single
///   JVM process. In plugin-unload scenarios, avoid caching short-lived
///   per-plugin classes in `static CachedClass` globals.
pub struct CachedClass(OnceLock<GlobalRef>);

impl Default for CachedClass {
    fn default() -> Self {
        Self::new()
    }
}

impl CachedClass {
    pub const fn new() -> Self {
        Self(OnceLock::new())
    }

    #[inline]
    pub fn get<'a>(
        &'a self,
        env: &mut JNIEnv<'_>,
        internal_name: &str,
    ) -> Result<&'a GlobalRef, NativeError> {
        if let Some(cls) = self.0.get() {
            return Ok(cls);
        }
        let local = find_class_with_fallback(env, internal_name)?;
        let global = env.new_global_ref(&local)?;
        let _ = self.0.set(global);
        self.0
            .get()
            .ok_or_else(|| NativeError::runtime("failed to cache GlobalRef"))
    }
}

fn find_class_with_fallback<'local>(
    env: &mut JNIEnv<'local>,
    internal_name: &str,
) -> Result<JClass<'local>, NativeError> {
    if let Ok(cls) = env.find_class(internal_name) {
        return Ok(cls);
    }
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    let dot_name = env.new_string(internal_name.replace('/', "."))?;
    let thread = env
        .call_static_method(
            "java/lang/Thread",
            "currentThread",
            "()Ljava/lang/Thread;",
            &[],
        )?
        .l()?;
    let loader = env
        .call_method(
            &thread,
            "getContextClassLoader",
            "()Ljava/lang/ClassLoader;",
            &[],
        )?
        .l()?;
    if !loader.is_null() {
        let val = env.call_static_method(
            "java/lang/Class",
            "forName",
            "(Ljava/lang/String;ZLjava/lang/ClassLoader;)Ljava/lang/Class;",
            &[
                JValue::Object(&dot_name),
                JValue::Bool(0),
                JValue::Object(&loader),
            ],
        );
        if let Ok(v) = val
            && let Ok(obj) = v.l()
            && !obj.is_null()
        {
            return Ok(JClass::from(obj));
        }
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
    }
    env.find_class(internal_name).map_err(|e| {
        NativeError::java(
            "java/lang/ClassNotFoundException",
            format!("failed to find class `{internal_name}`: {e}"),
        )
    })
}

/// Process-lifetime cached `jfieldID` stored as `usize` (`Send + Sync`).
pub struct CachedFieldId(OnceLock<usize>);

impl Default for CachedFieldId {
    fn default() -> Self {
        Self::new()
    }
}

impl CachedFieldId {
    pub const fn new() -> Self {
        Self(OnceLock::new())
    }

    #[inline]
    pub fn get_instance(
        &self,
        env: &mut JNIEnv<'_>,
        cls: &JClass<'_>,
        name: &str,
        descriptor: &str,
    ) -> Result<JFieldID, NativeError> {
        self.get_instance_with(env, cls, name, || descriptor)
    }

    /// Lazily resolves and caches an instance `jfieldID`.
    ///
    /// On cache hits, `descriptor` is never evaluated, guaranteeing zero heap
    /// allocations on hot paths even for composite descriptors.
    #[inline]
    pub fn get_instance_with<S: AsRef<str>>(
        &self,
        env: &mut JNIEnv<'_>,
        cls: &JClass<'_>,
        name: &str,
        descriptor: impl FnOnce() -> S,
    ) -> Result<JFieldID, NativeError> {
        if let Some(&raw) = self.0.get() {
            // SAFETY: Cached raw `jfieldID` from `get_field_id` on the declaring class.
            return Ok(unsafe { JFieldID::from_raw(raw as jni::sys::jfieldID) });
        }
        let desc = descriptor();
        let id = env.get_field_id(cls, name, desc.as_ref())?;
        let raw = id.into_raw();
        let _ = self.0.set(raw as usize);
        Ok(unsafe { JFieldID::from_raw(raw) })
    }

    #[inline]
    pub fn get_static(
        &self,
        env: &mut JNIEnv<'_>,
        cls: &JClass<'_>,
        name: &str,
        descriptor: &str,
    ) -> Result<JStaticFieldID, NativeError> {
        self.get_static_with(env, cls, name, || descriptor)
    }

    /// Lazily resolves and caches a static `jfieldID`.
    ///
    /// On cache hits, `descriptor` is never evaluated.
    #[inline]
    pub fn get_static_with<S: AsRef<str>>(
        &self,
        env: &mut JNIEnv<'_>,
        cls: &JClass<'_>,
        name: &str,
        descriptor: impl FnOnce() -> S,
    ) -> Result<JStaticFieldID, NativeError> {
        if let Some(&raw) = self.0.get() {
            return Ok(unsafe { JStaticFieldID::from_raw(raw as jni::sys::jfieldID) });
        }
        let desc = descriptor();
        let id = env.get_static_field_id(cls, name, desc.as_ref())?;
        let raw = id.into_raw();
        let _ = self.0.set(raw as usize);
        Ok(unsafe { JStaticFieldID::from_raw(raw) })
    }
}

/// Process-lifetime cached `jmethodID` stored as `usize` (`Send + Sync`).
pub struct CachedMethodId(OnceLock<usize>);

impl Default for CachedMethodId {
    fn default() -> Self {
        Self::new()
    }
}

impl CachedMethodId {
    pub const fn new() -> Self {
        Self(OnceLock::new())
    }

    #[inline]
    pub fn get_instance(
        &self,
        env: &mut JNIEnv<'_>,
        cls: &JClass<'_>,
        name: &str,
        descriptor: &str,
    ) -> Result<JMethodID, NativeError> {
        self.get_instance_with(env, cls, name, || descriptor)
    }

    /// Lazily resolves and caches an instance `jmethodID`.
    ///
    /// On cache hits, `descriptor` is never evaluated.
    #[inline]
    pub fn get_instance_with<S: AsRef<str>>(
        &self,
        env: &mut JNIEnv<'_>,
        cls: &JClass<'_>,
        name: &str,
        descriptor: impl FnOnce() -> S,
    ) -> Result<JMethodID, NativeError> {
        if let Some(&raw) = self.0.get() {
            return Ok(unsafe { JMethodID::from_raw(raw as jni::sys::jmethodID) });
        }
        let desc = descriptor();
        let id = env.get_method_id(cls, name, desc.as_ref())?;
        let raw = id.into_raw();
        let _ = self.0.set(raw as usize);
        Ok(unsafe { JMethodID::from_raw(raw) })
    }

    #[inline]
    pub fn get_static(
        &self,
        env: &mut JNIEnv<'_>,
        cls: &JClass<'_>,
        name: &str,
        descriptor: &str,
    ) -> Result<JStaticMethodID, NativeError> {
        self.get_static_with(env, cls, name, || descriptor)
    }

    /// Lazily resolves and caches a static `jmethodID`.
    ///
    /// On cache hits, `descriptor` is never evaluated.
    #[inline]
    pub fn get_static_with<S: AsRef<str>>(
        &self,
        env: &mut JNIEnv<'_>,
        cls: &JClass<'_>,
        name: &str,
        descriptor: impl FnOnce() -> S,
    ) -> Result<JStaticMethodID, NativeError> {
        if let Some(&raw) = self.0.get() {
            return Ok(unsafe { JStaticMethodID::from_raw(raw as jni::sys::jmethodID) });
        }
        let desc = descriptor();
        let id = env.get_static_method_id(cls, name, desc.as_ref())?;
        let raw = id.into_raw();
        let _ = self.0.set(raw as usize);
        Ok(unsafe { JStaticMethodID::from_raw(raw) })
    }
}

struct IdentityEntry<V> {
    id_hash: i32,
    obj_ref: GlobalRef,
    value: V,
}

/// Bounded, thread-safe cache keyed by Java object identity
/// (`System.identityHashCode` + `JNIEnv::is_same_object`).
///
/// Designed for caching expensive native mirrors of immutable/long-lived JVM
/// objects (e.g. compiled noise stacks, BVH tables, stream handles) with FIFO
/// eviction at `max_entries` so old world/session objects are not leaked.
pub struct IdentityCache<V> {
    max_entries: usize,
    entries: OnceLock<RwLock<Vec<IdentityEntry<V>>>>,
}

impl<V> IdentityCache<V> {
    /// Creates a new `IdentityCache` with the given maximum number of entries.
    ///
    /// Const-constructible so it can be placed directly in a `static`.
    pub const fn new(max_entries: usize) -> Self {
        Self {
            max_entries,
            entries: OnceLock::new(),
        }
    }

    fn store(&self) -> &RwLock<Vec<IdentityEntry<V>>> {
        self.entries.get_or_init(|| {
            RwLock::new(Vec::with_capacity(self.max_entries.min(64)))
        })
    }

    /// Looks up `obj` by identity and returns a clone of its cached value, if present.
    pub fn get(&self, env: &mut JNIEnv<'_>, obj: &JObject<'_>) -> Result<Option<V>, NativeError>
    where
        V: Clone,
    {
        if obj.is_null() {
            return Ok(None);
        }
        let id_hash = identity_hash_code(env, obj)?;
        let guard = self.store().read().unwrap_or_else(|e| e.into_inner());
        for entry in guard.iter() {
            if entry.id_hash == id_hash
                && env
                    .is_same_object(entry.obj_ref.as_obj(), obj)
                    .unwrap_or(false)
            {
                return Ok(Some(entry.value.clone()));
            }
        }
        Ok(None)
    }

    /// Returns the cached value for `obj`, or computes and caches it via `init` on a miss.
    pub fn get_or_try_init<F>(
        &self,
        env: &mut JNIEnv<'_>,
        obj: &JObject<'_>,
        init: F,
    ) -> Result<V, NativeError>
    where
        V: Clone,
        F: FnOnce(&mut JNIEnv<'_>, &JObject<'_>) -> Result<V, NativeError>,
    {
        let id_hash = identity_hash_code(env, obj)?;
        {
            let guard = self.store().read().unwrap_or_else(|e| e.into_inner());
            for entry in guard.iter() {
                if entry.id_hash == id_hash
                    && env
                        .is_same_object(entry.obj_ref.as_obj(), obj)
                        .unwrap_or(false)
                {
                    return Ok(entry.value.clone());
                }
            }
        }

        let value = init(env, obj)?;
        if self.max_entries > 0
            && !obj.is_null()
            && let Ok(obj_ref) = env.new_global_ref(obj)
        {
            let mut guard = self.store().write().unwrap_or_else(|e| e.into_inner());
            // Re-check under write lock to avoid duplicate entries on concurrent misses.
            if !guard.iter().any(|e| {
                e.id_hash == id_hash
                    && env.is_same_object(e.obj_ref.as_obj(), obj).unwrap_or(false)
            }) {
                if guard.len() >= self.max_entries {
                    guard.remove(0);
                }
                guard.push(IdentityEntry {
                    id_hash,
                    obj_ref,
                    value: value.clone(),
                });
            }
        }
        Ok(value)
    }

    /// Removes the entry matching `obj` by identity, returning its value if present.
    pub fn remove(&self, env: &mut JNIEnv<'_>, obj: &JObject<'_>) -> Result<Option<V>, NativeError> {
        if obj.is_null() {
            return Ok(None);
        }
        let id_hash = identity_hash_code(env, obj)?;
        let mut guard = self.store().write().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = guard.iter().position(|e| {
            e.id_hash == id_hash
                && env.is_same_object(e.obj_ref.as_obj(), obj).unwrap_or(false)
        }) {
            return Ok(Some(guard.remove(pos).value));
        }
        Ok(None)
    }

    /// Drops all cached entries (and releases their `GlobalRef`s).
    pub fn clear(&self) {
        if let Some(lock) = self.entries.get() {
            let mut guard = lock.write().unwrap_or_else(|e| e.into_inner());
            guard.clear();
        }
    }

    /// Returns the current number of cached entries.
    pub fn len(&self) -> usize {
        self.entries
            .get()
            .map(|lock| lock.read().unwrap_or_else(|e| e.into_inner()).len())
            .unwrap_or(0)
    }

    /// Returns `true` if the cache holds no entries.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn identity_hash_code(env: &mut JNIEnv<'_>, obj: &JObject<'_>) -> Result<i32, NativeError> {
    static SYSTEM_CLS: CachedClass = CachedClass::new();
    static HASH_MID: CachedMethodId = CachedMethodId::new();
    let cls_ref = SYSTEM_CLS.get(env, "java/lang/System")?;
    let cls: &JClass<'_> = cls_ref.as_obj().into();
    let mid = HASH_MID.get_static(env, cls, "identityHashCode", "(Ljava/lang/Object;)I")?;
    let args = [JValue::Object(obj).as_jni()];
    let val = unsafe {
        env.call_static_method_unchecked(
            cls,
            mid,
            jni::signature::ReturnType::Primitive(jni::signature::Primitive::Int),
            &args,
        )?
    };
    Ok(val.i()?)
}
