use std::sync::{Arc, OnceLock, RwLock};

use mocha_bytecode::ClassHierarchy;
use mocha_core::classfile::ClassHierarchyInfo;

static HIERARCHY: OnceLock<Arc<RwLock<ClassHierarchy>>> = OnceLock::new();

pub(crate) fn observed() -> Arc<RwLock<ClassHierarchy>> {
    Arc::clone(HIERARCHY.get_or_init(|| Arc::new(RwLock::new(ClassHierarchy::new()))))
}

/// Records superclass/interface hierarchy for `StackMapTable` recomputation,
/// skipping trivial classes that directly extend `java/lang/Object` with no
/// interfaces.
pub(crate) fn record(info: Option<ClassHierarchyInfo>) {
    if let Some(info) = info
        && needs_hierarchy_entry(info.super_class_name.as_deref(), &info.interfaces)
        && let Ok(mut hierarchy) = observed().write()
    {
        hierarchy.insert_parts(info.internal_name, info.super_class_name, info.interfaces);
    }
}

/// `ClassHierarchy` defaults unknown classes to `java/lang/Object` with no
/// interfaces, so trivial classes need no write-lock entry.
fn needs_hierarchy_entry(super_class: Option<&str>, interfaces: &[String]) -> bool {
    !interfaces.is_empty() || matches!(super_class, Some(name) if name != "java/lang/Object")
}
