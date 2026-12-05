use std::{
    collections::HashSet,
    ffi::c_void,
    sync::{Arc, Mutex},
};

use mocha_core::model::{PatchPackage, StageSpec, normalize_class_name};
use mocha_plugin_abi::{
    MochaAsset, MochaBuffer, MochaModuleContext, MochaSlice, MochaTransformRequest, STATUS_OK,
};

use crate::{
    engine::{Engine, EngineFactory, TargetFilter, TransformContext},
    jvm::ffi::JavaVm,
};

use super::{
    abi::{EngineCallbacks, EngineRegistration},
    state::{current_jni_env, enter_jni_env},
};

pub(super) struct PluginEngineFactory {
    pub(super) host_api: usize,
    pub(super) registration: EngineRegistration,
}

impl PluginEngineFactory {
    fn host_api_ptr(&self) -> *const mocha_plugin_abi::MochaHostApi {
        self.host_api as *const mocha_plugin_abi::MochaHostApi
    }
}

impl EngineFactory for PluginEngineFactory {
    fn prepare(
        &self,
        vm: *mut JavaVm,
        package: &PatchPackage,
        stage: &StageSpec,
    ) -> Result<Arc<dyn Engine>, String> {
        let callbacks = self.registration.callbacks;
        let stage_json = serde_json::to_vec(stage)
            .map_err(|error| format!("failed to encode stage `{}`: {error}", stage.id))?;
        let files = package.files();
        let asset_paths = files
            .iter()
            .map(|file| file.relative.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        let assets = files
            .iter()
            .zip(&asset_paths)
            .map(|(file, path)| MochaAsset {
                path: MochaSlice {
                    ptr: path.as_ptr(),
                    len: path.len(),
                },
                bytes: MochaSlice {
                    ptr: file.bytes.as_ptr(),
                    len: file.bytes.len(),
                },
            })
            .collect::<Vec<_>>();
        let context = MochaModuleContext {
            host: self.host_api_ptr(),
            scope_id: 0,
            loader_id: 0,
            jni_env: current_jni_env(),
            java_vm: vm as *mut c_void,
        };
        let instance = unsafe {
            (callbacks.create)(
                self.host_api_ptr(),
                &context,
                MochaSlice {
                    ptr: stage_json.as_ptr(),
                    len: stage_json.len(),
                },
                assets.as_ptr(),
                assets.len(),
            )
        };
        if instance.is_null() {
            return Err(format!(
                "engine `{}` v{} failed to prepare stage `{}`",
                self.registration.id, self.registration.version, stage.id
            ));
        }

        let mut targets_buffer = MochaBuffer::empty();
        let status = unsafe { (callbacks.targets)(instance, &mut targets_buffer) };
        if status != STATUS_OK {
            let error = engine_error(callbacks, instance);
            destroy_engine(callbacks, instance);
            return Err(error);
        }
        let targets = match parse_targets(&targets_buffer, stage) {
            Ok(targets) => targets,
            Err(error) => {
                destroy_engine(callbacks, instance);
                return Err(error);
            }
        };
        let targets = match targets {
            TargetFilter::All => TargetFilter::All,
            TargetFilter::Set(targets) if targets.is_empty() && !stage.targets.is_empty() => {
                TargetFilter::Set(
                    stage
                        .targets
                        .iter()
                        .map(|target| normalize_class_name(target))
                        .collect(),
                )
            }
            other => other,
        };
        if matches!(&targets, TargetFilter::Set(targets) if targets.is_empty()) {
            destroy_engine(callbacks, instance);
            return Err(format!(
                "engine `{}` stage `{}` does not target any class",
                self.registration.id, stage.id
            ));
        }

        Ok(Arc::new(PluginEngine {
            id: self.registration.id.clone(),
            instance: instance as usize,
            callbacks,
            targets,
            transform_lock: Mutex::new(()),
        }))
    }
}

struct PluginEngine {
    id: String,
    instance: usize,
    callbacks: EngineCallbacks,
    targets: TargetFilter,
    transform_lock: Mutex<()>,
}

impl Engine for PluginEngine {
    fn id(&self) -> &str {
        &self.id
    }

    fn targets(&self) -> TargetFilter {
        self.targets.clone()
    }

    fn transform(&self, context: &TransformContext<'_>) -> Result<Option<Vec<u8>>, String> {
        let _lock = self
            .transform_lock
            .lock()
            .map_err(|_| format!("plugin engine `{}` transform lock was poisoned", self.id))?;
        let _env = enter_jni_env(context.jni_env);
        let request = MochaTransformRequest {
            class_name: MochaSlice {
                ptr: context.class_name.as_ptr(),
                len: context.class_name.len(),
            },
            loader_id: context.loader_id,
            jni_env: context.jni_env,
            bytes: MochaSlice {
                ptr: context.bytes.as_ptr(),
                len: context.bytes.len(),
            },
        };
        let mut output = MochaBuffer::empty();
        let status = unsafe {
            (self.callbacks.transform)(self.instance as *mut c_void, &request, &mut output)
        };
        if status != STATUS_OK {
            output.release();
            return Err(engine_error(self.callbacks, self.instance as *mut c_void));
        }
        let bytes = output.into_vec();
        if bytes.is_empty() || bytes == context.bytes {
            Ok(None)
        } else {
            Ok(Some(bytes))
        }
    }
}

impl Drop for PluginEngine {
    fn drop(&mut self) {
        destroy_engine(self.callbacks, self.instance as *mut c_void);
    }
}

fn parse_targets(buffer: &MochaBuffer, stage: &StageSpec) -> Result<TargetFilter, String> {
    let bytes = unsafe { buffer.as_bytes() }.to_vec();
    buffer.release();
    let names: Vec<String> = serde_json::from_slice(&bytes)
        .map_err(|error| format!("plugin engine returned invalid targets: {error}"))?;
    if names.iter().any(|name| name == "*") {
        return Ok(TargetFilter::All);
    }
    let targets = names
        .into_iter()
        .map(|name| normalize_class_name(&name))
        .collect::<HashSet<_>>();
    if targets.is_empty() && stage.targets.is_empty() {
        return Err(format!(
            "engine stage `{}` returned no targets and declares none itself",
            stage.id
        ));
    }
    Ok(TargetFilter::Set(targets))
}

fn engine_error(callbacks: EngineCallbacks, instance: *mut c_void) -> String {
    let Some(last_error) = callbacks.last_error else {
        return "plugin engine failed without an error message".to_string();
    };
    let mut buffer = MochaBuffer::empty();
    unsafe { last_error(instance, &mut buffer) };
    let message = String::from_utf8_lossy(unsafe { buffer.as_bytes() }).into_owned();
    buffer.release();
    if message.is_empty() {
        "plugin engine failed without an error message".to_string()
    } else {
        message
    }
}

fn destroy_engine(callbacks: EngineCallbacks, instance: *mut c_void) {
    if let Some(destroy) = callbacks.destroy {
        unsafe { destroy(instance) };
    }
}
