//! `#[mocha_java("pkg/Class")]` / `#[mocha_java(interface = "pkg/Iface")]`
//! macro for declaring reusable, cross-module Java method and field bindings
//! (with optional access widening rules) consumed by `#[mocha_jvm]`,
//! `#[mocha_jvm_class]`, and `#[mocha_jvm_inject]`.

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
    widen: Option<String>,
}

impl Parse for JavaClassArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut owner = None;
        let mut is_interface = false;
        let mut widen = None;

        if input.peek(LitStr) {
            owner = Some(input.parse::<LitStr>()?);
            if input.peek(Token![,]) {
                let _comma: Token![,] = input.parse()?;
            }
        }

        if !input.is_empty() {
            for meta in Punctuated::<Meta, Token![,]>::parse_terminated(input)? {
                let Meta::NameValue(nv) = meta else {
                    return Err(syn::Error::new_spanned(
                        meta,
                        "expected `\"pkg/Class\"`, `class = \"pkg/Class\"`, `interface = \"pkg/Iface\"`, or `widen = \"accessible\" | \"extendable\"`",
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
                    "widen" => {
                        let value = lit.value();
                        if !matches!(value.as_str(), "accessible" | "extendable") {
                            return Err(syn::Error::new_spanned(
                                lit,
                                "class `widen` must be `\"accessible\"` or `\"extendable\"`",
                            ));
                        }
                        widen = Some(value);
                    }
                    _ => {
                        return Err(syn::Error::new_spanned(
                            nv.path,
                            format!("unknown mocha_java option `{ident}`"),
                        ));
                    }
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
            widen,
        })
    }
}

struct MemberAttrOverrides {
    java_name: Option<String>,
    descriptor: Option<String>,
    field: Option<Option<String>>,
    setter: bool,
    widen: Option<(String, Span)>,
}

fn parse_member_overrides(attrs: &[syn::Attribute]) -> syn::Result<MemberAttrOverrides> {
    let mut java_name = None;
    let mut descriptor = None;
    let mut field = None;
    let mut setter = false;
    let mut widen = None;

    for attr in attrs {
        if !attr.path().is_ident("java") {
            continue;
        }
        let metas = attr.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)?;
        for meta in metas {
            match meta {
                Meta::Path(path) => {
                    if path.is_ident("field") {
                        field = Some(None);
                    } else if path.is_ident("setter") {
                        setter = true;
                    } else {
                        return Err(syn::Error::new_spanned(
                            path,
                            "unknown #[java] flag; expected `field` or `setter`",
                        ));
                    }
                }
                Meta::NameValue(nv) => {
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
                        "field" => field = Some(Some(lit.value())),
                        "widen" => widen = Some((lit.value(), lit.span())),
                        _ => {
                            return Err(syn::Error::new_spanned(
                                nv.path,
                                format!("unknown #[java] option `{ident}`"),
                            ));
                        }
                    }
                }
                other => {
                    return Err(syn::Error::new_spanned(
                        other,
                        "expected `name = \"...\"`, `descriptor = \"...\"`, `field`, `field = \"...\"`, `setter`, or `widen = \"...\"`",
                    ));
                }
            }
        }
    }

    Ok(MemberAttrOverrides {
        java_name,
        descriptor,
        field,
        setter,
        widen,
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

    let rt = crate::parse::runtime_crate();
    let class_widen_tokens = match args.widen.as_deref() {
        Some("accessible") => quote! { ::core::option::Option::Some(#rt::mocha_bytecode::ClassWiden::Accessible) },
        Some("extendable") => quote! { ::core::option::Option::Some(#rt::mocha_bytecode::ClassWiden::Extendable) },
        _ => quote! { ::core::option::Option::None },
    };

    let mut emitters = Vec::new();
    let mut widen_methods = Vec::new();
    let mut widen_fields = Vec::new();

    for member in &item.items {
        let TraitItem::Fn(method) = member else {
            return Err(syn::Error::new_spanned(
                member,
                "#[mocha_java] trait may only contain method declarations",
            ));
        };
        let overrides = parse_member_overrides(&method.attrs)?;
        let raw_rust_name = method.sig.ident.to_string();
        let rust_name = raw_rust_name
            .strip_prefix("r#")
            .unwrap_or(&raw_rust_name)
            .to_string();
        let emit_ident = format_ident!("__mocha_emit_{rust_name}");

        let mut is_instance = false;
        let mut param_types = Vec::new();
        for input in &method.sig.inputs {
            match input {
                FnArg::Receiver(_) => {
                    is_instance = true;
                }
                FnArg::Typed(pat_type) => {
                    param_types.push(parse_val_type(&pat_type.ty)?);
                }
            }
        }
        let ret_ty = match &method.sig.output {
            ReturnType::Default => JvmValType::Void,
            ReturnType::Type(_, ty) => parse_val_type(ty)?,
        };

        if let Some(explicit_field_name) = overrides.field {
            let field_name = explicit_field_name
                .or(overrides.java_name)
                .unwrap_or_else(|| rust_name.clone());

            let (field_desc, op_tokens, ret_kind) = if overrides.setter {
                if param_types.len() != 1 || ret_ty != JvmValType::Void {
                    return Err(syn::Error::new_spanned(
                        &method.sig,
                        "#[java(field, setter)] must take exactly one value parameter and return `()`",
                    ));
                }
                let desc = overrides
                    .descriptor
                    .unwrap_or_else(|| param_types[0].jvm_descriptor().to_string());
                let op = if is_instance {
                    quote! { code.put_field(#owner, #field_name, #desc); }
                } else {
                    quote! { code.put_static(#owner, #field_name, #desc); }
                };
                (desc, op, JvmValType::Void.java_value_kind_tokens())
            } else {
                if !param_types.is_empty() || ret_ty == JvmValType::Void {
                    return Err(syn::Error::new_spanned(
                        &method.sig,
                        "#[java(field)] getter must take no value parameters and return a non-void type",
                    ));
                }
                let desc = overrides
                    .descriptor
                    .unwrap_or_else(|| ret_ty.jvm_descriptor().to_string());
                let op = if is_instance {
                    quote! { code.get_field(#owner, #field_name, #desc); }
                } else {
                    quote! { code.get_static(#owner, #field_name, #desc); }
                };
                (desc, op, ret_ty.java_value_kind_tokens())
            };

            if let Some((mode, span)) = overrides.widen {
                let access = match mode.as_str() {
                    "accessible" => quote! { #rt::mocha_bytecode::FieldWiden::Accessible },
                    "mutable" => quote! { #rt::mocha_bytecode::FieldWiden::Mutable },
                    _ => {
                        return Err(syn::Error::new(
                            span,
                            "field `widen` must be `\"accessible\"` or `\"mutable\"`",
                        ));
                    }
                };
                widen_fields.push(quote! {
                    #rt::mocha_bytecode::FieldAccessWiden {
                        name: ::std::string::String::from(#field_name),
                        descriptor: ::std::string::String::from(#field_desc),
                        access: #access,
                    }
                });
            }

            emitters.push(quote! {
                #[doc(hidden)]
                #[inline]
                #[allow(non_snake_case)]
                pub fn #emit_ident(
                    code: &mut #rt::mocha_bytecode::CodeBuilder,
                ) -> #rt::__private::JavaValueKind {
                    #op_tokens
                    #ret_kind
                }
            });
            continue;
        }

        if overrides.setter {
            return Err(syn::Error::new_spanned(
                &method.sig,
                "`setter` is only valid together with `field`",
            ));
        }

        let java_name = overrides.java_name.unwrap_or_else(|| rust_name.clone());
        let mut derived_desc = String::from("(");
        for ty in &param_types {
            derived_desc.push_str(ty.jvm_descriptor());
        }
        derived_desc.push(')');
        derived_desc.push_str(ret_ty.jvm_descriptor());
        let descriptor = overrides.descriptor.unwrap_or(derived_desc);

        if let Some((mode, span)) = overrides.widen {
            let access = match mode.as_str() {
                "accessible" => quote! { #rt::mocha_bytecode::MethodWiden::Accessible },
                "extendable" => quote! { #rt::mocha_bytecode::MethodWiden::Extendable },
                _ => {
                    return Err(syn::Error::new(
                        span,
                        "method `widen` must be `\"accessible\"` or `\"extendable\"`",
                    ));
                }
            };
            widen_methods.push(quote! {
                #rt::mocha_bytecode::MethodAccessWiden {
                    name: ::std::string::String::from(#java_name),
                    descriptor: ::std::string::String::from(#descriptor),
                    access: #access,
                }
            });
        }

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
            #[inline]
            #[allow(dead_code, non_snake_case)]
            pub fn #emit_ident(
                code: &mut #rt::mocha_bytecode::CodeBuilder,
            ) -> #rt::__private::JavaValueKind {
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

            #rt::__if_pack! {
                /// Returns the access-widening rules declared on this binding and its members.
                #[inline]
                pub fn widen_spec() -> #rt::mocha_bytecode::ClassAccessWiden {
                    #rt::mocha_bytecode::ClassAccessWiden {
                        class: ::std::string::String::from(#owner),
                        access: #class_widen_tokens,
                        methods: ::std::vec![#(#widen_methods),*],
                        fields: ::std::vec![#(#widen_fields),*],
                    }
                }

                #(#emitters)*
            }
        }
    })
}
