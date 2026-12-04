//! Symbolic bytecode instructions, fluent [`CodeBuilder`], and constant-pool /
//! branch-offset assembly.

mod assemble;
mod builder;
mod insn;

pub(crate) use assemble::assemble;
pub use builder::CodeBuilder;
pub use insn::{BranchOp, FieldOp, Insn, InvokeOp, Label};
