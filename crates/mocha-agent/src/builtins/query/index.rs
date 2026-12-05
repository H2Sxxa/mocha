use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{Arc, Mutex, OnceLock, RwLock},
};

use mocha_bytecode::ClassHierarchy;
use mocha_core::classfile::{ClassFileInfo, ClassHierarchyInfo};

const MAX_CACHED_CLASSES: usize = 256;

#[derive(Debug, Clone)]
pub(super) struct ClassRecord {
    pub(super) loader_id: u64,
    pub(super) source: &'static str,
    pub(super) info: Option<ClassFileInfo>,
}

/// Fixed-capacity LRU cache of JVMTI-inspected class metadata.
///
/// Metadata is populated lazily on `mocha/query` misses and invalidated when a
/// class is transformed, keeping memory strictly bounded with zero hook-time
/// parsing overhead.
struct BoundedClassCache {
    entries: HashMap<String, Vec<ClassRecord>>,
    order: VecDeque<String>,
}

impl BoundedClassCache {
    fn new() -> Self {
        Self {
            entries: HashMap::with_capacity(MAX_CACHED_CLASSES),
            order: VecDeque::with_capacity(MAX_CACHED_CLASSES),
        }
    }

    fn get(&mut self, name: &str) -> Option<Vec<ClassRecord>> {
        let records = self.entries.get(name)?.clone();
        self.touch(name);
        Some(records)
    }

    fn insert(&mut self, name: String, records: Vec<ClassRecord>) {
        if self.entries.contains_key(&name) {
            self.entries.insert(name.clone(), records);
            self.touch(&name);
            return;
        }
        if self.entries.len() >= MAX_CACHED_CLASSES
            && let Some(evicted) = self.order.pop_front()
        {
            self.entries.remove(&evicted);
        }
        self.order.push_back(name.clone());
        self.entries.insert(name, records);
    }

    fn invalidate(&mut self, name: &str) {
        if self.entries.remove(name).is_some() {
            self.order.retain(|key| key != name);
        }
    }

    fn touch(&mut self, name: &str) {
        self.order.retain(|key| key != name);
        self.order.push_back(name.to_string());
    }
}

static CACHE: OnceLock<Mutex<BoundedClassCache>> = OnceLock::new();
static HIERARCHY: OnceLock<Arc<RwLock<ClassHierarchy>>> = OnceLock::new();

fn cache() -> &'static Mutex<BoundedClassCache> {
    CACHE.get_or_init(|| Mutex::new(BoundedClassCache::new()))
}

pub(crate) fn observed_hierarchy() -> Arc<RwLock<ClassHierarchy>> {
    Arc::clone(HIERARCHY.get_or_init(|| Arc::new(RwLock::new(ClassHierarchy::new()))))
}

/// Evicts a single class entry from the bounded `mocha/query` cache after its
/// bytecode has been transformed.
pub fn invalidate(name: &str) {
    let normalized = normalize(name);
    if normalized.is_empty() {
        return;
    }
    if let Ok(mut guard) = cache().lock() {
        guard.invalidate(&normalized);
    }
}

/// Records superclass/interface hierarchy for `StackMapTable` recomputation,
/// skipping trivial classes that directly extend `java/lang/Object` with no
/// interfaces.
pub fn record_hierarchy(info: Option<ClassHierarchyInfo>) {
    if let Some(info) = info
        && needs_hierarchy_entry(info.super_class_name.as_deref(), &info.interfaces)
        && let Ok(mut hierarchy) = observed_hierarchy().write()
    {
        hierarchy.insert_parts(info.internal_name, info.super_class_name, info.interfaces);
    }
}

/// `ClassHierarchy` defaults unknown classes to `java/lang/Object` with no
/// interfaces, so trivial classes need no write-lock entry.
fn needs_hierarchy_entry(super_class: Option<&str>, interfaces: &[String]) -> bool {
    !interfaces.is_empty() || matches!(super_class, Some(name) if name != "java/lang/Object")
}

pub(super) fn classes() -> Result<BTreeMap<String, Vec<u64>>, String> {
    let Some(jvmti) = crate::state::primary_jvmti() else {
        return Ok(BTreeMap::new());
    };
    // SAFETY: `jvmti` is the live primary `JvmtiEnv` recorded during agent setup.
    let loaded = unsafe { crate::jvmti::get_loaded_classes(jvmti) }?;
    let mut map: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    for &class in loaded.as_slice() {
        // SAFETY: `jvmti` is live and `class` comes from `loaded`.
        let Ok(signature) = (unsafe { crate::jvmti::get_class_signature(jvmti, class) }) else {
            continue;
        };
        let Some(name) = signature_to_internal_name(&signature) else {
            continue;
        };
        // SAFETY: `jvmti` is live and `class` comes from `loaded`.
        let loader_id = unsafe { crate::jvmti::get_class_loader_id(jvmti, class) }.unwrap_or(0);
        let loaders = map.entry(name).or_default();
        if !loaders.contains(&loader_id) {
            loaders.push(loader_id);
        }
    }
    for loaders in map.values_mut() {
        loaders.sort_unstable();
    }
    Ok(map)
}

pub(super) fn lookup(name: &str, loader_id: Option<u64>) -> Vec<ClassRecord> {
    let normalized = normalize(name);
    if normalized.is_empty() {
        return Vec::new();
    }

    let records = if let Ok(mut guard) = cache().lock()
        && let Some(hit) = guard.get(&normalized)
    {
        hit
    } else {
        let fetched = inspect_loaded_class(&normalized);
        if !fetched.is_empty()
            && let Ok(mut guard) = cache().lock()
        {
            guard.insert(normalized, fetched.clone());
        }
        fetched
    };

    let mut matched: Vec<ClassRecord> = match loader_id {
        Some(target_loader) => records
            .into_iter()
            .filter(|record| record.loader_id == target_loader)
            .collect(),
        None => records,
    };
    matched.sort_by_key(|record| record.loader_id);
    matched
}

fn inspect_loaded_class(internal_name: &str) -> Vec<ClassRecord> {
    let Some(jvmti) = crate::state::primary_jvmti() else {
        return Vec::new();
    };
    // SAFETY: `jvmti` is the live primary `JvmtiEnv` recorded during agent setup.
    let Ok(loaded) = (unsafe { crate::jvmti::get_loaded_classes(jvmti) }) else {
        return Vec::new();
    };
    let target_signature = format!("L{internal_name};");
    let super_class_name = (internal_name != "java/lang/Object").then(|| "java/lang/Object".to_string());
    let mut records = Vec::new();
    for &class in loaded.as_slice() {
        // SAFETY: `jvmti` is live and `class` comes from `loaded`.
        let Ok(signature) = (unsafe { crate::jvmti::get_class_signature(jvmti, class) }) else {
            continue;
        };
        if signature != target_signature {
            continue;
        }
        // SAFETY: `jvmti` is live and `class` comes from `loaded`.
        let loader_id = unsafe { crate::jvmti::get_class_loader_id(jvmti, class) }.unwrap_or(0);
        // SAFETY: `jvmti` is live and `class` comes from `loaded`.
        let info = unsafe {
            crate::jvmti::inspect_class_info(
                jvmti,
                class,
                internal_name.to_string(),
                super_class_name.clone(),
            )
        }
        .ok();
        records.push(ClassRecord {
            loader_id,
            source: "jvmti",
            info,
        });
    }
    records
}

fn signature_to_internal_name(signature: &str) -> Option<String> {
    let name = signature
        .strip_prefix('L')
        .and_then(|signature| signature.strip_suffix(';'))
        .unwrap_or(signature);
    if name.starts_with('[') {
        return None;
    }
    let normalized = normalize(name);
    (!normalized.is_empty()).then_some(normalized)
}

pub(super) fn normalize(name: &str) -> String {
    name.trim().replace('.', "/")
}
