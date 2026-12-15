use proc_macro2::TokenStream as TokenStream2;
use syn::{
    Expr, ExprForLoop, ExprLoop, ExprMacro, ExprRange, Pat, RangeLimits, Stmt, Token, Type,
    parse::{Parse, ParseStream},
    spanned::Spanned,
};

use crate::jvm::translator::ir::{
    ArithOp, CmpOp, HirExpr, HirExprKind, HirLValue, HirStmt, IntSign,
};

use super::{ExprRule, Lowerer, StmtRule, is_mocha_dsl_macro};

/// Desugars `for i in start..end { body }` and `for i in start..=end { body }`
/// into a scoped `let` + `while` with a `post` increment step.
pub(super) struct ForRangeRule;

impl StmtRule for ForRangeRule {
    fn try_lower(&self, lowerer: &Lowerer<'_>, stmt: &Stmt) -> Option<syn::Result<HirStmt>> {
        let Stmt::Expr(Expr::ForLoop(for_loop), _) = stmt else {
            return None;
        };
        Some(lower_for_range(lowerer, for_loop))
    }
}

fn lower_for_range(lowerer: &Lowerer<'_>, for_loop: &ExprForLoop) -> syn::Result<HirStmt> {
    let span = for_loop.span();
    let Pat::Ident(pat_ident) = for_loop.pat.as_ref() else {
        return Err(syn::Error::new_spanned(
            &for_loop.pat,
            "`for` loop binding in Mocha bytecode must be a simple identifier",
        ));
    };
    let Expr::Range(ExprRange {
        start: Some(start),
        limits,
        end: Some(end),
        ..
    }) = for_loop.expr.as_ref()
    else {
        return Err(syn::Error::new_spanned(
            &for_loop.expr,
            "`for` loop in Mocha bytecode currently supports bounded integer ranges (`start..end` or `start..=end`)",
        ));
    };

    let var_name = pat_ident.ident.to_string();
    let var_span = pat_ident.ident.span();
    let init_expr = lowerer.lower_expr(start)?;
    let end_expr = lowerer.lower_expr(end)?;
    let body_stmts = lowerer.lower_stmts(&for_loop.body.stmts)?;

    let cmp_op = match limits {
        RangeLimits::HalfOpen(_) => CmpOp::Lt,
        RangeLimits::Closed(_) => CmpOp::Le,
    };

    let end_name = format!("__mocha_for_end_{var_name}");
    let cond = HirExpr::new(
        span,
        HirExprKind::Cmp {
            op: cmp_op,
            left: Box::new(HirExpr::new(var_span, HirExprKind::Var(var_name.clone()))),
            right: Box::new(HirExpr::new(end.span(), HirExprKind::Var(end_name.clone()))),
        },
    );
    let step_one = HirExpr::new(
        var_span,
        HirExprKind::IntLit {
            lit: syn::LitInt::new("1", var_span),
            sign: IntSign::Positive,
        },
    );
    let post = vec![HirStmt::CompoundAssign {
        span: var_span,
        target: HirLValue::Var {
            span: var_span,
            name: var_name.clone(),
        },
        op: ArithOp::Add,
        value: step_one,
    }];

    Ok(HirStmt::Block(vec![
        HirStmt::Let {
            span: var_span,
            name: var_name,
            annotated_ty: None,
            init: init_expr,
        },
        HirStmt::Let {
            span: end.span(),
            name: end_name,
            annotated_ty: None,
            init: end_expr,
        },
        HirStmt::While {
            cond,
            body: body_stmts,
            post,
        },
    ]))
}

/// Desugars `loop { body }` into `while true { body }`.
pub(super) struct LoopRule;

impl StmtRule for LoopRule {
    fn try_lower(&self, lowerer: &Lowerer<'_>, stmt: &Stmt) -> Option<syn::Result<HirStmt>> {
        let Stmt::Expr(Expr::Loop(ExprLoop { label, body, .. }), _) = stmt else {
            return None;
        };
        if label.is_some() {
            return Some(Err(syn::Error::new_spanned(
                label,
                "labeled `loop` is not supported in Mocha bytecode",
            )));
        }
        Some(lowerer.lower_stmts(&body.stmts).map(|stmts| HirStmt::While {
            cond: HirExpr::new(body.span(), HirExprKind::BoolLit(true)),
            body: stmts,
            post: Vec::new(),
        }))
    }
}

/// Lowers `if cond { a } else { b }` in expression position.
pub(super) struct IfExprRule;

impl ExprRule for IfExprRule {
    fn try_lower(&self, lowerer: &Lowerer<'_>, expr: &Expr) -> Option<syn::Result<HirExpr>> {
        let Expr::If(expr_if) = expr else {
            return None;
        };
        Some(lowerer.lower_if_value_expr(expr_if))
    }
}

/// Inline `CodeBuilder` escape hatch:
/// - Statement form: `jvm!(|code| { code.raw(Instruction::Nop); });`
/// - Expression form: `jvm!(|code| -> i32 { code.int(42); })`
pub(super) struct JvmRawMacroRule;

struct JvmRawInput {
    code_ident: syn::Ident,
    ret_ty: Option<Box<Type>>,
    body: TokenStream2,
}

impl Parse for JvmRawInput {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        input.parse::<Token![|]>()?;
        let code_ident: syn::Ident = input.parse()?;
        input.parse::<Token![|]>()?;
        let ret_ty = if input.peek(Token![->]) {
            input.parse::<Token![->]>()?;
            Some(Box::new(input.parse::<Type>()?))
        } else {
            None
        };
        let body: TokenStream2 = input.parse()?;
        Ok(Self {
            code_ident,
            ret_ty,
            body,
        })
    }
}

impl StmtRule for JvmRawMacroRule {
    fn try_lower(&self, _lowerer: &Lowerer<'_>, stmt: &Stmt) -> Option<syn::Result<HirStmt>> {
        let mac = match stmt {
            Stmt::Macro(m) if is_mocha_dsl_macro(&m.mac.path, "jvm") => &m.mac,
            Stmt::Expr(Expr::Macro(m), _) if is_mocha_dsl_macro(&m.mac.path, "jvm") => &m.mac,
            _ => return None,
        };
        Some(syn::parse2::<JvmRawInput>(mac.tokens.clone()).map(|parsed| HirStmt::JvmRaw {
            code_ident: parsed.code_ident,
            body: parsed.body,
        }))
    }
}

impl ExprRule for JvmRawMacroRule {
    fn try_lower(&self, _lowerer: &Lowerer<'_>, expr: &Expr) -> Option<syn::Result<HirExpr>> {
        let Expr::Macro(ExprMacro { mac, .. }) = expr else {
            return None;
        };
        if !is_mocha_dsl_macro(&mac.path, "jvm") {
            return None;
        }
        Some(
            syn::parse2::<JvmRawInput>(mac.tokens.clone()).and_then(|parsed| {
                let Some(ret_ty) = parsed.ret_ty else {
                    return Err(syn::Error::new_spanned(
                        mac,
                        "`jvm!` in expression position requires a return type, e.g. `jvm!(|code| -> i32 { ... })`",
                    ));
                };
                Ok(HirExpr::new(
                    mac.span(),
                    HirExprKind::JvmRaw {
                        code_ident: parsed.code_ident,
                        ret_ty,
                        body: parsed.body,
                    },
                ))
            }),
        )
    }
}
