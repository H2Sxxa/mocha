use std::path::PathBuf;

use mocha_core::{
    error::MochaError,
    model::{PatchPackage, StageMode},
    provision::ProvisionSpec,
};

pub(crate) fn run(patch: PathBuf) -> Result<(), MochaError> {
    let source = patch.display().to_string();
    let package = PatchPackage::load(patch, None)?;
    println!("patch:   {}", package.id);
    println!("hash:    {}", package.content_hash);
    println!("source:  {source}");
    println!("classes: {}", package.classes.len());
    for class in &package.classes {
        println!(
            "  {:<40} major={:<3} fields={:<3} methods={:<3} sha256={}",
            class.binary_name,
            class.class_file.major_version,
            class.class_file.field_count,
            class.class_file.method_count,
            &class.sha256[..class.sha256.len().min(12)]
        );
    }
    println!("stages: {}", package.manifest.stages.len());
    let mut stages = package.manifest.stages.iter().collect::<Vec<_>>();
    stages.sort_by(|left, right| {
        left.order
            .cmp(&right.order)
            .then_with(|| left.id.cmp(&right.id))
    });
    for stage in stages {
        let entry = stage
            .entry
            .as_ref()
            .map(|entry| entry.display().to_string())
            .unwrap_or_else(|| "-".to_string());
        let provisioned = if stage.mode == StageMode::Provision {
            Some(resolve_provision(&package, stage)?)
        } else {
            None
        };
        let targets = if stage.mode == StageMode::Provision {
            "-".to_string()
        } else if stage.targets.is_empty() {
            "*".to_string()
        } else {
            stage.targets.join(",")
        };
        println!(
            "  {} engine={} mode={} entry={} targets={}",
            stage.id,
            stage.engine,
            stage.mode.as_str(),
            entry,
            targets
        );
        if let Some(classes) = provisioned {
            for class in classes {
                let host = class.host.as_deref().unwrap_or("<bootstrap>");
                println!(
                    "    defines {:<48} host={}",
                    class.name.replace('/', "."),
                    host.replace('/', ".")
                );
                for native in &class.natives {
                    println!("      native {}{}", native.name, native.descriptor);
                }
            }
        }
    }
    Ok(())
}

fn resolve_provision(
    package: &PatchPackage,
    stage: &mocha_core::model::StageSpec,
) -> Result<Vec<mocha_core::provision::ResolvedProvision>, MochaError> {
    let entry = stage.entry.as_ref().ok_or_else(|| {
        MochaError::Patch(format!(
            "provision stage `{}` requires an `entry` pointing at a provision spec",
            stage.id
        ))
    })?;
    let bytes = package.entry_bytes(entry).ok_or_else(|| {
        MochaError::Patch(format!(
            "provision stage `{}` entry `{}` is missing from the patch package",
            stage.id,
            entry.display()
        ))
    })?;
    let spec = ProvisionSpec::parse(bytes, entry)?;
    spec.resolve(package, &stage.id)
}
