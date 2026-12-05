use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ffi::c_void,
    sync::{Mutex, OnceLock},
};

use jni::{JNIEnv, JavaVM, NativeMethod, objects::GlobalRef, strings::JNIString};
use mocha_bytecode::ClassBuilder;
use mocha_core::{
    classfile::is_valid_method_descriptor, model::normalize_class_name, provision::NativeMethodSpec,
};

use crate::{
    engine::{ProvisionedClass, define::DefinedClass},
    jvm::ffi::JavaVm as RawJavaVm,
};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct NativeKey {
    class: String,
    name: String,
    descriptor: String,
}

fn handlers() -> &'static Mutex<HashMap<NativeKey, usize>> {
    static HANDLERS: OnceLock<Mutex<HashMap<NativeKey, usize>>> = OnceLock::new();
    HANDLERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Registers a Rust function pointer for a generated native method.
///
/// Registration is keyed by internal class name plus method name and descriptor. Registering the
/// same key again replaces the handler, which lets a re-applied patch rebind without unloading the
/// plugin library.
pub fn register(
    class: &str,
    name: &str,
    descriptor: &str,
    function: *mut c_void,
) -> Result<(), String> {
    let class = normalize_class_name(class);
    let name = name.trim();
    let descriptor = descriptor.trim();

    if class.is_empty() {
        return Err("native handler class name must not be empty".to_string());
    }
    if name.is_empty() {
        return Err(format!(
            "native handler class `{class}` contains an empty method name"
        ));
    }
    if !is_valid_method_descriptor(descriptor) {
        return Err(format!(
            "native handler `{class}.{name}` has invalid descriptor `{descriptor}`"
        ));
    }
    if function.is_null() {
        return Err(format!(
            "native handler for `{class}.{name}{descriptor}` is null"
        ));
    }

    let key = NativeKey {
        class,
        name: name.to_string(),
        descriptor: descriptor.to_string(),
    };
    handlers()
        .lock()
        .map_err(|_| "native handler registry lock was poisoned".to_string())?
        .insert(key, function as usize);
    Ok(())
}

fn lookup(class: &str, name: &str, descriptor: &str) -> Option<*mut c_void> {
    let key = NativeKey {
        class: normalize_class_name(class),
        name: name.trim().to_string(),
        descriptor: descriptor.trim().to_string(),
    };
    handlers()
        .lock()
        .ok()
        .and_then(|handlers| handlers.get(&key).copied())
        .map(|function| function as *mut c_void)
}

fn bind_class(
    env: &mut JNIEnv<'_>,
    class: &GlobalRef,
    class_name: &str,
    natives: &[NativeMethodSpec],
) -> Result<usize, String> {
    if natives.is_empty() {
        return Ok(0);
    }

    let mut methods = Vec::with_capacity(natives.len());
    for native in natives {
        let function = lookup(class_name, &native.name, &native.descriptor).ok_or_else(|| {
            format!(
                "no native handler is registered for `{}.{}{}`; load a plugin that calls register_native",
                class_name.replace('/', "."),
                native.name,
                native.descriptor
            )
        })?;
        methods.push(NativeMethod {
            name: JNIString::from(native.name.as_str()),
            sig: JNIString::from(native.descriptor.as_str()),
            fn_ptr: function,
        });
    }

    env.register_native_methods(class, &methods)
        .map_err(|error| {
            let detail = crate::jvm::java::take_exception(env).unwrap_or_else(|| error.to_string());
            format!(
                "failed to bind {} native method(s) on `{}`: {detail}",
                methods.len(),
                class_name.replace('/', ".")
            )
        })?;
    Ok(methods.len())
}

/// Dynamically synthesizes `public static native` bridge classes for any
/// registered native handlers whose target class is not already explicitly
/// declared in `existing` (`provision.json`).
///
/// Synthesized classes are defined into the bootstrap loader (`host = None`),
/// eliminating the need to ship offline `.chocolate` files for pure native
/// bridge classes.
pub fn synthesize_unprovisioned(
    existing: &[ProvisionedClass],
) -> Result<Vec<ProvisionedClass>, String> {
    let explicitly_provisioned = existing
        .iter()
        .map(|class| class.name.as_str())
        .collect::<BTreeSet<_>>();

    let mut grouped: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    {
        let registry = handlers()
            .lock()
            .map_err(|_| "native handler registry lock was poisoned".to_string())?;
        for key in registry.keys() {
            if explicitly_provisioned.contains(key.class.as_str()) {
                continue;
            }
            grouped
                .entry(key.class.clone())
                .or_default()
                .push((key.name.clone(), key.descriptor.clone()));
        }
    }

    let mut synthesized = Vec::with_capacity(grouped.len());
    for (class_name, mut methods) in grouped {
        methods.sort();
        let mut builder = ClassBuilder::new(&class_name);
        let mut natives = Vec::with_capacity(methods.len());
        for (name, descriptor) in methods {
            builder = builder.native(name.clone(), descriptor.clone());
            natives.push(NativeMethodSpec { name, descriptor });
        }
        let bytes = builder.build().map_err(|error| {
            format!("failed to dynamically synthesize native bridge `{class_name}`: {error}")
        })?;
        synthesized.push(ProvisionedClass {
            name: class_name,
            host: None,
            bytes: bytes.into(),
            natives,
        });
    }
    Ok(synthesized)
}

/// Binds every native declared by provisioned classes to its registered Rust handler.
pub unsafe fn bind_provisioned(
    vm: *mut RawJavaVm,
    defined: &[DefinedClass],
    provisions: &[ProvisionedClass],
) -> Result<usize, String> {
    if !provisions.iter().any(|class| !class.natives.is_empty()) {
        return Ok(0);
    }

    let java_vm = unsafe { JavaVM::from_raw(vm.cast()) }
        .map_err(|error| format!("failed to wrap JavaVM: {error}"))?;
    let mut env = java_vm
        .attach_current_thread_as_daemon()
        .map_err(|error| format!("failed to attach the native binding thread: {error}"))?;

    let mut bound = 0;
    for provision in provisions {
        if provision.natives.is_empty() {
            continue;
        }
        let defined_class = defined
            .iter()
            .find(|class| class.name == provision.name && class.host == provision.host)
            .ok_or_else(|| {
                format!(
                    "generated class `{}` was not defined, so its natives cannot be bound",
                    provision.name
                )
            })?;
        bound += bind_class(
            &mut env,
            &defined_class.class,
            &provision.name,
            &provision.natives,
        )?;
    }
    Ok(bound)
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use super::{lookup, register};

    fn function(pointer: usize) -> *mut c_void {
        pointer as *mut c_void
    }

    #[test]
    fn registers_and_replaces_handlers() {
        let class = "mocha/test/NativeRegistry";
        register(class, "hello", "()Ljava/lang/String;", function(1)).unwrap();
        assert_eq!(
            lookup(class, "hello", "()Ljava/lang/String;"),
            Some(function(1))
        );

        register(class, "hello", "()Ljava/lang/String;", function(2)).unwrap();
        assert_eq!(
            lookup(class, "hello", "()Ljava/lang/String;"),
            Some(function(2))
        );
    }

    #[test]
    fn normalizes_dotted_class_names() {
        let class = "mocha.test.Normalized";
        register(class, "value", "()I", function(3)).unwrap();
        assert_eq!(
            lookup("mocha/test/Normalized", "value", "()I"),
            Some(function(3))
        );
    }

    #[test]
    fn rejects_invalid_registrations() {
        let class = "mocha/test/InvalidNative";
        assert!(register(class, "", "()V", function(4)).is_err());
        assert!(register(class, "value", "()", function(4)).is_err());
        assert!(register(class, "value", "()V", std::ptr::null_mut()).is_err());
    }
}
