use quote::quote;
use syn::{
    BinOp, Expr, ExprBinary, ExprCast, ExprLit, ExprMacro, ExprParen, ExprPath, ExprUnary, Lit,
    UnOp,
};

use super::{Binding, Translator};
use crate::jvm::types::{ArrayElemKind, JvmValType, parse_val_type};

impl<'a> Translator<'a> {
    pub(super) fn emit_expr(&mut self, expr: &Expr) -> syn::Result<JvmValType> {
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
                        Some(Binding::JvmArg { index, ty, .. }) => {
                            self.ops.push(quote! { __code.load_arg(#index); });
                            Ok(ty)
                        }
                        Some(Binding::JvmLocal { slot, ty, .. }) => {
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
}
