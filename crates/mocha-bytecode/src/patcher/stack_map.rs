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

pub(super) fn relocate_frames(
    frames: &mut Vec<StackFrame>,
    relocation: &Relocation<'_>,
) -> Result<(), BuildError> {
    let mut previous = -1i64;
    let mut relocated = Vec::with_capacity(frames.len());
    for frame in frames.drain(..) {
        let old_target = previous + 1 + i64::from(frame.offset_delta());
        let old_target = usize::try_from(old_target).map_err(|_| BuildError::OffsetOverflow)?;
        let new_target = relocation.map(old_target)? as i64;
        let delta = new_target - previous - 1;
        let delta = u16::try_from(delta).map_err(|_| BuildError::OffsetOverflow)?;
        previous = new_target;
        relocated.push(reencode_frame(frame, delta)?);
    }
    *frames = relocated;
    Ok(())
}

impl ClassPatcher {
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
        let context = PatchContext::new(hierarchy);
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

struct PatchContext<'a> {
    hierarchy: &'a ClassHierarchy,
}

impl<'a> PatchContext<'a> {
    fn new(hierarchy: &'a ClassHierarchy) -> Self {
        Self { hierarchy }
    }
}

impl VerificationContext for PatchContext<'_> {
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

fn reencode_frame(frame: StackFrame, delta: u16) -> Result<StackFrame, BuildError> {
    let frame = match frame {
        StackFrame::SameFrame { .. } => {
            if let Ok(delta) = u8::try_from(delta) {
                if delta <= 63 {
                    StackFrame::SameFrame { frame_type: delta }
                } else {
                    StackFrame::SameFrameExtended {
                        frame_type: 251,
                        offset_delta: delta.into(),
                    }
                }
            } else {
                StackFrame::SameFrameExtended {
                    frame_type: 251,
                    offset_delta: delta,
                }
            }
        }
        StackFrame::SameLocals1StackItemFrame { stack, .. } => {
            if let Ok(delta) = u8::try_from(delta) {
                if delta <= 63 {
                    StackFrame::SameLocals1StackItemFrame {
                        frame_type: 64 + delta,
                        stack,
                    }
                } else {
                    StackFrame::SameLocals1StackItemFrameExtended {
                        frame_type: 247,
                        offset_delta: delta.into(),
                        stack,
                    }
                }
            } else {
                StackFrame::SameLocals1StackItemFrameExtended {
                    frame_type: 247,
                    offset_delta: delta,
                    stack,
                }
            }
        }
        StackFrame::SameLocals1StackItemFrameExtended { stack, .. } => {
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
        StackFrame::SameFrameExtended { .. } => StackFrame::SameFrameExtended {
            frame_type: 251,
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
    };
    Ok(frame)
}
