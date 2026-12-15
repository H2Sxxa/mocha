use syn::{Attribute, Expr, FnArg, ItemFn, Member, ReturnType, Stmt, Type};

use crate::jvm::shadow::ident_text;

pub(super) fn extract_constructor_fields(
    function: &mut ItemFn,
    self_ty: &Type,
) -> syn::Result<Vec<(String, Expr)>> {
    let is_tail = match function.block.stmts.last() {
        Some(Stmt::Expr(Expr::Struct(struct_expr), None)) => {
            is_self_type_path(&struct_expr.path, self_ty)
        }
        Some(Stmt::Expr(Expr::Path(path), None)) => {
            path.path.is_ident("Self") || paths_equal(&path.path, self_ty)
        }
        _ => false,
    };
    if !is_tail {
        return Err(syn::Error::new_spanned(
            &function.block,
            "#[mocha_class_impl] constructors must finish with `Self { field: value, ... }`",
        ));
    }
    let tail = function
        .block
        .stmts
        .pop()
        .expect("checked non-empty constructor body");
    let Stmt::Expr(expr, None) = tail else {
        unreachable!("checked tail expression")
    };
    match expr {
        Expr::Path(_) => Ok(Vec::new()),
        Expr::Struct(struct_expr) => {
            if struct_expr.rest.is_some() {
                return Err(syn::Error::new_spanned(
                    struct_expr.rest,
                    "constructor struct literals cannot use `..`",
                ));
            }
            let mut fields = Vec::new();
            for field in struct_expr.fields {
                let Member::Named(ident) = field.member else {
                    return Err(syn::Error::new_spanned(
                        field.member,
                        "constructor fields must be named",
                    ));
                };
                fields.push((ident_text(&ident), field.expr));
            }
            Ok(fields)
        }
        _ => unreachable!("checked constructor tail"),
    }
}

fn is_self_type_path(path: &syn::Path, self_ty: &Type) -> bool {
    path.is_ident("Self") || paths_equal(path, self_ty)
}

fn paths_equal(path: &syn::Path, self_ty: &Type) -> bool {
    let Type::Path(type_path) = self_ty else {
        return false;
    };
    path.segments.len() == type_path.path.segments.len()
        && path
            .segments
            .iter()
            .zip(type_path.path.segments.iter())
            .all(|(left, right)| left.ident == right.ident)
}

pub(super) fn returns_self(output: &ReturnType, self_ty: &Type) -> bool {
    let ReturnType::Type(_, ty) = output else {
        return false;
    };
    let Type::Path(type_path) = ty.as_ref() else {
        return false;
    };
    type_path.qself.is_none() && is_self_type_path(&type_path.path, self_ty)
}

pub(super) fn count_non_receiver_params(sig: &syn::Signature) -> usize {
    sig.inputs
        .iter()
        .filter(|input| !matches!(input, FnArg::Receiver(_)))
        .count()
}

pub(super) fn extract_super_args(attrs: Vec<Attribute>) -> syn::Result<(usize, Vec<Attribute>)> {
    let mut count = 0usize;
    let mut kept = Vec::with_capacity(attrs.len());
    for attr in attrs {
        if attr.path().is_ident("super_args") {
            let lit: syn::LitInt = attr.parse_args()?;
            count = lit.base10_parse::<usize>()?;
        } else {
            kept.push(attr);
        }
    }
    Ok((count, kept))
}
