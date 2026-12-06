use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{Attribute, Expr};

/// Extracts and removes all `#[annotate(<expr>)]` (and legacy `#[jvm(<expr>)]`)
/// attributes from `attrs`, turning each expression (e.g. a `#[mocha_annotation]`
/// struct or `AnnotationSpec`) into `.annotation(<expr>)`.
pub(super) fn extract_jvm_annotations(attrs: &mut Vec<Attribute>) -> syn::Result<Vec<TokenStream2>> {
    let mut out = Vec::new();
    let mut kept = Vec::with_capacity(attrs.len());
    for attr in attrs.drain(..) {
        if attr.path().is_ident("annotate") || attr.path().is_ident("jvm") {
            let expr: Expr = attr.parse_args()?;
            out.push(quote!(.annotation(#expr)));
        } else {
            kept.push(attr);
        }
    }
    *attrs = kept;
    Ok(out)
}
