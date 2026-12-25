use std::collections::HashMap;

use proc_macro2::Span;
use quote::{format_ident, quote};

use super::{
    Binding, SiblingMethod,
    ir::{
        ArithOp, CmpOp, HirExpr, HirExprKind, HirLValue, HirStmt, LogicOp, TirCastOp, TirCond,
        TirConst, TirExpr, TirExprKind, TirNarrow, TirStmt, UnaryOp,
    },
};
use crate::jvm::{
    native_block::LiftedNatives,
    types::{ArrayElemKind, JvmValType, extract_array_elem_kind, parse_val_type},
};

mod call;
mod expression_typing;
mod integer_literals;
mod operators;
mod path_resolution;
mod static_field;
mod try_catch;

use expression_typing::is_auto_int_hir;
use integer_literals::check_int_lit;
use operators::{validate_arith_op, validate_compound_op};
use static_field::StaticFieldTarget;

pub(super) struct TypeChecker<'a> {
    bindings: HashMap<String, Binding>,
    siblings: &'a HashMap<String, SiblingMethod>,
    const_strings: HashMap<String, String>,
    rust_types: HashMap<String, syn::Type>,
    self_type: Option<syn::Type>,
    lifted: &'a mut LiftedNatives,
    next_local: u16,
    expected_return: JvmValType,
    expected_return_syn: Option<syn::Type>,
    loop_depth: usize,
}

impl<'a> TypeChecker<'a> {
    pub(super) fn new(
        bindings: HashMap<String, Binding>,
        siblings: &'a HashMap<String, SiblingMethod>,
        const_strings: HashMap<String, String>,
        rust_types: HashMap<String, syn::Type>,
        self_type: Option<syn::Type>,
        lifted: &'a mut LiftedNatives,
        next_local: u16,
        expected_return: JvmValType,
        expected_return_syn: Option<syn::Type>,
    ) -> Self {
        Self {
            bindings,
            siblings,
            const_strings,
            rust_types,
            self_type,
            lifted,
            next_local,
            expected_return,
            expected_return_syn,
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
        let saved_rust_types = self.rust_types.clone();
        let res = self.check_stmts(stmts);
        self.bindings = saved_bindings;
        self.rust_types = saved_rust_types;
        res
    }

    fn alloc_local(&mut self, slots: u16, span: Span) -> syn::Result<u16> {
        let slot = self.next_local;
        self.next_local = self
            .next_local
            .checked_add(slots)
            .ok_or_else(|| syn::Error::new(span, "local variable slot overflow"))?;
        Ok(slot)
    }

    fn check_stmt(&mut self, stmt: &HirStmt) -> syn::Result<TirStmt> {
        match stmt {
            HirStmt::Let {
                span,
                name,
                annotated_ty,
                init,
            } => {
                let expected_ty = annotated_ty.as_deref().map(parse_val_type).transpose()?;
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
                        let is_untyped_obj =
                            tp.path.get_ident().is_some_and(|id| id == "JvmObject");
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
                            "please add a type annotation (e.g. `let x: i32 = ...;`) when binding an external #[mocha_bind] call",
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
                if let Some(syn_ty) = annotated_ty
                    .as_deref()
                    .cloned()
                    .or_else(|| self.infer_rust_type(init))
                {
                    self.rust_types.insert(name.clone(), syn_ty);
                } else {
                    self.rust_types.remove(name);
                }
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
            HirStmt::Try {
                span,
                body,
                catches,
                finally,
            } => self.check_try(*span, body, catches, finally),
            HirStmt::Break { span } => {
                if self.loop_depth == 0 {
                    return Err(syn::Error::new(
                        *span,
                        "`break` outside of a loop in Mocha bytecode",
                    ));
                }
                Ok(TirStmt::Break)
            }
            HirStmt::Continue { span } => {
                if self.loop_depth == 0 {
                    return Err(syn::Error::new(
                        *span,
                        "`continue` outside of a loop in Mocha bytecode",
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
                    let checked = self.coerce_return_value(checked);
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
                    let checked = self.coerce_return_value(checked);
                    Ok(TirStmt::Return {
                        value: Some(checked),
                        ty: self.expected_return,
                    })
                } else {
                    Ok(TirStmt::EvalAndDiscard { expr: checked })
                }
            }
            HirStmt::InitField { span, field, value } => {
                let Some(self_ty) = self.self_type.clone() else {
                    return Err(syn::Error::new(
                        *span,
                        "field initialization requires a `#[mocha_class_impl]` constructor",
                    ));
                };
                let value = self.check_expr(value, None)?;
                Ok(TirStmt::ClassFieldSet {
                    class_path: quote!(#self_ty),
                    field: field.clone(),
                    object: TirExpr::new(JvmValType::Ref, TirExprKind::LoadThis),
                    value,
                })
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
                    .unwrap_or(ArrayElemKind::Dynamic);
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
                let Some(self_ty) = self.self_type.clone() else {
                    return Err(syn::Error::new(
                        *span,
                        "`self` field assignment is only valid inside `#[mocha_class_impl]`",
                    ));
                };
                let value = self.check_expr(value, None)?;
                Ok(TirStmt::ClassFieldSet {
                    class_path: quote!(#self_ty),
                    field: field.clone(),
                    object: TirExpr::new(JvmValType::Ref, TirExprKind::LoadThis),
                    value,
                })
            }
            HirLValue::ObjectField {
                span,
                object,
                field,
            } => {
                let handle_path = self.resolve_handle_path(object).ok_or_else(|| {
                    syn::Error::new(
                        *span,
                        "object field assignment requires a typed handle value",
                    )
                })?;
                let object = self.check_expr(object, None)?;
                let value = self.check_expr(value, None)?;
                Ok(TirStmt::ClassFieldSet {
                    class_path: quote!(#handle_path),
                    field: field.clone(),
                    object,
                    value,
                })
            }
            HirLValue::Var { span, name } => match self.bindings.get(name).cloned() {
                Some(Binding::StaticField { name, .. }) => Err(syn::Error::new(
                    *span,
                    format!("`{name}` is a `JvmStatic` field; use `Self::{name}.set(value)`"),
                )),
                Some(Binding::JvmLocal { slot, ty, .. }) => {
                    let value = self.check_expr(value, Some(ty))?;
                    Ok(TirStmt::StoreLocal { slot, ty, value })
                }
                Some(_) => Err(syn::Error::new(
                    *span,
                    format!(
                        "`{name}` is a parameter or constant; bind a `let mut` local to mutate it"
                    ),
                )),
                None => Err(syn::Error::new(
                    *span,
                    format!("unknown local variable `{name}` in Mocha bytecode"),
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
                Some(Binding::StaticField { name, .. }) => Err(syn::Error::new(
                    *vspan,
                    format!(
                        "`{name}` is a `JvmStatic` field; use `Self::{name}.get()` / `.set(value)`"
                    ),
                )),
                Some(_) => Err(syn::Error::new(
                    *vspan,
                    format!(
                        "`{name}` is a parameter or constant; bind a `let mut` local to mutate it"
                    ),
                )),
                None => Err(syn::Error::new(
                    *vspan,
                    format!("unknown local variable `{name}` in Mocha bytecode"),
                )),
            },
            HirLValue::InstanceField { span: fspan, field } => {
                let Some(self_ty) = self.self_type.clone() else {
                    return Err(syn::Error::new(
                        *fspan,
                        "`self` field assignment is only valid inside `#[mocha_class_impl]`",
                    ));
                };
                let hint = self.peek_expr_type(rhs);
                let right = self.check_expr(rhs, hint)?;
                let op_ty = if right.ty == JvmValType::Dynamic || is_auto_int_tir(&right) {
                    JvmValType::Dynamic
                } else {
                    right.ty
                };
                validate_compound_op(span, op_ty, op)?;
                let left = TirExpr::new(
                    op_ty,
                    TirExprKind::ClassFieldGet {
                        class_path: quote!(#self_ty),
                        field: field.clone(),
                        object: Box::new(TirExpr::new(JvmValType::Ref, TirExprKind::LoadThis)),
                    },
                );
                let value = TirExpr::new(
                    op_ty,
                    TirExprKind::Binary {
                        op,
                        op_ty,
                        left: Box::new(left),
                        right: Box::new(right),
                    },
                );
                Ok(TirStmt::ClassFieldSet {
                    class_path: quote!(#self_ty),
                    field: field.clone(),
                    object: TirExpr::new(JvmValType::Ref, TirExprKind::LoadThis),
                    value,
                })
            }
            HirLValue::ObjectField { object, field, .. } => {
                let handle_path = self.resolve_handle_path(object).ok_or_else(|| {
                    syn::Error::new(
                        span,
                        "compound field assignment requires a typed handle value",
                    )
                })?;
                let object_value = self.check_expr(object, None)?;
                let hint = self.peek_expr_type(rhs);
                let right = self.check_expr(rhs, hint)?;
                let op_ty = if right.ty == JvmValType::Dynamic || is_auto_int_tir(&right) {
                    JvmValType::Dynamic
                } else {
                    right.ty
                };
                validate_compound_op(span, op_ty, op)?;

                let object_slot = self.next_local;
                self.next_local = self
                    .next_local
                    .checked_add(JvmValType::Ref.slots())
                    .ok_or_else(|| syn::Error::new(span, "local variable slot overflow"))?;
                let load_object =
                    || TirExpr::new(JvmValType::Ref, TirExprKind::LoadLocal(object_slot));
                let left = TirExpr::new(
                    op_ty,
                    TirExprKind::ClassFieldGet {
                        class_path: quote!(#handle_path),
                        field: field.clone(),
                        object: Box::new(load_object()),
                    },
                );
                let value = TirExpr::new(
                    op_ty,
                    TirExprKind::Binary {
                        op,
                        op_ty,
                        left: Box::new(left),
                        right: Box::new(right),
                    },
                );
                Ok(TirStmt::Block(vec![
                    TirStmt::StoreLocal {
                        slot: object_slot,
                        ty: JvmValType::Ref,
                        value: object_value,
                    },
                    TirStmt::ClassFieldSet {
                        class_path: quote!(#handle_path),
                        field: field.clone(),
                        object: load_object(),
                        value,
                    },
                ]))
            }
            HirLValue::ArrayIndex { span, .. } => Err(syn::Error::new(
                *span,
                "compound assignment on array elements is not supported in Mocha bytecode",
            )),
        }
    }

    fn coerce_return_value(&self, value: TirExpr) -> TirExpr {
        if !matches!(
            self.expected_return,
            JvmValType::Ref | JvmValType::StringRef
        ) {
            return value;
        }
        let Some(syn_ty) = &self.expected_return_syn else {
            return value;
        };
        let Some(class) = return_checkcast_class(syn_ty) else {
            return value;
        };
        if !matches!(
            value.ty,
            JvmValType::Ref | JvmValType::StringRef | JvmValType::Dynamic
        ) {
            return value;
        }
        TirExpr::new(
            self.expected_return,
            TirExprKind::Cast {
                expr: Box::new(value),
                cast_op: TirCastOp::CheckCastExpr(class),
            },
        )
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

    fn check_expr(&mut self, expr: &HirExpr, expected: Option<JvmValType>) -> syn::Result<TirExpr> {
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
            HirExprKind::Var(name) => match self.bindings.get(name).cloned() {
                Some(Binding::JvmArg { index, ty, .. }) => {
                    Ok(TirExpr::new(ty, TirExprKind::LoadArg(index)))
                }
                Some(Binding::JvmLocal { slot, ty, .. }) => {
                    Ok(TirExpr::new(ty, TirExprKind::LoadLocal(slot)))
                }
                Some(Binding::RustConst { value, ty }) => {
                    if !matches!(
                        ty,
                        JvmValType::StringRef
                            | JvmValType::Int
                            | JvmValType::Long
                            | JvmValType::Float
                            | JvmValType::Double
                    ) {
                        return Err(syn::Error::new_spanned(
                            value,
                            "unsupported #[rust] constant type in Mocha bytecode",
                        ));
                    }
                    Ok(TirExpr::new(ty, TirExprKind::RustConst(value)))
                }
                Some(Binding::StaticField { name, .. }) => Err(syn::Error::new(
                    span,
                    format!(
                        "`{name}` is a `JvmStatic` field; use `Self::{name}.get()` or `Self::{name}.set(value)`"
                    ),
                )),
                None => Err(syn::Error::new(
                    span,
                    format!("unknown variable `{name}` in Mocha bytecode"),
                )),
            },
            HirExprKind::Path(path) => {
                let last = path
                    .segments
                    .last()
                    .expect("qualified path has at least one segment");
                let name = last.ident.to_string();
                if self.is_self_type_path_prefix(path)
                    && let Some(binding) = self.bindings.get(&name).cloned()
                {
                    match binding {
                        Binding::RustConst { value, ty } => {
                            return Ok(TirExpr::new(ty, TirExprKind::RustConst(value)));
                        }
                        Binding::StaticField {
                            owner,
                            name,
                            descriptor,
                            ty,
                            ..
                        } => {
                            return Ok(TirExpr::new(
                                ty,
                                TirExprKind::GetStatic {
                                    owner,
                                    name,
                                    descriptor,
                                },
                            ));
                        }
                        _ => {}
                    }
                }
                let Some(ty) = expected else {
                    return Err(syn::Error::new_spanned(
                        path,
                        "cross-class constant needs a typed context (e.g. `let value: i32 = Type::CONST;`)",
                    ));
                };
                if !matches!(
                    ty,
                    JvmValType::StringRef
                        | JvmValType::Int
                        | JvmValType::Long
                        | JvmValType::Float
                        | JvmValType::Double
                ) {
                    return Err(syn::Error::new_spanned(
                        path,
                        "cross-class constants are limited to primitives and strings",
                    ));
                }
                Ok(TirExpr::new(
                    ty,
                    TirExprKind::ExternalRustConst(quote!(#path)),
                ))
            }
            HirExprKind::InstanceField(field) => {
                let Some(self_ty) = self.self_type.clone() else {
                    return Err(syn::Error::new(
                        span,
                        "`self` field access is only valid inside `#[mocha_class_impl]`",
                    ));
                };
                Ok(TirExpr::new(
                    expected.unwrap_or(JvmValType::Dynamic),
                    TirExprKind::ClassFieldGet {
                        class_path: quote!(#self_ty),
                        field: field.clone(),
                        object: Box::new(TirExpr::new(JvmValType::Ref, TirExprKind::LoadThis)),
                    },
                ))
            }
            HirExprKind::ObjectField { object, field } => {
                let handle_path = self.resolve_handle_path(object).ok_or_else(|| {
                    syn::Error::new(
                        span,
                        "field access requires a typed handle value; annotate the receiver with its handle type",
                    )
                })?;
                let object = self.check_expr(object, None)?;
                Ok(TirExpr::new(
                    expected.unwrap_or(JvmValType::Dynamic),
                    TirExprKind::ClassFieldGet {
                        class_path: quote!(#handle_path),
                        field: field.clone(),
                        object: Box::new(object),
                    },
                ))
            }
            HirExprKind::MethodCall {
                receiver,
                method,
                args,
            } => {
                if let Some(target) = self.resolve_static_field_target(receiver) {
                    match (method.as_str(), args.as_slice()) {
                        ("get", []) => {
                            return match target {
                                StaticFieldTarget::Local {
                                    owner,
                                    name,
                                    descriptor,
                                    ty,
                                    ..
                                } => Ok(TirExpr::new(
                                    ty,
                                    TirExprKind::GetStatic {
                                        owner,
                                        name,
                                        descriptor,
                                    },
                                )),
                                StaticFieldTarget::External { class_path, field } => {
                                    Ok(TirExpr::new(
                                        expected.unwrap_or(JvmValType::Dynamic),
                                        TirExprKind::StaticFieldGet {
                                            class_path: quote!(#class_path),
                                            field,
                                        },
                                    ))
                                }
                            };
                        }
                        ("set", [value]) => {
                            let value = match &target {
                                StaticFieldTarget::Local { ty, .. } => {
                                    self.check_expr(value, Some(*ty))?
                                }
                                StaticFieldTarget::External { .. } => {
                                    self.check_expr(value, None)?
                                }
                            };
                            let (class_path, field) = match target {
                                StaticFieldTarget::Local {
                                    class_path,
                                    rust_name,
                                    ..
                                } => (class_path, rust_name),
                                StaticFieldTarget::External { class_path, field } => {
                                    (quote!(#class_path), field)
                                }
                            };
                            return Ok(TirExpr::new(
                                JvmValType::Void,
                                TirExprKind::StaticFieldSet {
                                    class_path,
                                    field,
                                    value: Box::new(value),
                                },
                            ));
                        }
                        _ => {
                            return Err(syn::Error::new(
                                span,
                                "`JvmStatic<T>` only supports `.get()` and `.set(value)` in Mocha bytecode",
                            ));
                        }
                    }
                }
                let handle_path = self.resolve_handle_path(receiver).ok_or_else(|| {
                    syn::Error::new(
                        span,
                        "method call requires a typed handle receiver; annotate it with its handle type",
                    )
                })?;
                let receiver = self.check_expr(receiver, None)?;
                let checked_args = args
                    .iter()
                    .map(|arg| self.check_expr(arg, None))
                    .collect::<syn::Result<Vec<_>>>()?;
                let emit_ident = format_ident!("__mocha_emit_{method}");
                let kind_ident = format_ident!("__mocha_kind_{method}");
                let desc_ident = format_ident!("__mocha_desc_{method}");
                let mut emit_args = Vec::with_capacity(checked_args.len() + 1);
                emit_args.push(receiver);
                emit_args.extend(checked_args);
                Ok(TirExpr::new(
                    expected.unwrap_or(JvmValType::Dynamic),
                    TirExprKind::DynamicEmitCall {
                        emit_path: quote!(#handle_path::#emit_ident),
                        kind_path: quote!(#handle_path::#kind_ident()),
                        descriptor_path: quote!(#handle_path::#desc_ident()),
                        args: emit_args,
                    },
                ))
            }
            HirExprKind::ArrayIndex { array, index } => {
                let elem_kind = self
                    .resolve_array_elem_kind(array)
                    .unwrap_or(ArrayElemKind::Dynamic);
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
                            | JvmValType::Dynamic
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
                    let r_hint = (self.peek_expr_type(right).is_some() || is_auto_int_hir(right))
                        .then_some(JvmValType::Int);
                    let r = self.check_expr(right, r_hint)?;
                    let effective = if l.ty == JvmValType::Dynamic || r.ty == JvmValType::Dynamic {
                        JvmValType::Dynamic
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
                let checked = self.check_expr(inner, None)?;
                let narrow_hint = if let syn::Type::Path(tp) = ty.as_ref() {
                    tp.path.get_ident().map(|id| id.to_string())
                } else {
                    None
                };
                let narrow = match narrow_hint.as_deref() {
                    Some("i8") => TirNarrow::I2b,
                    Some("i16") => TirNarrow::I2s,
                    Some("u16" | "char") => TirNarrow::I2c,
                    _ => TirNarrow::None,
                };
                let cast_op = if checked.ty == JvmValType::Dynamic {
                    match dst_ty {
                        JvmValType::Ref => TirCastOp::CheckCastExpr(ref_checkcast_expr(ty)),
                        JvmValType::Int
                        | JvmValType::Long
                        | JvmValType::Float
                        | JvmValType::Double => TirCastOp::DynamicPrimitive {
                            dst: dst_ty,
                            narrow,
                        },
                        _ => {
                            return Err(syn::Error::new_spanned(
                                ty,
                                "unsupported primitive cast in Mocha bytecode",
                            ));
                        }
                    }
                } else {
                    match (checked.ty, dst_ty) {
                        (JvmValType::Int, JvmValType::Int) => match narrow {
                            TirNarrow::I2b => TirCastOp::I2b,
                            TirNarrow::I2s => TirCastOp::I2s,
                            TirNarrow::I2c => TirCastOp::I2c,
                            TirNarrow::None => TirCastOp::Noop,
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
                            TirCastOp::CheckCastExpr(ref_checkcast_expr(ty))
                        }
                        _ => {
                            return Err(syn::Error::new_spanned(
                                ty,
                                "unsupported primitive cast in Mocha bytecode",
                            ));
                        }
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
                let else_hint =
                    if then_checked.ty != JvmValType::Dynamic && !is_auto_int_tir(&then_checked) {
                        Some(then_checked.ty)
                    } else {
                        expected
                    };
                let else_checked = self.check_expr(else_expr, else_hint)?;
                let ty = if then_checked.ty == JvmValType::Dynamic
                    || else_checked.ty == JvmValType::Dynamic
                {
                    JvmValType::Dynamic
                } else if is_auto_int_tir(&then_checked) || is_auto_int_tir(&else_checked) {
                    JvmValType::Int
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
            HirExprKind::Call { func, args } => self.check_call(func, args, expected),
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
}

fn is_auto_int_tir(expr: &TirExpr) -> bool {
    matches!(&expr.kind, TirExprKind::Const(TirConst::AutoInt(_)))
}

fn ref_checkcast_expr(ty: &syn::Type) -> proc_macro2::TokenStream {
    if let syn::Type::Path(tp) = ty
        && let Some(last) = tp.path.segments.last()
    {
        match last.ident.to_string().as_str() {
            "Array" | "Vec" => return quote!("[B"),
            "String" => return quote!("java/lang/String"),
            "JvmObject" => return quote!("java/lang/Object"),
            _ => {}
        }
    }
    quote!(<#ty>::CLASS_NAME)
}

fn return_checkcast_class(ty: &syn::Type) -> Option<proc_macro2::TokenStream> {
    let syn::Type::Path(type_path) = ty else {
        return None;
    };
    if type_path.qself.is_some() {
        return None;
    }
    let last = type_path.path.segments.last()?;
    match last.ident.to_string().as_str() {
        "JvmObject" | "Array" => None,
        "String" => Some(quote!("java/lang/String")),
        _ => Some(quote!(#type_path::CLASS_NAME)),
    }
}
