//! `StackMapTable` frame relocation and full verifier-backed recomputation.

use ristretto_classfile::{
    JavaStr, JavaString,
    attributes::{Attribute, StackFrame},
    verifiers::{
        bytecode::compute_stack_map,
        context::{MemberAccess, VerificationContext},
        error::Result as VerifyResult,
    },
};

use crate::error::BuildError;
use crate::hierarchy::ClassHierarchy;

use super::relocation::Relocation;
use super::{ClassPatcher, HierarchySource};

/// Maximum `offset_delta` that fits in the compact `same_frame` (0..=63) and
/// `same_locals_1_stack_item_frame` (64..=127) encodings.
const COMPACT_FRAME_MAX_DELTA: u16 = 63;

/// Relocates existing `StackMapTable` frame deltas without changing frame types.
///
/// Per JVMS §4.7.4, each frame stores a differential `offset_delta`:
/// - For the first frame, `bytecode_offset = offset_delta` (modeled by `previous_offset = -1`).
/// - For each subsequent frame, `bytecode_offset = previous_offset + 1 + offset_delta`.
///
/// Compact frames whose relocated delta exceeds [`COMPACT_FRAME_MAX_DELTA`] are
/// automatically promoted to their extended encodings.
pub(super) fn relocate_frames(
    frames: &mut Vec<StackFrame>,
    relocation: &Relocation<'_>,
) -> Result<(), BuildError> {
    let mut previous_offset = -1i64;
    let mut relocated = Vec::with_capacity(frames.len());
    for frame in frames.drain(..) {
        let old_target = previous_offset + 1 + i64::from(frame.offset_delta());
        let old_target = usize::try_from(old_target).map_err(|_| BuildError::OffsetOverflow)?;
        let new_target = relocation.map(old_target)? as i64;
        let delta = new_target - previous_offset - 1;
        let delta = u16::try_from(delta).map_err(|_| BuildError::OffsetOverflow)?;
        previous_offset = new_target;
        relocated.push(reencode_frame(frame, delta));
    }
    *frames = relocated;
    Ok(())
}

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

fn reencode_frame(frame: StackFrame, delta: u16) -> StackFrame {
    match frame {
        StackFrame::SameFrame { .. } if delta <= COMPACT_FRAME_MAX_DELTA => StackFrame::SameFrame {
            frame_type: delta as u8,
        },
        StackFrame::SameFrame { .. } | StackFrame::SameFrameExtended { .. } => {
            StackFrame::SameFrameExtended {
                frame_type: 251,
                offset_delta: delta,
            }
        }
        StackFrame::SameLocals1StackItemFrame { stack, .. } if delta <= COMPACT_FRAME_MAX_DELTA => {
            StackFrame::SameLocals1StackItemFrame {
                frame_type: 64 + delta as u8,
                stack,
            }
        }
        StackFrame::SameLocals1StackItemFrame { stack, .. }
        | StackFrame::SameLocals1StackItemFrameExtended { stack, .. } => {
            StackFrame::SameLocals1StackItemFrameExtended {
                frame_type: 247,
                offset_delta: delta,
                stack,
            }
        }
        StackFrame::ChopFrame { frame_type, .. } => StackFrame::ChopFrame {
            frame_type,
            offset_delta: delta,
        },
        StackFrame::AppendFrame {
            frame_type, locals, ..
        } => StackFrame::AppendFrame {
            frame_type,
            offset_delta: delta,
            locals,
        },
        StackFrame::FullFrame { locals, stack, .. } => StackFrame::FullFrame {
            frame_type: 255,
            offset_delta: delta,
            locals,
            stack,
        },
    }
}
