use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fmt::Write as _,
    path::{Component, Path},
};

use sha2::{Digest, Sha256};

use crate::{
    classfile::parse_class_file,
    error::MochaError,
    model::{ClassPatch, PatchFile, PatchManifest, PatchPackage, normalize_class_name},
};

const MANIFEST: &str = "mocha.json";
const SCHEMA: &str = "mocha.patch/v1";

impl PatchPackage {
    pub fn load(dir: impl AsRef<Path>, id: Option<String>) -> Result<Self, MochaError> {
        let source_dir = std::fs::canonicalize(dir.as_ref())?;
        if !source_dir.is_dir() {
            return Err(MochaError::Patch(format!(
                "`{}` is not a directory",
                source_dir.display()
            )));
        }

        let fallback_id = source_dir
            .file_name()
            .and_then(OsStr::to_str)
            .filter(|name| !name.is_empty())
            .unwrap_or("patch")
            .to_string();
        Self::build(
            id,
            fallback_id,
            source_dir.display().to_string(),
            read_patch_files(&source_dir)?,
        )
    }

    pub fn from_files(id: Option<String>, mut files: Vec<PatchFile>) -> Result<Self, MochaError> {
        files.sort_by(|left, right| left.relative.cmp(&right.relative));
        Self::build(id, "patch".to_string(), "<memory>".to_string(), files)
    }

    fn build(
        id: Option<String>,
        fallback_id: String,
        origin: String,
        files: Vec<PatchFile>,
    ) -> Result<Self, MochaError> {
        let manifest = match files
            .iter()
            .find(|file| file.relative == Path::new(MANIFEST))
        {
            Some(file) => parse_manifest(&file.bytes, MANIFEST)?,
            None => PatchManifest {
                schema: SCHEMA.to_string(),
                id: None,
                stages: Vec::new(),
            },
        };
        validate_manifest(&manifest)?;
        let (classes, content_hash) = index_files(&files)?;

        if classes.is_empty() && manifest.stages.is_empty() {
            return Err(MochaError::Patch(format!(
                "no class overlays or `{MANIFEST}` stages found under `{origin}`"
            )));
        }

        let bundle_id = id.or_else(|| manifest.id.clone()).unwrap_or(fallback_id);
        Ok(Self {
            id: bundle_id,
            content_hash,
            manifest,
            classes,
            files: files.into(),
        })
    }
}

fn parse_manifest(bytes: &[u8], label: &str) -> Result<PatchManifest, MochaError> {
    let manifest: PatchManifest = serde_json::from_slice(bytes)
        .map_err(|error| MochaError::Patch(format!("failed to parse `{label}`: {error}")))?;
    if manifest.schema != SCHEMA {
        return Err(MochaError::Patch(format!(
            "`{label}` uses unsupported schema `{}`; expected `{SCHEMA}`",
            manifest.schema,
        )));
    }
    Ok(manifest)
}

fn validate_manifest(manifest: &PatchManifest) -> Result<(), MochaError> {
    let mut ids = BTreeSet::new();

    for stage in &manifest.stages {
        if stage.id.trim().is_empty() {
            return Err(MochaError::Patch("stage id must not be empty".to_string()));
        }
        if !ids.insert(stage.id.clone()) {
            return Err(MochaError::Patch(format!(
                "duplicate stage id `{}`",
                stage.id
            )));
        }
        if stage.engine.trim().is_empty() {
            return Err(MochaError::Patch(format!(
                "stage `{}` must declare an engine",
                stage.id
            )));
        }
        if let Some(entry) = &stage.entry {
            validate_entry(entry)?;
        }
        for (module, binding) in &stage.imports {
            if module.trim().is_empty() || binding.trim().is_empty() {
                return Err(MochaError::Patch(format!(
                    "stage `{}` contains an empty import entry",
                    stage.id
                )));
            }
        }
        for target in &stage.targets {
            if normalize_class_name(target).is_empty() {
                return Err(MochaError::Patch(format!(
                    "stage `{}` contains an empty target",
                    stage.id
                )));
            }
        }
    }

    Ok(())
}

fn validate_entry(entry: &Path) -> Result<(), MochaError> {
    if entry.as_os_str().is_empty() {
        return Err(MochaError::Patch(
            "stage entry must not be empty".to_string(),
        ));
    }
    if entry.is_absolute() {
        return Err(MochaError::Patch(format!(
            "stage entry `{}` must be relative to the package directory",
            entry.display()
        )));
    }
    if entry.components().any(|component| {
        matches!(
            component,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return Err(MochaError::Patch(format!(
            "stage entry `{}` must not escape the package directory",
            entry.display()
        )));
    }
    Ok(())
}

pub fn read_patch_files(root: &Path) -> Result<Vec<PatchFile>, MochaError> {
    let mut files = Vec::new();
    collect_dir(root, root, &mut files)?;
    files.sort_by(|left, right| left.relative.cmp(&right.relative));
    Ok(files)
}

fn collect_dir(root: &Path, dir: &Path, output: &mut Vec<PatchFile>) -> Result<(), MochaError> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let metadata = std::fs::symlink_metadata(&path)?;

        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            collect_dir(root, &path, output)?;
        } else if metadata.is_file() {
            let relative = path
                .strip_prefix(root)
                .map_err(|error| {
                    MochaError::Patch(format!(
                        "failed to make `{}` relative to `{}`: {error}",
                        path.display(),
                        root.display()
                    ))
                })?
                .to_path_buf();
            output.push(PatchFile {
                relative,
                bytes: std::fs::read(&path)?.into(),
            });
        }
    }
    Ok(())
}

fn index_files(files: &[PatchFile]) -> Result<(Vec<ClassPatch>, String), MochaError> {
    let mut hasher = Sha256::new();
    hasher.update(b"mocha-package-v1\0");
    let mut seen = BTreeMap::new();
    let mut classes = Vec::new();

    for file in files {
        let relative = file.relative.to_string_lossy().replace('\\', "/");
        hasher.update(b"file\0");
        hasher.update(relative.as_bytes());
        hasher.update(b"\0");
        hasher.update((file.bytes.len() as u64).to_be_bytes());
        hasher.update(&file.bytes);
        hasher.update(b"\0");

        if file.relative.extension() != Some(OsStr::new("class")) {
            continue;
        }
        let class_file = parse_class_file(&file.bytes).map_err(|reason| MochaError::ClassFile {
            path: file.relative.clone(),
            reason,
        })?;

        if let Some(previous) = seen.insert(class_file.internal_name.clone(), file.relative.clone())
        {
            return Err(MochaError::Patch(format!(
                "duplicate class `{}` in `{}` and `{}`",
                class_file.internal_name,
                previous.display(),
                file.relative.display()
            )));
        }

        let digest = Sha256::digest(&file.bytes);
        classes.push(ClassPatch {
            binary_name: class_file.internal_name.replace('/', "."),
            internal_name: class_file.internal_name.clone(),
            sha256: hex_digest(&digest),
            bytes: std::sync::Arc::clone(&file.bytes),
            class_file,
        });
    }

    classes.sort_by(|left, right| left.internal_name.cmp(&right.internal_name));
    Ok((classes, hex_digest(&hasher.finalize())))
}

fn hex_digest(digest: &[u8]) -> String {
    let mut output = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(&mut output, "{byte:02x}");
    }
    output
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex_digest(&Sha256::digest(bytes))
}
