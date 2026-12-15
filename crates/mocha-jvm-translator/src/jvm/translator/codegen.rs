use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};

use super::ir::{
    ArithOp, CmpOp, TirBuiltin, TirCastOp, TirCond, TirConst, TirExpr, TirExprKind, TirStmt,
    UnaryOp,
};
use crate::jvm::types::{ArrayElemKind, JvmValType};

#[derive(Clone, Copy, PartialEq, Eq)]
enum BranchSense {
    IfTrue,
    IfFalse,
}

impl BranchSense {
    fn invert(self) -> Self {
        match self {
            Self::IfTrue => Self::IfFalse,
            Self::IfFalse => Self::IfTrue,
        }
    }
}

struct LoopTargets {
    continue_label: syn::Ident,
    break_label: syn::Ident,
}

/// Stage 3: Pure bytecode emitter from Typed IR (`TirStmt`) to `CodeBuilder` tokens.
///
/// This stage performs no `syn::Expr` parsing, no scope lookups, and no type
/// inference—all of those are resolved in Stage 1 (`lower`) and Stage 2 (`typecheck`).
pub(super) struct Codegen {
    next_label_id: usize,
    loop_stack: Vec<LoopTargets>,
    ops: Vec<TokenStream2>,
}

impl Codegen {
    pub(super) fn new() -> Self {
        Self {
            next_label_id: 0,
            loop_stack: Vec::new(),
            ops: Vec::new(),
        }
    }

    pub(super) fn emit_stmts(&mut self, stmts: &[TirStmt]) {
        for stmt in stmts {
            self.emit_stmt(stmt);
        }
    }

    pub(super) fn into_ops(self) -> Vec<TokenStream2> {
        self.ops
    }

    fn fresh_label(&mut self) -> syn::Ident {
        let id = self.next_label_id;
        self.next_label_id += 1;
        format_ident!("__mocha_lbl_{id}")
    }

    fn emit_stmt(&mut self, stmt: &TirStmt) {
        match stmt {
            TirStmt::StoreLocal { slot, ty, value } => {
                self.emit_expr(value);
                let kind = ty.local_kind_tokens().expect("stored local is non-void");
                self.ops
                    .push(quote! { __code.store_local(#kind, #slot); });
            }
            TirStmt::ClassFieldSet {
                class_path,
                field,
                object,
                value,
            } => {
                self.emit_expr(object);
                self.emit_expr(value);
                self.ops.push(quote! {
                    let _ = #class_path::__mocha_set_field(#field, &mut __code);
                });
            }
            TirStmt::ArrayStore {
                elem_kind,
                array,
                index,
                value,
            } => {
                self.emit_expr(array);
                self.emit_expr(index);
                self.emit_expr(value);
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
            }
            TirStmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let false_label = self.fresh_label();
                self.ops
                    .push(quote! { let #false_label = __code.new_label(); });
                self.emit_branch(cond, BranchSense::IfFalse, &false_label);
                self.emit_stmts(then_body);
                if let Some(else_stmts) = else_body {
                    let end_label = self.fresh_label();
                    self.ops.push(quote! {
                        let #end_label = __code.new_label();
                        __code.goto(#end_label);
                        __code.place(#false_label);
                    });
                    self.emit_stmts(else_stmts);
                    self.ops.push(quote! { __code.place(#end_label); });
                } else {
                    self.ops.push(quote! { __code.place(#false_label); });
                }
            }
            TirStmt::While { cond, body, post } => {
                let loop_start = self.fresh_label();
                let loop_end = self.fresh_label();
                let continue_label = if post.is_empty() {
                    loop_start.clone()
                } else {
                    self.fresh_label()
                };

                self.ops.push(quote! {
                    let #loop_start = __code.new_label();
                    let #loop_end = __code.new_label();
                });
                if !post.is_empty() {
                    self.ops
                        .push(quote! { let #continue_label = __code.new_label(); });
                }

                self.ops.push(quote! { __code.place(#loop_start); });
                if !is_const_true_cond(cond) {
                    self.emit_branch(cond, BranchSense::IfFalse, &loop_end);
                }

                self.loop_stack.push(LoopTargets {
                    continue_label: continue_label.clone(),
                    break_label: loop_end.clone(),
                });
                self.emit_stmts(body);
                self.loop_stack.pop();

                if !post.is_empty() {
                    self.ops.push(quote! { __code.place(#continue_label); });
                    self.emit_stmts(post);
                }

                if post.is_empty() && stmts_terminate(body) {
                    self.ops.push(quote! { __code.place(#loop_end); });
                } else {
                    self.ops.push(quote! {
                        __code.goto(#loop_start);
                        __code.place(#loop_end);
                    });
                }
            }
            TirStmt::Break => {
                let target = &self
                    .loop_stack
                    .last()
                    .expect("typecheck ensures break is inside loop")
                    .break_label;
                self.ops.push(quote! { __code.goto(#target); });
            }
            TirStmt::Continue => {
                let target = &self
                    .loop_stack
                    .last()
                    .expect("typecheck ensures continue is inside loop")
                    .continue_label;
                self.ops.push(quote! { __code.goto(#target); });
            }
            TirStmt::Return { value, ty } => {
                if let Some(expr) = value {
                    self.emit_expr(expr);
                }
                self.emit_return_for_type(*ty);
            }
            TirStmt::Block(stmts) => self.emit_stmts(stmts),
            TirStmt::Println { arg } => {
                self.ops.push(quote! {
                    __code.get_static("java/lang/System", "out", "Ljava/io/PrintStream;");
                });
                match arg {
                    None => {
                        self.ops.push(quote! {
                            __code.invoke_virtual("java/io/PrintStream", "println", "()V");
                        });
                    }
                    Some(expr) => {
                        self.emit_expr(expr);
                        if expr.ty == JvmValType::Dynamic {
                            let rt = crate::parse::runtime_crate();
                            self.ops.push(quote! {
                                #rt::__private::emit_println_for_kind(&mut __code, __last_java_kind);
                            });
                        } else {
                            let desc = expr.ty.println_descriptor();
                            self.ops.push(quote! {
                                __code.invoke_virtual("java/io/PrintStream", "println", #desc);
                            });
                        }
                    }
                }
            }
            TirStmt::JvmRaw { code_ident, body } => {
                self.ops.push(quote! {{
                    let #code_ident = &mut __code;
                    #body
                }});
            }
            TirStmt::EvalAndDiscard { expr } => {
                self.emit_expr(expr);
                if expr.ty == JvmValType::Dynamic {
                    let rt = crate::parse::runtime_crate();
                    self.ops.push(quote! {
                        #rt::__private::emit_pop_for_kind(&mut __code, __last_java_kind);
                    });
                } else if matches!(expr.ty, JvmValType::Long | JvmValType::Double) {
                    let rt = crate::parse::runtime_crate();
                    self.ops
                        .push(quote! { __code.raw(#rt::mocha_bytecode::Instruction::Pop2); });
                } else if expr.ty != JvmValType::Void {
                    self.ops.push(quote! { __code.pop(); });
                }
            }
        }
    }

    fn emit_expr(&mut self, expr: &TirExpr) {
        match &expr.kind {
            TirExprKind::Const(c) => match c {
                TirConst::Int(v) => self.ops.push(quote! { __code.int(#v); }),
                TirConst::Long(v) => self.ops.push(quote! { __code.long(#v); }),
                TirConst::Float(v) => self.ops.push(quote! { __code.float(#v); }),
                TirConst::Double(v) => self.ops.push(quote! { __code.double(#v); }),
                TirConst::Str(s) => self.ops.push(quote! { __code.string(#s); }),
                TirConst::Null => {
                    let rt = crate::parse::runtime_crate();
                    self.ops.push(
                        quote! { __code.raw(#rt::mocha_bytecode::Instruction::Aconst_null); },
                    );
                }
            },
            TirExprKind::LoadThis => self.ops.push(quote! { __code.load_this(); }),
            TirExprKind::LoadArg(index) => self.ops.push(quote! { __code.load_arg(#index); }),
            TirExprKind::LoadLocal(slot) => {
                let kind = expr.ty.local_kind_tokens().expect("stored local is non-void");
                self.ops.push(quote! { __code.load_local(#kind, #slot); });
            }
            TirExprKind::RustConst(value) | TirExprKind::ExternalRustConst(value) => {
                match expr.ty {
                    JvmValType::StringRef => self.ops.push(quote! { __code.string(#value); }),
                    JvmValType::Int => self.ops.push(quote! { __code.int((#value) as i32); }),
                    JvmValType::Long => self.ops.push(quote! { __code.long((#value) as i64); }),
                    JvmValType::Float => self.ops.push(quote! { __code.float((#value) as f32); }),
                    JvmValType::Double => self.ops.push(quote! { __code.double((#value) as f64); }),
                    _ => unreachable!("typecheck validates rust const type"),
                }
            }
            TirExprKind::GetStatic {
                owner,
                name,
                descriptor,
            } => {
                self.ops.push(quote! {
                    let __desc = #descriptor;
                    __code.get_static(#owner, #name, &__desc);
                });
            }
            TirExprKind::StaticFieldGet { class_path, field } => {
                self.ops.push(quote! {
                    let __last_java_kind =
                        #class_path::__mocha_get_static_field(#field, &mut __code);
                });
            }
            TirExprKind::StaticFieldSet {
                class_path,
                field,
                value,
            } => {
                self.emit_expr(value);
                self.ops.push(quote! {
                    let _ = #class_path::__mocha_set_static_field(#field, &mut __code);
                });
            }
            TirExprKind::ClassFieldGet {
                class_path,
                field,
                object,
            } => {
                self.emit_expr(object);
                self.ops.push(quote! {
                    let __last_java_kind = #class_path::__mocha_get_field(#field, &mut __code);
                });
            }
            TirExprKind::ArrayLoad {
                elem_kind,
                array,
                index,
            } => {
                self.emit_expr(array);
                self.emit_expr(index);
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
            }
            TirExprKind::Unary { op, expr: inner } => {
                self.emit_expr(inner);
                match op {
                    UnaryOp::Neg => {
                        let insn = match inner.ty {
                            JvmValType::Int => quote! { __code.ineg(); },
                            JvmValType::Long => quote! { __code.lneg(); },
                            JvmValType::Float => quote! { __code.fneg(); },
                            JvmValType::Double => quote! { __code.dneg(); },
                            _ => unreachable!("typecheck validates unary neg"),
                        };
                        self.ops.push(insn);
                    }
                    UnaryOp::Not => {
                        self.ops.push(quote! {
                            __code.int(1);
                            __code.ixor();
                        });
                    }
                }
            }
            TirExprKind::Binary {
                op,
                op_ty,
                left,
                right,
            } => {
                self.emit_expr(left);
                self.emit_expr(right);
                let insn = match (op_ty, op) {
                    (JvmValType::Int, ArithOp::Add) => quote! { __code.iadd(); },
                    (JvmValType::Int, ArithOp::Sub) => quote! { __code.isub(); },
                    (JvmValType::Int, ArithOp::Mul) => quote! { __code.imul(); },
                    (JvmValType::Int, ArithOp::Div) => quote! { __code.idiv(); },
                    (JvmValType::Int, ArithOp::Rem) => quote! { __code.irem(); },
                    (JvmValType::Int, ArithOp::BitAnd) => quote! { __code.iand(); },
                    (JvmValType::Int, ArithOp::BitOr) => quote! { __code.ior(); },
                    (JvmValType::Int, ArithOp::BitXor) => quote! { __code.ixor(); },
                    (JvmValType::Int, ArithOp::Shl) => quote! { __code.ishl(); },
                    (JvmValType::Int, ArithOp::Shr) => quote! { __code.ishr(); },
                    (JvmValType::Long, ArithOp::Add) => quote! { __code.ladd(); },
                    (JvmValType::Long, ArithOp::Sub) => quote! { __code.lsub(); },
                    (JvmValType::Long, ArithOp::Mul) => quote! { __code.lmul(); },
                    (JvmValType::Long, ArithOp::Div) => quote! { __code.ldiv(); },
                    (JvmValType::Long, ArithOp::Rem) => quote! { __code.lrem(); },
                    (JvmValType::Long, ArithOp::BitAnd) => quote! { __code.land(); },
                    (JvmValType::Long, ArithOp::BitOr) => quote! { __code.lor(); },
                    (JvmValType::Long, ArithOp::BitXor) => quote! { __code.lxor(); },
                    (JvmValType::Long, ArithOp::Shl) => quote! { __code.lshl(); },
                    (JvmValType::Long, ArithOp::Shr) => quote! { __code.lshr(); },
                    (JvmValType::Float, ArithOp::Add) => quote! { __code.fadd(); },
                    (JvmValType::Float, ArithOp::Sub) => quote! { __code.fsub(); },
                    (JvmValType::Float, ArithOp::Mul) => quote! { __code.fmul(); },
                    (JvmValType::Float, ArithOp::Div) => quote! { __code.fdiv(); },
                    (JvmValType::Double, ArithOp::Add) => quote! { __code.dadd(); },
                    (JvmValType::Double, ArithOp::Sub) => quote! { __code.dsub(); },
                    (JvmValType::Double, ArithOp::Mul) => quote! { __code.dmul(); },
                    (JvmValType::Double, ArithOp::Div) => quote! { __code.ddiv(); },
                    _ => unreachable!("typecheck validates binary op"),
                };
                self.ops.push(insn);
            }
            TirExprKind::Cast { expr: inner, cast_op } => {
                self.emit_expr(inner);
                let op = match cast_op {
                    TirCastOp::Noop => None,
                    TirCastOp::I2b => Some(quote! { __code.i2b(); }),
                    TirCastOp::I2s => Some(quote! { __code.i2s(); }),
                    TirCastOp::I2c => Some(quote! { __code.i2c(); }),
                    TirCastOp::I2l => Some(quote! { __code.i2l(); }),
                    TirCastOp::I2f => Some(quote! { __code.i2f(); }),
                    TirCastOp::I2d => Some(quote! { __code.i2d(); }),
                    TirCastOp::L2i => Some(quote! { __code.l2i(); }),
                    TirCastOp::L2f => Some(quote! { __code.l2f(); }),
                    TirCastOp::L2d => Some(quote! { __code.l2d(); }),
                    TirCastOp::F2i => Some(quote! { __code.f2i(); }),
                    TirCastOp::F2l => Some(quote! { __code.f2l(); }),
                    TirCastOp::F2d => Some(quote! { __code.f2d(); }),
                    TirCastOp::D2i => Some(quote! { __code.d2i(); }),
                    TirCastOp::D2l => Some(quote! { __code.d2l(); }),
                    TirCastOp::D2f => Some(quote! { __code.d2f(); }),
                    TirCastOp::CheckCastExpr(class) => Some(quote! { __code.check_cast(#class); }),
                };
                if let Some(op) = op {
                    self.ops.push(op);
                }
            }
            TirExprKind::MaterializeBool(cond) => {
                let false_label = self.fresh_label();
                let end_label = self.fresh_label();
                self.ops.push(quote! {
                    let #false_label = __code.new_label();
                    let #end_label = __code.new_label();
                });
                self.emit_branch(cond, BranchSense::IfFalse, &false_label);
                self.ops.push(quote! {
                    __code.int(1);
                    __code.goto(#end_label);
                    __code.place(#false_label);
                    __code.int(0);
                    __code.place(#end_label);
                });
            }
            TirExprKind::IfExpr {
                cond,
                then_expr,
                else_expr,
            } => {
                let false_label = self.fresh_label();
                let end_label = self.fresh_label();
                self.ops.push(quote! {
                    let #false_label = __code.new_label();
                    let #end_label = __code.new_label();
                });
                self.emit_branch(cond, BranchSense::IfFalse, &false_label);
                self.emit_expr(then_expr);
                self.ops.push(quote! {
                    __code.goto(#end_label);
                    __code.place(#false_label);
                });
                self.emit_expr(else_expr);
                self.ops.push(quote! { __code.place(#end_label); });
            }
            TirExprKind::SiblingCall {
                owner,
                name,
                descriptor,
                args,
            } => {
                for arg in args {
                    self.emit_expr(arg);
                }
                self.ops
                    .push(quote! { __code.invoke_static(#owner, #name, #descriptor); });
            }
            TirExprKind::ConstructorCall {
                class,
                descriptor,
                args,
            } => {
                self.ops.push(quote! {
                    let __ctor_desc: ::std::string::String = #descriptor;
                    __code.new_object(#class::CLASS_NAME);
                    __code.dup();
                });
                for arg in args {
                    self.emit_expr(arg);
                }
                self.ops.push(quote! {
                    __code.invoke_special(#class::CLASS_NAME, "<init>", &__ctor_desc);
                });
            }
            TirExprKind::DynamicEmitCall { emit_path, args } => {
                for arg in args {
                    self.emit_expr(arg);
                }
                self.ops.push(quote! {
                    let __last_java_kind = #emit_path(&mut __code);
                });
            }
            TirExprKind::Builtin(builtin) => self.emit_builtin(builtin),
            TirExprKind::NativeInvoke {
                captures,
                invoke_op,
            } => {
                for capture in captures {
                    self.emit_expr(capture);
                }
                self.ops.push(invoke_op.clone());
            }
            TirExprKind::JvmRaw { code_ident, body } => {
                self.ops.push(quote! {{
                    let #code_ident = &mut __code;
                    #body
                }});
            }
        }
    }

    fn emit_builtin(&mut self, builtin: &TirBuiltin) {
        match builtin {
            TirBuiltin::GetStatic { owner, field, desc } => {
                self.ops
                    .push(quote! { __code.get_static(#owner, #field, #desc); });
            }
            TirBuiltin::PutStatic {
                owner,
                field,
                desc,
                value,
            } => {
                self.emit_expr(value);
                self.ops
                    .push(quote! { __code.put_static(#owner, #field, #desc); });
            }
            TirBuiltin::GetField {
                obj,
                owner,
                field,
                desc,
            } => {
                self.emit_expr(obj);
                self.ops
                    .push(quote! { __code.get_field(#owner, #field, #desc); });
            }
            TirBuiltin::PutField {
                obj,
                owner,
                field,
                desc,
                value,
            } => {
                self.emit_expr(obj);
                self.emit_expr(value);
                self.ops
                    .push(quote! { __code.put_field(#owner, #field, #desc); });
            }
            TirBuiltin::NewObject { class } => {
                self.ops.push(quote! { __code.new_object(#class); });
            }
            TirBuiltin::Construct { class, desc, args } => {
                self.ops.push(quote! {
                    __code.new_object(#class);
                    __code.dup();
                });
                for arg in args {
                    self.emit_expr(arg);
                }
                self.ops
                    .push(quote! { __code.invoke_special(#class, "<init>", #desc); });
            }
            TirBuiltin::CheckCast { value, class } => {
                self.emit_expr(value);
                self.ops.push(quote! { __code.check_cast(#class); });
            }
            TirBuiltin::InstanceOf { value, class } => {
                self.emit_expr(value);
                self.ops.push(quote! { __code.instance_of(#class); });
            }
        }
    }

    fn emit_branch(&mut self, cond: &TirCond, sense: BranchSense, target: &syn::Ident) {
        let rt = crate::parse::runtime_crate();
        match cond {
            TirCond::Not(inner) => self.emit_branch(inner, sense.invert(), target),
            TirCond::And(left, right) => match sense {
                BranchSense::IfFalse => {
                    self.emit_branch(left, BranchSense::IfFalse, target);
                    self.emit_branch(right, BranchSense::IfFalse, target);
                }
                BranchSense::IfTrue => {
                    let skip = self.fresh_label();
                    self.ops.push(quote! { let #skip = __code.new_label(); });
                    self.emit_branch(left, BranchSense::IfFalse, &skip);
                    self.emit_branch(right, BranchSense::IfTrue, target);
                    self.ops.push(quote! { __code.place(#skip); });
                }
            },
            TirCond::Or(left, right) => match sense {
                BranchSense::IfFalse => {
                    let short_true = self.fresh_label();
                    self.ops
                        .push(quote! { let #short_true = __code.new_label(); });
                    self.emit_branch(left, BranchSense::IfTrue, &short_true);
                    self.emit_branch(right, BranchSense::IfFalse, target);
                    self.ops.push(quote! { __code.place(#short_true); });
                }
                BranchSense::IfTrue => {
                    self.emit_branch(left, BranchSense::IfTrue, target);
                    self.emit_branch(right, BranchSense::IfTrue, target);
                }
            },
            TirCond::Cmp {
                op,
                cmp_ty,
                left,
                right,
            } => {
                self.emit_expr(left);
                self.emit_expr(right);
                match cmp_ty {
                    JvmValType::Long => self.ops.push(quote! { __code.lcmp(); }),
                    JvmValType::Float => self.ops.push(quote! { __code.fcmpl(); }),
                    JvmValType::Double => self.ops.push(quote! { __code.dcmpl(); }),
                    _ => {}
                }
                let branch_op = comparison_branch_op(*op, *cmp_ty, sense, &rt);
                self.ops
                    .push(quote! { __code.branch(#branch_op, #target); });
            }
            TirCond::Truth(expr) => {
                self.emit_expr(expr);
                let branch_op = match sense {
                    BranchSense::IfFalse => quote!(#rt::mocha_bytecode::BranchOp::Eq),
                    BranchSense::IfTrue => quote!(#rt::mocha_bytecode::BranchOp::Ne),
                };
                self.ops
                    .push(quote! { __code.branch(#branch_op, #target); });
            }
        }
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
}

fn is_const_true_cond(cond: &TirCond) -> bool {
    matches!(
        cond,
        TirCond::Truth(expr)
            if matches!(expr.kind, TirExprKind::Const(TirConst::Int(value)) if value != 0)
    )
}

fn stmts_terminate(stmts: &[TirStmt]) -> bool {
    matches!(stmts.last(), Some(stmt) if stmt_terminates(stmt))
}

fn stmt_terminates(stmt: &TirStmt) -> bool {
    match stmt {
        TirStmt::Break | TirStmt::Continue | TirStmt::Return { .. } => true,
        TirStmt::Block(stmts) => stmts_terminate(stmts),
        TirStmt::If {
            then_body,
            else_body: Some(else_body),
            ..
        } => stmts_terminate(then_body) && stmts_terminate(else_body),
        _ => false,
    }
}

fn comparison_branch_op(
    op: CmpOp,
    cmp_ty: JvmValType,
    sense: BranchSense,
    rt: &TokenStream2,
) -> TokenStream2 {
    if matches!(
        cmp_ty,
        JvmValType::Long | JvmValType::Float | JvmValType::Double
    ) {
        return match (op, sense) {
            (CmpOp::Eq, BranchSense::IfTrue) | (CmpOp::Ne, BranchSense::IfFalse) => {
                quote!(#rt::mocha_bytecode::BranchOp::Eq)
            }
            (CmpOp::Eq, BranchSense::IfFalse) | (CmpOp::Ne, BranchSense::IfTrue) => {
                quote!(#rt::mocha_bytecode::BranchOp::Ne)
            }
            (CmpOp::Lt, BranchSense::IfTrue) | (CmpOp::Ge, BranchSense::IfFalse) => {
                quote!(#rt::mocha_bytecode::BranchOp::Lt)
            }
            (CmpOp::Lt, BranchSense::IfFalse) | (CmpOp::Ge, BranchSense::IfTrue) => {
                quote!(#rt::mocha_bytecode::BranchOp::Ge)
            }
            (CmpOp::Le, BranchSense::IfTrue) | (CmpOp::Gt, BranchSense::IfFalse) => {
                quote!(#rt::mocha_bytecode::BranchOp::Le)
            }
            (CmpOp::Le, BranchSense::IfFalse) | (CmpOp::Gt, BranchSense::IfTrue) => {
                quote!(#rt::mocha_bytecode::BranchOp::Gt)
            }
        };
    }

    if matches!(cmp_ty, JvmValType::Ref | JvmValType::StringRef) {
        return match (op, sense) {
            (CmpOp::Eq, BranchSense::IfTrue) | (CmpOp::Ne, BranchSense::IfFalse) => {
                quote!(#rt::mocha_bytecode::BranchOp::ACmpEq)
            }
            (CmpOp::Eq, BranchSense::IfFalse) | (CmpOp::Ne, BranchSense::IfTrue) => {
                quote!(#rt::mocha_bytecode::BranchOp::ACmpNe)
            }
            _ => unreachable!("typecheck validates reference comparisons"),
        };
    }

    match (op, sense) {
        (CmpOp::Eq, BranchSense::IfTrue) | (CmpOp::Ne, BranchSense::IfFalse) => {
            quote!(#rt::mocha_bytecode::BranchOp::ICmpEq)
        }
        (CmpOp::Eq, BranchSense::IfFalse) | (CmpOp::Ne, BranchSense::IfTrue) => {
            quote!(#rt::mocha_bytecode::BranchOp::ICmpNe)
        }
        (CmpOp::Lt, BranchSense::IfTrue) | (CmpOp::Ge, BranchSense::IfFalse) => {
            quote!(#rt::mocha_bytecode::BranchOp::ICmpLt)
        }
        (CmpOp::Lt, BranchSense::IfFalse) | (CmpOp::Ge, BranchSense::IfTrue) => {
            quote!(#rt::mocha_bytecode::BranchOp::ICmpGe)
        }
        (CmpOp::Le, BranchSense::IfTrue) | (CmpOp::Gt, BranchSense::IfFalse) => {
            quote!(#rt::mocha_bytecode::BranchOp::ICmpLe)
        }
        (CmpOp::Le, BranchSense::IfFalse) | (CmpOp::Gt, BranchSense::IfTrue) => {
            quote!(#rt::mocha_bytecode::BranchOp::ICmpGt)
        }
    }
}
