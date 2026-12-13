use std::collections::HashMap;

use proc_macro2::Span;
use quote::{format_ident, quote};
use syn::LitInt;

use super::{
    Binding, SiblingMethod,
    ir::{
        ArithOp, BuiltinCall, CmpOp, HirCallee, HirExpr, HirExprKind, HirLValue, HirStmt, IntSign,
        LogicOp, TirBuiltin, TirCastOp, TirCond, TirConst, TirExpr, TirExprKind, TirStmt, UnaryOp,
    },
};
use crate::jvm::{
    native_block::{LiftedNatives, NativeBlockInput, parse_return_types, rust_type_for_val},
    types::{
        ArrayElemKind, JvmValType, descriptor_type, extract_array_elem_kind, parse_val_type,
        return_descriptor_type,
    },
};

pub(super) struct TypeChecker<'a> {
    bindings: HashMap<String, Binding>,
    siblings: &'a HashMap<String, SiblingMethod>,
    lifted: &'a mut LiftedNatives,
    next_local: u16,
    expected_return: JvmValType,
    loop_depth: usize,
}

impl<'a> TypeChecker<'a> {
    pub(super) fn new(
        bindings: HashMap<String, Binding>,
        siblings: &'a HashMap<String, SiblingMethod>,
        lifted: &'a mut LiftedNatives,
        next_local: u16,
        expected_return: JvmValType,
    ) -> Self {
        Self {
            bindings,
            siblings,
            lifted,
            next_local,
            expected_return,
            loop_depth: 0,
        }
    }

    pub(super) fn check_stmts(&mut self, stmts: &[HirStmt]) -> syn::Result<Vec<TirStmt>> {
        let mut out = Vec::with_capacity(stmts.len());
        for stmt in stmts {
            out.push(self.check_stmt(stmt)?);
        }
        Ok(out)
    }

    fn check_scoped_stmts(&mut self, stmts: &[HirStmt]) -> syn::Result<Vec<TirStmt>> {
        let saved_bindings = self.bindings.clone();
        let res = self.check_stmts(stmts);
        self.bindings = saved_bindings;
        res
    }

    fn check_stmt(&mut self, stmt: &HirStmt) -> syn::Result<TirStmt> {
        match stmt {
            HirStmt::Let {
                span,
                name,
                annotated_ty,
                init,
            } => {
                let expected_ty = annotated_ty
                    .as_deref()
                    .map(parse_val_type)
                    .transpose()?;
                let init_array_elem = self.resolve_array_elem_kind(init);
                let mut value = self.check_expr(init, expected_ty)?;
                let ty = expected_ty.unwrap_or(value.ty);
                let array_elem = match annotated_ty.as_deref() {
                    Some(syn_ty) => extract_array_elem_kind(syn_ty)?.or(init_array_elem),
                    None => init_array_elem,
                };

                // Automatically insert `checkcast` when a typed reference local is bound
                // from an untyped `Object` / `Array<Object>` / dynamic expression.
                if let Some(syn_ty) = annotated_ty.as_deref() {
                    if ty == JvmValType::StringRef && value.ty != JvmValType::StringRef {
                        value = TirExpr::new(
                            JvmValType::StringRef,
                            TirExprKind::Cast {
                                expr: Box::new(value),
                                cast_op: TirCastOp::CheckCastExpr(quote!("java/lang/String")),
                            },
                        );
                    } else if ty == JvmValType::Ref
                        && array_elem.is_none()
                        && let syn::Type::Path(tp) = syn_ty
                    {
                        let is_untyped_obj = tp
                            .path
                            .get_ident()
                            .is_some_and(|id| id == "Object" || id == "Ref");
                        if !is_untyped_obj {
                            value = TirExpr::new(
                                JvmValType::Ref,
                                TirExprKind::Cast {
                                    expr: Box::new(value),
                                    cast_op: TirCastOp::CheckCastExpr(quote!(#tp::CLASS_NAME)),
                                },
                            );
                        }
                    }
                }

                if ty.local_kind_tokens().is_none() {
                    if ty == JvmValType::Dynamic {
                        return Err(syn::Error::new(
                            *span,
                            "please add a type annotation (e.g. `let x: i32 = ...;`) when binding an external #[mocha_java] call",
                        ));
                    }
                    return Err(syn::Error::new(
                        init.span,
                        "cannot bind a `void` expression to a local variable",
                    ));
                }

                let slot = self.next_local;
                self.next_local = self
                    .next_local
                    .checked_add(ty.slots())
                    .ok_or_else(|| syn::Error::new(*span, "local variable slot overflow"))?;
                self.bindings.insert(
                    name.clone(),
                    Binding::JvmLocal {
                        slot,
                        ty,
                        array_elem,
                    },
                );
                Ok(TirStmt::StoreLocal { slot, ty, value })
            }
            HirStmt::Assign {
                span,
                target,
                value,
            } => self.check_assign(*span, target, value),
            HirStmt::CompoundAssign {
                span,
                target,
                op,
                value,
            } => self.check_compound_assign(*span, target, *op, value),
            HirStmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let cond = self.check_cond(cond)?;
                let then_body = self.check_scoped_stmts(then_body)?;
                let else_body = else_body
                    .as_deref()
                    .map(|stmts| self.check_scoped_stmts(stmts))
                    .transpose()?;
                Ok(TirStmt::If {
                    cond,
                    then_body,
                    else_body,
                })
            }
            HirStmt::While { cond, body, post } => {
                let cond = self.check_cond(cond)?;
                self.loop_depth += 1;
                let body_res = self.check_scoped_stmts(body);
                let post_res = self.check_scoped_stmts(post);
                self.loop_depth -= 1;
                Ok(TirStmt::While {
                    cond,
                    body: body_res?,
                    post: post_res?,
                })
            }
            HirStmt::Break { span } => {
                if self.loop_depth == 0 {
                    return Err(syn::Error::new(
                        *span,
                        "`break` outside of a loop in #[mocha_jvm]",
                    ));
                }
                Ok(TirStmt::Break)
            }
            HirStmt::Continue { span } => {
                if self.loop_depth == 0 {
                    return Err(syn::Error::new(
                        *span,
                        "`continue` outside of a loop in #[mocha_jvm]",
                    ));
                }
                Ok(TirStmt::Continue)
            }
            HirStmt::Return { value, .. } => match value {
                None => Ok(TirStmt::Return {
                    value: None,
                    ty: JvmValType::Void,
                }),
                Some(expr) => {
                    let hint =
                        (self.expected_return != JvmValType::Void).then_some(self.expected_return);
                    let checked = self.check_expr(expr, hint)?;
                    let ty = if self.expected_return != JvmValType::Void {
                        self.expected_return
                    } else {
                        checked.ty
                    };
                    Ok(TirStmt::Return {
                        value: Some(checked),
                        ty,
                    })
                }
            },
            HirStmt::Block(stmts) => Ok(TirStmt::Block(self.check_scoped_stmts(stmts)?)),
            HirStmt::Println { arg } => {
                let checked = arg
                    .as_ref()
                    .map(|expr| self.check_expr(expr, None))
                    .transpose()?;
                Ok(TirStmt::Println { arg: checked })
            }
            HirStmt::JvmRaw { code_ident, body } => Ok(TirStmt::JvmRaw {
                code_ident: code_ident.clone(),
                body: body.clone(),
            }),
            HirStmt::Expr { expr, has_semi } => {
                let hint = (!has_semi && self.expected_return != JvmValType::Void)
                    .then_some(self.expected_return);
                let checked = self.check_expr(expr, hint)?;
                if !has_semi && self.expected_return != JvmValType::Void {
                    Ok(TirStmt::Return {
                        value: Some(checked),
                        ty: self.expected_return,
                    })
                } else {
                    Ok(TirStmt::EvalAndDiscard { expr: checked })
                }
            }
        }
    }

    fn check_assign(
        &mut self,
        _span: Span,
        target: &HirLValue,
        value: &HirExpr,
    ) -> syn::Result<TirStmt> {
        match target {
            HirLValue::ArrayIndex { array, index, .. } => {
                let elem_kind = self
                    .resolve_array_elem_kind(array)
                    .unwrap_or(ArrayElemKind::Ref);
                let array = self.check_expr(array, None)?;
                let index = self.check_expr(index, Some(JvmValType::Int))?;
                let value = self.check_expr(value, Some(elem_kind.val_type()))?;
                Ok(TirStmt::ArrayStore {
                    elem_kind,
                    array,
                    index,
                    value,
                })
            }
            HirLValue::InstanceField { span, field } => {
                let Some(Binding::InstanceField {
                    owner,
                    name,
                    descriptor,
                    ty,
                    ..
                }) = self.bindings.get(&format!("__field_{field}")).cloned()
                else {
                    return Err(syn::Error::new(
                        *span,
                        format!("unknown instance field `{field}` in #[mocha_class]"),
                    ));
                };
                let value = self.check_expr(value, Some(ty))?;
                Ok(TirStmt::PutField {
                    owner,
                    name,
                    descriptor,
                    value,
                })
            }
            HirLValue::Var { span, name } => match self.bindings.get(name).cloned() {
                Some(Binding::StaticField {
                    owner,
                    name,
                    descriptor,
                    ty,
                    ..
                }) => {
                    let value = self.check_expr(value, Some(ty))?;
                    Ok(TirStmt::PutStatic {
                        owner,
                        name,
                        descriptor,
                        value,
                    })
                }
                Some(Binding::JvmLocal { slot, ty, .. }) => {
                    let value = self.check_expr(value, Some(ty))?;
                    Ok(TirStmt::StoreLocal { slot, ty, value })
                }
                Some(_) => Err(syn::Error::new(
                    *span,
                    format!("`{name}` is a parameter or constant; bind a `let mut` local to mutate it"),
                )),
                None => Err(syn::Error::new(
                    *span,
                    format!("unknown local variable `{name}` in #[mocha_jvm]"),
                )),
            },
        }
    }

    fn check_compound_assign(
        &mut self,
        span: Span,
        target: &HirLValue,
        op: ArithOp,
        rhs: &HirExpr,
    ) -> syn::Result<TirStmt> {
        match target {
            HirLValue::Var { span: vspan, name } => match self.bindings.get(name).cloned() {
                Some(Binding::JvmLocal { slot, ty, .. }) => {
                    validate_compound_op(span, ty, op)?;
                    let right = self.check_expr(rhs, Some(ty))?;
                    let left = TirExpr::new(ty, TirExprKind::LoadLocal(slot));
                    let value = TirExpr::new(
                        ty,
                        TirExprKind::Binary {
                            op,
                            op_ty: ty,
                            left: Box::new(left),
                            right: Box::new(right),
                        },
                    );
                    Ok(TirStmt::StoreLocal { slot, ty, value })
                }
                Some(Binding::StaticField {
                    owner,
                    name,
                    descriptor,
                    ty,
                    ..
                }) => {
                    validate_compound_op(span, ty, op)?;
                    let right = self.check_expr(rhs, Some(ty))?;
                    let left = TirExpr::new(
                        ty,
                        TirExprKind::GetStatic {
                            owner: owner.clone(),
                            name: name.clone(),
                            descriptor: descriptor.clone(),
                        },
                    );
                    let value = TirExpr::new(
                        ty,
                        TirExprKind::Binary {
                            op,
                            op_ty: ty,
                            left: Box::new(left),
                            right: Box::new(right),
                        },
                    );
                    Ok(TirStmt::PutStatic {
                        owner,
                        name,
                        descriptor,
                        value,
                    })
                }
                Some(_) => Err(syn::Error::new(
                    *vspan,
                    format!("`{name}` is a parameter or constant; bind a `let mut` local to mutate it"),
                )),
                None => Err(syn::Error::new(
                    *vspan,
                    format!("unknown local variable `{name}` in #[mocha_jvm]"),
                )),
            },
            HirLValue::InstanceField {
                span: fspan,
                field,
            } => {
                let Some(Binding::InstanceField {
                    owner,
                    name,
                    descriptor,
                    ty,
                    ..
                }) = self.bindings.get(&format!("__field_{field}")).cloned()
                else {
                    return Err(syn::Error::new(
                        *fspan,
                        format!("unknown instance field `{field}` in #[mocha_class]"),
                    ));
                };
                validate_compound_op(span, ty, op)?;
                let right = self.check_expr(rhs, Some(ty))?;
                let left = TirExpr::new(
                    ty,
                    TirExprKind::GetInstanceField {
                        owner: owner.clone(),
                        name: name.clone(),
                        descriptor: descriptor.clone(),
                    },
                );
                let value = TirExpr::new(
                    ty,
                    TirExprKind::Binary {
                        op,
                        op_ty: ty,
                        left: Box::new(left),
                        right: Box::new(right),
                    },
                );
                Ok(TirStmt::PutField {
                    owner,
                    name,
                    descriptor,
                    value,
                })
            }
            HirLValue::ArrayIndex { span, .. } => Err(syn::Error::new(
                *span,
                "compound assignment on array elements is not supported in #[mocha_jvm]",
            )),
        }
    }

    fn check_cond(&mut self, expr: &HirExpr) -> syn::Result<TirCond> {
        match &expr.kind {
            HirExprKind::Unary {
                op: UnaryOp::Not,
                expr: inner,
            } => Ok(TirCond::Not(Box::new(self.check_cond(inner)?))),
            HirExprKind::Logic { op, left, right } => {
                let left = Box::new(self.check_cond(left)?);
                let right = Box::new(self.check_cond(right)?);
                Ok(match op {
                    LogicOp::And => TirCond::And(left, right),
                    LogicOp::Or => TirCond::Or(left, right),
                })
            }
            HirExprKind::Cmp { op, left, right } => {
                if matches!(right.kind, HirExprKind::Null) || matches!(left.kind, HirExprKind::Null)
                {
                    let non_null = if matches!(right.kind, HirExprKind::Null) {
                        left
                    } else {
                        right
                    };
                    let is_eq = match op {
                        CmpOp::Eq => true,
                        CmpOp::Ne => false,
                        _ => {
                            return Err(syn::Error::new(
                                expr.span,
                                "only `== null` and `!= null` are supported for null checks",
                            ));
                        }
                    };
                    return Ok(TirCond::NullCheck {
                        expr: Box::new(self.check_expr(non_null, None)?),
                        is_eq,
                    });
                }

                let (left, right, cmp_ty) = self.check_binary_pair(left, right, None)?;
                if matches!(cmp_ty, JvmValType::Ref | JvmValType::StringRef)
                    && !matches!(op, CmpOp::Eq | CmpOp::Ne)
                {
                    return Err(syn::Error::new(
                        expr.span,
                        "only `==` and `!=` are supported for reference comparisons",
                    ));
                }
                Ok(TirCond::Cmp {
                    op: *op,
                    cmp_ty,
                    left: Box::new(left),
                    right: Box::new(right),
                })
            }
            _ => Ok(TirCond::Truth(Box::new(self.check_expr(expr, None)?))),
        }
    }

    fn check_expr(
        &mut self,
        expr: &HirExpr,
        expected: Option<JvmValType>,
    ) -> syn::Result<TirExpr> {
        let span = expr.span;
        match &expr.kind {
            HirExprKind::IntLit { lit, sign } => check_int_lit(lit, *sign, expected),
            HirExprKind::FloatLit(float) => {
                if float.suffix() == "f32" {
                    let value = float.base10_parse::<f32>()?;
                    Ok(TirExpr::new(
                        JvmValType::Float,
                        TirExprKind::Const(TirConst::Float(value)),
                    ))
                } else {
                    let value = float.base10_parse::<f64>()?;
                    Ok(TirExpr::new(
                        JvmValType::Double,
                        TirExprKind::Const(TirConst::Double(value)),
                    ))
                }
            }
            HirExprKind::BoolLit(b) => Ok(TirExpr::new(
                JvmValType::Int,
                TirExprKind::Const(TirConst::Int(i32::from(*b))),
            )),
            HirExprKind::StrLit(s) => Ok(TirExpr::new(
                JvmValType::StringRef,
                TirExprKind::Const(TirConst::Str(s.clone())),
            )),
            HirExprKind::This => Ok(TirExpr::new(JvmValType::Ref, TirExprKind::LoadThis)),
            HirExprKind::Null => Ok(TirExpr::new(
                JvmValType::Ref,
                TirExprKind::Const(TirConst::Null),
            )),
            HirExprKind::Var(name) => match self.bindings.get(name).cloned() {
                Some(Binding::JvmArg { index, ty, .. }) => {
                    Ok(TirExpr::new(ty, TirExprKind::LoadArg(index)))
                }
                Some(Binding::JvmLocal { slot, ty, .. }) => {
                    Ok(TirExpr::new(ty, TirExprKind::LoadLocal(slot)))
                }
                Some(Binding::RustConst { ident, ty }) => {
                    if !matches!(
                        ty,
                        JvmValType::StringRef
                            | JvmValType::Int
                            | JvmValType::Long
                            | JvmValType::Float
                            | JvmValType::Double
                    ) {
                        return Err(syn::Error::new_spanned(
                            ident,
                            "unsupported #[rust] constant type in #[mocha_jvm]",
                        ));
                    }
                    Ok(TirExpr::new(ty, TirExprKind::RustConst(ident)))
                }
                Some(Binding::StaticField {
                    owner,
                    name,
                    descriptor,
                    ty,
                    ..
                }) => Ok(TirExpr::new(
                    ty,
                    TirExprKind::GetStatic {
                        owner,
                        name,
                        descriptor,
                    },
                )),
                Some(Binding::InstanceField { .. }) | None => Err(syn::Error::new(
                    span,
                    format!("unknown variable `{name}` in #[mocha_jvm]"),
                )),
            },
            HirExprKind::InstanceField(field) => {
                let Some(Binding::InstanceField {
                    owner,
                    name,
                    descriptor,
                    ty,
                    ..
                }) = self.bindings.get(&format!("__field_{field}")).cloned()
                else {
                    return Err(syn::Error::new(
                        span,
                        format!("unknown instance field `{field}` in #[mocha_class]"),
                    ));
                };
                Ok(TirExpr::new(
                    ty,
                    TirExprKind::GetInstanceField {
                        owner,
                        name,
                        descriptor,
                    },
                ))
            }
            HirExprKind::ArrayIndex { array, index } => {
                let elem_kind = self
                    .resolve_array_elem_kind(array)
                    .unwrap_or(ArrayElemKind::Ref);
                let array = self.check_expr(array, None)?;
                let index = self.check_expr(index, Some(JvmValType::Int))?;
                Ok(TirExpr::new(
                    elem_kind.val_type(),
                    TirExprKind::ArrayLoad {
                        elem_kind,
                        array: Box::new(array),
                        index: Box::new(index),
                    },
                ))
            }
            HirExprKind::Unary { op, expr: inner } => match op {
                UnaryOp::Neg => {
                    let inner = self.check_expr(inner, expected)?;
                    if !matches!(
                        inner.ty,
                        JvmValType::Int
                            | JvmValType::Long
                            | JvmValType::Float
                            | JvmValType::Double
                    ) {
                        return Err(syn::Error::new(
                            span,
                            "unary `-` requires a numeric JVM expression",
                        ));
                    }
                    let ty = inner.ty;
                    Ok(TirExpr::new(
                        ty,
                        TirExprKind::Unary {
                            op: UnaryOp::Neg,
                            expr: Box::new(inner),
                        },
                    ))
                }
                UnaryOp::Not => {
                    let inner = self.check_expr(inner, Some(JvmValType::Int))?;
                    if !matches!(inner.ty, JvmValType::Int | JvmValType::Dynamic) {
                        return Err(syn::Error::new(
                            span,
                            "unary `!` requires a boolean or int JVM expression",
                        ));
                    }
                    Ok(TirExpr::new(
                        JvmValType::Int,
                        TirExprKind::Unary {
                            op: UnaryOp::Not,
                            expr: Box::new(inner),
                        },
                    ))
                }
            },
            HirExprKind::Binary { op, left, right } => {
                let (left, right, op_ty) = if matches!(op, ArithOp::Shl | ArithOp::Shr) {
                    let l = self.check_expr(left, expected)?;
                    let r = self.check_expr(right, Some(JvmValType::Int))?;
                    let effective = if l.ty == JvmValType::Dynamic {
                        JvmValType::Int
                    } else {
                        l.ty
                    };
                    (l, r, effective)
                } else {
                    self.check_binary_pair(left, right, expected)?
                };
                validate_arith_op(span, op_ty, *op)?;
                Ok(TirExpr::new(
                    op_ty,
                    TirExprKind::Binary {
                        op: *op,
                        op_ty,
                        left: Box::new(left),
                        right: Box::new(right),
                    },
                ))
            }
            HirExprKind::Cmp { .. } | HirExprKind::Logic { .. } => {
                let cond = self.check_cond(expr)?;
                Ok(TirExpr::new(
                    JvmValType::Int,
                    TirExprKind::MaterializeBool(Box::new(cond)),
                ))
            }
            HirExprKind::Cast { expr: inner, ty } => {
                let dst_ty = parse_val_type(ty)?;
                let src_hint = (dst_ty == JvmValType::Long).then_some(JvmValType::Long);
                let checked = self.check_expr(inner, src_hint)?;
                let effective_src = if checked.ty == JvmValType::Dynamic {
                    if dst_ty == JvmValType::Ref {
                        JvmValType::Ref
                    } else {
                        JvmValType::Int
                    }
                } else {
                    checked.ty
                };
                let narrow_hint = if let syn::Type::Path(tp) = ty.as_ref() {
                    tp.path.get_ident().map(|id| id.to_string())
                } else {
                    None
                };
                let cast_op = match (effective_src, dst_ty) {
                    (JvmValType::Int, JvmValType::Int) => match narrow_hint.as_deref() {
                        Some("i8") => TirCastOp::I2b,
                        Some("i16") => TirCastOp::I2s,
                        Some("u16" | "char") => TirCastOp::I2c,
                        _ => TirCastOp::Noop,
                    },
                    (JvmValType::Long, JvmValType::Long)
                    | (JvmValType::Float, JvmValType::Float)
                    | (JvmValType::Double, JvmValType::Double) => TirCastOp::Noop,
                    (JvmValType::Int, JvmValType::Long) => TirCastOp::I2l,
                    (JvmValType::Int, JvmValType::Float) => TirCastOp::I2f,
                    (JvmValType::Int, JvmValType::Double) => TirCastOp::I2d,
                    (JvmValType::Long, JvmValType::Int) => TirCastOp::L2i,
                    (JvmValType::Long, JvmValType::Float) => TirCastOp::L2f,
                    (JvmValType::Long, JvmValType::Double) => TirCastOp::L2d,
                    (JvmValType::Float, JvmValType::Int) => TirCastOp::F2i,
                    (JvmValType::Float, JvmValType::Long) => TirCastOp::F2l,
                    (JvmValType::Float, JvmValType::Double) => TirCastOp::F2d,
                    (JvmValType::Double, JvmValType::Int) => TirCastOp::D2i,
                    (JvmValType::Double, JvmValType::Long) => TirCastOp::D2l,
                    (JvmValType::Double, JvmValType::Float) => TirCastOp::D2f,
                    (JvmValType::Ref | JvmValType::StringRef, JvmValType::Ref) => {
                        TirCastOp::CheckCastExpr(quote!(#ty::CLASS_NAME))
                    }
                    _ => {
                        return Err(syn::Error::new_spanned(
                            ty,
                            "unsupported primitive cast in #[mocha_jvm]",
                        ));
                    }
                };
                Ok(TirExpr::new(
                    dst_ty,
                    TirExprKind::Cast {
                        expr: Box::new(checked),
                        cast_op,
                    },
                ))
            }
            HirExprKind::IfExpr {
                cond,
                then_expr,
                else_expr,
            } => {
                let cond = self.check_cond(cond)?;
                let then_hint = expected.or_else(|| self.peek_expr_type(else_expr));
                let then_checked = self.check_expr(then_expr, then_hint)?;
                let else_hint = if then_checked.ty != JvmValType::Dynamic {
                    Some(then_checked.ty)
                } else {
                    expected
                };
                let else_checked = self.check_expr(else_expr, else_hint)?;
                let ty = if then_checked.ty == JvmValType::Dynamic {
                    else_checked.ty
                } else {
                    then_checked.ty
                };
                Ok(TirExpr::new(
                    ty,
                    TirExprKind::IfExpr {
                        cond: Box::new(cond),
                        then_expr: Box::new(then_checked),
                        else_expr: Box::new(else_checked),
                    },
                ))
            }
            HirExprKind::Call { func, args } => self.check_call(func, args),
            HirExprKind::NativeBlock(mac) => self.check_native_block(mac),
            HirExprKind::JvmRaw {
                code_ident,
                ret_ty,
                body,
            } => {
                let ty = parse_val_type(ret_ty)?;
                Ok(TirExpr::new(
                    ty,
                    TirExprKind::JvmRaw {
                        code_ident: code_ident.clone(),
                        body: body.clone(),
                    },
                ))
            }
        }
    }

    fn check_call(&mut self, func: &HirCallee, args: &[HirExpr]) -> syn::Result<TirExpr> {
        match func {
            HirCallee::Qualified(path) => {
                let checked_args = args
                    .iter()
                    .map(|a| self.check_expr(a, None))
                    .collect::<syn::Result<Vec<_>>>()?;
                let mut emit_path = path.clone();
                let last = emit_path
                    .segments
                    .last_mut()
                    .expect("qualified path has at least two segments");
                last.ident = format_ident!("__mocha_emit_{}", last.ident);
                Ok(TirExpr::new(
                    JvmValType::Dynamic,
                    TirExprKind::DynamicEmitCall {
                        emit_path: quote!(#emit_path),
                        args: checked_args,
                    },
                ))
            }
            HirCallee::Named(name) => {
                let checked_args = args
                    .iter()
                    .map(|a| self.check_expr(a, None))
                    .collect::<syn::Result<Vec<_>>>()?;
                if let Some(sibling) = self.siblings.get(name).cloned() {
                    return Ok(TirExpr::new(
                        sibling.return_type,
                        TirExprKind::SiblingCall {
                            owner: sibling.owner,
                            name: name.clone(),
                            descriptor: sibling.descriptor,
                            args: checked_args,
                        },
                    ));
                }
                let emit_ident = format_ident!("__mocha_emit_{name}");
                Ok(TirExpr::new(
                    JvmValType::Dynamic,
                    TirExprKind::DynamicEmitCall {
                        emit_path: quote!(#emit_ident),
                        args: checked_args,
                    },
                ))
            }
            HirCallee::Builtin(builtin) => match builtin {
                BuiltinCall::GetStatic { owner, field, desc } => {
                    let ty = descriptor_type(desc)?;
                    Ok(TirExpr::new(
                        ty,
                        TirExprKind::Builtin(TirBuiltin::GetStatic {
                            owner: owner.clone(),
                            field: field.clone(),
                            desc: desc.clone(),
                        }),
                    ))
                }
                BuiltinCall::PutStatic {
                    owner,
                    field,
                    desc,
                    value,
                } => {
                    let expected = descriptor_type(desc).ok();
                    let value = self.check_expr(value, expected)?;
                    Ok(TirExpr::new(
                        JvmValType::Void,
                        TirExprKind::Builtin(TirBuiltin::PutStatic {
                            owner: owner.clone(),
                            field: field.clone(),
                            desc: desc.clone(),
                            value: Box::new(value),
                        }),
                    ))
                }
                BuiltinCall::GetField {
                    obj,
                    owner,
                    field,
                    desc,
                } => {
                    let obj = self.check_expr(obj, None)?;
                    let ty = descriptor_type(desc)?;
                    Ok(TirExpr::new(
                        ty,
                        TirExprKind::Builtin(TirBuiltin::GetField {
                            obj: Box::new(obj),
                            owner: owner.clone(),
                            field: field.clone(),
                            desc: desc.clone(),
                        }),
                    ))
                }
                BuiltinCall::PutField {
                    obj,
                    owner,
                    field,
                    desc,
                    value,
                } => {
                    let obj = self.check_expr(obj, None)?;
                    let expected = descriptor_type(desc).ok();
                    let value = self.check_expr(value, expected)?;
                    Ok(TirExpr::new(
                        JvmValType::Void,
                        TirExprKind::Builtin(TirBuiltin::PutField {
                            obj: Box::new(obj),
                            owner: owner.clone(),
                            field: field.clone(),
                            desc: desc.clone(),
                            value: Box::new(value),
                        }),
                    ))
                }
                BuiltinCall::Invoke {
                    kind,
                    receiver,
                    owner,
                    method,
                    desc,
                    args,
                } => {
                    let receiver = receiver
                        .as_deref()
                        .map(|r| self.check_expr(r, None).map(Box::new))
                        .transpose()?;
                    let checked_args = args
                        .iter()
                        .map(|a| self.check_expr(a, None))
                        .collect::<syn::Result<Vec<_>>>()?;
                    let ret = return_descriptor_type(desc)?;
                    Ok(TirExpr::new(
                        ret,
                        TirExprKind::Builtin(TirBuiltin::Invoke {
                            kind: *kind,
                            receiver,
                            owner: owner.clone(),
                            method: method.clone(),
                            desc: desc.clone(),
                            args: checked_args,
                        }),
                    ))
                }
                BuiltinCall::NewObject { class } => Ok(TirExpr::new(
                    JvmValType::Ref,
                    TirExprKind::Builtin(TirBuiltin::NewObject {
                        class: class.clone(),
                    }),
                )),
                BuiltinCall::Construct { class, desc, args } => {
                    let checked_args = args
                        .iter()
                        .map(|a| self.check_expr(a, None))
                        .collect::<syn::Result<Vec<_>>>()?;
                    Ok(TirExpr::new(
                        JvmValType::Ref,
                        TirExprKind::Builtin(TirBuiltin::Construct {
                            class: class.clone(),
                            desc: desc.clone(),
                            args: checked_args,
                        }),
                    ))
                }
                BuiltinCall::CheckCast { value, class } => {
                    let value = self.check_expr(value, None)?;
                    Ok(TirExpr::new(
                        JvmValType::Ref,
                        TirExprKind::Builtin(TirBuiltin::CheckCast {
                            value: Box::new(value),
                            class: class.clone(),
                        }),
                    ))
                }
                BuiltinCall::InstanceOf { value, class } => {
                    let value = self.check_expr(value, None)?;
                    Ok(TirExpr::new(
                        JvmValType::Int,
                        TirExprKind::Builtin(TirBuiltin::InstanceOf {
                            value: Box::new(value),
                            class: class.clone(),
                        }),
                    ))
                }
            },
        }
    }

    fn check_native_block(&mut self, mac: &syn::Macro) -> syn::Result<TirExpr> {
        let input: NativeBlockInput = syn::parse2(mac.tokens.clone())?;
        let mut capture_exprs = Vec::with_capacity(input.captures.len());
        let mut capture_tys = Vec::with_capacity(input.captures.len());
        for capture in input.captures {
            let ident = capture.ident;
            let hir = HirExpr::new(ident.span(), HirExprKind::Var(ident.to_string()));
            let checked = self.check_expr(&hir, None)?;
            let rust_ty = match capture.ty {
                Some(explicit) => explicit,
                None => rust_type_for_val(checked.ty)?,
            };
            capture_exprs.push(checked);
            capture_tys.push((ident, rust_ty));
        }
        let (ret_val_ty, ret_rust_ty) = parse_return_types(&input.return_type)?;
        let invoke_op = self.lifted.lift(capture_tys, ret_rust_ty, input.body)?;
        Ok(TirExpr::new(
            ret_val_ty,
            TirExprKind::NativeInvoke {
                captures: capture_exprs,
                invoke_op,
            },
        ))
    }

    fn check_binary_pair(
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

    fn peek_expr_type(&self, expr: &HirExpr) -> Option<JvmValType> {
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
            HirExprKind::This | HirExprKind::Null => Some(JvmValType::Ref),
            HirExprKind::Var(name) => match self.bindings.get(name) {
                Some(Binding::JvmArg { ty, .. })
                | Some(Binding::JvmLocal { ty, .. })
                | Some(Binding::RustConst { ty, .. })
                | Some(Binding::StaticField { ty, .. }) => Some(*ty),
                _ => None,
            },
            HirExprKind::InstanceField(field) => match self.bindings.get(&format!("__field_{field}")) {
                Some(Binding::InstanceField { ty, .. }) => Some(*ty),
                _ => None,
            },
            HirExprKind::ArrayIndex { array, .. } => {
                self.resolve_array_elem_kind(array).map(ArrayElemKind::val_type)
            }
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
            _ => None,
        }
    }

    fn resolve_array_elem_kind(&self, expr: &HirExpr) -> Option<ArrayElemKind> {
        match &expr.kind {
            HirExprKind::InstanceField(field) => {
                match self.bindings.get(&format!("__field_{field}")) {
                    Some(Binding::InstanceField { array_elem, .. }) => *array_elem,
                    _ => None,
                }
            }
            HirExprKind::Var(name) => match self.bindings.get(name) {
                Some(Binding::StaticField { array_elem, .. })
                | Some(Binding::JvmArg { array_elem, .. })
                | Some(Binding::JvmLocal { array_elem, .. }) => *array_elem,
                _ => None,
            },
            _ => None,
        }
    }
}

fn validate_arith_op(span: Span, ty: JvmValType, op: ArithOp) -> syn::Result<()> {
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
            "unsupported binary operation in #[mocha_jvm]",
        ))
    }
}

fn validate_compound_op(span: Span, ty: JvmValType, op: ArithOp) -> syn::Result<()> {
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
            "unsupported compound assignment in #[mocha_jvm]",
        ))
    }
}

fn check_int_lit(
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
            format!("unsupported integer literal suffix `{suffix}` in #[mocha_jvm]"),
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
