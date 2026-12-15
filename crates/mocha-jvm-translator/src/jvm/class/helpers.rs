use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{
    Attribute, Expr, FnArg, GenericArgument, ItemFn, Member, PathArguments, ReturnType, Stmt, Type,
};

use crate::jvm::{
    shadow::ident_text,
    types::{JvmValType, parse_val_type, type_descriptor_tokens},
};

pub(super) fn validate_impl_method(sig: &syn::Signature) -> syn::Result<()> {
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
    function: &syn::ImplItemFn,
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

pub(super) fn extract_constructor_fields(
    function: &mut ItemFn,
    self_ty: &Type,
) -> syn::Result<Vec<(String, Expr)>> {
    let is_tail = match function.block.stmts.last() {
        Some(Stmt::Expr(Expr::Struct(struct_expr), None)) => {
            is_self_type_path(&struct_expr.path, self_ty)
        }
        Some(Stmt::Expr(Expr::Path(path), None)) => {
            path.path.is_ident("Self") || paths_equal(&path.path, self_ty)
        }
        _ => false,
    };
    if !is_tail {
        return Err(syn::Error::new_spanned(
            &function.block,
            "#[mocha_class_impl] constructors must finish with `Self { field: value, ... }`",
        ));
    }
    let tail = function
        .block
        .stmts
        .pop()
        .expect("checked non-empty constructor body");
    let Stmt::Expr(expr, None) = tail else {
        unreachable!("checked tail expression")
    };
    match expr {
        Expr::Path(_) => Ok(Vec::new()),
        Expr::Struct(struct_expr) => {
            if struct_expr.rest.is_some() {
                return Err(syn::Error::new_spanned(
                    struct_expr.rest,
                    "constructor struct literals cannot use `..`",
                ));
            }
            let mut fields = Vec::new();
            for field in struct_expr.fields {
                let Member::Named(ident) = field.member else {
                    return Err(syn::Error::new_spanned(
                        field.member,
                        "constructor fields must be named",
                    ));
                };
                fields.push((ident_text(&ident), field.expr));
            }
            Ok(fields)
        }
        _ => unreachable!("checked constructor tail"),
    }
}

fn is_self_type_path(path: &syn::Path, self_ty: &Type) -> bool {
    path.is_ident("Self") || paths_equal(path, self_ty)
}

fn paths_equal(path: &syn::Path, self_ty: &Type) -> bool {
    let Type::Path(type_path) = self_ty else {
        return false;
    };
    path.segments.len() == type_path.path.segments.len()
        && path
            .segments
            .iter()
            .zip(type_path.path.segments.iter())
            .all(|(left, right)| left.ident == right.ident)
}

pub(super) fn returns_self(output: &ReturnType, self_ty: &Type) -> bool {
    let ReturnType::Type(_, ty) = output else {
        return false;
    };
    let Type::Path(type_path) = ty.as_ref() else {
        return false;
    };
    type_path.qself.is_none() && is_self_type_path(&type_path.path, self_ty)
}

pub(super) fn count_non_receiver_params(sig: &syn::Signature) -> usize {
    sig.inputs
        .iter()
        .filter(|input| !matches!(input, FnArg::Receiver(_)))
        .count()
}

pub(super) fn extract_super_args(attrs: Vec<Attribute>) -> syn::Result<(usize, Vec<Attribute>)> {
    let mut count = 0usize;
    let mut kept = Vec::with_capacity(attrs.len());
    for attr in attrs {
        if attr.path().is_ident("super_args") {
            let lit: syn::LitInt = attr.parse_args()?;
            count = lit.base10_parse::<usize>()?;
        } else {
            kept.push(attr);
        }
    }
    Ok((count, kept))
}

pub(super) fn jvm_static_inner_type(ty: &Type) -> Option<&Type> {
    let Type::Path(type_path) = ty else {
        return None;
    };
    if type_path.qself.is_some() {
        return None;
    }
    let last = type_path.path.segments.last()?;
    if last.ident != "JvmStatic" {
        return None;
    }
    let PathArguments::AngleBracketed(args) = &last.arguments else {
        return None;
    };
    let mut types = args.args.iter().filter_map(|arg| match arg {
        GenericArgument::Type(ty) => Some(ty),
        _ => None,
    });
    let inner = types.next()?;
    if types.next().is_some() {
        return None;
    }
    Some(inner)
}

pub(super) fn is_jvm_static_new(expr: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    if !call.args.is_empty() {
        return false;
    }
    let Expr::Path(path) = call.func.as_ref() else {
        return false;
    };
    let Some(last) = path.path.segments.last() else {
        return false;
    };
    last.ident == "new"
        && path
            .path
            .segments
            .iter()
            .any(|segment| segment.ident == "JvmStatic")
}
