use quote::quote;
use syn::{BinOp, Expr, ExprAssign, ExprBinary, ExprBlock, ExprMacro, Pat, Stmt};

use super::{Binding, Translator};
use crate::jvm::{
    native_block::{NativeBlockInput, parse_return_types, rust_type_for_val},
    types::{ArrayElemKind, JvmValType, extract_array_elem_kind, parse_val_type},
};

impl<'a> Translator<'a> {
    pub(in crate::jvm) fn emit_stmts(&mut self, stmts: &[Stmt]) -> syn::Result<()> {
        for stmt in stmts {
            self.emit_stmt(stmt)?;
        }
        Ok(())
    }

    fn emit_stmt(&mut self, stmt: &Stmt) -> syn::Result<()> {
        match stmt {
            Stmt::Local(local) => {
                let (name, annotated_ty, annotated_syn_ty) = match &local.pat {
                    Pat::Ident(ident) => (ident.ident.to_string(), None, None),
                    Pat::Type(pat_type) => {
                        let Pat::Ident(ident) = pat_type.pat.as_ref() else {
                            return Err(syn::Error::new_spanned(
                                &pat_type.pat,
                                "#[mocha_jvm] `let` binding must be a simple identifier",
                            ));
                        };
                        (
                            ident.ident.to_string(),
                            Some(parse_val_type(&pat_type.ty)?),
                            Some(pat_type.ty.as_ref()),
                        )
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
                let init_array_elem = self.resolve_array_elem_kind(&init.expr);
                let inferred = self.emit_expr(&init.expr)?;
                let ty = annotated_ty.unwrap_or(inferred);
                let array_elem = match annotated_syn_ty {
                    Some(syn_ty) => extract_array_elem_kind(syn_ty)?.or(init_array_elem),
                    None => init_array_elem,
                };
                // B2: Automatically emit `checkcast` when a typed reference local is bound
                // from an untyped `Object` / `Array<Object>` / dynamic expression.
                if let Some(syn_ty) = annotated_syn_ty {
                    if ty == JvmValType::StringRef && inferred != JvmValType::StringRef {
                        self.ops.push(quote! { __code.check_cast("java/lang/String"); });
                    } else if ty == JvmValType::Ref
                        && array_elem.is_none()
                        && let syn::Type::Path(tp) = syn_ty
                    {
                        let is_untyped_obj = tp
                            .path
                            .get_ident()
                            .is_some_and(|id| id == "Object" || id == "Ref");
                        if !is_untyped_obj {
                            self.ops.push(quote! { __code.check_cast(#tp::CLASS_NAME); });
                        }
                    }
                }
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
                self.bindings.insert(
                    name,
                    Binding::JvmLocal {
                        slot,
                        ty,
                        array_elem,
                    },
                );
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

    pub(super) fn emit_expr_stmt(&mut self, expr: &Expr, has_semi: bool) -> syn::Result<()> {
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
            Some(Binding::JvmLocal { slot, ty, .. }) => Ok((*slot, *ty)),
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

    pub(super) fn emit_native_block(&mut self, mac: &syn::Macro) -> syn::Result<JvmValType> {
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
