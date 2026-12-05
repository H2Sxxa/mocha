use mocha_patch_schema::transform::{ClassAccessWiden, ClassWiden, FieldWiden, MethodWiden};
use ristretto_classfile::{
    ClassAccessFlags, FieldAccessFlags, MethodAccessFlags,
    attributes::{Attribute, Instruction, NestedClassAccessFlags},
};

use crate::error::BuildError;

use super::ClassPatcher;

impl ClassPatcher {
    /// Widens the class's own access flags (and any matching `InnerClasses`
    /// attribute entry). Returns `true` if any flag changed.
    pub fn widen_class(&mut self, access: ClassWiden) -> bool {
        let mut changed = false;
        let original = self.class.access_flags;
        let mut updated = original | ClassAccessFlags::PUBLIC;
        if access == ClassWiden::Extendable {
            updated.remove(ClassAccessFlags::FINAL);
        }
        if updated != original {
            self.class.access_flags = updated;
            changed = true;
        }

        let this_class = self.class.this_class;
        for attribute in &mut self.class.attributes {
            if let Attribute::InnerClasses { classes, .. } = attribute {
                for entry in classes {
                    if entry.class_info_index != this_class {
                        continue;
                    }
                    let old_inner = entry.access_flags;
                    let mut new_inner = old_inner;
                    new_inner.remove(
                        NestedClassAccessFlags::PRIVATE | NestedClassAccessFlags::PROTECTED,
                    );
                    new_inner.insert(NestedClassAccessFlags::PUBLIC);
                    if access == ClassWiden::Extendable {
                        new_inner.remove(NestedClassAccessFlags::FINAL);
                    }
                    if new_inner != old_inner {
                        entry.access_flags = new_inner;
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    /// Widens a field's access flags (`accessible` -> `public`, `mutable` ->
    /// `public` without `final`). Returns `true` if any flag changed.
    pub fn widen_field(
        &mut self,
        name: &str,
        descriptor: &str,
        access: FieldWiden,
    ) -> Result<bool, BuildError> {
        let index = self.field_index(name, descriptor)?;
        let field = &mut self.class.fields[index];
        let original = field.access_flags;
        let mut updated = original;
        updated.remove(FieldAccessFlags::PRIVATE | FieldAccessFlags::PROTECTED);
        updated.insert(FieldAccessFlags::PUBLIC);
        if access == FieldWiden::Mutable {
            updated.remove(FieldAccessFlags::FINAL);
        }
        if updated != original {
            field.access_flags = updated;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Widens a method's access flags (`accessible` -> `public`, `extendable`
    /// -> `public` without `final`).
    ///
    /// When a `private` non-static, non-constructor method is widened, any
    /// `invokespecial` targeting that method inside this class is upgraded to
    /// `invokevirtual` so virtual dispatch and verification remain consistent.
    pub fn widen_method(
        &mut self,
        name: &str,
        descriptor: &str,
        access: MethodWiden,
    ) -> Result<bool, BuildError> {
        let index = self.method_index(name, descriptor)?;
        let actual_descriptor = self
            .class
            .constant_pool
            .try_get_utf8(self.class.methods[index].descriptor_index)?
            .to_string();

        let method = &mut self.class.methods[index];
        let original = method.access_flags;
        let was_private_instance = original.contains(MethodAccessFlags::PRIVATE)
            && !original.contains(MethodAccessFlags::STATIC)
            && name != "<init>"
            && name != "<clinit>";

        let mut updated = original;
        updated.remove(MethodAccessFlags::PRIVATE | MethodAccessFlags::PROTECTED);
        updated.insert(MethodAccessFlags::PUBLIC);
        if access == MethodWiden::Extendable {
            updated.remove(MethodAccessFlags::FINAL);
        }
        let mut changed = updated != original;
        if changed {
            method.access_flags = updated;
        }

        if was_private_instance {
            changed |= self.upgrade_self_invokespecial(name, &actual_descriptor)?;
        }
        Ok(changed)
    }

    /// Applies all class, field, and method widening rules in `spec`.
    pub fn apply_widen(&mut self, spec: &ClassAccessWiden) -> Result<bool, BuildError> {
        let mut changed = false;
        if let Some(access) = spec.access {
            changed |= self.widen_class(access);
        }
        for field in &spec.fields {
            changed |= self.widen_field(&field.name, &field.descriptor, field.access)?;
        }
        for method in &spec.methods {
            changed |= self.widen_method(&method.name, &method.descriptor, method.access)?;
        }
        Ok(changed)
    }

    fn field_index(&self, name: &str, descriptor: &str) -> Result<usize, BuildError> {
        let class_name = self.class_name()?;
        let mut matched = Vec::new();
        for (index, field) in self.class.fields.iter().enumerate() {
            let field_name = self.class.constant_pool.try_get_utf8(field.name_index)?;
            let field_desc = self
                .class
                .constant_pool
                .try_get_utf8(field.descriptor_index)?;
            if field_name.to_str_lossy() == name
                && (descriptor.is_empty() || field_desc.to_str_lossy() == descriptor)
            {
                matched.push(index);
            }
        }
        match matched.as_slice() {
            [index] => Ok(*index),
            [] => Err(BuildError::FieldNotFound {
                class: class_name,
                field: name.to_string(),
                descriptor: descriptor.to_string(),
            }),
            _ => Err(BuildError::AmbiguousField {
                class: class_name,
                field: name.to_string(),
                descriptor: descriptor.to_string(),
            }),
        }
    }

    fn upgrade_self_invokespecial(
        &mut self,
        target_name: &str,
        target_descriptor: &str,
    ) -> Result<bool, BuildError> {
        let this_name = self.class_name()?;
        let mut matching_cp = Vec::new();
        for (cp_index, _) in self.class.constant_pool.iter().enumerate() {
            let index = (cp_index + 1) as u16;
            if let Ok((class_idx, nat_idx)) = self.class.constant_pool.try_get_method_ref(index)
                && let Ok(owner) = self.class.constant_pool.try_get_class(*class_idx)
                && owner.to_str_lossy() == this_name
                && let Ok((name_idx, desc_idx)) =
                    self.class.constant_pool.try_get_name_and_type(*nat_idx)
                && let Ok(name) = self.class.constant_pool.try_get_utf8(*name_idx)
                && let Ok(desc) = self.class.constant_pool.try_get_utf8(*desc_idx)
                && name.to_str_lossy() == target_name
                && desc.to_str_lossy() == target_descriptor
            {
                matching_cp.push(index);
            }
        }
        if matching_cp.is_empty() {
            return Ok(false);
        }

        let mut changed = false;
        for method in &mut self.class.methods {
            for attribute in &mut method.attributes {
                if let Attribute::Code { code, .. } = attribute {
                    for instruction in code.iter_mut() {
                        if let Instruction::Invokespecial(cp_index) = *instruction
                            && matching_cp.contains(&cp_index)
                        {
                            *instruction = Instruction::Invokevirtual(cp_index);
                            changed = true;
                        }
                    }
                }
            }
        }
        Ok(changed)
    }
}
