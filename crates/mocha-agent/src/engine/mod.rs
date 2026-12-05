pub(crate) mod define;
mod native;
pub(crate) mod natives;
mod provision;

use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use mocha_core::{
    model::{PatchPackage, StageSpec},
    provision::NativeMethodSpec,
};

use crate::jvm::ffi::{JavaVm, JniEnv};

pub use native::NativeEngineFactory;
pub use provision::ProvisionEngineFactory;

/// A class that a provision stage defines into a live JVM.
#[derive(Debug, Clone)]
pub struct ProvisionedClass {
    pub name: String,
    pub host: Option<String>,
    pub bytes: Arc<[u8]>,
    pub natives: Vec<NativeMethodSpec>,
}

pub trait ProvisionFactory: Send + Sync {
    fn prepare(
        &self,
        package: &PatchPackage,
        stage: &StageSpec,
    ) -> Result<Vec<ProvisionedClass>, String>;
}

#[derive(Debug, Clone, Default)]
pub enum TargetFilter {
    #[default]
    All,
    Set(HashSet<String>),
}

impl TargetFilter {
    pub fn matches(&self, class_name: &str) -> bool {
        match self {
            Self::All => true,
            Self::Set(names) => names.contains(class_name),
        }
    }

    pub fn is_open(&self) -> bool {
        matches!(self, Self::All)
    }

    pub fn names(&self) -> Vec<&str> {
        match self {
            Self::All => Vec::new(),
            Self::Set(names) => names.iter().map(String::as_str).collect(),
        }
    }
}

pub struct TransformContext<'a> {
    pub class_name: &'a str,
    pub loader_id: u64,
    pub jni_env: JniEnv,
    pub bytes: &'a [u8],
}

pub trait Engine: Send + Sync {
    fn id(&self) -> &str;
    fn targets(&self) -> TargetFilter;
    fn transform(&self, context: &TransformContext<'_>) -> Result<Option<Vec<u8>>, String>;
}

pub trait EngineFactory: Send + Sync {
    fn prepare(
        &self,
        vm: *mut JavaVm,
        package: &PatchPackage,
        stage: &StageSpec,
    ) -> Result<Arc<dyn Engine>, String>;
}

pub struct EngineRegistry {
    factories: BTreeMap<String, Arc<dyn EngineFactory>>,
    provisions: BTreeMap<String, Arc<dyn ProvisionFactory>>,
}

impl EngineRegistry {
    pub fn builtin() -> Self {
        let mut registry = Self {
            factories: BTreeMap::new(),
            provisions: BTreeMap::new(),
        };
        registry.register("native", Arc::new(NativeEngineFactory));
        registry.register_provision("provision", Arc::new(ProvisionEngineFactory));
        registry
    }

    pub fn register(&mut self, id: impl Into<String>, factory: Arc<dyn EngineFactory>) {
        self.factories.insert(id.into(), factory);
    }

    pub fn register_provision(
        &mut self,
        id: impl Into<String>,
        factory: Arc<dyn ProvisionFactory>,
    ) {
        self.provisions.insert(id.into(), factory);
    }

    pub fn contains(&self, id: &str) -> bool {
        self.factories.contains_key(id)
    }

    pub fn prepare(
        &self,
        vm: *mut JavaVm,
        package: &PatchPackage,
        stage: &StageSpec,
    ) -> Result<Arc<dyn Engine>, String> {
        let factory = self.factories.get(&stage.engine).ok_or_else(|| {
            let available = self.available_engines();
            format!(
                "unknown engine `{}` in stage `{}`; available engines: {available}",
                stage.engine, stage.id
            )
        })?;
        factory.prepare(vm, package, stage)
    }

    pub fn prepare_provision(
        &self,
        package: &PatchPackage,
        stage: &StageSpec,
    ) -> Result<Vec<ProvisionedClass>, String> {
        let factory = self.provisions.get(&stage.engine).ok_or_else(|| {
            let available = self.available_engines();
            format!(
                "unknown provision engine `{}` in stage `{}`; available engines: {available}",
                stage.engine, stage.id
            )
        })?;
        factory.prepare(package, stage)
    }

    fn available_engines(&self) -> String {
        self.factories
            .keys()
            .chain(self.provisions.keys())
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    }
}
