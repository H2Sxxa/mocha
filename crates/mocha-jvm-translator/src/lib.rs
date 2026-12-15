//! Extensible Rust-to-JVM bytecode translator powering `#[mocha_class]` and `#[mocha_fn]`.
//!
//! Downstream proc-macro crates can extend native Rust syntax lowering by
//! registering custom [`StmtRule`] and [`ExprRule`] implementations on a
//! [`SyntaxRegistry`] and invoking [`expand_jvm_class_with_registry`] or
//! [`expand_jvm_fn_with_registry`].

pub mod jvm;
pub mod native;
pub mod parse;

pub use jvm::{
    JvmClassArgs, expand_jvm_class, expand_jvm_class_impl, expand_jvm_class_impl_with_registry,
    expand_jvm_class_with_registry, expand_jvm_fn, expand_jvm_fn_with_natives,
    expand_jvm_fn_with_registry,
    translator::{
        ExprRule, Lowerer, StmtRule, SyntaxRegistry,
        ir::{
            ArithOp, BuiltinCall, CmpOp, HirCallee, HirExpr, HirExprKind, HirLValue, HirStmt,
            IntSign, LogicOp, UnaryOp,
        },
    },
    types::{ArrayElemKind, JvmValType},
};
