//! Lock-free, zero-allocation distributed registry populated automatically at
//! library load time via platform linker init sections (`.CRT$XCU` on Windows,
//! `.init_array` on Linux, `__DATA,__mod_init_func` on macOS).
//!
//! Because [`submit`] performs only an atomic pointer CAS on a `'static` node
//! with zero heap allocation and zero mutexes, it is safe to run inside
//! Windows `DllMain` (`DLL_PROCESS_ATTACH`) and Unix shared-library constructors.

use std::{
    ptr,
    sync::atomic::{AtomicPtr, Ordering},
};

#[cfg(all(feature = "pack", not(mocha_runtime)))]
use mocha_bytecode::{ClassBuilder, JarError};

use crate::{NativeError, NativeRegistrar, NativeRegistrarFn};
#[cfg(all(feature = "pack", not(mocha_runtime)))]
use crate::{InjectHook, JvmJarBuilder, NativeManifest};

/// An item automatically registered by a `mocha-jvm` proc-macro.
#[derive(Clone, Copy)]
pub enum AutoItem {
    /// A `#[mocha_native]`, `#[mocha_inject]`, inline `native!(...)`, or
    /// `#[mocha_shared]` native method registrar.
    Native(NativeRegistrarFn),
    /// A `#[mocha_jvm_class]` builder.
    #[cfg(all(feature = "pack", not(mocha_runtime)))]
    JvmClass(fn() -> ClassBuilder),
    /// A `#[mocha_shared]` class builder parameterized by the native library name.
    #[cfg(all(feature = "pack", not(mocha_runtime)))]
    SharedClass(fn(&str) -> ClassBuilder),
    /// A `#[mocha_inject]` or `#[mocha_jvm_inject]` hook specification.
    #[cfg(all(feature = "pack", not(mocha_runtime)))]
    Inject(fn() -> InjectHook),
    /// A `#[mocha_bind]` trait that opted in to Panama FFM upcalls (`#[ffm]`).
    #[cfg(all(feature = "pack", not(mocha_runtime)))]
    UpcallBinding(&'static str),
}

/// Static intrusive linked-list node emitted by proc-macros.
pub struct RegistryNode {
    pub item: AutoItem,
    next: AtomicPtr<RegistryNode>,
}

// SAFETY: `item` is a `Copy` function pointer and `next` is an `AtomicPtr`.
unsafe impl Sync for RegistryNode {}

impl RegistryNode {
    pub const fn new(item: AutoItem) -> Self {
        Self {
            item,
            next: AtomicPtr::new(ptr::null_mut()),
        }
    }
}

static HEAD: AtomicPtr<RegistryNode> = AtomicPtr::new(ptr::null_mut());

/// Pushes a `'static` [`RegistryNode`] onto the global lock-free list.
pub fn submit(node: &'static RegistryNode) {
    let node_ptr = ptr::from_ref(node).cast_mut();
    let mut head = HEAD.load(Ordering::Relaxed);
    loop {
        node.next.store(head, Ordering::Relaxed);
        match HEAD.compare_exchange_weak(head, node_ptr, Ordering::Release, Ordering::Relaxed) {
            Ok(_) => break,
            Err(actual) => head = actual,
        }
    }
}

/// Iterates over every [`AutoItem`] registered in this binary/library.
pub fn iter() -> impl Iterator<Item = AutoItem> {
    struct Iter {
        current: *mut RegistryNode,
    }
    impl Iterator for Iter {
        type Item = AutoItem;

        fn next(&mut self) -> Option<Self::Item> {
            if self.current.is_null() {
                return None;
            }
            // SAFETY: Every pointer in the list points to a `'static RegistryNode`
            // pushed via `submit`.
            let node = unsafe { &*self.current };
            self.current = node.next.load(Ordering::Acquire);
            Some(node.item)
        }
    }
    Iter {
        current: HEAD.load(Ordering::Acquire),
    }
}

/// Returns `true` if any `#[mocha_bind]` method opted in to Panama FFM upcalls.
#[cfg(all(feature = "pack", not(mocha_runtime)))]
pub fn has_any_upcalls() -> bool {
    iter().any(|item| matches!(item, AutoItem::UpcallBinding(_)))
}

/// Returns `true` if any `#[mocha_native]`, `#[mocha_shared]`, `#[mocha_inject]`,
/// or inline `native!(...)` method is registered in this library.
#[cfg(all(feature = "pack", not(mocha_runtime)))]
pub fn has_any_natives() -> bool {
    iter().any(|item| matches!(item, AutoItem::Native(_)))
}

/// Registers every auto-discovered `#[mocha_native]`, `#[mocha_shared]`,
/// `#[mocha_inject]`, and inline `native!(...)` method into `registrar`.
pub fn register_all_natives(
    registrar: &(impl NativeRegistrar + ?Sized),
) -> Result<(), NativeError> {
    for item in iter() {
        #[allow(irrefutable_let_patterns)]
        if let AutoItem::Native(register_fn) = item {
            register_fn(&registrar)?;
        }
    }
    Ok(())
}

/// Collects every auto-discovered `#[mocha_inject]` / `#[mocha_jvm_inject]` hook.
#[cfg(all(feature = "pack", not(mocha_runtime)))]
pub fn collect_all_inject_hooks() -> Vec<InjectHook> {
    iter()
        .filter_map(|item| match item {
            AutoItem::Inject(spec_fn) => Some(spec_fn()),
            _ => None,
        })
        .collect()
}

/// Populates a [`JvmJarBuilder`] with every auto-discovered native bridge class,
/// `#[mocha_shared]` class, and `#[mocha_jvm_class]` in this crate.
#[cfg(all(feature = "pack", not(mocha_runtime)))]
pub fn build_auto_jar(mut jar: JvmJarBuilder, lib_name: &str) -> Result<JvmJarBuilder, JarError> {
    let manifest = NativeManifest::new();
    register_all_natives(&manifest).map_err(|error| JarError::Transform {
        class: "<auto-registry>".to_string(),
        message: error.to_string(),
    })?;

    // Exclude #[mocha_shared] classes from the generic native bridge manifest
    // because SharedClass emits the full class (BUF + <clinit> + getters/setters).
    let mut shared_classes = std::collections::BTreeSet::new();
    for item in iter() {
        if let AutoItem::SharedClass(build_fn) = item {
            let builder = build_fn(lib_name);
            shared_classes.insert(builder.name().replace('.', "/"));
            jar = jar.add_class(builder)?;
        }
    }

    let lib_opt = (!lib_name.is_empty()).then_some(lib_name);
    let need_loader = has_any_natives() || has_any_upcalls();
    if need_loader && let Some(lib) = lib_opt {
        jar = jar.add_class(crate::loader::build_native_loader_class(lib))?;
        if has_any_natives() {
            jar = jar
                .add_class(crate::ffm::build_ffm_binder_base_stub_class(lib))?
                .add_versioned_class(22, crate::ffm::build_ffm_binder_class(lib))?;
        }
        if has_any_upcalls() {
            jar = jar.add_ffm_upcall_runtime(lib)?;
        }
    }
    for bridge in manifest.build_bridge_classes(lib_opt) {
        if !shared_classes.contains(&bridge.name().replace('.', "/")) {
            jar = jar.add_class(bridge)?;
        }
    }

    for item in iter() {
        if let AutoItem::JvmClass(build_fn) = item {
            jar = jar.add_class(build_fn())?;
        }
    }

    Ok(jar)
}

/// Exports standard `JNI_OnLoad` + `mocha_pack_jar_v1` / `mocha_pack_free_v1`
/// using the automatic registry — eliminating manual `register_natives!`,
/// `mocha_jni_onload!`, and `mocha_pack!` boilerplate.
///
/// # Examples
/// ```ignore
/// // Fully automatic:
/// mocha_jvm::export!();
///
/// // Or append extra custom classes / resources:
/// mocha_jvm::export!(|jar, _lib| jar.add_class(mod_entry_class()));
/// ```
#[cfg(all(feature = "pack", not(mocha_runtime)))]
#[macro_export]
macro_rules! export {
    () => {
        $crate::mocha_jni_onload!(|__mocha_reg| {
            $crate::register_all_natives(__mocha_reg)
        });

        $crate::mocha_pack!(|__mocha_jar, __mocha_lib| {
            $crate::build_auto_jar(__mocha_jar, __mocha_lib)
        });
    };
    (|$jar:ident, $lib:ident| $extra:expr) => {
        $crate::mocha_jni_onload!(|__mocha_reg| {
            $crate::register_all_natives(__mocha_reg)
        });

        $crate::mocha_pack!(|$jar, $lib| {
            let $jar = $crate::build_auto_jar($jar, $lib)?;
            $extra
        });
    };
}

#[cfg(not(all(feature = "pack", not(mocha_runtime))))]
#[macro_export]
macro_rules! export {
    () => {
        $crate::mocha_jni_onload!(|__mocha_reg| {
            $crate::register_all_natives(__mocha_reg)
        });
    };
    (|$jar:ident, $lib:ident| $extra:expr) => {
        $crate::mocha_jni_onload!(|__mocha_reg| {
            $crate::register_all_natives(__mocha_reg)
        });
    };
}
