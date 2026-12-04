use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JByteArray, JClass, JStaticMethodID, JValue},
    signature::{Primitive, ReturnType},
    sys::{jbyteArray, jvalue},
};

const PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/mocha-asm-agent.jar"));
const TRANSFORMER_CLASS: &str = "mocha.agent.Transformer";

static PAYLOAD_PATH: OnceLock<PathBuf> = OnceLock::new();

pub struct Transformer {
    class: GlobalRef,
    transform: JStaticMethodID,
}

impl Transformer {
    pub fn load(vm: *mut std::ffi::c_void, spec: &str) -> Result<Self, String> {
        let java_vm = unsafe { JavaVM::from_raw(vm.cast()) }
            .map_err(|error| format!("failed to wrap JavaVM: {error}"))?;
        let mut env = java_vm
            .get_env()
            .map_err(|error| format!("failed to get JNI environment: {error}"))?;
        let payload = payload_path()?;
        let path = env
            .new_string(payload.to_string_lossy().as_ref())
            .map_err(jni_error("create payload path"))?;

        let file = env
            .new_object(
                "java/io/File",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&path)],
            )
            .map_err(jni_error("create java.io.File"))?;
        let uri = env
            .call_method(&file, "toURI", "()Ljava/net/URI;", &[])
            .map_err(jni_error("convert payload path to URI"))?;
        let uri = uri
            .l()
            .map_err(|error| format!("payload URI was not an object: {error}"))?;
        let url = env
            .call_method(&uri, "toURL", "()Ljava/net/URL;", &[])
            .map_err(jni_error("convert payload URI to URL"))?;
        let url = url
            .l()
            .map_err(|error| format!("payload URL was not an object: {error}"))?;
        let urls = env
            .new_object_array(1, "java/net/URL", &url)
            .map_err(jni_error("create URL array"))?;
        let loader = env
            .new_object(
                "java/net/URLClassLoader",
                "([Ljava/net/URL;)V",
                &[JValue::Object(&urls)],
            )
            .map_err(jni_error("create URLClassLoader"))?;
        let class_name = env
            .new_string(TRANSFORMER_CLASS)
            .map_err(jni_error("create transformer class name"))?;
        let class = env
            .call_method(
                &loader,
                "loadClass",
                "(Ljava/lang/String;)Ljava/lang/Class;",
                &[JValue::Object(&class_name)],
            )
            .map_err(jni_error("load transformer class"))?;
        let class = class
            .l()
            .map_err(|error| format!("transformer class was not an object: {error}"))?;
        let class = unsafe { JClass::from_raw(class.as_raw() as jni::sys::jclass) };

        let set_spec = env
            .get_static_method_id(&class, "setSpec", "(Ljava/lang/String;)V")
            .map_err(jni_error("find Transformer.setSpec"))?;
        let warmup = env
            .get_static_method_id(&class, "warmup", "()V")
            .map_err(jni_error("find Transformer.warmup"))?;
        let transform = env
            .get_static_method_id(&class, "transform", "([B)[B")
            .map_err(jni_error("find Transformer.transform"))?;
        let class = env
            .new_global_ref(class)
            .map_err(jni_error("pin transformer class"))?;

        let spec = env
            .new_string(spec)
            .map_err(jni_error("create transform spec string"))?;
        call_void(&mut env, &class, set_spec, &[JValue::Object(&spec)])?;
        call_void(&mut env, &class, warmup, &[])?;

        Ok(Self { class, transform })
    }

    pub fn transform(&self, env: &mut JNIEnv, class_bytes: &[u8]) -> Result<Vec<u8>, String> {
        let input = env
            .byte_array_from_slice(class_bytes)
            .map_err(jni_error("copy class bytes into Java"))?;
        let class = unsafe { JClass::from_raw(self.class.as_raw() as jni::sys::jclass) };
        let args = [jvalue { l: input.as_raw() }];
        let value = unsafe {
            env.call_static_method_unchecked(
                class,
                self.transform,
                ReturnType::Array,
                args.as_slice(),
            )
        }
        .map_err(jni_error("run ASM transformer"))?;
        let output = value
            .l()
            .map_err(|error| format!("transformer returned a non-object result: {error}"))?;
        let output = unsafe { JByteArray::from_raw(output.into_raw() as jbyteArray) };
        env.convert_byte_array(output)
            .map_err(jni_error("copy transformed class bytes from Java"))
    }
}

fn call_void(
    env: &mut JNIEnv,
    class: &GlobalRef,
    method: JStaticMethodID,
    args: &[JValue<'_, '_>],
) -> Result<(), String> {
    let class = unsafe { JClass::from_raw(class.as_raw() as jni::sys::jclass) };
    let mut raw = Vec::with_capacity(args.len());
    for arg in args {
        raw.push(arg.as_jni());
    }
    unsafe {
        env.call_static_method_unchecked(
            class,
            method,
            ReturnType::Primitive(Primitive::Void),
            &raw,
        )
    }
    .map_err(jni_error("run Java transformer setup"))?;
    Ok(())
}

fn payload_path() -> Result<&'static Path, String> {
    if let Some(path) = PAYLOAD_PATH.get() {
        return Ok(path);
    }

    let directory = std::env::temp_dir().join(format!("mocha-asm-plugin-{}", std::process::id()));
    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("failed to create `{}`: {error}", directory.display()))?;
    let path = directory.join(format!("asm-{}.jar", std::process::id()));
    std::fs::write(&path, PAYLOAD)
        .map_err(|error| format!("failed to write `{}`: {error}", path.display()))?;
    let _ = PAYLOAD_PATH.set(path);
    Ok(PAYLOAD_PATH.get().expect("payload path was initialized"))
}

fn jni_error(action: &'static str) -> impl FnOnce(jni::errors::Error) -> String {
    move |error| {
        let detail = error.to_string();
        format!("{action}: {detail}")
    }
}
