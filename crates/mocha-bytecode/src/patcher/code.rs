use ristretto_classfile::{
    ConstantPool,
    attributes::{Attribute, Instruction},
};

use crate::error::BuildError;

pub(super) fn code_attribute(
    method: &ristretto_classfile::Method,
) -> Option<(u16, &Vec<Instruction>)> {
    method
        .attributes
        .iter()
        .find_map(|attribute| match attribute {
            Attribute::Code {
                max_locals, code, ..
            } => Some((*max_locals, code)),
            _ => None,
        })
}

pub(super) fn offsets(code: &[Instruction]) -> Vec<usize> {
    Instruction::with_offsets(code)
        .map(|(offset, _)| offset)
        .collect()
}

pub(super) fn code_length(code: &[Instruction]) -> usize {
    match (code.last(), offsets(code).last()) {
        (Some(instruction), Some(offset)) => offset + instruction.byte_len(*offset),
        _ => 0,
    }
}

pub(super) fn max_used_local(code: &[Instruction]) -> Result<u16, BuildError> {
    let mut max = 0u16;
    for instruction in code {
        if let Some(index) = instruction.max_locals_index()? {
            max = max.max(index + 1);
        }
    }
    Ok(max)
}

pub(super) fn is_return(instruction: &Instruction) -> bool {
    matches!(
        instruction,
        Instruction::Return
            | Instruction::Ireturn
            | Instruction::Lreturn
            | Instruction::Freturn
            | Instruction::Dreturn
            | Instruction::Areturn
    )
}

pub(super) fn invoke_target(
    pool: &ConstantPool<'_>,
    instruction: &Instruction,
) -> Option<(String, String, String)> {
    let (owner, name_and_type) = match instruction {
        Instruction::Invokestatic(index)
        | Instruction::Invokevirtual(index)
        | Instruction::Invokespecial(index) => pool.try_get_method_ref(*index).ok()?,
        Instruction::Invokeinterface(index, _) => pool.try_get_interface_method_ref(*index).ok()?,
        _ => return None,
    };
    let owner = pool.try_get_class(*owner).ok()?.to_string();
    let (name, descriptor) = pool.try_get_name_and_type(*name_and_type).ok()?;
    Some((
        owner,
        pool.try_get_utf8(*name).ok()?.to_string(),
        pool.try_get_utf8(*descriptor).ok()?.to_string(),
    ))
}
