use ristretto_classfile::attributes::Instruction;

use crate::bootstrap::BootstrapSpec;
use crate::types::LocalKind;

/// A position inside a [`CodeBuilder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Label(pub(super) u32);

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
    pub(super) fn narrow(self, offset: i16) -> Instruction {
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

    pub(super) fn has_wide_form(self) -> bool {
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
    StaticInterface,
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
