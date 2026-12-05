use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use mocha_core::model::{PatchPackage, StageMode};

use crate::{
    engine::{Engine, EngineRegistry, ProvisionedClass, TargetFilter, TransformContext},
    error::{AgentError, AgentResult},
    jvm::ffi::{JavaVm, JniEnv},
};

pub struct Pipeline {
    stages: Vec<PreparedStage>,
    provisions: Vec<ProvisionedClass>,
    replacements: HashMap<String, Arc<[u8]>>,
    target_names: BTreeSet<String>,
    target_lookup: HashSet<String>,
    open_targets: bool,
}

struct PreparedStage {
    id: String,
    engine: Arc<dyn Engine>,
    targets: TargetFilter,
}

impl Pipeline {
    pub fn prepare(
        vm: *mut JavaVm,
        package: &PatchPackage,
        registry: &EngineRegistry,
    ) -> Result<Self, String> {
        let mut manifest_stages = package.manifest.stages.iter().collect::<Vec<_>>();
        manifest_stages.sort_by(|left, right| {
            left.order
                .cmp(&right.order)
                .then_with(|| left.id.cmp(&right.id))
        });

        let mut stages = Vec::with_capacity(manifest_stages.len());
        let mut provisions = Vec::new();
        let mut target_names = BTreeSet::new();
        let mut open_targets = false;

        for stage in manifest_stages {
            if stage.mode == StageMode::Provision {
                provisions.extend(registry.prepare_provision(package, stage)?);
                continue;
            }
            let engine = registry.prepare(vm, package, stage)?;
            let targets = engine.targets();
            if targets.is_open() {
                open_targets = true;
            } else {
                target_names.extend(targets.names().into_iter().map(str::to_string));
            }
            stages.push(PreparedStage {
                id: stage.id.clone(),
                engine,
                targets,
            });
        }

        let replacements = package
            .classes
            .iter()
            .map(|class| (class.internal_name.clone(), Arc::clone(&class.bytes)))
            .collect::<HashMap<_, _>>();
        target_names.extend(replacements.keys().cloned());
        let target_lookup = target_names.iter().cloned().collect::<HashSet<_>>();

        Ok(Self {
            stages,
            provisions,
            replacements,
            target_names,
            target_lookup,
            open_targets,
        })
    }

    pub fn matches(&self, class_name: &str) -> bool {
        self.open_targets || self.target_lookup.contains(class_name)
    }

    pub fn transform(
        &self,
        class_name: &str,
        loader_id: u64,
        jni_env: JniEnv,
        original: &[u8],
    ) -> AgentResult<Option<Vec<u8>>> {
        let replacement = self
            .replacements
            .get(class_name)
            .map(|bytes| bytes.as_ref());
        let mut current: Option<Vec<u8>> = None;

        for stage in &self.stages {
            if !stage.targets.matches(class_name) {
                continue;
            }
            let input = current.as_deref().or(replacement).unwrap_or(original);
            let output = stage
                .engine
                .transform(&TransformContext {
                    class_name,
                    loader_id,
                    jni_env,
                    bytes: input,
                })
                .map_err(|detail| AgentError::StageTransform {
                    stage: stage.id.clone(),
                    engine: stage.engine.id().to_string(),
                    class: class_name.to_string(),
                    detail,
                })?;
            if let Some(output) = output {
                current = Some(output);
            }
        }

        match current.as_deref().or(replacement) {
            Some(output) if output != original => Ok(Some(output.to_vec())),
            _ => Ok(None),
        }
    }

    pub fn target_names(&self) -> &BTreeSet<String> {
        &self.target_names
    }

    pub fn open_targets(&self) -> bool {
        self.open_targets
    }

    /// Resolves all provisioned classes required by this pipeline, including
    /// dynamically synthesized native-bridge classes.
    pub fn collect_provisions(&self) -> Result<Vec<ProvisionedClass>, String> {
        let mut provisions = self.provisions.clone();
        provisions.extend(crate::engine::natives::synthesize_unprovisioned(&provisions)?);
        Ok(provisions)
    }

    pub fn stage_count(&self) -> usize {
        self.stages.len()
    }

    pub fn stage_ids(&self) -> impl Iterator<Item = &str> {
        self.stages.iter().map(|stage| stage.id.as_str())
    }

    pub fn engine_ids(&self) -> impl Iterator<Item = &str> {
        self.stages.iter().map(|stage| stage.engine.id())
    }
}
