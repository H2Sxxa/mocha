use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock, RwLock},
};

use mocha_bytecode::ClassHierarchy;
use mocha_core::classfile::{ClassFileInfo, ClassHierarchyInfo};

#[derive(Debug, Clone)]
pub(super) struct ClassRecord {
    pub(super) loader_id: u64,
    pub(super) source: &'static str,
    pub(super) info: Option<ClassFileInfo>,
}

pub(super) struct ClassIndex {
    records: RwLock<BTreeMap<String, BTreeMap<u64, ClassRecord>>>,
}

impl ClassIndex {
    fn new() -> Self {
        Self {
            records: RwLock::new(BTreeMap::new()),
        }
    }

    fn record(&self, name: &str, loader_id: u64, info: Option<ClassFileInfo>) {
        let name = normalize(name);
        if name.is_empty() {
            return;
        }
        if let Some(info) = &info
            && let Ok(mut hierarchy) = observed_hierarchy().write()
        {
            hierarchy.insert_parts(
                info.internal_name.clone(),
                info.super_class_name.clone(),
                info.interfaces.clone(),
            );
        }
        if let Ok(mut records) = self.records.write() {
            let entry = records.entry(name).or_default().entry(loader_id);
            entry
                .and_modify(|record| {
                    if info.is_some() {
                        record.info = info.clone();
                        record.source = "hook";
                    }
                })
                .or_insert_with(|| ClassRecord {
                    loader_id,
                    source: if info.is_some() { "hook" } else { "loaded" },
                    info,
                });
        }
    }

    pub(super) fn classes(&self) -> Result<BTreeMap<String, Vec<u64>>, String> {
        let records = self
            .records
            .read()
            .map_err(|_| "class index lock was poisoned".to_string())?;
        Ok(records
            .iter()
            .map(|(name, loaders)| (name.clone(), loaders.keys().copied().collect()))
            .collect())
    }
}

static INDEX: OnceLock<ClassIndex> = OnceLock::new();
static HIERARCHY: OnceLock<Arc<RwLock<ClassHierarchy>>> = OnceLock::new();

pub(super) fn index() -> &'static ClassIndex {
    INDEX.get_or_init(ClassIndex::new)
}

pub(crate) fn observed_hierarchy() -> Arc<RwLock<ClassHierarchy>> {
    Arc::clone(HIERARCHY.get_or_init(|| Arc::new(RwLock::new(ClassHierarchy::new()))))
}

pub fn record(name: &str, loader_id: u64, info: Option<ClassFileInfo>) {
    index().record(name, loader_id, info);
}

/// Fast-path recording for non-queried class loads: updates the superclass /
/// interface hierarchy used by stack-map recomputation without parsing fields,
/// methods, or attributes.
pub fn record_hierarchy(name: &str, loader_id: u64, info: Option<ClassHierarchyInfo>) {
    if let Some(info) = info
        && let Ok(mut hierarchy) = observed_hierarchy().write()
    {
        hierarchy.insert_parts(info.internal_name, info.super_class_name, info.interfaces);
    }
    index().record(name, loader_id, None);
}

pub fn record_loaded_signature(signature: &str) {
    let name = signature
        .strip_prefix('L')
        .and_then(|signature| signature.strip_suffix(';'))
        .unwrap_or(signature);
    if name.starts_with('[') {
        return;
    }
    index().record(name, 0, None);
}

pub(super) fn lookup(name: &str, loader_id: Option<u64>) -> Vec<ClassRecord> {
    let index = index();
    let Ok(records) = index.records.read() else {
        return Vec::new();
    };
    let Some(loaders) = records.get(&normalize(name)) else {
        return Vec::new();
    };
    match loader_id {
        Some(loader_id) => loaders.get(&loader_id).cloned().into_iter().collect(),
        None => loaders.values().cloned().collect(),
    }
}

pub(super) fn normalize(name: &str) -> String {
    name.trim().replace('.', "/")
}
