use std::borrow::Cow;

use jni::{
    JavaVM,
    objects::{JString, JValue},
};

use crate::ffi::JavaVm as RawJavaVm;

pub fn set_system_properties(
    vm: *mut RawJavaVm,
    properties: &[(&str, &str)],
) -> Result<(), String> {
    let java_vm = unsafe { JavaVM::from_raw(vm.cast()) }
        .map_err(|error| format!("failed to wrap JavaVM: {error}"))?;
    let mut env = java_vm
        .get_env()
        .map_err(|error| format!("failed to get JNI environment: {error}"))?;
    let system = env
        .find_class("java/lang/System")
        .map_err(jni_error("find java.lang.System"))?;

    for (key, value) in properties {
        let result = (|| {
            let key = env
                .new_string(key)
                .map_err(jni_error("create system property key"))?;
            let value = env
                .new_string(value)
                .map_err(jni_error("create system property value"))?;
            env.call_static_method(
                &system,
                "setProperty",
                "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(&key), JValue::Object(&value)],
            )
            .map_err(jni_error("set system property"))?;
            Ok::<(), String>(())
        })();

        if let Err(error) = result {
            let _ = env.exception_clear();
            return Err(error);
        }
    }

    Ok(())
}

fn jni_error(action: &'static str) -> impl FnOnce(jni::errors::Error) -> String {
    move |error| {
        let detail = error.to_string();
        format!("{action}: {detail}")
    }
}

pub fn take_exception(env: &mut jni::JNIEnv<'_>) -> Option<String> {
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
