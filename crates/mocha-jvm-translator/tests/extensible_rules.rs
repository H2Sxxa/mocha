use mocha_jvm_translator::{
    CmpOp, ExprRule, HirExpr, HirExprKind, IntSign, Lowerer, SyntaxRegistry,
    expand_jvm_class_impl_with_registry,
};
use quote::quote;
use syn::{Expr, ItemImpl, Pat, spanned::Spanned};

/// Example downstream syntax extension: lowers simple `match scrutinee { lit => expr, _ => default }`
/// into nested `HirExprKind::IfExpr` without touching `mocha-jvm-translator` or `mocha-jvm-macros`.
struct SimpleIntMatchRule;

impl ExprRule for SimpleIntMatchRule {
    fn try_lower(&self, lowerer: &Lowerer<'_>, expr: &Expr) -> Option<syn::Result<HirExpr>> {
        let Expr::Match(expr_match) = expr else {
            return None;
        };
        Some(lower_simple_match(lowerer, expr_match))
    }
}

fn lower_simple_match(lowerer: &Lowerer<'_>, expr_match: &syn::ExprMatch) -> syn::Result<HirExpr> {
    let span = expr_match.span();
    let scrutinee = lowerer.lower_expr(&expr_match.expr)?;
    let (wildcard, literal_arms): (Vec<_>, Vec<_>) = expr_match
        .arms
        .iter()
        .partition(|arm| matches!(arm.pat, Pat::Wild(_)));
    let default_arm = wildcard.first().ok_or_else(|| {
        syn::Error::new(span, "SimpleIntMatchRule requires a `_ => ...` fallback arm")
    })?;
    let mut acc = lowerer.lower_expr(&default_arm.body)?;

    for arm in literal_arms.into_iter().rev() {
        let Pat::Lit(pat_lit) = &arm.pat else {
            return Err(syn::Error::new_spanned(
                &arm.pat,
                "SimpleIntMatchRule only supports integer literal patterns",
            ));
        };
        let syn::Lit::Int(lit_int) = &pat_lit.lit else {
            return Err(syn::Error::new_spanned(
                pat_lit,
                "SimpleIntMatchRule only supports integer literal patterns",
            ));
        };
        let cond = HirExpr::new(
            arm.span(),
            HirExprKind::Cmp {
                op: CmpOp::Eq,
                left: Box::new(HirExpr::new(
                    scrutinee.span,
                    match &scrutinee.kind {
                        HirExprKind::Var(name) => HirExprKind::Var(name.clone()),
                        _ => {
                            return Err(syn::Error::new(
                                scrutinee.span,
                                "SimpleIntMatchRule expects a variable scrutinee",
                            ));
                        }
                    },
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
        acc = HirExpr::new(
            arm.span(),
            HirExprKind::IfExpr {
                cond: Box::new(cond),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(acc),
            },
        );
    }
    Ok(acc)
}

#[test]
fn downstream_can_extend_native_rust_syntax_via_registry() {
    let impl_item: ItemImpl = syn::parse2(quote! {
        impl CustomMatch {
            pub fn classify(code: i32) -> i32 {
                match code {
                    0 => 100,
                    1 => 200,
                    _ => -1,
                }
            }
        }
    })
    .expect("valid impl block");

    // Without the custom rule, `match` is rejected by the standard registry.
    let standard = SyntaxRegistry::standard();
    let err = expand_jvm_class_impl_with_registry(impl_item.clone(), &standard)
        .expect_err("standard registry should reject unsupported `match` syntax");
    assert!(err.to_string().contains("unsupported expression"));

    // With the downstream rule registered, `match` lowers cleanly to CodeBuilder tokens.
    let mut extended = SyntaxRegistry::standard();
    extended.push_expr_rule(Box::new(SimpleIntMatchRule));
    let tokens = expand_jvm_class_impl_with_registry(impl_item, &extended)
        .expect("custom ExprRule should lower `match` into valid CodeBuilder tokens");
    let rendered = tokens.to_string();
    assert!(rendered.contains("ICmpNe"));
    assert!(rendered.contains("int (100i32)"));
    assert!(rendered.contains("int (200i32)"));
    assert!(rendered.contains("int (- 1i32)") || rendered.contains("int (-1i32)"));
}
