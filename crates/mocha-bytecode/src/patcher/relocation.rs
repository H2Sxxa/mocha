//! Bytecode offset relocation for branches, exception tables, debug tables,
//! type annotations, and `StackMapTable` frames.

use ristretto_classfile::attributes::{
    Attribute, ExceptionTableEntry, Instruction, TargetType, TypeAnnotation,
};

use crate::error::BuildError;

use super::stack_map::relocate_frames;

/// Mapping from original bytecode offsets to spliced bytecode offsets.
///
/// # Invariants
///
/// - `old_offsets[i]` is the starting bytecode offset of original instruction `i`,
///   strictly increasing.
/// - `old_to_new[i]` is the instruction index in the spliced stream where
///   original instruction `i` (or its replacement sequence) begins.
/// - `new_offsets[j]` is the starting bytecode offset of spliced instruction `j`.
/// - `old_code_len` and `new_code_len` are the exclusive end-of-code byte offsets,
///   which are valid range-end markers for exception handlers and debug tables.
pub(super) struct Relocation<'a> {
    old_offsets: &'a [usize],
    old_to_new: &'a [usize],
    new_offsets: &'a [usize],
    old_code_len: usize,
    new_code_len: usize,
}

impl<'a> Relocation<'a> {
    pub(super) fn new(
        old_offsets: &'a [usize],
        old_to_new: &'a [usize],
        new_offsets: &'a [usize],
        old_code_len: usize,
        new_code_len: usize,
    ) -> Self {
        Self {
            old_offsets,
            old_to_new,
            new_offsets,
            old_code_len,
            new_code_len,
        }
    }

    /// Maps an original bytecode offset (including the exclusive `old_code_len`
    /// end-of-code boundary) to its corresponding offset in the spliced method.
    pub(super) fn map(&self, old_offset: usize) -> Result<usize, BuildError> {
        if old_offset == self.old_code_len {
            return Ok(self.new_code_len);
        }
        let instruction_index = self
            .old_offsets
            .binary_search(&old_offset)
            .map_err(|_| BuildError::InvalidOffset(old_offset))?;
        Ok(self.new_offsets[self.old_to_new[instruction_index]])
    }
}

/// Rewrites relative branch and switch offsets on an original instruction from
/// `old_offset` to `new_offset` using `relocation`.
pub(super) fn relocate_instruction(
    instruction: &Instruction,
    old_offset: usize,
    new_offset: usize,
    relocation: &Relocation<'_>,
) -> Result<Instruction, BuildError> {
    let map_wide = |relative: i32| -> Result<i32, BuildError> {
        let old_target = old_offset as i64 + i64::from(relative);
        let old_target = usize::try_from(old_target).map_err(|_| BuildError::OffsetOverflow)?;
        let new_target = relocation.map(old_target)?;
        i32::try_from(new_target as i64 - new_offset as i64).map_err(|_| BuildError::OffsetOverflow)
    };
    let map_narrow = |relative: i16| -> Result<i16, BuildError> {
        i16::try_from(map_wide(i32::from(relative))?).map_err(|_| BuildError::OffsetOverflow)
    };

    let relocated = match instruction {
        Instruction::Ifeq(offset) => Instruction::Ifeq(map_narrow(*offset)?),
        Instruction::Ifne(offset) => Instruction::Ifne(map_narrow(*offset)?),
        Instruction::Iflt(offset) => Instruction::Iflt(map_narrow(*offset)?),
        Instruction::Ifge(offset) => Instruction::Ifge(map_narrow(*offset)?),
        Instruction::Ifgt(offset) => Instruction::Ifgt(map_narrow(*offset)?),
        Instruction::Ifle(offset) => Instruction::Ifle(map_narrow(*offset)?),
        Instruction::If_icmpeq(offset) => Instruction::If_icmpeq(map_narrow(*offset)?),
        Instruction::If_icmpne(offset) => Instruction::If_icmpne(map_narrow(*offset)?),
        Instruction::If_icmplt(offset) => Instruction::If_icmplt(map_narrow(*offset)?),
        Instruction::If_icmpge(offset) => Instruction::If_icmpge(map_narrow(*offset)?),
        Instruction::If_icmpgt(offset) => Instruction::If_icmpgt(map_narrow(*offset)?),
        Instruction::If_icmple(offset) => Instruction::If_icmple(map_narrow(*offset)?),
        Instruction::If_acmpeq(offset) => Instruction::If_acmpeq(map_narrow(*offset)?),
        Instruction::If_acmpne(offset) => Instruction::If_acmpne(map_narrow(*offset)?),
        Instruction::Goto(offset) => Instruction::Goto(map_narrow(*offset)?),
        Instruction::Jsr(offset) => Instruction::Jsr(map_narrow(*offset)?),
        Instruction::Ifnull(offset) => Instruction::Ifnull(map_narrow(*offset)?),
        Instruction::Ifnonnull(offset) => Instruction::Ifnonnull(map_narrow(*offset)?),
        Instruction::Goto_w(offset) => Instruction::Goto_w(map_wide(*offset)?),
        Instruction::Jsr_w(offset) => Instruction::Jsr_w(map_wide(*offset)?),
        Instruction::Tableswitch(table) => {
            let mut table = table.clone();
            table.default = map_wide(table.default)?;
            table.offsets = table
                .offsets
                .iter()
                .map(|offset| map_wide(*offset))
                .collect::<Result<_, _>>()?;
            Instruction::Tableswitch(table)
        }
        Instruction::Lookupswitch(switch) => {
            let mut switch = switch.clone();
            switch.default = map_wide(switch.default)?;
            for offset in switch.pairs.values_mut() {
                *offset = map_wide(*offset)?;
            }
            Instruction::Lookupswitch(switch)
        }
        other if other.branch_offsets().next().is_some() => {
            return Err(BuildError::UnsupportedBranch);
        }
        other => other.clone(),
    };
    Ok(relocated)
}

/// Relocates every `[start_pc, end_pc)` protected range and `handler_pc` in a
/// method's exception table.
pub(super) fn relocate_exception_table(
    table: &[ExceptionTableEntry],
    relocation: &Relocation<'_>,
) -> Result<Vec<ExceptionTableEntry>, BuildError> {
    table
        .iter()
        .map(|entry| {
            let start = relocation.map(usize::from(entry.range_pc.start))?;
            let end = relocation.map(usize::from(entry.range_pc.end))?;
            let handler = relocation.map(usize::from(entry.handler_pc))?;
            Ok(ExceptionTableEntry {
                range_pc: offset_u16(start)?..offset_u16(end)?,
                handler_pc: offset_u16(handler)?,
                catch_type: entry.catch_type,
            })
        })
        .collect()
}

/// Relocates code-scoped attributes (`LineNumberTable`, `LocalVariableTable`,
/// `LocalVariableTypeTable`, `StackMapTable`, and runtime type annotations).
pub(super) fn relocate_attributes(
    attributes: &mut [Attribute],
    relocation: &Relocation<'_>,
) -> Result<(), BuildError> {
    for attribute in attributes {
        match attribute {
            Attribute::LineNumberTable { line_numbers, .. } => {
                for line in line_numbers.iter_mut() {
                    line.start_pc = offset_u16(relocation.map(usize::from(line.start_pc))?)?;
                }
            }
            Attribute::LocalVariableTable { variables, .. } => {
                for variable in variables.iter_mut() {
                    let (start_pc, length) =
                        relocate_pc_range(variable.start_pc, variable.length, relocation)?;
                    variable.start_pc = start_pc;
                    variable.length = length;
                }
            }
            Attribute::LocalVariableTypeTable { variable_types, .. } => {
                for variable in variable_types.iter_mut() {
                    let (start_pc, length) =
                        relocate_pc_range(variable.start_pc, variable.length, relocation)?;
                    variable.start_pc = start_pc;
                    variable.length = length;
                }
            }
            Attribute::StackMapTable { frames, .. } => {
                relocate_frames(frames, relocation)?;
            }
            Attribute::RuntimeVisibleTypeAnnotations {
                type_annotations, ..
            }
            | Attribute::RuntimeInvisibleTypeAnnotations {
                type_annotations, ..
            } => {
                for annotation in type_annotations.iter_mut() {
                    relocate_annotation(annotation, relocation)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Relocates a `[start_pc, start_pc + length)` bytecode range used by debug
/// tables and local-variable type annotations.
fn relocate_pc_range(
    start_pc: u16,
    length: u16,
    relocation: &Relocation<'_>,
) -> Result<(u16, u16), BuildError> {
    let start = relocation.map(usize::from(start_pc))?;
    let end = relocation.map(usize::from(start_pc) + usize::from(length))?;
    Ok((offset_u16(start)?, offset_u16(end - start)?))
}

fn relocate_annotation(
    annotation: &mut TypeAnnotation,
    relocation: &Relocation<'_>,
) -> Result<(), BuildError> {
    match &mut annotation.target_type {
        TargetType::Offset { offset, .. } | TargetType::TypeArgument { offset, .. } => {
            *offset = offset_u16(relocation.map(usize::from(*offset))?)?;
        }
        TargetType::LocalVar {
            local_variable_targets,
            ..
        } => {
            for target in local_variable_targets {
                let (start_pc, length) =
                    relocate_pc_range(target.start_pc, target.length, relocation)?;
                target.start_pc = start_pc;
                target.length = length;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn offset_u16(offset: usize) -> Result<u16, BuildError> {
    u16::try_from(offset).map_err(|_| BuildError::OffsetOverflow)
}
