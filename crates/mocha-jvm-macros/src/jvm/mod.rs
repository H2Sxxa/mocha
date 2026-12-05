mod annotation;
mod native_block;
mod translator;
mod types;

use std::collections::HashMap;

use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{FnArg, Ident, Item, ItemFn, ItemMod, LitStr, Pat, ReturnType};

use native_block::LiftedNatives;
use translator::{Binding, SiblingMethod, Translator};
pub(crate) use types::{JvmValType, parse_val_type};

/// Expands `#[mocha_jvm]` on a Rust function into a zero-JNI builder function
/// returning `mocha_bytecode::CodeBuilder`.
pub(crate) fn expand_jvm_fn(function: ItemFn) -> syn::Result<TokenStream2> {
    let (tokens, _) = expand_jvm_fn_with_natives(function, None)?;
    Ok(tokens)
}

/// Expands a `#[mocha_jvm]` function and returns both its generated tokens
/// (including any lifted inline `native!(...)` functions) and the registrar
/// function identifiers for auto-registration by `#[mocha_inject]`.
pub(crate) fn expand_jvm_fn_with_natives(
    function: ItemFn,
    bridge_class: Option<String>,
) -> syn::Result<(TokenStream2, Vec<Ident>)> {
    let empty_siblings = HashMap::new();
    expand_jvm_fn_with_siblings(function, &empty_siblings, bridge_class, false)
}

/// Expands `#[mocha_jvm_class("pkg/Helper")] mod helper { ... }` so every
/// function in the module compiles to pure JVM bytecode, can call sibling
/// functions directly (`invokestatic`), and exposes `class_builder()` / `build_bytes()`.
pub(crate) fn expand_jvm_class(
    class_name: LitStr,
    mut module: ItemMod,
) -> syn::Result<TokenStream2> {
    let internal_name = class_name.value().trim().replace('.', "/");
    if internal_name.is_empty() {
        return Err(syn::Error::new_spanned(
            class_name,
            "#[mocha_jvm_class] requires a non-empty class name",
        ));
    }
    let class_annotations = annotation::extract_jvm_annotations(&mut module.attrs)?;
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
        let Item::Fn(mut function) = item else {
            return Err(syn::Error::new_spanned(
                item,
                "#[mocha_jvm_class] modules may only contain `fn` items",
            ));
        };
        let method_annotations = annotation::extract_jvm_annotations(&mut function.attrs)?;
        let fn_ident = function.sig.ident.clone();
        let fn_name = fn_ident.to_string();
        let (descriptor, return_type) = derive_class_method_descriptor(&function)?;
        let is_ctor = fn_name == "new";
        if is_ctor && return_type != JvmValType::Void {
            return Err(syn::Error::new_spanned(
                &function.sig.output,
                "#[mocha_jvm_class] constructor `fn new(...)` must return `()`",
            ));
        }
        siblings.insert(
            fn_name.clone(),
            SiblingMethod {
                owner: internal_name.clone(),
                descriptor: descriptor.clone(),
                return_type,
            },
        );
        method_entries.push((
            fn_ident,
            fn_name,
            descriptor,
            return_type,
            method_annotations,
            is_ctor,
        ));
        functions.push((function, is_ctor));
    }

    let mut expanded_fns = Vec::with_capacity(functions.len());
    for (function, is_ctor) in functions {
        let (tokens, _) = expand_jvm_fn_with_siblings(function, &siblings, None, is_ctor)?;
        expanded_fns.push(tokens);
    }

    let method_registrations = method_entries.iter().map(
        |(ident, name, descriptor, ret_ty, method_annotations, is_ctor)| {
            if *is_ctor {
                quote! {
                    .method(
                        ::mocha_bytecode::MethodSpec::public_instance("<init>", #descriptor)
                            #(#method_annotations)*
                            .code(self::#ident()),
                    )
                }
            } else {
                let code_expr = if *ret_ty == JvmValType::Void {
                    quote! {{
                        let mut __method_code = self::#ident();
                        __method_code.return_void();
                        __method_code
                    }}
                } else {
                    quote!(self::#ident())
                };
                quote! {
                    .method(
                        ::mocha_bytecode::MethodSpec::public_static(#name, #descriptor)
                            #(#method_annotations)*
                            .code(#code_expr),
                    )
                }
            }
        },
    );

    let rt = crate::parse::runtime_crate();
    let method_emitters = method_entries
        .iter()
        .filter(|(_, _, _, _, _, is_ctor)| !*is_ctor)
        .map(|(_, name, descriptor, ret_ty, _, _)| {
        let emit_ident = quote::format_ident!("__mocha_emit_{name}");
        let ret_kind = ret_ty.java_value_kind_tokens();
        quote! {
            #[doc(hidden)]
            #[allow(dead_code, non_snake_case)]
            pub fn #emit_ident(
                code: &mut ::mocha_bytecode::CodeBuilder,
            ) -> #rt::__private::JavaValueKind {
                code.invoke_static(CLASS_NAME, #name, #descriptor);
                #ret_kind
            }
        }
    });

    let vis = &module.vis;
    let mod_ident = &module.ident;
    let mod_attrs = &module.attrs;
    let auto_class = crate::parse::emit_auto_submit(
        &rt,
        &format!("jvm_class_{mod_ident}"),
        quote!(#rt::__private::AutoItem::JvmClass(#mod_ident::class_builder)),
    );

    Ok(quote! {
        #auto_class

        #(#mod_attrs)*
        #vis mod #mod_ident {
            pub const CLASS_NAME: &str = #internal_name;

            #(#expanded_fns)*
            #(#method_emitters)*

            pub fn class_builder() -> ::mocha_bytecode::ClassBuilder {
                #[allow(unused_imports)]
                use super::*;
                ::mocha_bytecode::ClassBuilder::new(self::CLASS_NAME)
                    #(#class_annotations)*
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
    bridge_class: Option<String>,
    is_instance: bool,
) -> syn::Result<(TokenStream2, Vec<Ident>)> {
    let vis = &function.vis;
    let ident = &function.sig.ident;

    let mut bindings = HashMap::new();
    let mut rust_params = Vec::new();
    let mut jvm_arg_index = 0usize;
    let mut next_local = u16::from(is_instance);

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

    let mut lifted = LiftedNatives::new(ident.to_string(), bridge_class);
    let ops = {
        let mut translator = Translator::new(
            bindings,
            siblings,
            &mut lifted,
            next_local,
            expected_return,
        );
        translator.emit_stmts(&function.block.stmts)?;
        translator.into_ops()
    };
    let lifted_items = lifted.items;
    let registrars = lifted.registrars;

    let ctor_prelude = if is_instance {
        quote! {
            __code
                .load_this()
                .invoke_special("java/lang/Object", "<init>", "()V");
        }
    } else {
        quote!()
    };
    let ctor_epilogue = if is_instance {
        quote! { __code.return_void(); }
    } else {
        quote!()
    };

    Ok((
        quote! {
            #(#lifted_items)*

            #[allow(unused_variables)]
            #vis fn #ident(#(#rust_params),*) -> ::mocha_bytecode::CodeBuilder {
                let mut __code = ::mocha_bytecode::CodeBuilder::new();
                #ctor_prelude
                #(#ops)*
                #ctor_epilogue
                __code
            }
        },
        registrars,
    ))
}
