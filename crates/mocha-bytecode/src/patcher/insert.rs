//! Method-body insertion, replacement, splicing, and stack-map invalidation checks.

use std::collections::BTreeMap;

use ristretto_classfile::{
    MethodAccessFlags,
    attributes::{Attribute, Instruction, MaxStack},
};

use crate::{Insn, bootstrap::BootstrapTable, code, error::BuildError};

use super::{
    ClassPatcher, InsertPoint, SiteSelection,
    code::{code_attribute, code_length, invoke_target, is_return, max_used_local, offsets},
    relocation::{Relocation, relocate_attributes, relocate_exception_table, relocate_instruction},
};

/// Resolved target method metadata snapshot captured before editing its `Code`.
struct MethodEditContext {
    method_index: usize,
    descriptor: String,
    is_static: bool,
    old_code: Vec<Instruction>,
}

impl ClassPatcher {
    /// Insert instructions at every matching site and return the number of sites that changed.
    pub fn insert(
        &mut self,
        method_name: &str,
        descriptor: &str,
        point: &InsertPoint,
        instructions: &[Insn],
    ) -> Result<usize, BuildError> {
        self.insert_with_selection(
            method_name,
            descriptor,
            point,
            SiteSelection::default(),
            instructions,
        )
    }

    /// Insert instructions at the selected matching sites.
    pub fn insert_with_selection(
        &mut self,
        method_name: &str,
        descriptor: &str,
        point: &InsertPoint,
        selection: SiteSelection,
        instructions: &[Insn],
    ) -> Result<usize, BuildError> {
        let context = self.edit_context(method_name, descriptor)?;
        let anchors = selection.select(self.anchors(&context.old_code, point)?, method_name)?;
        if anchors.is_empty() {
            return Err(BuildError::NoReturn(method_name.to_string()));
        }

        let inserted = self.assemble_snippet(method_name, &context, instructions)?;
        let needs_stack_map_recompute = changes_stack_map(&inserted, &self.class.constant_pool)?;

        let site_count = anchors.len();
        let insertions = anchors
            .into_iter()
            .map(|anchor| (anchor, inserted.as_slice()))
            .collect::<BTreeMap<_, _>>();
        let spliced = splice(&context.old_code, insertions, BTreeMap::new())?;
        self.commit_code(
            context.method_index,
            method_name,
            &context.old_code,
            spliced,
            needs_stack_map_recompute,
        )?;
        Ok(site_count)
    }

    /// Replace instructions at every matching site and return the number of sites changed.
    pub fn replace(
        &mut self,
        method_name: &str,
        descriptor: &str,
        point: &InsertPoint,
        instructions: &[Insn],
    ) -> Result<usize, BuildError> {
        self.replace_with_selection(
            method_name,
            descriptor,
            point,
            SiteSelection::default(),
            instructions,
        )
    }

    /// Replace the selected matching instructions with `instructions`.
    ///
    /// `head`, `after invoke`, and `after index` are insertion-only positions
    /// and are rejected. Replacement always recomputes the stack map for
    /// classfile version 50 and above because removing the original instruction
    /// can change the stack shape.
    pub fn replace_with_selection(
        &mut self,
        method_name: &str,
        descriptor: &str,
        point: &InsertPoint,
        selection: SiteSelection,
        instructions: &[Insn],
    ) -> Result<usize, BuildError> {
        let context = self.edit_context(method_name, descriptor)?;
        let anchors =
            selection.select(self.replace_anchors(&context.old_code, point)?, method_name)?;
        if anchors.is_empty() {
            return Err(BuildError::NoReturn(method_name.to_string()));
        }

        let replacement = self.assemble_snippet(method_name, &context, instructions)?;
        let site_count = anchors.len();
        let replacements = anchors
            .into_iter()
            .map(|anchor| (anchor, replacement.as_slice()))
            .collect::<BTreeMap<_, _>>();
        let spliced = splice(&context.old_code, BTreeMap::new(), replacements)?;
        self.commit_code(
            context.method_index,
            method_name,
            &context.old_code,
            spliced,
            true,
        )?;
        Ok(site_count)
    }

    pub fn insert_head(
        &mut self,
        method: &str,
        descriptor: &str,
        instructions: &[Insn],
    ) -> Result<usize, BuildError> {
        self.insert(method, descriptor, &InsertPoint::Head, instructions)
    }

    pub fn insert_before_returns(
        &mut self,
        method: &str,
        descriptor: &str,
        instructions: &[Insn],
    ) -> Result<usize, BuildError> {
        self.insert(method, descriptor, &InsertPoint::Return, instructions)
    }

    pub fn insert_before_invoke(
        &mut self,
        method: &str,
        descriptor: &str,
        owner: Option<&str>,
        invoke_name: &str,
        invoke_descriptor: Option<&str>,
        instructions: &[Insn],
    ) -> Result<usize, BuildError> {
        self.insert(
            method,
            descriptor,
            &InsertPoint::Invoke {
                owner: owner.map(str::to_string),
                name: invoke_name.to_string(),
                descriptor: invoke_descriptor.map(str::to_string),
            },
            instructions,
        )
    }

    pub fn insert_after_invoke(
        &mut self,
        method: &str,
        descriptor: &str,
        owner: Option<&str>,
        invoke_name: &str,
        invoke_descriptor: Option<&str>,
        instructions: &[Insn],
    ) -> Result<usize, BuildError> {
        self.insert(
            method,
            descriptor,
            &InsertPoint::AfterInvoke {
                owner: owner.map(str::to_string),
                name: invoke_name.to_string(),
                descriptor: invoke_descriptor.map(str::to_string),
            },
            instructions,
        )
    }

    fn assemble_snippet(
        &mut self,
        method_name: &str,
        context: &MethodEditContext,
        instructions: &[Insn],
    ) -> Result<Vec<Instruction>, BuildError> {
        let mut bootstraps = BootstrapTable::new(&mut self.class.attributes, self.class.version);
        let assembled = code::assemble(
            instructions,
            &mut self.class.constant_pool,
            method_name,
            &context.descriptor,
            context.is_static,
            &mut bootstraps,
        )?;
        bootstraps.commit(&mut self.class.constant_pool)?;
        Ok(assembled)
    }

    /// Returns ordered zero-based instruction anchor positions in `code` where
    /// an insertion should be placed.
    ///
    /// Anchors range in `0..=code.len()`: `index` inserts immediately before
    /// `code[index]`, and `code.len()` appends after the last instruction.
    fn anchors(&self, code: &[Instruction], point: &InsertPoint) -> Result<Vec<usize>, BuildError> {
        match point {
            InsertPoint::Head => Ok(vec![0]),
            InsertPoint::Index { index, after } => {
                if *index >= code.len() {
                    return Err(BuildError::InstructionIndex {
                        index: *index,
                        count: code.len(),
                    });
                }
                Ok(vec![if *after { index + 1 } else { *index }])
            }
            InsertPoint::Return => Ok(code
                .iter()
                .enumerate()
                .filter_map(|(index, instruction)| is_return(instruction).then_some(index))
                .collect()),
            InsertPoint::Invoke {
                owner,
                name,
                descriptor,
            } => self.invoke_anchors(code, owner.as_deref(), name, descriptor.as_deref(), false),
            InsertPoint::AfterInvoke {
                owner,
                name,
                descriptor,
            } => self.invoke_anchors(code, owner.as_deref(), name, descriptor.as_deref(), true),
        }
    }

    fn invoke_anchors(
        &self,
        code: &[Instruction],
        owner: Option<&str>,
        name: &str,
        descriptor: Option<&str>,
        after: bool,
    ) -> Result<Vec<usize>, BuildError> {
        let mut anchors = Vec::new();
        for (index, instruction) in code.iter().enumerate() {
            let Some((actual_owner, actual_name, actual_descriptor)) =
                invoke_target(&self.class.constant_pool, instruction)
            else {
                continue;
            };
            let matches_owner = owner.is_none_or(|expected| expected == actual_owner);
            let matches_descriptor =
                descriptor.is_none_or(|expected| expected == actual_descriptor);
            if matches_owner && actual_name == name && matches_descriptor {
                anchors.push(if after { index + 1 } else { index });
            }
        }
        if anchors.is_empty() {
            let target = format!(
                "{}{}{}",
                owner.unwrap_or(""),
                name,
                descriptor.unwrap_or("")
            );
            return Err(BuildError::InvokeNotFound(target));
        }
        Ok(anchors)
    }

    fn replace_anchors(
        &self,
        code: &[Instruction],
        point: &InsertPoint,
    ) -> Result<Vec<usize>, BuildError> {
        match point {
            InsertPoint::Head => Err(BuildError::InvalidReplacePoint("head".to_string())),
            InsertPoint::AfterInvoke { .. } => {
                Err(BuildError::InvalidReplacePoint("after invoke".to_string()))
            }
            InsertPoint::Index { after: true, .. } => {
                Err(BuildError::InvalidReplacePoint("after index".to_string()))
            }
            InsertPoint::Return
            | InsertPoint::Invoke { .. }
            | InsertPoint::Index { after: false, .. } => self.anchors(code, point),
        }
    }

    fn edit_context(
        &self,
        method_name: &str,
        descriptor: &str,
    ) -> Result<MethodEditContext, BuildError> {
        let method_index = self.method_index(method_name, descriptor)?;
        let method = &self.class.methods[method_index];
        if method
            .access_flags
            .intersects(MethodAccessFlags::ABSTRACT | MethodAccessFlags::NATIVE)
        {
            return Err(BuildError::AbstractOrNative(method_name.to_string()));
        }
        let descriptor = self
            .class
            .constant_pool
            .try_get_utf8(method.descriptor_index)?
            .to_string();
        let is_static = method.access_flags.contains(MethodAccessFlags::STATIC);
        let old_code = code_attribute(method)
            .map(|(_, code)| code.clone())
            .ok_or_else(|| BuildError::MissingCode(method_name.to_string()))?;
        if old_code.is_empty() {
            return Err(BuildError::EmptyCode(method_name.to_string()));
        }
        Ok(MethodEditContext {
            method_index,
            descriptor,
            is_static,
            old_code,
        })
    }

    fn commit_code(
        &mut self,
        method_index: usize,
        method_name: &str,
        old_code: &[Instruction],
        spliced: SplicedCode,
        recompute_stack_map: bool,
    ) -> Result<(), BuildError> {
        let SplicedCode {
            mut code,
            old_to_new,
            new_offsets,
            old_code_len,
            new_code_len,
            replaced,
        } = spliced;
        let old_offsets = offsets(old_code);
        let relocation = Relocation::new(
            &old_offsets,
            &old_to_new,
            &new_offsets,
            old_code_len,
            new_code_len,
        );
        for (old_index, instruction) in old_code.iter().enumerate() {
            if replaced[old_index] || instruction.branch_offsets().next().is_none() {
                continue;
            }
            let new_index = old_to_new[old_index];
            code[new_index] = relocate_instruction(
                instruction,
                old_offsets[old_index],
                new_offsets[new_index],
                &relocation,
            )?;
        }

        let method = &mut self.class.methods[method_index];
        let attribute = method
            .attributes
            .iter_mut()
            .find_map(|attribute| match attribute {
                Attribute::Code {
                    max_stack,
                    max_locals,
                    code,
                    exception_table,
                    attributes,
                    ..
                } => Some((max_stack, max_locals, code, exception_table, attributes)),
                _ => None,
            })
            .ok_or_else(|| BuildError::MissingCode(method_name.to_string()))?;
        let (max_stack, max_locals, code_slot, exception_table, attributes) = attribute;
        *code_slot = code;
        *exception_table = relocate_exception_table(exception_table, &relocation)?;
        relocate_attributes(attributes, &relocation)?;
        let pool = &self.class.constant_pool;
        *max_stack = code_slot
            .as_slice()
            .max_stack_with_exception_table(pool, exception_table)
            .map_err(BuildError::from)?;
        *max_locals = (*max_locals).max(max_used_local(code_slot)?);
        if recompute_stack_map {
            self.recompute_stack_map(method_index)?;
        }
        Ok(())
    }
}

/// Output of splicing insertions and replacements into an existing instruction list.
struct SplicedCode {
    code: Vec<Instruction>,
    /// Maps each original instruction index `i` to the spliced index of original
    /// instruction `i` (or the start of its replacement). Insertions keyed at `i`
    /// are placed immediately *before* `old_to_new[i]`.
    old_to_new: Vec<usize>,
    new_offsets: Vec<usize>,
    old_code_len: usize,
    new_code_len: usize,
    replaced: Vec<bool>,
}

/// Splices `insertions` (placed before position `p` in `0..=old_code.len()`) and
/// `replacements` (replacing `old_code[p]`) into a new instruction vector.
fn splice(
    old_code: &[Instruction],
    insertions: BTreeMap<usize, &[Instruction]>,
    replacements: BTreeMap<usize, &[Instruction]>,
) -> Result<SplicedCode, BuildError> {
    let old_code_len = code_length(old_code);
    let mut code = Vec::with_capacity(
        old_code.len() + insertions.values().map(|extra| extra.len()).sum::<usize>(),
    );
    let mut old_to_new = vec![0usize; old_code.len()];
    let mut replaced = vec![false; old_code.len()];
    for position in 0..=old_code.len() {
        if let Some(extra) = insertions.get(&position) {
            code.extend(extra.iter().cloned());
        }
        if position < old_code.len() {
            old_to_new[position] = code.len();
            if let Some(replacement) = replacements.get(&position) {
                code.extend(replacement.iter().cloned());
                replaced[position] = true;
            } else {
                code.push(old_code[position].clone());
            }
        }
    }
    let new_offsets = offsets(&code);
    let new_code_len = code_length(&code);
    if new_code_len > u16::MAX as usize {
        return Err(BuildError::CodeTooLarge(new_code_len));
    }
    Ok(SplicedCode {
        code,
        old_to_new,
        new_offsets,
        old_code_len,
        new_code_len,
        replaced,
    })
}

fn is_local_store(instruction: &Instruction) -> bool {
    matches!(
        instruction,
        Instruction::Istore(_)
            | Instruction::Istore_0
            | Instruction::Istore_1
            | Instruction::Istore_2
            | Instruction::Istore_3
            | Instruction::Lstore(_)
            | Instruction::Lstore_0
            | Instruction::Lstore_1
            | Instruction::Lstore_2
            | Instruction::Lstore_3
            | Instruction::Fstore(_)
            | Instruction::Fstore_0
            | Instruction::Fstore_1
            | Instruction::Fstore_2
            | Instruction::Fstore_3
            | Instruction::Dstore(_)
            | Instruction::Dstore_0
            | Instruction::Dstore_1
            | Instruction::Dstore_2
            | Instruction::Dstore_3
            | Instruction::Astore(_)
            | Instruction::Astore_0
            | Instruction::Astore_1
            | Instruction::Astore_2
            | Instruction::Astore_3
            | Instruction::Iinc(..)
    )
}

/// Returns `true` when inserting `instructions` requires full `StackMapTable`
/// recomputation rather than offset-only frame relocation.
///
/// Recomputation is required if the snippet:
/// 1. introduces internal control flow (any branch instruction),
/// 2. mutates any local-variable slot (`*store*` or `iinc`), or
/// 3. leaves a non-zero net operand-stack delta.
fn changes_stack_map(
    instructions: &[Instruction],
    pool: &ristretto_classfile::ConstantPool<'_>,
) -> Result<bool, BuildError> {
    let mut net_stack_delta = 0i32;
    for instruction in instructions {
        if instruction.branch_offsets().next().is_some() || is_local_store(instruction) {
            return Ok(true);
        }
        net_stack_delta += i32::from(instruction.stack_delta(pool)?);
    }
    Ok(net_stack_delta != 0)
}
