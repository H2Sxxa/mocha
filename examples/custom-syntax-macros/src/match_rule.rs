//! Custom `ExprRule` that lowers a small subset of integer `match` expressions
//! into Mocha's existing HIR nodes.

use mocha_jvm_translator::{CmpOp, ExprRule, HirExpr, HirExprKind, IntSign, Lowerer};
use syn::{Expr, Pat, spanned::Spanned};

/// Expression rule that recognizes `match` expressions and routes them through
/// [`lower_int_match`].
pub(super) struct IntMatchRule;

impl ExprRule for IntMatchRule {
    fn try_lower(&self, lowerer: &Lowerer<'_>, expr: &Expr) -> Option<syn::Result<HirExpr>> {
        // Returning `None` lets the next rule or core lowering handle the expression.
        let Expr::Match(expr_match) = expr else {
            return None;
        };
        Some(lower_int_match(lowerer, expr_match))
    }
}

/// Lowers `match variable { 0 => ..., 1 => ..., _ => default }` into nested
/// `if` nodes in Core HIR.
///
/// Supported subset:
/// - the scrutinee is a variable;
/// - non-wildcard arms are integer literal patterns without guards;
/// - a `_` arm provides the fallback.
///
/// Other `match` forms return an error instead of being silently miscompiled.
fn lower_int_match(lowerer: &Lowerer<'_>, expr_match: &syn::ExprMatch) -> syn::Result<HirExpr> {
    let span = expr_match.span();
    let scrutinee = lowerer.lower_expr(&expr_match.expr)?;

    // Read the variable name once; each comparison reloads the same local.
    let HirExprKind::Var(scrutinee_name) = &scrutinee.kind else {
        return Err(syn::Error::new(
            scrutinee.span,
            "custom `match` rule requires a variable scrutinee",
        ));
    };

    let fallback_arm = expr_match
        .arms
        .iter()
        .find(|arm| matches!(arm.pat, Pat::Wild(_)))
        .ok_or_else(|| {
            syn::Error::new(
                span,
                "custom `match` rule requires a `_ => ...` fallback arm",
            )
        })?;

    // Start with the wildcard branch and prepend earlier literal arms in reverse
    // order so the resulting HIR mirrors source order.
    let mut result = lowerer.lower_expr(&fallback_arm.body)?;
    for arm in expr_match.arms.iter().rev() {
        if matches!(arm.pat, Pat::Wild(_)) {
            continue;
        }
        if let Some((_, guard)) = &arm.guard {
            return Err(syn::Error::new_spanned(
                guard,
                "custom `match` rule does not support match guards",
            ));
        }
        let Pat::Lit(pat_lit) = &arm.pat else {
            return Err(syn::Error::new_spanned(
                &arm.pat,
                "custom `match` rule only supports integer literal patterns",
            ));
        };
        let syn::Lit::Int(lit_int) = &pat_lit.lit else {
            return Err(syn::Error::new_spanned(
                pat_lit,
                "custom `match` rule only supports integer literal patterns",
            ));
        };

        // Reuse standard HIR comparison and `if` nodes; type checking and codegen
        // remain owned by mocha-jvm-translator.
        let condition = HirExpr::new(
            arm.span(),
            HirExprKind::Cmp {
                op: CmpOp::Eq,
                left: Box::new(HirExpr::new(
                    scrutinee.span,
                    HirExprKind::Var(scrutinee_name.clone()),
                )),
                right: Box::new(HirExpr::new(
                    lit_int.span(),
                    HirExprKind::IntLit {
                        lit: lit_int.clone(),
                        sign: IntSign::Positive,
                    },
                )),
            },
        );
        let then_expr = lowerer.lower_expr(&arm.body)?;
        result = HirExpr::new(
            arm.span(),
            HirExprKind::IfExpr {
                cond: Box::new(condition),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(result),
            },
        );
    }
    Ok(result)
}
