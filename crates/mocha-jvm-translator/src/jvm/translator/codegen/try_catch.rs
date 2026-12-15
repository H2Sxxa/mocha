//! Bytecode emission for structured `try / catch / finally` statements.

use quote::quote;

use super::{Codegen, LoopTargets, stmts_terminate};
use crate::jvm::translator::ir::{TirCatch, TirExpr, TirFinally, TirStmt};
use crate::jvm::types::JvmValType;

#[derive(Clone)]
pub(super) struct FinallyTarget {
    pub(super) state_slot: u16,
    pub(super) dispatch_label: syn::Ident,
    pub(super) return_slot: Option<u16>,
}

impl Codegen {
    pub(super) fn emit_try(
        &mut self,
        body: &[TirStmt],
        catches: &[TirCatch],
        finally: Option<&TirFinally>,
    ) {
        if let Some(finally) = finally {
            self.emit_try_with_finally(body, catches, finally);
        } else {
            self.emit_try_without_finally(body, catches);
        }
    }

    fn emit_try_without_finally(&mut self, body: &[TirStmt], catches: &[TirCatch]) {
        let try_start = self.fresh_label();
        let try_end = self.fresh_label();
        let end = self.fresh_label();
        self.ops.push(quote! {
            let #try_start = __code.new_label();
            let #try_end = __code.new_label();
            let #end = __code.new_label();
            __code.place(#try_start);
        });
        self.emit_stmts(body);
        self.ops.push(quote! { __code.place(#try_end); });
        if !stmts_terminate(body) {
            self.ops.push(quote! { __code.goto(#end); });
        }
        for catch in catches {
            let handler = self.fresh_label();
            let slot = catch.slot;
            let catch_class = &catch.catch_class;
            self.ops.push(quote! {
                let #handler = __code.new_label();
                __code.place(#handler);
                __code.astore(#slot);
                __code.aload(#slot);
                __code.check_cast(#catch_class);
                __code.astore(#slot);
            });
            self.emit_stmts(&catch.body);
            let normal_exit = (!stmts_terminate(&catch.body))
                .then(|| quote! { __code.goto(#end); })
                .unwrap_or_default();
            self.ops.push(quote! {
                #normal_exit
                __code.try_catch(#try_start, #try_end, #handler, Some(#catch_class));
            });
        }
        self.ops.push(quote! { __code.place(#end); });
    }

    fn emit_try_with_finally(
        &mut self,
        body: &[TirStmt],
        catches: &[TirCatch],
        finally: &TirFinally,
    ) {
        let rt = crate::parse::runtime_crate();
        let try_start = self.fresh_label();
        let try_end = self.fresh_label();
        let end = self.fresh_label();
        let finally_entry = self.fresh_label();
        let finally_exception = self.fresh_label();
        let ret_dispatch = self.fresh_label();
        let rethrow_dispatch = self.fresh_label();
        let has_outer_loop = !self.loop_stack.is_empty();
        let break_dispatch = has_outer_loop.then(|| self.fresh_label());
        let continue_dispatch = has_outer_loop.then(|| self.fresh_label());
        let break_continue_decls = if has_outer_loop {
            let break_dispatch = break_dispatch.as_ref().expect("created when loop exists");
            let continue_dispatch = continue_dispatch
                .as_ref()
                .expect("created when loop exists");
            quote! {
                let #break_dispatch = __code.new_label();
                let #continue_dispatch = __code.new_label();
            }
        } else {
            quote!()
        };

        let state_slot = finally.state_slot;
        let throwable_slot = finally.throwable_slot;
        self.ops.push(quote! {
            let #try_start = __code.new_label();
            let #try_end = __code.new_label();
            let #end = __code.new_label();
            let #finally_entry = __code.new_label();
            let #finally_exception = __code.new_label();
            let #ret_dispatch = __code.new_label();
            let #rethrow_dispatch = __code.new_label();
            #break_continue_decls
            __code.int(0);
            __code.store_local(#rt::mocha_bytecode::LocalKind::Int, #state_slot);
            __code.raw(#rt::mocha_bytecode::Instruction::Aconst_null);
            __code.astore(#throwable_slot);
        });
        if let Some(return_slot) = finally.return_slot {
            self.emit_default_local(finally.return_ty, return_slot);
        }
        self.ops.push(quote! { __code.place(#try_start); });

        let frame = FinallyTarget {
            state_slot,
            dispatch_label: finally_entry.clone(),
            return_slot: finally.return_slot,
        };
        self.finally_stack.push(frame.clone());
        self.emit_stmts(body);
        self.finally_stack.pop();
        self.ops.push(quote! { __code.place(#try_end); });
        if !stmts_terminate(body) {
            self.ops.push(quote! {
                __code.int(0);
                __code.store_local(#rt::mocha_bytecode::LocalKind::Int, #state_slot);
                __code.goto(#finally_entry);
            });
        }

        for catch in catches {
            let handler = self.fresh_label();
            let catch_end = self.fresh_label();
            let slot = catch.slot;
            let catch_class = &catch.catch_class;
            self.ops.push(quote! {
                let #handler = __code.new_label();
                let #catch_end = __code.new_label();
                __code.place(#handler);
                __code.astore(#slot);
                __code.aload(#slot);
                __code.check_cast(#catch_class);
                __code.astore(#slot);
            });
            self.finally_stack.push(frame.clone());
            self.emit_stmts(&catch.body);
            self.finally_stack.pop();
            let normal_exit = if stmts_terminate(&catch.body) {
                quote!()
            } else {
                quote! {
                    __code.int(0);
                    __code.store_local(#rt::mocha_bytecode::LocalKind::Int, #state_slot);
                    __code.goto(#finally_entry);
                }
            };
            self.ops.push(quote! {
                __code.place(#catch_end);
                #normal_exit
                __code.try_catch(#try_start, #try_end, #handler, Some(#catch_class));
                __code.try_catch(#handler, #catch_end, #finally_exception, None);
            });
        }

        self.ops.push(quote! {
            __code.try_catch(#try_start, #try_end, #finally_exception, None);
            __code.place(#finally_exception);
            __code.astore(#throwable_slot);
            __code.int(-1);
            __code.store_local(#rt::mocha_bytecode::LocalKind::Int, #state_slot);
            __code.place(#finally_entry);
        });
        self.emit_stmts(&finally.body);

        if stmts_terminate(&finally.body) {
            self.ops.push(quote! { __code.place(#end); });
            return;
        }

        let break_continue_checks = if has_outer_loop {
            let break_dispatch = break_dispatch.as_ref().expect("created when loop exists");
            let continue_dispatch = continue_dispatch
                .as_ref()
                .expect("created when loop exists");
            quote! {
                __code.load_local(#rt::mocha_bytecode::LocalKind::Int, #state_slot);
                __code.int(2);
                __code.branch(#rt::mocha_bytecode::BranchOp::ICmpEq, #break_dispatch);
                __code.load_local(#rt::mocha_bytecode::LocalKind::Int, #state_slot);
                __code.int(3);
                __code.branch(#rt::mocha_bytecode::BranchOp::ICmpEq, #continue_dispatch);
            }
        } else {
            quote!()
        };
        self.ops.push(quote! {
            __code.load_local(#rt::mocha_bytecode::LocalKind::Int, #state_slot);
            __code.int(1);
            __code.branch(#rt::mocha_bytecode::BranchOp::ICmpEq, #ret_dispatch);
            #break_continue_checks
            __code.load_local(#rt::mocha_bytecode::LocalKind::Int, #state_slot);
            __code.int(-1);
            __code.branch(#rt::mocha_bytecode::BranchOp::ICmpEq, #rethrow_dispatch);
            __code.goto(#end);
            __code.place(#ret_dispatch);
        });
        self.emit_return_transfer(finally.return_slot, finally.return_ty);

        if has_outer_loop {
            let break_dispatch = break_dispatch.as_ref().expect("created when loop exists");
            let continue_dispatch = continue_dispatch
                .as_ref()
                .expect("created when loop exists");
            self.ops.push(quote! {
                __code.place(#break_dispatch);
            });
            if let Some(target) = self.loop_stack.last().cloned() {
                self.emit_break_transfer(&target);
            }
            self.ops.push(quote! {
                __code.place(#continue_dispatch);
            });
            if let Some(target) = self.loop_stack.last().cloned() {
                self.emit_continue_transfer(&target);
            }
        }
        self.ops.push(quote! {
            __code.place(#rethrow_dispatch);
            __code.aload(#throwable_slot);
            __code.check_cast("java/lang/Throwable");
            __code.raw(#rt::mocha_bytecode::Instruction::Athrow);
            __code.place(#end);
        });
    }

    fn emit_default_local(&mut self, ty: JvmValType, slot: u16) {
        let rt = crate::parse::runtime_crate();
        let push = match ty {
            JvmValType::Int => quote! { __code.int(0); },
            JvmValType::Long => quote! { __code.long(0); },
            JvmValType::Float => quote! { __code.float(0.0); },
            JvmValType::Double => quote! { __code.double(0.0); },
            JvmValType::Ref | JvmValType::StringRef => {
                quote! { __code.raw(#rt::mocha_bytecode::Instruction::Aconst_null); }
            }
            JvmValType::Void | JvmValType::Dynamic => return,
        };
        let kind = ty
            .local_kind_tokens()
            .expect("default local requires a concrete JVM type");
        self.ops.push(quote! {
            #push
            __code.store_local(#kind, #slot);
        });
    }

    fn emit_finally_state_goto(&mut self, frame: &FinallyTarget, state: i32) {
        let rt = crate::parse::runtime_crate();
        let slot = frame.state_slot;
        let dispatch = &frame.dispatch_label;
        self.ops.push(quote! {
            __code.int(#state);
            __code.store_local(#rt::mocha_bytecode::LocalKind::Int, #slot);
            __code.goto(#dispatch);
        });
    }

    pub(super) fn emit_return_via_frame(
        &mut self,
        frame: &FinallyTarget,
        value: Option<&TirExpr>,
        ty: JvmValType,
    ) {
        if let Some(expr) = value {
            let hint = (ty != JvmValType::Void && ty != JvmValType::Dynamic)
                .then(|| ty.java_value_kind_tokens());
            self.emit_expr(expr, hint.as_ref());
            let slot = frame
                .return_slot
                .expect("non-void return requires a finally return slot");
            let kind = ty
                .local_kind_tokens()
                .expect("non-void return requires a local kind");
            self.ops.push(quote! { __code.store_local(#kind, #slot); });
        }
        self.emit_finally_state_goto(frame, 1);
    }

    fn emit_return_transfer(&mut self, slot: Option<u16>, ty: JvmValType) {
        if let Some(outer) = self.finally_stack.last().cloned() {
            if ty != JvmValType::Void {
                let src = slot.expect("non-void return requires a return slot");
                let dst = outer
                    .return_slot
                    .expect("outer non-void return requires a return slot");
                let kind = ty
                    .local_kind_tokens()
                    .expect("non-void return requires a local kind");
                self.ops.push(quote! {
                    __code.load_local(#kind, #src);
                    __code.store_local(#kind, #dst);
                });
            }
            self.emit_finally_state_goto(&outer, 1);
            return;
        }
        if ty != JvmValType::Void {
            let slot = slot.expect("non-void return requires a return slot");
            let kind = ty
                .local_kind_tokens()
                .expect("non-void return requires a local kind");
            self.ops.push(quote! { __code.load_local(#kind, #slot); });
        }
        self.emit_return_for_type(ty);
    }

    pub(super) fn emit_break_transfer(&mut self, target: &LoopTargets) {
        if self.finally_stack.len() > target.finally_depth {
            let frame = self
                .finally_stack
                .last()
                .cloned()
                .expect("finally depth check guarantees a frame");
            self.emit_finally_state_goto(&frame, 2);
        } else {
            let label = &target.break_label;
            self.ops.push(quote! { __code.goto(#label); });
        }
    }

    pub(super) fn emit_continue_transfer(&mut self, target: &LoopTargets) {
        if self.finally_stack.len() > target.finally_depth {
            let frame = self
                .finally_stack
                .last()
                .cloned()
                .expect("finally depth check guarantees a frame");
            self.emit_finally_state_goto(&frame, 3);
        } else {
            let label = &target.continue_label;
            self.ops.push(quote! { __code.goto(#label); });
        }
    }
}
