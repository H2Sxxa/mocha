use std::collections::BTreeMap;

use ristretto_classfile::{
    ConstantPool,
    attributes::{Instruction, MaxStack},
};

use crate::bootstrap::BootstrapSpec;
use crate::bootstrap::BootstrapTable;
use crate::error::BuildError;
use crate::types::{LocalKind, Type, method_arguments};

/// A position inside a [`CodeBuilder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Label(u32);

impl Label {
    /// Create a label from a caller-owned identifier.
    ///
    /// Labels are scoped to one instruction sequence. Reusing an identifier in the same
    /// sequence is rejected during assembly.
    #[must_use]
    pub const fn new(index: u32) -> Self {
        Self(index)
    }
}

/// Conditional and unconditional branches that take a 16-bit relative offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BranchOp {
    Eq,
    Ne,
    Lt,
    Ge,
    Gt,
    Le,
    ICmpEq,
    ICmpNe,
    ICmpLt,
    ICmpGe,
    ICmpGt,
    ICmpLe,
    ACmpEq,
    ACmpNe,
    Null,
    NonNull,
    Goto,
}

impl BranchOp {
    fn narrow(self, offset: i16) -> Instruction {
        match self {
            Self::Eq => Instruction::Ifeq(offset),
            Self::Ne => Instruction::Ifne(offset),
            Self::Lt => Instruction::Iflt(offset),
            Self::Ge => Instruction::Ifge(offset),
            Self::Gt => Instruction::Ifgt(offset),
            Self::Le => Instruction::Ifle(offset),
            Self::ICmpEq => Instruction::If_icmpeq(offset),
            Self::ICmpNe => Instruction::If_icmpne(offset),
            Self::ICmpLt => Instruction::If_icmplt(offset),
            Self::ICmpGe => Instruction::If_icmpge(offset),
            Self::ICmpGt => Instruction::If_icmpgt(offset),
            Self::ICmpLe => Instruction::If_icmple(offset),
            Self::ACmpEq => Instruction::If_acmpeq(offset),
            Self::ACmpNe => Instruction::If_acmpne(offset),
            Self::Null => Instruction::Ifnull(offset),
            Self::NonNull => Instruction::Ifnonnull(offset),
            Self::Goto => Instruction::Goto(offset),
        }
    }

    fn has_wide_form(self) -> bool {
        matches!(self, Self::Goto)
    }
}

/// Static or instance field access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldOp {
    GetStatic,
    PutStatic,
    GetField,
    PutField,
}

/// JVM invocation kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvokeOp {
    Static,
    Virtual,
    Special,
    Interface,
}

/// A single symbolic instruction.
#[derive(Debug, Clone)]
pub enum Insn {
    /// A control-flow label. Labels emit no bytecode and are only used by branches.
    Label(Label),
    /// A fully resolved instruction. Branch instructions are not rewritten for you.
    Raw(Instruction),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    String(String),
    Class(String),
    Field {
        op: FieldOp,
        owner: String,
        name: String,
        descriptor: String,
    },
    Invoke {
        op: InvokeOp,
        owner: String,
        name: String,
        descriptor: String,
    },
    New(String),
    NewArray(String),
    CheckCast(String),
    InstanceOf(String),
    /// An `invokedynamic` call site resolved through a bootstrap method.
    InvokeDynamic {
        bootstrap: BootstrapSpec,
        name: String,
        descriptor: String,
    },
    Branch {
        op: BranchOp,
        target: Label,
    },
    /// Load a local slot using the opcode implied by `kind`.
    Load {
        kind: LocalKind,
        slot: u16,
    },
    /// Store into a local slot using the opcode implied by `kind`.
    Store {
        kind: LocalKind,
        slot: u16,
    },
    /// Load the declared parameter at this index. Instance methods start at parameter 0;
    /// use [`CodeBuilder::load_this`] for the receiver.
    LoadArg(usize),
    /// Load the receiver of an instance method.
    LoadThis,
}

#[derive(Debug, Clone)]
enum Node {
    Label(Label),
    Insn(Insn),
}

/// Accumulates method instructions with symbolic labels.
#[derive(Debug, Clone, Default)]
pub struct CodeBuilder {
    nodes: Vec<Node>,
    next_label: u32,
}

impl CodeBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Allocate a label without placing it.
    pub fn new_label(&mut self) -> Label {
        let label = Label(self.next_label);
        self.next_label += 1;
        label
    }

    /// Place a label at the current position and return its handle.
    pub fn label(&mut self) -> Label {
        let label = self.new_label();
        self.place(label);
        label
    }

    /// Place an existing label at the current position.
    pub fn place(&mut self, label: Label) -> &mut Self {
        self.nodes.push(Node::Label(label));
        self
    }

    pub fn emit(&mut self, insn: Insn) -> &mut Self {
        self.nodes.push(Node::Insn(insn));
        self
    }

    /// Convert the builder into a symbolic instruction sequence.
    ///
    /// Labels are preserved as [`Insn::Label`] so the sequence can be passed to
    /// [`crate::ClassPatcher`] for insertion into an existing method.
    #[must_use]
    pub fn to_insns(&self) -> Vec<Insn> {
        self.nodes
            .iter()
            .map(|node| match node {
                Node::Label(label) => Insn::Label(*label),
                Node::Insn(insn) => insn.clone(),
            })
            .collect()
    }

    pub fn raw(&mut self, instruction: Instruction) -> &mut Self {
        self.emit(Insn::Raw(instruction))
    }

    pub fn int(&mut self, value: i32) -> &mut Self {
        self.emit(Insn::Int(value))
    }

    pub fn long(&mut self, value: i64) -> &mut Self {
        self.emit(Insn::Long(value))
    }

    pub fn float(&mut self, value: f32) -> &mut Self {
        self.emit(Insn::Float(value))
    }

    pub fn double(&mut self, value: f64) -> &mut Self {
        self.emit(Insn::Double(value))
    }

    pub fn string(&mut self, value: impl Into<String>) -> &mut Self {
        self.emit(Insn::String(value.into()))
    }

    pub fn class(&mut self, name: impl Into<String>) -> &mut Self {
        self.emit(Insn::Class(name.into()))
    }

    pub fn field(
        &mut self,
        op: FieldOp,
        owner: impl Into<String>,
        name: impl Into<String>,
        descriptor: impl Into<String>,
    ) -> &mut Self {
        self.emit(Insn::Field {
            op,
            owner: owner.into(),
            name: name.into(),
            descriptor: descriptor.into(),
        })
    }

    pub fn get_static(
        &mut self,
        owner: impl Into<String>,
        name: impl Into<String>,
        descriptor: impl Into<String>,
    ) -> &mut Self {
        self.field(FieldOp::GetStatic, owner, name, descriptor)
    }

    pub fn put_static(
        &mut self,
        owner: impl Into<String>,
        name: impl Into<String>,
        descriptor: impl Into<String>,
    ) -> &mut Self {
        self.field(FieldOp::PutStatic, owner, name, descriptor)
    }

    pub fn get_field(
        &mut self,
        owner: impl Into<String>,
        name: impl Into<String>,
        descriptor: impl Into<String>,
    ) -> &mut Self {
        self.field(FieldOp::GetField, owner, name, descriptor)
    }

    pub fn put_field(
        &mut self,
        owner: impl Into<String>,
        name: impl Into<String>,
        descriptor: impl Into<String>,
    ) -> &mut Self {
        self.field(FieldOp::PutField, owner, name, descriptor)
    }

    pub fn invoke(
        &mut self,
        op: InvokeOp,
        owner: impl Into<String>,
        name: impl Into<String>,
        descriptor: impl Into<String>,
    ) -> &mut Self {
        self.emit(Insn::Invoke {
            op,
            owner: owner.into(),
            name: name.into(),
            descriptor: descriptor.into(),
        })
    }

    pub fn invoke_static(
        &mut self,
        owner: impl Into<String>,
        name: impl Into<String>,
        descriptor: impl Into<String>,
    ) -> &mut Self {
        self.invoke(InvokeOp::Static, owner, name, descriptor)
    }

    pub fn invoke_virtual(
        &mut self,
        owner: impl Into<String>,
        name: impl Into<String>,
        descriptor: impl Into<String>,
    ) -> &mut Self {
        self.invoke(InvokeOp::Virtual, owner, name, descriptor)
    }

    pub fn invoke_special(
        &mut self,
        owner: impl Into<String>,
        name: impl Into<String>,
        descriptor: impl Into<String>,
    ) -> &mut Self {
        self.invoke(InvokeOp::Special, owner, name, descriptor)
    }

    pub fn invoke_interface(
        &mut self,
        owner: impl Into<String>,
        name: impl Into<String>,
        descriptor: impl Into<String>,
    ) -> &mut Self {
        self.invoke(InvokeOp::Interface, owner, name, descriptor)
    }

    pub fn invoke_dynamic(
        &mut self,
        bootstrap: BootstrapSpec,
        name: impl Into<String>,
        descriptor: impl Into<String>,
    ) -> &mut Self {
        self.emit(Insn::InvokeDynamic {
            bootstrap,
            name: name.into(),
            descriptor: descriptor.into(),
        })
    }

    pub fn new_object(&mut self, name: impl Into<String>) -> &mut Self {
        self.emit(Insn::New(name.into()))
    }

    pub fn new_array(&mut self, name: impl Into<String>) -> &mut Self {
        self.emit(Insn::NewArray(name.into()))
    }

    pub fn check_cast(&mut self, name: impl Into<String>) -> &mut Self {
        self.emit(Insn::CheckCast(name.into()))
    }

    pub fn instance_of(&mut self, name: impl Into<String>) -> &mut Self {
        self.emit(Insn::InstanceOf(name.into()))
    }

    pub fn goto(&mut self, target: Label) -> &mut Self {
        self.emit(Insn::Branch {
            op: BranchOp::Goto,
            target,
        })
    }

    pub fn branch(&mut self, op: BranchOp, target: Label) -> &mut Self {
        self.emit(Insn::Branch { op, target })
    }

    pub fn dup(&mut self) -> &mut Self {
        self.raw(Instruction::Dup)
    }

    pub fn pop(&mut self) -> &mut Self {
        self.raw(Instruction::Pop)
    }

    pub fn null(&mut self) -> &mut Self {
        self.raw(Instruction::Aconst_null)
    }

    pub fn bool(&mut self, value: bool) -> &mut Self {
        self.int(i32::from(value))
    }

    /// Load a declared parameter by its logical index. The receiver of an instance method is
    /// available through [`CodeBuilder::load_this`], not through this index.
    pub fn load_arg(&mut self, index: usize) -> &mut Self {
        self.emit(Insn::LoadArg(index))
    }

    /// Load the receiver (`this`) of an instance method.
    pub fn load_this(&mut self) -> &mut Self {
        self.emit(Insn::LoadThis)
    }

    pub fn load_local(&mut self, kind: LocalKind, slot: u16) -> &mut Self {
        self.emit(Insn::Load { kind, slot })
    }

    pub fn store_local(&mut self, kind: LocalKind, slot: u16) -> &mut Self {
        self.emit(Insn::Store { kind, slot })
    }

    pub fn iload(&mut self, slot: u16) -> &mut Self {
        self.load_local(LocalKind::Int, slot)
    }

    pub fn lload(&mut self, slot: u16) -> &mut Self {
        self.load_local(LocalKind::Long, slot)
    }

    pub fn fload(&mut self, slot: u16) -> &mut Self {
        self.load_local(LocalKind::Float, slot)
    }

    pub fn dload(&mut self, slot: u16) -> &mut Self {
        self.load_local(LocalKind::Double, slot)
    }

    pub fn aload(&mut self, slot: u16) -> &mut Self {
        self.load_local(LocalKind::Reference, slot)
    }

    pub fn istore(&mut self, slot: u16) -> &mut Self {
        self.store_local(LocalKind::Int, slot)
    }

    pub fn lstore(&mut self, slot: u16) -> &mut Self {
        self.store_local(LocalKind::Long, slot)
    }

    pub fn fstore(&mut self, slot: u16) -> &mut Self {
        self.store_local(LocalKind::Float, slot)
    }

    pub fn dstore(&mut self, slot: u16) -> &mut Self {
        self.store_local(LocalKind::Double, slot)
    }

    pub fn astore(&mut self, slot: u16) -> &mut Self {
        self.store_local(LocalKind::Reference, slot)
    }

    /// Emit a conditional block. The condition is on the stack and `op` is the branch that skips
    /// `body`; execution continues after the block.
    pub fn if_then(&mut self, op: BranchOp, body: impl FnOnce(&mut Self)) -> &mut Self {
        let end = self.new_label();
        self.branch(op, end);
        body(self);
        self.place(end);
        self
    }

    /// Emit `if` / `else`. The condition is on the stack and `op` selects the branch into the
    /// `else` block. Both blocks continue at the join point.
    pub fn if_else(
        &mut self,
        op: BranchOp,
        then_body: impl FnOnce(&mut Self),
        else_body: impl FnOnce(&mut Self),
    ) -> &mut Self {
        let otherwise = self.new_label();
        let end = self.new_label();
        self.branch(op, otherwise);
        then_body(self);
        if !self.ends_with_unconditional() {
            self.goto(end);
        }
        self.place(otherwise);
        else_body(self);
        self.place(end);
        self
    }

    /// Emit a `while` loop. `condition` leaves an `int` on the stack and `exit` selects the
    /// branch that leaves the loop when the condition is false.
    pub fn while_loop(
        &mut self,
        condition: impl FnOnce(&mut Self),
        exit: BranchOp,
        body: impl FnOnce(&mut Self),
    ) -> &mut Self {
        let top = self.new_label();
        let end = self.new_label();
        self.place(top);
        condition(self);
        self.branch(exit, end);
        body(self);
        self.goto(top);
        self.place(end);
        self
    }

    pub fn return_void(&mut self) -> &mut Self {
        self.raw(Instruction::Return)
    }

    pub fn return_int(&mut self) -> &mut Self {
        self.raw(Instruction::Ireturn)
    }

    pub fn return_long(&mut self) -> &mut Self {
        self.raw(Instruction::Lreturn)
    }

    pub fn return_float(&mut self) -> &mut Self {
        self.raw(Instruction::Freturn)
    }

    pub fn return_double(&mut self) -> &mut Self {
        self.raw(Instruction::Dreturn)
    }

    pub fn return_object(&mut self) -> &mut Self {
        self.raw(Instruction::Areturn)
    }

    fn ends_with_unconditional(&self) -> bool {
        match self.nodes.last() {
            Some(Node::Insn(Insn::Branch {
                op: BranchOp::Goto, ..
            })) => true,
            Some(Node::Insn(Insn::Raw(instruction))) => matches!(
                instruction,
                Instruction::Return
                    | Instruction::Ireturn
                    | Instruction::Lreturn
                    | Instruction::Freturn
                    | Instruction::Dreturn
                    | Instruction::Areturn
                    | Instruction::Athrow
                    | Instruction::Goto(_)
                    | Instruction::Goto_w(_)
                    | Instruction::Ret(_)
                    | Instruction::Ret_w(_)
            ),
            _ => false,
        }
    }

    pub(crate) fn resolve(
        &self,
        pool: &mut ConstantPool<'_>,
        method: &str,
        descriptor: &str,
        is_static: bool,
        bootstraps: &mut BootstrapTable<'_>,
    ) -> Result<ResolvedCode, BuildError> {
        let arguments = method_arguments(descriptor)?;
        let mut slots = Vec::with_capacity(self.nodes.len());
        for node in &self.nodes {
            match node {
                Node::Label(label) => slots.push(Slot::Label(*label)),
                Node::Insn(Insn::Label(label)) => slots.push(Slot::Label(*label)),
                Node::Insn(Insn::Branch { op, target }) => slots.push(Slot::Branch {
                    op: *op,
                    target: *target,
                    wide: false,
                }),
                Node::Insn(insn) => slots.push(Slot::Insn(resolve_insn(
                    insn, pool, method, &arguments, is_static, bootstraps,
                )?)),
            }
        }

        if slots.iter().all(|slot| matches!(slot, Slot::Label(_))) {
            return Err(BuildError::EmptyCode(method.to_string()));
        }

        let (instructions, offsets) = layout(&mut slots)?;
        if instructions.is_empty() {
            return Err(BuildError::EmptyCode(method.to_string()));
        }

        let code_len = match (instructions.last(), offsets.last()) {
            (Some(instruction), Some(offset)) => offset + instruction.byte_len(*offset),
            _ => 0,
        };
        if code_len > u16::MAX as usize {
            return Err(BuildError::CodeTooLarge(code_len));
        }

        let max_stack = instructions.max_stack(pool)?;
        let max_locals = max_locals(&instructions, descriptor, is_static)?;

        Ok(ResolvedCode {
            instructions,
            max_stack,
            max_locals,
        })
    }
}

macro_rules! raw_instructions {
    ($($name:ident => $variant:ident),+ $(,)?) => {
        impl CodeBuilder {
            $(
                pub fn $name(&mut self) -> &mut Self {
                    self.raw(Instruction::$variant)
                }
            )+
        }
    };
}

raw_instructions! {
    iadd => Iadd, isub => Isub, imul => Imul, idiv => Idiv, irem => Irem, ineg => Ineg,
    iand => Iand, ior => Ior, ixor => Ixor, ishl => Ishl, ishr => Ishr, iushr => Iushr,
    ladd => Ladd, lsub => Lsub, lmul => Lmul, ldiv => Ldiv, lrem => Lrem, lneg => Lneg,
    land => Land, lor => Lor, lxor => Lxor, lshl => Lshl, lshr => Lshr, lushr => Lushr,
    fadd => Fadd, fsub => Fsub, fmul => Fmul, fdiv => Fdiv, frem => Frem, fneg => Fneg,
    dadd => Dadd, dsub => Dsub, dmul => Dmul, ddiv => Ddiv, drem => Drem, dneg => Dneg,
    i2l => I2l, i2f => I2f, i2d => I2d, l2i => L2i, l2f => L2f, l2d => L2d,
    f2i => F2i, f2l => F2l, f2d => F2d, d2i => D2i, d2l => D2l, d2f => D2f,
    i2b => I2b, i2c => I2c, i2s => I2s,
    lcmp => Lcmp, fcmpl => Fcmpl, fcmpg => Fcmpg, dcmpl => Dcmpl, dcmpg => Dcmpg,
}

pub(crate) struct ResolvedCode {
    pub instructions: Vec<Instruction>,
    pub max_stack: u16,
    pub max_locals: u16,
}

enum Slot {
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
fn layout(slots: &mut [Slot]) -> Result<(Vec<Instruction>, Vec<usize>), BuildError> {
    loop {
        let mut label_offsets = BTreeMap::new();
        let mut offsets = Vec::with_capacity(slots.len());
        let mut cursor = 0usize;
        for slot in slots.iter() {
            offsets.push(cursor);
            if let Slot::Label(label) = slot {
                if label_offsets.insert(*label, cursor).is_some() {
                    return Err(BuildError::DuplicateLabel(label.0));
                }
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

        return Ok((instructions, instruction_offsets));
    }
}

fn max_locals(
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

fn resolve_insn(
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

    let (instructions, _) = layout(&mut slots)?;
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
