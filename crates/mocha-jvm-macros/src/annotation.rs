use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{
    Attribute, Fields, ItemStruct, LitStr, Meta, Token, Type,
    punctuated::Punctuated,
};

use crate::parse::expression_string;

/// Expands `#[mocha_annotation("com/example/MyAnno")]` on a struct, generating
/// `impl From<Struct> for mocha_bytecode::AnnotationSpec`.
///
/// Supports:
/// - Unit structs (`struct SubscribeEvent;`) -> marker annotation
/// - Single-field tuple structs (`struct SortingIndex(pub i32);`) -> `value = self.0`
/// - Named structs with optional `#[java(name = "...")]` and `Option<T>` fields
pub(crate) fn expand_annotation(
    type_name: LitStr,
    mut item: ItemStruct,
) -> syn::Result<TokenStream2> {
    let raw_type = type_name.value();
    if raw_type.trim().is_empty() {
        return Err(syn::Error::new_spanned(
            type_name,
            "#[mocha_annotation] requires a non-empty JVM annotation type name",
        ));
    }
    if !item.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &item.generics,
            "#[mocha_annotation] structs cannot be generic",
        ));
    }

    let struct_ident = item.ident.clone();
    let body = match &mut item.fields {
        Fields::Unit => quote! {
            ::mocha_bytecode::AnnotationSpec::new(#type_name)
        },
        Fields::Unnamed(fields) => {
            if fields.unnamed.len() != 1 {
                return Err(syn::Error::new_spanned(
                    fields,
                    "#[mocha_annotation] tuple structs must have exactly one field (for `value`)",
                ));
            }
            let is_option = is_option_type(&fields.unnamed[0].ty);
            if is_option {
                quote! {
                    let mut __spec = ::mocha_bytecode::AnnotationSpec::new(#type_name);
                    if let ::core::option::Option::Some(__v) = __this.0 {
                        __spec = __spec.value(__v);
                    }
                    __spec
                }
            } else {
                quote! {
                    ::mocha_bytecode::AnnotationSpec::new(#type_name).value(__this.0)
                }
            }
        }
        Fields::Named(fields) => {
            let mut stmts = Vec::with_capacity(fields.named.len());
            for field in &mut fields.named {
                let field_ident = field
                    .ident
                    .clone()
                    .expect("named struct field has an identifier");
                let java_name = extract_java_name(&mut field.attrs)?
                    .unwrap_or_else(|| field_ident.to_string());
                if is_option_type(&field.ty) {
                    stmts.push(quote! {
                        if let ::core::option::Option::Some(__v) = __this.#field_ident {
                            __spec = __spec.attr(#java_name, __v);
                        }
                    });
                } else {
                    stmts.push(quote! {
                        __spec = __spec.attr(#java_name, __this.#field_ident);
                    });
                }
            }
            quote! {
                let mut __spec = ::mocha_bytecode::AnnotationSpec::new(#type_name);
                #(#stmts)*
                __spec
            }
        }
    };

    Ok(quote! {
        #item

        impl ::core::convert::From<#struct_ident> for ::mocha_bytecode::AnnotationSpec {
            fn from(__this: #struct_ident) -> Self {
                let _ = &__this;
                #body
            }
        }
    })
}

fn extract_java_name(attrs: &mut Vec<Attribute>) -> syn::Result<Option<String>> {
    let mut name = None;
    let mut kept = Vec::with_capacity(attrs.len());
    for attr in attrs.drain(..) {
        if attr.path().is_ident("java") {
            let metas = attr.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)?;
            for meta in metas {
                let Meta::NameValue(nv) = meta else {
                    return Err(syn::Error::new_spanned(
                        meta,
                        "expected `name = \"...\"` inside `#[java(...)]`",
                    ));
                };
                if nv.path.is_ident("name") {
                    name = Some(expression_string(&nv.value)?.value());
                } else {
                    return Err(syn::Error::new_spanned(
                        nv.path,
                        "unknown option inside `#[java(...)]`; expected `name`",
                    ));
                }
            }
        } else {
            kept.push(attr);
        }
    }
    *attrs = kept;
    Ok(name)
}

fn is_option_type(ty: &Type) -> bool {
    let Type::Path(path) = ty else {
        return false;
    };
    path.path
        .segments
        .last()
        .is_some_and(|seg| seg.ident == "Option")
}
