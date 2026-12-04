mod bootstrap;
mod control;
mod engine;
mod ffi;
mod hook;
mod java;
mod jvmti;
mod module;
mod native;
mod pipeline;
mod plugin;
mod provision;
mod query;

use std::{
    collections::{BTreeSet, HashMap},
    ffi::{CStr, c_char, c_void},
    io::Write,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

use mocha_core::model::PatchPackage;

use crate::{
    bootstrap::AgentReport,
    ffi::{JClass, JNI_OK, JvmtiEnv, get_jvmti_env},
};

const JNI_ERR: i32 = -1;

struct Startup {
    vm: usize,
    endpoint: String,
}

static STARTUP: OnceLock<Startup> = OnceLock::new();
static PRIMARY_JVMTI: OnceLock<usize> = OnceLock::new();

static LAST_TARGETS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
static LAST_OPEN_TARGETS: AtomicBool = AtomicBool::new(false);

#[unsafe(no_mangle)]
pub unsafe extern "system" fn Agent_OnLoad(
    vm: *mut ffi::JavaVm,
    options: *mut c_char,
    _reserved: *mut c_void,
) -> i32 {
    if vm.is_null() {
        eprintln!("mocha-agent: JavaVM pointer is null");
        return JNI_ERR;
    }
    if options.is_null() {
        eprintln!("mocha-agent: missing bootstrap option");
        return JNI_ERR;
    }

    let options = unsafe { CStr::from_ptr(options) }
        .to_string_lossy()
        .into_owned();
    let options = match bootstrap::parse_options(&options) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("mocha-agent: {error}");
            return JNI_ERR;
        }
    };
    if let Err(error) = plugin::set_search_paths(&options.plugins) {
        eprintln!("mocha-agent: {error}");
        return JNI_ERR;
    }
    let endpoint = options.control;

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        let jvmti = prepare_jvmti(vm, Some(vm_init))?;
        jvmti::set_event_enabled(jvmti, ffi::JVMTI_EVENT_VM_INIT, true)?;
        Ok::<(), String>(())
    }));

    match result {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            eprintln!("mocha-agent: failed to initialize startup agent: {error}");
            return JNI_ERR;
        }
        Err(_) => {
            eprintln!("mocha-agent: startup agent initialization panicked");
            return JNI_ERR;
        }
    }

    let startup = Startup {
        vm: vm as usize,
        endpoint,
    };
    if STARTUP.set(startup).is_err() {
        eprintln!("mocha-agent: startup state was already initialized");
    }

    JNI_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn Agent_OnAttach(
    vm: *mut ffi::JavaVm,
    options: *mut c_char,
    _reserved: *mut c_void,
) -> i32 {
    if vm.is_null() {
        eprintln!("mocha-agent: JavaVM pointer is null");
        return JNI_ERR;
    }
    if options.is_null() {
        eprintln!("mocha-agent: missing agent option");
        return JNI_ERR;
    }

    let options = unsafe { CStr::from_ptr(options) }
        .to_string_lossy()
        .into_owned();
    let options = match bootstrap::parse_options(&options) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("mocha-agent: {error}");
            return JNI_ERR;
        }
    };
    if let Err(error) = plugin::set_search_paths(&options.plugins) {
        eprintln!("mocha-agent: {error}");
        return JNI_ERR;
    }
    let endpoint = options.control;

    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        let jvmti = prepare_jvmti(vm, None)?;
        let persistent = STARTUP.get().is_some();
        control::run(vm, jvmti, &endpoint, persistent, false).map(|_| ())
    }))
    .unwrap_or_else(|_| Err("native agent panicked".to_string()));

    match outcome {
        Ok(_) => JNI_OK,
        Err(error) => {
            publish_failure(vm);
            eprintln!("mocha-agent: {error}");
            JNI_ERR
        }
    }
}

unsafe extern "system" fn vm_init(jvmti: JvmtiEnv, _jni_env: ffi::JniEnv, _thread: ffi::JThread) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        vm_init_inner(jvmti);
    }));
    if result.is_err() {
        let _ = std::io::stderr().write_all(b"mocha-agent: VMInit callback panicked\n");
    }
}

unsafe fn vm_init_inner(jvmti: JvmtiEnv) {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        run_startup(jvmti)
    }))
    .unwrap_or_else(|_| Err("native agent VMInit panicked".to_string()));

    if let Err(error) = outcome {
        if let Some(startup) = STARTUP.get() {
            publish_failure(startup.vm as *mut ffi::JavaVm);
        }
        let _ = writeln!(std::io::stderr(), "mocha-agent: startup failed: {error}");
    }
}

unsafe fn run_startup(_jvmti: JvmtiEnv) -> Result<AgentReport, String> {
    let startup = STARTUP
        .get()
        .ok_or_else(|| "startup state is missing".to_string())?;
    let vm = startup.vm as *mut ffi::JavaVm;
    let jvmti = unsafe { prepare_jvmti(vm, None) }?;
    unsafe { control::run(vm, jvmti, &startup.endpoint, true, true) }
}

unsafe fn apply_package(
    vm: *mut ffi::JavaVm,
    jvmti: JvmtiEnv,
    package: &PatchPackage,
    persistent: bool,
    allow_missing: bool,
) -> Result<AgentReport, String> {
    plugin::set_java_vm(vm)?;
    let registry = plugin::registry()?;
    let pipeline = Arc::new(pipeline::Pipeline::prepare(vm, package, &registry)?);
    let target_names = pipeline.target_names().clone();
    if target_names.is_empty() && !pipeline.open_targets() && pipeline.provisions().is_empty() {
        return Ok(AgentReport {
            applied: Vec::new(),
            message: "no stages or class replacements to apply".to_string(),
        });
    }

    let loaded = unsafe { jvmti::get_loaded_classes(jvmti) }?;
    let defined = if pipeline.provisions().is_empty() {
        Vec::new()
    } else {
        let index = unsafe { loaded_class_index(jvmti, &loaded)? };
        unsafe { provision::define_classes(vm, &index, pipeline.provisions()) }?
    };
    let defined_count = defined.iter().filter(|class| class.newly_defined).count();
    let bound = unsafe { native::bind_provisioned(vm, &defined, pipeline.provisions()) }?;

    hook::configure(Some(pipeline.clone()))?;

    let previous_targets = LAST_TARGETS
        .lock()
        .map(|targets| targets.clone())
        .unwrap_or_default();
    let previous_open = LAST_OPEN_TARGETS.load(Ordering::SeqCst);
    let current_open = pipeline.open_targets();
    let mut retransform_names = previous_targets;
    retransform_names.extend(target_names.iter().cloned());

    let mut retransform = Vec::new();
    if previous_open || current_open {
        retransform.extend_from_slice(loaded.as_slice());
    } else if !retransform_names.is_empty() {
        let loaded_index = unsafe { loaded_class_index(jvmti, &loaded)? };
        for name in &retransform_names {
            match loaded_index.get(&format!("L{name};")) {
                Some(Some(class)) => {
                    retransform.push(*class);
                }
                Some(None) => {
                    return Err(format!(
                        "class `{}` is loaded by more than one class loader",
                        name.replace('/', ".")
                    ));
                }
                None if allow_missing || !target_names.contains(name) => {}
                None => {
                    return Err(format!(
                        "class `{}` is not loaded in the target JVM",
                        name.replace('/', ".")
                    ));
                }
            }
        }
    }

    unsafe { hook::set_enabled(jvmti, true)? };
    let retransform_result = if retransform.is_empty() {
        Ok(())
    } else {
        unsafe { jvmti::retransform_classes(jvmti, &retransform) }
    };
    let transform_error = hook::take_error();
    let disable_result = if persistent {
        Ok(())
    } else {
        unsafe { hook::set_enabled(jvmti, false) }
    };

    if let Some(error) = transform_error {
        return Err(format!("class transform failed: {error}"));
    }
    retransform_result?;
    disable_result?;
    if !persistent && !retransform.is_empty() && hook::hits() == 0 {
        return Err(
            "RetransformClasses completed without invoking ClassFileLoadHook for any target"
                .to_string(),
        );
    }

    if let Ok(mut targets) = LAST_TARGETS.lock() {
        *targets = target_names.clone();
    }
    LAST_OPEN_TARGETS.store(current_open, Ordering::SeqCst);
    let mut applied = defined
        .iter()
        .map(|class| class.name.clone())
        .collect::<Vec<_>>();
    applied.extend(target_names);
    let stages = pipeline.stage_count();
    let stage_ids = pipeline.stage_ids().collect::<Vec<_>>().join(",");
    let engines = pipeline.engine_ids().collect::<Vec<_>>().join(",");
    let message = if persistent {
        format!(
            "persistent ClassFileLoadHook registered for {} stage(s) [{}] with engines [{}], {} class replacement(s), {} defined class(es), {} bound native method(s); retransformed {} already-loaded class(es)",
            stages,
            stage_ids,
            engines,
            package.classes.len(),
            defined_count,
            bound,
            retransform.len()
        )
    } else {
        format!(
            "applied {} stage(s) [{}] with engines [{}], {} class replacement(s), {} defined class(es), {} bound native method(s); retransformed {} loaded class(es)",
            stages,
            stage_ids,
            engines,
            package.classes.len(),
            defined_count,
            bound,
            retransform.len()
        )
    };

    Ok(AgentReport { applied, message })
}

unsafe fn loaded_class_index(
    jvmti: JvmtiEnv,
    loaded: &jvmti::LoadedClasses,
) -> Result<HashMap<String, Option<JClass>>, String> {
    let mut index = HashMap::with_capacity(loaded.as_slice().len());
    for &class in loaded.as_slice() {
        let signature = unsafe { jvmti::get_class_signature(jvmti, class) }?;
        crate::query::record_loaded_signature(&signature);
        index
            .entry(signature)
            .and_modify(|slot| *slot = None)
            .or_insert(Some(class));
    }
    Ok(index)
}

fn agent_mode() -> &'static str {
    if STARTUP.get().is_some() {
        "startup"
    } else {
        "attach"
    }
}

unsafe fn prepare_jvmti(
    vm: *mut ffi::JavaVm,
    vm_init: Option<ffi::VmInit>,
) -> Result<JvmtiEnv, String> {
    let current = unsafe { get_jvmti_env(vm) }?;
    let primary = *PRIMARY_JVMTI.get_or_init(|| current as usize) as JvmtiEnv;
    unsafe { jvmti::add_capabilities(primary) }?;
    unsafe { hook::install(primary, vm_init) }?;
    Ok(primary)
}

fn publish_state(vm: *mut ffi::JavaVm, package: &PatchPackage) -> Result<(), String> {
    let persistent = if STARTUP.get().is_some() {
        "true"
    } else {
        "false"
    };
    java::set_system_properties(
        vm,
        &[
            ("mocha.agent.mode", agent_mode()),
            ("mocha.agent.persistent", persistent),
            ("mocha.agent.status", "ok"),
            ("mocha.agent.patch_id", package.id.as_str()),
            ("mocha.agent.patch_hash", package.content_hash.as_str()),
            ("mocha.agent.version", env!("CARGO_PKG_VERSION")),
        ],
    )
}

fn publish_failure(vm: *mut ffi::JavaVm) {
    let persistent = if STARTUP.get().is_some() {
        "true"
    } else {
        "false"
    };
    let _ = java::set_system_properties(
        vm,
        &[
            ("mocha.agent.mode", agent_mode()),
            ("mocha.agent.persistent", persistent),
            ("mocha.agent.status", "error"),
            ("mocha.agent.patch_id", ""),
            ("mocha.agent.patch_hash", ""),
        ],
    );
}
