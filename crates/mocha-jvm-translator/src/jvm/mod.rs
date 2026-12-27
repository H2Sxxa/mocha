mod annotation;
mod class;
mod native_block;
mod shadow;
pub mod translator;
mod try_catch;
pub mod types;

use std::collections::{HashMap, HashSet};

use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{
    Expr, ExprArray, FnArg, Ident, ItemFn, LitStr, Meta, Pat, ReturnType, Token,
    parse::{Parse, ParseStream},
};

use native_block::LiftedNatives;
use translator::{
    Binding, SiblingMethod, SyntaxRegistry, translate_constructor_with_registry,
    translate_stmts_with_registry,
};
pub use types::{
    JvmValType, parse_val_type, static_type_descriptor_lit, type_descriptor_cow_tokens,
    type_descriptor_tokens,
};

pub use class::{expand_jvm_class, expand_jvm_class_impl, expand_jvm_class_impl_with_registry};

enum ClassRef {
    Literal(LitStr),
    TypePath(syn::Path),
}

impl ClassRef {
    fn parse_expr(expr: &Expr) -> syn::Result<Self> {
        match expr {
            Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(s),
                ..
            }) => Ok(Self::Literal(s.clone())),
            Expr::Path(syn::ExprPath { path, .. }) => Ok(Self::TypePath(path.clone())),
            _ => Err(syn::Error::new_spanned(
                expr,
                "expected a class name string literal or a #[mocha_bind] type path",
            )),
        }
    }

    fn to_tokens(&self) -> TokenStream2 {
        match self {
            Self::Literal(lit) => {
                let normalized = lit.value().trim().replace('.', "/");
                quote!(#normalized)
            }
            Self::TypePath(path) => quote!(#path::CLASS_NAME),
        }
    }
}

/// Parsed arguments for `#[mocha_class("pkg/Name", extends = ..., implements = [...])]`.
pub struct JvmClassArgs {
    class_name: Expr,
    extends: Option<ClassRef>,
    implements: Vec<ClassRef>,
}

impl Parse for JvmClassArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let class_name: Expr = input.parse()?;
        let mut extends = None;
        let mut implements = Vec::new();
        while input.peek(Token![,]) {
            let _comma: Token![,] = input.parse()?;
            if input.is_empty() {
                break;
            }
            let meta: Meta = input.parse()?;
            let Meta::NameValue(nv) = meta else {
                return Err(syn::Error::new_spanned(
                    meta,
                    "expected `extends = ...` or `implements = [...]`",
                ));
            };
            if nv.path.is_ident("extends") {
                extends = Some(ClassRef::parse_expr(&nv.value)?);
            } else if nv.path.is_ident("implements") {
                let Expr::Array(ExprArray { elems, .. }) = &nv.value else {
                    return Err(syn::Error::new_spanned(
                        &nv.value,
                        "`implements` expects an array of interface names or #[mocha_bind] types",
                    ));
                };
                for elem in elems {
                    implements.push(ClassRef::parse_expr(elem)?);
                }
            } else {
                return Err(syn::Error::new_spanned(
                    nv.path,
                    "unknown #[mocha_class] option; expected `extends` or `implements`",
                ));
            }
        }
        Ok(Self {
            class_name,
            extends,
            implements,
        })
    }
}

/// Expands `#[mocha_fn]` on a Rust function into a zero-JNI builder function
/// returning `mocha_bytecode::CodeBuilder`.
pub fn expand_jvm_fn(function: ItemFn) -> syn::Result<TokenStream2> {
    let registry = SyntaxRegistry::standard();
    expand_jvm_fn_with_registry(function, &registry)
}

/// Expands `#[mocha_fn]` using a caller-supplied [`SyntaxRegistry`].
pub fn expand_jvm_fn_with_registry(
    function: ItemFn,
    registry: &SyntaxRegistry,
) -> syn::Result<TokenStream2> {
    let empty_siblings = HashMap::new();
    let empty_statics = HashMap::new();
    let empty_const_strings = HashMap::new();
    let empty_rust_types = HashMap::new();
    let (tokens, _) = expand_jvm_fn_with_siblings(
        function,
        &empty_siblings,
        &empty_statics,
        &empty_const_strings,
        &empty_rust_types,
        None,
        MethodKind::Standalone,
        None,
        None,
        registry,
    )?;
    Ok(tokens)
}

/// Expands a `#[mocha_fn]` function and returns both its generated tokens
/// (including lifted inline `mocha_jvm::native!(...)` functions) and registrar
/// identifiers for auto-registration by `#[mocha_inject]`.
pub fn expand_jvm_fn_with_natives(
    function: ItemFn,
    bridge_class: Option<String>,
) -> syn::Result<(TokenStream2, Vec<Ident>)> {
    let empty_siblings = HashMap::new();
    let empty_statics = HashMap::new();
    let empty_const_strings = HashMap::new();
    let empty_rust_types = HashMap::new();
    let registry = SyntaxRegistry::standard();
    expand_jvm_fn_with_siblings(
        function,
        &empty_siblings,
        &empty_statics,
        &empty_const_strings,
        &empty_rust_types,
        bridge_class,
        MethodKind::Standalone,
        None,
        None,
        &registry,
    )
}

pub(in crate::jvm) enum MethodKind {
    Standalone,
    ClassStatic,
    Instance,
    Constructor {
        super_args: usize,
        init_fields: Vec<(String, Expr)>,
    },
}

/// Extracts an optional `#[rename("jvmName")]` (or legacy
/// `#[java(name = "jvmName")]`) override and removes it before rustc sees it.
pub(in crate::jvm) fn extract_java_method_name(
    attrs: &mut Vec<syn::Attribute>,
) -> syn::Result<Option<String>> {
    let mut java_name = None;
    let mut keep = Vec::with_capacity(attrs.len());
    for attr in attrs.drain(..) {
        if attr.path().is_ident("rename") {
            let lit: LitStr = attr.parse_args()?;
            java_name = Some(lit.value());
            continue;
        }
        if !attr.path().is_ident("java") {
            keep.push(attr);
            continue;
        }
        let metas =
            attr.parse_args_with(syn::punctuated::Punctuated::<Meta, Token![,]>::parse_terminated)?;
        for meta in metas {
            let Meta::NameValue(nv) = meta else {
                return Err(syn::Error::new_spanned(
                    meta,
                    "expected `#[rename(\"jvmName\")]` or `#[java(name = \"jvmName\")]`",
                ));
            };
            if !nv.path.is_ident("name") {
                return Err(syn::Error::new_spanned(
                    nv.path,
                    "unsupported #[java(...)] option; expected `name`",
                ));
            }
            let syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(lit),
                ..
            }) = &nv.value
            else {
                return Err(syn::Error::new_spanned(
                    nv.value,
                    "`name` must be a string literal",
                ));
            };
            java_name = Some(lit.value());
        }
    }
    *attrs = keep;
    Ok(java_name)
}

/// Extracts an optional `#[signature("...")]` JVM generic signature attribute and removes it
/// before rustc sees it.
pub(in crate::jvm) fn extract_java_signature(
    attrs: &mut Vec<syn::Attribute>,
) -> syn::Result<Option<String>> {
    let mut signature = None;
    let mut keep = Vec::with_capacity(attrs.len());
    for attr in attrs.drain(..) {
        if attr.path().is_ident("signature") {
            let lit: LitStr = attr.parse_args()?;
            signature = Some(lit.value());
            continue;
        }
        keep.push(attr);
    }
    *attrs = keep;
    Ok(signature)
}

pub(in crate::jvm) fn expand_jvm_fn_with_siblings(
    function: ItemFn,
    siblings: &HashMap<String, SiblingMethod>,
    static_bindings: &HashMap<String, Binding>,
    const_strings: &HashMap<String, String>,
    binding_rust_types: &HashMap<String, syn::Type>,
    bridge_class: Option<String>,
    kind: MethodKind,
    self_type: Option<syn::Type>,
    builder_ident: Option<Ident>,
    registry: &SyntaxRegistry,
) -> syn::Result<(TokenStream2, Vec<Ident>)> {
    let is_constructor = matches!(kind, MethodKind::Constructor { .. });
    let is_instance =
        matches!(kind, MethodKind::Instance) || matches!(kind, MethodKind::Constructor { .. });
    let vis = &function.vis;
    let ident = &function.sig.ident;

    let mut bindings = static_bindings.clone();
    let mut rust_types = binding_rust_types.clone();
    let mut rust_params = Vec::new();
    let mut jvm_arg_types: Vec<(u16, JvmValType, TokenStream2)> = Vec::new();
    let mut jvm_arg_index = 0usize;
    let mut next_local = u16::from(is_instance);

    for (idx, input) in function.sig.inputs.iter().enumerate() {
        if idx == 0 && matches!(input, FnArg::Receiver(_)) {
            if !is_instance {
                return Err(syn::Error::new_spanned(
                    input,
                    "standalone Mocha functions cannot take `&self`",
                ));
            }
            continue;
        }
        let FnArg::Typed(pat_type) = input else {
            return Err(syn::Error::new_spanned(
                input,
                "`self` may only appear as the first parameter",
            ));
        };
        let Pat::Ident(pat_ident) = pat_type.pat.as_ref() else {
            return Err(syn::Error::new_spanned(
                &pat_type.pat,
                "Mocha bytecode parameters must be simple identifiers",
            ));
        };
        let is_rust_const = pat_type
            .attrs
            .iter()
            .any(|attr| attr.path().is_ident("rust"));
        if is_rust_const && self_type.is_some() {
            return Err(syn::Error::new_spanned(
                pat_type,
                "#[mocha_class_impl] methods cannot take `#[rust]` parameters",
            ));
        }
        let param_ident = pat_ident.ident.clone();
        let param_name = param_ident.to_string();
        let ty = parse_val_type(&pat_type.ty)?;
        rust_types.insert(param_name.clone(), (*pat_type.ty).clone());

        if is_rust_const {
            let param_ty = &pat_type.ty;
            rust_params.push(quote! { #param_ident: #param_ty });
            bindings.insert(
                param_name,
                Binding::RustConst {
                    value: quote!(#param_ident),
                    ty,
                },
            );
        } else {
            let slot = next_local;
            let desc_tok = type_descriptor_tokens(&pat_type.ty)?;
            let array_elem = types::extract_array_elem_kind(&pat_type.ty)?;
            jvm_arg_types.push((slot, ty, desc_tok));
            bindings.insert(
                param_name,
                Binding::JvmArg {
                    index: jvm_arg_index,
                    ty,
                    array_elem,
                },
            );
            jvm_arg_index += 1;
            next_local = next_local.saturating_add(ty.slots());
        }
    }

    let expected_return = if is_constructor {
        JvmValType::Void
    } else {
        match &function.sig.output {
            ReturnType::Default => JvmValType::Void,
            ReturnType::Type(_, ty) => parse_val_type(ty)?,
        }
    };
    let expected_return_syn = if is_constructor {
        None
    } else {
        match &function.sig.output {
            ReturnType::Default => None,
            ReturnType::Type(_, ty) => Some((**ty).clone()),
        }
    };

    let mut lifted = LiftedNatives::new(ident.to_string(), bridge_class);
    let ops = if let MethodKind::Constructor { init_fields, .. } = &kind {
        let class_ty = self_type.clone().ok_or_else(|| {
            syn::Error::new_spanned(&function.sig, "constructors require a #[mocha_class] type")
        })?;
        translate_constructor_with_registry(
            &function.block.stmts,
            init_fields,
            bindings,
            siblings,
            const_strings,
            rust_types,
            class_ty,
            &mut lifted,
            next_local,
            registry,
        )?
    } else {
        translate_stmts_with_registry(
            &function.block.stmts,
            bindings,
            siblings,
            const_strings,
            rust_types,
            self_type.clone(),
            &mut lifted,
            next_local,
            expected_return,
            expected_return_syn,
            registry,
        )?
    };
    let lifted_items = lifted.items;
    let registrars = lifted.registrars;

    let (ctor_prelude, ctor_epilogue) = match &kind {
        MethodKind::Constructor { super_args, .. } => {
            if *super_args > jvm_arg_types.len() {
                return Err(syn::Error::new_spanned(
                    &function.sig,
                    format!(
                        "`#[super_args({super_args})]` exceeds constructor parameter count ({})",
                        jvm_arg_types.len()
                    ),
                ));
            }
            let mut desc_pushes = Vec::with_capacity(*super_args);
            let mut load_ops = Vec::with_capacity(*super_args);
            for (slot, ty, desc_tok) in &jvm_arg_types[..*super_args] {
                desc_pushes.push(quote! { __super_desc.push_str(&(#desc_tok)); });
                let load_op = match ty {
                    JvmValType::Int => quote! { __code.iload(#slot); },
                    JvmValType::Long => quote! { __code.lload(#slot); },
                    JvmValType::Float => quote! { __code.fload(#slot); },
                    JvmValType::Double => quote! { __code.dload(#slot); },
                    JvmValType::StringRef | JvmValType::Ref | JvmValType::Dynamic => {
                        quote! { __code.aload(#slot); }
                    }
                    JvmValType::Void => quote! {},
                };
                load_ops.push(load_op);
            }
            (
                quote! {
                    let mut __super_desc = ::std::string::String::from("(");
                    #(#desc_pushes)*
                    __super_desc.push_str(")V");
                    __code.load_this();
                    #(#load_ops)*
                    __code.invoke_special(Self::__MOCHA_SUPER_CLASS, "<init>", &__super_desc);
                },
                quote! { __code.return_void(); },
            )
        }
        MethodKind::ClassStatic | MethodKind::Instance => (quote!(), quote!()),
        MethodKind::Standalone => (quote!(), quote!()),
    };

    let rt = crate::parse::runtime_crate();
    let builder_ident = builder_ident.unwrap_or_else(|| ident.clone());
    let emit_standalone_shadow = self_type.is_none();
    let body = quote! {
        let mut __code = #rt::mocha_bytecode::CodeBuilder::new();
        #ctor_prelude
        #(#ops)*
        #ctor_epilogue
        __code
    };
    let builder_fn = if let Some(self_ty) = self_type {
        quote! {
            #rt::__if_pack! {
                impl #self_ty {
                    #[allow(unused_variables)]
                    fn #builder_ident(#(#rust_params),*) -> #rt::mocha_bytecode::CodeBuilder {
                        #body
                    }
                }
            }
        }
    } else {
        quote! {
            #rt::__if_pack! {
                #[allow(unused_variables)]
                #vis fn #builder_ident(#(#rust_params),*) -> #rt::mocha_bytecode::CodeBuilder {
                    #body
                }
            }
        }
    };

    let shadow_module = if emit_standalone_shadow {
        shadow::expand_standalone_shadow(&function)
    } else {
        quote!()
    };

    Ok((
        quote! {
            #(#lifted_items)*
            #shadow_module
            #builder_fn
        },
        registrars,
    ))
}

pub(in crate::jvm) fn resolve_string_consts(
    raw: &HashMap<String, syn::Expr>,
) -> HashMap<String, String> {
    let mut resolved = HashMap::new();
    let mut visiting = HashSet::new();
    for name in raw.keys() {
        resolve_string_const(name, raw, &mut visiting, &mut resolved);
    }
    resolved
}

fn resolve_string_const(
    name: &str,
    raw: &HashMap<String, syn::Expr>,
    visiting: &mut HashSet<String>,
    resolved: &mut HashMap<String, String>,
) -> Option<String> {
    if let Some(value) = resolved.get(name) {
        return Some(value.clone());
    }
    if !visiting.insert(name.to_string()) {
        return None;
    }
    let Some(expr) = raw.get(name) else {
        visiting.remove(name);
        return None;
    };
    let value = resolve_string_const_expr(expr, raw, visiting, resolved);
    visiting.remove(name);
    if let Some(value) = &value {
        resolved.insert(name.to_string(), value.clone());
    }
    value
}

fn resolve_string_const_expr(
    expr: &Expr,
    raw: &HashMap<String, syn::Expr>,
    visiting: &mut HashSet<String>,
    resolved: &mut HashMap<String, String>,
) -> Option<String> {
    match expr {
        Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(value),
            ..
        }) => Some(value.value()),
        Expr::Paren(value) => resolve_string_const_expr(&value.expr, raw, visiting, resolved),
        Expr::Reference(value) => resolve_string_const_expr(&value.expr, raw, visiting, resolved),
        Expr::Path(path) => {
            if let Some(ident) = path.path.get_ident() {
                return resolve_string_const(&ident.to_string(), raw, visiting, resolved);
            }
            if path.path.segments.len() == 2
                && path
                    .path
                    .segments
                    .first()
                    .is_some_and(|segment| segment.ident == "Self")
            {
                let name = path.path.segments.last()?.ident.to_string();
                return resolve_string_const(&name, raw, visiting, resolved);
            }
            None
        }
        Expr::Macro(mac) if mac.mac.path.is_ident("concat") => {
            let parts = mac
                .mac
                .parse_body_with(syn::punctuated::Punctuated::<Expr, Token![,]>::parse_terminated)
                .ok()?;
            let mut out = String::new();
            for part in parts {
                out.push_str(&resolve_string_const_expr(&part, raw, visiting, resolved)?);
            }
            Some(out)
        }
        _ => None,
    }
}

pub(in crate::jvm) fn strip_mocha_attrs(attrs: &[syn::Attribute]) -> Vec<syn::Attribute> {
    attrs
        .iter()
        .filter(|attr| {
            !matches!(
                attr.path()
                    .get_ident()
                    .map(|ident| ident.to_string())
                    .as_deref(),
                Some("annotate" | "jvm" | "rename" | "signature" | "java" | "rust" | "super_args")
            )
        })
        .cloned()
        .collect()
}
