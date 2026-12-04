use mocha_core::{
    model::{PatchPackage, StageSpec},
    provision::ProvisionSpec,
};

use crate::engine::{ProvisionFactory, ProvisionedClass};

pub struct ProvisionEngineFactory;

impl ProvisionFactory for ProvisionEngineFactory {
    fn prepare(
        &self,
        package: &PatchPackage,
        stage: &StageSpec,
    ) -> Result<Vec<ProvisionedClass>, String> {
        let entry = stage.entry.as_ref().ok_or_else(|| {
            format!(
                "provision stage `{}` requires an `entry` pointing at a provision spec",
                stage.id
            )
        })?;
        let bytes = package.entry_bytes(entry).ok_or_else(|| {
            format!(
                "provision stage `{}` entry `{}` is missing from the patch package",
                stage.id,
                entry.display()
            )
        })?;
        let spec = ProvisionSpec::parse(bytes, entry).map_err(|error| error.to_string())?;
        let resolved = spec
            .resolve(package, &stage.id)
            .map_err(|error| error.to_string())?;
        Ok(resolved
            .into_iter()
            .map(|class| ProvisionedClass {
                name: class.name,
                host: class.host,
                bytes: class.bytes,
                natives: class.natives,
            })
            .collect())
    }
}
