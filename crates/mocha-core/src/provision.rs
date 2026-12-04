use std::{
    collections::BTreeSet,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use serde::Deserialize;

use crate::{
    classfile::{ClassFileInfo, is_valid_method_descriptor, parse_class_file},
    error::MochaError,
    model::{PatchPackage, normalize_class_name},
};

const ACC_NATIVE: u16 = 0x0100;
const ACC_ABSTRACT: u16 = 0x0400;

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
    #[serde(default)]
    pub natives: Vec<NativeMethodSpec>,
}

/// A native method declared by a provisioned class and bound through `RegisterNatives`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeMethodSpec {
    pub name: String,
    pub descriptor: String,
}

/// A provision spec entry resolved against a loaded patch package.
#[derive(Debug, Clone)]
pub struct ResolvedProvision {
    pub name: String,
    pub host: Option<String>,
    pub bytes: Arc<[u8]>,
    pub natives: Vec<NativeMethodSpec>,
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
            validate_natives(stage, &name, &class.natives, &parsed)?;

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
                natives: class.natives.clone(),
            });
        }

        Ok(classes)
    }
}

fn validate_natives(
    stage: &str,
    class_name: &str,
    declared: &[NativeMethodSpec],
    parsed: &ClassFileInfo,
) -> Result<(), MochaError> {
    let mut seen = BTreeSet::new();
    for native in declared {
        let name = native.name.trim();
        let descriptor = native.descriptor.trim();
        if name.is_empty() {
            return Err(MochaError::Patch(format!(
                "provision stage `{stage}` class `{class_name}` contains an empty native method name"
            )));
        }
        if !is_valid_method_descriptor(descriptor) {
            return Err(MochaError::Patch(format!(
                "provision stage `{stage}` class `{class_name}` native `{name}` has invalid descriptor `{}`",
                native.descriptor
            )));
        }
        if !seen.insert((name.to_string(), descriptor.to_string())) {
            return Err(MochaError::Patch(format!(
                "provision stage `{stage}` class `{class_name}` declares native `{name}{descriptor}` more than once"
            )));
        }

        let method = parsed
            .methods
            .iter()
            .find(|method| method.name == name && method.descriptor == descriptor)
            .ok_or_else(|| {
                MochaError::Patch(format!(
                    "provision stage `{stage}` class `{class_name}` has no method `{name}{descriptor}` to bind as native"
                ))
            })?;
        if method.access_flags & ACC_NATIVE == 0 {
            return Err(MochaError::Patch(format!(
                "provision stage `{stage}` class `{class_name}` method `{name}{descriptor}` is not native"
            )));
        }
        if method.access_flags & ACC_ABSTRACT != 0 {
            return Err(MochaError::Patch(format!(
                "provision stage `{stage}` class `{class_name}` native `{name}{descriptor}` must not be abstract"
            )));
        }
    }

    for method in &parsed.methods {
        if method.access_flags & ACC_NATIVE == 0 {
            continue;
        }
        let declared = declared.iter().any(|native| {
            native.name.trim() == method.name && native.descriptor.trim() == method.descriptor
        });
        if !declared {
            return Err(MochaError::Patch(format!(
                "provision stage `{stage}` class `{class_name}` native method `{}{}` is not declared in `natives`",
                method.name, method.descriptor
            )));
        }
    }

    Ok(())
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
