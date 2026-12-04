use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

use crate::{class::ClassBuilder, error::BuildError};

const MANIFEST: &str = "mocha.json";
const PROVISION_SPEC: &str = "provision.json";
const SCHEMA: &str = "mocha.patch/v1";

/// Errors returned while writing a generated patch package.
#[derive(Debug, thiserror::Error)]
pub enum PatchError {
    #[error("a patch must contain at least one provisioned class")]
    Empty,
    #[error("class `{0}` was added more than once")]
    DuplicateClass(String),
    #[error("stage `{0}` was added more than once")]
    DuplicateStage(String),
    #[error("invalid stage: {0}")]
    InvalidStage(String),
    #[error("failed to build class `{name}`: {source}")]
    Build {
        name: String,
        #[source]
        source: BuildError,
    },
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Writes a complete patch package from generated classes in one call.
///
/// ```no_run
/// use mocha_bytecode::{ClassBuilder, CodeBuilder, MethodAccessFlags, MethodSpec, PatchBuilder};
///
/// let mut body = CodeBuilder::new();
/// body.string("hello").return_object();
///
/// let bridge = ClassBuilder::new("mocha/generated/Bridge").method(
///     MethodSpec::new(
///         "hello",
///         "()Ljava/lang/String;",
///         MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC,
///     )
///     .code(body),
/// );
///
/// PatchBuilder::new("my-patch")
///     .provision("net/minecraft/client/Main", bridge)
///     .write("patch/my-patch")
///     .unwrap();
/// ```
#[derive(Debug, Clone)]
pub struct PatchBuilder {
    id: String,
    classes: Vec<ProvisionEntry>,
    stages: Vec<PatchStage>,
}

#[derive(Debug, Clone)]
struct ProvisionEntry {
    host: Option<String>,
    class: ClassBuilder,
}

struct BuiltClass {
    name: String,
    host: Option<String>,
    asset: PathBuf,
    bytes: Vec<u8>,
    natives: Vec<(String, String)>,
}

/// Additional engine stage written into the patch manifest.
///
/// Provision stages are generated automatically by [`PatchBuilder::provision`]
/// and [`PatchBuilder::provision_bootstrap`]. Use this type for runtime engine
/// stages that consume an entry file from the patch package.
#[derive(Debug, Clone)]
pub struct PatchStage {
    id: String,
    order: i32,
    engine: String,
    entry: Option<PathBuf>,
    mode: PatchStageMode,
    targets: Vec<String>,
    imports: std::collections::BTreeMap<String, String>,
    options: Value,
}

/// Execution mode recorded for a [`PatchStage`].
#[derive(Debug, Clone, Copy, Default)]
pub enum PatchStageMode {
    #[default]
    Runtime,
    Precompiled,
    Provision,
}

impl PatchStageMode {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Runtime => "runtime",
            Self::Precompiled => "precompiled",
            Self::Provision => "provision",
        }
    }
}

impl PatchStage {
    pub fn new(id: impl Into<String>, engine: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            order: 0,
            engine: engine.into(),
            entry: None,
            mode: PatchStageMode::Runtime,
            targets: Vec::new(),
            imports: std::collections::BTreeMap::new(),
            options: Value::Null,
        }
    }

    pub fn order(mut self, order: i32) -> Self {
        self.order = order;
        self
    }

    pub fn entry(mut self, entry: impl Into<PathBuf>) -> Self {
        self.entry = Some(entry.into());
        self
    }

    pub fn mode(mut self, mode: PatchStageMode) -> Self {
        self.mode = mode;
        self
    }

    pub fn target(mut self, target: impl Into<String>) -> Self {
        self.targets.push(target.into());
        self
    }

    pub fn targets(mut self, targets: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.targets.extend(targets.into_iter().map(Into::into));
        self
    }

    pub fn import(mut self, module: impl Into<String>, binding: impl Into<String>) -> Self {
        self.imports.insert(module.into(), binding.into());
        self
    }

    pub fn options(mut self, options: Value) -> Self {
        self.options = options;
        self
    }
}

impl PatchBuilder {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            classes: Vec::new(),
            stages: Vec::new(),
        }
    }

    /// Defines a generated class into the loader of an already-loaded host class.
    pub fn provision(mut self, host: impl Into<String>, class: ClassBuilder) -> Self {
        self.classes.push(ProvisionEntry {
            host: Some(host.into()),
            class,
        });
        self
    }

    /// Defines a generated class into the bootstrap loader.
    pub fn provision_bootstrap(mut self, class: ClassBuilder) -> Self {
        self.classes.push(ProvisionEntry { host: None, class });
        self
    }

    /// Adds a runtime engine stage after the generated provision stage.
    pub fn stage(mut self, stage: PatchStage) -> Self {
        self.stages.push(stage);
        self
    }

    /// Writes `mocha.json`, `provision.json`, and every generated `.chocolate` asset.
    pub fn write(self, dir: impl AsRef<Path>) -> Result<(), PatchError> {
        if self.classes.is_empty() {
            return Err(PatchError::Empty);
        }

        let mut stage_ids = BTreeSet::new();
        stage_ids.insert("provision".to_string());
        for stage in &self.stages {
            if stage.id.trim().is_empty() {
                return Err(PatchError::InvalidStage(
                    "stage id must not be empty".to_string(),
                ));
            }
            if !stage_ids.insert(stage.id.clone()) {
                return Err(PatchError::DuplicateStage(stage.id.clone()));
            }
        }

        let dir = dir.as_ref();
        let mut names = BTreeSet::new();
        let mut classes = Vec::with_capacity(self.classes.len());

        for entry in &self.classes {
            let name = entry.class.name().to_string();
            if !names.insert(name.clone()) {
                return Err(PatchError::DuplicateClass(name));
            }
            let natives = entry
                .class
                .native_methods()
                .map(|(name, descriptor)| (name.to_string(), descriptor.to_string()))
                .collect();
            let bytes = entry.class.build().map_err(|source| PatchError::Build {
                name: name.clone(),
                source,
            })?;
            let asset = PathBuf::from("classes").join(format!("{name}.chocolate"));
            classes.push(BuiltClass {
                name,
                host: entry.host.clone(),
                asset,
                bytes,
                natives,
            });
        }

        let mut stages = vec![json!({
                "id": "provision",
                "engine": "provision",
                "mode": "provision",
                "entry": PROVISION_SPEC,
        })];
        for stage in &self.stages {
            let mut entry = json!({
                "id": &stage.id,
                "order": stage.order,
                "engine": &stage.engine,
                "mode": stage.mode.as_str(),
                "targets": &stage.targets,
                "imports": &stage.imports,
            });
            if let Some(path) = &stage.entry {
                entry["entry"] = json!(path.to_string_lossy().replace('\\', "/"));
            }
            if !stage.options.is_null() {
                entry["options"] = stage.options.clone();
            }
            stages.push(entry);
        }
        let manifest = json!({
            "schema": SCHEMA,
            "id": self.id,
            "stages": stages,
        });
        let spec = provision_spec(&classes);

        fs::create_dir_all(dir)?;
        fs::write(dir.join(MANIFEST), serde_json::to_vec_pretty(&manifest)?)?;
        fs::write(dir.join(PROVISION_SPEC), serde_json::to_vec_pretty(&spec)?)?;
        for class in &classes {
            let path = dir.join(&class.asset);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(path, &class.bytes)?;
        }
        Ok(())
    }
}

fn provision_spec(classes: &[BuiltClass]) -> Value {
    let first_host = &classes[0].host;
    let shared_host = classes.iter().all(|entry| &entry.host == first_host);
    let mut entries = Vec::with_capacity(classes.len());

    for class in classes {
        let mut entry = json!({
            "name": class.name,
            "asset": class.asset.to_string_lossy().replace('\\', "/"),
        });
        if !shared_host && let Some(host) = &class.host {
            entry["host"] = json!(host);
        }
        if !class.natives.is_empty() {
            entry["natives"] = json!(
                class
                    .natives
                    .iter()
                    .map(|(name, descriptor)| json!({
                        "name": name,
                        "descriptor": descriptor,
                    }))
                    .collect::<Vec<_>>()
            );
        }
        entries.push(entry);
    }

    let mut spec = json!({ "classes": entries });
    if shared_host && let Some(host) = first_host {
        spec["host"] = json!(host);
    }
    spec
}
