//! `#[mocha_java("pkg/Class")]` / `#[mocha_java(interface = "pkg/Iface")]`
//! macro for declaring reusable, cross-module Java method and field bindings
//! (with optional access widening rules) consumed by BOTH:
//! - Compile-time bytecode emission (`#[mocha_jvm]`, `#[mocha_jvm_class]`, `#[mocha_jvm_inject]`)
//! - Runtime cached JNI calls from `#[mocha_native]` Rust code (using `OnceLock`-cached
//!   `GlobalRef` / `jfieldID` / `jmethodID` and `*_unchecked` calls with zero per-call lookups).

use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{format_ident, quote};
use syn::{
    Expr, ExprLit, FnArg, ItemTrait, Lit, LitStr, Meta, ReturnType, Token, TraitItem, Type,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
};

use crate::jvm::{
    JvmValType, parse_val_type, static_type_descriptor_lit, type_descriptor_cow_tokens,
    type_descriptor_tokens,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum BindBackendAttr {
    Auto,
    Ffm,
    FfmDynamic,
    Jni,
    Bytecode,
}

pub(crate) struct JavaClassArgs {
    owner: LitStr,
    is_interface: bool,
    widen: Option<String>,
    backend: BindBackendAttr,
    lazy: bool,
}

impl Parse for JavaClassArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut owner = None;
        let mut is_interface = false;
        let mut widen = None;
        let mut backend = BindBackendAttr::Auto;
        let mut lazy = true;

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
                        "expected `\"pkg/Class\"`, `class = \"...\"`, `interface = \"...\"`, `widen = \"...\"`, `backend = \"...\"`, or `lazy = true|false`",
                    ));
                };
                let Some(ident) = nv.path.get_ident().map(ToString::to_string) else {
                    return Err(syn::Error::new_spanned(
                        nv.path,
                        "unknown mocha_bind option",
                    ));
                };
                if ident == "lazy" {
                    let Expr::Lit(ExprLit {
                        lit: Lit::Bool(b), ..
                    }) = &nv.value
                    else {
                        return Err(syn::Error::new_spanned(nv.value, "expected boolean literal"));
                    };
                    lazy = b.value;
                    continue;
                }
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
                    "backend" => {
                        backend = match lit.value().as_str() {
                            "auto" => BindBackendAttr::Auto,
                            "ffm" | "ffm_static" => BindBackendAttr::Ffm,
                            "ffm_dynamic" => BindBackendAttr::FfmDynamic,
                            "jni" => BindBackendAttr::Jni,
                            "bytecode" => BindBackendAttr::Bytecode,
                            other => {
                                return Err(syn::Error::new_spanned(
                                    lit,
                                    format!("unknown `backend` `{other}`; expected `auto`, `ffm`, `ffm_dynamic`, `jni`, or `bytecode`"),
                                ));
                            }
                        };
                    }
                    _ => {
                        return Err(syn::Error::new_spanned(
                            nv.path,
                            format!("unknown mocha_bind option `{ident}`"),
                        ));
                    }
                }
            }
        }

        let owner = owner.ok_or_else(|| {
            syn::Error::new(
                Span::call_site(),
                "#[mocha_bind] requires a class or interface name",
            )
        })?;
        Ok(Self {
            owner,
            is_interface,
            widen,
            backend,
            lazy,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MemberBackendOverride {
    Ffm,
    Jni,
    Bytecode,
}

struct MemberAttrOverrides {
    java_name: Option<String>,
    descriptor: Option<String>,
    field: Option<Option<String>>,
    setter: bool,
    ctor: bool,
    widen: Option<(String, Span)>,
    backend: Option<MemberBackendOverride>,
}

fn parse_member_overrides(attrs: &[syn::Attribute]) -> syn::Result<MemberAttrOverrides> {
    let mut java_name = None;
    let mut descriptor = None;
    let mut field = None;
    let mut setter = false;
    let mut ctor = false;
    let mut widen = None;
    let mut backend = None;

    for attr in attrs {
        if attr.path().is_ident("ffm") {
            backend = Some(MemberBackendOverride::Ffm);
            continue;
        }
        if attr.path().is_ident("jni") {
            backend = Some(MemberBackendOverride::Jni);
            continue;
        }
        if attr.path().is_ident("bytecode") {
            backend = Some(MemberBackendOverride::Bytecode);
            continue;
        }
        if attr.path().is_ident("rename") {
            let lit: LitStr = attr.parse_args()?;
            java_name = Some(lit.value());
            continue;
        }
        if attr.path().is_ident("ctor") {
            ctor = true;
            if let syn::Meta::List(list) = &attr.meta {
                let metas = list
                    .parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)?;
                for meta in metas {
                    if let Meta::NameValue(ref nv) = meta
                        && nv.path.is_ident("descriptor")
                        && let Expr::Lit(ExprLit {
                            lit: Lit::Str(lit), ..
                        }) = &nv.value
                    {
                        descriptor = Some(lit.value());
                    } else {
                        return Err(syn::Error::new_spanned(
                            meta,
                            "expected `#[ctor]` or `#[ctor(descriptor = \"...\")]`",
                        ));
                    }
                }
            }
            continue;
        }
        if attr.path().is_ident("setter") {
            setter = true;
            continue;
        }
        if attr.path().is_ident("field") {
            match &attr.meta {
                syn::Meta::Path(_) => {
                    field = Some(None);
                }
                syn::Meta::List(list) => {
                    let mut parsed_name: Option<String> = None;
                    list.parse_args_with(|input: ParseStream<'_>| {
                        if input.peek(LitStr) {
                            let lit: LitStr = input.parse()?;
                            parsed_name = Some(lit.value());
                            if input.peek(Token![,]) {
                                let _comma: Token![,] = input.parse()?;
                            }
                        }
                        if !input.is_empty() {
                            for meta in Punctuated::<Meta, Token![,]>::parse_terminated(input)? {
                                match meta {
                                    Meta::Path(p) if p.is_ident("setter") => setter = true,
                                    Meta::NameValue(nv) => {
                                        let Some(ident) = nv.path.get_ident().map(ToString::to_string) else {
                                            return Err(syn::Error::new_spanned(nv.path, "unknown #[field] option"));
                                        };
                                        let Expr::Lit(ExprLit { lit: Lit::Str(lit), .. }) = &nv.value else {
                                            return Err(syn::Error::new_spanned(nv.value, "expected string literal"));
                                        };
                                        match ident.as_str() {
                                            "name" => parsed_name = Some(lit.value()),
                                            "descriptor" => descriptor = Some(lit.value()),
                                            "widen" => widen = Some((lit.value(), lit.span())),
                                            _ => {
                                                return Err(syn::Error::new_spanned(
                                                    nv.path,
                                                    format!("unknown #[field] option `{ident}`"),
                                                ));
                                            }
                                        }
                                    }
                                    other => {
                                        return Err(syn::Error::new_spanned(
                                            other,
                                            "expected `#[field]`, `#[field(\"name\")]`, `descriptor = \"...\"`, `setter`, or `widen = \"...\"`",
                                        ));
                                    }
                                }
                            }
                        }
                        Ok(())
                    })?;
                    field = Some(parsed_name);
                }
                other => {
                    return Err(syn::Error::new_spanned(
                        other,
                        "expected `#[field]` or `#[field(\"javaName\", ...)]`",
                    ));
                }
            }
            continue;
        }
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
                    } else if path.is_ident("ctor") {
                        ctor = true;
                    } else {
                        return Err(syn::Error::new_spanned(
                            path,
                            "unknown #[java] flag; expected `field`, `setter`, or `ctor`",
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
                        "expected `name = \"...\"`, `descriptor = \"...\"`, `field`, `field = \"...\"`, `setter`, `ctor`, or `widen = \"...\"`",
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
        ctor,
        widen,
        backend,
    })
}

#[derive(Clone, Copy)]
enum JniKind {
    Bool,
    Byte,
    Short,
    Char,
    Int,
    Long,
    Float,
    Double,
    String,
    Object,
    Void,
}

fn classify_jni_type(ty: &Type) -> JniKind {
    if let Type::Reference(reference) = ty
        && let Type::Path(path) = reference.elem.as_ref()
        && path.path.is_ident("str")
    {
        return JniKind::String;
    }
    if let Type::Tuple(tuple) = ty
        && tuple.elems.is_empty()
    {
        return JniKind::Void;
    }
    if let Type::Path(path) = ty
        && let Some(ident) = path.path.get_ident()
    {
        return match ident.to_string().as_str() {
            "bool" => JniKind::Bool,
            "i8" => JniKind::Byte,
            "i16" => JniKind::Short,
            "u16" => JniKind::Char,
            "i32" => JniKind::Int,
            "i64" => JniKind::Long,
            "f32" => JniKind::Float,
            "f64" => JniKind::Double,
            "String" => JniKind::String,
            _ => JniKind::Object,
        };
    }
    JniKind::Object
}

impl JniKind {
    fn ffm_c_ty(self) -> TokenStream2 {
        match self {
            Self::Bool => quote!(u8),
            Self::Byte => quote!(i8),
            Self::Short => quote!(i16),
            Self::Char => quote!(u16),
            Self::Int => quote!(i32),
            Self::Long => quote!(i64),
            Self::Float => quote!(f32),
            Self::Double => quote!(f64),
            Self::Object => quote!(i64),
            Self::Void => quote!(()),
            Self::String => quote!(i64),
        }
    }

    fn ffm_rust_ty(self, ty: Option<&Type>, rt: &TokenStream2) -> syn::Result<TokenStream2> {
        match self {
            Self::Bool => Ok(quote!(bool)),
            Self::Byte => Ok(quote!(i8)),
            Self::Short => Ok(quote!(i16)),
            Self::Char => Ok(quote!(u16)),
            Self::Int => Ok(quote!(i32)),
            Self::Long => Ok(quote!(i64)),
            Self::Float => Ok(quote!(f32)),
            Self::Double => Ok(quote!(f64)),
            Self::Void => Ok(quote!(())),
            Self::Object => {
                let tag = ffm_handle_tag(ty, rt);
                Ok(quote!(#rt::JvmHandle<#tag>))
            }
            Self::String => Err(syn::Error::new_spanned(
                ty,
                "`#[ffm]` methods cannot marshal Rust `String` directly; use `Object` (`JvmHandle`) or `#[jni]`",
            )),
        }
    }

    fn ffm_to_c_arg(self, ident: &syn::Ident) -> TokenStream2 {
        match self {
            Self::Bool => quote!(u8::from(#ident)),
            Self::Object => quote!(#ident.raw() as i64),
            _ => quote!(#ident),
        }
    }

    fn ffm_from_c_ret(self, rt: &TokenStream2) -> TokenStream2 {
        match self {
            Self::Bool => quote!(__mocha_raw != 0),
            Self::Object => quote!(#rt::JvmHandle::from_raw(__mocha_raw as u64)),
            Self::Void => quote!(()),
            _ => quote!(__mocha_raw),
        }
    }

    fn ffm_arg_to_jvalue(
        self,
        rt: &TokenStream2,
        ident: &syn::Ident,
        idx: usize,
    ) -> (TokenStream2, TokenStream2) {
        match self {
            Self::Object => {
                let ref_ident = format_ident!("__mocha_gref_{idx}");
                let null_ident = format_ident!("__mocha_null_{idx}");
                let obj_ident = format_ident!("__mocha_hobj_{idx}");
                (
                    quote! {
                        let #ref_ident = #ident.resolve_jni_ref()?;
                        let #null_ident = #rt::jni::objects::JObject::null();
                        let #obj_ident: &#rt::jni::objects::JObject<'_> = match &#ref_ident {
                            ::core::option::Option::Some(__g) => __g.as_obj(),
                            ::core::option::Option::None => &#null_ident,
                        };
                    },
                    quote!(#rt::jni::objects::JValue::Object(#obj_ident)),
                )
            }
            other => other.arg_to_jvalue(rt, ident, idx),
        }
    }

    fn ffm_extract_jni_return(self, rt: &TokenStream2) -> TokenStream2 {
        match self {
            Self::Object => quote!({
                let __mocha_obj = __mocha_val.l()?;
                if __mocha_obj.is_null() {
                    Ok(#rt::JvmHandle::NULL)
                } else {
                    let __mocha_global = env.new_global_ref(&__mocha_obj)?;
                    Ok(#rt::JvmHandle::from_global_ref(__mocha_global))
                }
            }),
            other => other.extract_return(rt),
        }
    }

    fn param_ty(self, rt: &TokenStream2) -> TokenStream2 {
        match self {
            Self::Bool => quote!(bool),
            Self::Byte => quote!(i8),
            Self::Short => quote!(i16),
            Self::Char => quote!(u16),
            Self::Int => quote!(i32),
            Self::Long => quote!(i64),
            Self::Float => quote!(f32),
            Self::Double => quote!(f64),
            Self::String => quote!(&str),
            Self::Object => quote!(&#rt::jni::objects::JObject<'_>),
            Self::Void => quote!(()),
        }
    }

    fn return_ty(self, rt: &TokenStream2) -> TokenStream2 {
        match self {
            Self::Bool => quote!(bool),
            Self::Byte => quote!(i8),
            Self::Short => quote!(i16),
            Self::Char => quote!(u16),
            Self::Int => quote!(i32),
            Self::Long => quote!(i64),
            Self::Float => quote!(f32),
            Self::Double => quote!(f64),
            Self::String => quote!(::std::string::String),
            Self::Object => quote!(#rt::jni::objects::JObject<'local>),
            Self::Void => quote!(()),
        }
    }

    fn needs_local_lifetime(self) -> bool {
        matches!(self, Self::Object)
    }

    /// Emits `(prep_stmt, jvalue_expr)` converting Rust parameter `ident` to `jni::objects::JValue`.
    fn arg_to_jvalue(
        self,
        rt: &TokenStream2,
        ident: &syn::Ident,
        idx: usize,
    ) -> (TokenStream2, TokenStream2) {
        match self {
            Self::Bool => (quote!(), quote!(#rt::jni::objects::JValue::Bool(#ident as u8))),
            Self::Byte => (quote!(), quote!(#rt::jni::objects::JValue::Byte(#ident))),
            Self::Short => (quote!(), quote!(#rt::jni::objects::JValue::Short(#ident))),
            Self::Char => (quote!(), quote!(#rt::jni::objects::JValue::Char(#ident))),
            Self::Int => (quote!(), quote!(#rt::jni::objects::JValue::Int(#ident))),
            Self::Long => (quote!(), quote!(#rt::jni::objects::JValue::Long(#ident))),
            Self::Float => (quote!(), quote!(#rt::jni::objects::JValue::Float(#ident))),
            Self::Double => (quote!(), quote!(#rt::jni::objects::JValue::Double(#ident))),
            Self::String => {
                let s_ident = format_ident!("__mocha_jstr_{idx}");
                (
                    quote!(let #s_ident = env.new_string(#ident)?;),
                    quote!(#rt::jni::objects::JValue::Object(&#s_ident)),
                )
            }
            Self::Object => (quote!(), quote!(#rt::jni::objects::JValue::Object(#ident))),
            Self::Void => (quote!(), quote!(#rt::jni::objects::JValue::Void)),
        }
    }

    /// Emits conversion from `jni::objects::JValueOwned<'local>` (`val`) to Rust return value.
    fn extract_return(self, rt: &TokenStream2) -> TokenStream2 {
        match self {
            Self::Bool => quote!(Ok(__mocha_val.z()?)),
            Self::Byte => quote!(Ok(__mocha_val.b()?)),
            Self::Short => quote!(Ok(__mocha_val.s()?)),
            Self::Char => quote!(Ok(__mocha_val.c()?)),
            Self::Int => quote!(Ok(__mocha_val.i()?)),
            Self::Long => quote!(Ok(__mocha_val.j()?)),
            Self::Float => quote!(Ok(__mocha_val.f()?)),
            Self::Double => quote!(Ok(__mocha_val.d()?)),
            Self::String => quote!({
                let __mocha_obj = __mocha_val.l()?;
                if __mocha_obj.is_null() {
                    Ok(::std::string::String::new())
                } else {
                    let __mocha_js = #rt::jni::objects::JString::from(__mocha_obj);
                    Ok(env.get_string(&__mocha_js)?.into())
                }
            }),
            Self::Object => quote!(Ok(__mocha_val.l()?)),
            Self::Void => quote!(Ok(())),
        }
    }

    /// Emits a zero-allocation compile-time `jni::signature::ReturnType`.
    fn jni_return_type_tokens(self, rt: &TokenStream2) -> TokenStream2 {
        match self {
            Self::Bool => quote!(#rt::jni::signature::ReturnType::Primitive(#rt::jni::signature::Primitive::Boolean)),
            Self::Byte => quote!(#rt::jni::signature::ReturnType::Primitive(#rt::jni::signature::Primitive::Byte)),
            Self::Short => quote!(#rt::jni::signature::ReturnType::Primitive(#rt::jni::signature::Primitive::Short)),
            Self::Char => quote!(#rt::jni::signature::ReturnType::Primitive(#rt::jni::signature::Primitive::Char)),
            Self::Int => quote!(#rt::jni::signature::ReturnType::Primitive(#rt::jni::signature::Primitive::Int)),
            Self::Long => quote!(#rt::jni::signature::ReturnType::Primitive(#rt::jni::signature::Primitive::Long)),
            Self::Float => quote!(#rt::jni::signature::ReturnType::Primitive(#rt::jni::signature::Primitive::Float)),
            Self::Double => quote!(#rt::jni::signature::ReturnType::Primitive(#rt::jni::signature::Primitive::Double)),
            Self::Void => quote!(#rt::jni::signature::ReturnType::Primitive(#rt::jni::signature::Primitive::Void)),
            Self::String | Self::Object => quote!(#rt::jni::signature::ReturnType::Object),
        }
    }

    /// Emits a zero-allocation `jni::signature::JavaType` for `get_static_field_unchecked`.
    fn jni_java_type_tokens(self, rt: &TokenStream2) -> TokenStream2 {
        match self {
            Self::Bool => quote!(#rt::jni::signature::JavaType::Primitive(#rt::jni::signature::Primitive::Boolean)),
            Self::Byte => quote!(#rt::jni::signature::JavaType::Primitive(#rt::jni::signature::Primitive::Byte)),
            Self::Short => quote!(#rt::jni::signature::JavaType::Primitive(#rt::jni::signature::Primitive::Short)),
            Self::Char => quote!(#rt::jni::signature::JavaType::Primitive(#rt::jni::signature::Primitive::Char)),
            Self::Int => quote!(#rt::jni::signature::JavaType::Primitive(#rt::jni::signature::Primitive::Int)),
            Self::Long => quote!(#rt::jni::signature::JavaType::Primitive(#rt::jni::signature::Primitive::Long)),
            Self::Float => quote!(#rt::jni::signature::JavaType::Primitive(#rt::jni::signature::Primitive::Float)),
            Self::Double => quote!(#rt::jni::signature::JavaType::Primitive(#rt::jni::signature::Primitive::Double)),
            Self::Void => quote!(#rt::jni::signature::JavaType::Primitive(#rt::jni::signature::Primitive::Void)),
            // `String::new()` does not allocate on the heap; `jni` only inspects the
            // `JavaType::Object` variant when dispatching `GetStaticObjectField`.
            Self::String | Self::Object => {
                quote!(#rt::jni::signature::JavaType::Object(::std::string::String::new()))
            }
        }
    }
}

fn ffm_handle_tag(ty: Option<&Type>, rt: &TokenStream2) -> TokenStream2 {
    if let Some(Type::Path(tp)) = ty
        && tp.qself.is_none()
        && let Some(seg) = tp.path.segments.last()
    {
        let name = seg.ident.to_string();
        if name != "Object" && name != "Array" && name != "String" {
            return quote!(#ty);
        }
    }
    quote!(#rt::Object)
}

#[allow(clippy::too_many_arguments)]
fn emit_ffm_method_body(
    rt: &TokenStream2,
    strict_ffm: bool,
    java_name: &str,
    binding_kind: TokenStream2,
    desc_expr: &TokenStream2,
    is_instance: bool,
    param_kinds: &[JniKind],
    param_idents: &[syn::Ident],
    ret_kind: JniKind,
    jni_fallback: TokenStream2,
) -> TokenStream2 {
    let mut c_param_tys = vec![quote!(*mut u8)];
    let mut c_call_args = vec![quote!(&mut __mocha_err as *mut u8)];
    if is_instance {
        c_param_tys.push(quote!(i64));
        c_call_args.push(quote!(obj.raw() as i64));
    }
    for (&kind, ident) in param_kinds.iter().zip(param_idents.iter()) {
        c_param_tys.push(kind.ffm_c_ty());
        c_call_args.push(kind.ffm_to_c_arg(ident));
    }
    let c_ret_ty = ret_kind.ffm_c_ty();
    let convert_ret = ret_kind.ffm_from_c_ret(rt);
    let fallback_branch = if strict_ffm {
        quote! {
            ::core::result::Result::Err(#rt::NativeError::unsupported_backend(
                "Panama FFM upcalls are unavailable (requires Java 22+)",
            ))
        }
    } else {
        quote! {
            let mut env = ctx.env()?;
            #jni_fallback
        }
    };

    quote! {
        if #rt::upcall::is_ffm_available() {
            static __MOCHA_STUB: ::core::sync::atomic::AtomicUsize =
                ::core::sync::atomic::AtomicUsize::new(0);
            let __addr = #rt::upcall::get_or_register_direct_with(
                &__MOCHA_STUB,
                Self::CLASS_NAME,
                #java_name,
                || #desc_expr,
                #rt::BindingKind::#binding_kind,
            )?;
            let __f: unsafe extern "C" fn(#(#c_param_tys),*) -> #c_ret_ty =
                unsafe { ::core::mem::transmute(__addr) };
            let mut __mocha_err: u8 = 0;
            let __mocha_raw = unsafe { __f(#(#c_call_args),*) };
            if __mocha_err != 0 {
                return ::core::result::Result::Err(#rt::upcall::take_pending_exception());
            }
            return ::core::result::Result::Ok(#convert_ret);
        }
        #fallback_branch
    }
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
            "#[mocha_bind] class/interface name must not be empty",
        ));
    }

    let rt = crate::parse::runtime_crate();
    let _lazy = args.lazy;
    let class_widen_tokens = match args.widen.as_deref() {
        Some("accessible") => quote! { ::core::option::Option::Some(#rt::mocha_bytecode::ClassWiden::Accessible) },
        Some("extendable") => quote! { ::core::option::Option::Some(#rt::mocha_bytecode::ClassWiden::Extendable) },
        _ => quote! { ::core::option::Option::None },
    };

    let mut emitters = Vec::new();
    let mut jni_methods = Vec::new();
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
        let overrides = parse_member_overrides(&method.attrs)?;
        let use_ffm = match overrides.backend {
            Some(MemberBackendOverride::Ffm) => true,
            Some(MemberBackendOverride::Jni | MemberBackendOverride::Bytecode) => false,
            None => matches!(args.backend, BindBackendAttr::Ffm | BindBackendAttr::FfmDynamic),
        };
        let strict_ffm = matches!(args.backend, BindBackendAttr::Ffm | BindBackendAttr::FfmDynamic)
            && overrides.backend != Some(MemberBackendOverride::Jni);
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
                    if is_instance { quote!(InstanceFieldSetter) } else { quote!(StaticFieldSetter) }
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

    Ok(quote! {
        #upcall_pack_submit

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
    })
}
