use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
};

use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JObject},
};

use crate::{
    engine::ProvisionedClass,
    jvm::ffi::{JClass, JavaVm as RawJavaVm},
};

type DefinitionKey = (String, Option<String>);

/// A class this agent has defined, including the global reference needed to rebind natives.
#[derive(Debug, Clone)]
pub struct DefinedClass {
    pub name: String,
    pub host: Option<String>,
    pub class: GlobalRef,
    pub newly_defined: bool,
}

fn defined() -> &'static Mutex<HashMap<DefinitionKey, GlobalRef>> {
    static DEFINED: OnceLock<Mutex<HashMap<DefinitionKey, GlobalRef>>> = OnceLock::new();
    DEFINED.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Defines generated classes into the class loader that owns each host class.
///
/// Repeated calls skip classes this agent has already defined, which keeps re-applying the same
/// package idempotent.
pub unsafe fn define_classes(
    vm: *mut RawJavaVm,
    loaded: &HashMap<String, Option<JClass>>,
    classes: &[ProvisionedClass],
) -> Result<Vec<DefinedClass>, String> {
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
        let existing = defined()
            .lock()
            .map_err(|_| "provision registry lock was poisoned".to_string())?
            .get(&key)
            .cloned();
        if let Some(existing) = existing {
            output.push(DefinedClass {
                name: class.name.clone(),
                host: class.host.clone(),
                class: existing,
                newly_defined: false,
            });
            continue;
        }

        let loader = match host_loader(&mut env, loaded, class)? {
            Some(loader) => loader,
            None => JObject::null(),
        };

        let defined_class = match env.define_class(
            class.name.as_str(),
            &loader,
            class.bytes.as_ref(),
        ) {
            Ok(defined_class) => defined_class,
            Err(error) => {
                let detail =
                    crate::jvm::java::take_exception(&mut env).unwrap_or_else(|| error.to_string());
                if !is_duplicate_definition(&detail) {
                    return Err(format!(
                        "failed to define generated class `{}`: {detail}",
                        class.name
                    ));
                }
                return Err(format!(
                    "generated class `{}` is already defined outside this agent instance: {detail}",
                    class.name
                ));
            }
        };

        let global = env.new_global_ref(&defined_class).map_err(|error| {
            let detail = crate::jvm::java::take_exception(&mut env).unwrap_or_else(|| error.to_string());
            format!(
                "failed to retain generated class `{}` with a global reference: {detail}",
                class.name
            )
        })?;
        defined()
            .lock()
            .map_err(|_| "provision registry lock was poisoned".to_string())?
            .insert(key, global.clone());
        output.push(DefinedClass {
            name: class.name.clone(),
            host: class.host.clone(),
            class: global,
            newly_defined: true,
        });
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
                    let detail =
                        crate::jvm::java::take_exception(env).unwrap_or_else(|| error.to_string());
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

fn is_duplicate_definition(detail: &str) -> bool {
    detail.contains("duplicate class definition") || detail.contains("Duplicate class definition")
}
