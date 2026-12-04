use ristretto_classfile::attributes::{
    Attribute, ExceptionTableEntry, Instruction, LocalVariableTable, LocalVariableTypeTable,
    TargetType, TypeAnnotation,
};

use crate::error::BuildError;

use super::stack_map::relocate_frames;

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

    pub(super) fn map(&self, old_offset: usize) -> Result<usize, BuildError> {
        if old_offset == self.old_code_len {
            return Ok(self.new_code_len);
        }
        let index = self
            .old_offsets
            .binary_search(&old_offset)
            .map_err(|_| BuildError::InvalidOffset(old_offset))?;
        Ok(self.new_offsets[self.old_to_new[index]])
    }
}

pub(super) fn relocate_instruction(
    instruction: &Instruction,
    old_offset: usize,
    new_offset: usize,
    relocation: &Relocation<'_>,
) -> Result<Instruction, BuildError> {
    let map = |relative: i32| -> Result<i32, BuildError> {
        let target = old_offset as i64 + i64::from(relative);
        let target = usize::try_from(target).map_err(|_| BuildError::OffsetOverflow)?;
        let target = relocation.map(target)?;
        i32::try_from(target as i64 - new_offset as i64).map_err(|_| BuildError::OffsetOverflow)
    };
    let narrow = |relative: i16| -> Result<i16, BuildError> {
        i16::try_from(map(i32::from(relative))?).map_err(|_| BuildError::OffsetOverflow)
    };

    let relocated = match instruction {
        Instruction::Ifeq(offset) => Instruction::Ifeq(narrow(*offset)?),
        Instruction::Ifne(offset) => Instruction::Ifne(narrow(*offset)?),
        Instruction::Iflt(offset) => Instruction::Iflt(narrow(*offset)?),
        Instruction::Ifge(offset) => Instruction::Ifge(narrow(*offset)?),
        Instruction::Ifgt(offset) => Instruction::Ifgt(narrow(*offset)?),
        Instruction::Ifle(offset) => Instruction::Ifle(narrow(*offset)?),
        Instruction::If_icmpeq(offset) => Instruction::If_icmpeq(narrow(*offset)?),
        Instruction::If_icmpne(offset) => Instruction::If_icmpne(narrow(*offset)?),
        Instruction::If_icmplt(offset) => Instruction::If_icmplt(narrow(*offset)?),
        Instruction::If_icmpge(offset) => Instruction::If_icmpge(narrow(*offset)?),
        Instruction::If_icmpgt(offset) => Instruction::If_icmpgt(narrow(*offset)?),
        Instruction::If_icmple(offset) => Instruction::If_icmple(narrow(*offset)?),
        Instruction::If_acmpeq(offset) => Instruction::If_acmpeq(narrow(*offset)?),
        Instruction::If_acmpne(offset) => Instruction::If_acmpne(narrow(*offset)?),
        Instruction::Goto(offset) => Instruction::Goto(narrow(*offset)?),
        Instruction::Jsr(offset) => Instruction::Jsr(narrow(*offset)?),
        Instruction::Ifnull(offset) => Instruction::Ifnull(narrow(*offset)?),
        Instruction::Ifnonnull(offset) => Instruction::Ifnonnull(narrow(*offset)?),
        Instruction::Goto_w(offset) => Instruction::Goto_w(map(*offset)?),
        Instruction::Jsr_w(offset) => Instruction::Jsr_w(map(*offset)?),
        Instruction::Tableswitch(table) => {
            let mut table = table.clone();
            table.default = map(table.default)?;
            table.offsets = table
                .offsets
                .iter()
                .map(|offset| map(*offset))
                .collect::<Result<_, _>>()?;
            Instruction::Tableswitch(table)
        }
        Instruction::Lookupswitch(switch) => {
            let mut switch = switch.clone();
            switch.default = map(switch.default)?;
            for offset in switch.pairs.values_mut() {
                *offset = map(*offset)?;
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
                    relocate_local_variable(variable, relocation)?;
                }
            }
            Attribute::LocalVariableTypeTable { variable_types, .. } => {
                for variable in variable_types.iter_mut() {
                    relocate_local_variable_type(variable, relocation)?;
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

fn relocate_local_variable(
    variable: &mut LocalVariableTable,
    relocation: &Relocation<'_>,
) -> Result<(), BuildError> {
    let start = relocation.map(usize::from(variable.start_pc))?;
    let end = relocation.map(usize::from(variable.start_pc) + usize::from(variable.length))?;
    variable.start_pc = offset_u16(start)?;
    variable.length = offset_u16(end - start)?;
    Ok(())
}

fn relocate_local_variable_type(
    variable: &mut LocalVariableTypeTable,
    relocation: &Relocation<'_>,
) -> Result<(), BuildError> {
    let start = relocation.map(usize::from(variable.start_pc))?;
    let end = relocation.map(usize::from(variable.start_pc) + usize::from(variable.length))?;
    variable.start_pc = offset_u16(start)?;
    variable.length = offset_u16(end - start)?;
    Ok(())
}

fn relocate_annotation(
    annotation: &mut TypeAnnotation,
    relocation: &Relocation<'_>,
) -> Result<(), BuildError> {
    match &mut annotation.target_type {
        TargetType::Offset { offset, .. } => {
            *offset = offset_u16(relocation.map(usize::from(*offset))?)?;
        }
        TargetType::TypeArgument { offset, .. } => {
            *offset = offset_u16(relocation.map(usize::from(*offset))?)?;
        }
        TargetType::LocalVar {
            local_variable_targets,
            ..
        } => {
            for target in local_variable_targets {
                let start = relocation.map(usize::from(target.start_pc))?;
                let end =
                    relocation.map(usize::from(target.start_pc) + usize::from(target.length))?;
                target.start_pc = offset_u16(start)?;
                target.length = offset_u16(end - start)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn offset_u16(offset: usize) -> Result<u16, BuildError> {
    u16::try_from(offset).map_err(|_| BuildError::OffsetOverflow)
}
