//! `#[mocha_java("pkg/Class")]` / `#[mocha_java(interface = "pkg/Iface")]`
//! macro for declaring reusable, cross-module Java method bindings consumed by
//! `#[mocha_jvm]`, `#[mocha_jvm_class]`, and `#[mocha_inject(..., jvm = true)]`.

use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{format_ident, quote};
use syn::{
    Expr, ExprLit, FnArg, ItemTrait, Lit, LitStr, Meta, ReturnType, Token, TraitItem,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
};

use crate::jvm::{JvmValType, parse_val_type};

pub(crate) struct JavaClassArgs {
    owner: LitStr,
    is_interface: bool,
}

impl Parse for JavaClassArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        if input.peek(LitStr) {
            let owner: LitStr = input.parse()?;
            return Ok(Self {
                owner,
                is_interface: false,
            });
        }
        let mut owner = None;
        let mut is_interface = false;
        for meta in Punctuated::<Meta, Token![,]>::parse_terminated(input)? {
            let Meta::NameValue(nv) = meta else {
                return Err(syn::Error::new_spanned(
                    meta,
                    "expected `\"pkg/Class\"`, `class = \"pkg/Class\"`, or `interface = \"pkg/Iface\"`",
                ));
            };
            let Some(ident) = nv.path.get_ident().map(ToString::to_string) else {
                return Err(syn::Error::new_spanned(
                    nv.path,
                    "unknown mocha_java option",
                ));
            };
            let Expr::Lit(ExprLit {
                lit: Lit::Str(lit), ..
            }) = &nv.value
            else {
                return Err(syn::Error::new_spanned(nv.value, "expected string literal"));
            };
            match ident.as_str() {
                "class" => {
                    owner = Some(lit.clone());
                    is_interface = false;
                }
                "interface" => {
                    owner = Some(lit.clone());
                    is_interface = true;
                }
                _ => {
                    return Err(syn::Error::new_spanned(
                        nv.path,
                        format!("unknown mocha_java option `{ident}`"),
                    ));
                }
            }
        }
        let owner = owner.ok_or_else(|| {
            syn::Error::new(
                Span::call_site(),
                "#[mocha_java] requires a class or interface name",
            )
        })?;
        Ok(Self {
            owner,
            is_interface,
        })
    }
}

struct MethodAttrOverrides {
    java_name: Option<String>,
    descriptor: Option<String>,
}

fn parse_method_overrides(attrs: &[syn::Attribute]) -> syn::Result<MethodAttrOverrides> {
    let mut java_name = None;
    let mut descriptor = None;
    for attr in attrs {
        if !attr.path().is_ident("java") {
            continue;
        }
        let metas = attr.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)?;
        for meta in metas {
            let Meta::NameValue(nv) = meta else {
                return Err(syn::Error::new_spanned(
                    meta,
                    "expected `name = \"...\"` or `descriptor = \"...\"`",
                ));
            };
            let Some(ident) = nv.path.get_ident().map(ToString::to_string) else {
                return Err(syn::Error::new_spanned(nv.path, "unknown #[java] option"));
            };
            let Expr::Lit(ExprLit {
                lit: Lit::Str(lit), ..
            }) = &nv.value
            else {
                return Err(syn::Error::new_spanned(nv.value, "expected string literal"));
            };
            match ident.as_str() {
                "name" => java_name = Some(lit.value()),
                "descriptor" => descriptor = Some(lit.value()),
                _ => {
                    return Err(syn::Error::new_spanned(
                        nv.path,
                        format!("unknown #[java] option `{ident}`"),
                    ));
                }
            }
        }
    }
    Ok(MethodAttrOverrides {
        java_name,
        descriptor,
    })
}

pub(crate) fn expand_java_binding(
    args: JavaClassArgs,
    item: ItemTrait,
) -> syn::Result<TokenStream2> {
    let vis = &item.vis;
    let ident = &item.ident;
    let owner = args.owner.value().trim().replace('.', "/");
    if owner.is_empty() {
        return Err(syn::Error::new_spanned(
            args.owner,
            "#[mocha_java] class/interface name must not be empty",
        ));
    }

    let mut emitters = Vec::new();
    for member in &item.items {
        let TraitItem::Fn(method) = member else {
            return Err(syn::Error::new_spanned(
                member,
                "#[mocha_java] trait may only contain method declarations",
            ));
        };
        let overrides = parse_method_overrides(&method.attrs)?;
        let rust_name = method.sig.ident.to_string();
        let java_name = overrides.java_name.unwrap_or_else(|| rust_name.clone());
        let emit_ident = format_ident!("__mocha_emit_{rust_name}");

        let mut is_instance = false;
        let mut derived_desc = String::from("(");
        for input in &method.sig.inputs {
            match input {
                FnArg::Receiver(_) => {
                    is_instance = true;
                }
                FnArg::Typed(pat_type) => {
                    let ty = parse_val_type(&pat_type.ty)?;
                    derived_desc.push_str(ty.jvm_descriptor());
                }
            }
        }
        let ret_ty = match &method.sig.output {
            ReturnType::Default => JvmValType::Void,
            ReturnType::Type(_, ty) => parse_val_type(ty)?,
        };
        derived_desc.push(')');
        derived_desc.push_str(ret_ty.jvm_descriptor());

        let descriptor = overrides.descriptor.unwrap_or(derived_desc);
        let invoke_tokens = if !is_instance {
            quote! { code.invoke_static(#owner, #java_name, #descriptor); }
        } else if args.is_interface {
            quote! { code.invoke_interface(#owner, #java_name, #descriptor); }
        } else {
            quote! { code.invoke_virtual(#owner, #java_name, #descriptor); }
        };
        let ret_kind = ret_ty.java_value_kind_tokens();

        emitters.push(quote! {
            #[doc(hidden)]
            #[allow(non_snake_case)]
            pub fn #emit_ident(
                code: &mut ::mocha_bytecode::CodeBuilder,
            ) -> ::mocha_plugin_sdk::__private::JavaValueKind {
                #invoke_tokens
                #ret_kind
            }
        });
    }

    Ok(quote! {
        #[allow(non_camel_case_types)]
        #vis struct #ident;

        impl #ident {
            pub const CLASS_NAME: &'static str = #owner;

            #(#emitters)*
        }
    })
}
