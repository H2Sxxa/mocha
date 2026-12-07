use std::collections::HashMap;

use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{
    BinOp, Expr, ExprAssign, ExprBinary, ExprBlock, ExprCall, ExprCast, ExprIf, ExprLit,
    ExprMacro, ExprParen, ExprPath, ExprReturn, ExprUnary, ExprWhile, Lit, Pat, Stmt, UnOp,
};

use super::{
    native_block::{LiftedNatives, NativeBlockInput, parse_return_types, rust_type_for_val},
    types::{ArrayElemKind, JvmValType, descriptor_type, parse_val_type, return_descriptor_type},
};

#[derive(Clone)]
pub(super) enum Binding {
    JvmArg {
        index: usize,
        ty: JvmValType,
    },
    JvmLocal {
        slot: u16,
        ty: JvmValType,
    },
    RustConst {
        ident: syn::Ident,
        ty: JvmValType,
    },
    StaticField {
        owner: TokenStream2,
        name: String,
        descriptor: TokenStream2,
        ty: JvmValType,
        array_elem: Option<ArrayElemKind>,
    },
    InstanceField {
        owner: TokenStream2,
        name: String,
        descriptor: TokenStream2,
        ty: JvmValType,
        array_elem: Option<ArrayElemKind>,
    },
}

#[derive(Clone)]
pub(super) struct SiblingMethod {
    pub(super) owner: TokenStream2,
    pub(super) descriptor: TokenStream2,
    pub(super) return_type: JvmValType,
}

pub(super) struct Translator<'a> {
    bindings: HashMap<String, Binding>,
    siblings: &'a HashMap<String, SiblingMethod>,
    lifted: &'a mut LiftedNatives,
    next_local: u16,
    expected_return: JvmValType,
    ops: Vec<TokenStream2>,
}

impl<'a> Translator<'a> {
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
            ops: Vec::new(),
        }
    }

    pub(super) fn into_ops(self) -> Vec<TokenStream2> {
        self.ops
    }

    pub(super) fn emit_stmts(&mut self, stmts: &[Stmt]) -> syn::Result<()> {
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
                    let rt = crate::parse::runtime_crate();
                    self.ops.push(quote! {
                        #rt::__private::emit_pop_for_kind(&mut __code, __last_java_kind);
                    });
                } else if has_semi && ty != JvmValType::Void {
                    self.ops.push(quote! { __code.pop(); });
                }
                Ok(())
            }
        }
    }

    fn emit_assign(&mut self, assign: &ExprAssign) -> syn::Result<()> {
        if let Expr::Index(idx) = &*assign.left {
            let elem_kind = self
                .resolve_array_elem_kind(&idx.expr)
                .unwrap_or(ArrayElemKind::Ref);
            self.emit_expr(&idx.expr)?;
            self.emit_expr(&idx.index)?;
            self.emit_expr(&assign.right)?;
            let rt = crate::parse::runtime_crate();
            let store_insn = match elem_kind {
                ArrayElemKind::Byte => quote!(#rt::mocha_bytecode::Instruction::Bastore),
                ArrayElemKind::Short => quote!(#rt::mocha_bytecode::Instruction::Sastore),
                ArrayElemKind::Char => quote!(#rt::mocha_bytecode::Instruction::Castore),
                ArrayElemKind::Int => quote!(#rt::mocha_bytecode::Instruction::Iastore),
                ArrayElemKind::Long => quote!(#rt::mocha_bytecode::Instruction::Lastore),
                ArrayElemKind::Float => quote!(#rt::mocha_bytecode::Instruction::Fastore),
                ArrayElemKind::Double => quote!(#rt::mocha_bytecode::Instruction::Dastore),
                ArrayElemKind::Ref => quote!(#rt::mocha_bytecode::Instruction::Aastore),
            };
            self.ops.push(quote! {
                __code.emit(#rt::mocha_bytecode::Insn::Raw(#store_insn));
            });
            return Ok(());
        }
        if let Some((owner, name, descriptor)) = self.resolve_static_field(&assign.left) {
            self.emit_expr(&assign.right)?;
            self.ops.push(quote! {
                let __desc = #descriptor;
                __code.put_static(#owner, #name, &__desc);
            });
            return Ok(());
        }
        if let Some((owner, name, descriptor, _, _)) = self.resolve_instance_field(&assign.left) {
            self.ops.push(quote! { __code.aload(0); });
            self.emit_expr(&assign.right)?;
            self.ops.push(quote! {
                let __desc = #descriptor;
                __code.put_field(#owner, #name, &__desc);
            });
            return Ok(());
        }
        let (slot, ty) = self.resolve_mutable_local(&assign.left)?;
        self.emit_expr(&assign.right)?;
        let kind_tokens = ty.local_kind_tokens().expect("stored local is non-void");
        self.ops
            .push(quote! { __code.store_local(#kind_tokens, #slot); });
        Ok(())
    }

    fn resolve_array_elem_kind(&self, expr: &Expr) -> Option<ArrayElemKind> {
        if let Some((_, _, _, _, elem)) = self.resolve_instance_field(expr) {
            return elem;
        }
        if let Expr::Path(path) = expr
            && let Some(ident) = path.path.get_ident()
            && let Some(Binding::StaticField { array_elem, .. }) =
                self.bindings.get(&ident.to_string())
        {
            return *array_elem;
        }
        None
    }

    fn resolve_instance_field(
        &self,
        expr: &Expr,
    ) -> Option<(TokenStream2, String, TokenStream2, JvmValType, Option<ArrayElemKind>)> {
        let Expr::Field(ef) = expr else {
            return None;
        };
        let Expr::Path(base) = ef.base.as_ref() else {
            return None;
        };
        let base_ident = base.path.get_ident()?;
        if base_ident != "self" && base_ident != "this" {
            return None;
        }
        let syn::Member::Named(member) = &ef.member else {
            return None;
        };
        match self.bindings.get(&format!("__field_{member}")) {
            Some(Binding::InstanceField {
                owner,
                name,
                descriptor,
                ty,
                array_elem,
            }) => Some((owner.clone(), name.clone(), descriptor.clone(), *ty, *array_elem)),
            _ => None,
        }
    }

    fn resolve_static_field(&self, expr: &Expr) -> Option<(TokenStream2, String, TokenStream2)> {
        let Expr::Path(path) = expr else {
            return None;
        };
        let ident = path.path.get_ident()?;
        match self.bindings.get(&ident.to_string()) {
            Some(Binding::StaticField {
                owner,
                name,
                descriptor,
                ..
            }) => Some((owner.clone(), name.clone(), descriptor.clone())),
            _ => None,
        }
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
                let rt = crate::parse::runtime_crate();
                self.ops.push(quote! {
                    #rt::__private::emit_println_for_kind(&mut __code, __last_java_kind);
                });
            } else {
                let desc = ty.println_descriptor();
                self.ops.push(quote! {
                    __code.invoke_virtual("java/io/PrintStream", "println", #desc);
                });
            }
            return Ok(());
        }
        if mac.path.is_ident("native") {
            let ty = self.emit_native_block(mac)?;
            if ty != JvmValType::Void {
                if matches!(ty, JvmValType::Long | JvmValType::Double) {
                    let rt = crate::parse::runtime_crate();
                    self.ops.push(quote! { __code.raw(#rt::mocha_bytecode::Instruction::Pop2); });
                } else {
                    self.ops.push(quote! { __code.pop(); });
                }
            }
            return Ok(());
        }
        Err(syn::Error::new_spanned(
            mac,
            "unsupported macro invocation in #[mocha_jvm] (supported: `println!`, `native!`)",
        ))
    }

    fn emit_native_block(&mut self, mac: &syn::Macro) -> syn::Result<JvmValType> {
        let input: NativeBlockInput = syn::parse2(mac.tokens.clone())?;
        let mut captures = Vec::with_capacity(input.captures.len());
        for capture in input.captures {
            let ident = capture.ident;
            let expr: Expr = syn::parse_quote!(#ident);
            let inferred = self.emit_expr(&expr)?;
            let rust_ty = match capture.ty {
                Some(explicit) => explicit,
                None => rust_type_for_val(inferred)?,
            };
            captures.push((ident, rust_ty));
        }
        let (ret_val_ty, ret_rust_ty) = parse_return_types(&input.return_type)?;
        let invoke_op = self.lifted.lift(captures, ret_rust_ty, input.body)?;
        self.ops.push(invoke_op);
        Ok(ret_val_ty)
    }

    fn emit_if(&mut self, expr_if: &ExprIf) -> syn::Result<()> {
        let branch_false = self.emit_condition_jump_if_false(&expr_if.cond)?;

        let then_ops = {
            let mut then_tr = Translator::new(
                self.bindings.clone(),
                self.siblings,
                self.lifted,
                self.next_local,
                self.expected_return,
            );
            then_tr.emit_stmts(&expr_if.then_branch.stmts)?;
            then_tr.ops
        };

        if let Some((_, else_branch)) = &expr_if.else_branch {
            let else_ops = {
                let mut else_tr = Translator::new(
                    self.bindings.clone(),
                    self.siblings,
                    self.lifted,
                    self.next_local,
                    self.expected_return,
                );
                else_tr.emit_expr_stmt(else_branch, true)?;
                else_tr.ops
            };

            self.ops.push(quote! {{
                let __else_label = __code.new_label();
                let __end_label = __code.new_label();
                __code.branch(#branch_false, __else_label);
                { #(#then_ops)* }
                __code.goto(__end_label);
                __code.place(__else_label);
                { #(#else_ops)* }
                __code.place(__end_label);
            }});
        } else {
            self.ops.push(quote! {{
                let __end_label = __code.new_label();
                __code.branch(#branch_false, __end_label);
                { #(#then_ops)* }
                __code.place(__end_label);
            }});
        }
        Ok(())
    }

    fn emit_while(&mut self, expr_while: &ExprWhile) -> syn::Result<()> {
        let (branch_false, cond_ops) = {
            let mut cond_tr = Translator::new(
                self.bindings.clone(),
                self.siblings,
                self.lifted,
                self.next_local,
                self.expected_return,
            );
            let branch_false = cond_tr.emit_condition_jump_if_false(&expr_while.cond)?;
            (branch_false, cond_tr.ops)
        };

        let body_ops = {
            let mut body_tr = Translator::new(
                self.bindings.clone(),
                self.siblings,
                self.lifted,
                self.next_local,
                self.expected_return,
            );
            body_tr.emit_stmts(&expr_while.body.stmts)?;
            body_tr.ops
        };

        self.ops.push(quote! {{
            let __loop_start = __code.new_label();
            let __loop_end = __code.new_label();
            __code.place(__loop_start);
            { #(#cond_ops)* }
            __code.branch(#branch_false, __loop_end);
            { #(#body_ops)* }
            __code.goto(__loop_start);
            __code.place(__loop_end);
        }});
        Ok(())
    }

    fn emit_condition_jump_if_false(&mut self, cond: &Expr) -> syn::Result<TokenStream2> {
        let rt = crate::parse::runtime_crate();
        if let Expr::Binary(ExprBinary {
            left, op, right, ..
        }) = cond
        {
            if is_null_ident(right) {
                self.emit_expr(left)?;
                return match op {
                    BinOp::Eq(_) => Ok(quote!(#rt::mocha_bytecode::BranchOp::NonNull)),
                    BinOp::Ne(_) => Ok(quote!(#rt::mocha_bytecode::BranchOp::Null)),
                    _ => Err(syn::Error::new_spanned(
                        cond,
                        "only `== null` and `!= null` are supported for null checks",
                    )),
                };
            }
            let lty = self.emit_expr(left)?;
            let rty = self.emit_expr(right)?;
            let cmp_ty = if lty == JvmValType::Dynamic { rty } else { lty };
            if matches!(
                cmp_ty,
                JvmValType::Long | JvmValType::Float | JvmValType::Double
            ) {
                match cmp_ty {
                    JvmValType::Long => self.ops.push(quote! { __code.lcmp(); }),
                    JvmValType::Float => self.ops.push(quote! { __code.fcmpl(); }),
                    JvmValType::Double => self.ops.push(quote! { __code.dcmpl(); }),
                    _ => unreachable!(),
                }
                return match op {
                    BinOp::Eq(_) => Ok(quote!(#rt::mocha_bytecode::BranchOp::Ne)),
                    BinOp::Ne(_) => Ok(quote!(#rt::mocha_bytecode::BranchOp::Eq)),
                    BinOp::Lt(_) => Ok(quote!(#rt::mocha_bytecode::BranchOp::Ge)),
                    BinOp::Le(_) => Ok(quote!(#rt::mocha_bytecode::BranchOp::Gt)),
                    BinOp::Gt(_) => Ok(quote!(#rt::mocha_bytecode::BranchOp::Le)),
                    BinOp::Ge(_) => Ok(quote!(#rt::mocha_bytecode::BranchOp::Lt)),
                    _ => Err(syn::Error::new_spanned(
                        cond,
                        "unsupported comparison operator in #[mocha_jvm] condition",
                    )),
                };
            }
            return match op {
                BinOp::Eq(_) => Ok(quote!(#rt::mocha_bytecode::BranchOp::ICmpNe)),
                BinOp::Ne(_) => Ok(quote!(#rt::mocha_bytecode::BranchOp::ICmpEq)),
                BinOp::Lt(_) => Ok(quote!(#rt::mocha_bytecode::BranchOp::ICmpGe)),
                BinOp::Le(_) => Ok(quote!(#rt::mocha_bytecode::BranchOp::ICmpGt)),
                BinOp::Gt(_) => Ok(quote!(#rt::mocha_bytecode::BranchOp::ICmpLe)),
                BinOp::Ge(_) => Ok(quote!(#rt::mocha_bytecode::BranchOp::ICmpLt)),
                _ => Err(syn::Error::new_spanned(
                    cond,
                    "unsupported comparison operator in #[mocha_jvm] condition",
                )),
            };
        }
        self.emit_expr(cond)?;
        Ok(quote!(#rt::mocha_bytecode::BranchOp::Eq))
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
                    "this" | "self" => {
                        self.ops.push(quote! { __code.load_this(); });
                        Ok(JvmValType::Ref)
                    }
                    "null" => {
                        let rt = crate::parse::runtime_crate();
                        self.ops.push(
                            quote! { __code.raw(#rt::mocha_bytecode::Instruction::Aconst_null); },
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
                        Some(Binding::StaticField {
                            owner,
                            name,
                            descriptor,
                            ty,
                            ..
                        }) => {
                            self.ops.push(quote! {
                                let __desc = #descriptor;
                                __code.get_static(#owner, #name, &__desc);
                            });
                            Ok(ty)
                        }
                        Some(Binding::InstanceField { .. }) | None => Err(syn::Error::new_spanned(
                            ident,
                            format!("unknown variable `{name}` in #[mocha_jvm]"),
                        )),
                    },
                }
            }
            Expr::Macro(ExprMacro { mac, .. }) if mac.path.is_ident("native") => {
                self.emit_native_block(mac)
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
            Expr::Unary(ExprUnary {
                op: UnOp::Not(_),
                expr,
                ..
            }) => {
                let ty = self.emit_expr(expr)?;
                match ty {
                    JvmValType::Int | JvmValType::Dynamic => {
                        self.ops.push(quote! {
                            __code.int(1);
                            __code.ixor();
                        });
                        Ok(JvmValType::Int)
                    }
                    _ => Err(syn::Error::new_spanned(
                        expr,
                        "unary `!` requires a boolean or int JVM expression",
                    )),
                }
            }
            Expr::Cast(ExprCast { expr, ty, .. }) => {
                let src_ty = self.emit_expr(expr)?;
                let dst_ty = parse_val_type(ty)?;
                let effective_src = if src_ty == JvmValType::Dynamic {
                    if dst_ty == JvmValType::Ref {
                        JvmValType::Ref
                    } else {
                        JvmValType::Int
                    }
                } else {
                    src_ty
                };
                let narrow_hint = if let syn::Type::Path(tp) = ty.as_ref() {
                    tp.path.get_ident().map(|id| id.to_string())
                } else {
                    None
                };
                let conv = match (effective_src, dst_ty) {
                    (JvmValType::Int, JvmValType::Int) => match narrow_hint.as_deref() {
                        Some("i8") => Some(quote! { __code.i2b(); }),
                        Some("i16") => Some(quote! { __code.i2s(); }),
                        Some("u16" | "char") => Some(quote! { __code.i2c(); }),
                        _ => None,
                    },
                    (JvmValType::Long, JvmValType::Long)
                    | (JvmValType::Float, JvmValType::Float)
                    | (JvmValType::Double, JvmValType::Double) => None,
                    (JvmValType::Int, JvmValType::Long) => Some(quote! { __code.i2l(); }),
                    (JvmValType::Int, JvmValType::Float) => Some(quote! { __code.i2f(); }),
                    (JvmValType::Int, JvmValType::Double) => Some(quote! { __code.i2d(); }),
                    (JvmValType::Long, JvmValType::Int) => Some(quote! { __code.l2i(); }),
                    (JvmValType::Long, JvmValType::Float) => Some(quote! { __code.l2f(); }),
                    (JvmValType::Long, JvmValType::Double) => Some(quote! { __code.l2d(); }),
                    (JvmValType::Float, JvmValType::Int) => Some(quote! { __code.f2i(); }),
                    (JvmValType::Float, JvmValType::Long) => Some(quote! { __code.f2l(); }),
                    (JvmValType::Float, JvmValType::Double) => Some(quote! { __code.f2d(); }),
                    (JvmValType::Double, JvmValType::Int) => Some(quote! { __code.d2i(); }),
                    (JvmValType::Double, JvmValType::Long) => Some(quote! { __code.d2l(); }),
                    (JvmValType::Double, JvmValType::Float) => Some(quote! { __code.d2f(); }),
                    (JvmValType::Ref | JvmValType::StringRef, JvmValType::Ref) => {
                        Some(quote! { __code.check_cast(#ty::CLASS_NAME); })
                    }
                    _ => {
                        return Err(syn::Error::new_spanned(
                            ty,
                            "unsupported primitive cast in #[mocha_jvm]",
                        ));
                    }
                };
                if let Some(op) = conv {
                    self.ops.push(op);
                }
                Ok(dst_ty)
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
                    (JvmValType::Long, BinOp::BitAnd(_)) => {
                        let rt = crate::parse::runtime_crate();
                        quote! { __code.emit(#rt::mocha_bytecode::Insn::Raw(#rt::mocha_bytecode::Instruction::Land)); }
                    }
                    (JvmValType::Long, BinOp::BitOr(_)) => {
                        let rt = crate::parse::runtime_crate();
                        quote! { __code.emit(#rt::mocha_bytecode::Insn::Raw(#rt::mocha_bytecode::Instruction::Lor)); }
                    }
                    (JvmValType::Long, BinOp::BitXor(_)) => {
                        let rt = crate::parse::runtime_crate();
                        quote! { __code.emit(#rt::mocha_bytecode::Insn::Raw(#rt::mocha_bytecode::Instruction::Lxor)); }
                    }
                    (JvmValType::Long, BinOp::Shl(_)) => {
                        let rt = crate::parse::runtime_crate();
                        quote! { __code.emit(#rt::mocha_bytecode::Insn::Raw(#rt::mocha_bytecode::Instruction::Lshl)); }
                    }
                    (JvmValType::Long, BinOp::Shr(_)) => {
                        let rt = crate::parse::runtime_crate();
                        quote! { __code.emit(#rt::mocha_bytecode::Insn::Raw(#rt::mocha_bytecode::Instruction::Lshr)); }
                    }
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
            Expr::Field(_) => {
                if let Some((owner, name, descriptor, ty, _)) = self.resolve_instance_field(expr) {
                    self.ops.push(quote! {
                        __code.aload(0);
                        let __desc = #descriptor;
                        __code.get_field(#owner, #name, &__desc);
                    });
                    Ok(ty)
                } else {
                    Err(syn::Error::new_spanned(
                        expr,
                        "unsupported field access in #[mocha_class] (expected `self.<field>` or `this.<field>`)",
                    ))
                }
            }
            Expr::Index(idx) => {
                let elem_kind = self
                    .resolve_array_elem_kind(&idx.expr)
                    .unwrap_or(ArrayElemKind::Ref);
                self.emit_expr(&idx.expr)?;
                self.emit_expr(&idx.index)?;
                let rt = crate::parse::runtime_crate();
                let load_insn = match elem_kind {
                    ArrayElemKind::Byte => quote!(#rt::mocha_bytecode::Instruction::Baload),
                    ArrayElemKind::Short => quote!(#rt::mocha_bytecode::Instruction::Saload),
                    ArrayElemKind::Char => quote!(#rt::mocha_bytecode::Instruction::Caload),
                    ArrayElemKind::Int => quote!(#rt::mocha_bytecode::Instruction::Iaload),
                    ArrayElemKind::Long => quote!(#rt::mocha_bytecode::Instruction::Laload),
                    ArrayElemKind::Float => quote!(#rt::mocha_bytecode::Instruction::Faload),
                    ArrayElemKind::Double => quote!(#rt::mocha_bytecode::Instruction::Daload),
                    ArrayElemKind::Ref => quote!(#rt::mocha_bytecode::Instruction::Aaload),
                };
                self.ops.push(quote! {
                    __code.emit(#rt::mocha_bytecode::Insn::Raw(#load_insn));
                });
                Ok(elem_kind.val_type())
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
            "construct" => {
                if args.len() < 2 {
                    return Err(syn::Error::new_spanned(
                        call,
                        "construct(class, desc, args...) expects at least 2 arguments",
                    ));
                }
                let class = &args[0];
                let desc = &args[1];
                self.ops.push(quote! {
                    __code.new_object(#class);
                    __code.dup();
                });
                for arg in &args[2..] {
                    self.emit_expr(arg)?;
                }
                self.ops.push(quote! {
                    __code.invoke_special(#class, "<init>", #desc);
                });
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
            _ => {
                for arg in &args {
                    self.emit_expr(arg)?;
                }
                let emit_ident = quote::format_ident!("__mocha_emit_{name}");
                self.ops.push(quote! {
                    let __last_java_kind = #emit_ident(&mut __code);
                });
                Ok(JvmValType::Dynamic)
            }
        }
    }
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
