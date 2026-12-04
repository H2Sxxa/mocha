use std::{
    collections::BTreeSet,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use serde::Deserialize;

use crate::{
    classfile::parse_class_file,
    error::MochaError,
    model::{PatchPackage, normalize_class_name},
};

/// A package-relative description of classes that a provision stage defines.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProvisionSpec {
    #[serde(default)]
    pub host: Option<String>,
    pub classes: Vec<ProvisionClass>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProvisionClass {
    pub name: String,
    /// Package-relative classfile bytes. Generated assets use the `.chocolate` extension.
    pub asset: PathBuf,
    #[serde(default)]
    pub host: Option<String>,
}

/// A provision spec entry resolved against a loaded patch package.
#[derive(Debug, Clone)]
pub struct ResolvedProvision {
    pub name: String,
    pub host: Option<String>,
    pub bytes: Arc<[u8]>,
}

impl ProvisionSpec {
    pub fn parse(bytes: &[u8], label: &Path) -> Result<Self, MochaError> {
        let spec: Self = serde_json::from_slice(bytes).map_err(|error| {
            MochaError::Patch(format!(
                "failed to parse provision spec `{}`: {error}",
                label.display()
            ))
        })?;
        if spec.classes.is_empty() {
            return Err(MochaError::Patch(format!(
                "provision spec `{}` declares no classes",
                label.display()
            )));
        }
        Ok(spec)
    }

    pub fn resolve(
        &self,
        package: &PatchPackage,
        stage: &str,
    ) -> Result<Vec<ResolvedProvision>, MochaError> {
        let mut seen = BTreeSet::new();
        let mut classes = Vec::with_capacity(self.classes.len());

        for class in &self.classes {
            let name = normalize_class_name(&class.name);
            if name.is_empty() {
                return Err(MochaError::Patch(format!(
                    "provision stage `{stage}` contains an empty class name"
                )));
            }
            if !seen.insert(name.clone()) {
                return Err(MochaError::Patch(format!(
                    "provision stage `{stage}` declares class `{name}` more than once"
                )));
            }
            validate_asset(&class.asset, stage)?;

            let bytes = package.entry_bytes(&class.asset).ok_or_else(|| {
                MochaError::Patch(format!(
                    "provision stage `{stage}` asset `{}` is missing from the patch package",
                    class.asset.display()
                ))
            })?;
            let parsed = parse_class_file(bytes).map_err(|reason| {
                MochaError::Patch(format!(
                    "provision stage `{stage}` asset `{}` is not a valid classfile: {reason}",
                    class.asset.display()
                ))
            })?;
            if parsed.internal_name != name {
                return Err(MochaError::Patch(format!(
                    "provision stage `{stage}` declares class `{name}` but asset `{}` contains `{}`",
                    class.asset.display(),
                    parsed.internal_name
                )));
            }

            let host = class
                .host
                .as_deref()
                .or(self.host.as_deref())
                .map(normalize_class_name);
            if host.as_deref() == Some("") {
                return Err(MochaError::Patch(format!(
                    "provision stage `{stage}` class `{name}` declares an empty host"
                )));
            }

            classes.push(ResolvedProvision {
                name,
                host,
                bytes: Arc::from(bytes),
            });
        }

        Ok(classes)
    }
}

fn validate_asset(asset: &Path, stage: &str) -> Result<(), MochaError> {
    if asset.as_os_str().is_empty() {
        return Err(MochaError::Patch(format!(
            "provision stage `{stage}` contains an empty asset path"
        )));
    }
    if asset.is_absolute()
        || asset.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(MochaError::Patch(format!(
            "provision stage `{stage}` asset `{}` must be relative to the package directory",
            asset.display()
        )));
    }
    if asset.extension().and_then(|value| value.to_str()) != Some("chocolate") {
        return Err(MochaError::Patch(format!(
            "provision stage `{stage}` asset `{}` must use the `.chocolate` extension",
            asset.display()
        )));
    }
    Ok(())
}
