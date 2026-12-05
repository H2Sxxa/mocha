mod translator;
mod types;

use std::collections::HashMap;

use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{FnArg, Item, ItemFn, ItemMod, LitStr, Pat, ReturnType};

use translator::{Binding, SiblingMethod, Translator};
pub(crate) use types::{JvmValType, parse_val_type};

/// Expands `#[mocha_jvm]` on a Rust function into a zero-JNI builder function
/// returning `mocha_bytecode::CodeBuilder`.
pub(crate) fn expand_jvm_fn(function: ItemFn) -> syn::Result<TokenStream2> {
    let empty_siblings = HashMap::new();
    expand_jvm_fn_with_siblings(function, &empty_siblings)
}

/// Expands `#[mocha_jvm_class("pkg/Helper")] mod helper { ... }` so every
/// function in the module compiles to pure JVM bytecode, can call sibling
/// functions directly (`invokestatic`), and exposes `class_builder()` / `build_bytes()`.
pub(crate) fn expand_jvm_class(class_name: LitStr, module: ItemMod) -> syn::Result<TokenStream2> {
    let internal_name = class_name.value().trim().replace('.', "/");
    if internal_name.is_empty() {
        return Err(syn::Error::new_spanned(
            class_name,
            "#[mocha_jvm_class] requires a non-empty class name",
        ));
    }
    let Some((_, items)) = module.content else {
        return Err(syn::Error::new_spanned(
            module,
            "#[mocha_jvm_class] requires an inline module `mod name { ... }`",
        ));
    };

    let mut functions = Vec::new();
    let mut siblings = HashMap::new();
    let mut method_entries = Vec::new();

    for item in items {
        let Item::Fn(function) = item else {
            return Err(syn::Error::new_spanned(
                item,
                "#[mocha_jvm_class] modules may only contain `fn` items",
            ));
        };
        let fn_ident = function.sig.ident.clone();
        let fn_name = fn_ident.to_string();
        let (descriptor, return_type) = derive_class_method_descriptor(&function)?;
        siblings.insert(
            fn_name.clone(),
            SiblingMethod {
                owner: internal_name.clone(),
                descriptor: descriptor.clone(),
                return_type,
            },
        );
        method_entries.push((fn_ident, fn_name, descriptor));
        functions.push(function);
    }

    let mut expanded_fns = Vec::with_capacity(functions.len());
    for function in functions {
        expanded_fns.push(expand_jvm_fn_with_siblings(function, &siblings)?);
    }

    let method_registrations = method_entries.iter().map(|(ident, name, descriptor)| {
        quote! {
            .method(
                ::mocha_bytecode::MethodSpec::public_static(#name, #descriptor)
                    .code(#ident()),
            )
        }
    });

    let vis = &module.vis;
    let mod_ident = &module.ident;

    Ok(quote! {
        #vis mod #mod_ident {
            pub const CLASS_NAME: &str = #internal_name;

            #(#expanded_fns)*

            pub fn class_builder() -> ::mocha_bytecode::ClassBuilder {
                ::mocha_bytecode::ClassBuilder::new(CLASS_NAME)
                    #(#method_registrations)*
            }

            pub fn build_bytes() -> ::core::result::Result<::std::vec::Vec<u8>, ::mocha_bytecode::BuildError> {
                class_builder().build()
            }
        }
    })
}

fn derive_class_method_descriptor(function: &ItemFn) -> syn::Result<(String, JvmValType)> {
    let mut descriptor = String::from("(");
    for input in &function.sig.inputs {
        let FnArg::Typed(pat_type) = input else {
            return Err(syn::Error::new_spanned(
                input,
                "#[mocha_jvm_class] methods must be static (no `self`)",
            ));
        };
        if pat_type
            .attrs
            .iter()
            .any(|attr| attr.path().is_ident("rust"))
        {
            return Err(syn::Error::new_spanned(
                pat_type,
                "#[mocha_jvm_class] methods cannot take `#[rust]` parameters",
            ));
        }
        let ty = parse_val_type(&pat_type.ty)?;
        descriptor.push_str(ty.jvm_descriptor());
    }
    let ret = match &function.sig.output {
        ReturnType::Default => JvmValType::Void,
        ReturnType::Type(_, ty) => parse_val_type(ty)?,
    };
    descriptor.push(')');
    descriptor.push_str(ret.jvm_descriptor());
    Ok((descriptor, ret))
}

fn expand_jvm_fn_with_siblings(
    function: ItemFn,
    siblings: &HashMap<String, SiblingMethod>,
) -> syn::Result<TokenStream2> {
    let vis = &function.vis;
    let ident = &function.sig.ident;

    let mut bindings = HashMap::new();
    let mut rust_params = Vec::new();
    let mut jvm_arg_index = 0usize;
    let mut next_local = 0u16;

    for input in &function.sig.inputs {
        let FnArg::Typed(pat_type) = input else {
            return Err(syn::Error::new_spanned(
                input,
                "#[mocha_jvm] functions cannot take `self`; use `this` in the body instead",
            ));
        };
        let Pat::Ident(pat_ident) = pat_type.pat.as_ref() else {
            return Err(syn::Error::new_spanned(
                &pat_type.pat,
                "#[mocha_jvm] parameter must be a simple identifier",
            ));
        };
        let is_rust_const = pat_type
            .attrs
            .iter()
            .any(|attr| attr.path().is_ident("rust"));
        let param_ident = pat_ident.ident.clone();
        let param_name = param_ident.to_string();
        let ty = parse_val_type(&pat_type.ty)?;

        if is_rust_const {
            let param_ty = &pat_type.ty;
            rust_params.push(quote! { #param_ident: #param_ty });
            bindings.insert(
                param_name,
                Binding::RustConst {
                    ident: param_ident,
                    ty,
                },
            );
        } else {
            bindings.insert(
                param_name,
                Binding::JvmArg {
                    index: jvm_arg_index,
                    ty,
                },
            );
            jvm_arg_index += 1;
            next_local = next_local.saturating_add(ty.slots());
        }
    }

    let expected_return = match &function.sig.output {
        ReturnType::Default => JvmValType::Void,
        ReturnType::Type(_, ty) => parse_val_type(ty)?,
    };

    let mut translator = Translator::new(bindings, siblings, next_local, expected_return);
    translator.emit_stmts(&function.block.stmts)?;
    let ops = translator.into_ops();

    Ok(quote! {
        #[allow(unused_variables)]
        #vis fn #ident(#(#rust_params),*) -> ::mocha_bytecode::CodeBuilder {
            let mut __code = ::mocha_bytecode::CodeBuilder::new();
            #(#ops)*
            __code
        }
    })
}
