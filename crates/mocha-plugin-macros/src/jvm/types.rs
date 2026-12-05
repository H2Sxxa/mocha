use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{Expr, ExprLit, Lit, Type};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum JvmValType {
    Int,
    Long,
    Float,
    Double,
    Ref,
    StringRef,
    Void,
    Dynamic,
}

impl JvmValType {
    pub(super) fn slots(self) -> u16 {
        match self {
            Self::Long | Self::Double => 2,
            Self::Void => 0,
            Self::Int | Self::Float | Self::Ref | Self::StringRef | Self::Dynamic => 1,
        }
    }

    pub(crate) fn jvm_descriptor(self) -> &'static str {
        match self {
            Self::Int => "I",
            Self::Long => "J",
            Self::Float => "F",
            Self::Double => "D",
            Self::StringRef => "Ljava/lang/String;",
            Self::Ref | Self::Dynamic => "Ljava/lang/Object;",
            Self::Void => "V",
        }
    }

    pub(crate) fn java_value_kind_tokens(self) -> TokenStream2 {
        match self {
            Self::Void => quote!(::mocha_plugin_sdk::__private::JavaValueKind::Void),
            Self::Int => quote!(::mocha_plugin_sdk::__private::JavaValueKind::Int),
            Self::Long => quote!(::mocha_plugin_sdk::__private::JavaValueKind::Long),
            Self::Float => quote!(::mocha_plugin_sdk::__private::JavaValueKind::Float),
            Self::Double => quote!(::mocha_plugin_sdk::__private::JavaValueKind::Double),
            Self::StringRef => quote!(::mocha_plugin_sdk::__private::JavaValueKind::String),
            Self::Ref | Self::Dynamic => {
                quote!(::mocha_plugin_sdk::__private::JavaValueKind::Object)
            }
        }
    }

    pub(super) fn local_kind_tokens(self) -> Option<TokenStream2> {
        match self {
            Self::Int => Some(quote!(::mocha_bytecode::LocalKind::Int)),
            Self::Long => Some(quote!(::mocha_bytecode::LocalKind::Long)),
            Self::Float => Some(quote!(::mocha_bytecode::LocalKind::Float)),
            Self::Double => Some(quote!(::mocha_bytecode::LocalKind::Double)),
            Self::Ref | Self::StringRef => Some(quote!(::mocha_bytecode::LocalKind::Reference)),
            Self::Void | Self::Dynamic => None,
        }
    }

    pub(super) fn println_descriptor(self) -> &'static str {
        match self {
            Self::Int => "(I)V",
            Self::Long => "(J)V",
            Self::Float => "(F)V",
            Self::Double => "(D)V",
            Self::StringRef => "(Ljava/lang/String;)V",
            Self::Ref | Self::Dynamic => "(Ljava/lang/Object;)V",
            Self::Void => "()V",
        }
    }
}

pub(crate) fn parse_val_type(ty: &Type) -> syn::Result<JvmValType> {
    if let Type::Reference(reference) = ty
        && let Type::Path(path) = reference.elem.as_ref()
        && path.path.is_ident("str")
    {
        return Ok(JvmValType::StringRef);
    }
    if let Type::Tuple(tuple) = ty
        && tuple.elems.is_empty()
    {
        return Ok(JvmValType::Void);
    }
    let Type::Path(path) = ty else {
        return Err(syn::Error::new_spanned(
            ty,
            "expected one of (), bool, i32, i64, f32, f64, &str, String, or Object",
        ));
    };
    let Some(ident) = path.path.get_ident() else {
        return Err(syn::Error::new_spanned(
            ty,
            "expected one of (), bool, i32, i64, f32, f64, &str, String, or Object",
        ));
    };
    match ident.to_string().as_str() {
        "i32" | "bool" => Ok(JvmValType::Int),
        "i64" => Ok(JvmValType::Long),
        "f32" => Ok(JvmValType::Float),
        "f64" => Ok(JvmValType::Double),
        "String" => Ok(JvmValType::StringRef),
        "Object" | "Ref" => Ok(JvmValType::Ref),
        other => Err(syn::Error::new_spanned(
            ty,
            format!(
                "unsupported #[mocha_jvm] type `{other}`; use (), bool, i32, i64, f32, f64, &str, String, or Object"
            ),
        )),
    }
}

pub(super) fn descriptor_type(expr: &Expr) -> syn::Result<JvmValType> {
    let Expr::Lit(ExprLit {
        lit: Lit::Str(lit), ..
    }) = expr
    else {
        return Ok(JvmValType::Ref);
    };
    Ok(parse_jvm_type_prefix(&lit.value()))
}

pub(super) fn return_descriptor_type(expr: &Expr) -> syn::Result<JvmValType> {
    let Expr::Lit(ExprLit {
        lit: Lit::Str(lit), ..
    }) = expr
    else {
        return Ok(JvmValType::Void);
    };
    let value = lit.value();
    let Some((_, ret)) = value.split_once(')') else {
        return Err(syn::Error::new_spanned(
            expr,
            format!("invalid JVM method descriptor `{value}`"),
        ));
    };
    Ok(parse_jvm_type_prefix(ret))
}

fn parse_jvm_type_prefix(desc: &str) -> JvmValType {
    if desc == "Ljava/lang/String;" {
        return JvmValType::StringRef;
    }
    match desc.as_bytes().first().copied() {
        Some(b'V') => JvmValType::Void,
        Some(b'Z' | b'B' | b'C' | b'S' | b'I') => JvmValType::Int,
        Some(b'J') => JvmValType::Long,
        Some(b'F') => JvmValType::Float,
        Some(b'D') => JvmValType::Double,
        _ => JvmValType::Ref,
    }
}
