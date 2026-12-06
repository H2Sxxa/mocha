use ristretto_classfile::{
    ConstantPool,
    attributes::{ExceptionTableEntry, Instruction, MaxStack},
};

use crate::bootstrap::{BootstrapSpec, BootstrapTable};
use crate::error::BuildError;
use crate::types::{LocalKind, method_arguments};

use super::{
    BranchOp, FieldOp, Insn, InvokeOp, Label,
    assemble::{ResolvedCode, Slot, layout, max_locals, resolve_insn},
};

#[derive(Debug, Clone)]
enum Node {
    Label(Label),
    Insn(Insn),
}

#[derive(Debug, Clone)]
struct ExceptionHandlerSpec {
    start: Label,
    end: Label,
    handler: Label,
    catch_type: Option<String>,
}

/// Accumulates method instructions with symbolic labels.
#[derive(Debug, Clone, Default)]
pub struct CodeBuilder {
    nodes: Vec<Node>,
    exceptions: Vec<ExceptionHandlerSpec>,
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

    /// Register an exception handler covering `[start, end)` jumping to `handler`.
    ///
    /// Pass `Some("java/lang/Throwable")` to catch a specific type or `None` for a catch-all (`finally`).
    pub fn try_catch(
        &mut self,
        start: Label,
        end: Label,
        handler: Label,
        catch_type: Option<&str>,
    ) -> &mut Self {
        self.exceptions.push(ExceptionHandlerSpec {
            start,
            end,
            handler,
            catch_type: catch_type.map(ToString::to_string),
        });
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

    pub fn invoke_static_interface(
        &mut self,
        owner: impl Into<String>,
        name: impl Into<String>,
        descriptor: impl Into<String>,
    ) -> &mut Self {
        self.invoke(InvokeOp::StaticInterface, owner, name, descriptor)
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

    /// Shifts every symbolic `Load`/`Store` local-variable slot by `offset`.
    ///
    /// Useful when splicing a generated snippet into an existing method so the
    /// snippet's local variables never collide with the target method's locals.
    pub fn offset_locals(mut self, offset: u16) -> Result<Self, BuildError> {
        if offset == 0 {
            return Ok(self);
        }
        for node in &mut self.nodes {
            if let Node::Insn(Insn::Load { slot, .. } | Insn::Store { slot, .. }) = node {
                *slot = slot
                    .checked_add(offset)
                    .ok_or(BuildError::LocalIndex(u16::MAX))?;
            }
        }
        Ok(self)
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

        let (instructions, offsets, label_offsets) = layout(&mut slots)?;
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

        let mut exception_table = Vec::with_capacity(self.exceptions.len());
        for ex in &self.exceptions {
            let start_pc = *label_offsets
                .get(&ex.start)
                .ok_or(BuildError::UnknownLabel(ex.start.0))?;
            let end_pc = *label_offsets
                .get(&ex.end)
                .ok_or(BuildError::UnknownLabel(ex.end.0))?;
            let handler_pc = *label_offsets
                .get(&ex.handler)
                .ok_or(BuildError::UnknownLabel(ex.handler.0))?;
            let start_u16 = u16::try_from(start_pc).map_err(|_| BuildError::CodeTooLarge(start_pc))?;
            let end_u16 = u16::try_from(end_pc).map_err(|_| BuildError::CodeTooLarge(end_pc))?;
            let handler_u16 =
                u16::try_from(handler_pc).map_err(|_| BuildError::CodeTooLarge(handler_pc))?;
            let catch_type = match &ex.catch_type {
                Some(ty) => pool.add_class(ty)?,
                None => 0,
            };
            exception_table.push(ExceptionTableEntry {
                range_pc: start_u16..end_u16,
                handler_pc: handler_u16,
                catch_type,
            });
        }

        let max_stack = if exception_table.is_empty() {
            instructions.max_stack(pool)?
        } else {
            instructions.max_stack_with_exception_table(pool, &exception_table)?
        };
        let max_locals = max_locals(&instructions, descriptor, is_static)?;

        Ok(ResolvedCode {
            instructions,
            max_stack,
            max_locals,
            exception_table,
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
