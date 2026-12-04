use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    sync::{Mutex, OnceLock},
};

use jni::{
    JNIEnv, JavaVM,
    objects::{JObject, JString},
};

use crate::{
    engine::ProvisionedClass,
    ffi::{JClass, JavaVm as RawJavaVm},
};

type DefinitionKey = (String, Option<String>);

fn defined() -> &'static Mutex<HashSet<DefinitionKey>> {
    static DEFINED: OnceLock<Mutex<HashSet<DefinitionKey>>> = OnceLock::new();
    DEFINED.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Defines generated classes into the class loader that owns each host class.
///
/// Repeated calls skip classes this agent has already defined, which keeps re-applying the same
/// package idempotent.
pub unsafe fn define_classes(
    vm: *mut RawJavaVm,
    loaded: &HashMap<String, Option<JClass>>,
    classes: &[ProvisionedClass],
) -> Result<Vec<String>, String> {
    if classes.is_empty() {
        return Ok(Vec::new());
    }

    let java_vm = unsafe { JavaVM::from_raw(vm.cast()) }
        .map_err(|error| format!("failed to wrap JavaVM: {error}"))?;
    let mut env = java_vm
        .attach_current_thread_as_daemon()
        .map_err(|error| format!("failed to attach the provisioning thread: {error}"))?;

    let mut output = Vec::new();
    for class in classes {
        let key = (class.name.clone(), class.host.clone());
        let already_defined = defined()
            .lock()
            .map_err(|_| "provision registry lock was poisoned".to_string())?
            .contains(&key);
        if already_defined {
            continue;
        }

        let loader = match host_loader(&mut env, loaded, class)? {
            Some(loader) => loader,
            None => JObject::null(),
        };

        match env.define_class(class.name.as_str(), &loader, class.bytes.as_ref()) {
            Ok(_) => {}
            Err(error) => {
                let detail = take_exception(&mut env).unwrap_or_else(|| error.to_string());
                if !is_duplicate_definition(&detail) {
                    return Err(format!(
                        "failed to define generated class `{}`: {detail}",
                        class.name
                    ));
                }
            }
        }

        defined()
            .lock()
            .map_err(|_| "provision registry lock was poisoned".to_string())?
            .insert(key);
        output.push(class.name.clone());
    }

    Ok(output)
}

fn host_loader<'local>(
    env: &mut JNIEnv<'local>,
    loaded: &HashMap<String, Option<JClass>>,
    class: &ProvisionedClass,
) -> Result<Option<JObject<'local>>, String> {
    let Some(host) = class.host.as_deref() else {
        return Ok(None);
    };

    match loaded.get(&format!("L{host};")) {
        Some(Some(raw)) => {
            let host_class = unsafe { JObject::from_raw(*raw as jni::sys::jobject) };
            let loader = match env.call_method(
                &host_class,
                "getClassLoader",
                "()Ljava/lang/ClassLoader;",
                &[],
            ) {
                Ok(loader) => loader,
                Err(error) => {
                    let detail = take_exception(env).unwrap_or_else(|| error.to_string());
                    return Err(format!(
                        "failed to read the class loader of host `{host}`: {detail}"
                    ));
                }
            };
            loader.l().map(Some).map_err(|error| {
                format!("class loader of host `{host}` was not an object: {error}")
            })
        }
        Some(None) => Err(format!(
            "host class `{host}` is loaded by more than one class loader"
        )),
        None => Err(format!(
            "host class `{host}` is not loaded in the target JVM"
        )),
    }
}

fn take_exception(env: &mut JNIEnv<'_>) -> Option<String> {
    if !env.exception_check().ok()? {
        return None;
    }
    let throwable = env.exception_occurred().ok()?;
    let _ = env.exception_clear();
    let text = env
        .call_method(&throwable, "toString", "()Ljava/lang/String;", &[])
        .ok()?
        .l()
        .ok()?;
    let text = env.get_string(<&JString>::from(&text)).ok()?;
    Some(Cow::<str>::from(&text).into_owned())
}

fn is_duplicate_definition(detail: &str) -> bool {
    detail.contains("duplicate class definition") || detail.contains("Duplicate class definition")
}
