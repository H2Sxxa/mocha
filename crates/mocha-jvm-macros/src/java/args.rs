use proc_macro2::Span;
use syn::{
    Expr, ExprLit, Lit, LitStr, Meta, Token,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BindBackendAttr {
    Auto,
    Ffm,
    FfmDynamic,
    Jni,
    Bytecode,
}

pub(crate) struct JavaClassArgs {
    pub(super) owner: LitStr,
    pub(super) is_interface: bool,
    pub(super) widen: Option<String>,
    pub(super) backend: BindBackendAttr,
    pub(super) lazy: bool,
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
pub(super) enum MemberBackendOverride {
    Ffm,
    Jni,
    Bytecode,
}

pub(super) struct MemberAttrOverrides {
    pub(super) java_name: Option<String>,
    pub(super) descriptor: Option<String>,
    pub(super) field: Option<Option<String>>,
    pub(super) setter: bool,
    pub(super) ctor: bool,
    pub(super) widen: Option<(String, Span)>,
    pub(super) backend: Option<MemberBackendOverride>,
}

pub(super) fn parse_member_overrides(attrs: &[syn::Attribute]) -> syn::Result<MemberAttrOverrides> {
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
