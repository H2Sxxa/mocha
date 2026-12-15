//! Type checking for structured `try / catch / finally` statements.

use proc_macro2::Span;

use crate::jvm::{
    translator::{
        Binding,
        ir::{HirCatch, HirStmt, TirCatch, TirFinally, TirStmt},
    },
    types::{JvmValType, catch_class_tokens, parse_val_type},
};

use super::TypeChecker;

impl TypeChecker<'_> {
    pub(super) fn check_try(
        &mut self,
        span: Span,
        body: &[HirStmt],
        catches: &[HirCatch],
        finally: &Option<Vec<HirStmt>>,
    ) -> syn::Result<TirStmt> {
        let body = self.check_scoped_stmts(body)?;
        let mut tir_catches = Vec::with_capacity(catches.len());
        for clause in catches {
            let catch_ty = parse_val_type(&clause.ty)?;
            if catch_ty != JvmValType::Ref {
                return Err(syn::Error::new(
                    clause.span,
                    "catch type must be a Java class or JvmObject",
                ));
            }
            let catch_class = catch_class_tokens(&clause.ty)?;
            let slot = self.alloc_local(JvmValType::Ref.slots(), clause.span)?;
            let saved_bindings = self.bindings.clone();
            let saved_rust_types = self.rust_types.clone();
            self.bindings.insert(
                clause.name.clone(),
                Binding::JvmLocal {
                    slot,
                    ty: JvmValType::Ref,
                    array_elem: None,
                },
            );
            self.rust_types
                .insert(clause.name.clone(), (*clause.ty).clone());
            let catch_body = self.check_scoped_stmts(&clause.body);
            self.bindings = saved_bindings;
            self.rust_types = saved_rust_types;
            tir_catches.push(TirCatch {
                slot,
                catch_class,
                body: catch_body?,
            });
        }
        let finally = match finally {
            Some(stmts) => {
                let body = self.check_scoped_stmts(stmts)?;
                let state_slot = self.alloc_local(JvmValType::Int.slots(), span)?;
                let throwable_slot = self.alloc_local(JvmValType::Ref.slots(), span)?;
                let return_slot = if self.expected_return != JvmValType::Void {
                    Some(self.alloc_local(self.expected_return.slots(), span)?)
                } else {
                    None
                };
                Some(TirFinally {
                    body,
                    state_slot,
                    throwable_slot,
                    return_slot,
                    return_ty: self.expected_return,
                })
            }
            None => None,
        };
        Ok(TirStmt::Try {
            body,
            catches: tir_catches,
            finally,
        })
    }
}
