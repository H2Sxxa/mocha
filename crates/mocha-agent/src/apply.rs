use std::{
    collections::{BTreeSet, HashMap},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use mocha_core::model::PatchPackage;

use crate::{
    bootstrap::AgentReport,
    error::{AgentError, AgentResult},
    ffi::{JClass, JavaVm, JvmtiEnv},
    hook, jvmti, native, pipeline, plugin, provision,
};

static LAST_TARGETS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
static LAST_OPEN_TARGETS: AtomicBool = AtomicBool::new(false);

/// Applies a validated [`PatchPackage`] to the target JVM: prepares engines,
/// defines provisioned classes, binds declared native methods, configures the
/// `ClassFileLoadHook`, and retransforms matching loaded classes.
///
/// # Safety
///
/// `vm` and `jvmti` must be valid, live JVM/JVMTI handles for the current thread.
pub(crate) unsafe fn apply_package(
    vm: *mut JavaVm,
    jvmti: JvmtiEnv,
    package: &PatchPackage,
    persistent: bool,
    allow_missing: bool,
) -> AgentResult<AgentReport> {
    plugin::set_java_vm(vm)?;
    let registry = plugin::registry()?;
    let pipeline = Arc::new(pipeline::Pipeline::prepare(vm, package, &registry)?);
    let target_names = pipeline.target_names().clone();
    let mut provisions = pipeline.provisions().to_vec();
    provisions.extend(native::synthesize_unprovisioned(&provisions)?);

    if target_names.is_empty() && !pipeline.open_targets() && provisions.is_empty() {
        return Ok(AgentReport {
            applied: Vec::new(),
            message: "no stages or class replacements to apply".to_string(),
        });
    }

    // SAFETY: `jvmti` is a valid live JVMTI environment on the current thread.
    let loaded = unsafe { jvmti::get_loaded_classes(jvmti) }?;
    let mut cached_index: Option<HashMap<String, Option<JClass>>> = None;

    let defined = if provisions.is_empty() {
        Vec::new()
    } else {
        // SAFETY: `jvmti` and `loaded` are valid for the current call.
        let index = unsafe { get_or_build_loaded_index(jvmti, &loaded, &mut cached_index) }?;
        // SAFETY: `vm` is valid and `index` holds live local `jclass` references from `loaded`.
        unsafe { provision::define_classes(vm, index, &provisions) }?
    };
    let defined_count = defined.iter().filter(|class| class.newly_defined).count();
    // SAFETY: `vm` is valid and `defined` holds live provisioned class references.
    let bound = unsafe { native::bind_provisioned(vm, &defined, &provisions) }?;

    hook::configure(Some(pipeline.clone()))?;

    let retransform = unsafe {
        resolve_retransform_targets(
            jvmti,
            &loaded,
            &mut cached_index,
            &target_names,
            pipeline.open_targets(),
            allow_missing,
        )
    }?;

    // SAFETY: `jvmti` is valid; hook is enabled for retransformation and disabled
    // afterwards when running in non-persistent attach mode.
    unsafe { hook::set_enabled(jvmti, true) }?;
    let retransform_result = if retransform.is_empty() {
        Ok(())
    } else {
        // SAFETY: `jvmti` is valid and every entry in `retransform` comes from `loaded`.
        unsafe { jvmti::retransform_classes(jvmti, &retransform) }
    };
    let transform_error = hook::take_error();
    let disable_result = if persistent {
        Ok(())
    } else {
        // SAFETY: `jvmti` is valid.
        unsafe { hook::set_enabled(jvmti, false) }
    };

    if let Some(detail) = transform_error {
        return Err(AgentError::TransformFailed { detail });
    }
    retransform_result?;
    disable_result?;
    if !persistent && !retransform.is_empty() && hook::hits() == 0 {
        return Err(AgentError::RetransformMissed);
    }

    record_applied_targets(&target_names, pipeline.open_targets());

    let mut applied = defined
        .iter()
        .map(|class| class.name.clone())
        .collect::<Vec<_>>();
    applied.extend(target_names);
    let message = format_apply_message(
        &pipeline,
        package,
        persistent,
        defined_count,
        bound,
        retransform.len(),
    );

    Ok(AgentReport { applied, message })
}

/// Computes the exact list of loaded `jclass` handles that must be passed to
/// `RetransformClasses`, combining targets from the previous apply (so removed
/// targets are restored) with targets from the current package.
///
/// # Safety
///
/// `jvmti` must be valid and `loaded` must contain live `jclass` references.
unsafe fn resolve_retransform_targets(
    jvmti: JvmtiEnv,
    loaded: &jvmti::LoadedClasses,
    cached_index: &mut Option<HashMap<String, Option<JClass>>>,
    target_names: &BTreeSet<String>,
    current_open: bool,
    allow_missing: bool,
) -> AgentResult<Vec<JClass>> {
    let previous_targets = LAST_TARGETS
        .lock()
        .map(|targets| targets.clone())
        .unwrap_or_default();
    let previous_open = LAST_OPEN_TARGETS.load(Ordering::SeqCst);

    if previous_open || current_open {
        return Ok(loaded.as_slice().to_vec());
    }

    let mut retransform_names = previous_targets;
    retransform_names.extend(target_names.iter().cloned());
    if retransform_names.is_empty() {
        return Ok(Vec::new());
    }

    // SAFETY: `jvmti` and `loaded` are valid for the current call.
    let loaded_index = unsafe { get_or_build_loaded_index(jvmti, loaded, cached_index) }?;
    let mut retransform = Vec::new();
    for name in &retransform_names {
        match loaded_index.get(&format!("L{name};")) {
            Some(Some(class)) => retransform.push(*class),
            Some(None) => {
                return Err(AgentError::ClassAmbiguous {
                    class: name.replace('/', "."),
                });
            }
            None if allow_missing || !target_names.contains(name) => {}
            None => {
                return Err(AgentError::ClassNotLoaded {
                    class: name.replace('/', "."),
                });
            }
        }
    }
    Ok(retransform)
}

fn record_applied_targets(target_names: &BTreeSet<String>, current_open: bool) {
    if let Ok(mut targets) = LAST_TARGETS.lock() {
        *targets = target_names.clone();
    }
    LAST_OPEN_TARGETS.store(current_open, Ordering::SeqCst);
}

fn format_apply_message(
    pipeline: &pipeline::Pipeline,
    package: &PatchPackage,
    persistent: bool,
    defined_count: usize,
    bound: usize,
    retransformed_count: usize,
) -> String {
    let stages = pipeline.stage_count();
    let stage_ids = pipeline.stage_ids().collect::<Vec<_>>().join(",");
    let engines = pipeline.engine_ids().collect::<Vec<_>>().join(",");
    if persistent {
        format!(
            "persistent ClassFileLoadHook registered for {stages} stage(s) [{stage_ids}] with engines [{engines}], {} class replacement(s), {defined_count} defined class(es), {bound} bound native method(s); retransformed {retransformed_count} already-loaded class(es)",
            package.classes.len(),
        )
    } else {
        format!(
            "applied {stages} stage(s) [{stage_ids}] with engines [{engines}], {} class replacement(s), {defined_count} defined class(es), {bound} bound native method(s); retransformed {retransformed_count} loaded class(es)",
            package.classes.len(),
        )
    }
}

/// Lazily builds `loaded_class_index` at most once per `apply_package` call.
///
/// # Safety
///
/// `jvmti` must be valid and `loaded` must contain live `jclass` references.
unsafe fn get_or_build_loaded_index<'a>(
    jvmti: JvmtiEnv,
    loaded: &jvmti::LoadedClasses,
    cache: &'a mut Option<HashMap<String, Option<JClass>>>,
) -> Result<&'a HashMap<String, Option<JClass>>, String> {
    if cache.is_none() {
        // SAFETY: Caller guarantees `jvmti` and `loaded` are live and valid.
        *cache = Some(unsafe { loaded_class_index(jvmti, loaded) }?);
    }
    Ok(cache.as_ref().expect("loaded class index was populated"))
}

/// Indexes every loaded class by its JVM signature (`Lpkg/Class;`).
///
/// A `None` value indicates that more than one class loader has defined a class
/// with that signature.
///
/// # Safety
///
/// `jvmti` must be valid and `loaded` must contain live `jclass` references.
unsafe fn loaded_class_index(
    jvmti: JvmtiEnv,
    loaded: &jvmti::LoadedClasses,
) -> Result<HashMap<String, Option<JClass>>, String> {
    let mut index = HashMap::with_capacity(loaded.as_slice().len());
    for &class in loaded.as_slice() {
        // SAFETY: `jvmti` is live and `class` comes from `loaded`.
        let signature = unsafe { jvmti::get_class_signature(jvmti, class) }?;
        crate::query::record_loaded_signature(&signature);
        index
            .entry(signature)
            .and_modify(|slot| *slot = None)
            .or_insert(Some(class));
    }
    Ok(index)
}
