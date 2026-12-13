//! High-level standalone `.jar` builder and offline AOT patcher.
//!
//! Combines `mocha_bytecode::JarBuilder` with [`NativeManifest`] and
//! [`InjectHook`] so developers can produce standard `.jar` archives (pure JVM
//! libraries, native bridge stubs, or offline-patched JARs) without needing
//! `mocha-agent` at runtime.

use std::path::Path;

use mocha_bytecode::{ClassBuilder, JarBuilder, JarError};

use crate::{InjectHook, NativeManifest, apply_inject_hooks_to_bytes, register_inject_natives};

/// High-level standalone JAR builder and offline AOT patcher.
#[derive(Debug, Clone, Default)]
pub struct JvmJarBuilder {
    inner: JarBuilder,
}

impl JvmJarBuilder {
    pub fn new() -> Self {
        Self {
            inner: JarBuilder::new(),
        }
    }

    /// Loads an existing stored `.jar` from memory for offline patching or augmentation.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, JarError> {
        Ok(Self {
            inner: JarBuilder::from_bytes(bytes)?,
        })
    }

    /// Loads an existing stored `.jar` from disk for offline patching or augmentation.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, JarError> {
        Ok(Self {
            inner: JarBuilder::open(path)?,
        })
    }

    /// Sets `Main-Class` in `META-INF/MANIFEST.MF`.
    pub fn main_class(mut self, class: impl AsRef<str>) -> Self {
        self.inner = self.inner.main_class(class);
        self
    }

    /// Adds or overrides an attribute in `META-INF/MANIFEST.MF`.
    pub fn manifest_attr(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.inner = self.inner.manifest_attr(key, value);
        self
    }

    /// Marks this JAR as a Multi-Release JAR (`Multi-Release: true`).
    pub fn multi_release(mut self) -> Self {
        self.inner = self.inner.multi_release();
        self
    }

    /// Adds a compiled `ClassBuilder` (e.g. from `#[mocha_jvm_class]` or `#[mocha_shared]`).
    pub fn add_class(mut self, class: ClassBuilder) -> Result<Self, JarError> {
        self.inner = self.inner.add_class(class)?;
        Ok(self)
    }

    /// Adds a compiled `ClassBuilder` as a Multi-Release entry under
    /// `META-INF/versions/<java_version>/<internal_name>.class` and sets
    /// `Multi-Release: true` in `META-INF/MANIFEST.MF`.
    pub fn add_versioned_class(
        mut self,
        java_version: u16,
        class: ClassBuilder,
    ) -> Result<Self, JarError> {
        self.inner = self.inner.add_versioned_class(java_version, class)?;
        Ok(self)
    }

    /// Adds raw `.class` bytes as a Multi-Release entry under
    /// `META-INF/versions/<java_version>/<internal_name>.class`.
    pub fn add_versioned_class_bytes(
        mut self,
        java_version: u16,
        internal_name: &str,
        bytes: Vec<u8>,
    ) -> Self {
        self.inner = self
            .inner
            .add_versioned_class_bytes(java_version, internal_name, bytes);
        self
    }

    /// Adds an arbitrary archive entry.
    pub fn add_entry(mut self, path: impl Into<String>, bytes: Vec<u8>) -> Self {
        self.inner = self.inner.add_entry(path, bytes);
        self
    }

    /// Adds the `FfmUpcallRuntime` class for `library_name` using Multi-Release JAR
    /// layout: a zero-FFM Java 8 base stub at the root and the full Java 22+
    /// Panama FFM runtime under `META-INF/versions/22/...`.
    pub fn add_ffm_upcall_runtime(mut self, library_name: &str) -> Result<Self, JarError> {
        self.inner = self
            .inner
            .add_class(crate::ffm_upcall::build_ffm_upcall_runtime_base_stub_class(
                library_name,
            ))?
            .add_versioned_class(
                22,
                crate::ffm_upcall::build_ffm_upcall_runtime_class(library_name),
            )?;
        Ok(self)
    }

    /// Synthesizes and adds all native bridge classes recorded in `manifest`
    /// (plus the self-extracting `NativeLoader` and Multi-Release `FfmBinder`
    /// classes when `library_name` is `Some`).
    pub fn add_native_manifest(
        mut self,
        manifest: &NativeManifest,
        library_name: Option<&str>,
    ) -> Result<Self, JarError> {
        let bridges = manifest.build_bridge_classes(library_name);
        if !bridges.is_empty()
            && let Some(lib) = library_name
        {
            self.inner = self
                .inner
                .add_class(crate::loader::build_native_loader_class(lib))?
                .add_class(crate::ffm::build_ffm_binder_base_stub_class(lib))?
                .add_versioned_class(22, crate::ffm::build_ffm_binder_class(lib))?;
        }
        for bridge in bridges {
            self.inner = self.inner.add_class(bridge)?;
        }
        Ok(self)
    }

    /// Applies `#[mocha_inject]` and `#[mocha_jvm_inject]` hooks offline to
    /// matching `.class` entries in this JAR, and automatically synthesizes
    /// any required native bridge classes (for `#[mocha_inject]` or inline
    /// `native!(...)` blocks).
    pub fn apply_inject_hooks(
        mut self,
        hooks: &[InjectHook],
        library_name: Option<&str>,
    ) -> Result<Self, JarError> {
        let manifest = NativeManifest::new();
        register_inject_natives(&manifest, hooks).map_err(|error| JarError::Transform {
            class: "<native-manifest>".to_string(),
            message: error.to_string(),
        })?;

        self.inner.transform_classes(|_name, bytes| {
            apply_inject_hooks_to_bytes(bytes, hooks)
        })?;

        self = self.add_native_manifest(&manifest, library_name)?;
        Ok(self)
    }

    /// Returns an entry's raw bytes if present.
    pub fn entry(&self, path: &str) -> Option<&[u8]> {
        self.inner.entry(path)
    }

    /// Serializes the JAR into bytes.
    pub fn build_bytes(&self) -> Result<Vec<u8>, JarError> {
        self.inner.build_bytes()
    }

    /// Writes the JAR to `path`.
    pub fn write(&self, path: impl AsRef<Path>) -> Result<(), JarError> {
        self.inner.write(path)
    }
}
