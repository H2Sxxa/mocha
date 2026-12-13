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

    pub(crate) fn java_value_kind_tokens(self) -> TokenStream2 {
        let rt = crate::parse::runtime_crate();
        match self {
            Self::Void => quote!(#rt::__private::JavaValueKind::Void),
            Self::Int => quote!(#rt::__private::JavaValueKind::Int),
            Self::Long => quote!(#rt::__private::JavaValueKind::Long),
            Self::Float => quote!(#rt::__private::JavaValueKind::Float),
            Self::Double => quote!(#rt::__private::JavaValueKind::Double),
            Self::StringRef => quote!(#rt::__private::JavaValueKind::String),
            Self::Ref | Self::Dynamic => quote!(#rt::__private::JavaValueKind::Object),
        }
    }

    pub(super) fn local_kind_tokens(self) -> Option<TokenStream2> {
        let rt = crate::parse::runtime_crate();
        match self {
            Self::Int => Some(quote!(#rt::mocha_bytecode::LocalKind::Int)),
            Self::Long => Some(quote!(#rt::mocha_bytecode::LocalKind::Long)),
            Self::Float => Some(quote!(#rt::mocha_bytecode::LocalKind::Float)),
            Self::Double => Some(quote!(#rt::mocha_bytecode::LocalKind::Double)),
            Self::Ref | Self::StringRef => Some(quote!(#rt::mocha_bytecode::LocalKind::Reference)),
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

pub(crate) fn extract_array_elem_kind(ty: &syn::Type) -> syn::Result<Option<ArrayElemKind>> {
    let syn::Type::Path(tp) = ty else {
        return Ok(None);
    };
    let Some(last) = tp.path.segments.last() else {
        return Ok(None);
    };
    if last.ident != "Array" {
        return Ok(None);
    }
    let syn::PathArguments::AngleBracketed(args) = &last.arguments else {
        return Ok(None);
    };
    let Some(syn::GenericArgument::Type(inner)) = args.args.first() else {
        return Ok(None);
    };
    if let syn::Type::Path(itp) = inner
        && let Some(id) = itp.path.get_ident()
    {
        return Ok(Some(match id.to_string().as_str() {
            "bool" | "i8" => ArrayElemKind::Byte,
            "i16" => ArrayElemKind::Short,
            "u16" => ArrayElemKind::Char,
            "i32" => ArrayElemKind::Int,
            "i64" => ArrayElemKind::Long,
            "f32" => ArrayElemKind::Float,
            "f64" => ArrayElemKind::Double,
            _ => ArrayElemKind::Ref,
        }));
    }
    Ok(Some(ArrayElemKind::Ref))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArrayElemKind {
    Byte,
    Short,
    Char,
    Int,
    Long,
    Float,
    Double,
    Ref,
}

impl ArrayElemKind {
    pub(crate) fn val_type(self) -> JvmValType {
        match self {
            Self::Byte | Self::Short | Self::Char | Self::Int => JvmValType::Int,
            Self::Long => JvmValType::Long,
            Self::Float => JvmValType::Float,
            Self::Double => JvmValType::Double,
            Self::Ref => JvmValType::Ref,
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
            "expected a JVM primitive, String, Array<T>, or Java class type path",
        ));
    };
    if let Some(ident) = path.path.get_ident() {
        return match ident.to_string().as_str() {
            "bool" | "i8" | "i16" | "u16" | "i32" => Ok(JvmValType::Int),
            "i64" => Ok(JvmValType::Long),
            "f32" => Ok(JvmValType::Float),
            "f64" => Ok(JvmValType::Double),
            "String" => Ok(JvmValType::StringRef),
            _ => Ok(JvmValType::Ref),
        };
    }
    Ok(JvmValType::Ref)
}

/// Returns a compile-time `&'static str` descriptor literal if `ty` is a
/// primitive, `String`/`&str`, `Object`/`Ref`, `()`, or a 1D array of one.
pub(crate) fn static_type_descriptor_lit(ty: &Type) -> Option<&'static str> {
    if let Type::Reference(reference) = ty
        && let Type::Path(path) = reference.elem.as_ref()
        && path.path.is_ident("str")
    {
        return Some("Ljava/lang/String;");
    }
    if let Type::Tuple(tuple) = ty
        && tuple.elems.is_empty()
    {
        return Some("V");
    }
    let Type::Path(type_path) = ty else {
        return None;
    };
    if let Some(ident) = type_path.path.get_ident() {
        return match ident.to_string().as_str() {
            "bool" => Some("Z"),
            "i8" => Some("B"),
            "i16" => Some("S"),
            "u16" => Some("C"),
            "i32" => Some("I"),
            "i64" => Some("J"),
            "f32" => Some("F"),
            "f64" => Some("D"),
            "String" => Some("Ljava/lang/String;"),
            "Object" | "Ref" => Some("Ljava/lang/Object;"),
            _ => None,
        };
    }
    if let Some(last) = type_path.path.segments.last()
        && last.ident == "Array"
        && let syn::PathArguments::AngleBracketed(args) = &last.arguments
        && let Some(syn::GenericArgument::Type(elem_ty)) = args.args.first()
    {
        return match static_type_descriptor_lit(elem_ty) {
            Some("Z") => Some("[Z"),
            Some("B") => Some("[B"),
            Some("S") => Some("[S"),
            Some("C") => Some("[C"),
            Some("I") => Some("[I"),
            Some("J") => Some("[J"),
            Some("F") => Some("[F"),
            Some("D") => Some("[D"),
            Some("Ljava/lang/String;") => Some("[Ljava/lang/String;"),
            Some("Ljava/lang/Object;") => Some("[Ljava/lang/Object;"),
            _ => None,
        };
    }
    None
}

/// Emits a `Cow<'static, str>` expression representing the exact JVM
/// field/parameter type descriptor for `ty` without heap allocation for
/// primitives, `String`, `Object`, primitive arrays, and `#[mocha_bind]` types.
pub(crate) fn type_descriptor_cow_tokens(ty: &Type) -> syn::Result<TokenStream2> {
    if let Some(lit) = static_type_descriptor_lit(ty) {
        return Ok(quote!(::std::borrow::Cow::Borrowed(#lit)));
    }
    let Type::Path(type_path) = ty else {
        return Err(syn::Error::new_spanned(
            ty,
            "expected a JVM primitive, String, Array<T>, or Java class type path",
        ));
    };
    if let Some(last) = type_path.path.segments.last()
        && last.ident == "Array"
        && let syn::PathArguments::AngleBracketed(args) = &last.arguments
        && let Some(syn::GenericArgument::Type(elem_ty)) = args.args.first()
    {
        let elem_desc = type_descriptor_cow_tokens(elem_ty)?;
        return Ok(quote!(::std::borrow::Cow::Owned(::std::format!("[{}", #elem_desc))));
    }
    Ok(quote!(::std::borrow::Cow::Borrowed(#type_path::DESCRIPTOR)))
}

/// Emits a `String` expression representing the exact JVM field/parameter type
/// descriptor for `ty` (e.g. `"Z"`, `"I"`, `"Ljava/lang/String;"`, `"[I"`, or
/// `format!("L{};", Player::CLASS_NAME)`).
pub(crate) fn type_descriptor_tokens(ty: &Type) -> syn::Result<TokenStream2> {
    if let Some(lit) = static_type_descriptor_lit(ty) {
        return Ok(quote!(::std::string::String::from(#lit)));
    }
    let Type::Path(type_path) = ty else {
        return Err(syn::Error::new_spanned(
            ty,
            "expected a JVM primitive, String, Array<T>, or Java class type path",
        ));
    };
    if let Some(last) = type_path.path.segments.last()
        && last.ident == "Array"
        && let syn::PathArguments::AngleBracketed(args) = &last.arguments
        && let Some(syn::GenericArgument::Type(elem_ty)) = args.args.first()
    {
        let elem_desc = type_descriptor_tokens(elem_ty)?;
        return Ok(quote!(::std::format!("[{}", #elem_desc)));
    }
    Ok(quote!(::std::format!("L{};", #type_path::CLASS_NAME)))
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
