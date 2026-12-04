pub mod jdwp;
pub mod mock;
pub mod native_agent;

use crate::{
    error::MochaError,
    model::{ApplyReport, BackendKind, BackendProbe, JvmSnapshot, PatchPackage},
};

pub trait HotfixBackend: Send + Sync {
    fn kind(&self) -> BackendKind;
    fn probe(&self, target: &JvmSnapshot) -> BackendProbe;
    fn apply(
        &self,
        target: &JvmSnapshot,
        package: &PatchPackage,
    ) -> Result<ApplyReport, MochaError>;

    fn supports_stages(&self) -> bool {
        false
    }
}
