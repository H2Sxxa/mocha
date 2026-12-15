use syn::{
    BinOp, Expr, ExprAssign, ExprBinary, ExprBlock, ExprCall, ExprCast, ExprField, ExprIf,
    ExprIndex, ExprLit, ExprMacro, ExprMethodCall, ExprParen, ExprPath, ExprReturn, ExprUnary,
    ExprWhile, Lit, Member, Pat, Stmt, UnOp, spanned::Spanned,
};

use super::ir::{
    ArithOp, BuiltinCall, CmpOp, HirCallee, HirCatch, HirExpr, HirExprKind, HirLValue, HirStmt,
    IntSign, LogicOp, UnaryOp,
};
use crate::jvm::try_catch::TryCatchInput;

mod rules;

use rules::{ForRangeRule, IfExprRule, JvmRawMacroRule, LoopRule};

/// Extensible syntax rule that lowers a `syn::Stmt` into Core HIR.
pub trait StmtRule {
    fn try_lower(&self, lowerer: &Lowerer<'_>, stmt: &Stmt) -> Option<syn::Result<HirStmt>>;
}

/// Extensible syntax rule that lowers a `syn::Expr` into Core HIR.
pub trait ExprRule {
    fn try_lower(&self, lowerer: &Lowerer<'_>, expr: &Expr) -> Option<syn::Result<HirExpr>>;
}

/// Ordered registry of pluggable syntax lowering rules for `#[mocha_class]`.
pub struct SyntaxRegistry {
    stmt_rules: Vec<Box<dyn StmtRule>>,
    expr_rules: Vec<Box<dyn ExprRule>>,
}

impl SyntaxRegistry {
    /// Creates a registry populated with all built-in `#[mocha_class]` syntax rules.
    pub fn standard() -> Self {
        Self {
            stmt_rules: vec![
                Box::new(ForRangeRule),
                Box::new(LoopRule),
                Box::new(JvmRawMacroRule),
            ],
            expr_rules: vec![Box::new(IfExprRule), Box::new(JvmRawMacroRule)],
        }
    }

    /// Creates an empty registry with only core HIR lowering enabled.
    pub fn empty() -> Self {
        Self {
            stmt_rules: Vec::new(),
            expr_rules: Vec::new(),
        }
    }

    /// Appends a statement lowering rule (checked before core statement lowering).
    pub fn push_stmt_rule(&mut self, rule: Box<dyn StmtRule>) -> &mut Self {
        self.stmt_rules.push(rule);
        self
    }

    /// Prepends a statement lowering rule with highest priority (can override built-in rules).
    pub fn prepend_stmt_rule(&mut self, rule: Box<dyn StmtRule>) -> &mut Self {
        self.stmt_rules.insert(0, rule);
        self
    }

    /// Appends multiple statement lowering rules.
    pub fn extend_stmt_rules(
        &mut self,
        rules: impl IntoIterator<Item = Box<dyn StmtRule>>,
    ) -> &mut Self {
        self.stmt_rules.extend(rules);
        self
    }

    /// Appends an expression lowering rule (checked before core expression lowering).
    pub fn push_expr_rule(&mut self, rule: Box<dyn ExprRule>) -> &mut Self {
        self.expr_rules.push(rule);
        self
    }

    /// Prepends an expression lowering rule with highest priority (can override built-in rules).
    pub fn prepend_expr_rule(&mut self, rule: Box<dyn ExprRule>) -> &mut Self {
        self.expr_rules.insert(0, rule);
        self
    }

    /// Appends multiple expression lowering rules.
    pub fn extend_expr_rules(
        &mut self,
        rules: impl IntoIterator<Item = Box<dyn ExprRule>>,
    ) -> &mut Self {
        self.expr_rules.extend(rules);
        self
    }
}

pub struct Lowerer<'a> {
    registry: &'a SyntaxRegistry,
}

impl<'a> Lowerer<'a> {
    pub fn new(registry: &'a SyntaxRegistry) -> Self {
        Self { registry }
    }

    pub fn lower_stmts(&self, stmts: &[Stmt]) -> syn::Result<Vec<HirStmt>> {
        stmts.iter().map(|stmt| self.lower_stmt(stmt)).collect()
    }

    pub fn lower_stmt(&self, stmt: &Stmt) -> syn::Result<HirStmt> {
        for rule in &self.registry.stmt_rules {
            if let Some(res) = rule.try_lower(self, stmt) {
                return res;
            }
        }
        match stmt {
            Stmt::Local(local) => {
                let (name, annotated_ty) = match &local.pat {
                    Pat::Ident(ident) => (ident.ident.to_string(), None),
                    Pat::Type(pat_type) => {
                        let Pat::Ident(ident) = pat_type.pat.as_ref() else {
                            return Err(syn::Error::new_spanned(
                                &pat_type.pat,
                                "Mocha bytecode `let` binding must be a simple identifier",
                            ));
                        };
                        (ident.ident.to_string(), Some(pat_type.ty.clone()))
                    }
                    other => {
                        return Err(syn::Error::new_spanned(
                            other,
                            "Mocha bytecode `let` binding must be a simple identifier",
                        ));
                    }
                };
                let Some(init) = &local.init else {
                    return Err(syn::Error::new_spanned(
                        local,
                        "Mocha bytecode `let` binding requires an initializer",
                    ));
                };
                Ok(HirStmt::Let {
                    span: local.span(),
                    name,
                    annotated_ty,
                    init: self.lower_expr(&init.expr)?,
                })
            }
            Stmt::Expr(expr, semi) => self.lower_expr_stmt(expr, semi.is_some()),
            Stmt::Macro(stmt_macro) => self.lower_macro_stmt(&stmt_macro.mac),
            other => Err(syn::Error::new_spanned(
                other,
                "unsupported statement in Mocha bytecode",
            )),
        }
    }

    fn lower_expr_stmt(&self, expr: &Expr, has_semi: bool) -> syn::Result<HirStmt> {
        match expr {
            Expr::If(expr_if) if has_semi || expr_if.else_branch.is_none() => {
                self.lower_if_stmt(expr_if)
            }
            Expr::If(expr_if) => {
                // Tail `if ... { a } else { b }` without semicolon: if branches are
                // statement blocks (e.g. contain `return`), treat as `HirStmt::If`;
                // otherwise lower as a value expression if it fits.
                if is_value_if_expr(expr_if) {
                    Ok(HirStmt::Expr {
                        expr: self.lower_if_value_expr(expr_if)?,
                        has_semi: false,
                    })
                } else {
                    self.lower_if_stmt(expr_if)
                }
            }
            Expr::While(ExprWhile { cond, body, .. }) => Ok(HirStmt::While {
                cond: self.lower_expr(cond)?,
                body: self.lower_stmts(&body.stmts)?,
                post: Vec::new(),
            }),
            Expr::Break(expr_break) => {
                if expr_break.label.is_some() || expr_break.expr.is_some() {
                    return Err(syn::Error::new_spanned(
                        expr_break,
                        "labeled or value `break` is not supported in Mocha bytecode",
                    ));
                }
                Ok(HirStmt::Break {
                    span: expr_break.span(),
                })
            }
            Expr::Continue(expr_cont) => {
                if expr_cont.label.is_some() {
                    return Err(syn::Error::new_spanned(
                        expr_cont,
                        "labeled `continue` is not supported in Mocha bytecode",
                    ));
                }
                Ok(HirStmt::Continue {
                    span: expr_cont.span(),
                })
            }
            Expr::Return(ExprReturn { expr: val, .. }) => Ok(HirStmt::Return {
                value: val.as_deref().map(|e| self.lower_expr(e)).transpose()?,
            }),
            Expr::Block(ExprBlock { block, .. }) => Ok(HirStmt::Block(self.lower_stmts(&block.stmts)?)),
            Expr::Macro(ExprMacro { mac, .. }) => self.lower_macro_stmt(mac),
            Expr::Assign(ExprAssign { left, right, .. }) => Ok(HirStmt::Assign {
                span: expr.span(),
                target: self.lower_lvalue(left)?,
                value: self.lower_expr(right)?,
            }),
            Expr::Binary(bin) if map_compound_assign_op(&bin.op).is_some() => {
                let op = map_compound_assign_op(&bin.op).expect("checked is_some");
                Ok(HirStmt::CompoundAssign {
                    span: bin.span(),
                    target: self.lower_lvalue(&bin.left)?,
                    op,
                    value: self.lower_expr(&bin.right)?,
                })
            }
            other => Ok(HirStmt::Expr {
                expr: self.lower_expr(other)?,
                has_semi,
            }),
        }
    }

    fn lower_if_stmt(&self, expr_if: &ExprIf) -> syn::Result<HirStmt> {
        let cond = self.lower_expr(&expr_if.cond)?;
        let then_body = self.lower_stmts(&expr_if.then_branch.stmts)?;
        let else_body = match &expr_if.else_branch {
            Some((_, else_expr)) => Some(match else_expr.as_ref() {
                Expr::Block(ExprBlock { block, .. }) => self.lower_stmts(&block.stmts)?,
                other => vec![self.lower_expr_stmt(other, true)?],
            }),
            None => None,
        };
        Ok(HirStmt::If {
            cond,
            then_body,
            else_body,
        })
    }

    fn lower_if_value_expr(&self, expr_if: &ExprIf) -> syn::Result<HirExpr> {
        let Some((_, else_branch)) = &expr_if.else_branch else {
            return Err(syn::Error::new_spanned(
                expr_if,
                "`if` expression in value position requires an `else` branch",
            ));
        };
        let then_expr = extract_single_block_expr(&expr_if.then_branch.stmts, expr_if.span())?;
        let else_expr = match else_branch.as_ref() {
            Expr::Block(ExprBlock { block, .. }) => {
                extract_single_block_expr(&block.stmts, else_branch.span())?
            }
            Expr::If(nested_if) => return Ok(HirExpr::new(
                expr_if.span(),
                HirExprKind::IfExpr {
                    cond: Box::new(self.lower_expr(&expr_if.cond)?),
                    then_expr: Box::new(self.lower_expr(then_expr)?),
                    else_expr: Box::new(self.lower_if_value_expr(nested_if)?),
                },
            )),
            other => other,
        };
        Ok(HirExpr::new(
            expr_if.span(),
            HirExprKind::IfExpr {
                cond: Box::new(self.lower_expr(&expr_if.cond)?),
                then_expr: Box::new(self.lower_expr(then_expr)?),
                else_expr: Box::new(self.lower_expr(else_expr)?),
            },
        ))
    }

    fn lower_macro_stmt(&self, mac: &syn::Macro) -> syn::Result<HirStmt> {
        if is_mocha_dsl_macro(&mac.path, "java_println") {
            let arg = if mac.tokens.is_empty() {
                None
            } else {
                let expr: Expr = syn::parse2(mac.tokens.clone())?;
                Some(self.lower_expr(&expr)?)
            };
            return Ok(HirStmt::Println { arg });
        }
        if is_mocha_dsl_macro(&mac.path, "native") {
            return Ok(HirStmt::Expr {
                expr: HirExpr::new(mac.span(), HirExprKind::NativeBlock(mac.clone())),
                has_semi: true,
            });
        }
        if is_mocha_dsl_macro(&mac.path, "try_catch") {
            let input: TryCatchInput = syn::parse2(mac.tokens.clone())?;
            let body = self.lower_stmts(&input.body.stmts)?;
            let catches = input
                .catches
                .into_iter()
                .map(|clause| {
                    Ok(HirCatch {
                        span: clause.ty.span(),
                        name: clause.name.to_string(),
                        ty: Box::new(clause.ty),
                        body: self.lower_stmts(&clause.body.stmts)?,
                    })
                })
                .collect::<syn::Result<Vec<_>>>()?;
            let finally = input
                .finally
                .as_ref()
                .map(|block| self.lower_stmts(&block.stmts))
                .transpose()?;
            return Ok(HirStmt::Try {
                span: mac.span(),
                body,
                catches,
                finally,
            });
        }
        Err(syn::Error::new_spanned(
            mac,
            "unsupported macro invocation in Mocha bytecode (use `mocha_jvm::java_println!`, `mocha_jvm::native!`, `mocha_jvm::jvm!`, or `mocha_jvm::try_catch!`)",
        ))
    }

    fn lower_lvalue(&self, expr: &Expr) -> syn::Result<HirLValue> {
        match expr {
            Expr::Index(ExprIndex { expr: arr, index, .. }) => Ok(HirLValue::ArrayIndex {
                span: expr.span(),
                array: self.lower_expr(arr)?,
                index: self.lower_expr(index)?,
            }),
            Expr::Field(ExprField { base, member, .. }) => {
                let is_self = matches!(
                    base.as_ref(),
                    Expr::Path(p) if p.path.get_ident().is_some_and(|id| id == "self")
                );
                let Member::Named(field_ident) = member else {
                    return Err(syn::Error::new_spanned(
                        expr,
                        "unsupported field assignment target in Mocha bytecode",
                    ));
                };
                if is_self {
                    Ok(HirLValue::InstanceField {
                        span: expr.span(),
                        field: field_ident.to_string(),
                    })
                } else {
                    Ok(HirLValue::ObjectField {
                        span: expr.span(),
                        object: Box::new(self.lower_expr(base)?),
                        field: field_ident.to_string(),
                    })
                }
            }
            Expr::Path(ExprPath { path, .. }) => {
                let Some(ident) = path.get_ident() else {
                    return Err(syn::Error::new_spanned(
                        path,
                        "Mocha bytecode assignment target must be a local variable or field",
                    ));
                };
                Ok(HirLValue::Var {
                    span: ident.span(),
                    name: ident.to_string(),
                })
            }
            other => Err(syn::Error::new_spanned(
                other,
                "Mocha bytecode assignment target must be a local variable, field, or array element",
            )),
        }
    }

    pub fn lower_expr(&self, expr: &Expr) -> syn::Result<HirExpr> {
        for rule in &self.registry.expr_rules {
            if let Some(res) = rule.try_lower(self, expr) {
                return res;
            }
        }
        let span = expr.span();
        match expr {
            Expr::Paren(ExprParen { expr, .. }) => self.lower_expr(expr),
            Expr::Lit(ExprLit { lit, .. }) => match lit {
                Lit::Int(int) => Ok(HirExpr::new(
                    span,
                    HirExprKind::IntLit {
                        lit: int.clone(),
                        sign: IntSign::Positive,
                    },
                )),
                Lit::Float(float) => Ok(HirExpr::new(span, HirExprKind::FloatLit(float.clone()))),
                Lit::Bool(boolean) => Ok(HirExpr::new(span, HirExprKind::BoolLit(boolean.value))),
                Lit::Str(string) => Ok(HirExpr::new(span, HirExprKind::StrLit(string.value()))),
                other => Err(syn::Error::new_spanned(
                    other,
                    "unsupported literal in Mocha bytecode",
                )),
            },
            Expr::Path(ExprPath { path, .. }) => {
                let kind = match path.get_ident() {
                    Some(ident) if ident == "self" => HirExprKind::This,
                    Some(ident) => HirExprKind::Var(ident.to_string()),
                    None => HirExprKind::Path(path.clone()),
                };
                Ok(HirExpr::new(span, kind))
            }
            Expr::Macro(ExprMacro { mac, .. }) if is_mocha_dsl_macro(&mac.path, "native") => {
                Ok(HirExpr::new(span, HirExprKind::NativeBlock(mac.clone())))
            }
            Expr::Macro(ExprMacro { mac, .. }) if is_mocha_dsl_macro(&mac.path, "try_catch") => {
                Err(syn::Error::new_spanned(
                    mac,
                    "`mocha_jvm::try_catch!` is only supported as a statement",
                ))
            }
            Expr::Unary(ExprUnary { op, expr: inner, .. }) => match op {
                UnOp::Neg(_) => {
                    if let Expr::Lit(ExprLit {
                        lit: Lit::Int(int), ..
                    }) = inner.as_ref()
                    {
                        return Ok(HirExpr::new(
                            span,
                            HirExprKind::IntLit {
                                lit: int.clone(),
                                sign: IntSign::Negative,
                            },
                        ));
                    }
                    Ok(HirExpr::new(
                        span,
                        HirExprKind::Unary {
                            op: UnaryOp::Neg,
                            expr: Box::new(self.lower_expr(inner)?),
                        },
                    ))
                }
                UnOp::Not(_) => Ok(HirExpr::new(
                    span,
                    HirExprKind::Unary {
                        op: UnaryOp::Not,
                        expr: Box::new(self.lower_expr(inner)?),
                    },
                )),
                _ => Err(syn::Error::new_spanned(
                    expr,
                    "unsupported unary operator in Mocha bytecode",
                )),
            },
            Expr::Cast(ExprCast { expr: inner, ty, .. }) => Ok(HirExpr::new(
                span,
                HirExprKind::Cast {
                    expr: Box::new(self.lower_expr(inner)?),
                    ty: ty.clone(),
                },
            )),
            Expr::Binary(ExprBinary { left, op, right, .. }) => {
                let left = Box::new(self.lower_expr(left)?);
                let right = Box::new(self.lower_expr(right)?);
                let kind = if let Some(logic_op) = map_logic_op(op) {
                    HirExprKind::Logic {
                        op: logic_op,
                        left,
                        right,
                    }
                } else if let Some(cmp_op) = map_cmp_op(op) {
                    HirExprKind::Cmp {
                        op: cmp_op,
                        left,
                        right,
                    }
                } else if let Some(arith_op) = map_arith_op(op) {
                    HirExprKind::Binary {
                        op: arith_op,
                        left,
                        right,
                    }
                } else {
                    return Err(syn::Error::new_spanned(
                        expr,
                        "unsupported binary operation in Mocha bytecode",
                    ));
                };
                Ok(HirExpr::new(span, kind))
            }
            Expr::Field(ExprField { base, member, .. }) => {
                let is_self = matches!(
                    base.as_ref(),
                    Expr::Path(p) if p.path.get_ident().is_some_and(|id| id == "self")
                );
                let Member::Named(field_ident) = member else {
                    return Err(syn::Error::new_spanned(
                        expr,
                        "unsupported field access in Mocha bytecode",
                    ));
                };
                if is_self {
                    Ok(HirExpr::new(
                        span,
                        HirExprKind::InstanceField(field_ident.to_string()),
                    ))
                } else {
                    Ok(HirExpr::new(
                        span,
                        HirExprKind::ObjectField {
                            object: Box::new(self.lower_expr(base)?),
                            field: field_ident.to_string(),
                        },
                    ))
                }
            }
            Expr::MethodCall(ExprMethodCall {
                receiver,
                method,
                turbofish,
                args,
                ..
            }) => {
                if let Some(generics) = turbofish {
                    let method_name = method.to_string();
                    if matches!(method_name.as_str(), "cast" | "is_instance") && args.is_empty() {
                        let mut type_args = generics.args.iter().filter_map(|arg| {
                            if let syn::GenericArgument::Type(ty) = arg {
                                Some(ty.clone())
                            } else {
                                None
                            }
                        });
                        let ty = type_args.next().ok_or_else(|| {
                            syn::Error::new_spanned(
                                generics,
                                format!("`{method_name}` requires a type argument"),
                            )
                        })?;
                        if type_args.next().is_some() {
                            return Err(syn::Error::new_spanned(
                                generics,
                                format!("`{method_name}` accepts exactly one type argument"),
                            ));
                        }
                        if method_name == "cast" {
                            return Ok(HirExpr::new(
                                span,
                                HirExprKind::Cast {
                                    expr: Box::new(self.lower_expr(receiver)?),
                                    ty: Box::new(ty),
                                },
                            ));
                        }
                        let class_expr: Expr = syn::parse_quote!(<#ty>::CLASS_NAME);
                        return Ok(HirExpr::new(
                            span,
                            HirExprKind::Call {
                                func: HirCallee::Builtin(BuiltinCall::InstanceOf {
                                    value: Box::new(self.lower_expr(receiver)?),
                                    class: Box::new(class_expr),
                                }),
                                args: Vec::new(),
                            },
                        ));
                    }
                    return Err(syn::Error::new_spanned(
                        turbofish,
                        "generic method calls are not supported in Mocha bytecode",
                    ));
                }
                let args = args
                    .iter()
                    .map(|arg| self.lower_expr(arg))
                    .collect::<syn::Result<Vec<_>>>()?;
                Ok(HirExpr::new(
                    span,
                    HirExprKind::MethodCall {
                        receiver: Box::new(self.lower_expr(receiver)?),
                        method: method.to_string(),
                        args,
                    },
                ))
            }
            Expr::Index(ExprIndex { expr: arr, index, .. }) => Ok(HirExpr::new(
                span,
                HirExprKind::ArrayIndex {
                    array: Box::new(self.lower_expr(arr)?),
                    index: Box::new(self.lower_expr(index)?),
                },
            )),
            Expr::Call(call) => self.lower_call(call),
            other => Err(syn::Error::new_spanned(
                other,
                "unsupported expression in Mocha bytecode",
            )),
        }
    }

    fn lower_call(&self, call: &ExprCall) -> syn::Result<HirExpr> {
        let span = call.span();
        let raw_args: Vec<&Expr> = call.args.iter().collect();

        let Expr::Path(expr_path) = call.func.as_ref() else {
            return Err(syn::Error::new_spanned(
                call,
                "unsupported call in Mocha bytecode",
            ));
        };

        if expr_path.path.segments.len() >= 2
            && is_mocha_qualified_path(&expr_path.path)
            && let Some(last) = expr_path.path.segments.last()
            && is_qualified_builtin(&last.ident.to_string())
        {
            let name = last.ident.to_string();
            let builtin = match name.as_str() {
                "get_static" => {
                let [owner, field, desc] = raw_args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "mocha_jvm::get_static(owner, name, descriptor) expects 3 arguments",
                    ));
                };
                BuiltinCall::GetStatic {
                    owner: Box::new((*owner).clone()),
                    field: Box::new((*field).clone()),
                    desc: Box::new((*desc).clone()),
                }
                }
                "put_static" => {
                let [owner, field, desc, value] = raw_args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "mocha_jvm::put_static(owner, name, descriptor, value) expects 4 arguments",
                    ));
                };
                BuiltinCall::PutStatic {
                    owner: Box::new((*owner).clone()),
                    field: Box::new((*field).clone()),
                    desc: Box::new((*desc).clone()),
                    value: Box::new(self.lower_expr(value)?),
                }
                }
                "get_field" => {
                let [obj, owner, field, desc] = raw_args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "mocha_jvm::get_field(obj, owner, name, descriptor) expects 4 arguments",
                    ));
                };
                BuiltinCall::GetField {
                    obj: Box::new(self.lower_expr(obj)?),
                    owner: Box::new((*owner).clone()),
                    field: Box::new((*field).clone()),
                    desc: Box::new((*desc).clone()),
                }
                }
                "put_field" => {
                let [obj, owner, field, desc, value] = raw_args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "mocha_jvm::put_field(obj, owner, name, descriptor, value) expects 5 arguments",
                    ));
                };
                BuiltinCall::PutField {
                    obj: Box::new(self.lower_expr(obj)?),
                    owner: Box::new((*owner).clone()),
                    field: Box::new((*field).clone()),
                    desc: Box::new((*desc).clone()),
                    value: Box::new(self.lower_expr(value)?),
                }
                }
                "new_object" => {
                let [class] = raw_args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "mocha_jvm::new_object(class) expects 1 argument",
                    ));
                };
                BuiltinCall::NewObject {
                    class: Box::new((*class).clone()),
                }
                }
                "construct" => {
                if raw_args.len() < 2 {
                    return Err(syn::Error::new_spanned(
                        call,
                        "mocha_jvm::construct(class, desc, args...) expects at least 2 arguments",
                    ));
                }
                let args = raw_args[2..]
                    .iter()
                    .map(|arg| self.lower_expr(arg))
                    .collect::<syn::Result<Vec<_>>>()?;
                BuiltinCall::Construct {
                    class: Box::new(raw_args[0].clone()),
                    desc: Box::new(raw_args[1].clone()),
                    args,
                }
                }
                _ => unreachable!("checked by is_qualified_builtin"),
            };
            return Ok(HirExpr::new(
                span,
                HirExprKind::Call {
                    func: HirCallee::Builtin(builtin),
                    args: Vec::new(),
                },
            ));
        }

        let args = raw_args
            .iter()
            .map(|arg| self.lower_expr(arg))
            .collect::<syn::Result<Vec<_>>>()?;
        let func = if expr_path.path.segments.len() == 1 {
            HirCallee::Named(
                expr_path
                    .path
                    .get_ident()
                    .expect("single-segment path has an ident")
                    .to_string(),
            )
        } else {
            HirCallee::Qualified(expr_path.path.clone())
        };
        Ok(HirExpr::new(span, HirExprKind::Call { func, args }))
    }
}

// ============================================================================
// Helpers
// ============================================================================

fn is_mocha_dsl_macro(path: &syn::Path, name: &str) -> bool {
    path.segments.len() >= 2
        && path
            .segments
            .first()
            .is_some_and(|segment| {
                matches!(
                    segment.ident.to_string().as_str(),
                    "mocha_jvm" | "mocha_plugin_sdk"
                )
            })
        && path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == name)
}

fn is_mocha_qualified_path(path: &syn::Path) -> bool {
    path.segments.first().is_some_and(|segment| {
        matches!(
            segment.ident.to_string().as_str(),
            "mocha_jvm" | "mocha_plugin_sdk"
        )
    })
}

fn is_qualified_builtin(name: &str) -> bool {
    matches!(
        name,
        "get_static" | "put_static" | "get_field" | "put_field" | "new_object" | "construct"
    )
}

fn is_value_if_expr(expr_if: &ExprIf) -> bool {
    let Some((_, else_branch)) = &expr_if.else_branch else {
        return false;
    };
    let then_is_expr = matches!(
        expr_if.then_branch.stmts.as_slice(),
        [Stmt::Expr(expr, None)] if !is_control_stmt_expr(expr)
    );
    let else_is_expr = match else_branch.as_ref() {
        Expr::Block(ExprBlock { block, .. }) => matches!(
            block.stmts.as_slice(),
            [Stmt::Expr(expr, None)] if !is_control_stmt_expr(expr)
        ),
        Expr::If(nested) => is_value_if_expr(nested),
        other => !is_control_stmt_expr(other),
    };
    then_is_expr && else_is_expr
}

fn is_control_stmt_expr(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Return(_)
            | Expr::Break(_)
            | Expr::Continue(_)
            | Expr::While(_)
            | Expr::ForLoop(_)
            | Expr::Loop(_)
            | Expr::Assign(_)
    )
}

fn extract_single_block_expr(stmts: &[Stmt], span: proc_macro2::Span) -> syn::Result<&Expr> {
    match stmts {
        [Stmt::Expr(expr, None)] => Ok(expr),
        _ => Err(syn::Error::new(
            span,
            "`if` expression branches in Mocha bytecode must contain a single value expression",
        )),
    }
}

fn map_logic_op(op: &BinOp) -> Option<LogicOp> {
    match op {
        BinOp::And(_) => Some(LogicOp::And),
        BinOp::Or(_) => Some(LogicOp::Or),
        _ => None,
    }
}

fn map_cmp_op(op: &BinOp) -> Option<CmpOp> {
    match op {
        BinOp::Eq(_) => Some(CmpOp::Eq),
        BinOp::Ne(_) => Some(CmpOp::Ne),
        BinOp::Lt(_) => Some(CmpOp::Lt),
        BinOp::Le(_) => Some(CmpOp::Le),
        BinOp::Gt(_) => Some(CmpOp::Gt),
        BinOp::Ge(_) => Some(CmpOp::Ge),
        _ => None,
    }
}

fn map_arith_op(op: &BinOp) -> Option<ArithOp> {
    match op {
        BinOp::Add(_) => Some(ArithOp::Add),
        BinOp::Sub(_) => Some(ArithOp::Sub),
        BinOp::Mul(_) => Some(ArithOp::Mul),
        BinOp::Div(_) => Some(ArithOp::Div),
        BinOp::Rem(_) => Some(ArithOp::Rem),
        BinOp::BitAnd(_) => Some(ArithOp::BitAnd),
        BinOp::BitOr(_) => Some(ArithOp::BitOr),
        BinOp::BitXor(_) => Some(ArithOp::BitXor),
        BinOp::Shl(_) => Some(ArithOp::Shl),
        BinOp::Shr(_) => Some(ArithOp::Shr),
        _ => None,
    }
}

fn map_compound_assign_op(op: &BinOp) -> Option<ArithOp> {
    match op {
        BinOp::AddAssign(_) => Some(ArithOp::Add),
        BinOp::SubAssign(_) => Some(ArithOp::Sub),
        BinOp::MulAssign(_) => Some(ArithOp::Mul),
        BinOp::DivAssign(_) => Some(ArithOp::Div),
        BinOp::RemAssign(_) => Some(ArithOp::Rem),
        _ => None,
    }
}
