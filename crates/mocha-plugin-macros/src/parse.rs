use syn::{
    Expr, ExprArray, ExprLit, GenericArgument, ItemFn, Lit, LitStr, PathArguments, ReturnType, Type,
};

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

pub(crate) fn expression_strings(expression: &Expr) -> syn::Result<Vec<String>> {
    let Expr::Array(ExprArray { elems, .. }) = expression else {
        return Err(syn::Error::new_spanned(
            expression,
            "expected an array of string literals",
        ));
    };
    elems
        .iter()
        .map(expression_string)
        .map(|value| value.map(|value| value.value()))
        .collect()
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
