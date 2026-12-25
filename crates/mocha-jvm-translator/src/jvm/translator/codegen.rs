use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};

use super::ir::{
    ArithOp, CmpOp, TirBuiltin, TirCastOp, TirCond, TirConst, TirExpr, TirExprKind, TirNarrow,
    TirStmt, UnaryOp,
};
use crate::jvm::types::{ArrayElemKind, JvmValType};

mod try_catch;

use try_catch::FinallyTarget;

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

#[derive(Clone)]
struct LoopTargets {
    continue_label: syn::Ident,
    break_label: syn::Ident,
    finally_depth: usize,
}

/// Stage 3: Pure bytecode emitter from Typed IR (`TirStmt`) to `CodeBuilder` tokens.
///
/// This stage performs no `syn::Expr` parsing, no scope lookups, and no type
/// inference—all of those are resolved in Stage 1 (`lower`) and Stage 2 (`typecheck`).
pub(super) struct Codegen {
    next_label_id: usize,
    next_kind_id: usize,
    loop_stack: Vec<LoopTargets>,
    finally_stack: Vec<FinallyTarget>,
    ops: Vec<TokenStream2>,
}

impl Codegen {
    pub(super) fn new() -> Self {
        Self {
            next_label_id: 0,
            next_kind_id: 0,
            loop_stack: Vec::new(),
            finally_stack: Vec::new(),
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

    fn fresh_temp(&mut self, prefix: &str) -> syn::Ident {
        let id = self.next_kind_id;
        self.next_kind_id += 1;
        format_ident!("__mocha_{prefix}_{id}")
    }

    fn fresh_kind(&mut self) -> syn::Ident {
        self.fresh_temp("kind")
    }

    fn emit_stmt(&mut self, stmt: &TirStmt) {
        match stmt {
            TirStmt::StoreLocal { slot, ty, value } => {
                let storage_kind = ty.java_value_kind_tokens();
                self.emit_expr(value, Some(&storage_kind));
                let kind = ty.local_kind_tokens().expect("stored local is non-void");
                self.ops.push(quote! { __code.store_local(#kind, #slot); });
            }
            TirStmt::ClassFieldSet {
                class_path,
                field,
                object,
                value,
            } => {
                let target_kind = quote!(#class_path::__mocha_field_kind(#field));
                self.emit_expr(object, None);
                self.emit_expr(value, Some(&target_kind));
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
                let dynamic = (*elem_kind == ArrayElemKind::Dynamic)
                    .then(|| self.dynamic_array_kind_locals(array));
                self.emit_expr(array, None);
                self.emit_expr(index, None);
                if let Some((descriptor, elem_value_kind)) = &dynamic {
                    let hint = quote!(#elem_value_kind);
                    self.emit_expr(value, Some(&hint));
                    self.emit_array_insn_for_descriptor(descriptor, false);
                    return;
                }
                self.emit_expr(value, None);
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
                    ArrayElemKind::Dynamic => unreachable!("handled above"),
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
                    finally_depth: self.finally_stack.len(),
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
                let target = self
                    .loop_stack
                    .last()
                    .cloned()
                    .expect("typecheck ensures break is inside loop");
                self.emit_break_transfer(&target);
            }
            TirStmt::Continue => {
                let target = self
                    .loop_stack
                    .last()
                    .cloned()
                    .expect("typecheck ensures continue is inside loop");
                self.emit_continue_transfer(&target);
            }
            TirStmt::Return { value, ty } => {
                if let Some(frame) = self.finally_stack.last().cloned() {
                    self.emit_return_via_frame(&frame, value.as_ref(), *ty);
                } else {
                    if let Some(expr) = value {
                        let hint = (*ty != JvmValType::Void && *ty != JvmValType::Dynamic)
                            .then(|| ty.java_value_kind_tokens());
                        self.emit_expr(expr, hint.as_ref());
                    }
                    self.emit_return_for_type(*ty);
                }
            }
            TirStmt::Try {
                body,
                catches,
                finally,
            } => {
                self.emit_try(body, catches, finally.as_ref());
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
                        let kind = self.emit_expr(expr, None);
                        if expr.ty == JvmValType::Dynamic {
                            let rt = crate::parse::runtime_crate();
                            self.ops.push(quote! {
                                #rt::__private::emit_println_for_kind(&mut __code, #kind);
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
                let kind = self.emit_expr(expr, None);
                if expr.ty == JvmValType::Dynamic {
                    let rt = crate::parse::runtime_crate();
                    self.ops.push(quote! {
                        #rt::__private::emit_pop_for_kind(&mut __code, #kind);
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

    fn is_auto_int(expr: &TirExpr) -> bool {
        matches!(&expr.kind, TirExprKind::Const(TirConst::AutoInt(_)))
    }

    fn kind_of(&self, expr: &TirExpr) -> TokenStream2 {
        let rt = crate::parse::runtime_crate();
        if expr.ty != JvmValType::Dynamic && !Self::is_auto_int(expr) {
            return expr.ty.java_value_kind_tokens();
        }
        match &expr.kind {
            TirExprKind::Const(TirConst::AutoInt(_)) => {
                quote!(#rt::__private::JavaValueKind::Int)
            }
            TirExprKind::ClassFieldGet {
                class_path, field, ..
            } => quote!(#class_path::__mocha_field_kind(#field)),
            TirExprKind::StaticFieldGet { class_path, field } => {
                quote!(#class_path::__mocha_static_field_kind(#field))
            }
            TirExprKind::DynamicEmitCall { kind_path, .. } => kind_path.clone(),
            TirExprKind::Binary { left, right, .. } => {
                if Self::is_auto_int(left) {
                    self.kind_of(right)
                } else {
                    self.kind_of(left)
                }
            }
            TirExprKind::Unary {
                op: UnaryOp::Neg,
                expr: inner,
            } => self.kind_of(inner),
            TirExprKind::Unary {
                op: UnaryOp::Not, ..
            } => quote!(#rt::__private::JavaValueKind::Int),
            TirExprKind::IfExpr {
                then_expr,
                else_expr,
                ..
            } => {
                if Self::is_auto_int(then_expr) {
                    self.kind_of(else_expr)
                } else {
                    self.kind_of(then_expr)
                }
            }
            _ => expr.ty.java_value_kind_tokens(),
        }
    }

    fn emit_binary_operands(
        &mut self,
        left: &TirExpr,
        right: &TirExpr,
    ) -> (TokenStream2, TokenStream2) {
        let left_auto = Self::is_auto_int(left);
        let right_auto = Self::is_auto_int(right);
        if left_auto && !right_auto {
            let right_hint = self.kind_of(right);
            let left_kind = self.emit_expr(left, Some(&right_hint));
            let right_kind = self.emit_expr(right, None);
            (left_kind, right_kind)
        } else if right_auto && !left_auto {
            let left_kind = self.emit_expr(left, None);
            let right_kind = self.emit_expr(right, Some(&left_kind));
            (left_kind, right_kind)
        } else {
            let left_kind = self.emit_expr(left, None);
            let right_kind = self.emit_expr(right, None);
            (left_kind, right_kind)
        }
    }

    fn emit_dynamic_arith(
        &mut self,
        op: ArithOp,
        left_kind: &TokenStream2,
        right_kind: &TokenStream2,
    ) -> TokenStream2 {
        let rt = crate::parse::runtime_crate();
        let int = quote!(#rt::__private::JavaValueKind::Int);
        let long = quote!(#rt::__private::JavaValueKind::Long);
        let float = quote!(#rt::__private::JavaValueKind::Float);
        let double = quote!(#rt::__private::JavaValueKind::Double);
        let mut arms = Vec::new();
        let mut pair = |kind: &TokenStream2, insn: TokenStream2| {
            arms.push(quote! { (#kind, #kind) => { #insn #kind } });
        };
        match op {
            ArithOp::Add => {
                pair(&int, quote! { __code.iadd(); });
                pair(&long, quote! { __code.ladd(); });
                pair(&float, quote! { __code.fadd(); });
                pair(&double, quote! { __code.dadd(); });
            }
            ArithOp::Sub => {
                pair(&int, quote! { __code.isub(); });
                pair(&long, quote! { __code.lsub(); });
                pair(&float, quote! { __code.fsub(); });
                pair(&double, quote! { __code.dsub(); });
            }
            ArithOp::Mul => {
                pair(&int, quote! { __code.imul(); });
                pair(&long, quote! { __code.lmul(); });
                pair(&float, quote! { __code.fmul(); });
                pair(&double, quote! { __code.dmul(); });
            }
            ArithOp::Div => {
                pair(&int, quote! { __code.idiv(); });
                pair(&long, quote! { __code.ldiv(); });
                pair(&float, quote! { __code.fdiv(); });
                pair(&double, quote! { __code.ddiv(); });
            }
            ArithOp::Rem => {
                pair(&int, quote! { __code.irem(); });
                pair(&long, quote! { __code.lrem(); });
            }
            ArithOp::BitAnd => {
                pair(&int, quote! { __code.iand(); });
                pair(&long, quote! { __code.land(); });
            }
            ArithOp::BitOr => {
                pair(&int, quote! { __code.ior(); });
                pair(&long, quote! { __code.lor(); });
            }
            ArithOp::BitXor => {
                pair(&int, quote! { __code.ixor(); });
                pair(&long, quote! { __code.lxor(); });
            }
            ArithOp::Shl | ArithOp::Shr => {
                let (int_insn, long_insn) = if op == ArithOp::Shl {
                    (quote! { __code.ishl(); }, quote! { __code.lshl(); })
                } else {
                    (quote! { __code.ishr(); }, quote! { __code.lshr(); })
                };
                arms.push(quote! { (#int, #int) => { #int_insn #int } });
                arms.push(quote! { (#int, #long) => { __code.l2i(); #int_insn #int } });
                arms.push(quote! { (#long, #int) => { #long_insn #long } });
                arms.push(quote! { (#long, #long) => { __code.l2i(); #long_insn #long } });
            }
        }
        let fallback = quote! {
            (left, right) => panic!(
                "unsupported dynamic arithmetic operands {:?} and {:?}",
                left,
                right
            )
        };
        let result = self.fresh_kind();
        self.ops.push(quote! {
            let #result = match (#left_kind, #right_kind) {
                #(#arms),*,
                #fallback
            };
        });
        quote!(#result)
    }

    fn emit_dynamic_cmp(
        &mut self,
        op: CmpOp,
        sense: BranchSense,
        left_kind: &TokenStream2,
        right_kind: &TokenStream2,
        target: &syn::Ident,
    ) {
        let rt = crate::parse::runtime_crate();
        let int = quote!(#rt::__private::JavaValueKind::Int);
        let long = quote!(#rt::__private::JavaValueKind::Long);
        let float = quote!(#rt::__private::JavaValueKind::Float);
        let double = quote!(#rt::__private::JavaValueKind::Double);
        let string = quote!(#rt::__private::JavaValueKind::String);
        let object = quote!(#rt::__private::JavaValueKind::Object);
        let icmp = comparison_branch_op(op, JvmValType::Int, sense, &rt);
        let single = comparison_branch_op(op, JvmValType::Long, sense, &rt);
        let mut arms = vec![
            quote! { (#int, #int) => { __code.branch(#icmp, #target); } },
            quote! { (#long, #long) => { __code.lcmp(); __code.branch(#single, #target); } },
            quote! { (#float, #float) => { __code.fcmpl(); __code.branch(#single, #target); } },
            quote! { (#double, #double) => { __code.dcmpl(); __code.branch(#single, #target); } },
        ];
        if matches!(op, CmpOp::Eq | CmpOp::Ne) {
            let acmp = comparison_branch_op(op, JvmValType::Ref, sense, &rt);
            arms.push(quote! { (#string, #string) => { __code.branch(#acmp, #target); } });
            arms.push(quote! { (#string, #object) => { __code.branch(#acmp, #target); } });
            arms.push(quote! { (#object, #string) => { __code.branch(#acmp, #target); } });
            arms.push(quote! { (#object, #object) => { __code.branch(#acmp, #target); } });
        }
        arms.push(quote! {
            (left, right) => panic!(
                "unsupported dynamic comparison operands {:?} and {:?}",
                left,
                right
            )
        });
        self.ops.push(quote! {
            let _ = match (#left_kind, #right_kind) {
                #(#arms),*
            };
        });
    }

    fn array_descriptor_of(&self, expr: &TirExpr) -> TokenStream2 {
        match &expr.kind {
            TirExprKind::ClassFieldGet {
                class_path, field, ..
            } => quote!(#class_path::__mocha_field_descriptor(#field)),
            TirExprKind::StaticFieldGet { class_path, field } => {
                quote!(#class_path::__mocha_static_field_descriptor(#field))
            }
            TirExprKind::DynamicEmitCall {
                descriptor_path, ..
            } => descriptor_path.clone(),
            TirExprKind::IfExpr { then_expr, .. } => self.array_descriptor_of(then_expr),
            _ => quote!({ panic!("cannot determine descriptor for dynamic array expression") }),
        }
    }

    fn dynamic_array_kind_locals(&mut self, array: &TirExpr) -> (syn::Ident, syn::Ident) {
        let rt = crate::parse::runtime_crate();
        let descriptor = self.fresh_temp("array_desc");
        let elem_kind = self.fresh_temp("array_kind");
        let descriptor_expr = self.array_descriptor_of(array);
        let int = quote!(#rt::__private::JavaValueKind::Int);
        let long = quote!(#rt::__private::JavaValueKind::Long);
        let float = quote!(#rt::__private::JavaValueKind::Float);
        let double = quote!(#rt::__private::JavaValueKind::Double);
        let object = quote!(#rt::__private::JavaValueKind::Object);
        self.ops.push(quote! {
            let #descriptor = #descriptor_expr;
            let #elem_kind = match #descriptor.as_str() {
                "[Z" | "[B" | "[S" | "[C" | "[I" => #int,
                "[J" => #long,
                "[F" => #float,
                "[D" => #double,
                desc if desc.starts_with("[L") || desc.starts_with("[[") => #object,
                other => panic!("unsupported array descriptor `{other}`"),
            };
        });
        (descriptor, elem_kind)
    }

    fn emit_array_insn_for_descriptor(&mut self, descriptor: &syn::Ident, load: bool) {
        let rt = crate::parse::runtime_crate();
        let emit = |insn: TokenStream2| {
            quote! {{
                __code.emit(#rt::mocha_bytecode::Insn::Raw(#insn));
            }}
        };
        let byte = emit(if load {
            quote!(#rt::mocha_bytecode::Instruction::Baload)
        } else {
            quote!(#rt::mocha_bytecode::Instruction::Bastore)
        });
        let short = emit(if load {
            quote!(#rt::mocha_bytecode::Instruction::Saload)
        } else {
            quote!(#rt::mocha_bytecode::Instruction::Sastore)
        });
        let char_ = emit(if load {
            quote!(#rt::mocha_bytecode::Instruction::Caload)
        } else {
            quote!(#rt::mocha_bytecode::Instruction::Castore)
        });
        let int = emit(if load {
            quote!(#rt::mocha_bytecode::Instruction::Iaload)
        } else {
            quote!(#rt::mocha_bytecode::Instruction::Iastore)
        });
        let long = emit(if load {
            quote!(#rt::mocha_bytecode::Instruction::Laload)
        } else {
            quote!(#rt::mocha_bytecode::Instruction::Lastore)
        });
        let float = emit(if load {
            quote!(#rt::mocha_bytecode::Instruction::Faload)
        } else {
            quote!(#rt::mocha_bytecode::Instruction::Fastore)
        });
        let double = emit(if load {
            quote!(#rt::mocha_bytecode::Instruction::Daload)
        } else {
            quote!(#rt::mocha_bytecode::Instruction::Dastore)
        });
        let object = emit(if load {
            quote!(#rt::mocha_bytecode::Instruction::Aaload)
        } else {
            quote!(#rt::mocha_bytecode::Instruction::Aastore)
        });
        self.ops.push(quote! {
            let _ = match #descriptor.as_str() {
                "[Z" | "[B" => #byte,
                "[S" => #short,
                "[C" => #char_,
                "[I" => #int,
                "[J" => #long,
                "[F" => #float,
                "[D" => #double,
                desc if desc.starts_with("[L") || desc.starts_with("[[") => #object,
                other => panic!("unsupported array descriptor `{other}`"),
            };
        });
    }

    fn emit_expr(&mut self, expr: &TirExpr, hint: Option<&TokenStream2>) -> TokenStream2 {
        let rt = crate::parse::runtime_crate();
        match &expr.kind {
            TirExprKind::Const(c) => match c {
                TirConst::Int(v) => {
                    self.ops.push(quote! { __code.int(#v); });
                    quote!(#rt::__private::JavaValueKind::Int)
                }
                TirConst::AutoInt(v) => {
                    let int_value = i32::try_from(*v).expect("AutoInt fits i32");
                    let value = *v;
                    match hint {
                        Some(hint_kind) => {
                            let kind = self.fresh_kind();
                            self.ops.push(quote! {
                                let #kind = #hint_kind;
                                match #kind {
                                    #rt::__private::JavaValueKind::Long => {
                                        __code.long(#value);
                                    }
                                    #rt::__private::JavaValueKind::Int => {
                                        __code.int(#int_value);
                                    }
                                    other => panic!(
                                        "unsuffixed integer literal `{}` cannot match JVM kind {:?}",
                                        #value, other
                                    ),
                                }
                            });
                            quote!(#kind)
                        }
                        None => {
                            self.ops.push(quote! { __code.int(#int_value); });
                            quote!(#rt::__private::JavaValueKind::Int)
                        }
                    }
                }
                TirConst::Long(v) => {
                    self.ops.push(quote! { __code.long(#v); });
                    quote!(#rt::__private::JavaValueKind::Long)
                }
                TirConst::Float(v) => {
                    self.ops.push(quote! { __code.float(#v); });
                    quote!(#rt::__private::JavaValueKind::Float)
                }
                TirConst::Double(v) => {
                    self.ops.push(quote! { __code.double(#v); });
                    quote!(#rt::__private::JavaValueKind::Double)
                }
                TirConst::Str(s) => {
                    self.ops.push(quote! { __code.string(#s); });
                    quote!(#rt::__private::JavaValueKind::String)
                }
                TirConst::Null => {
                    self.ops.push(
                        quote! { __code.raw(#rt::mocha_bytecode::Instruction::Aconst_null); },
                    );
                    quote!(#rt::__private::JavaValueKind::Object)
                }
            },
            TirExprKind::LoadThis => {
                self.ops.push(quote! { __code.load_this(); });
                expr.ty.java_value_kind_tokens()
            }
            TirExprKind::LoadArg(index) => {
                self.ops.push(quote! { __code.load_arg(#index); });
                expr.ty.java_value_kind_tokens()
            }
            TirExprKind::LoadLocal(slot) => {
                let kind = expr
                    .ty
                    .local_kind_tokens()
                    .expect("stored local is non-void");
                self.ops.push(quote! { __code.load_local(#kind, #slot); });
                expr.ty.java_value_kind_tokens()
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
                expr.ty.java_value_kind_tokens()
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
                expr.ty.java_value_kind_tokens()
            }
            TirExprKind::StaticFieldGet { class_path, field } => {
                let kind = self.fresh_kind();
                self.ops.push(quote! {
                    let #kind = #class_path::__mocha_get_static_field(#field, &mut __code);
                });
                quote!(#kind)
            }
            TirExprKind::StaticFieldSet {
                class_path,
                field,
                value,
            } => {
                let target_kind = quote!(#class_path::__mocha_static_field_kind(#field));
                self.emit_expr(value, Some(&target_kind));
                self.ops.push(quote! {
                    let _ = #class_path::__mocha_set_static_field(#field, &mut __code);
                });
                expr.ty.java_value_kind_tokens()
            }
            TirExprKind::ClassFieldGet {
                class_path,
                field,
                object,
            } => {
                self.emit_expr(object, None);
                let kind = self.fresh_kind();
                self.ops.push(quote! {
                    let #kind = #class_path::__mocha_get_field(#field, &mut __code);
                });
                quote!(#kind)
            }
            TirExprKind::ArrayLoad {
                elem_kind,
                array,
                index,
            } => {
                let dynamic = (*elem_kind == ArrayElemKind::Dynamic)
                    .then(|| self.dynamic_array_kind_locals(array));
                self.emit_expr(array, None);
                self.emit_expr(index, None);
                if let Some((descriptor, elem_value_kind)) = dynamic {
                    self.emit_array_insn_for_descriptor(&descriptor, true);
                    return quote!(#elem_value_kind);
                }
                let load_insn = match elem_kind {
                    ArrayElemKind::Byte => quote!(#rt::mocha_bytecode::Instruction::Baload),
                    ArrayElemKind::Short => quote!(#rt::mocha_bytecode::Instruction::Saload),
                    ArrayElemKind::Char => quote!(#rt::mocha_bytecode::Instruction::Caload),
                    ArrayElemKind::Int => quote!(#rt::mocha_bytecode::Instruction::Iaload),
                    ArrayElemKind::Long => quote!(#rt::mocha_bytecode::Instruction::Laload),
                    ArrayElemKind::Float => quote!(#rt::mocha_bytecode::Instruction::Faload),
                    ArrayElemKind::Double => quote!(#rt::mocha_bytecode::Instruction::Daload),
                    ArrayElemKind::Ref => quote!(#rt::mocha_bytecode::Instruction::Aaload),
                    ArrayElemKind::Dynamic => unreachable!("handled above"),
                };
                self.ops.push(quote! {
                    __code.emit(#rt::mocha_bytecode::Insn::Raw(#load_insn));
                });
                elem_kind.val_type().java_value_kind_tokens()
            }
            TirExprKind::Unary { op, expr: inner } => match op {
                UnaryOp::Neg => {
                    if inner.ty == JvmValType::Dynamic {
                        let inner_kind = self.emit_expr(inner, hint);
                        let kind = self.fresh_kind();
                        self.ops.push(quote! {
                            let #kind = match #inner_kind {
                                #rt::__private::JavaValueKind::Int => {
                                    __code.ineg();
                                    #rt::__private::JavaValueKind::Int
                                }
                                #rt::__private::JavaValueKind::Long => {
                                    __code.lneg();
                                    #rt::__private::JavaValueKind::Long
                                }
                                #rt::__private::JavaValueKind::Float => {
                                    __code.fneg();
                                    #rt::__private::JavaValueKind::Float
                                }
                                #rt::__private::JavaValueKind::Double => {
                                    __code.dneg();
                                    #rt::__private::JavaValueKind::Double
                                }
                                other => panic!(
                                    "unary `-` is unsupported for JVM kind {:?}",
                                    other
                                ),
                            };
                        });
                        quote!(#kind)
                    } else {
                        self.emit_expr(inner, hint);
                        let insn = match inner.ty {
                            JvmValType::Int => quote! { __code.ineg(); },
                            JvmValType::Long => quote! { __code.lneg(); },
                            JvmValType::Float => quote! { __code.fneg(); },
                            JvmValType::Double => quote! { __code.dneg(); },
                            _ => unreachable!("typecheck validates unary neg"),
                        };
                        self.ops.push(insn);
                        expr.ty.java_value_kind_tokens()
                    }
                }
                UnaryOp::Not => {
                    if inner.ty == JvmValType::Dynamic {
                        let inner_kind = self.emit_expr(inner, None);
                        let kind = self.fresh_kind();
                        self.ops.push(quote! {
                            let #kind = match #inner_kind {
                                #rt::__private::JavaValueKind::Int => {
                                    __code.int(1);
                                    __code.ixor();
                                    #rt::__private::JavaValueKind::Int
                                }
                                other => panic!(
                                    "unary `!` expects int/bool, got {:?}",
                                    other
                                ),
                            };
                        });
                        quote!(#kind)
                    } else {
                        self.emit_expr(inner, None);
                        self.ops.push(quote! {
                            __code.int(1);
                            __code.ixor();
                        });
                        quote!(#rt::__private::JavaValueKind::Int)
                    }
                }
            },
            TirExprKind::Binary {
                op,
                op_ty,
                left,
                right,
            } => {
                if *op_ty == JvmValType::Dynamic {
                    let (left_kind, right_kind) = self.emit_binary_operands(left, right);
                    self.emit_dynamic_arith(*op, &left_kind, &right_kind)
                } else {
                    self.emit_expr(left, None);
                    self.emit_expr(right, None);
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
                    op_ty.java_value_kind_tokens()
                }
            }
            TirExprKind::Cast {
                expr: inner,
                cast_op,
            } => {
                if let TirCastOp::DynamicPrimitive { dst, narrow } = cast_op {
                    let src_kind = self.emit_expr(inner, None);
                    let int = quote!(#rt::__private::JavaValueKind::Int);
                    let long = quote!(#rt::__private::JavaValueKind::Long);
                    let float = quote!(#rt::__private::JavaValueKind::Float);
                    let double = quote!(#rt::__private::JavaValueKind::Double);
                    let narrow_insn = match narrow {
                        TirNarrow::None => quote!(),
                        TirNarrow::I2b => quote! { __code.i2b(); },
                        TirNarrow::I2s => quote! { __code.i2s(); },
                        TirNarrow::I2c => quote! { __code.i2c(); },
                    };
                    let dst_kind = dst.java_value_kind_tokens();
                    let dst_name = format!("{dst:?}");
                    let mut arms = Vec::new();
                    for (src, src_token) in [
                        (JvmValType::Int, &int),
                        (JvmValType::Long, &long),
                        (JvmValType::Float, &float),
                        (JvmValType::Double, &double),
                    ] {
                        if let Some(conv) = primitive_cast_insn(src, *dst) {
                            arms.push(quote! {
                                #src_token => {
                                    #conv
                                    #narrow_insn
                                    #dst_kind
                                }
                            });
                        }
                    }
                    arms.push(quote! {
                        other => panic!(
                            "cannot cast JVM kind {:?} to {}",
                            other,
                            #dst_name
                        )
                    });
                    self.ops.push(quote! {
                        let _ = match #src_kind {
                            #(#arms),*
                        };
                    });
                    return dst_kind;
                }
                self.emit_expr(inner, None);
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
                    TirCastOp::DynamicPrimitive { .. } => unreachable!("handled above"),
                };
                if let Some(op) = op {
                    self.ops.push(op);
                }
                expr.ty.java_value_kind_tokens()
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
                quote!(#rt::__private::JavaValueKind::Int)
            }
            TirExprKind::IfExpr {
                cond,
                then_expr,
                else_expr,
            } => {
                let false_label = self.fresh_label();
                let end_label = self.fresh_label();
                let dynamic = expr.ty == JvmValType::Dynamic;
                let then_auto = Self::is_auto_int(then_expr);
                let else_auto = Self::is_auto_int(else_expr);
                self.ops.push(quote! {
                    let #false_label = __code.new_label();
                    let #end_label = __code.new_label();
                });
                self.emit_branch(cond, BranchSense::IfFalse, &false_label);
                let then_kind = if dynamic {
                    let hint = (then_auto && !else_auto).then(|| self.kind_of(else_expr));
                    Some(self.emit_expr(then_expr, hint.as_ref()))
                } else {
                    self.emit_expr(then_expr, None);
                    None
                };
                self.ops.push(quote! {
                    __code.goto(#end_label);
                    __code.place(#false_label);
                });
                let else_kind = if dynamic {
                    let hint = if else_auto && !then_auto {
                        then_kind.clone()
                    } else {
                        None
                    };
                    Some(self.emit_expr(else_expr, hint.as_ref()))
                } else {
                    self.emit_expr(else_expr, None);
                    None
                };
                self.ops.push(quote! { __code.place(#end_label); });
                if let (Some(then_kind), Some(else_kind)) = (then_kind, else_kind) {
                    let kind = self.fresh_kind();
                    self.ops.push(quote! {
                        let #kind = {
                            let __then_kind = #then_kind;
                            let __else_kind = #else_kind;
                            if __then_kind == __else_kind {
                                __then_kind
                            } else {
                                panic!(
                                    "if-expression branches produced mismatched JVM kinds: {:?} vs {:?}",
                                    __then_kind, __else_kind
                                )
                            }
                        };
                    });
                    quote!(#kind)
                } else {
                    expr.ty.java_value_kind_tokens()
                }
            }
            TirExprKind::SiblingCall {
                owner,
                name,
                descriptor,
                args,
            } => {
                for arg in args {
                    self.emit_expr(arg, None);
                }
                self.ops
                    .push(quote! { __code.invoke_static(#owner, #name, #descriptor); });
                expr.ty.java_value_kind_tokens()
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
                    self.emit_expr(arg, None);
                }
                self.ops.push(quote! {
                    __code.invoke_special(#class::CLASS_NAME, "<init>", &__ctor_desc);
                });
                expr.ty.java_value_kind_tokens()
            }
            TirExprKind::NewObjectArray { elem_class, len } => {
                self.emit_expr(len, None);
                self.ops.push(quote! {
                    __code.new_array(#elem_class::CLASS_NAME);
                });
                expr.ty.java_value_kind_tokens()
            }
            TirExprKind::DynamicEmitCall {
                emit_path, args, ..
            } => {
                for arg in args {
                    self.emit_expr(arg, None);
                }
                let kind = self.fresh_kind();
                self.ops.push(quote! {
                    let #kind = #emit_path(&mut __code);
                });
                quote!(#kind)
            }
            TirExprKind::Builtin(builtin) => {
                self.emit_builtin(builtin);
                expr.ty.java_value_kind_tokens()
            }
            TirExprKind::NativeInvoke {
                captures,
                invoke_op,
            } => {
                for capture in captures {
                    self.emit_expr(capture, None);
                }
                self.ops.push(invoke_op.clone());
                expr.ty.java_value_kind_tokens()
            }
            TirExprKind::JvmRaw { code_ident, body } => {
                self.ops.push(quote! {{
                    let #code_ident = &mut __code;
                    #body
                }});
                expr.ty.java_value_kind_tokens()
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
                self.emit_expr(value, None);
                self.ops
                    .push(quote! { __code.put_static(#owner, #field, #desc); });
            }
            TirBuiltin::GetField {
                obj,
                owner,
                field,
                desc,
            } => {
                self.emit_expr(obj, None);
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
                self.emit_expr(obj, None);
                self.emit_expr(value, None);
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
                    self.emit_expr(arg, None);
                }
                self.ops
                    .push(quote! { __code.invoke_special(#class, "<init>", #desc); });
            }
            TirBuiltin::CheckCast { value, class } => {
                self.emit_expr(value, None);
                self.ops.push(quote! { __code.check_cast(#class); });
            }
            TirBuiltin::InstanceOf { value, class } => {
                self.emit_expr(value, None);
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
                if *cmp_ty == JvmValType::Dynamic {
                    let (left_kind, right_kind) = self.emit_binary_operands(left, right);
                    self.emit_dynamic_cmp(*op, sense, &left_kind, &right_kind, target);
                } else {
                    self.emit_expr(left, None);
                    self.emit_expr(right, None);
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
            }
            TirCond::Truth(expr) => {
                let branch_op = match sense {
                    BranchSense::IfFalse => quote!(#rt::mocha_bytecode::BranchOp::Eq),
                    BranchSense::IfTrue => quote!(#rt::mocha_bytecode::BranchOp::Ne),
                };
                if expr.ty == JvmValType::Dynamic {
                    let kind = self.emit_expr(expr, None);
                    self.ops.push(quote! {
                        let _ = match #kind {
                            #rt::__private::JavaValueKind::Int => {
                                __code.branch(#branch_op, #target);
                            }
                            other => panic!(
                                "branch condition expects int/bool, got {:?}",
                                other
                            ),
                        };
                    });
                } else {
                    self.emit_expr(expr, None);
                    self.ops
                        .push(quote! { __code.branch(#branch_op, #target); });
                }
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
                || matches!(expr.kind, TirExprKind::Const(TirConst::AutoInt(value)) if value != 0)
    )
}

fn primitive_cast_insn(src: JvmValType, dst: JvmValType) -> Option<TokenStream2> {
    let insn = match (src, dst) {
        (JvmValType::Int, JvmValType::Int)
        | (JvmValType::Long, JvmValType::Long)
        | (JvmValType::Float, JvmValType::Float)
        | (JvmValType::Double, JvmValType::Double) => quote!(),
        (JvmValType::Int, JvmValType::Long) => quote! { __code.i2l(); },
        (JvmValType::Int, JvmValType::Float) => quote! { __code.i2f(); },
        (JvmValType::Int, JvmValType::Double) => quote! { __code.i2d(); },
        (JvmValType::Long, JvmValType::Int) => quote! { __code.l2i(); },
        (JvmValType::Long, JvmValType::Float) => quote! { __code.l2f(); },
        (JvmValType::Long, JvmValType::Double) => quote! { __code.l2d(); },
        (JvmValType::Float, JvmValType::Int) => quote! { __code.f2i(); },
        (JvmValType::Float, JvmValType::Long) => quote! { __code.f2l(); },
        (JvmValType::Float, JvmValType::Double) => quote! { __code.f2d(); },
        (JvmValType::Double, JvmValType::Int) => quote! { __code.d2i(); },
        (JvmValType::Double, JvmValType::Long) => quote! { __code.d2l(); },
        (JvmValType::Double, JvmValType::Float) => quote! { __code.d2f(); },
        _ => return None,
    };
    Some(insn)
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
        TirStmt::Try {
            body,
            catches,
            finally,
        } => {
            if let Some(finally) = finally {
                stmts_terminate(&finally.body)
            } else {
                stmts_terminate(body) && catches.iter().all(|catch| stmts_terminate(&catch.body))
            }
        }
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
