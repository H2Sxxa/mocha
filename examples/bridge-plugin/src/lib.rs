use std::{borrow::Cow, panic::AssertUnwindSafe};

use jni::{
    JNIEnv,
    objects::JString,
    sys::{JNIEnv as RawJniEnv, jclass, jint, jstring},
};
use mocha_plugin_abi::versions::v1::{MochaHostApi, MochaSlice, STATUS_ERROR, STATUS_OK};

const CLASS: &str = "mocha/generated/Bridge";
const DESCRIPTOR: &[u8] = br#"{
  "id": "mocha.bridge",
  "abi": 1,
  "provides": {}
}"#;

fn guard<R>(default: R, body: impl FnOnce() -> R) -> R {
    std::panic::catch_unwind(AssertUnwindSafe(body)).unwrap_or_else(|_| default)
}

unsafe extern "system" fn hello(env: *mut RawJniEnv, _class: jclass) -> jstring {
    guard(std::ptr::null_mut(), || {
        let Ok(env) = (unsafe { JNIEnv::from_raw(env) }) else {
            return std::ptr::null_mut();
        };
        match env.new_string("hello from rust") {
            Ok(value) => value.into_raw(),
            Err(_) => {
                let _ = env.exception_clear();
                std::ptr::null_mut()
            }
        }
    })
}

unsafe extern "system" fn add(
    _env: *mut RawJniEnv,
    _class: jclass,
    left: jint,
    right: jint,
) -> jint {
    guard(0, || left.saturating_add(right))
}

unsafe extern "system" fn echo(env: *mut RawJniEnv, _class: jclass, value: jstring) -> jstring {
    guard(std::ptr::null_mut(), || {
        if value.is_null() {
            return std::ptr::null_mut();
        }
        let Ok(mut env) = (unsafe { JNIEnv::from_raw(env) }) else {
            return std::ptr::null_mut();
        };
        let value = unsafe { JString::from_raw(value) };
        let text = match env.get_string(&value) {
            Ok(text) => Cow::<str>::from(&text).into_owned(),
            Err(_) => {
                let _ = env.exception_clear();
                return std::ptr::null_mut();
            }
        };
        match env.new_string(format!("rust:{text}")) {
            Ok(value) => value.into_raw(),
            Err(_) => {
                let _ = env.exception_clear();
                std::ptr::null_mut()
            }
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mocha_plugin_descriptor_v1() -> MochaSlice {
    MochaSlice::from_static(DESCRIPTOR)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mocha_plugin_init_v1(host: *const MochaHostApi) -> i32 {
    let Some(host) = (unsafe { host.as_ref() }) else {
        return STATUS_ERROR;
    };

    let status = mocha_plugin_abi::register_natives!(host, CLASS => {
        "hello" => "()Ljava/lang/String;" => hello,
        "add" => "(II)I" => add,
        "echo" => "(Ljava/lang/String;)Ljava/lang/String;" => echo,
    });
    if status != STATUS_OK {
        return STATUS_ERROR;
    }
    STATUS_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mocha_plugin_shutdown_v1() {}
