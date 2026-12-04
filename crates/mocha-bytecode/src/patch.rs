use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use mocha_patch_schema::{PATCH_SCHEMA_V1, PatchManifest, StageMode, StageSpec};
use serde_json::{Value, json};

use crate::{class::ClassBuilder, error::BuildError};

const MANIFEST: &str = "mocha.json";
const PROVISION_SPEC: &str = "provision.json";

/// Errors returned while writing a generated patch package.
#[derive(Debug, thiserror::Error)]
pub enum PatchError {
    #[error("a patch must contain at least one provisioned class or stage")]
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
    #[error("I/O error at `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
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

/// Execution mode recorded for a [`PatchStage`].
///
/// Alias for [`mocha_patch_schema::StageMode`] so producer and consumer share
/// a single canonical definition.
pub type PatchStageMode = StageMode;

/// Fluent builder for an additional [`StageSpec`] written into `mocha.json`.
///
/// Provision stages are generated automatically by [`PatchBuilder::provision`]
/// and [`PatchBuilder::provision_bootstrap`]. Use this builder for runtime
/// engine stages that consume an entry file from the patch package.
#[derive(Debug, Clone, PartialEq)]
pub struct PatchStage {
    spec: StageSpec,
}

impl PatchStage {
    pub fn new(id: impl Into<String>, engine: impl Into<String>) -> Self {
        Self {
            spec: StageSpec::new(id, engine),
        }
    }

    pub fn from_spec(spec: StageSpec) -> Self {
        Self { spec }
    }

    pub fn into_spec(self) -> StageSpec {
        self.spec
    }

    pub fn spec(&self) -> &StageSpec {
        &self.spec
    }

    pub fn order(mut self, order: i32) -> Self {
        self.spec.order = order;
        self
    }

    pub fn entry(mut self, entry: impl Into<PathBuf>) -> Self {
        let normalized = entry.into().to_string_lossy().replace('\\', "/");
        self.spec.entry = Some(PathBuf::from(normalized));
        self
    }

    pub fn mode(mut self, mode: PatchStageMode) -> Self {
        self.spec.mode = mode;
        self
    }

    pub fn target(mut self, target: impl Into<String>) -> Self {
        self.spec.targets.push(target.into());
        self
    }

    pub fn targets(mut self, targets: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.spec
            .targets
            .extend(targets.into_iter().map(Into::into));
        self
    }

    pub fn import(mut self, module: impl Into<String>, binding: impl Into<String>) -> Self {
        self.spec.imports.insert(module.into(), binding.into());
        self
    }

    pub fn options(mut self, options: Value) -> Self {
        self.spec.options = options;
        self
    }
}

impl From<StageSpec> for PatchStage {
    fn from(spec: StageSpec) -> Self {
        Self::from_spec(spec)
    }
}

impl From<PatchStage> for StageSpec {
    fn from(stage: PatchStage) -> Self {
        stage.into_spec()
    }
}

impl AsRef<StageSpec> for PatchStage {
    fn as_ref(&self) -> &StageSpec {
        self.spec()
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
    pub fn stage(mut self, stage: impl Into<PatchStage>) -> Self {
        self.stages.push(stage.into());
        self
    }

    /// Builds the typed [`PatchManifest`] that [`PatchBuilder::write`] serializes
    /// to `mocha.json`.
    pub fn build_manifest(&self) -> Result<PatchManifest, PatchError> {
        let mut stage_ids = BTreeSet::new();
        let has_provisions = !self.classes.is_empty();
        if has_provisions {
            stage_ids.insert("provision".to_string());
        }
        for stage in &self.stages {
            let id = &stage.spec.id;
            if id.trim().is_empty() {
                return Err(PatchError::InvalidStage(
                    "stage id must not be empty".to_string(),
                ));
            }
            if !stage_ids.insert(id.clone()) {
                return Err(PatchError::DuplicateStage(id.clone()));
            }
        }

        let mut stages = Vec::with_capacity(usize::from(has_provisions) + self.stages.len());
        if has_provisions {
            let mut provision_stage = StageSpec::new("provision", "provision");
            provision_stage.mode = StageMode::Provision;
            provision_stage.entry = Some(PathBuf::from(PROVISION_SPEC));
            stages.push(provision_stage);
        }
        stages.extend(self.stages.iter().map(|stage| stage.spec.clone()));

        Ok(PatchManifest {
            schema: PATCH_SCHEMA_V1.to_string(),
            id: Some(self.id.clone()),
            stages,
        })
    }

    /// Writes `mocha.json` and, when classes were provisioned, `provision.json`
    /// plus every generated `.chocolate` asset.
    pub fn write(self, dir: impl AsRef<Path>) -> Result<(), PatchError> {
        if self.classes.is_empty() && self.stages.is_empty() {
            return Err(PatchError::Empty);
        }

        let manifest = self.build_manifest()?;
        let dir = dir.as_ref();

        create_dir_all(dir)?;
        write_bytes(&dir.join(MANIFEST), &serde_json::to_vec_pretty(&manifest)?)?;

        if !self.classes.is_empty() {
            let classes = build_provision_classes(&self.classes)?;
            let spec = provision_spec(&classes);
            write_bytes(
                &dir.join(PROVISION_SPEC),
                &serde_json::to_vec_pretty(&spec)?,
            )?;
            for class in &classes {
                let path = dir.join(&class.asset);
                if let Some(parent) = path.parent() {
                    create_dir_all(parent)?;
                }
                write_bytes(&path, &class.bytes)?;
            }
        }
        Ok(())
    }
}

fn build_provision_classes(entries: &[ProvisionEntry]) -> Result<Vec<BuiltClass>, PatchError> {
    let mut names = BTreeSet::new();
    let mut classes = Vec::with_capacity(entries.len());

    for entry in entries {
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
    Ok(classes)
}

fn create_dir_all(path: &Path) -> Result<(), PatchError> {
    fs::create_dir_all(path).map_err(|source| PatchError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn write_bytes(path: &Path, bytes: &[u8]) -> Result<(), PatchError> {
    fs::write(path, bytes).map_err(|source| PatchError::Io {
        path: path.to_path_buf(),
        source,
    })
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
