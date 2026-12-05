mod spec;

use std::{
    collections::HashSet,
    sync::{Arc, RwLock},
};

use mocha_bytecode::{ClassHierarchy, ClassPatcher, CodeBuilder, MethodAccessFlags, SiteSelection};
use mocha_core::model::{PatchPackage, StageSpec, normalize_class_name};

use crate::{
    engine::{Engine, EngineFactory, TargetFilter, TransformContext},
    ffi::JavaVm,
};

use spec::{InsertPoint, NativeInstruction, NativeSpec};

pub struct NativeEngineFactory;

impl EngineFactory for NativeEngineFactory {
    fn prepare(
        &self,
        _vm: *mut JavaVm,
        package: &PatchPackage,
        stage: &StageSpec,
    ) -> Result<Arc<dyn Engine>, String> {
        let entry = stage.entry.as_ref().ok_or_else(|| {
            format!(
                "native stage `{}` requires an `entry` pointing at a transform spec",
                stage.id
            )
        })?;
        let bytes = package.entry_bytes(entry).ok_or_else(|| {
            format!(
                "native stage `{}` entry `{}` is missing from the patch package",
                stage.id,
                entry.display()
            )
        })?;
        let spec = NativeSpec::parse_json(bytes, &entry.display().to_string())?;
        let targets = if stage.targets.is_empty() {
            spec.class_names()
                .map(normalize_class_name)
                .collect::<HashSet<_>>()
        } else {
            stage
                .targets
                .iter()
                .map(|target| normalize_class_name(target))
                .collect::<HashSet<_>>()
        };
        if targets.is_empty() {
            return Err(format!(
                "native stage `{}` does not target any class",
                stage.id
            ));
        }
        let hierarchy = crate::builtins::query::observed_hierarchy();
        {
            let mut known = hierarchy
                .write()
                .map_err(|_| "class hierarchy lock was poisoned".to_string())?;
            for class in &package.classes {
                known.insert(&class.bytes).map_err(|error| {
                    format!(
                        "native stage `{}` could not index class `{}`: {error}",
                        stage.id, class.binary_name
                    )
                })?;
            }
        }
        Ok(Arc::new(NativeEngine {
            spec,
            targets: TargetFilter::Set(targets),
            hierarchy,
        }))
    }
}

struct NativeEngine {
    spec: NativeSpec,
    targets: TargetFilter,
    hierarchy: Arc<RwLock<ClassHierarchy>>,
}

impl Engine for NativeEngine {
    fn id(&self) -> &str {
        "native"
    }

    fn targets(&self) -> TargetFilter {
        self.targets.clone()
    }

    fn transform(&self, context: &TransformContext<'_>) -> Result<Option<Vec<u8>>, String> {
        let class_name = normalize_class_name(context.class_name);
        let widens = self
            .spec
            .widen
            .iter()
            .filter(|rule| normalize_class_name(&rule.class) == class_name)
            .collect::<Vec<_>>();
        let transforms = self
            .spec
            .transforms
            .iter()
            .filter(|transform| normalize_class_name(&transform.class) == class_name)
            .collect::<Vec<_>>();
        if widens.is_empty() && transforms.is_empty() {
            return Ok(None);
        }

        let mut patcher =
            ClassPatcher::parse_with_shared_hierarchy(context.bytes, Arc::clone(&self.hierarchy))
                .map_err(|error| format!("failed to parse `{}`: {error}", context.class_name))?;
        let mut changed = false;
        for rule in widens {
            changed |= patcher
                .apply_widen(rule)
                .map_err(|error| error.to_string())?;
        }
        let mut next_lambda = 0usize;
        for transform in transforms {
            let index = patcher
                .method_index(&transform.method, &transform.descriptor)
                .map_err(|error| error.to_string())?;
            let descriptor = patcher
                .methods()
                .map_err(|error| error.to_string())?
                .get(index)
                .map(|method| method.descriptor.clone())
                .ok_or_else(|| format!("method index {index} is out of range"))?;
            let mut instructions = transform.instructions.clone();
            materialize_lambdas(&mut instructions, &mut patcher, &mut next_lambda)?;
            let instructions = spec::to_insns(&instructions, &descriptor)?;
            let selection = SiteSelection {
                ordinal: transform.ordinal,
                slice: transform.slice.map(|[start, end]| (start, end)),
            };
            let point = match &transform.at {
                InsertPoint::Simple(spec::SimpleInsertPoint::Head) => {
                    mocha_bytecode::InsertPoint::Head
                }
                InsertPoint::Simple(spec::SimpleInsertPoint::Return) => {
                    mocha_bytecode::InsertPoint::Return
                }
                InsertPoint::Invoke(target) => {
                    let owner =
                        (!target.invoke.owner.is_empty()).then(|| target.invoke.owner.clone());
                    let descriptor = (!target.invoke.descriptor.is_empty())
                        .then(|| target.invoke.descriptor.clone());
                    if target.after {
                        mocha_bytecode::InsertPoint::AfterInvoke {
                            owner,
                            name: target.invoke.name.clone(),
                            descriptor,
                        }
                    } else {
                        mocha_bytecode::InsertPoint::Invoke {
                            owner,
                            name: target.invoke.name.clone(),
                            descriptor,
                        }
                    }
                }
                InsertPoint::Index(target) => mocha_bytecode::InsertPoint::Index {
                    index: target.index,
                    after: target.after,
                },
            };
            let edit = if transform.replace {
                patcher.replace_with_selection(
                    &transform.method,
                    &descriptor,
                    &point,
                    selection,
                    &instructions,
                )
            } else {
                patcher.insert_with_selection(
                    &transform.method,
                    &descriptor,
                    &point,
                    selection,
                    &instructions,
                )
            };
            edit.map_err(|error| error.to_string())?;
            changed = true;
        }

        if !changed {
            return Ok(None);
        }
        let output = patcher
            .finish()
            .map_err(|error| format!("failed to serialize `{}`: {error}", context.class_name))?;
        Ok((output != context.bytes).then_some(output))
    }
}

fn materialize_lambdas(
    instructions: &mut [NativeInstruction],
    patcher: &mut ClassPatcher,
    next_lambda: &mut usize,
) -> Result<(), String> {
    for instruction in instructions {
        let NativeInstruction::Lambda {
            sam,
            captured,
            body: Some(body),
            implementation,
            ..
        } = instruction
        else {
            continue;
        };
        let sam = sam.clone();
        let body_descriptor = lambda_body_descriptor(captured, &sam)?;
        let mut body = std::mem::take(body);
        materialize_lambdas(&mut body, patcher, next_lambda)?;
        let name = loop {
            let candidate = format!("mocha$lambda${}", *next_lambda);
            *next_lambda += 1;
            if !patcher.has_method(&candidate) {
                break candidate;
            }
        };
        let mut code = CodeBuilder::new();
        for instruction in spec::to_insns(&body, &body_descriptor)? {
            code.emit(instruction);
        }
        patcher
            .add_method(
                &name,
                &body_descriptor,
                MethodAccessFlags::PUBLIC
                    | MethodAccessFlags::STATIC
                    | MethodAccessFlags::SYNTHETIC,
                &code,
            )
            .map_err(|error| error.to_string())?;
        *implementation = Some(spec::NativeMethodHandle {
            kind: spec::NativeMethodHandleKind::InvokeStatic,
            owner: patcher.class_name().map_err(|error| error.to_string())?,
            name,
            descriptor: body_descriptor,
        });
    }
    Ok(())
}

fn lambda_body_descriptor(captured: &[String], sam: &str) -> Result<String, String> {
    let parameters = sam
        .strip_prefix('(')
        .ok_or_else(|| format!("invalid lambda SAM descriptor `{sam}`"))?;
    Ok(format!("({}{parameters}", captured.concat()))
}
