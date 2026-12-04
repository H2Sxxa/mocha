//! Pure-JVM bytecode Mixin engine (`mixin`) built on `mocha-plugin-sdk::Engine`.
//!
//! Defines each Mixin helper class into the target JVM once (pure Java bytecode,
//! zero JNI) and weaves `@Inject`, `@Redirect`, `@ModifyReturnValue`, and
//! `@Overwrite` hooks into matching target classes via `mocha_bytecode::ClassPatcher`.

use std::{
    collections::{BTreeSet, HashSet},
    mem::ManuallyDrop,
    sync::{Mutex, OnceLock},
};

use jni::objects::JObject;
use mocha_bytecode::{ClassPatcher, CodeBuilder, InsertPoint, MethodSig, Type};
use mocha_plugin_sdk::{
    Engine, EngineContext, PluginError, StageAssets, StageInfo, TransformRequest,
};
use serde::Deserialize;

use crate::annotations::{MixinHook, MixinHookKind, ParsedMixin, parse_mixin_class};

#[derive(Debug, Deserialize)]
struct MixinConfig {
    mixins: Vec<String>,
}

/// Process-wide cache of `(mixin_class, loader_id)` pairs already defined into
/// the target JVM, keeping repeated `apply` calls idempotent across engine instances.
fn defined_helpers() -> &'static Mutex<HashSet<(String, u64)>> {
    static DEFINED: OnceLock<Mutex<HashSet<(String, u64)>>> = OnceLock::new();
    DEFINED.get_or_init(|| Mutex::new(HashSet::new()))
}

pub struct MixinEngine {
    stage_id: String,
    mixins: Vec<ParsedMixin>,
    targets: Vec<String>,
}

impl Engine for MixinEngine {
    const ID: &'static str = "mixin";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn prepare(
        _context: &EngineContext<'_>,
        stage: &StageInfo,
        assets: &StageAssets<'_>,
    ) -> Result<Self, PluginError> {
        let entry = stage.require_entry()?;
        let config_bytes = assets.require(entry)?;
        let config: MixinConfig = serde_json::from_slice(config_bytes).map_err(|error| {
            PluginError::new(format!(
                "stage `{}` (engine `{}`) failed to parse `{entry}`: {error}",
                stage.id,
                Self::ID
            ))
        })?;
        if config.mixins.is_empty() {
            return Err(PluginError::new(format!(
                "stage `{}` (engine `{}`) `{entry}` declares no mixins",
                stage.id,
                Self::ID
            )));
        }

        let mut mixins = Vec::with_capacity(config.mixins.len());
        let mut target_set = BTreeSet::new();
        for asset_path in &config.mixins {
            let bytes = assets.require(asset_path)?;
            let parsed = parse_mixin_class(bytes, asset_path)?;
            target_set.insert(parsed.target_class.clone());
            mixins.push(parsed);
        }

        Ok(Self {
            stage_id: stage.id.clone(),
            mixins,
            targets: target_set.into_iter().collect(),
        })
    }

    fn targets(&self) -> Vec<String> {
        self.targets.clone()
    }

    fn transform(
        &mut self,
        request: &TransformRequest<'_>,
    ) -> Result<Option<Vec<u8>>, PluginError> {
        let class_name = request.class_name()?;
        let matching_indices = self
            .mixins
            .iter()
            .enumerate()
            .filter_map(|(idx, mixin)| (mixin.target_class == class_name).then_some(idx))
            .collect::<Vec<_>>();
        if matching_indices.is_empty() {
            return Ok(None);
        }

        // Define each pure-Java Mixin helper class into the target class's own
        // ClassLoader (falling back to bootstrap when `loader_id == 0`) so the
        // Mixin can resolve application classes, cached process-wide for idempotency.
        if let Some(mut native_ctx) = request.native_context() {
            let mut env = native_ctx.env()?;
            let loader_id = request.loader_id();
            // SAFETY: When non-zero, `loader_id` is the JVM-owned `jobject` ClassLoader
            // from `ClassFileLoadHook`. Wrapping in `ManuallyDrop` ensures we never call
            // `DeleteLocalRef` on a reference owned by the JVM.
            let loader = ManuallyDrop::new(if loader_id == 0 {
                JObject::null()
            } else {
                unsafe { JObject::from_raw(loader_id as jni::sys::jobject) }
            });
            for &idx in &matching_indices {
                let mixin = &self.mixins[idx];
                let key = (mixin.mixin_class.clone(), loader_id);
                let already_defined = defined_helpers()
                    .lock()
                    .map_err(|_| PluginError::new("mixin helper registry lock was poisoned"))?
                    .contains(&key);
                if already_defined {
                    continue;
                }
                match env.define_class(&mixin.mixin_class, &loader, &mixin.bytes) {
                    Ok(_) => {
                        defined_helpers()
                            .lock()
                            .map_err(|_| {
                                PluginError::new("mixin helper registry lock was poisoned")
                            })?
                            .insert(key);
                    }
                    Err(error) => {
                        let _ = env.exception_clear();
                        return Err(PluginError::new(format!(
                            "stage `{}` (engine `{}`) failed to define mixin helper `{}`: {error}",
                            self.stage_id,
                            Self::ID,
                            mixin.mixin_class
                        )));
                    }
                }
            }
        }

        let matching = matching_indices
            .iter()
            .map(|&idx| &self.mixins[idx])
            .collect::<Vec<_>>();
        let transformed = apply_mixins(request.bytes(), &matching).map_err(|error| {
            PluginError::new(format!(
                "stage `{}` (engine `{}`) failed weaving `{class_name}`: {error}",
                self.stage_id,
                Self::ID
            ))
        })?;
        Ok(Some(transformed))
    }
}

/// Applies one or more [`ParsedMixin`]s to `target_class_bytes` using pure JVM
/// bytecode weaving (zero JNI). Exposed for unit and integration testing.
pub fn apply_mixins(
    target_class_bytes: &[u8],
    mixins: &[&ParsedMixin],
) -> Result<Vec<u8>, PluginError> {
    let mut patcher = ClassPatcher::parse(target_class_bytes)
        .map_err(|error| PluginError::new(format!("failed to parse target class: {error}")))?;
    for mixin in mixins {
        for hook in &mixin.hooks {
            apply_hook(&mut patcher, &mixin.mixin_class, hook)?;
        }
    }
    patcher
        .finish()
        .map_err(|error| PluginError::new(format!("failed to serialize woven class: {error}")))
}

fn apply_hook(
    patcher: &mut ClassPatcher,
    mixin_class: &str,
    hook: &MixinHook,
) -> Result<(), PluginError> {
    let sig = MethodSig::parse(&hook.mixin_descriptor).map_err(|error| {
        PluginError::new(format!(
            "invalid mixin descriptor `{}` on `{mixin_class}.{}`: {error}",
            hook.mixin_descriptor, hook.mixin_method
        ))
    })?;

    match &hook.kind {
        MixinHookKind::Inject { point } => {
            let mut code = CodeBuilder::new();
            emit_forwarded_args(
                &mut code,
                patcher,
                &hook.target_method,
                &hook.target_descriptor,
                sig.parameters().len(),
            )?;
            code.invoke_static(mixin_class, &hook.mixin_method, &hook.mixin_descriptor);
            patcher
                .insert(
                    &hook.target_method,
                    &hook.target_descriptor,
                    point,
                    &code.to_insns(),
                )
                .map_err(|error| {
                    PluginError::new(format!(
                        "@Inject `{mixin_class}.{}` failed on `{}{}`: {error}",
                        hook.mixin_method, hook.target_method, hook.target_descriptor
                    ))
                })?;
        }
        MixinHookKind::Redirect {
            target_owner,
            target_name,
            target_descriptor,
        } => {
            let mut code = CodeBuilder::new();
            code.invoke_static(mixin_class, &hook.mixin_method, &hook.mixin_descriptor);
            let point = InsertPoint::Invoke {
                owner: target_owner.clone(),
                name: target_name.clone(),
                descriptor: target_descriptor.clone(),
            };
            patcher
                .replace(
                    &hook.target_method,
                    &hook.target_descriptor,
                    &point,
                    &code.to_insns(),
                )
                .map_err(|error| {
                    PluginError::new(format!(
                        "@Redirect `{mixin_class}.{}` failed on `{}{}`: {error}",
                        hook.mixin_method, hook.target_method, hook.target_descriptor
                    ))
                })?;
        }
        MixinHookKind::ModifyReturnValue => {
            let mut code = CodeBuilder::new();
            code.invoke_static(mixin_class, &hook.mixin_method, &hook.mixin_descriptor);
            patcher
                .insert(
                    &hook.target_method,
                    &hook.target_descriptor,
                    &InsertPoint::Return,
                    &code.to_insns(),
                )
                .map_err(|error| {
                    PluginError::new(format!(
                        "@ModifyReturnValue `{mixin_class}.{}` failed on `{}{}`: {error}",
                        hook.mixin_method, hook.target_method, hook.target_descriptor
                    ))
                })?;
        }
        MixinHookKind::Overwrite => {
            let mut code = CodeBuilder::new();
            emit_forwarded_args(
                &mut code,
                patcher,
                &hook.target_method,
                &hook.target_descriptor,
                sig.parameters().len(),
            )?;
            code.invoke_static(mixin_class, &hook.mixin_method, &hook.mixin_descriptor);
            emit_return(&mut code, sig.returns());
            patcher
                .replace_method_body(&hook.target_method, &hook.target_descriptor, &code)
                .map_err(|error| {
                    PluginError::new(format!(
                        "@Overwrite `{mixin_class}.{}` failed on `{}{}`: {error}",
                        hook.mixin_method, hook.target_method, hook.target_descriptor
                    ))
                })?;
        }
    }
    Ok(())
}

/// Loads target method arguments onto the operand stack for a static mixin hook.
///
/// For instance target methods, if the mixin method takes `target_params + 1`
/// parameters, `this` is automatically forwarded as the first argument followed
/// by all explicit target parameters.
fn emit_forwarded_args(
    code: &mut CodeBuilder,
    patcher: &ClassPatcher,
    target_method: &str,
    target_descriptor: &str,
    hook_param_count: usize,
) -> Result<(), PluginError> {
    if hook_param_count == 0 {
        return Ok(());
    }
    let target_is_static = patcher
        .method_is_static(target_method, target_descriptor)
        .map_err(|error| PluginError::new(error.to_string()))?;
    let resolved_desc = patcher
        .method_descriptor(target_method, target_descriptor)
        .map_err(|error| PluginError::new(error.to_string()))?;
    let target_sig =
        MethodSig::parse(&resolved_desc).map_err(|error| PluginError::new(error.to_string()))?;
    let target_param_count = target_sig.parameters().len();

    if !target_is_static && hook_param_count == target_param_count + 1 {
        code.load_this();
        for index in 0..target_param_count {
            code.load_arg(index);
        }
    } else {
        for index in 0..hook_param_count {
            code.load_arg(index);
        }
    }
    Ok(())
}

fn emit_return(code: &mut CodeBuilder, return_type: &Type) {
    match return_type {
        Type::Void => {
            code.return_void();
        }
        Type::Boolean | Type::Byte | Type::Char | Type::Short | Type::Int => {
            code.return_int();
        }
        Type::Long => {
            code.return_long();
        }
        Type::Float => {
            code.return_float();
        }
        Type::Double => {
            code.return_double();
        }
        Type::Object(_) | Type::Array(_) => {
            code.return_object();
        }
    }
}
