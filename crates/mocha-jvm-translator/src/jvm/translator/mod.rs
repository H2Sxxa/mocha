mod codegen;
pub mod ir;
mod lower;
mod typecheck;

use std::collections::HashMap;

use proc_macro2::TokenStream as TokenStream2;
use syn::{Stmt, spanned::Spanned};

use super::{
    native_block::LiftedNatives,
    types::{ArrayElemKind, JvmValType},
};
use codegen::Codegen;
use ir::HirStmt;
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
        value: TokenStream2,
        ty: JvmValType,
    },
    StaticField {
        owner: TokenStream2,
        rust_name: String,
        name: String,
        descriptor: TokenStream2,
        ty: JvmValType,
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
    const_strings: &HashMap<String, String>,
    rust_types: HashMap<String, syn::Type>,
    self_type: Option<syn::Type>,
    lifted: &mut LiftedNatives,
    next_local: u16,
    expected_return: JvmValType,
    expected_return_syn: Option<syn::Type>,
    registry: &SyntaxRegistry,
) -> syn::Result<Vec<TokenStream2>> {
    let hir = Lowerer::new(registry).lower_stmts(stmts)?;
    let tir = TypeChecker::new(
        bindings,
        siblings,
        const_strings.clone(),
        rust_types,
        self_type,
        lifted,
        next_local,
        expected_return,
        expected_return_syn,
    )
    .check_stmts(&hir)?;
    let mut codegen = Codegen::new();
    codegen.emit_stmts(&tir);
    Ok(codegen.into_ops())
}

pub(super) fn translate_constructor_with_registry(
    stmts: &[Stmt],
    init_fields: &[(String, syn::Expr)],
    bindings: HashMap<String, Binding>,
    siblings: &HashMap<String, SiblingMethod>,
    const_strings: &HashMap<String, String>,
    rust_types: HashMap<String, syn::Type>,
    self_type: syn::Type,
    lifted: &mut LiftedNatives,
    next_local: u16,
    registry: &SyntaxRegistry,
) -> syn::Result<Vec<TokenStream2>> {
    let lowerer = Lowerer::new(registry);
    let mut hir = lowerer.lower_stmts(stmts)?;
    for (field, value) in init_fields {
        hir.push(HirStmt::InitField {
            span: value.span(),
            field: field.clone(),
            value: lowerer.lower_expr(value)?,
        });
    }
    let tir = TypeChecker::new(
        bindings,
        siblings,
        const_strings.clone(),
        rust_types,
        Some(self_type),
        lifted,
        next_local,
        JvmValType::Void,
        None,
    )
    .check_stmts(&hir)?;
    let mut codegen = Codegen::new();
    codegen.emit_stmts(&tir);
    Ok(codegen.into_ops())
}
