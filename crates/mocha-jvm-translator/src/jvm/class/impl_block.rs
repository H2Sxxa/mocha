use std::collections::{HashMap, HashSet};

use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::{
    Expr, FnArg, Ident, ImplItem, ItemFn, ItemImpl, PathArguments, Type, Visibility,
    visit_mut::VisitMut,
};

use crate::jvm::{
    MethodKind, annotation,
    class::{
        constructor::{
            count_non_receiver_params, extract_constructor_fields, extract_super_args, returns_self,
        },
        method_signature::{derive_method_descriptor, validate_impl_method},
        static_field::{is_jvm_static_new, jvm_static_inner_type},
    },
    expand_jvm_fn_with_siblings, extract_java_method_name, extract_java_signature,
    resolve_string_consts,
    shadow::{TypecheckShadowVisitor, ident_text, strip_param_mutability},
    strip_mocha_attrs,
    translator::{Binding, SiblingMethod, SyntaxRegistry},
    types::{self, JvmValType, parse_val_type, type_descriptor_tokens},
};

struct MethodMeta {
    rust_name: String,
    builder_ident: Ident,
    jvm_name: String,
    descriptor: TokenStream2,
    return_descriptor: TokenStream2,
    return_type: JvmValType,
    is_ctor: bool,
    has_receiver: bool,
    is_private: bool,
    annotations: Vec<TokenStream2>,
    parameter_names: Vec<String>,
    signature: Option<String>,
}

fn rust_param_to_java_camel(raw: &str) -> String {
    let trimmed = raw.trim_start_matches('_');
    if trimmed.is_empty() {
        return "arg".to_string();
    }
    let mut out = String::with_capacity(trimmed.len());
    let mut upper_next = false;
    for ch in trimmed.chars() {
        if ch == '_' {
            if !out.is_empty() {
                upper_next = true;
            }
            continue;
        }
        if upper_next {
            for uc in ch.to_uppercase() {
                out.push(uc);
            }
            upper_next = false;
        } else {
            out.push(ch);
        }
    }
    if out.is_empty() {
        "arg".to_string()
    } else {
        out
    }
}

pub(super) fn expand_jvm_class_impl_with_registry(
    mut item: ItemImpl,
    registry: &SyntaxRegistry,
) -> syn::Result<TokenStream2> {
    if item.trait_.is_some() {
        return Err(syn::Error::new_spanned(
            &item,
            "#[mocha_class_impl] cannot be used on trait implementations",
        ));
    }
    if !item.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            item.generics,
            "#[mocha_class_impl] blocks cannot be generic",
        ));
    }
    if item.generics.where_clause.is_some() {
        return Err(syn::Error::new_spanned(
            item.generics.where_clause,
            "#[mocha_class_impl] blocks cannot have a where clause",
        ));
    }
    let Type::Path(self_type_path) = item.self_ty.as_ref() else {
        return Err(syn::Error::new_spanned(
            &item.self_ty,
            "#[mocha_class_impl] requires a concrete class type path",
        ));
    };
    if self_type_path.qself.is_some() {
        return Err(syn::Error::new_spanned(
            &item.self_ty,
            "#[mocha_class_impl] requires a concrete class type path",
        ));
    }
    if let Some(last) = self_type_path.path.segments.last()
        && !matches!(last.arguments, PathArguments::None)
    {
        return Err(syn::Error::new_spanned(
            &last.arguments,
            "#[mocha_class_impl] cannot target a generic class",
        ));
    }
    let self_ty = (*item.self_ty).clone();
    let self_ident = self_type_path
        .path
        .segments
        .last()
        .expect("type path has a last segment")
        .ident
        .clone();
    let rt = crate::parse::runtime_crate();

    let mut bindings: HashMap<String, Binding> = HashMap::new();
    let mut const_strings_raw: HashMap<String, Expr> = HashMap::new();
    let mut class_rust_types: HashMap<String, Type> = HashMap::new();
    let mut const_items = Vec::new();
    let mut fn_items = Vec::new();
    let mut static_field_specs = Vec::new();
    let mut static_kind_arms = Vec::new();
    let mut static_descriptor_arms = Vec::new();
    let mut static_get_arms = Vec::new();
    let mut static_set_arms = Vec::new();

    for impl_item in std::mem::take(&mut item.items) {
        match impl_item {
            ImplItem::Const(mut const_item) => {
                if !const_item.generics.params.is_empty() {
                    return Err(syn::Error::new_spanned(
                        const_item.generics,
                        "#[mocha_class_impl] constants cannot be generic",
                    ));
                }
                let annotations = annotation::extract_jvm_annotations(&mut const_item.attrs)?;
                let java_override = extract_java_method_name(&mut const_item.attrs)?;
                let ident = const_item.ident.clone();
                let rust_name = ident_text(&ident);
                if rust_name.starts_with("__mocha_") {
                    return Err(syn::Error::new_spanned(
                        &ident,
                        "#[mocha_class_impl] item names starting with `__mocha_` are reserved",
                    ));
                }
                if let Some(inner_ty) = jvm_static_inner_type(&const_item.ty) {
                    if !is_jvm_static_new(&const_item.expr) {
                        return Err(syn::Error::new_spanned(
                            &const_item.expr,
                            "`JvmStatic<T>` constants must be initialized with `JvmStatic::new()`",
                        ));
                    }
                    let ty = parse_val_type(inner_ty)?;
                    if ty == JvmValType::Void {
                        return Err(syn::Error::new_spanned(
                            inner_ty,
                            "`JvmStatic<T>` cannot store `()`",
                        ));
                    }
                    let descriptor = type_descriptor_tokens(inner_ty)?;
                    let jvm_name = java_override.unwrap_or_else(|| rust_name.clone());
                    let is_private = matches!(const_item.vis, Visibility::Inherited);
                    let flags = if is_private {
                        quote!(
                            #rt::mocha_bytecode::FieldAccessFlags::PRIVATE
                                | #rt::mocha_bytecode::FieldAccessFlags::STATIC
                        )
                    } else {
                        quote!(
                            #rt::mocha_bytecode::FieldAccessFlags::PUBLIC
                                | #rt::mocha_bytecode::FieldAccessFlags::STATIC
                        )
                    };
                    let kind = ty.java_value_kind_tokens();
                    static_field_specs.push(quote! {
                        .field(
                            #rt::mocha_bytecode::FieldSpec::new(
                                #jvm_name,
                                #descriptor,
                                #flags,
                            )
                            #(#annotations)*
                        )
                    });
                    static_kind_arms.push(quote! { #rust_name => #kind, });
                    static_descriptor_arms.push(quote! { #rust_name => #descriptor, });
                    static_get_arms.push(quote! {
                        #rust_name => {
                            let __desc: ::std::string::String = #descriptor;
                            code.get_static(Self::CLASS_NAME, #jvm_name, &__desc);
                            #kind
                        }
                    });
                    static_set_arms.push(quote! {
                        #rust_name => {
                            let __desc: ::std::string::String = #descriptor;
                            code.put_static(Self::CLASS_NAME, #jvm_name, &__desc);
                            #rt::__private::JavaValueKind::Void
                        }
                    });
                    bindings.insert(
                        rust_name.clone(),
                        Binding::StaticField {
                            owner: quote!(Self::CLASS_NAME),
                            rust_name: rust_name.clone(),
                            name: jvm_name,
                            descriptor,
                            ty,
                        },
                    );
                    class_rust_types.insert(rust_name, inner_ty.clone());
                    const_item.attrs = strip_mocha_attrs(&const_item.attrs);
                    const_items.push(quote!(#const_item));
                    continue;
                }

                let ty = parse_val_type(&const_item.ty)?;
                if !matches!(
                    ty,
                    JvmValType::Int
                        | JvmValType::Long
                        | JvmValType::Float
                        | JvmValType::Double
                        | JvmValType::StringRef
                ) {
                    return Err(syn::Error::new_spanned(
                        &const_item.ty,
                        "#[mocha_class_impl] constants must be primitives, bool, or string values",
                    ));
                }
                if ty == JvmValType::StringRef {
                    const_strings_raw.insert(rust_name.clone(), const_item.expr.clone());
                }
                class_rust_types.insert(rust_name.clone(), const_item.ty.clone());
                bindings.insert(
                    rust_name,
                    Binding::RustConst {
                        value: quote!(Self::#ident),
                        ty,
                    },
                );
                const_item.attrs = strip_mocha_attrs(&const_item.attrs);
                const_items.push(quote!(#const_item));
            }
            ImplItem::Fn(impl_fn) => fn_items.push(impl_fn),
            other => {
                return Err(syn::Error::new_spanned(
                    other,
                    "#[mocha_class_impl] impl blocks may only contain `const` and `fn` items",
                ));
            }
        }
    }
    let const_strings = resolve_string_consts(&const_strings_raw);

    let mut siblings = HashMap::new();
    let mut seen_methods = HashSet::new();
    for impl_fn in &fn_items {
        let rust_name = ident_text(&impl_fn.sig.ident);
        let has_receiver = matches!(impl_fn.sig.inputs.first(), Some(FnArg::Receiver(_)));
        let is_ctor = rust_name == "new" && !has_receiver;
        let (descriptor, return_type) = derive_method_descriptor(impl_fn, is_ctor)?;
        if !seen_methods.insert(rust_name.clone()) {
            return Err(syn::Error::new_spanned(
                &impl_fn.sig.ident,
                format!("duplicate #[mocha_class_impl] method `{rust_name}`"),
            ));
        }
        if !is_ctor && !has_receiver {
            siblings.insert(
                rust_name,
                SiblingMethod {
                    owner: quote!(Self::CLASS_NAME),
                    descriptor,
                    return_type,
                },
            );
        }
    }

    let mut builder_impls = Vec::new();
    let mut user_stubs = Vec::new();
    let mut shadow_trait_sigs = Vec::new();
    let mut shadow_impl_methods = Vec::new();
    let mut method_metas = Vec::new();
    let sibling_names = siblings.keys().cloned().collect::<HashSet<_>>();

    for impl_fn in fn_items {
        let mut attrs = impl_fn.attrs.clone();
        let annotations = annotation::extract_jvm_annotations(&mut attrs)?;
        let java_override = extract_java_method_name(&mut attrs)?;
        let java_signature = extract_java_signature(&mut attrs)?;
        let (super_args, attrs) = extract_super_args(attrs)?;
        let fn_ident = impl_fn.sig.ident.clone();
        let rust_name = ident_text(&fn_ident);
        if rust_name.starts_with("__mocha_") {
            return Err(syn::Error::new_spanned(
                &fn_ident,
                "#[mocha_class_impl] method names starting with `__mocha_` are reserved",
            ));
        }
        validate_impl_method(&impl_fn.sig)?;
        let has_receiver = matches!(impl_fn.sig.inputs.first(), Some(FnArg::Receiver(_)));
        let is_ctor = rust_name == "new" && !has_receiver;
        if has_receiver && rust_name == "new" {
            return Err(syn::Error::new_spanned(
                &impl_fn.sig.inputs,
                "constructor `new` cannot take `self`",
            ));
        }
        if is_ctor && !returns_self(&impl_fn.sig.output, &self_ty) {
            return Err(syn::Error::new_spanned(
                &impl_fn.sig.output,
                "#[mocha_class_impl] constructors must be `pub fn new(...) -> Self`",
            ));
        }
        let is_private = matches!(impl_fn.vis, Visibility::Inherited);
        let jvm_name = java_override.unwrap_or_else(|| rust_name.clone());
        let (descriptor, return_type) = derive_method_descriptor(&impl_fn, is_ctor)?;
        let return_descriptor = if is_ctor {
            quote!(::std::string::String::from("V"))
        } else {
            match &impl_fn.sig.output {
                syn::ReturnType::Default => quote!(::std::string::String::from("V")),
                syn::ReturnType::Type(_, ty) => type_descriptor_tokens(ty)?,
            }
        };

        let mut function = ItemFn {
            attrs: attrs.clone(),
            vis: impl_fn.vis.clone(),
            sig: impl_fn.sig.clone(),
            block: Box::new(impl_fn.block.clone()),
        };
        let kind = if is_ctor {
            if super_args > count_non_receiver_params(&impl_fn.sig) {
                return Err(syn::Error::new_spanned(
                    &impl_fn.sig,
                    format!("`#[super_args({super_args})]` exceeds constructor parameter count"),
                ));
            }
            let init_fields = extract_constructor_fields(&mut function, &self_ty)?;
            MethodKind::Constructor {
                super_args,
                init_fields,
            }
        } else if has_receiver {
            MethodKind::Instance
        } else {
            MethodKind::ClassStatic
        };

        let builder_ident = format_ident!("__mocha_build_{rust_name}");
        let mut method_bindings = bindings.clone();
        let mut rust_types = class_rust_types.clone();
        let mut next_local = u16::from(has_receiver || is_ctor);
        let mut jvm_arg_index = 0usize;
        let mut parameter_names = Vec::new();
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
            if pat_type
                .attrs
                .iter()
                .any(|attr| attr.path().is_ident("rust"))
            {
                return Err(syn::Error::new_spanned(
                    pat_type,
                    "#[mocha_class_impl] methods cannot take `#[rust]` parameters",
                ));
            }
            let syn::Pat::Ident(pat_ident) = pat_type.pat.as_ref() else {
                return Err(syn::Error::new_spanned(
                    &pat_type.pat,
                    "#[mocha_class_impl] parameters must be simple identifiers",
                ));
            };
            let param_name = ident_text(&pat_ident.ident);
            parameter_names.push(rust_param_to_java_camel(&param_name));
            let ty = parse_val_type(&pat_type.ty)?;
            rust_types.insert(param_name.clone(), (*pat_type.ty).clone());
            method_bindings.insert(
                param_name,
                Binding::JvmArg {
                    index: jvm_arg_index,
                    ty,
                    array_elem: types::extract_array_elem_kind(&pat_type.ty)?,
                },
            );
            jvm_arg_index += 1;
            next_local = next_local
                .checked_add(ty.slots())
                .ok_or_else(|| syn::Error::new_spanned(input, "local slot overflow"))?;
        }

        let (builder_tokens, _) = expand_jvm_fn_with_siblings(
            function,
            &siblings,
            &method_bindings,
            &const_strings,
            &rust_types,
            None,
            kind,
            Some(self_ty.clone()),
            Some(builder_ident.clone()),
            registry,
        )?;
        builder_impls.push(quote! {
            #rt::__if_pack! {
                #builder_tokens
            }
        });

        let sig = &impl_fn.sig;
        let fn_vis = &impl_fn.vis;
        let attrs = strip_mocha_attrs(&attrs);
        user_stubs.push(quote! {
            #(#attrs)*
            #[allow(dead_code, unused_variables, unused_mut)]
            #fn_vis #sig {
                ::core::unreachable!("JVM class methods are only valid inside Mocha bytecode")
            }
        });
        let shadow_sig = impl_fn.sig.clone();
        let mut shadow_trait_sig = shadow_sig.clone();
        strip_param_mutability(&mut shadow_trait_sig);
        let mut shadow_block = impl_fn.block.clone();
        TypecheckShadowVisitor {
            self_ty: Some(self_ty.clone()),
            sibling_names: sibling_names.clone(),
        }
        .visit_block_mut(&mut shadow_block);
        shadow_trait_sigs.push(quote!(#shadow_trait_sig;));
        shadow_impl_methods.push(quote!(#shadow_sig #shadow_block));

        method_metas.push(MethodMeta {
            rust_name,
            builder_ident,
            jvm_name,
            descriptor,
            return_descriptor,
            return_type,
            is_ctor,
            has_receiver,
            is_private,
            annotations,
            parameter_names,
            signature: java_signature,
        });
    }

    let mut method_emitters = Vec::new();
    let mut ctor_descriptors = Vec::new();
    let mut method_registrations = Vec::new();
    let mut method_kind_helpers = Vec::new();
    let mut method_descriptor_helpers = Vec::new();
    for meta in &method_metas {
        let jvm_name = &meta.jvm_name;
        let descriptor = &meta.descriptor;
        if meta.is_ctor {
            ctor_descriptors.push(quote! {
                #[doc(hidden)]
                #[allow(dead_code)]
                pub fn __mocha_ctor_descriptor() -> ::std::string::String {
                    #descriptor
                }
            });
        } else {
            let ret_kind = meta.return_type.java_value_kind_tokens();
            let invoke = if meta.has_receiver {
                quote!(code.invoke_virtual(Self::CLASS_NAME, #jvm_name, &__desc);)
            } else {
                quote!(code.invoke_static(Self::CLASS_NAME, #jvm_name, &__desc);)
            };
            let emit_ident = format_ident!("__mocha_emit_{}", meta.rust_name);
            let kind_ident = format_ident!("__mocha_kind_{}", meta.rust_name);
            method_emitters.push(quote! {
                #[doc(hidden)]
                #[allow(dead_code)]
                pub fn #emit_ident(
                    code: &mut #rt::mocha_bytecode::CodeBuilder,
                ) -> #rt::__private::JavaValueKind {
                    let __desc: ::std::string::String = #descriptor;
                    #invoke
                    #ret_kind
                }
            });
            method_kind_helpers.push(quote! {
                #[doc(hidden)]
                #[allow(dead_code)]
                pub fn #kind_ident() -> #rt::__private::JavaValueKind {
                    #ret_kind
                }
            });
            let desc_ident = format_ident!("__mocha_desc_{}", meta.rust_name);
            let return_descriptor = &meta.return_descriptor;
            method_descriptor_helpers.push(quote! {
                #[doc(hidden)]
                #[allow(dead_code)]
                pub fn #desc_ident() -> ::std::string::String {
                    #return_descriptor
                }
            });
        }

        let vis_flag = if meta.is_private {
            quote!(#rt::mocha_bytecode::MethodAccessFlags::PRIVATE)
        } else {
            quote!(#rt::mocha_bytecode::MethodAccessFlags::PUBLIC)
        };
        let access_flags = if meta.is_ctor || meta.has_receiver {
            vis_flag
        } else {
            quote!(#vis_flag | #rt::mocha_bytecode::MethodAccessFlags::STATIC)
        };
        let method_name = if meta.is_ctor {
            quote!("<init>")
        } else {
            quote!(#jvm_name)
        };
        let builder_ident = &meta.builder_ident;
        let code_expr = if meta.is_ctor {
            quote!(Self::#builder_ident())
        } else if meta.return_type == JvmValType::Void {
            quote!({
                let mut __method_code = Self::#builder_ident();
                __method_code.return_void();
                __method_code
            })
        } else {
            quote!(Self::#builder_ident())
        };
        let annotations = &meta.annotations;
        let param_names_builder = if meta.parameter_names.is_empty() {
            quote!()
        } else {
            let names = &meta.parameter_names;
            quote!(.parameter_names([#(#names),*]))
        };
        let signature_builder = match &meta.signature {
            Some(sig) => quote!(.signature(#sig)),
            None => quote!(),
        };
        method_registrations.push(quote! {
            .method(
                #rt::mocha_bytecode::MethodSpec::new(#method_name, #descriptor, #access_flags)
                    #(#annotations)*
                    #param_names_builder
                    #signature_builder
                    .code(#code_expr)
            )
        });
    }

    let static_field_accessors = quote! {
        #[doc(hidden)]
        #[allow(dead_code)]
        pub fn __mocha_static_field_kind(field: &str) -> #rt::__private::JavaValueKind {
            match field {
                #(#static_kind_arms)*
                other => panic!("unknown JVM static field `{other}` on {}", Self::CLASS_NAME),
            }
        }

        #[doc(hidden)]
        #[allow(dead_code)]
        pub fn __mocha_static_field_descriptor(
            field: &str,
        ) -> ::std::string::String {
            match field {
                #(#static_descriptor_arms)*
                other => panic!(
                    "unknown JVM static field `{other}` on {}",
                    Self::CLASS_NAME
                ),
            }
        }

        #[doc(hidden)]
        #[allow(dead_code)]
        pub fn __mocha_get_static_field(
            field: &str,
            code: &mut #rt::mocha_bytecode::CodeBuilder,
        ) -> #rt::__private::JavaValueKind {
            match field {
                #(#static_get_arms)*
                other => panic!("unknown JVM static field `{other}` on {}", Self::CLASS_NAME),
            }
        }

        #[doc(hidden)]
        #[allow(dead_code)]
        pub fn __mocha_set_static_field(
            field: &str,
            code: &mut #rt::mocha_bytecode::CodeBuilder,
        ) -> #rt::__private::JavaValueKind {
            match field {
                #(#static_set_arms)*
                other => panic!("unknown JVM static field `{other}` on {}", Self::CLASS_NAME),
            }
        }
    };

    let auto_class = crate::parse::emit_auto_submit(
        &rt,
        &format!("jvm_class_{self_ident}"),
        quote!(#rt::__private::AutoItem::JvmClass(#self_ty::class_builder)),
    );
    let impl_attrs = &item.attrs;
    let shadow_module = if shadow_impl_methods.is_empty() {
        quote!()
    } else {
        let self_name = ident_text(&self_ident);
        let shadow_mod_ident = format_ident!("__mocha_typecheck_{self_name}");
        let shadow_trait_ident = format_ident!("__MochaTypecheck_{self_name}");
        quote! {
            #[doc(hidden)]
            #[allow(
                dead_code,
                non_snake_case,
                non_camel_case_types,
                unused_variables,
                unused_mut,
                unused_assignments,
                unreachable_code
            )]
            mod #shadow_mod_ident {
                use super::*;

                fn __mocha_same_type<T>(_: &T, _: &T) {}

                trait #shadow_trait_ident: Sized {
                    #(#shadow_trait_sigs)*
                }

                impl #shadow_trait_ident for #self_ty {
                    #(#shadow_impl_methods)*
                }
            }
        }
    };

    Ok(quote! {
        #rt::__if_pack! {
            #auto_class
        }

        #(#impl_attrs)*
        impl #self_ty {
            #(#const_items)*
            #(#user_stubs)*
        }

        #shadow_module

        #(#builder_impls)*

        #rt::__if_pack! {
            impl #self_ty {
                #(#method_emitters)*
                #(#method_kind_helpers)*
                #(#method_descriptor_helpers)*
                #(#ctor_descriptors)*
                #static_field_accessors

                #[doc(hidden)]
                #[allow(dead_code)]
                pub fn class_builder() -> #rt::mocha_bytecode::ClassBuilder {
                    Self::__mocha_base_class_builder()
                        #(#static_field_specs)*
                        #(#method_registrations)*
                }

                #[doc(hidden)]
                #[allow(dead_code)]
                pub fn build_bytes(
                ) -> ::core::result::Result<::std::vec::Vec<u8>, #rt::mocha_bytecode::BuildError> {
                    Self::class_builder().build()
                }
            }
        }
    })
}
