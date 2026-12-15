use std::collections::HashSet;

use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{Expr, Fields, ItemStruct, Visibility};

use crate::jvm::{
    ClassRef, JvmClassArgs, annotation, extract_java_method_name,
    shadow::ident_text,
    strip_mocha_attrs,
    types::{JvmValType, parse_val_type, type_descriptor_tokens},
};

pub(super) fn expand_jvm_class(
    args: JvmClassArgs,
    mut item: ItemStruct,
) -> syn::Result<TokenStream2> {
    if !item.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            item.generics,
            "#[mocha_class] structs cannot have generic parameters",
        ));
    }
    if item.generics.where_clause.is_some() {
        return Err(syn::Error::new_spanned(
            item.generics.where_clause,
            "#[mocha_class] structs cannot have a where clause",
        ));
    }

    let class_name: TokenStream2 = match &args.class_name {
        Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(lit),
            ..
        }) => {
            let normalized = lit.value().trim().replace('.', "/");
            if normalized.is_empty() {
                return Err(syn::Error::new_spanned(
                    lit,
                    "#[mocha_class] requires a non-empty class name",
                ));
            }
            quote!(#normalized)
        }
        other => quote!(#other),
    };
    let super_tokens = match &args.extends {
        Some(class_ref) => class_ref.to_tokens(),
        None => quote!("java/lang/Object"),
    };
    let interface_tokens = args
        .implements
        .iter()
        .map(ClassRef::to_tokens)
        .collect::<Vec<_>>();
    let class_annotations = annotation::extract_jvm_annotations(&mut item.attrs)?;
    let class_attrs = strip_mocha_attrs(&item.attrs);
    let rt = crate::parse::runtime_crate();

    let ident = item.ident.clone();
    let vis = item.vis.clone();
    let mut field_specs = Vec::new();
    let mut field_kind_arms = Vec::new();
    let mut field_descriptor_arms = Vec::new();
    let mut field_get_arms = Vec::new();
    let mut field_set_arms = Vec::new();
    let mut seen_fields = HashSet::new();

    let fields = match item.fields.clone() {
        Fields::Unit => Fields::Unit,
        Fields::Named(named) => {
            let mut out = syn::punctuated::Punctuated::new();
            for mut field in named.named {
                let field_ident = field.ident.clone().expect("named field has an ident");
                let rust_name = ident_text(&field_ident);
                if rust_name.starts_with("__mocha_") {
                    return Err(syn::Error::new_spanned(
                        &field_ident,
                        "#[mocha_class] field names starting with `__mocha_` are reserved",
                    ));
                }
                if !seen_fields.insert(rust_name.clone()) {
                    return Err(syn::Error::new_spanned(
                        &field_ident,
                        format!("duplicate #[mocha_class] field `{rust_name}`"),
                    ));
                }
                let field_annotations = annotation::extract_jvm_annotations(&mut field.attrs)?;
                let java_override = extract_java_method_name(&mut field.attrs)?;
                let jvm_name = java_override.unwrap_or_else(|| rust_name.clone());
                let ty = parse_val_type(&field.ty)?;
                if ty == JvmValType::Void {
                    return Err(syn::Error::new_spanned(
                        &field.ty,
                        "#[mocha_class] fields cannot have type `()`",
                    ));
                }
                let descriptor = type_descriptor_tokens(&field.ty)?;
                let is_private = matches!(field.vis, Visibility::Inherited);
                let vis_flag = if is_private {
                    quote!(#rt::mocha_bytecode::FieldAccessFlags::PRIVATE)
                } else {
                    quote!(#rt::mocha_bytecode::FieldAccessFlags::PUBLIC)
                };
                let kind = ty.java_value_kind_tokens();
                field_specs.push(quote! {
                    .field(
                        #rt::mocha_bytecode::FieldSpec::new(
                            #jvm_name,
                            #descriptor,
                            #vis_flag,
                        )
                        #(#field_annotations)*
                    )
                });
                field_kind_arms.push(quote! { #rust_name => #kind, });
                field_descriptor_arms.push(quote! { #rust_name => #descriptor, });
                field_get_arms.push(quote! {
                    #rust_name => {
                        let __desc: ::std::string::String = #descriptor;
                        code.get_field(Self::CLASS_NAME, #jvm_name, &__desc);
                        #kind
                    }
                });
                field_set_arms.push(quote! {
                    #rust_name => {
                        let __desc: ::std::string::String = #descriptor;
                        code.put_field(Self::CLASS_NAME, #jvm_name, &__desc);
                        #rt::__private::JavaValueKind::Void
                    }
                });
                field.attrs = strip_mocha_attrs(&field.attrs);
                out.push(field);
            }
            Fields::Named(syn::FieldsNamed {
                brace_token: named.brace_token,
                named: out,
            })
        }
        Fields::Unnamed(fields) => {
            return Err(syn::Error::new_spanned(
                fields,
                "#[mocha_class] structs must use named fields or be unit structs",
            ));
        }
    };

    let emitted_struct = match fields {
        Fields::Unit => quote! {
            #(#class_attrs)*
            #vis struct #ident;
        },
        Fields::Named(named) => quote! {
            #(#class_attrs)*
            #vis struct #ident #named
        },
        Fields::Unnamed(_) => unreachable!("rejected above"),
    };
    let super_call = if args.extends.is_some() {
        quote!(.super_class(Self::__MOCHA_SUPER_CLASS))
    } else {
        quote!()
    };
    let interface_calls = interface_tokens
        .iter()
        .map(|iface| quote!(.interface(#iface)));

    Ok(quote! {
        #emitted_struct

        impl #ident {
            pub const CLASS_NAME: &'static str = #class_name;

            #[doc(hidden)]
            pub const __MOCHA_SUPER_CLASS: &'static str = #super_tokens;

            #[allow(dead_code)]
            pub fn descriptor() -> ::std::string::String {
                ::std::format!("L{};", Self::CLASS_NAME)
            }

            #rt::__if_pack! {
                #[doc(hidden)]
                #[allow(dead_code)]
                pub fn __mocha_base_class_builder() -> #rt::mocha_bytecode::ClassBuilder {
                    #rt::mocha_bytecode::ClassBuilder::new(Self::CLASS_NAME)
                        .source_file(::core::file!())
                        #super_call
                        #(#interface_calls)*
                        #(#class_annotations)*
                        #(#field_specs)*
                }

                #[doc(hidden)]
                #[allow(dead_code)]
                pub fn __mocha_field_kind(field: &str) -> #rt::__private::JavaValueKind {
                    match field {
                        #(#field_kind_arms)*
                        other => panic!("unknown JVM field `{other}` on {}", Self::CLASS_NAME),
                    }
                }

                #[doc(hidden)]
                #[allow(dead_code)]
                pub fn __mocha_field_descriptor(field: &str) -> ::std::string::String {
                    match field {
                        #(#field_descriptor_arms)*
                        other => panic!("unknown JVM field `{other}` on {}", Self::CLASS_NAME),
                    }
                }

                #[doc(hidden)]
                #[allow(dead_code)]
                pub fn __mocha_get_field(
                    field: &str,
                    code: &mut #rt::mocha_bytecode::CodeBuilder,
                ) -> #rt::__private::JavaValueKind {
                    match field {
                        #(#field_get_arms)*
                        other => panic!("unknown JVM field `{other}` on {}", Self::CLASS_NAME),
                    }
                }

                #[doc(hidden)]
                #[allow(dead_code)]
                pub fn __mocha_set_field(
                    field: &str,
                    code: &mut #rt::mocha_bytecode::CodeBuilder,
                ) -> #rt::__private::JavaValueKind {
                    match field {
                        #(#field_set_arms)*
                        other => panic!("unknown JVM field `{other}` on {}", Self::CLASS_NAME),
                    }
                }
            }
        }

        impl #rt::JvmClass for #ident {
            const CLASS_NAME: &'static str = Self::CLASS_NAME;
        }
    })
}
