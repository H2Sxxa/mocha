mod call;
mod control;
mod expr;
mod stmt;

use std::collections::HashMap;

use proc_macro2::TokenStream as TokenStream2;
use syn::Expr;

use super::{
    native_block::LiftedNatives,
    types::{ArrayElemKind, JvmValType},
};

#[derive(Clone)]
pub(super) enum Binding {
    JvmArg {
        index: usize,
        ty: JvmValType,
        array_elem: Option<ArrayElemKind>,
    },
    JvmLocal {
        slot: u16,
        ty: JvmValType,
        array_elem: Option<ArrayElemKind>,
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
    pub(self) bindings: HashMap<String, Binding>,
    pub(self) siblings: &'a HashMap<String, SiblingMethod>,
    pub(self) lifted: &'a mut LiftedNatives,
    pub(self) next_local: u16,
    pub(self) expected_return: JvmValType,
    pub(self) ops: Vec<TokenStream2>,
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

    pub(self) fn resolve_array_elem_kind(&self, expr: &Expr) -> Option<ArrayElemKind> {
        if let Some((_, _, _, _, elem)) = self.resolve_instance_field(expr) {
            return elem;
        }
        if let Expr::Path(path) = expr
            && let Some(ident) = path.path.get_ident()
        {
            match self.bindings.get(&ident.to_string()) {
                Some(Binding::StaticField { array_elem, .. })
                | Some(Binding::JvmArg { array_elem, .. })
                | Some(Binding::JvmLocal { array_elem, .. }) => return *array_elem,
                _ => {}
            }
        }
        None
    }

    pub(self) fn resolve_instance_field(
        &self,
        expr: &Expr,
    ) -> Option<(
        TokenStream2,
        String,
        TokenStream2,
        JvmValType,
        Option<ArrayElemKind>,
    )> {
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
            }) => Some((
                owner.clone(),
                name.clone(),
                descriptor.clone(),
                *ty,
                *array_elem,
            )),
            _ => None,
        }
    }

    pub(self) fn resolve_static_field(
        &self,
        expr: &Expr,
    ) -> Option<(TokenStream2, String, TokenStream2)> {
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
}
