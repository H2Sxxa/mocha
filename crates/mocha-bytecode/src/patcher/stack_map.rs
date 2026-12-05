//! Full verifier-backed `StackMapTable` recomputation.

use ristretto_classfile::{
    JavaStr, JavaString,
    attributes::Attribute,
    verifiers::{
        bytecode::compute_stack_map,
        context::{MemberAccess, VerificationContext},
        error::Result as VerifyResult,
    },
};

use crate::error::BuildError;
use crate::hierarchy::ClassHierarchy;

use super::{ClassPatcher, HierarchySource};

impl ClassPatcher {
    /// Recomputes and replaces the `StackMapTable` for `method_index` using the
    /// current [`ClassHierarchy`].
    ///
    /// Classfiles older than version 50 (Java 6) must not contain a
    /// `StackMapTable` attribute and are left untouched.
    pub(super) fn recompute_stack_map(&mut self, method_index: usize) -> Result<(), BuildError> {
        if self.class.version.major() < 50 {
            return Ok(());
        }

        let guard = match &self.hierarchy {
            HierarchySource::Owned(_) => None,
            HierarchySource::Shared(shared) => {
                Some(shared.read().map_err(|_| BuildError::HierarchyLock)?)
            }
        };
        let hierarchy = match (&self.hierarchy, &guard) {
            (HierarchySource::Owned(hierarchy), _) => hierarchy,
            (HierarchySource::Shared(_), Some(guard)) => &**guard,
            (HierarchySource::Shared(_), None) => return Err(BuildError::HierarchyLock),
        };
        let context = PatchVerificationContext::new(hierarchy);
        let frames = compute_stack_map(&mut self.class, method_index, &context)?;
        let class_name = self.class.class_name()?.to_string();
        let Some(method) = self.class.methods.get_mut(method_index) else {
            return Err(BuildError::MethodNotFound {
                class: class_name,
                method: method_index.to_string(),
                descriptor: String::new(),
            });
        };
        let Some(Attribute::Code { attributes, .. }) = method
            .attributes
            .iter_mut()
            .find(|attribute| matches!(attribute, Attribute::Code { .. }))
        else {
            return Err(BuildError::MissingCode(method_index.to_string()));
        };

        attributes.retain(|attribute| !matches!(attribute, Attribute::StackMapTable { .. }));
        if !frames.is_empty() {
            let name_index = self.class.constant_pool.add_utf8("StackMapTable")?;
            attributes.push(Attribute::StackMapTable { name_index, frames });
        }
        Ok(())
    }
}

struct PatchVerificationContext<'a> {
    hierarchy: &'a ClassHierarchy,
}

impl<'a> PatchVerificationContext<'a> {
    fn new(hierarchy: &'a ClassHierarchy) -> Self {
        Self { hierarchy }
    }
}

impl VerificationContext for PatchVerificationContext<'_> {
    fn verify_member_access(&self, _access: &MemberAccess<'_>) -> VerifyResult<()> {
        Ok(())
    }

    fn is_subclass(&self, subclass: &JavaStr, superclass: &JavaStr) -> VerifyResult<bool> {
        Ok(self
            .hierarchy
            .is_subclass(&subclass.to_string(), &superclass.to_string()))
    }

    fn is_assignable(&self, target: &JavaStr, source: &JavaStr) -> VerifyResult<bool> {
        if target == source || target == "java/lang/Object" {
            return Ok(true);
        }
        self.is_subclass(source, target)
    }

    fn common_superclass(&self, class1: &JavaStr, class2: &JavaStr) -> VerifyResult<JavaString> {
        Ok(JavaString::from(self.hierarchy.common_superclass(
            &class1.to_string(),
            &class2.to_string(),
        )))
    }
}
