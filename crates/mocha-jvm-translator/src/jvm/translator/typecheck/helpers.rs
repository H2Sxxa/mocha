use proc_macro2::Span;
use quote::quote;
use syn::LitInt;

use crate::jvm::{
    translator::{
        Binding,
        ir::{
            ArithOp, HirCallee, HirExpr, HirExprKind, IntSign, TirConst, TirExpr, TirExprKind,
        },
    },
    types::{ArrayElemKind, JvmValType, parse_val_type},
};

use super::TypeChecker;

impl<'a> TypeChecker<'a> {
    pub(super) fn check_binary_pair(
        &mut self,
        left: &HirExpr,
        right: &HirExpr,
        expected: Option<JvmValType>,
    ) -> syn::Result<(TirExpr, TirExpr, JvmValType)> {
        let left_hint = self.peek_expr_type(right).or(expected);
        let l = self.check_expr(left, left_hint)?;
        let right_hint = if l.ty != JvmValType::Dynamic {
            Some(l.ty)
        } else {
            expected
        };
        let r = self.check_expr(right, right_hint)?;
        let effective = if l.ty == JvmValType::Dynamic {
            if r.ty == JvmValType::Dynamic {
                JvmValType::Int
            } else {
                r.ty
            }
        } else {
            l.ty
        };
        Ok((l, r, effective))
    }

    pub(super) fn peek_expr_type(&self, expr: &HirExpr) -> Option<JvmValType> {
        match &expr.kind {
            HirExprKind::IntLit { lit, sign } => peek_int_lit_type(lit, *sign),
            HirExprKind::FloatLit(float) => Some(if float.suffix() == "f32" {
                JvmValType::Float
            } else {
                JvmValType::Double
            }),
            HirExprKind::BoolLit(_)
            | HirExprKind::Unary {
                op: crate::jvm::translator::ir::UnaryOp::Not,
                ..
            }
            | HirExprKind::Cmp { .. }
            | HirExprKind::Logic { .. } => Some(JvmValType::Int),
            HirExprKind::StrLit(_) => Some(JvmValType::StringRef),
            HirExprKind::This => Some(JvmValType::Ref),
            HirExprKind::Var(name) => match self.bindings.get(name) {
                Some(Binding::JvmArg { ty, .. })
                | Some(Binding::JvmLocal { ty, .. })
                | Some(Binding::RustConst { ty, .. })
                | Some(Binding::StaticField { ty, .. }) => Some(*ty),
                _ => None,
            },
            HirExprKind::ArrayIndex { array, .. } => {
                self.resolve_array_elem_kind(array).map(ArrayElemKind::val_type)
            }
            HirExprKind::Unary {
                op: crate::jvm::translator::ir::UnaryOp::Neg,
                expr: inner,
            } => self.peek_expr_type(inner),
            HirExprKind::Binary { op, left, right } => {
                if matches!(op, ArithOp::Shl | ArithOp::Shr) {
                    self.peek_expr_type(left)
                } else {
                    self.peek_expr_type(left)
                        .or_else(|| self.peek_expr_type(right))
                }
            }
            HirExprKind::Cast { ty, .. } | HirExprKind::JvmRaw { ret_ty: ty, .. } => {
                parse_val_type(ty).ok()
            }
            HirExprKind::IfExpr {
                then_expr,
                else_expr,
                ..
            } => self
                .peek_expr_type(then_expr)
                .or_else(|| self.peek_expr_type(else_expr)),
            HirExprKind::Call {
                func: HirCallee::Named(name),
                ..
            } => self.siblings.get(name).map(|s| s.return_type),
            HirExprKind::Call {
                func: HirCallee::Qualified(path),
                ..
            } => path
                .segments
                .last()
                .is_some_and(|segment| matches!(segment.ident.to_string().as_str(), "new" | "null"))
                .then_some(JvmValType::Ref),
            _ => None,
        }
    }

    pub(super) fn resolve_handle_path(&self, expr: &HirExpr) -> Option<syn::Path> {
        let rust_ty = self.infer_rust_type(expr)?;
        handle_path_from_rust_type(&rust_ty)
    }

    pub(super) fn is_self_type_path_prefix(&self, path: &syn::Path) -> bool {
        if path.segments.len() < 2 {
            return false;
        }
        let prefix_segments: Vec<_> = path.segments.iter().take(path.segments.len() - 1).collect();
        if prefix_segments.len() == 1 && prefix_segments[0].ident == "Self" {
            return true;
        }
        let Some(syn::Type::Path(self_ty)) = &self.self_type else {
            return false;
        };
        let Some(self_last) = self_ty.path.segments.last() else {
            return false;
        };
        let Some(prefix_last) = prefix_segments.last() else {
            return false;
        };
        if prefix_last.ident != self_last.ident {
            return false;
        }
        let self_len = self_ty.path.segments.len();
        if prefix_segments.len() == self_len {
            self_ty
                .path
                .segments
                .iter()
                .zip(prefix_segments.iter())
                .all(|(self_seg, prefix_seg)| self_seg.ident == prefix_seg.ident)
        } else {
            self_len == 1
        }
    }

    pub(super) fn resolve_static_field_target(&self, expr: &HirExpr) -> Option<StaticFieldTarget> {
        match &expr.kind {
            HirExprKind::Var(name) => match self.bindings.get(name)? {
                Binding::StaticField {
                    owner,
                    name,
                    descriptor,
                    ty,
                } => {
                    let self_ty = self.self_type.clone()?;
                    Some(StaticFieldTarget::Local {
                        class_path: quote!(#self_ty),
                        owner: owner.clone(),
                        name: name.clone(),
                        descriptor: descriptor.clone(),
                        ty: *ty,
                    })
                }
                _ => None,
            },
            HirExprKind::Path(path) => {
                let last = path.segments.last()?;
                let name = last.ident.to_string();
                if let Some(Binding::StaticField {
                    owner,
                    name,
                    descriptor,
                    ty,
                }) = self.bindings.get(&name).cloned()
                    && self.is_self_type_path_prefix(path)
                {
                    let Some(self_ty) = self.self_type.clone() else {
                        return None;
                    };
                    return Some(StaticFieldTarget::Local {
                        class_path: quote!(#self_ty),
                        owner,
                        name,
                        descriptor,
                        ty,
                    });
                }
                let mut segments: Vec<_> = path.segments.iter().cloned().collect();
                segments.pop();
                if segments.is_empty() {
                    return None;
                }
                Some(StaticFieldTarget::External {
                    class_path: syn::Path {
                        leading_colon: path.leading_colon,
                        segments: segments.into_iter().collect(),
                    },
                    field: name,
                })
            }
            _ => None,
        }
    }

    pub(super) fn infer_rust_type(&self, expr: &HirExpr) -> Option<syn::Type> {
        match &expr.kind {
            HirExprKind::This => self.self_type.clone(),
            HirExprKind::Var(name) => self.rust_types.get(name).cloned(),
            HirExprKind::Cast { ty, .. } => Some((**ty).clone()),
            HirExprKind::Call {
                func: HirCallee::Qualified(path),
                ..
            } if path.segments.len() >= 2
                && path
                    .segments
                    .last()
                    .is_some_and(|segment| segment.ident == "new") =>
            {
                let mut segments: Vec<_> = path.segments.iter().cloned().collect();
                segments.pop();
                Some(syn::Type::Path(syn::TypePath {
                    qself: None,
                    path: syn::Path {
                        leading_colon: path.leading_colon,
                        segments: segments.into_iter().collect(),
                    },
                }))
            }
            _ => None,
        }
    }

    pub(super) fn resolve_array_elem_kind(&self, expr: &HirExpr) -> Option<ArrayElemKind> {
        match &expr.kind {
            HirExprKind::Var(name) => match self.bindings.get(name) {
                Some(Binding::JvmArg { array_elem, .. })
                | Some(Binding::JvmLocal { array_elem, .. }) => *array_elem,
                _ => None,
            },
            _ => None,
        }
    }
}

pub(super) enum StaticFieldTarget {
    Local {
        class_path: proc_macro2::TokenStream,
        owner: proc_macro2::TokenStream,
        name: String,
        descriptor: proc_macro2::TokenStream,
        ty: JvmValType,
    },
    External {
        class_path: syn::Path,
        field: String,
    },
}

fn handle_path_from_rust_type(ty: &syn::Type) -> Option<syn::Path> {
    match ty {
        syn::Type::Reference(reference) => handle_path_from_rust_type(&reference.elem),
        syn::Type::Path(type_path) if type_path.qself.is_none() => {
            let last = type_path.path.segments.last()?;
            if matches!(
                last.ident.to_string().as_str(),
                "bool"
                    | "i8"
                    | "i16"
                    | "u16"
                    | "i32"
                    | "i64"
                    | "f32"
                    | "f64"
                    | "String"
                    | "JvmObject"
                    | "Array"
            ) {
                return None;
            }
            Some(type_path.path.clone())
        }
        _ => None,
    }
}

pub(super) fn validate_arith_op(span: Span, ty: JvmValType, op: ArithOp) -> syn::Result<()> {
    let valid = matches!(
        (ty, op),
        (JvmValType::Int | JvmValType::Long, _)
            | (
                JvmValType::Float | JvmValType::Double,
                ArithOp::Add | ArithOp::Sub | ArithOp::Mul | ArithOp::Div,
            )
    );
    if valid {
        Ok(())
    } else {
        Err(syn::Error::new(
            span,
            "unsupported binary operation in Mocha bytecode",
        ))
    }
}

pub(super) fn validate_compound_op(span: Span, ty: JvmValType, op: ArithOp) -> syn::Result<()> {
    let valid = matches!(
        (ty, op),
        (
            JvmValType::Int,
            ArithOp::Add | ArithOp::Sub | ArithOp::Mul | ArithOp::Div | ArithOp::Rem,
        ) | (
            JvmValType::Long | JvmValType::Float | JvmValType::Double,
            ArithOp::Add | ArithOp::Sub | ArithOp::Mul | ArithOp::Div,
        )
    );
    if valid {
        Ok(())
    } else {
        Err(syn::Error::new(
            span,
            "unsupported compound assignment in Mocha bytecode",
        ))
    }
}

pub(super) fn check_int_lit(
    lit: &LitInt,
    sign: IntSign,
    expected: Option<JvmValType>,
) -> syn::Result<TirExpr> {
    match lit.suffix() {
        "i64" => {
            let value = parse_signed_i64(lit, sign)?;
            Ok(TirExpr::new(
                JvmValType::Long,
                TirExprKind::Const(TirConst::Long(value)),
            ))
        }
        "i8" | "i16" | "u16" | "i32" => {
            let value = parse_signed_i32(lit, sign)?;
            Ok(TirExpr::new(
                JvmValType::Int,
                TirExprKind::Const(TirConst::Int(value)),
            ))
        }
        "" => match expected {
            Some(JvmValType::Long) => {
                let value = parse_signed_i64(lit, sign)?;
                Ok(TirExpr::new(
                    JvmValType::Long,
                    TirExprKind::Const(TirConst::Long(value)),
                ))
            }
            Some(JvmValType::Int) => {
                let value = parse_signed_i32(lit, sign)?;
                Ok(TirExpr::new(
                    JvmValType::Int,
                    TirExprKind::Const(TirConst::Int(value)),
                ))
            }
            _ => {
                if let Ok(value) = parse_signed_i32(lit, sign) {
                    Ok(TirExpr::new(
                        JvmValType::Int,
                        TirExprKind::Const(TirConst::Int(value)),
                    ))
                } else if let Ok(value) = parse_signed_i64(lit, sign) {
                    Ok(TirExpr::new(
                        JvmValType::Long,
                        TirExprKind::Const(TirConst::Long(value)),
                    ))
                } else {
                    Err(syn::Error::new_spanned(
                        lit,
                        "integer literal out of range for JVM i32/i64",
                    ))
                }
            }
        },
        suffix => Err(syn::Error::new_spanned(
            lit,
            format!("unsupported integer literal suffix `{suffix}` in Mocha bytecode"),
        )),
    }
}

fn peek_int_lit_type(lit: &LitInt, sign: IntSign) -> Option<JvmValType> {
    match lit.suffix() {
        "i64" => Some(JvmValType::Long),
        "i8" | "i16" | "u16" | "i32" => Some(JvmValType::Int),
        "" => {
            if parse_signed_i32(lit, sign).is_ok() {
                None
            } else {
                Some(JvmValType::Long)
            }
        }
        _ => None,
    }
}

fn parse_signed_i32(lit: &LitInt, sign: IntSign) -> syn::Result<i32> {
    match sign {
        IntSign::Positive => lit.base10_parse::<i32>(),
        IntSign::Negative => format!("-{}", lit.base10_digits())
            .parse::<i32>()
            .map_err(|err| syn::Error::new_spanned(lit, err)),
    }
}

fn parse_signed_i64(lit: &LitInt, sign: IntSign) -> syn::Result<i64> {
    match sign {
        IntSign::Positive => lit.base10_parse::<i64>(),
        IntSign::Negative => format!("-{}", lit.base10_digits())
            .parse::<i64>()
            .map_err(|err| syn::Error::new_spanned(lit, err)),
    }
}
