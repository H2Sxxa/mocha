use proc_macro2::TokenStream as TokenStream2;
use syn::{
    BinOp, Expr, ExprAssign, ExprBinary, ExprBlock, ExprCall, ExprCast, ExprField, ExprForLoop,
    ExprIf, ExprIndex, ExprLit, ExprLoop, ExprMacro, ExprParen, ExprPath, ExprRange, ExprReturn,
    ExprUnary, ExprWhile, Lit, Member, Pat, RangeLimits, Stmt, Token, Type, UnOp,
    parse::{Parse, ParseStream},
    spanned::Spanned,
};

use super::ir::{
    ArithOp, BuiltinCall, CmpOp, HirCallee, HirExpr, HirExprKind, HirLValue, HirStmt, IntSign,
    InvokeKind, LogicOp, UnaryOp,
};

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
                                "#[mocha_jvm] `let` binding must be a simple identifier",
                            ));
                        };
                        (ident.ident.to_string(), Some(pat_type.ty.clone()))
                    }
                    other => {
                        return Err(syn::Error::new_spanned(
                            other,
                            "#[mocha_jvm] `let` binding must be a simple identifier",
                        ));
                    }
                };
                let Some(init) = &local.init else {
                    return Err(syn::Error::new_spanned(
                        local,
                        "#[mocha_jvm] `let` binding requires an initializer",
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
                "unsupported statement in #[mocha_jvm]",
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
                        "labeled or value `break` is not supported in #[mocha_jvm]",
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
                        "labeled `continue` is not supported in #[mocha_jvm]",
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
        if mac.path.is_ident("println") {
            let arg = if mac.tokens.is_empty() {
                None
            } else {
                let expr: Expr = syn::parse2(mac.tokens.clone())?;
                Some(self.lower_expr(&expr)?)
            };
            return Ok(HirStmt::Println { arg });
        }
        if mac.path.is_ident("native") {
            return Ok(HirStmt::Expr {
                expr: HirExpr::new(mac.span(), HirExprKind::NativeBlock(mac.clone())),
                has_semi: true,
            });
        }
        Err(syn::Error::new_spanned(
            mac,
            "unsupported macro invocation in #[mocha_jvm] (supported: `println!`, `native!`, `jvm!`)",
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
                    Expr::Path(p) if p.path.get_ident().is_some_and(|id| id == "self" || id == "this")
                );
                let Member::Named(field_ident) = member else {
                    return Err(syn::Error::new_spanned(
                        expr,
                        "unsupported field assignment target in #[mocha_jvm]",
                    ));
                };
                if !is_self {
                    return Err(syn::Error::new_spanned(
                        expr,
                        "unsupported field access in #[mocha_class] (expected `self.<field>` or `this.<field>`)",
                    ));
                }
                Ok(HirLValue::InstanceField {
                    span: expr.span(),
                    field: field_ident.to_string(),
                })
            }
            Expr::Path(ExprPath { path, .. }) => {
                let Some(ident) = path.get_ident() else {
                    return Err(syn::Error::new_spanned(
                        path,
                        "#[mocha_jvm] assignment target must be a local variable or field",
                    ));
                };
                Ok(HirLValue::Var {
                    span: ident.span(),
                    name: ident.to_string(),
                })
            }
            other => Err(syn::Error::new_spanned(
                other,
                "#[mocha_jvm] assignment target must be a local variable, field, or array element",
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
                    "unsupported literal in #[mocha_jvm]",
                )),
            },
            Expr::Path(ExprPath { path, .. }) => {
                let Some(ident) = path.get_ident() else {
                    return Err(syn::Error::new_spanned(
                        path,
                        "unsupported path expression in #[mocha_jvm]",
                    ));
                };
                let kind = match ident.to_string().as_str() {
                    "this" | "self" => HirExprKind::This,
                    "null" => HirExprKind::Null,
                    name => HirExprKind::Var(name.to_string()),
                };
                Ok(HirExpr::new(span, kind))
            }
            Expr::Macro(ExprMacro { mac, .. }) if mac.path.is_ident("native") => {
                Ok(HirExpr::new(span, HirExprKind::NativeBlock(mac.clone())))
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
                    "unsupported unary operator in #[mocha_jvm]",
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
                        "unsupported binary operation in #[mocha_jvm]",
                    ));
                };
                Ok(HirExpr::new(span, kind))
            }
            Expr::Field(ExprField { base, member, .. }) => {
                let is_self = matches!(
                    base.as_ref(),
                    Expr::Path(p) if p.path.get_ident().is_some_and(|id| id == "self" || id == "this")
                );
                let Member::Named(field_ident) = member else {
                    return Err(syn::Error::new_spanned(
                        expr,
                        "unsupported field access in #[mocha_class] (expected `self.<field>` or `this.<field>`)",
                    ));
                };
                if !is_self {
                    return Err(syn::Error::new_spanned(
                        expr,
                        "unsupported field access in #[mocha_class] (expected `self.<field>` or `this.<field>`)",
                    ));
                }
                Ok(HirExpr::new(
                    span,
                    HirExprKind::InstanceField(field_ident.to_string()),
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
                "unsupported expression in #[mocha_jvm]",
            )),
        }
    }

    fn lower_call(&self, call: &ExprCall) -> syn::Result<HirExpr> {
        let span = call.span();
        let raw_args: Vec<&Expr> = call.args.iter().collect();

        if let Expr::Path(expr_path) = call.func.as_ref()
            && expr_path.path.segments.len() >= 2
        {
            let args = raw_args
                .iter()
                .map(|arg| self.lower_expr(arg))
                .collect::<syn::Result<Vec<_>>>()?;
            return Ok(HirExpr::new(
                span,
                HirExprKind::Call {
                    func: HirCallee::Qualified(expr_path.path.clone()),
                    args,
                },
            ));
        }

        let Some(name) = call_name(call) else {
            return Err(syn::Error::new_spanned(
                call,
                "unsupported call in #[mocha_jvm]",
            ));
        };

        let builtin = match name.as_str() {
            "get_static" => {
                let [owner, field, desc] = raw_args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "get_static(owner, name, descriptor) expects 3 arguments",
                    ));
                };
                Some(BuiltinCall::GetStatic {
                    owner: Box::new((*owner).clone()),
                    field: Box::new((*field).clone()),
                    desc: Box::new((*desc).clone()),
                })
            }
            "put_static" => {
                let [owner, field, desc, value] = raw_args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "put_static(owner, name, descriptor, value) expects 4 arguments",
                    ));
                };
                Some(BuiltinCall::PutStatic {
                    owner: Box::new((*owner).clone()),
                    field: Box::new((*field).clone()),
                    desc: Box::new((*desc).clone()),
                    value: Box::new(self.lower_expr(value)?),
                })
            }
            "get_field" => {
                let [obj, owner, field, desc] = raw_args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "get_field(obj, owner, name, descriptor) expects 4 arguments",
                    ));
                };
                Some(BuiltinCall::GetField {
                    obj: Box::new(self.lower_expr(obj)?),
                    owner: Box::new((*owner).clone()),
                    field: Box::new((*field).clone()),
                    desc: Box::new((*desc).clone()),
                })
            }
            "put_field" => {
                let [obj, owner, field, desc, value] = raw_args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "put_field(obj, owner, name, descriptor, value) expects 5 arguments",
                    ));
                };
                Some(BuiltinCall::PutField {
                    obj: Box::new(self.lower_expr(obj)?),
                    owner: Box::new((*owner).clone()),
                    field: Box::new((*field).clone()),
                    desc: Box::new((*desc).clone()),
                    value: Box::new(self.lower_expr(value)?),
                })
            }
            "invoke_static" => {
                if raw_args.len() < 3 {
                    return Err(syn::Error::new_spanned(
                        call,
                        "invoke_static(owner, name, descriptor, ...args) expects at least 3 arguments",
                    ));
                }
                let args = raw_args[3..]
                    .iter()
                    .map(|arg| self.lower_expr(arg))
                    .collect::<syn::Result<Vec<_>>>()?;
                Some(BuiltinCall::Invoke {
                    kind: InvokeKind::Static,
                    receiver: None,
                    owner: Box::new(raw_args[0].clone()),
                    method: Box::new(raw_args[1].clone()),
                    desc: Box::new(raw_args[2].clone()),
                    args,
                })
            }
            "invoke_virtual" | "invoke_interface" | "invoke_special" => {
                if raw_args.len() < 4 {
                    return Err(syn::Error::new_spanned(
                        call,
                        format!(
                            "{name}(receiver, owner, name, descriptor, ...args) expects at least 4 arguments"
                        ),
                    ));
                }
                let kind = match name.as_str() {
                    "invoke_virtual" => InvokeKind::Virtual,
                    "invoke_interface" => InvokeKind::Interface,
                    _ => InvokeKind::Special,
                };
                let args = raw_args[4..]
                    .iter()
                    .map(|arg| self.lower_expr(arg))
                    .collect::<syn::Result<Vec<_>>>()?;
                Some(BuiltinCall::Invoke {
                    kind,
                    receiver: Some(Box::new(self.lower_expr(raw_args[0])?)),
                    owner: Box::new(raw_args[1].clone()),
                    method: Box::new(raw_args[2].clone()),
                    desc: Box::new(raw_args[3].clone()),
                    args,
                })
            }
            "new_object" => {
                let [class] = raw_args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "new_object(class) expects 1 argument",
                    ));
                };
                Some(BuiltinCall::NewObject {
                    class: Box::new((*class).clone()),
                })
            }
            "construct" => {
                if raw_args.len() < 2 {
                    return Err(syn::Error::new_spanned(
                        call,
                        "construct(class, desc, args...) expects at least 2 arguments",
                    ));
                }
                let args = raw_args[2..]
                    .iter()
                    .map(|arg| self.lower_expr(arg))
                    .collect::<syn::Result<Vec<_>>>()?;
                Some(BuiltinCall::Construct {
                    class: Box::new(raw_args[0].clone()),
                    desc: Box::new(raw_args[1].clone()),
                    args,
                })
            }
            "check_cast" => {
                let [value, class] = raw_args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "check_cast(expr, class) expects 2 arguments",
                    ));
                };
                Some(BuiltinCall::CheckCast {
                    value: Box::new(self.lower_expr(value)?),
                    class: Box::new((*class).clone()),
                })
            }
            "instance_of" => {
                let [value, class] = raw_args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "instance_of(expr, class) expects 2 arguments",
                    ));
                };
                Some(BuiltinCall::InstanceOf {
                    value: Box::new(self.lower_expr(value)?),
                    class: Box::new((*class).clone()),
                })
            }
            _ => None,
        };

        if let Some(builtin) = builtin {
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
        Ok(HirExpr::new(
            span,
            HirExprKind::Call {
                func: HirCallee::Named(name),
                args,
            },
        ))
    }
}

// ============================================================================
// Built-in Pluggable Syntax Rules
// ============================================================================

/// Desugars `for i in start..end { body }` and `for i in start..=end { body }`
/// into a scoped `let` + `while` with a `post` increment step.
struct ForRangeRule;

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
            "`for` loop binding in #[mocha_jvm] must be a simple identifier",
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
            "`for` loop in #[mocha_jvm] currently supports bounded integer ranges (`start..end` or `start..=end`)",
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
struct LoopRule;

impl StmtRule for LoopRule {
    fn try_lower(&self, lowerer: &Lowerer<'_>, stmt: &Stmt) -> Option<syn::Result<HirStmt>> {
        let Stmt::Expr(Expr::Loop(ExprLoop { label, body, .. }), _) = stmt else {
            return None;
        };
        if label.is_some() {
            return Some(Err(syn::Error::new_spanned(
                label,
                "labeled `loop` is not supported in #[mocha_jvm]",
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
struct IfExprRule;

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
struct JvmRawMacroRule;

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
            Stmt::Macro(m) if m.mac.path.is_ident("jvm") => &m.mac,
            Stmt::Expr(Expr::Macro(m), _) if m.mac.path.is_ident("jvm") => &m.mac,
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
        if !mac.path.is_ident("jvm") {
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

// ============================================================================
// Helpers
// ============================================================================

fn call_name(call: &ExprCall) -> Option<String> {
    let Expr::Path(path) = call.func.as_ref() else {
        return None;
    };
    path.path.get_ident().map(ToString::to_string)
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
            "`if` expression branches in #[mocha_jvm] must contain a single value expression",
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
