use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{
    Expr, ExprLit, GenericArgument, ItemFn, Lit, LitStr, PathArguments, ReturnType, Type,
};

/// Resolves the runtime crate path (`::mocha_jvm` or `::mocha_plugin_sdk`) based
/// on the invoking crate's `Cargo.toml` so macros work both standalone with
/// `mocha-jvm` and inside Mocha plugins that only depend on `mocha-plugin-sdk`.
pub(crate) fn runtime_crate() -> TokenStream2 {
    let pkg = std::env::var("CARGO_PKG_NAME").unwrap_or_default();
    if pkg == "mocha-jvm" || pkg == "mocha-plugin-sdk" {
        return quote!(::mocha_jvm);
    }
    if let Ok(dir) = std::env::var("CARGO_MANIFEST_DIR")
        && let Ok(toml) = std::fs::read_to_string(std::path::Path::new(&dir).join("Cargo.toml"))
    {
        let has_jvm = toml.contains("mocha-jvm") || toml.contains("mocha_jvm");
        let has_sdk = toml.contains("mocha-plugin-sdk") || toml.contains("mocha_plugin_sdk");
        if has_sdk && !has_jvm {
            return quote!(::mocha_plugin_sdk);
        }
    }
    quote!(::mocha_jvm)
}

pub(crate) fn validate_function(function: &ItemFn) -> syn::Result<()> {
    if function.sig.asyncness.is_some() {
        return Err(syn::Error::new_spanned(
            &function.sig,
            "Mocha plugin functions cannot be async",
        ));
    }
    if function.sig.unsafety.is_some() {
        return Err(syn::Error::new_spanned(
            &function.sig,
            "Mocha plugin functions must be safe Rust functions",
        ));
    }
    if function.sig.abi.is_some() {
        return Err(syn::Error::new_spanned(
            &function.sig,
            "Mocha plugin functions must use the Rust ABI",
        ));
    }
    if !function.sig.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &function.sig.generics,
            "Mocha plugin functions cannot be generic",
        ));
    }
    if function.sig.variadic.is_some() {
        return Err(syn::Error::new_spanned(
            &function.sig,
            "Mocha plugin functions cannot be variadic",
        ));
    }
    Ok(())
}

pub(crate) fn expression_string(expression: &Expr) -> syn::Result<LitStr> {
    match expression {
        Expr::Lit(ExprLit {
            lit: Lit::Str(value),
            ..
        }) => Ok(value.clone()),
        _ => Err(syn::Error::new_spanned(
            expression,
            "expected a string literal",
        )),
    }
}

pub(crate) fn return_type(output: &ReturnType) -> Type {
    match output {
        ReturnType::Default => syn::parse_quote!(()),
        ReturnType::Type(_, ty) => (**ty).clone(),
    }
}

pub(crate) fn result_value_type(ty: &Type) -> Option<&Type> {
    let Type::Path(path) = ty else {
        return None;
    };
    let segment = path.path.segments.last()?;
    if segment.ident != "Result" {
        return None;
    }
    let PathArguments::AngleBracketed(arguments) = &segment.arguments else {
        return None;
    };
    match arguments.args.first()? {
        GenericArgument::Type(value) => Some(value),
        _ => None,
    }
}

pub(crate) fn is_native_context(ty: &Type) -> bool {
    reference_path(ty, "NativeContext")
}

pub(crate) fn reference_path(ty: &Type, name: &str) -> bool {
    let Type::Reference(reference) = ty else {
        return false;
    };
    let Type::Path(path) = reference.elem.as_ref() else {
        return false;
    };
    path.path
        .segments
        .last()
        .is_some_and(|segment| segment.ident == name)
}
