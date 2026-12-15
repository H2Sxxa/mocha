use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{FnArg, ImplItemFn, ReturnType, Signature};

use crate::jvm::types::{JvmValType, parse_val_type, type_descriptor_tokens};

pub(super) fn validate_impl_method(sig: &Signature) -> syn::Result<()> {
    if sig.asyncness.is_some() {
        return Err(syn::Error::new_spanned(
            sig,
            "#[mocha_class_impl] methods cannot be async",
        ));
    }
    if sig.unsafety.is_some() {
        return Err(syn::Error::new_spanned(
            sig,
            "#[mocha_class_impl] methods must be safe Rust functions",
        ));
    }
    if sig.abi.is_some() {
        return Err(syn::Error::new_spanned(
            sig,
            "#[mocha_class_impl] methods must use the Rust ABI",
        ));
    }
    if sig.constness.is_some() {
        return Err(syn::Error::new_spanned(
            sig,
            "#[mocha_class_impl] methods cannot be `const fn`",
        ));
    }
    if !sig.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &sig.generics,
            "#[mocha_class_impl] methods cannot be generic",
        ));
    }
    if sig.variadic.is_some() {
        return Err(syn::Error::new_spanned(
            sig,
            "#[mocha_class_impl] methods cannot be variadic",
        ));
    }
    Ok(())
}

pub(super) fn derive_method_descriptor(
    function: &ImplItemFn,
    is_ctor: bool,
) -> syn::Result<(TokenStream2, JvmValType)> {
    let mut param_descs = Vec::new();
    for (idx, input) in function.sig.inputs.iter().enumerate() {
        if idx == 0 && matches!(input, FnArg::Receiver(_)) {
            continue;
        }
        let FnArg::Typed(pat_type) = input else {
            return Err(syn::Error::new_spanned(
                input,
                "`self` may only appear as the first parameter",
            ));
        };
        let _ = parse_val_type(&pat_type.ty)?;
        param_descs.push(type_descriptor_tokens(&pat_type.ty)?);
    }
    let (ret, ret_desc) = if is_ctor {
        (
            JvmValType::Void,
            quote!(::std::string::String::from("V")),
        )
    } else {
        match &function.sig.output {
            ReturnType::Default => (
                JvmValType::Void,
                quote!(::std::string::String::from("V")),
            ),
            ReturnType::Type(_, ty) => (parse_val_type(ty)?, type_descriptor_tokens(ty)?),
        }
    };
    let descriptor = quote! {{
        let mut __desc = ::std::string::String::from("(");
        #( __desc.push_str(&(#param_descs)); )*
        __desc.push(')');
        __desc.push_str(&(#ret_desc));
        __desc
    }};
    Ok((descriptor, ret))
}
