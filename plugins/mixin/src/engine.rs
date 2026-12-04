//! Pure-JVM bytecode Mixin engine (`mixin`) built on `mocha-plugin-sdk::Engine`.
//!
//! Defines each Mixin helper class into the target JVM once (pure Java bytecode,
//! zero JNI) and weaves `@Inject`, `@Redirect`, `@ModifyReturnValue`, and
//! `@Overwrite` hooks into matching target classes via `mocha_bytecode::ClassPatcher`.

use std::collections::{BTreeSet, HashSet};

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

pub struct MixinEngine {
    stage_id: String,
    mixins: Vec<ParsedMixin>,
    targets: Vec<String>,
    defined_helpers: HashSet<String>,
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
            defined_helpers: HashSet::new(),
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

        // Define each pure-Java Mixin helper class into the target JVM once before
        // returning bytecode that references it.
        if let Some(mut native_ctx) = request.native_context() {
            let mut env = native_ctx.env()?;
            for &idx in &matching_indices {
                let mixin = &self.mixins[idx];
                if self.defined_helpers.contains(&mixin.mixin_class) {
                    continue;
                }
                let loader = JObject::null();
                match env.define_class(&mixin.mixin_class, &loader, &mixin.bytes) {
                    Ok(_) => {
                        self.defined_helpers.insert(mixin.mixin_class.clone());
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
            for index in 0..sig.parameters().len() {
                code.load_arg(index);
            }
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
            for index in 0..sig.parameters().len() {
                code.load_arg(index);
            }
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
