use crate::{
    error::MochaError,
    model::{ApplyReport, BackendKind, BackendProbe, JvmSnapshot, PatchPackage},
};

use super::HotfixBackend;

pub struct MockBackend;

impl HotfixBackend for MockBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Mock
    }

    fn probe(&self, target: &JvmSnapshot) -> BackendProbe {
        BackendProbe::available(
            self.kind(),
            format!("mock backend for pid {} (no JVM is modified)", target.pid),
        )
    }

    fn apply(
        &self,
        _target: &JvmSnapshot,
        package: &PatchPackage,
    ) -> Result<ApplyReport, MochaError> {
        let mut applied = package
            .classes
            .iter()
            .map(|class| class.internal_name.clone())
            .collect::<Vec<_>>();
        applied.extend(
            package
                .manifest
                .stages
                .iter()
                .map(|stage| format!("stage:{}", stage.id)),
        );
        Ok(ApplyReport {
            backend: self.kind(),
            patch_id: package.id.clone(),
            applied,
            message: "mock backend completed; no JVM was modified".to_string(),
        })
    }
}
