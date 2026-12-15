//! `#[mocha_bind("pkg/Class")]` / `#[mocha_bind(interface = "pkg/Iface")]`
//! macro for declaring reusable, cross-module Java method and field bindings
//! (with optional access widening rules) consumed by BOTH:
//! - Compile-time bytecode emission (`#[mocha_fn]`, `#[mocha_class_impl]`, `#[mocha_jvm_inject]`)
//! - Runtime cached JNI calls from `#[mocha_native]` Rust code (using `OnceLock`-cached
//!   `GlobalRef` / `jfieldID` / `jmethodID` and `*_unchecked` calls with zero per-call lookups).

use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::{FnArg, ItemTrait, ReturnType, TraitItem, Type};

use crate::jvm::{
    JvmValType, parse_val_type, static_type_descriptor_lit, type_descriptor_cow_tokens,
    type_descriptor_tokens,
};

mod args;
mod jni;

pub(crate) use args::JavaClassArgs;
use args::{BindBackendAttr, MemberBackendOverride, parse_member_overrides};
use jni::{JniKind, classify_jni_type, emit_ffm_method_body};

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
            "#[mocha_bind] class/interface name must not be empty",
        ));
    }

    let rt = crate::parse::runtime_crate();
    let _lazy = args.lazy;
    let class_widen_tokens = match args.widen.as_deref() {
        Some("accessible") => {
            quote! { ::core::option::Option::Some(#rt::mocha_bytecode::ClassWiden::Accessible) }
        }
        Some("extendable") => {
            quote! { ::core::option::Option::Some(#rt::mocha_bytecode::ClassWiden::Extendable) }
        }
        _ => quote! { ::core::option::Option::None },
    };

    let mut emitters = Vec::new();
    let mut jni_methods = Vec::new();
    let mut ctor_descriptors = Vec::new();
    let mut method_kind_helpers = Vec::new();
    let mut method_descriptor_helpers = Vec::new();
    let mut typecheck_items = Vec::new();
    let mut widen_methods = Vec::new();
    let mut widen_fields = Vec::new();
    let mut has_ffm_methods = false;
    let mut prewarm_calls = Vec::new();

    for member in &item.items {
        let TraitItem::Fn(method) = member else {
            return Err(syn::Error::new_spanned(
                member,
                "#[mocha_bind] trait may only contain method declarations",
            ));
        };
        let mut clean_method = method.clone();
        clean_method.attrs.clear();
        for input in &mut clean_method.sig.inputs {
            if let FnArg::Typed(pat_type) = input {
                pat_type.attrs.clear();
            }
        }
        typecheck_items.push(quote!(#clean_method));
        let overrides = parse_member_overrides(&method.attrs)?;
        let use_ffm = match overrides.backend {
            Some(MemberBackendOverride::Ffm) => true,
            Some(MemberBackendOverride::Jni | MemberBackendOverride::Bytecode) => false,
            None => matches!(
                args.backend,
                BindBackendAttr::Ffm | BindBackendAttr::FfmDynamic
            ),
        };
        let strict_ffm = matches!(
            args.backend,
            BindBackendAttr::Ffm | BindBackendAttr::FfmDynamic
        ) && overrides.backend != Some(MemberBackendOverride::Jni);
        let fn_ident = &method.sig.ident;
        let raw_rust_name = fn_ident.to_string();
        let rust_name = raw_rust_name
            .strip_prefix("r#")
            .unwrap_or(&raw_rust_name)
            .to_string();
        let emit_ident = format_ident!("__mocha_emit_{rust_name}");

        let mut is_instance = false;
        let mut param_types = Vec::new();
        let mut param_syn_types = Vec::new();
        for input in &method.sig.inputs {
            match input {
                FnArg::Receiver(_) => {
                    is_instance = true;
                }
                FnArg::Typed(pat_type) => {
                    param_types.push(parse_val_type(&pat_type.ty)?);
                    param_syn_types.push((*pat_type.ty).clone());
                }
            }
        }
        let ret_syn_ty: Option<Type> = match &method.sig.output {
            ReturnType::Default => None,
            ReturnType::Type(_, ty) => Some((**ty).clone()),
        };
        let ret_ty = match &ret_syn_ty {
            None => JvmValType::Void,
            Some(ty) => parse_val_type(ty)?,
        };
        let ret_jni_kind = match &ret_syn_ty {
            None => JniKind::Void,
            Some(ty) => classify_jni_type(ty),
        };

        // -------------------------------------------------------------------
        // 1. Field getter / setter (`#[java(field)]` / `#[java(field, setter)]`)
        // -------------------------------------------------------------------
        if let Some(explicit_field_name) = overrides.field {
            let field_name = explicit_field_name
                .or(overrides.java_name)
                .unwrap_or_else(|| rust_name.clone());

            let field_desc_cow_expr: TokenStream2 = match &overrides.descriptor {
                Some(d) => quote!(::std::borrow::Cow::Borrowed(#d)),
                None => {
                    if overrides.setter {
                        if param_syn_types.len() != 1 || ret_ty != JvmValType::Void {
                            return Err(syn::Error::new_spanned(
                                &method.sig,
                                "#[java(field, setter)] must take exactly one value parameter and return `()`",
                            ));
                        }
                        type_descriptor_cow_tokens(&param_syn_types[0])?
                    } else {
                        let Some(rty) = &ret_syn_ty else {
                            return Err(syn::Error::new_spanned(
                                &method.sig,
                                "#[java(field)] getter must take no value parameters and return a non-void type",
                            ));
                        };
                        if !param_types.is_empty() || ret_ty == JvmValType::Void {
                            return Err(syn::Error::new_spanned(
                                &method.sig,
                                "#[java(field)] getter must take no value parameters and return a non-void type",
                            ));
                        }
                        type_descriptor_cow_tokens(rty)?
                    }
                }
            };
            let field_desc_expr: TokenStream2 = match &overrides.descriptor {
                Some(d) => quote!(::std::string::String::from(#d)),
                None => {
                    if overrides.setter {
                        type_descriptor_tokens(&param_syn_types[0])?
                    } else {
                        type_descriptor_tokens(ret_syn_ty.as_ref().unwrap())?
                    }
                }
            };

            let (op_tokens, ret_kind) = if overrides.setter {
                if param_types.len() != 1 || ret_ty != JvmValType::Void {
                    return Err(syn::Error::new_spanned(
                        &method.sig,
                        "#[java(field, setter)] must take exactly one value parameter and return `()`",
                    ));
                }
                let op = if is_instance {
                    quote! {
                        let __desc: ::std::string::String = #field_desc_expr;
                        code.put_field(#owner, #field_name, &__desc);
                    }
                } else {
                    quote! {
                        let __desc: ::std::string::String = #field_desc_expr;
                        code.put_static(#owner, #field_name, &__desc);
                    }
                };
                (op, JvmValType::Void.java_value_kind_tokens())
            } else {
                if !param_types.is_empty() || ret_ty == JvmValType::Void {
                    return Err(syn::Error::new_spanned(
                        &method.sig,
                        "#[java(field)] getter must take no value parameters and return a non-void type",
                    ));
                }
                let op = if is_instance {
                    quote! {
                        let __desc: ::std::string::String = #field_desc_expr;
                        code.get_field(#owner, #field_name, &__desc);
                    }
                } else {
                    quote! {
                        let __desc: ::std::string::String = #field_desc_expr;
                        code.get_static(#owner, #field_name, &__desc);
                    }
                };
                (op, ret_ty.java_value_kind_tokens())
            };
            let kind_ident = format_ident!("__mocha_kind_{rust_name}");
            method_kind_helpers.push(quote! {
                #[doc(hidden)]
                #[inline]
                #[allow(dead_code, non_snake_case)]
                pub fn #kind_ident() -> #rt::__private::JavaValueKind {
                    #ret_kind
                }
            });
            let desc_ident = format_ident!("__mocha_desc_{rust_name}");
            let desc_ret = if overrides.setter {
                quote!(::std::string::String::from("V"))
            } else {
                field_desc_expr.clone()
            };
            method_descriptor_helpers.push(quote! {
                #[doc(hidden)]
                #[inline]
                #[allow(dead_code, non_snake_case)]
                pub fn #desc_ident() -> ::std::string::String {
                    #desc_ret
                }
            });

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
                        descriptor: #field_desc_expr,
                        access: #access,
                    }
                });
            }

            emitters.push(quote! {
                #[doc(hidden)]
                #[inline]
                #[allow(dead_code, non_snake_case)]
                pub fn #emit_ident(
                    code: &mut #rt::mocha_bytecode::CodeBuilder,
                ) -> #rt::__private::JavaValueKind {
                    #op_tokens
                    #ret_kind
                }
            });

            // Runtime field getter / setter (FFM upcall + JNI fallback, or JNI-only)
            if use_ffm {
                has_ffm_methods = true;
                let kind_ident = if overrides.setter {
                    if is_instance {
                        quote!(InstanceFieldSetter)
                    } else {
                        quote!(StaticFieldSetter)
                    }
                } else if is_instance {
                    quote!(InstanceFieldGetter)
                } else {
                    quote!(StaticFieldGetter)
                };
                prewarm_calls.push(quote! {
                    {
                        let __desc: ::std::borrow::Cow<'static, str> = #field_desc_cow_expr;
                        let _ = #rt::upcall::register_direct_stub(
                            Self::CLASS_NAME,
                            #field_name,
                            &__desc,
                            #rt::BindingKind::#kind_ident,
                        )?;
                    }
                });

                if overrides.setter {
                    let val_kind = classify_jni_type(&param_syn_types[0]);
                    let val_ty = val_kind.ffm_rust_ty(Some(&param_syn_types[0]), &rt)?;
                    let val_ident = format_ident!("value");
                    let (prep, jval) = val_kind.ffm_arg_to_jvalue(&rt, &val_ident, 0);
                    let jni_fallback = if is_instance {
                        quote! {
                            static FIELD_ID: #rt::CachedFieldId = #rt::CachedFieldId::new();
                            let __cls_ref = Self::jclass(&mut env)?;
                            #prep
                            #rt::__private::jni_set_instance_field(&mut env, __cls_ref, &FIELD_ID, obj.raw(), Self::CLASS_NAME, #field_name, || #field_desc_cow_expr, #jval)
                        }
                    } else {
                        quote! {
                            static FIELD_ID: #rt::CachedFieldId = #rt::CachedFieldId::new();
                            let __cls_ref = Self::jclass(&mut env)?;
                            #prep
                            #rt::__private::jni_set_static_field(&mut env, __cls_ref, &FIELD_ID, #field_name, || #field_desc_cow_expr, #jval)
                        }
                    };
                    let body = emit_ffm_method_body(
                        &rt,
                        strict_ffm,
                        &field_name,
                        kind_ident,
                        &field_desc_cow_expr,
                        is_instance,
                        &[val_kind],
                        std::slice::from_ref(&val_ident),
                        JniKind::Void,
                        jni_fallback,
                    );
                    if is_instance {
                        jni_methods.push(quote! {
                            #[allow(dead_code, non_snake_case)]
                            pub fn #fn_ident(
                                ctx: &mut #rt::NativeContext,
                                obj: #rt::JvmHandle<Self>,
                                #val_ident: #val_ty,
                            ) -> ::core::result::Result<(), #rt::NativeError> {
                                #body
                            }
                        });
                    } else {
                        jni_methods.push(quote! {
                            #[allow(dead_code, non_snake_case)]
                            pub fn #fn_ident(
                                ctx: &mut #rt::NativeContext,
                                #val_ident: #val_ty,
                            ) -> ::core::result::Result<(), #rt::NativeError> {
                                #body
                            }
                        });
                    }
                } else {
                    let ret_out = ret_jni_kind.ffm_rust_ty(ret_syn_ty.as_ref(), &rt)?;
                    let extract = ret_jni_kind.ffm_extract_jni_return(&rt);
                    let ret_ty_tok = ret_jni_kind.jni_return_type_tokens(&rt);
                    let java_ty_tok = ret_jni_kind.jni_java_type_tokens(&rt);
                    let jni_fallback = if is_instance {
                        quote! {
                            static FIELD_ID: #rt::CachedFieldId = #rt::CachedFieldId::new();
                            let __cls_ref = Self::jclass(&mut env)?;
                            let __mocha_val = #rt::__private::jni_get_instance_field(&mut env, __cls_ref, &FIELD_ID, obj.raw(), Self::CLASS_NAME, #field_name, || #field_desc_cow_expr, #ret_ty_tok)?;
                            #extract
                        }
                    } else {
                        quote! {
                            static FIELD_ID: #rt::CachedFieldId = #rt::CachedFieldId::new();
                            let __cls_ref = Self::jclass(&mut env)?;
                            let __mocha_val = #rt::__private::jni_get_static_field(&mut env, __cls_ref, &FIELD_ID, #field_name, || #field_desc_cow_expr, #java_ty_tok)?;
                            #extract
                        }
                    };
                    let body = emit_ffm_method_body(
                        &rt,
                        strict_ffm,
                        &field_name,
                        kind_ident,
                        &field_desc_cow_expr,
                        is_instance,
                        &[],
                        &[],
                        ret_jni_kind,
                        jni_fallback,
                    );
                    if is_instance {
                        jni_methods.push(quote! {
                            #[allow(dead_code, non_snake_case)]
                            pub fn #fn_ident(
                                ctx: &mut #rt::NativeContext,
                                obj: #rt::JvmHandle<Self>,
                            ) -> ::core::result::Result<#ret_out, #rt::NativeError> {
                                #body
                            }
                        });
                    } else {
                        jni_methods.push(quote! {
                            #[allow(dead_code, non_snake_case)]
                            pub fn #fn_ident(
                                ctx: &mut #rt::NativeContext,
                            ) -> ::core::result::Result<#ret_out, #rt::NativeError> {
                                #body
                            }
                        });
                    }
                }
            } else if overrides.setter {
                let val_kind = classify_jni_type(&param_syn_types[0]);
                let val_ty = val_kind.param_ty(&rt);
                let val_ident = format_ident!("value");
                let (prep, jval) = val_kind.arg_to_jvalue(&rt, &val_ident, 0);
                if is_instance {
                    jni_methods.push(quote! {
                        /// Sets this Java instance field.
                        ///
                        /// The caller must pass an `obj` that is an instance of `Self::CLASS_NAME`
                        /// (verified via `debug_assert!` in debug builds).
                        #[allow(dead_code, non_snake_case)]
                        pub fn #fn_ident(
                            env: &mut #rt::jni::JNIEnv<'_>,
                            obj: &#rt::jni::objects::JObject<'_>,
                            #val_ident: #val_ty,
                        ) -> ::core::result::Result<(), #rt::NativeError> {
                            static FIELD_ID: #rt::__private::CachedFieldId = #rt::__private::CachedFieldId::new();
                            let __cls_ref = Self::jclass(env)?;
                            let __cls: &#rt::jni::objects::JClass<'_> = __cls_ref.as_obj().into();
                            let __fid = FIELD_ID.get_instance_with(env, __cls, #field_name, || #field_desc_cow_expr)?;
                            #rt::__private::debug_check_receiver(env, __cls, obj, Self::CLASS_NAME, #field_name);
                            #prep
                            // SAFETY: `__fid` was resolved from `Self::CLASS_NAME` with exact descriptor.
                            unsafe {
                                env.set_field_unchecked(obj, __fid, #jval)?;
                            }
                            Ok(())
                        }
                    });
                } else {
                    jni_methods.push(quote! {
                        #[allow(dead_code, non_snake_case)]
                        pub fn #fn_ident(
                            env: &mut #rt::jni::JNIEnv<'_>,
                            #val_ident: #val_ty,
                        ) -> ::core::result::Result<(), #rt::NativeError> {
                            static FIELD_ID: #rt::__private::CachedFieldId = #rt::__private::CachedFieldId::new();
                            let __cls_ref = Self::jclass(env)?;
                            let __cls: &#rt::jni::objects::JClass<'_> = __cls_ref.as_obj().into();
                            let __fid = FIELD_ID.get_static_with(env, __cls, #field_name, || #field_desc_cow_expr)?;
                            #prep
                            unsafe {
                                env.set_static_field(__cls, __fid, #jval)?;
                            }
                            Ok(())
                        }
                    });
                }
            } else {
                let ret_out = ret_jni_kind.return_ty(&rt);
                let extract = ret_jni_kind.extract_return(&rt);
                let ret_ty_tok = ret_jni_kind.jni_return_type_tokens(&rt);
                let java_ty_tok = ret_jni_kind.jni_java_type_tokens(&rt);
                let lt = if ret_jni_kind.needs_local_lifetime() {
                    quote!(<'local>)
                } else {
                    quote!()
                };
                let env_lt = if ret_jni_kind.needs_local_lifetime() {
                    quote!('local)
                } else {
                    quote!('_)
                };
                if is_instance {
                    jni_methods.push(quote! {
                        /// Reads this Java instance field.
                        ///
                        /// The caller must pass an `obj` that is an instance of `Self::CLASS_NAME`
                        /// (verified via `debug_assert!` in debug builds).
                        #[allow(dead_code, non_snake_case)]
                        pub fn #fn_ident #lt(
                            env: &mut #rt::jni::JNIEnv<#env_lt>,
                            obj: &#rt::jni::objects::JObject<'_>,
                        ) -> ::core::result::Result<#ret_out, #rt::NativeError> {
                            static FIELD_ID: #rt::__private::CachedFieldId = #rt::__private::CachedFieldId::new();
                            let __cls_ref = Self::jclass(env)?;
                            let __cls: &#rt::jni::objects::JClass<'_> = __cls_ref.as_obj().into();
                            let __fid = FIELD_ID.get_instance_with(env, __cls, #field_name, || #field_desc_cow_expr)?;
                            #rt::__private::debug_check_receiver(env, __cls, obj, Self::CLASS_NAME, #field_name);
                            // SAFETY: `__fid` and return type match the declaring class field descriptor.
                            let __mocha_val = unsafe { env.get_field_unchecked(obj, __fid, #ret_ty_tok)? };
                            #extract
                        }
                    });
                } else {
                    jni_methods.push(quote! {
                        #[allow(dead_code, non_snake_case)]
                        pub fn #fn_ident #lt(
                            env: &mut #rt::jni::JNIEnv<#env_lt>,
                        ) -> ::core::result::Result<#ret_out, #rt::NativeError> {
                            static FIELD_ID: #rt::__private::CachedFieldId = #rt::__private::CachedFieldId::new();
                            let __cls_ref = Self::jclass(env)?;
                            let __cls: &#rt::jni::objects::JClass<'_> = __cls_ref.as_obj().into();
                            let __fid = FIELD_ID.get_static_with(env, __cls, #field_name, || #field_desc_cow_expr)?;
                            let __mocha_val = env.get_static_field_unchecked(__cls, __fid, #java_ty_tok)?;
                            #extract
                        }
                    });
                }
            }
            continue;
        }

        if overrides.setter {
            return Err(syn::Error::new_spanned(
                &method.sig,
                "`setter` is only valid together with `field`",
            ));
        }

        // Build full method descriptor expression `(...)R`
        let param_desc_tokens: Vec<TokenStream2> = param_syn_types
            .iter()
            .map(type_descriptor_tokens)
            .collect::<syn::Result<Vec<_>>>()?;
        let ret_desc_token: TokenStream2 = if overrides.ctor {
            quote!(::std::string::String::from("V"))
        } else {
            match &ret_syn_ty {
                None => quote!(::std::string::String::from("V")),
                Some(ty) => type_descriptor_tokens(ty)?,
            }
        };

        let descriptor_expr: TokenStream2 = match &overrides.descriptor {
            Some(d) => quote!(::std::string::String::from(#d)),
            None => quote!({
                let mut __d = ::std::string::String::from("(");
                #(
                    let __pd: ::std::string::String = #param_desc_tokens;
                    __d.push_str(&__pd);
                )*
                __d.push(')');
                let __rd: ::std::string::String = #ret_desc_token;
                __d.push_str(&__rd);
                __d
            }),
        };

        // Zero-allocation `Cow<'static, str>` method descriptor for runtime caches:
        // uses a compile-time `&'static str` literal when all parameter/return types
        // are statically known, and only allocates on cache miss otherwise.
        let descriptor_cow_expr: TokenStream2 = match &overrides.descriptor {
            Some(d) => quote!(::std::borrow::Cow::Borrowed(#d)),
            None => {
                let static_params: Option<Vec<&'static str>> = param_syn_types
                    .iter()
                    .map(static_type_descriptor_lit)
                    .collect();
                let static_ret: Option<&'static str> = if overrides.ctor {
                    Some("V")
                } else {
                    match &ret_syn_ty {
                        None => Some("V"),
                        Some(ty) => static_type_descriptor_lit(ty),
                    }
                };
                if let (Some(ps), Some(rs)) = (static_params, static_ret) {
                    let mut full = String::from("(");
                    for p in ps {
                        full.push_str(p);
                    }
                    full.push(')');
                    full.push_str(rs);
                    quote!(::std::borrow::Cow::Borrowed(#full))
                } else {
                    quote!(::std::borrow::Cow::Owned(#descriptor_expr))
                }
            }
        };

        // -------------------------------------------------------------------
        // 2. Constructor (`#[java(ctor)]`)
        // -------------------------------------------------------------------
        if overrides.ctor {
            ctor_descriptors.push(quote! {
                #[doc(hidden)]
                #[allow(dead_code)]
                pub fn __mocha_ctor_descriptor() -> ::std::string::String {
                    #descriptor_expr
                }
            });
            if use_ffm {
                has_ffm_methods = true;
                prewarm_calls.push(quote! {
                    {
                        let __desc: ::std::borrow::Cow<'static, str> = #descriptor_cow_expr;
                        let _ = #rt::upcall::register_direct_stub(
                            Self::CLASS_NAME,
                            "<init>",
                            &__desc,
                            #rt::BindingKind::Constructor,
                        )?;
                    }
                });

                let mut ffm_params = Vec::new();
                let mut ffm_param_kinds = Vec::new();
                let mut ffm_param_idents = Vec::new();
                let mut jni_preps = Vec::new();
                let mut jni_jvals = Vec::new();
                for (idx, pty) in param_syn_types.iter().enumerate() {
                    let p_ident = format_ident!("arg_{idx}");
                    let p_kind = classify_jni_type(pty);
                    let p_ty = p_kind.ffm_rust_ty(Some(pty), &rt)?;
                    let (prep, jval) = p_kind.ffm_arg_to_jvalue(&rt, &p_ident, idx);
                    ffm_params.push(quote!(#p_ident: #p_ty));
                    ffm_param_kinds.push(p_kind);
                    ffm_param_idents.push(p_ident);
                    jni_preps.push(prep);
                    jni_jvals.push(quote!(#jval.as_jni()));
                }
                let jni_fallback = quote! {
                    static CTOR_ID: #rt::CachedMethodId = #rt::CachedMethodId::new();
                    let __cls_ref = Self::jclass(&mut env)?;
                    #(#jni_preps)*
                    let __args = [#(#jni_jvals),*];
                    #rt::__private::jni_new_object_handle(&mut env, __cls_ref, &CTOR_ID, || #descriptor_cow_expr, &__args)
                };
                let body = emit_ffm_method_body(
                    &rt,
                    strict_ffm,
                    "<init>",
                    quote!(Constructor),
                    &descriptor_cow_expr,
                    false,
                    &ffm_param_kinds,
                    &ffm_param_idents,
                    JniKind::Object,
                    jni_fallback,
                );
                jni_methods.push(quote! {
                    #[allow(dead_code, non_snake_case, clippy::too_many_arguments)]
                    pub fn #fn_ident(
                        ctx: &mut #rt::NativeContext,
                        #(#ffm_params),*
                    ) -> ::core::result::Result<#rt::JvmHandle<Self>, #rt::NativeError> {
                        #body
                    }
                });
                continue;
            }

            let mut jni_params = Vec::new();
            let mut jni_preps = Vec::new();
            let mut jni_jvals = Vec::new();
            for (idx, pty) in param_syn_types.iter().enumerate() {
                let p_ident = format_ident!("arg_{idx}");
                let p_kind = classify_jni_type(pty);
                let p_ty = p_kind.param_ty(&rt);
                let (prep, jval) = p_kind.arg_to_jvalue(&rt, &p_ident, idx);
                jni_params.push(quote!(#p_ident: #p_ty));
                jni_preps.push(prep);
                jni_jvals.push(quote!(#jval.as_jni()));
            }
            jni_methods.push(quote! {
                #[allow(dead_code, non_snake_case, clippy::too_many_arguments)]
                pub fn #fn_ident<'local>(
                    env: &mut #rt::jni::JNIEnv<'local>,
                    #(#jni_params),*
                ) -> ::core::result::Result<#rt::jni::objects::JObject<'local>, #rt::NativeError> {
                    static CTOR_ID: #rt::__private::CachedMethodId = #rt::__private::CachedMethodId::new();
                    let __cls_ref = Self::jclass(env)?;
                    let __cls: &#rt::jni::objects::JClass<'_> = __cls_ref.as_obj().into();
                    let __mid = CTOR_ID.get_instance_with(env, __cls, "<init>", || #descriptor_cow_expr)?;
                    #(#jni_preps)*
                    let __args = [#(#jni_jvals),*];
                    // SAFETY: `__mid` is `<init>` on `Self::CLASS_NAME` matching descriptor.
                    Ok(unsafe { env.new_object_unchecked(__cls, __mid, &__args)? })
                }
            });
            continue;
        }

        // -------------------------------------------------------------------
        // 3. Regular instance or static method
        // -------------------------------------------------------------------
        let java_name = overrides.java_name.unwrap_or_else(|| rust_name.clone());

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
                    descriptor: #descriptor_expr,
                    access: #access,
                }
            });
        }

        let invoke_tokens = if !is_instance {
            quote! {
                let __desc: ::std::string::String = #descriptor_expr;
                code.invoke_static(#owner, #java_name, &__desc);
            }
        } else if args.is_interface {
            quote! {
                let __desc: ::std::string::String = #descriptor_expr;
                code.invoke_interface(#owner, #java_name, &__desc);
            }
        } else {
            quote! {
                let __desc: ::std::string::String = #descriptor_expr;
                code.invoke_virtual(#owner, #java_name, &__desc);
            }
        };
        let ret_kind = ret_ty.java_value_kind_tokens();
        let kind_ident = format_ident!("__mocha_kind_{rust_name}");
        method_kind_helpers.push(quote! {
            #[doc(hidden)]
            #[inline]
            #[allow(dead_code, non_snake_case)]
            pub fn #kind_ident() -> #rt::__private::JavaValueKind {
                #ret_kind
            }
        });
        let desc_ident = format_ident!("__mocha_desc_{rust_name}");
        method_descriptor_helpers.push(quote! {
            #[doc(hidden)]
            #[inline]
            #[allow(dead_code, non_snake_case)]
            pub fn #desc_ident() -> ::std::string::String {
                #ret_desc_token
            }
        });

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

        // Runtime method wrapper (FFM upcall + JNI fallback, or JNI-only)
        if use_ffm {
            has_ffm_methods = true;
            let kind_ident = if is_instance {
                quote!(InstanceMethod)
            } else {
                quote!(StaticMethod)
            };
            prewarm_calls.push(quote! {
                {
                    let __desc: ::std::borrow::Cow<'static, str> = #descriptor_cow_expr;
                    let _ = #rt::upcall::register_direct_stub(
                        Self::CLASS_NAME,
                        #java_name,
                        &__desc,
                        #rt::BindingKind::#kind_ident,
                    )?;
                }
            });

            let mut ffm_params = Vec::new();
            let mut ffm_param_kinds = Vec::new();
            let mut ffm_param_idents = Vec::new();
            let mut jni_preps = Vec::new();
            let mut jni_jvals = Vec::new();
            for (idx, pty) in param_syn_types.iter().enumerate() {
                let p_ident = format_ident!("arg_{idx}");
                let p_kind = classify_jni_type(pty);
                let p_ty = p_kind.ffm_rust_ty(Some(pty), &rt)?;
                let (prep, jval) = p_kind.ffm_arg_to_jvalue(&rt, &p_ident, idx);
                ffm_params.push(quote!(#p_ident: #p_ty));
                ffm_param_kinds.push(p_kind);
                ffm_param_idents.push(p_ident);
                jni_preps.push(prep);
                jni_jvals.push(quote!(#jval.as_jni()));
            }
            let ret_out = ret_jni_kind.ffm_rust_ty(ret_syn_ty.as_ref(), &rt)?;
            let extract = ret_jni_kind.ffm_extract_jni_return(&rt);
            let ret_ty_tok = ret_jni_kind.jni_return_type_tokens(&rt);
            let jni_fallback = if is_instance {
                quote! {
                    static METHOD_ID: #rt::CachedMethodId = #rt::CachedMethodId::new();
                    let __cls_ref = Self::jclass(&mut env)?;
                    #(#jni_preps)*
                    let __args = [#(#jni_jvals),*];
                    let __mocha_val = #rt::__private::jni_call_instance(&mut env, __cls_ref, &METHOD_ID, obj.raw(), #java_name, || #descriptor_cow_expr, #ret_ty_tok, &__args)?;
                    #extract
                }
            } else {
                quote! {
                    static METHOD_ID: #rt::CachedMethodId = #rt::CachedMethodId::new();
                    let __cls_ref = Self::jclass(&mut env)?;
                    #(#jni_preps)*
                    let __args = [#(#jni_jvals),*];
                    let __mocha_val = #rt::__private::jni_call_static(&mut env, __cls_ref, &METHOD_ID, #java_name, || #descriptor_cow_expr, #ret_ty_tok, &__args)?;
                    #extract
                }
            };
            let body = emit_ffm_method_body(
                &rt,
                strict_ffm,
                &java_name,
                kind_ident,
                &descriptor_cow_expr,
                is_instance,
                &ffm_param_kinds,
                &ffm_param_idents,
                ret_jni_kind,
                jni_fallback,
            );
            if is_instance {
                jni_methods.push(quote! {
                    #[allow(dead_code, non_snake_case, clippy::too_many_arguments)]
                    pub fn #fn_ident(
                        ctx: &mut #rt::NativeContext,
                        obj: #rt::JvmHandle<Self>,
                        #(#ffm_params),*
                    ) -> ::core::result::Result<#ret_out, #rt::NativeError> {
                        #body
                    }
                });
            } else {
                jni_methods.push(quote! {
                    #[allow(dead_code, non_snake_case, clippy::too_many_arguments)]
                    pub fn #fn_ident(
                        ctx: &mut #rt::NativeContext,
                        #(#ffm_params),*
                    ) -> ::core::result::Result<#ret_out, #rt::NativeError> {
                        #body
                    }
                });
            }
            continue;
        }

        // Runtime cached JNI method wrapper
        let mut jni_params = Vec::new();
        let mut jni_preps = Vec::new();
        let mut jni_jvals = Vec::new();
        for (idx, pty) in param_syn_types.iter().enumerate() {
            let p_ident = format_ident!("arg_{idx}");
            let p_kind = classify_jni_type(pty);
            let p_ty = p_kind.param_ty(&rt);
            let (prep, jval) = p_kind.arg_to_jvalue(&rt, &p_ident, idx);
            jni_params.push(quote!(#p_ident: #p_ty));
            jni_preps.push(prep);
            jni_jvals.push(quote!(#jval.as_jni()));
        }
        let ret_out = ret_jni_kind.return_ty(&rt);
        let extract = ret_jni_kind.extract_return(&rt);
        let lt = if ret_jni_kind.needs_local_lifetime() {
            quote!(<'local>)
        } else {
            quote!()
        };
        let env_lt = if ret_jni_kind.needs_local_lifetime() {
            quote!('local)
        } else {
            quote!('_)
        };
        let ret_ty_tok = ret_jni_kind.jni_return_type_tokens(&rt);

        if is_instance {
            jni_methods.push(quote! {
                #[allow(dead_code, non_snake_case, clippy::too_many_arguments)]
                pub fn #fn_ident #lt(
                    env: &mut #rt::jni::JNIEnv<#env_lt>,
                    obj: &#rt::jni::objects::JObject<'_>,
                    #(#jni_params),*
                ) -> ::core::result::Result<#ret_out, #rt::NativeError> {
                    static METHOD_ID: #rt::__private::CachedMethodId = #rt::__private::CachedMethodId::new();
                    let __cls_ref = Self::jclass(env)?;
                    let __cls: &#rt::jni::objects::JClass<'_> = __cls_ref.as_obj().into();
                    let __mid = METHOD_ID.get_instance_with(env, __cls, #java_name, || #descriptor_cow_expr)?;
                    #(#jni_preps)*
                    let __args = [#(#jni_jvals),*];
                    // SAFETY: `__mid` and return type match `Self::CLASS_NAME` method `#java_name`.
                    let __mocha_val = unsafe { env.call_method_unchecked(obj, __mid, #ret_ty_tok, &__args)? };
                    #extract
                }
            });
        } else {
            jni_methods.push(quote! {
                #[allow(dead_code, non_snake_case, clippy::too_many_arguments)]
                pub fn #fn_ident #lt(
                    env: &mut #rt::jni::JNIEnv<#env_lt>,
                    #(#jni_params),*
                ) -> ::core::result::Result<#ret_out, #rt::NativeError> {
                    static METHOD_ID: #rt::__private::CachedMethodId = #rt::__private::CachedMethodId::new();
                    let __cls_ref = Self::jclass(env)?;
                    let __cls: &#rt::jni::objects::JClass<'_> = __cls_ref.as_obj().into();
                    let __mid = METHOD_ID.get_static_with(env, __cls, #java_name, || #descriptor_cow_expr)?;
                    #(#jni_preps)*
                    let __args = [#(#jni_jvals),*];
                    // SAFETY: `__mid` and return type match `Self::CLASS_NAME` static method `#java_name`.
                    let __mocha_val = unsafe { env.call_static_method_unchecked(__cls, __mid, #ret_ty_tok, &__args)? };
                    #extract
                }
            });
        }
    }

    let upcall_pack_submit = if has_ffm_methods {
        let submit = crate::parse::emit_auto_submit(
            &rt,
            &format!("bind_ffm_{ident}"),
            quote!(#rt::__private::AutoItem::UpcallBinding(#owner)),
        );
        quote! {
            #rt::__if_pack! {
                #submit
            }
        }
    } else {
        quote!()
    };

    let prewarm_method = if has_ffm_methods {
        quote! {
            /// Eagerly registers all `#[ffm]` upcall stubs declared on this binding.
            ///
            /// No-op when Panama FFM upcalls are unavailable (Java 8–21).
            #[allow(dead_code)]
            pub fn prewarm_ffm() -> ::core::result::Result<(), #rt::NativeError> {
                if #rt::upcall::is_ffm_available() {
                    #(#prewarm_calls)*
                }
                ::core::result::Result::Ok(())
            }
        }
    } else {
        quote!()
    };
    let typecheck_trait_ident = format_ident!("__mocha_bind_typecheck_{}", ident);

    Ok(quote! {
        #upcall_pack_submit

        #[doc(hidden)]
        #[allow(dead_code, non_camel_case_types)]
        trait #typecheck_trait_ident {
            #(#typecheck_items)*
        }

        #[allow(non_camel_case_types)]
        #[derive(Clone, Copy, Debug)]
        #vis struct #ident(pub #rt::JvmObject);

        impl #ident {
            pub const CLASS_NAME: &'static str = #owner;
            pub const DESCRIPTOR: &'static str = ::core::concat!("L", #owner, ";");

            /// Creates a Java `null` reference of this bound type.
            #[allow(dead_code)]
            pub fn null() -> Self {
                Self(#rt::JvmObject::null())
            }

            /// Wraps a valid JNI local [`JObject`] as this bound type without `unsafe`.
            #[allow(dead_code)]
            pub fn from_local(obj: #rt::jni::objects::JObject<'_>) -> Self {
                Self(#rt::JvmObject::from_local(obj))
            }

            /// Returns a process-lifetime cached `GlobalRef` to this Java class.
            #[allow(dead_code)]
            pub fn jclass(
                env: &mut #rt::jni::JNIEnv<'_>,
            ) -> ::core::result::Result<&'static #rt::jni::objects::GlobalRef, #rt::NativeError> {
                static CLASS: #rt::__private::CachedClass = #rt::__private::CachedClass::new();
                CLASS.get(env, Self::CLASS_NAME)
            }

            /// Returns `true` if `obj` is an instance of this Java class/interface.
            #[allow(dead_code)]
            pub fn is_instance(
                env: &mut #rt::jni::JNIEnv<'_>,
                obj: &#rt::jni::objects::JObject<'_>,
            ) -> ::core::result::Result<bool, #rt::NativeError> {
                let __cls_ref = Self::jclass(env)?;
                let __cls: &#rt::jni::objects::JClass<'_> = __cls_ref.as_obj().into();
                Ok(env.is_instance_of(obj, __cls)?)
            }

            #(#jni_methods)*

            #(#ctor_descriptors)*

            #prewarm_method

            #rt::__if_pack! {
                /// Returns the access-widening rules declared on this binding and its members.
                #[inline]
                #[allow(dead_code)]
                pub fn widen_spec() -> #rt::mocha_bytecode::ClassAccessWiden {
                    #rt::mocha_bytecode::ClassAccessWiden {
                        class: ::std::string::String::from(#owner),
                        access: #class_widen_tokens,
                        methods: ::std::vec![#(#widen_methods),*],
                        fields: ::std::vec![#(#widen_fields),*],
                    }
                }

                #(#emitters)*
                #(#method_kind_helpers)*
                #(#method_descriptor_helpers)*
            }
        }

        unsafe impl #rt::JvmType for #ident {
            type Raw = #rt::__private::jobject;
            const DESCRIPTOR: &'static str = ::core::concat!("L", #owner, ";");
            const JAVA_VALUE_KIND: #rt::__private::JavaValueKind =
                #rt::__private::JavaValueKind::Object;

            unsafe fn from_jvm(
                ctx: &mut #rt::NativeContext,
                raw: Self::Raw,
            ) -> ::core::result::Result<Self, #rt::NativeError> {
                Ok(Self(unsafe { #rt::JvmObject::from_jvm(ctx, raw)? }))
            }

            fn into_jvm(
                self,
                ctx: &mut #rt::NativeContext,
            ) -> ::core::result::Result<Self::Raw, #rt::NativeError> {
                self.0.into_jvm(ctx)
            }
        }

        impl #rt::JvmClass for #ident {
            const CLASS_NAME: &'static str = #owner;
        }
    })
}
