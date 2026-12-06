use std::collections::BTreeMap;

use ristretto_classfile::{
    ConstantPool,
    attributes::{ExceptionTableEntry, Instruction},
};

use crate::bootstrap::BootstrapTable;
use crate::error::BuildError;
use crate::types::{LocalKind, Type, method_arguments};

use super::{BranchOp, FieldOp, Insn, InvokeOp, Label};

pub(crate) struct ResolvedCode {
    pub instructions: Vec<Instruction>,
    pub max_stack: u16,
    pub max_locals: u16,
    pub exception_table: Vec<ExceptionTableEntry>,
}

pub(super) enum Slot {
    Label(Label),
    Insn(Instruction),
    Branch {
        op: BranchOp,
        target: Label,
        wide: bool,
    },
}

fn slot_len(slot: &Slot, offset: usize) -> usize {
    match slot {
        Slot::Label(_) => 0,
        Slot::Insn(instruction) => instruction.byte_len(offset),
        Slot::Branch { wide: true, .. } => 5,
        Slot::Branch { wide: false, .. } => 3,
    }
}

/// Assign byte offsets and rewrite branch operands. `Goto` is widened to `Goto_w` when needed.
pub(super) fn layout(
    slots: &mut [Slot],
) -> Result<(Vec<Instruction>, Vec<usize>, BTreeMap<Label, usize>), BuildError> {
    loop {
        let mut label_offsets = BTreeMap::new();
        let mut offsets = Vec::with_capacity(slots.len());
        let mut cursor = 0usize;
        for slot in slots.iter() {
            offsets.push(cursor);
            if let Slot::Label(label) = slot
                && label_offsets.insert(*label, cursor).is_some()
            {
                return Err(BuildError::DuplicateLabel(label.0));
            }
            cursor += slot_len(slot, cursor);
        }

        let mut widen = None;
        for (index, slot) in slots.iter().enumerate() {
            let Slot::Branch {
                op,
                target,
                wide: false,
            } = slot
            else {
                continue;
            };
            let target_offset = *label_offsets
                .get(target)
                .ok_or(BuildError::UnknownLabel(target.0))?;
            let distance = target_offset as i64 - offsets[index] as i64;
            if i16::try_from(distance).is_ok() {
                continue;
            }
            if op.has_wide_form() {
                widen = Some(index);
                break;
            }
            return Err(BuildError::BranchOutOfRange(target.0));
        }

        if let Some(index) = widen {
            if let Slot::Branch { wide, .. } = &mut slots[index] {
                *wide = true;
            }
            continue;
        }

        let mut instructions = Vec::new();
        let mut instruction_offsets = Vec::new();
        for (index, slot) in slots.iter().enumerate() {
            match slot {
                Slot::Label(_) => {}
                Slot::Insn(instruction) => {
                    instructions.push(instruction.clone());
                    instruction_offsets.push(offsets[index]);
                }
                Slot::Branch { op, target, wide } => {
                    let target_offset = *label_offsets
                        .get(target)
                        .ok_or(BuildError::UnknownLabel(target.0))?;
                    let distance = target_offset as i64 - offsets[index] as i64;
                    let instruction = if *wide {
                        let distance = i32::try_from(distance)
                            .map_err(|_| BuildError::BranchOutOfRange(target.0))?;
                        Instruction::Goto_w(distance)
                    } else {
                        let distance = i16::try_from(distance)
                            .map_err(|_| BuildError::BranchOutOfRange(target.0))?;
                        op.narrow(distance)
                    };
                    instructions.push(instruction);
                    instruction_offsets.push(offsets[index]);
                }
            }
        }

        return Ok((instructions, instruction_offsets, label_offsets));
    }
}

pub(super) fn max_locals(
    instructions: &[Instruction],
    descriptor: &str,
    is_static: bool,
) -> Result<u16, BuildError> {
    let mut locals = parameter_slots(descriptor)?;
    if !is_static {
        locals += 1;
    }
    for instruction in instructions {
        if let Some(index) = instruction.max_locals_index()? {
            locals = locals.max(index + 1);
        }
    }
    Ok(locals)
}

pub(crate) fn parameter_slots(descriptor: &str) -> Result<u16, BuildError> {
    let bytes = descriptor.as_bytes();
    if bytes.first() != Some(&b'(') {
        return Err(BuildError::Descriptor(descriptor.to_string()));
    }

    let mut index = 1usize;
    let mut slots = 0u16;
    while index < bytes.len() {
        match bytes[index] {
            b')' => return Ok(slots),
            b'B' | b'C' | b'F' | b'I' | b'S' | b'Z' => {
                slots += 1;
                index += 1;
            }
            b'J' | b'D' => {
                slots += 2;
                index += 1;
            }
            b'L' => {
                let end = descriptor[index..]
                    .find(';')
                    .ok_or_else(|| BuildError::Descriptor(descriptor.to_string()))?;
                index += end + 1;
                slots += 1;
            }
            b'[' => {
                let mut component = index;
                while component < bytes.len() && bytes[component] == b'[' {
                    component += 1;
                }
                match bytes.get(component) {
                    Some(b'L') => {
                        let end = descriptor[component..]
                            .find(';')
                            .ok_or_else(|| BuildError::Descriptor(descriptor.to_string()))?;
                        index = component + end + 1;
                    }
                    Some(b'B' | b'C' | b'D' | b'F' | b'I' | b'J' | b'S' | b'Z') => {
                        index = component + 1;
                    }
                    _ => return Err(BuildError::Descriptor(descriptor.to_string())),
                }
                slots += 1;
            }
            _ => return Err(BuildError::Descriptor(descriptor.to_string())),
        }
    }

    Err(BuildError::Descriptor(descriptor.to_string()))
}

pub(super) fn resolve_insn(
    insn: &Insn,
    pool: &mut ConstantPool<'_>,
    method: &str,
    arguments: &[Type],
    is_static: bool,
    bootstraps: &mut BootstrapTable<'_>,
) -> Result<Instruction, BuildError> {
    let instruction = match insn {
        Insn::Label(_) => unreachable!("labels are lowered by layout"),
        Insn::Raw(instruction) => instruction.clone(),
        Insn::Load { kind, slot } => local_load(*kind, *slot)?,
        Insn::Store { kind, slot } => local_store(*kind, *slot)?,
        Insn::LoadArg(index) => {
            let ty = arguments
                .get(*index)
                .ok_or_else(|| BuildError::ArgumentOutOfRange {
                    method: method.to_string(),
                    index: *index,
                    count: arguments.len(),
                })?;
            let slot = argument_slot(arguments, *index, is_static);
            load_for_type(ty, slot)?
        }
        Insn::LoadThis => {
            if is_static {
                return Err(BuildError::LoadThisInStatic(method.to_string()));
            }
            Instruction::Aload_0
        }
        Insn::Int(value) => match *value {
            -1 => Instruction::Iconst_m1,
            0 => Instruction::Iconst_0,
            1 => Instruction::Iconst_1,
            2 => Instruction::Iconst_2,
            3 => Instruction::Iconst_3,
            4 => Instruction::Iconst_4,
            5 => Instruction::Iconst_5,
            value => {
                if let Ok(value) = i8::try_from(value) {
                    Instruction::Bipush(value)
                } else if let Ok(value) = i16::try_from(value) {
                    Instruction::Sipush(value)
                } else {
                    let index = pool.add_integer(value)?;
                    ldc(index)
                }
            }
        },
        Insn::Long(value) => match *value {
            0 => Instruction::Lconst_0,
            1 => Instruction::Lconst_1,
            value => Instruction::Ldc2_w(pool.add_long(value)?),
        },
        Insn::Float(value) if value.to_bits() == 0.0f32.to_bits() => Instruction::Fconst_0,
        Insn::Float(value) if value.to_bits() == 1.0f32.to_bits() => Instruction::Fconst_1,
        Insn::Float(value) if value.to_bits() == 2.0f32.to_bits() => Instruction::Fconst_2,
        Insn::Float(value) => ldc(pool.add_float(*value)?),
        Insn::Double(value) if value.to_bits() == 0.0f64.to_bits() => Instruction::Dconst_0,
        Insn::Double(value) if value.to_bits() == 1.0f64.to_bits() => Instruction::Dconst_1,
        Insn::Double(value) => Instruction::Ldc2_w(pool.add_double(*value)?),
        Insn::String(value) => ldc(pool.add_string(value)?),
        Insn::Class(value) => ldc(pool.add_class(value)?),
        Insn::Field {
            op,
            owner,
            name,
            descriptor,
        } => {
            let class = pool.add_class(owner)?;
            let index = pool.add_field_ref(class, name, descriptor)?;
            match op {
                FieldOp::GetStatic => Instruction::Getstatic(index),
                FieldOp::PutStatic => Instruction::Putstatic(index),
                FieldOp::GetField => Instruction::Getfield(index),
                FieldOp::PutField => Instruction::Putfield(index),
            }
        }
        Insn::Invoke {
            op,
            owner,
            name,
            descriptor,
        } => {
            let class = pool.add_class(owner)?;
            match op {
                InvokeOp::Static => {
                    Instruction::Invokestatic(pool.add_method_ref(class, name, descriptor)?)
                }
                InvokeOp::StaticInterface => Instruction::Invokestatic(
                    pool.add_interface_method_ref(class, name, descriptor)?,
                ),
                InvokeOp::Virtual => {
                    Instruction::Invokevirtual(pool.add_method_ref(class, name, descriptor)?)
                }
                InvokeOp::Special => {
                    Instruction::Invokespecial(pool.add_method_ref(class, name, descriptor)?)
                }
                InvokeOp::Interface => {
                    let count = parameter_slots(descriptor)? + 1;
                    let count = u8::try_from(count)
                        .map_err(|_| BuildError::Descriptor(descriptor.to_string()))?;
                    Instruction::Invokeinterface(
                        pool.add_interface_method_ref(class, name, descriptor)?,
                        count,
                    )
                }
            }
        }
        Insn::New(name) => Instruction::New(pool.add_class(name)?),
        Insn::NewArray(name) => Instruction::Anewarray(pool.add_class(name)?),
        Insn::CheckCast(name) => Instruction::Checkcast(pool.add_class(name)?),
        Insn::InstanceOf(name) => Instruction::Instanceof(pool.add_class(name)?),
        Insn::InvokeDynamic {
            bootstrap,
            name,
            descriptor,
        } => {
            let index = bootstraps.add(bootstrap, pool)?;
            Instruction::Invokedynamic(pool.add_invoke_dynamic(index, name, descriptor)?)
        }
        Insn::Branch { .. } => unreachable!("branches are lowered by layout"),
    };
    Ok(instruction)
}

pub(crate) fn assemble(
    instructions: &[Insn],
    pool: &mut ConstantPool<'_>,
    method: &str,
    descriptor: &str,
    is_static: bool,
    bootstraps: &mut BootstrapTable<'_>,
) -> Result<Vec<Instruction>, BuildError> {
    let arguments = method_arguments(descriptor)?;
    let mut slots = Vec::with_capacity(instructions.len());
    for instruction in instructions {
        let slot = match instruction {
            Insn::Label(label) => Slot::Label(*label),
            Insn::Branch { op, target } => Slot::Branch {
                op: *op,
                target: *target,
                wide: false,
            },
            instruction => Slot::Insn(resolve_insn(
                instruction,
                pool,
                method,
                &arguments,
                is_static,
                bootstraps,
            )?),
        };
        slots.push(slot);
    }

    let (instructions, _, _) = layout(&mut slots)?;
    if instructions.is_empty() {
        return Err(BuildError::EmptyCode(method.to_string()));
    }
    Ok(instructions)
}

fn argument_slot(arguments: &[Type], index: usize, is_static: bool) -> u16 {
    let mut slot = u16::from(!is_static);
    for argument in &arguments[..index] {
        slot += argument.slots();
    }
    slot
}

fn load_for_type(ty: &Type, slot: u16) -> Result<Instruction, BuildError> {
    let kind = match ty {
        Type::Boolean | Type::Byte | Type::Char | Type::Short | Type::Int => LocalKind::Int,
        Type::Long => LocalKind::Long,
        Type::Float => LocalKind::Float,
        Type::Double => LocalKind::Double,
        Type::Object(_) | Type::Array(_) => LocalKind::Reference,
        Type::Void => return Err(BuildError::VoidLocal),
    };
    local_load(kind, slot)
}

fn local_load(kind: LocalKind, slot: u16) -> Result<Instruction, BuildError> {
    let slot = u8::try_from(slot).map_err(|_| BuildError::LocalIndex(slot))?;
    Ok(match (kind, slot) {
        (LocalKind::Int, 0) => Instruction::Iload_0,
        (LocalKind::Int, 1) => Instruction::Iload_1,
        (LocalKind::Int, 2) => Instruction::Iload_2,
        (LocalKind::Int, 3) => Instruction::Iload_3,
        (LocalKind::Int, slot) => Instruction::Iload(slot),
        (LocalKind::Long, 0) => Instruction::Lload_0,
        (LocalKind::Long, 1) => Instruction::Lload_1,
        (LocalKind::Long, 2) => Instruction::Lload_2,
        (LocalKind::Long, 3) => Instruction::Lload_3,
        (LocalKind::Long, slot) => Instruction::Lload(slot),
        (LocalKind::Float, 0) => Instruction::Fload_0,
        (LocalKind::Float, 1) => Instruction::Fload_1,
        (LocalKind::Float, 2) => Instruction::Fload_2,
        (LocalKind::Float, 3) => Instruction::Fload_3,
        (LocalKind::Float, slot) => Instruction::Fload(slot),
        (LocalKind::Double, 0) => Instruction::Dload_0,
        (LocalKind::Double, 1) => Instruction::Dload_1,
        (LocalKind::Double, 2) => Instruction::Dload_2,
        (LocalKind::Double, 3) => Instruction::Dload_3,
        (LocalKind::Double, slot) => Instruction::Dload(slot),
        (LocalKind::Reference, 0) => Instruction::Aload_0,
        (LocalKind::Reference, 1) => Instruction::Aload_1,
        (LocalKind::Reference, 2) => Instruction::Aload_2,
        (LocalKind::Reference, 3) => Instruction::Aload_3,
        (LocalKind::Reference, slot) => Instruction::Aload(slot),
    })
}

fn local_store(kind: LocalKind, slot: u16) -> Result<Instruction, BuildError> {
    let slot = u8::try_from(slot).map_err(|_| BuildError::LocalIndex(slot))?;
    Ok(match (kind, slot) {
        (LocalKind::Int, 0) => Instruction::Istore_0,
        (LocalKind::Int, 1) => Instruction::Istore_1,
        (LocalKind::Int, 2) => Instruction::Istore_2,
        (LocalKind::Int, 3) => Instruction::Istore_3,
        (LocalKind::Int, slot) => Instruction::Istore(slot),
        (LocalKind::Long, 0) => Instruction::Lstore_0,
        (LocalKind::Long, 1) => Instruction::Lstore_1,
        (LocalKind::Long, 2) => Instruction::Lstore_2,
        (LocalKind::Long, 3) => Instruction::Lstore_3,
        (LocalKind::Long, slot) => Instruction::Lstore(slot),
        (LocalKind::Float, 0) => Instruction::Fstore_0,
        (LocalKind::Float, 1) => Instruction::Fstore_1,
        (LocalKind::Float, 2) => Instruction::Fstore_2,
        (LocalKind::Float, 3) => Instruction::Fstore_3,
        (LocalKind::Float, slot) => Instruction::Fstore(slot),
        (LocalKind::Double, 0) => Instruction::Dstore_0,
        (LocalKind::Double, 1) => Instruction::Dstore_1,
        (LocalKind::Double, 2) => Instruction::Dstore_2,
        (LocalKind::Double, 3) => Instruction::Dstore_3,
        (LocalKind::Double, slot) => Instruction::Dstore(slot),
        (LocalKind::Reference, 0) => Instruction::Astore_0,
        (LocalKind::Reference, 1) => Instruction::Astore_1,
        (LocalKind::Reference, 2) => Instruction::Astore_2,
        (LocalKind::Reference, 3) => Instruction::Astore_3,
        (LocalKind::Reference, slot) => Instruction::Astore(slot),
    })
}

fn ldc(index: u16) -> Instruction {
    match u8::try_from(index) {
        Ok(index) => Instruction::Ldc(index),
        Err(_) => Instruction::Ldc_w(index),
    }
}
