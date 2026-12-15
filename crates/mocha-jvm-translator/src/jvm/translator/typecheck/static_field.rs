use quote::quote;

use crate::jvm::{
    translator::{
        Binding,
        ir::{HirExpr, HirExprKind},
    },
    types::JvmValType,
};

use super::TypeChecker;

impl TypeChecker<'_> {
    pub(super) fn resolve_static_field_target(&self, expr: &HirExpr) -> Option<StaticFieldTarget> {
        match &expr.kind {
            HirExprKind::Var(name) => match self.bindings.get(name)? {
                Binding::StaticField {
                    owner,
                    rust_name,
                    name,
                    descriptor,
                    ty,
                } => {
                    let self_ty = self.self_type.clone()?;
                    Some(StaticFieldTarget::Local {
                        class_path: quote!(#self_ty),
                        owner: owner.clone(),
                        rust_name: rust_name.clone(),
                        name: name.clone(),
                        descriptor: descriptor.clone(),
                        ty: *ty,
                    })
                }
                _ => None,
            },
            HirExprKind::Path(path) => {
                let last = path.segments.last()?;
                let name = last.ident.to_string();
                if let Some(Binding::StaticField {
                    owner,
                    rust_name,
                    name,
                    descriptor,
                    ty,
                }) = self.bindings.get(&name).cloned()
                    && self.is_self_type_path_prefix(path)
                {
                    let Some(self_ty) = self.self_type.clone() else {
                        return None;
                    };
                    return Some(StaticFieldTarget::Local {
                        class_path: quote!(#self_ty),
                        owner,
                        rust_name,
                        name,
                        descriptor,
                        ty,
                    });
                }
                let mut segments: Vec<_> = path.segments.iter().cloned().collect();
                segments.pop();
                if segments.is_empty() {
                    return None;
                }
                Some(StaticFieldTarget::External {
                    class_path: syn::Path {
                        leading_colon: path.leading_colon,
                        segments: segments.into_iter().collect(),
                    },
                    field: name,
                })
            }
            _ => None,
        }
    }
}

pub(super) enum StaticFieldTarget {
    Local {
        class_path: proc_macro2::TokenStream,
        owner: proc_macro2::TokenStream,
        rust_name: String,
        name: String,
        descriptor: proc_macro2::TokenStream,
        ty: JvmValType,
    },
    External {
        class_path: syn::Path,
        field: String,
    },
}
