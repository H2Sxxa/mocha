use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{BinOp, Expr, ExprBinary, ExprIf, ExprReturn, ExprWhile};

use super::Translator;
use crate::jvm::types::JvmValType;

impl<'a> Translator<'a> {
    pub(super) fn emit_if(&mut self, expr_if: &ExprIf) -> syn::Result<()> {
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

    pub(super) fn emit_while(&mut self, expr_while: &ExprWhile) -> syn::Result<()> {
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

    pub(super) fn emit_return(&mut self, expr_return: &ExprReturn) -> syn::Result<()> {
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

    pub(super) fn emit_return_for_type(&mut self, ty: JvmValType) {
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
}

fn is_null_ident(expr: &Expr) -> bool {
    matches!(expr, Expr::Path(path) if path.path.is_ident("null"))
}
