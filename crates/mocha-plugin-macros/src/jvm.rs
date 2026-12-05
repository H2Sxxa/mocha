use std::collections::HashMap;

use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{
    BinOp, Expr, ExprAssign, ExprBinary, ExprBlock, ExprCall, ExprIf, ExprLit, ExprMacro,
    ExprParen, ExprPath, ExprReturn, ExprUnary, ExprWhile, FnArg, Item, ItemFn, ItemMod, Lit,
    LitStr, Pat, ReturnType, Stmt, Type, UnOp,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum JvmValType {
    Int,
    Long,
    Float,
    Double,
    Ref,
    StringRef,
    Void,
    Dynamic,
}

impl JvmValType {
    fn slots(self) -> u16 {
        match self {
            Self::Long | Self::Double => 2,
            Self::Void => 0,
            Self::Int | Self::Float | Self::Ref | Self::StringRef | Self::Dynamic => 1,
        }
    }

    pub(crate) fn jvm_descriptor(self) -> &'static str {
        match self {
            Self::Int => "I",
            Self::Long => "J",
            Self::Float => "F",
            Self::Double => "D",
            Self::StringRef => "Ljava/lang/String;",
            Self::Ref | Self::Dynamic => "Ljava/lang/Object;",
            Self::Void => "V",
        }
    }

    pub(crate) fn java_value_kind_tokens(self) -> TokenStream2 {
        match self {
            Self::Void => quote!(::mocha_plugin_sdk::__private::JavaValueKind::Void),
            Self::Int => quote!(::mocha_plugin_sdk::__private::JavaValueKind::Int),
            Self::Long => quote!(::mocha_plugin_sdk::__private::JavaValueKind::Long),
            Self::Float => quote!(::mocha_plugin_sdk::__private::JavaValueKind::Float),
            Self::Double => quote!(::mocha_plugin_sdk::__private::JavaValueKind::Double),
            Self::StringRef => quote!(::mocha_plugin_sdk::__private::JavaValueKind::String),
            Self::Ref | Self::Dynamic => {
                quote!(::mocha_plugin_sdk::__private::JavaValueKind::Object)
            }
        }
    }

    fn local_kind_tokens(self) -> Option<TokenStream2> {
        match self {
            Self::Int => Some(quote!(::mocha_bytecode::LocalKind::Int)),
            Self::Long => Some(quote!(::mocha_bytecode::LocalKind::Long)),
            Self::Float => Some(quote!(::mocha_bytecode::LocalKind::Float)),
            Self::Double => Some(quote!(::mocha_bytecode::LocalKind::Double)),
            Self::Ref | Self::StringRef => Some(quote!(::mocha_bytecode::LocalKind::Reference)),
            Self::Void | Self::Dynamic => None,
        }
    }

    fn println_descriptor(self) -> &'static str {
        match self {
            Self::Int => "(I)V",
            Self::Long => "(J)V",
            Self::Float => "(F)V",
            Self::Double => "(D)V",
            Self::StringRef => "(Ljava/lang/String;)V",
            Self::Ref | Self::Dynamic => "(Ljava/lang/Object;)V",
            Self::Void => "()V",
        }
    }
}

#[derive(Clone)]
enum Binding {
    JvmArg { index: usize, ty: JvmValType },
    JvmLocal { slot: u16, ty: JvmValType },
    RustConst { ident: syn::Ident, ty: JvmValType },
}

#[derive(Clone)]
struct SiblingMethod {
    owner: String,
    descriptor: String,
    return_type: JvmValType,
}

struct Translator<'a> {
    bindings: HashMap<String, Binding>,
    siblings: &'a HashMap<String, SiblingMethod>,
    next_local: u16,
    expected_return: JvmValType,
    ops: Vec<TokenStream2>,
}

impl<'a> Translator<'a> {
    fn new(
        bindings: HashMap<String, Binding>,
        siblings: &'a HashMap<String, SiblingMethod>,
        next_local: u16,
        expected_return: JvmValType,
    ) -> Self {
        Self {
            bindings,
            siblings,
            next_local,
            expected_return,
            ops: Vec::new(),
        }
    }

    fn emit_stmts(&mut self, stmts: &[Stmt]) -> syn::Result<()> {
        for stmt in stmts {
            self.emit_stmt(stmt)?;
        }
        Ok(())
    }

    fn emit_stmt(&mut self, stmt: &Stmt) -> syn::Result<()> {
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
                        (ident.ident.to_string(), Some(parse_val_type(&pat_type.ty)?))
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
                let inferred = self.emit_expr(&init.expr)?;
                let ty = annotated_ty.unwrap_or(inferred);
                let Some(kind_tokens) = ty.local_kind_tokens() else {
                    if ty == JvmValType::Dynamic {
                        return Err(syn::Error::new_spanned(
                            local,
                            "please add a type annotation (e.g. `let x: i32 = ...;`) when binding an external #[mocha_java] call",
                        ));
                    }
                    return Err(syn::Error::new_spanned(
                        &init.expr,
                        "cannot bind a `void` expression to a local variable",
                    ));
                };
                let slot = self.next_local;
                self.next_local = self.next_local.checked_add(ty.slots()).ok_or_else(|| {
                    syn::Error::new_spanned(local, "local variable slot overflow")
                })?;
                self.bindings.insert(name, Binding::JvmLocal { slot, ty });
                self.ops
                    .push(quote! { __code.store_local(#kind_tokens, #slot); });
                Ok(())
            }
            Stmt::Expr(expr, semi) => self.emit_expr_stmt(expr, semi.is_some()),
            Stmt::Macro(stmt_macro) => self.emit_macro_call(&stmt_macro.mac),
            other => Err(syn::Error::new_spanned(
                other,
                "unsupported statement in #[mocha_jvm]",
            )),
        }
    }

    fn emit_expr_stmt(&mut self, expr: &Expr, has_semi: bool) -> syn::Result<()> {
        match expr {
            Expr::If(expr_if) => self.emit_if(expr_if),
            Expr::While(expr_while) => self.emit_while(expr_while),
            Expr::Return(expr_return) => self.emit_return(expr_return),
            Expr::Block(ExprBlock { block, .. }) => self.emit_stmts(&block.stmts),
            Expr::Macro(ExprMacro { mac, .. }) => self.emit_macro_call(mac),
            Expr::Assign(assign) => self.emit_assign(assign),
            Expr::Binary(bin) if is_compound_assign(&bin.op) => self.emit_compound_assign(bin),
            other => {
                let ty = self.emit_expr(other)?;
                if !has_semi && self.expected_return != JvmValType::Void {
                    self.emit_return_for_type(self.expected_return);
                } else if has_semi && ty == JvmValType::Dynamic {
                    self.ops.push(quote! {
                        ::mocha_plugin_sdk::__private::emit_pop_for_kind(&mut __code, __last_java_kind);
                    });
                } else if has_semi && ty != JvmValType::Void {
                    self.ops.push(quote! { __code.pop(); });
                }
                Ok(())
            }
        }
    }

    fn emit_assign(&mut self, assign: &ExprAssign) -> syn::Result<()> {
        let (slot, ty) = self.resolve_mutable_local(&assign.left)?;
        self.emit_expr(&assign.right)?;
        let kind_tokens = ty.local_kind_tokens().expect("stored local is non-void");
        self.ops
            .push(quote! { __code.store_local(#kind_tokens, #slot); });
        Ok(())
    }

    fn emit_compound_assign(&mut self, bin: &ExprBinary) -> syn::Result<()> {
        let (slot, ty) = self.resolve_mutable_local(&bin.left)?;
        let kind_tokens = ty.local_kind_tokens().expect("stored local is non-void");
        self.ops
            .push(quote! { __code.load_local(#kind_tokens, #slot); });
        self.emit_expr(&bin.right)?;
        let insn = match (ty, &bin.op) {
            (JvmValType::Int, BinOp::AddAssign(_)) => quote! { __code.iadd(); },
            (JvmValType::Int, BinOp::SubAssign(_)) => quote! { __code.isub(); },
            (JvmValType::Int, BinOp::MulAssign(_)) => quote! { __code.imul(); },
            (JvmValType::Int, BinOp::DivAssign(_)) => quote! { __code.idiv(); },
            (JvmValType::Int, BinOp::RemAssign(_)) => quote! { __code.irem(); },
            (JvmValType::Long, BinOp::AddAssign(_)) => quote! { __code.ladd(); },
            (JvmValType::Long, BinOp::SubAssign(_)) => quote! { __code.lsub(); },
            (JvmValType::Long, BinOp::MulAssign(_)) => quote! { __code.lmul(); },
            (JvmValType::Long, BinOp::DivAssign(_)) => quote! { __code.ldiv(); },
            (JvmValType::Float, BinOp::AddAssign(_)) => quote! { __code.fadd(); },
            (JvmValType::Float, BinOp::SubAssign(_)) => quote! { __code.fsub(); },
            (JvmValType::Float, BinOp::MulAssign(_)) => quote! { __code.fmul(); },
            (JvmValType::Float, BinOp::DivAssign(_)) => quote! { __code.fdiv(); },
            (JvmValType::Double, BinOp::AddAssign(_)) => quote! { __code.dadd(); },
            (JvmValType::Double, BinOp::SubAssign(_)) => quote! { __code.dsub(); },
            (JvmValType::Double, BinOp::MulAssign(_)) => quote! { __code.dmul(); },
            (JvmValType::Double, BinOp::DivAssign(_)) => quote! { __code.ddiv(); },
            _ => {
                return Err(syn::Error::new_spanned(
                    bin,
                    "unsupported compound assignment in #[mocha_jvm]",
                ));
            }
        };
        self.ops.push(insn);
        self.ops
            .push(quote! { __code.store_local(#kind_tokens, #slot); });
        Ok(())
    }

    fn resolve_mutable_local(&self, left: &Expr) -> syn::Result<(u16, JvmValType)> {
        let Expr::Path(path) = left else {
            return Err(syn::Error::new_spanned(
                left,
                "#[mocha_jvm] assignment target must be a local variable",
            ));
        };
        let Some(ident) = path.path.get_ident() else {
            return Err(syn::Error::new_spanned(
                path,
                "#[mocha_jvm] assignment target must be a local variable",
            ));
        };
        let name = ident.to_string();
        match self.bindings.get(&name) {
            Some(Binding::JvmLocal { slot, ty }) => Ok((*slot, *ty)),
            Some(_) => Err(syn::Error::new_spanned(
                ident,
                format!("`{name}` is a parameter or constant; bind a `let mut` local to mutate it"),
            )),
            None => Err(syn::Error::new_spanned(
                ident,
                format!("unknown local variable `{name}` in #[mocha_jvm]"),
            )),
        }
    }

    fn emit_macro_call(&mut self, mac: &syn::Macro) -> syn::Result<()> {
        if mac.path.is_ident("println") {
            self.ops.push(quote! {
                __code.get_static("java/lang/System", "out", "Ljava/io/PrintStream;");
            });
            if mac.tokens.is_empty() {
                self.ops.push(quote! {
                    __code.invoke_virtual("java/io/PrintStream", "println", "()V");
                });
                return Ok(());
            }
            let arg: Expr = syn::parse2(mac.tokens.clone())?;
            let ty = self.emit_expr(&arg)?;
            if ty == JvmValType::Dynamic {
                self.ops.push(quote! {
                    ::mocha_plugin_sdk::__private::emit_println_for_kind(&mut __code, __last_java_kind);
                });
            } else {
                let desc = ty.println_descriptor();
                self.ops.push(quote! {
                    __code.invoke_virtual("java/io/PrintStream", "println", #desc);
                });
            }
            return Ok(());
        }
        Err(syn::Error::new_spanned(
            mac,
            "unsupported macro invocation in #[mocha_jvm] (supported: `println!`)",
        ))
    }

    fn emit_if(&mut self, expr_if: &ExprIf) -> syn::Result<()> {
        let mut then_tr = Translator::new(
            self.bindings.clone(),
            self.siblings,
            self.next_local,
            self.expected_return,
        );
        then_tr.emit_stmts(&expr_if.then_branch.stmts)?;
        let then_ops = then_tr.ops;

        if let Some((_, else_branch)) = &expr_if.else_branch {
            let mut else_tr = Translator::new(
                self.bindings.clone(),
                self.siblings,
                self.next_local,
                self.expected_return,
            );
            else_tr.emit_expr_stmt(else_branch, true)?;
            let else_ops = else_tr.ops;

            let branch_false = self.emit_condition_jump_if_false(&expr_if.cond)?;
            self.ops.push(quote! {
                let __else_label = __code.new_label();
                let __end_label = __code.new_label();
                __code.branch(#branch_false, __else_label);
                #(#then_ops)*
                __code.goto(__end_label);
                __code.place(__else_label);
                #(#else_ops)*
                __code.place(__end_label);
            });
        } else {
            let branch_false = self.emit_condition_jump_if_false(&expr_if.cond)?;
            self.ops.push(quote! {
                let __end_label = __code.new_label();
                __code.branch(#branch_false, __end_label);
                #(#then_ops)*
                __code.place(__end_label);
            });
        }
        Ok(())
    }

    fn emit_while(&mut self, expr_while: &ExprWhile) -> syn::Result<()> {
        let mut cond_tr = Translator::new(
            self.bindings.clone(),
            self.siblings,
            self.next_local,
            self.expected_return,
        );
        let branch_false = cond_tr.emit_condition_jump_if_false(&expr_while.cond)?;
        let cond_ops = cond_tr.ops;

        let mut body_tr = Translator::new(
            self.bindings.clone(),
            self.siblings,
            self.next_local,
            self.expected_return,
        );
        body_tr.emit_stmts(&expr_while.body.stmts)?;
        let body_ops = body_tr.ops;

        self.ops.push(quote! {
            let __loop_start = __code.new_label();
            let __loop_end = __code.new_label();
            __code.place(__loop_start);
            #(#cond_ops)*
            __code.branch(#branch_false, __loop_end);
            #(#body_ops)*
            __code.goto(__loop_start);
            __code.place(__loop_end);
        });
        Ok(())
    }

    fn emit_condition_jump_if_false(&mut self, cond: &Expr) -> syn::Result<TokenStream2> {
        if let Expr::Binary(ExprBinary {
            left, op, right, ..
        }) = cond
        {
            if is_null_ident(right) {
                self.emit_expr(left)?;
                return match op {
                    BinOp::Eq(_) => Ok(quote!(::mocha_bytecode::BranchOp::NonNull)),
                    BinOp::Ne(_) => Ok(quote!(::mocha_bytecode::BranchOp::Null)),
                    _ => Err(syn::Error::new_spanned(
                        cond,
                        "only `== null` and `!= null` are supported for null checks",
                    )),
                };
            }
            self.emit_expr(left)?;
            self.emit_expr(right)?;
            return match op {
                BinOp::Eq(_) => Ok(quote!(::mocha_bytecode::BranchOp::ICmpNe)),
                BinOp::Ne(_) => Ok(quote!(::mocha_bytecode::BranchOp::ICmpEq)),
                BinOp::Lt(_) => Ok(quote!(::mocha_bytecode::BranchOp::ICmpGe)),
                BinOp::Le(_) => Ok(quote!(::mocha_bytecode::BranchOp::ICmpGt)),
                BinOp::Gt(_) => Ok(quote!(::mocha_bytecode::BranchOp::ICmpLe)),
                BinOp::Ge(_) => Ok(quote!(::mocha_bytecode::BranchOp::ICmpLt)),
                _ => Err(syn::Error::new_spanned(
                    cond,
                    "unsupported comparison operator in #[mocha_jvm] condition",
                )),
            };
        }
        self.emit_expr(cond)?;
        Ok(quote!(::mocha_bytecode::BranchOp::Eq))
    }

    fn emit_return(&mut self, expr_return: &ExprReturn) -> syn::Result<()> {
        match &expr_return.expr {
            None => {
                self.ops.push(quote! { __code.return_void(); });
            }
            Some(expr) => {
                let inferred = self.emit_expr(expr)?;
                let ty = if self.expected_return != JvmValType::Void {
                    self.expected_return
                } else {
                    inferred
                };
                self.emit_return_for_type(ty);
            }
        }
        Ok(())
    }

    fn emit_return_for_type(&mut self, ty: JvmValType) {
        let token = match ty {
            JvmValType::Int => quote! { __code.return_int(); },
            JvmValType::Long => quote! { __code.return_long(); },
            JvmValType::Float => quote! { __code.return_float(); },
            JvmValType::Double => quote! { __code.return_double(); },
            JvmValType::Ref | JvmValType::StringRef | JvmValType::Dynamic => {
                quote! { __code.return_object(); }
            }
            JvmValType::Void => quote! { __code.return_void(); },
        };
        self.ops.push(token);
    }

    fn emit_expr(&mut self, expr: &Expr) -> syn::Result<JvmValType> {
        match expr {
            Expr::Paren(ExprParen { expr, .. }) => self.emit_expr(expr),
            Expr::Lit(ExprLit { lit, .. }) => self.emit_lit(lit),
            Expr::Path(ExprPath { path, .. }) => {
                let Some(ident) = path.get_ident() else {
                    return Err(syn::Error::new_spanned(
                        path,
                        "unsupported path expression in #[mocha_jvm]",
                    ));
                };
                match ident.to_string().as_str() {
                    "this" => {
                        self.ops.push(quote! { __code.load_this(); });
                        Ok(JvmValType::Ref)
                    }
                    "null" => {
                        self.ops.push(
                            quote! { __code.raw(::mocha_bytecode::Instruction::Aconst_null); },
                        );
                        Ok(JvmValType::Ref)
                    }
                    name => match self.bindings.get(name).cloned() {
                        Some(Binding::JvmArg { index, ty }) => {
                            self.ops.push(quote! { __code.load_arg(#index); });
                            Ok(ty)
                        }
                        Some(Binding::JvmLocal { slot, ty }) => {
                            let kind = ty.local_kind_tokens().expect("stored local is non-void");
                            self.ops.push(quote! { __code.load_local(#kind, #slot); });
                            Ok(ty)
                        }
                        Some(Binding::RustConst { ident, ty }) => {
                            match ty {
                                JvmValType::StringRef => {
                                    self.ops.push(quote! { __code.string(#ident); });
                                }
                                JvmValType::Int => {
                                    self.ops.push(quote! { __code.int(#ident); });
                                }
                                JvmValType::Long => {
                                    self.ops.push(quote! { __code.long(#ident); });
                                }
                                JvmValType::Float => {
                                    self.ops.push(quote! { __code.float(#ident); });
                                }
                                JvmValType::Double => {
                                    self.ops.push(quote! { __code.double(#ident); });
                                }
                                _ => {
                                    return Err(syn::Error::new_spanned(
                                        ident,
                                        "unsupported #[rust] constant type in #[mocha_jvm]",
                                    ));
                                }
                            }
                            Ok(ty)
                        }
                        None => Err(syn::Error::new_spanned(
                            ident,
                            format!("unknown variable `{name}` in #[mocha_jvm]"),
                        )),
                    },
                }
            }
            Expr::Unary(ExprUnary {
                op: UnOp::Neg(_),
                expr,
                ..
            }) => {
                let ty = self.emit_expr(expr)?;
                let op = match ty {
                    JvmValType::Int => quote! { __code.ineg(); },
                    JvmValType::Long => quote! { __code.lneg(); },
                    JvmValType::Float => quote! { __code.fneg(); },
                    JvmValType::Double => quote! { __code.dneg(); },
                    _ => {
                        return Err(syn::Error::new_spanned(
                            expr,
                            "unary `-` requires a numeric JVM expression",
                        ));
                    }
                };
                self.ops.push(op);
                Ok(ty)
            }
            Expr::Binary(ExprBinary {
                left, op, right, ..
            }) => {
                let lty = self.emit_expr(left)?;
                let rty = self.emit_expr(right)?;
                let effective = if lty == JvmValType::Dynamic {
                    if rty == JvmValType::Dynamic {
                        JvmValType::Int
                    } else {
                        rty
                    }
                } else {
                    lty
                };
                let insn = match (effective, op) {
                    (JvmValType::Int, BinOp::Add(_)) => quote! { __code.iadd(); },
                    (JvmValType::Int, BinOp::Sub(_)) => quote! { __code.isub(); },
                    (JvmValType::Int, BinOp::Mul(_)) => quote! { __code.imul(); },
                    (JvmValType::Int, BinOp::Div(_)) => quote! { __code.idiv(); },
                    (JvmValType::Int, BinOp::Rem(_)) => quote! { __code.irem(); },
                    (JvmValType::Int, BinOp::BitAnd(_)) => quote! { __code.iand(); },
                    (JvmValType::Int, BinOp::BitOr(_)) => quote! { __code.ior(); },
                    (JvmValType::Int, BinOp::BitXor(_)) => quote! { __code.ixor(); },
                    (JvmValType::Int, BinOp::Shl(_)) => quote! { __code.ishl(); },
                    (JvmValType::Int, BinOp::Shr(_)) => quote! { __code.ishr(); },
                    (JvmValType::Long, BinOp::Add(_)) => quote! { __code.ladd(); },
                    (JvmValType::Long, BinOp::Sub(_)) => quote! { __code.lsub(); },
                    (JvmValType::Long, BinOp::Mul(_)) => quote! { __code.lmul(); },
                    (JvmValType::Long, BinOp::Div(_)) => quote! { __code.ldiv(); },
                    (JvmValType::Long, BinOp::Rem(_)) => quote! { __code.lrem(); },
                    (JvmValType::Float, BinOp::Add(_)) => quote! { __code.fadd(); },
                    (JvmValType::Float, BinOp::Sub(_)) => quote! { __code.fsub(); },
                    (JvmValType::Float, BinOp::Mul(_)) => quote! { __code.fmul(); },
                    (JvmValType::Float, BinOp::Div(_)) => quote! { __code.fdiv(); },
                    (JvmValType::Double, BinOp::Add(_)) => quote! { __code.dadd(); },
                    (JvmValType::Double, BinOp::Sub(_)) => quote! { __code.dsub(); },
                    (JvmValType::Double, BinOp::Mul(_)) => quote! { __code.dmul(); },
                    (JvmValType::Double, BinOp::Div(_)) => quote! { __code.ddiv(); },
                    _ => {
                        return Err(syn::Error::new_spanned(
                            expr,
                            "unsupported binary operation in #[mocha_jvm]",
                        ));
                    }
                };
                self.ops.push(insn);
                Ok(effective)
            }
            Expr::Call(call) => self.emit_call(call),
            other => Err(syn::Error::new_spanned(
                other,
                "unsupported expression in #[mocha_jvm]",
            )),
        }
    }

    fn emit_lit(&mut self, lit: &Lit) -> syn::Result<JvmValType> {
        match lit {
            Lit::Int(int) => {
                if int.suffix() == "i64" {
                    let value = int.base10_parse::<i64>()?;
                    self.ops.push(quote! { __code.long(#value); });
                    Ok(JvmValType::Long)
                } else {
                    let value = int.base10_parse::<i32>()?;
                    self.ops.push(quote! { __code.int(#value); });
                    Ok(JvmValType::Int)
                }
            }
            Lit::Float(float) => {
                if float.suffix() == "f32" {
                    let value = float.base10_parse::<f32>()?;
                    self.ops.push(quote! { __code.float(#value); });
                    Ok(JvmValType::Float)
                } else {
                    let value = float.base10_parse::<f64>()?;
                    self.ops.push(quote! { __code.double(#value); });
                    Ok(JvmValType::Double)
                }
            }
            Lit::Bool(boolean) => {
                let value = i32::from(boolean.value);
                self.ops.push(quote! { __code.int(#value); });
                Ok(JvmValType::Int)
            }
            Lit::Str(string) => {
                self.ops.push(quote! { __code.string(#string); });
                Ok(JvmValType::StringRef)
            }
            other => Err(syn::Error::new_spanned(
                other,
                "unsupported literal in #[mocha_jvm]",
            )),
        }
    }

    fn emit_call(&mut self, call: &ExprCall) -> syn::Result<JvmValType> {
        let args: Vec<&Expr> = call.args.iter().collect();

        // Cross-module #[mocha_java] binding call, e.g. `Math::max(a, b)` or `JString::length(s)`.
        if let Expr::Path(expr_path) = call.func.as_ref()
            && expr_path.path.segments.len() >= 2
        {
            for arg in &args {
                self.emit_expr(arg)?;
            }
            let mut emit_path = expr_path.path.clone();
            let last = emit_path
                .segments
                .last_mut()
                .expect("path has at least two segments");
            last.ident = quote::format_ident!("__mocha_emit_{}", last.ident);
            self.ops.push(quote! {
                let __last_java_kind = #emit_path(&mut __code);
            });
            return Ok(JvmValType::Dynamic);
        }

        let Some(name) = call_name(call) else {
            return Err(syn::Error::new_spanned(
                call,
                "unsupported call in #[mocha_jvm]",
            ));
        };

        // Support direct calls to sibling functions inside `#[mocha_jvm_class] mod ...`.
        if let Some(sibling) = self.siblings.get(&name).cloned() {
            for arg in &args {
                self.emit_expr(arg)?;
            }
            let owner = &sibling.owner;
            let desc = &sibling.descriptor;
            self.ops
                .push(quote! { __code.invoke_static(#owner, #name, #desc); });
            return Ok(sibling.return_type);
        }

        match name.as_str() {
            "get_static" => {
                let [owner, field, desc] = args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "get_static(owner, name, descriptor) expects 3 arguments",
                    ));
                };
                let ty = descriptor_type(desc)?;
                self.ops
                    .push(quote! { __code.get_static(#owner, #field, #desc); });
                Ok(ty)
            }
            "put_static" => {
                let [owner, field, desc, value] = args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "put_static(owner, name, descriptor, value) expects 4 arguments",
                    ));
                };
                self.emit_expr(value)?;
                self.ops
                    .push(quote! { __code.put_static(#owner, #field, #desc); });
                Ok(JvmValType::Void)
            }
            "get_field" => {
                let [obj, owner, field, desc] = args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "get_field(obj, owner, name, descriptor) expects 4 arguments",
                    ));
                };
                self.emit_expr(obj)?;
                let ty = descriptor_type(desc)?;
                self.ops
                    .push(quote! { __code.get_field(#owner, #field, #desc); });
                Ok(ty)
            }
            "put_field" => {
                let [obj, owner, field, desc, value] = args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "put_field(obj, owner, name, descriptor, value) expects 5 arguments",
                    ));
                };
                self.emit_expr(obj)?;
                self.emit_expr(value)?;
                self.ops
                    .push(quote! { __code.put_field(#owner, #field, #desc); });
                Ok(JvmValType::Void)
            }
            "invoke_static" => {
                if args.len() < 3 {
                    return Err(syn::Error::new_spanned(
                        call,
                        "invoke_static(owner, name, descriptor, ...args) expects at least 3 arguments",
                    ));
                }
                let (owner, method, desc) = (args[0], args[1], args[2]);
                for arg in &args[3..] {
                    self.emit_expr(arg)?;
                }
                let ret = return_descriptor_type(desc)?;
                self.ops
                    .push(quote! { __code.invoke_static(#owner, #method, #desc); });
                Ok(ret)
            }
            "invoke_virtual" | "invoke_interface" | "invoke_special" => {
                if args.len() < 4 {
                    return Err(syn::Error::new_spanned(
                        call,
                        format!(
                            "{name}(receiver, owner, name, descriptor, ...args) expects at least 4 arguments"
                        ),
                    ));
                }
                let (recv, owner, method, desc) = (args[0], args[1], args[2], args[3]);
                self.emit_expr(recv)?;
                for arg in &args[4..] {
                    self.emit_expr(arg)?;
                }
                let ret = return_descriptor_type(desc)?;
                let invoke_call = match name.as_str() {
                    "invoke_virtual" => {
                        quote! { __code.invoke_virtual(#owner, #method, #desc); }
                    }
                    "invoke_interface" => {
                        quote! { __code.invoke_interface(#owner, #method, #desc); }
                    }
                    _ => quote! { __code.invoke_special(#owner, #method, #desc); },
                };
                self.ops.push(invoke_call);
                Ok(ret)
            }
            "new_object" => {
                let [class] = args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "new_object(class) expects 1 argument",
                    ));
                };
                self.ops.push(quote! { __code.new_object(#class); });
                Ok(JvmValType::Ref)
            }
            "check_cast" => {
                let [value, class] = args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "check_cast(expr, class) expects 2 arguments",
                    ));
                };
                self.emit_expr(value)?;
                self.ops.push(quote! { __code.check_cast(#class); });
                Ok(JvmValType::Ref)
            }
            "instance_of" => {
                let [value, class] = args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "instance_of(expr, class) expects 2 arguments",
                    ));
                };
                self.emit_expr(value)?;
                self.ops.push(quote! { __code.instance_of(#class); });
                Ok(JvmValType::Int)
            }
            _ => Err(syn::Error::new_spanned(
                call,
                format!("unknown call `{name}` in #[mocha_jvm]"),
            )),
        }
    }
}

/// Expands `#[mocha_jvm] fn foo(...) -> ... { ... }` into a Rust function
/// returning `mocha_bytecode::CodeBuilder`.
pub(crate) fn expand_jvm_fn(function: ItemFn) -> syn::Result<TokenStream2> {
    let empty_siblings = HashMap::new();
    expand_jvm_fn_with_siblings(function, &empty_siblings)
}

/// Expands `#[mocha_jvm_class("pkg/Helper")] mod helper { ... }` so every
/// function in the module compiles to pure JVM bytecode, can call sibling
/// functions directly (`invokestatic`), and exposes `class_builder()` / `build_bytes()`.
pub(crate) fn expand_jvm_class(class_name: LitStr, module: ItemMod) -> syn::Result<TokenStream2> {
    let internal_name = class_name.value().trim().replace('.', "/");
    if internal_name.is_empty() {
        return Err(syn::Error::new_spanned(
            class_name,
            "#[mocha_jvm_class] requires a non-empty class name",
        ));
    }
    let Some((_, items)) = module.content else {
        return Err(syn::Error::new_spanned(
            module,
            "#[mocha_jvm_class] requires an inline module `mod name { ... }`",
        ));
    };

    let mut functions = Vec::new();
    let mut siblings = HashMap::new();
    let mut method_entries = Vec::new();

    for item in items {
        let Item::Fn(function) = item else {
            return Err(syn::Error::new_spanned(
                item,
                "#[mocha_jvm_class] modules may only contain `fn` items",
            ));
        };
        let fn_ident = function.sig.ident.clone();
        let fn_name = fn_ident.to_string();
        let (descriptor, return_type) = derive_class_method_descriptor(&function)?;
        siblings.insert(
            fn_name.clone(),
            SiblingMethod {
                owner: internal_name.clone(),
                descriptor: descriptor.clone(),
                return_type,
            },
        );
        method_entries.push((fn_ident, fn_name, descriptor));
        functions.push(function);
    }

    let mut expanded_fns = Vec::with_capacity(functions.len());
    for function in functions {
        expanded_fns.push(expand_jvm_fn_with_siblings(function, &siblings)?);
    }

    let method_registrations = method_entries.iter().map(|(ident, name, descriptor)| {
        quote! {
            .method(
                ::mocha_bytecode::MethodSpec::public_static(#name, #descriptor)
                    .code(#ident()),
            )
        }
    });

    let vis = &module.vis;
    let mod_ident = &module.ident;

    Ok(quote! {
        #vis mod #mod_ident {
            pub const CLASS_NAME: &str = #internal_name;

            #(#expanded_fns)*

            pub fn class_builder() -> ::mocha_bytecode::ClassBuilder {
                ::mocha_bytecode::ClassBuilder::new(CLASS_NAME)
                    #(#method_registrations)*
            }

            pub fn build_bytes() -> ::core::result::Result<::std::vec::Vec<u8>, ::mocha_bytecode::BuildError> {
                class_builder().build()
            }
        }
    })
}

fn derive_class_method_descriptor(function: &ItemFn) -> syn::Result<(String, JvmValType)> {
    let mut descriptor = String::from("(");
    for input in &function.sig.inputs {
        let FnArg::Typed(pat_type) = input else {
            return Err(syn::Error::new_spanned(
                input,
                "#[mocha_jvm_class] methods must be static (no `self`)",
            ));
        };
        if pat_type
            .attrs
            .iter()
            .any(|attr| attr.path().is_ident("rust"))
        {
            return Err(syn::Error::new_spanned(
                pat_type,
                "#[mocha_jvm_class] methods cannot take `#[rust]` parameters",
            ));
        }
        let ty = parse_val_type(&pat_type.ty)?;
        descriptor.push_str(ty.jvm_descriptor());
    }
    let ret = match &function.sig.output {
        ReturnType::Default => JvmValType::Void,
        ReturnType::Type(_, ty) => parse_val_type(ty)?,
    };
    descriptor.push(')');
    descriptor.push_str(ret.jvm_descriptor());
    Ok((descriptor, ret))
}

fn expand_jvm_fn_with_siblings(
    function: ItemFn,
    siblings: &HashMap<String, SiblingMethod>,
) -> syn::Result<TokenStream2> {
    let vis = &function.vis;
    let ident = &function.sig.ident;

    let mut bindings = HashMap::new();
    let mut rust_params = Vec::new();
    let mut jvm_arg_index = 0usize;
    let mut next_local = 0u16;

    for input in &function.sig.inputs {
        let FnArg::Typed(pat_type) = input else {
            return Err(syn::Error::new_spanned(
                input,
                "#[mocha_jvm] functions cannot take `self`; use `this` in the body instead",
            ));
        };
        let Pat::Ident(pat_ident) = pat_type.pat.as_ref() else {
            return Err(syn::Error::new_spanned(
                &pat_type.pat,
                "#[mocha_jvm] parameter must be a simple identifier",
            ));
        };
        let is_rust_const = pat_type
            .attrs
            .iter()
            .any(|attr| attr.path().is_ident("rust"));
        let param_ident = pat_ident.ident.clone();
        let param_name = param_ident.to_string();
        let ty = parse_val_type(&pat_type.ty)?;

        if is_rust_const {
            let param_ty = &pat_type.ty;
            rust_params.push(quote! { #param_ident: #param_ty });
            bindings.insert(
                param_name,
                Binding::RustConst {
                    ident: param_ident,
                    ty,
                },
            );
        } else {
            bindings.insert(
                param_name,
                Binding::JvmArg {
                    index: jvm_arg_index,
                    ty,
                },
            );
            jvm_arg_index += 1;
            next_local = next_local.saturating_add(ty.slots());
        }
    }

    let expected_return = match &function.sig.output {
        ReturnType::Default => JvmValType::Void,
        ReturnType::Type(_, ty) => parse_val_type(ty)?,
    };

    let mut translator = Translator::new(bindings, siblings, next_local, expected_return);
    translator.emit_stmts(&function.block.stmts)?;
    let ops = translator.ops;

    Ok(quote! {
        #[allow(unused_variables)]
        #vis fn #ident(#(#rust_params),*) -> ::mocha_bytecode::CodeBuilder {
            let mut __code = ::mocha_bytecode::CodeBuilder::new();
            #(#ops)*
            __code
        }
    })
}

fn call_name(call: &ExprCall) -> Option<String> {
    let Expr::Path(path) = call.func.as_ref() else {
        return None;
    };
    path.path.get_ident().map(ToString::to_string)
}

fn is_null_ident(expr: &Expr) -> bool {
    matches!(expr, Expr::Path(path) if path.path.is_ident("null"))
}

fn is_compound_assign(op: &BinOp) -> bool {
    matches!(
        op,
        BinOp::AddAssign(_)
            | BinOp::SubAssign(_)
            | BinOp::MulAssign(_)
            | BinOp::DivAssign(_)
            | BinOp::RemAssign(_)
    )
}

pub(crate) fn parse_val_type(ty: &Type) -> syn::Result<JvmValType> {
    if let Type::Reference(reference) = ty
        && let Type::Path(path) = reference.elem.as_ref()
        && path.path.is_ident("str")
    {
        return Ok(JvmValType::StringRef);
    }
    if let Type::Tuple(tuple) = ty
        && tuple.elems.is_empty()
    {
        return Ok(JvmValType::Void);
    }
    let Type::Path(path) = ty else {
        return Err(syn::Error::new_spanned(
            ty,
            "expected one of (), bool, i32, i64, f32, f64, &str, String, or Object",
        ));
    };
    let Some(ident) = path.path.get_ident() else {
        return Err(syn::Error::new_spanned(
            ty,
            "expected one of (), bool, i32, i64, f32, f64, &str, String, or Object",
        ));
    };
    match ident.to_string().as_str() {
        "i32" | "bool" => Ok(JvmValType::Int),
        "i64" => Ok(JvmValType::Long),
        "f32" => Ok(JvmValType::Float),
        "f64" => Ok(JvmValType::Double),
        "String" => Ok(JvmValType::StringRef),
        "Object" | "Ref" => Ok(JvmValType::Ref),
        other => Err(syn::Error::new_spanned(
            ty,
            format!(
                "unsupported #[mocha_jvm] type `{other}`; use (), bool, i32, i64, f32, f64, &str, String, or Object"
            ),
        )),
    }
}

fn descriptor_type(expr: &Expr) -> syn::Result<JvmValType> {
    let Expr::Lit(ExprLit {
        lit: Lit::Str(lit), ..
    }) = expr
    else {
        return Ok(JvmValType::Ref);
    };
    Ok(parse_jvm_type_prefix(&lit.value()))
}

fn return_descriptor_type(expr: &Expr) -> syn::Result<JvmValType> {
    let Expr::Lit(ExprLit {
        lit: Lit::Str(lit), ..
    }) = expr
    else {
        return Ok(JvmValType::Void);
    };
    let value = lit.value();
    let Some((_, ret)) = value.split_once(')') else {
        return Err(syn::Error::new_spanned(
            expr,
            format!("invalid JVM method descriptor `{value}`"),
        ));
    };
    Ok(parse_jvm_type_prefix(ret))
}

fn parse_jvm_type_prefix(desc: &str) -> JvmValType {
    if desc == "Ljava/lang/String;" {
        return JvmValType::StringRef;
    }
    match desc.as_bytes().first().copied() {
        Some(b'V') => JvmValType::Void,
        Some(b'Z' | b'B' | b'C' | b'S' | b'I') => JvmValType::Int,
        Some(b'J') => JvmValType::Long,
        Some(b'F') => JvmValType::Float,
        Some(b'D') => JvmValType::Double,
        _ => JvmValType::Ref,
    }
}
