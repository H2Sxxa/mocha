use crate::jvm::{
    translator::{
        Binding,
        ir::{ArithOp, HirCallee, HirExpr, HirExprKind, TirExpr, UnaryOp},
    },
    types::{ArrayElemKind, JvmValType, parse_val_type},
};

use super::{TypeChecker, integer_literals::peek_int_lit_type};

impl TypeChecker<'_> {
    pub(super) fn check_binary_pair(
        &mut self,
        left: &HirExpr,
        right: &HirExpr,
        expected: Option<JvmValType>,
    ) -> syn::Result<(TirExpr, TirExpr, JvmValType)> {
        let left_hint = self.peek_expr_type(right).or(expected);
        let l = self.check_expr(left, left_hint)?;
        let right_hint = if l.ty != JvmValType::Dynamic && !is_auto_int_hir(left) {
            Some(l.ty)
        } else {
            expected
        };
        let r = self.check_expr(right, right_hint)?;
        let effective = if l.ty == JvmValType::Dynamic || r.ty == JvmValType::Dynamic {
            JvmValType::Dynamic
        } else if is_auto_int_hir(left) && is_auto_int_hir(right) {
            JvmValType::Int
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
                op: UnaryOp::Not, ..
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
            HirExprKind::ArrayIndex { array, .. } => self
                .resolve_array_elem_kind(array)
                .map(ArrayElemKind::val_type),
            HirExprKind::Unary {
                op: UnaryOp::Neg,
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

pub(super) fn is_auto_int_hir(expr: &HirExpr) -> bool {
    let HirExprKind::IntLit { lit, sign } = &expr.kind else {
        return false;
    };
    lit.suffix().is_empty() && peek_int_lit_type(lit, *sign).is_none()
}
