mod codegen;
pub mod ir;
mod lower;
mod typecheck;

use std::collections::HashMap;

use proc_macro2::TokenStream as TokenStream2;
use syn::Stmt;

use super::{
    native_block::LiftedNatives,
    types::{ArrayElemKind, JvmValType},
};
use codegen::Codegen;
pub use lower::{ExprRule, Lowerer, StmtRule, SyntaxRegistry};
use typecheck::TypeChecker;

#[derive(Clone)]
pub(super) enum Binding {
    JvmArg {
        index: usize,
        ty: JvmValType,
        array_elem: Option<ArrayElemKind>,
    },
    JvmLocal {
        slot: u16,
        ty: JvmValType,
        array_elem: Option<ArrayElemKind>,
    },
    RustConst {
        ident: syn::Ident,
        ty: JvmValType,
    },
    StaticField {
        owner: TokenStream2,
        name: String,
        descriptor: TokenStream2,
        ty: JvmValType,
        array_elem: Option<ArrayElemKind>,
    },
    InstanceField {
        owner: TokenStream2,
        name: String,
        descriptor: TokenStream2,
        ty: JvmValType,
        array_elem: Option<ArrayElemKind>,
    },
}

#[derive(Clone)]
pub(super) struct SiblingMethod {
    pub(super) owner: TokenStream2,
    pub(super) descriptor: TokenStream2,
    pub(super) return_type: JvmValType,
}

/// Three-stage extensible translator for `#[mocha_class]` / `#[mocha_fn]`:
///
/// 1. `lower` (`syn` → Core HIR via pluggable [`SyntaxRegistry`] rules)
/// 2. `typecheck` (Core HIR → Typed IR with bidirectional type resolution)
/// 3. `codegen` (Typed IR → `CodeBuilder` token stream)
pub(super) fn translate_stmts_with_registry(
    stmts: &[Stmt],
    bindings: HashMap<String, Binding>,
    siblings: &HashMap<String, SiblingMethod>,
    lifted: &mut LiftedNatives,
    next_local: u16,
    expected_return: JvmValType,
    registry: &SyntaxRegistry,
) -> syn::Result<Vec<TokenStream2>> {
    let hir = Lowerer::new(registry).lower_stmts(stmts)?;
    let tir = TypeChecker::new(bindings, siblings, lifted, next_local, expected_return)
        .check_stmts(&hir)?;
    let mut codegen = Codegen::new();
    codegen.emit_stmts(&tir);
    Ok(codegen.into_ops())
}
