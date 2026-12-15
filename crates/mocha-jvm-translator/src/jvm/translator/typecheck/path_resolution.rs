use crate::jvm::translator::ir::HirExpr;

use super::TypeChecker;

impl TypeChecker<'_> {
    pub(super) fn resolve_handle_path(&self, expr: &HirExpr) -> Option<syn::Path> {
        let rust_ty = self.infer_rust_type(expr)?;
        handle_path_from_rust_type(&rust_ty)
    }

    pub(super) fn is_self_type_path_prefix(&self, path: &syn::Path) -> bool {
        if path.segments.len() < 2 {
            return false;
        }
        let prefix_segments: Vec<_> = path.segments.iter().take(path.segments.len() - 1).collect();
        if prefix_segments.len() == 1 && prefix_segments[0].ident == "Self" {
            return true;
        }
        let Some(syn::Type::Path(self_ty)) = &self.self_type else {
            return false;
        };
        let Some(self_last) = self_ty.path.segments.last() else {
            return false;
        };
        let Some(prefix_last) = prefix_segments.last() else {
            return false;
        };
        if prefix_last.ident != self_last.ident {
            return false;
        }
        let self_len = self_ty.path.segments.len();
        if prefix_segments.len() == self_len {
            self_ty
                .path
                .segments
                .iter()
                .zip(prefix_segments.iter())
                .all(|(self_seg, prefix_seg)| self_seg.ident == prefix_seg.ident)
        } else {
            self_len == 1
        }
    }
}

fn handle_path_from_rust_type(ty: &syn::Type) -> Option<syn::Path> {
    match ty {
        syn::Type::Reference(reference) => handle_path_from_rust_type(&reference.elem),
        syn::Type::Path(type_path) if type_path.qself.is_none() => {
            let last = type_path.path.segments.last()?;
            if matches!(
                last.ident.to_string().as_str(),
                "bool"
                    | "i8"
                    | "i16"
                    | "u16"
                    | "i32"
                    | "i64"
                    | "f32"
                    | "f64"
                    | "String"
                    | "JvmObject"
                    | "Array"
            ) {
                return None;
            }
            Some(type_path.path.clone())
        }
        _ => None,
    }
}
