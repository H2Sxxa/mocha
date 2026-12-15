use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::Type;

#[derive(Clone, Copy)]
pub(super) enum JniKind {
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

pub(super) fn classify_jni_type(ty: &Type) -> JniKind {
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
    pub(super) fn ffm_c_ty(self) -> TokenStream2 {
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

    pub(super) fn ffm_rust_ty(
        self,
        ty: Option<&Type>,
        rt: &TokenStream2,
    ) -> syn::Result<TokenStream2> {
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
                "`#[ffm]` methods cannot marshal Rust `String` directly; use `JvmObject` (`JvmHandle`) or `#[jni]`",
            )),
        }
    }

    pub(super) fn ffm_to_c_arg(self, ident: &syn::Ident) -> TokenStream2 {
        match self {
            Self::Bool => quote!(u8::from(#ident)),
            Self::Object => quote!(#ident.raw() as i64),
            _ => quote!(#ident),
        }
    }

    pub(super) fn ffm_from_c_ret(self, rt: &TokenStream2) -> TokenStream2 {
        match self {
            Self::Bool => quote!(__mocha_raw != 0),
            Self::Object => quote!(#rt::JvmHandle::from_raw(__mocha_raw as u64)),
            Self::Void => quote!(()),
            _ => quote!(__mocha_raw),
        }
    }

    pub(super) fn ffm_arg_to_jvalue(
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

    pub(super) fn ffm_extract_jni_return(self, rt: &TokenStream2) -> TokenStream2 {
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

    pub(super) fn param_ty(self, rt: &TokenStream2) -> TokenStream2 {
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

    pub(super) fn return_ty(self, rt: &TokenStream2) -> TokenStream2 {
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

    pub(super) fn needs_local_lifetime(self) -> bool {
        matches!(self, Self::Object)
    }

    /// Emits `(prep_stmt, jvalue_expr)` converting Rust parameter `ident` to `jni::objects::JValue`.
    pub(super) fn arg_to_jvalue(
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
    pub(super) fn extract_return(self, rt: &TokenStream2) -> TokenStream2 {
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
    pub(super) fn jni_return_type_tokens(self, rt: &TokenStream2) -> TokenStream2 {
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
    pub(super) fn jni_java_type_tokens(self, rt: &TokenStream2) -> TokenStream2 {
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
        if name != "JvmObject" && name != "Array" && name != "String" {
            return quote!(#ty);
        }
    }
    quote!(#rt::JvmObject)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_ffm_method_body(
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
