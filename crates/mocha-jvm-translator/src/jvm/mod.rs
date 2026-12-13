mod annotation;
mod native_block;
pub mod translator;
pub mod types;

use std::collections::HashMap;

use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{
    Expr, ExprArray, FnArg, Ident, Item, ItemFn, ItemMod, LitStr, Meta, Pat, ReturnType, Token,
    parse::{Parse, ParseStream},
};

use native_block::LiftedNatives;
use translator::{Binding, SiblingMethod, SyntaxRegistry, translate_stmts_with_registry};
pub use types::{
    JvmValType, parse_val_type, static_type_descriptor_lit, type_descriptor_cow_tokens,
    type_descriptor_tokens,
};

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
                "expected a class name string literal or a #[mocha_java] type path",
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

/// Parsed arguments for `#[mocha_jvm_class("pkg/Name", extends = ..., implements = [...])]`.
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
                        "`implements` expects an array of interface names or #[mocha_java] types",
                    ));
                };
                for elem in elems {
                    implements.push(ClassRef::parse_expr(elem)?);
                }
            } else {
                return Err(syn::Error::new_spanned(
                    nv.path,
                    "unknown #[mocha_jvm_class] option; expected `extends` or `implements`",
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

/// Expands `#[mocha_jvm]` on a Rust function into a zero-JNI builder function
/// returning `mocha_bytecode::CodeBuilder`.
pub fn expand_jvm_fn(function: ItemFn) -> syn::Result<TokenStream2> {
    let registry = SyntaxRegistry::standard();
    expand_jvm_fn_with_registry(function, &registry)
}

/// Expands `#[mocha_jvm]` on a Rust function using a custom [`SyntaxRegistry`].
pub fn expand_jvm_fn_with_registry(
    function: ItemFn,
    registry: &SyntaxRegistry,
) -> syn::Result<TokenStream2> {
    let empty_siblings = HashMap::new();
    let empty_statics = HashMap::new();
    let (tokens, _) = expand_jvm_fn_with_siblings(
        function,
        &empty_siblings,
        &empty_statics,
        None,
        MethodKind::Standalone,
        registry,
    )?;
    Ok(tokens)
}

/// Expands a `#[mocha_jvm]` function and returns both its generated tokens
/// (including any lifted inline `native!(...)` functions) and the registrar
/// function identifiers for auto-registration by `#[mocha_inject]`.
pub fn expand_jvm_fn_with_natives(
    function: ItemFn,
    bridge_class: Option<String>,
) -> syn::Result<(TokenStream2, Vec<Ident>)> {
    let empty_siblings = HashMap::new();
    let empty_statics = HashMap::new();
    let registry = SyntaxRegistry::standard();
    expand_jvm_fn_with_siblings(
        function,
        &empty_siblings,
        &empty_statics,
        bridge_class,
        MethodKind::Standalone,
        &registry,
    )
}

enum MethodKind<'a> {
    Standalone,
    ClassStatic,
    Instance,
    Constructor(&'a TokenStream2),
}

/// Expands `#[mocha_jvm_class("pkg/Helper", extends = ..., implements = [...])] mod helper { ... }`
/// so every function in the module compiles to pure JVM bytecode, supports `pub fn new(...)`
/// constructors and `&self` instance methods, and exposes `class_builder()` / `build_bytes()`.
/// Extracts an optional `#[rename("jvmMethodName")]` (or legacy
/// `#[java(name = "jvmMethodName")]`) override from a `#[mocha_class]` method's
/// attributes (removing it before rustc sees it).
fn extract_java_method_name(attrs: &mut Vec<syn::Attribute>) -> syn::Result<Option<String>> {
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
                    "expected `#[rename(\"jvmMethodName\")]` or `#[java(name = \"jvmMethodName\")]`",
                ));
            };
            if !nv.path.is_ident("name") {
                return Err(syn::Error::new_spanned(
                    nv.path,
                    "unsupported #[java(...)] option on #[mocha_class] method; expected `name`",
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

pub fn expand_jvm_class(args: JvmClassArgs, module: ItemMod) -> syn::Result<TokenStream2> {
    let registry = SyntaxRegistry::standard();
    expand_jvm_class_with_registry(args, module, &registry)
}

/// Expands `#[mocha_class]` using a caller-supplied [`SyntaxRegistry`], allowing
/// downstream proc-macro crates to add custom [`StmtRule`] / [`ExprRule`] syntax extensions.
pub fn expand_jvm_class_with_registry(
    args: JvmClassArgs,
    mut module: ItemMod,
    registry: &SyntaxRegistry,
) -> syn::Result<TokenStream2> {
    let internal_name: TokenStream2 = match &args.class_name {
        Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(lit),
            ..
        }) => {
            let normalized = lit.value().trim().replace('.', "/");
            if normalized.is_empty() {
                return Err(syn::Error::new_spanned(
                    lit,
                    "#[mocha_jvm_class] requires a non-empty class name",
                ));
            }
            quote!(#normalized)
        }
        other => quote!(#other),
    };
    let has_custom_super = args.extends.is_some();
    let super_tokens = match &args.extends {
        Some(class_ref) => class_ref.to_tokens(),
        None => quote!("java/lang/Object"),
    };
    let interface_tokens = args
        .implements
        .iter()
        .map(ClassRef::to_tokens)
        .collect::<Vec<_>>();
    let class_annotations = annotation::extract_jvm_annotations(&mut module.attrs)?;
    let Some((_, items)) = module.content else {
        return Err(syn::Error::new_spanned(
            module,
            "#[mocha_jvm_class] requires an inline module `mod name { ... }`",
        ));
    };

    let mut use_items = Vec::new();
    let mut functions = Vec::new();
    let mut siblings = HashMap::new();
    let mut method_entries = Vec::new();
    let mut field_entries = Vec::new();
    let mut static_bindings = HashMap::new();

    for item in items {
        match item {
            Item::Use(item_use) => {
                use_items.push(item_use);
            }
            Item::Static(mut item_static) => {
                let field_annotations = annotation::extract_jvm_annotations(&mut item_static.attrs)?;
                let java_name_override = extract_java_method_name(&mut item_static.attrs)?;
                let rust_name = item_static.ident.to_string();
                let jvm_name = java_name_override.unwrap_or_else(|| rust_name.clone());
                let is_private = matches!(item_static.vis, syn::Visibility::Inherited);
                let ty = parse_val_type(&item_static.ty)?;
                let array_elem = types::extract_array_elem_kind(&item_static.ty)?;
                let descriptor = type_descriptor_tokens(&item_static.ty)?;
                static_bindings.insert(
                    rust_name,
                    Binding::StaticField {
                        owner: internal_name.clone(),
                        name: jvm_name.clone(),
                        descriptor: descriptor.clone(),
                        ty,
                        array_elem,
                    },
                );
                field_entries.push((jvm_name, descriptor, field_annotations, is_private, true));
            }
            Item::Struct(item_struct) => {
                let syn::Fields::Named(named) = item_struct.fields else {
                    return Err(syn::Error::new_spanned(
                        item_struct,
                        "#[mocha_class] field struct must use named fields",
                    ));
                };
                for mut field in named.named {
                    let field_annotations = annotation::extract_jvm_annotations(&mut field.attrs)?;
                    let java_name_override = extract_java_method_name(&mut field.attrs)?;
                    let rust_name = field.ident.as_ref().expect("named field").to_string();
                    let jvm_name = java_name_override.unwrap_or_else(|| rust_name.clone());
                    let is_private = matches!(field.vis, syn::Visibility::Inherited);
                    let ty = parse_val_type(&field.ty)?;
                    let array_elem = types::extract_array_elem_kind(&field.ty)?;
                    let descriptor = type_descriptor_tokens(&field.ty)?;
                    static_bindings.insert(
                        format!("__field_{rust_name}"),
                        Binding::InstanceField {
                            owner: internal_name.clone(),
                            name: jvm_name.clone(),
                            descriptor: descriptor.clone(),
                            ty,
                            array_elem,
                        },
                    );
                    field_entries.push((jvm_name, descriptor, field_annotations, is_private, false));
                }
            }
            Item::Fn(mut function) => {
                let method_annotations = annotation::extract_jvm_annotations(&mut function.attrs)?;
                let java_name_override = extract_java_method_name(&mut function.attrs)?;
                let fn_ident = function.sig.ident.clone();
                let rust_name = fn_ident.to_string();
                let fn_name = java_name_override.unwrap_or_else(|| rust_name.clone());
                let has_receiver = matches!(function.sig.inputs.first(), Some(FnArg::Receiver(_)));
                let is_private = matches!(function.vis, syn::Visibility::Inherited);
                let (descriptor, return_type) = derive_class_method_descriptor(&function)?;
                let is_ctor = rust_name == "new";
                if is_ctor && has_receiver {
                    return Err(syn::Error::new_spanned(
                        &function.sig.inputs,
                        "#[mocha_jvm_class] constructor `fn new(...)` cannot take `&self`",
                    ));
                }
                if is_ctor && return_type != JvmValType::Void {
                    return Err(syn::Error::new_spanned(
                        &function.sig.output,
                        "#[mocha_jvm_class] constructor `fn new(...)` must return `()`",
                    ));
                }
                if !is_ctor && !has_receiver {
                    siblings.insert(
                        rust_name.clone(),
                        SiblingMethod {
                            owner: internal_name.clone(),
                            descriptor: descriptor.clone(),
                            return_type,
                        },
                    );
                }
                method_entries.push((
                    fn_ident,
                    rust_name,
                    fn_name,
                    descriptor,
                    return_type,
                    method_annotations,
                    is_ctor,
                    has_receiver,
                    is_private,
                ));
                functions.push((function, is_ctor, has_receiver));
            }
            other => {
                return Err(syn::Error::new_spanned(
                    other,
                    "#[mocha_jvm_class] modules may only contain `use`, `static`, and `fn` items",
                ));
            }
        }
    }

    let mut expanded_fns = Vec::with_capacity(functions.len());
    for (function, is_ctor, has_receiver) in functions {
        let kind = if is_ctor {
            MethodKind::Constructor(&super_tokens)
        } else if has_receiver {
            MethodKind::Instance
        } else {
            MethodKind::ClassStatic
        };
        let (tokens, _) = expand_jvm_fn_with_siblings(
            function,
            &siblings,
            &static_bindings,
            None,
            kind,
            registry,
        )?;
        expanded_fns.push(tokens);
    }

    let rt = crate::parse::runtime_crate();
    let field_registrations = field_entries.iter().map(
        |(name, descriptor, field_annotations, is_private, is_static)| {
            let vis_flag = if *is_private {
                quote!(#rt::mocha_bytecode::FieldAccessFlags::PRIVATE)
            } else {
                quote!(#rt::mocha_bytecode::FieldAccessFlags::PUBLIC)
            };
            let access_flags = if *is_static {
                quote!(#vis_flag | #rt::mocha_bytecode::FieldAccessFlags::STATIC)
            } else {
                vis_flag
            };
            quote! {
                .field(
                    #rt::mocha_bytecode::FieldSpec::new(#name, #descriptor, #access_flags)
                        #(#field_annotations)*
                )
            }
        },
    );
    let method_registrations = method_entries.iter().map(
        |(
            ident,
            _rust_name,
            name,
            descriptor,
            ret_ty,
            method_annotations,
            is_ctor,
            has_receiver,
            is_private,
        )| {
            let vis_flag = if *is_private {
                quote!(#rt::mocha_bytecode::MethodAccessFlags::PRIVATE)
            } else {
                quote!(#rt::mocha_bytecode::MethodAccessFlags::PUBLIC)
            };
            if *is_ctor {
                quote! {
                    .method(
                        #rt::mocha_bytecode::MethodSpec::new("<init>", #descriptor, #vis_flag)
                            #(#method_annotations)*
                            .code(self::#ident()),
                    )
                }
            } else {
                let code_expr = if *ret_ty == JvmValType::Void {
                    quote! {{
                        let mut __method_code = self::#ident();
                        __method_code.return_void();
                        __method_code
                    }}
                } else {
                    quote!(self::#ident())
                };
                let access_flags = if *has_receiver {
                    vis_flag
                } else {
                    quote!(#vis_flag | #rt::mocha_bytecode::MethodAccessFlags::STATIC)
                };
                quote! {
                    .method(
                        #rt::mocha_bytecode::MethodSpec::new(#name, #descriptor, #access_flags)
                            #(#method_annotations)*
                            .code(#code_expr),
                    )
                }
            }
        },
    );

    let method_emitters = method_entries
        .iter()
        .filter(|(_, _, _, _, _, _, is_ctor, has_receiver, _)| !*is_ctor && !*has_receiver)
        .map(|(_, rust_name, name, descriptor, ret_ty, _, _, _, _)| {
            let emit_ident = quote::format_ident!("__mocha_emit_{rust_name}");
            let ret_kind = ret_ty.java_value_kind_tokens();
            quote! {
                #[doc(hidden)]
                #[allow(dead_code, non_snake_case)]
                pub fn #emit_ident(
                    code: &mut #rt::mocha_bytecode::CodeBuilder,
                ) -> #rt::__private::JavaValueKind {
                    #[allow(unused_imports)]
                    use super::*;
                    code.invoke_static(CLASS_NAME, #name, #descriptor);
                    #ret_kind
                }
            }
        });

    let super_call = if has_custom_super {
        quote!(.super_class(#super_tokens))
    } else {
        quote!()
    };
    let interface_calls = interface_tokens.iter().map(|iface| quote!(.interface(#iface)));

    let vis = &module.vis;
    let mod_ident = &module.ident;
    let mod_attrs = &module.attrs;
    let auto_class = crate::parse::emit_auto_submit(
        &rt,
        &format!("jvm_class_{mod_ident}"),
        quote!(#rt::__private::AutoItem::JvmClass(#mod_ident::class_builder)),
    );

    Ok(quote! {
        #rt::__if_pack! {
            #auto_class
        }

        #(#mod_attrs)*
        #vis mod #mod_ident {
            pub const CLASS_NAME: &str = {
                #[allow(unused_imports)]
                use super::*;
                #internal_name
            };

            #rt::__if_pack! {
                #(#[allow(unused_imports)] #use_items)*
            }

            #(#expanded_fns)*

            #rt::__if_pack! {
                #(#method_emitters)*

                pub fn class_builder() -> #rt::mocha_bytecode::ClassBuilder {
                    #[allow(unused_imports)]
                    use super::*;
                    #rt::mocha_bytecode::ClassBuilder::new(self::CLASS_NAME)
                        .source_file(::core::file!())
                        #super_call
                        #(#interface_calls)*
                        #(#class_annotations)*
                        #(#field_registrations)*
                        #(#method_registrations)*
                }

                pub fn build_bytes() -> ::core::result::Result<::std::vec::Vec<u8>, #rt::mocha_bytecode::BuildError> {
                    class_builder().build()
                }
            }
        }
    })
}

fn derive_class_method_descriptor(function: &ItemFn) -> syn::Result<(TokenStream2, JvmValType)> {
    let mut param_descs = Vec::new();
    for (idx, input) in function.sig.inputs.iter().enumerate() {
        if idx == 0 && matches!(input, FnArg::Receiver(_)) {
            continue;
        }
        let FnArg::Typed(pat_type) = input else {
            return Err(syn::Error::new_spanned(
                input,
                "`&self` may only appear as the first parameter",
            ));
        };
        if pat_type
            .attrs
            .iter()
            .any(|attr| attr.path().is_ident("rust"))
        {
            return Err(syn::Error::new_spanned(
                pat_type,
                "#[mocha_jvm_class] methods cannot take `#[rust]` parameters",
            ));
        }
        let _ = parse_val_type(&pat_type.ty)?;
        param_descs.push(type_descriptor_tokens(&pat_type.ty)?);
    }
    let (ret, ret_desc) = match &function.sig.output {
        ReturnType::Default => (JvmValType::Void, quote!(::std::string::String::from("V"))),
        ReturnType::Type(_, ty) => (parse_val_type(ty)?, type_descriptor_tokens(ty)?),
    };
    let descriptor = quote! {{
        let mut __desc = ::std::string::String::from("(");
        #( __desc.push_str(&(#param_descs)); )*
        __desc.push(')');
        __desc.push_str(&(#ret_desc));
        __desc
    }};
    Ok((descriptor, ret))
}

fn expand_jvm_fn_with_siblings(
    mut function: ItemFn,
    siblings: &HashMap<String, SiblingMethod>,
    static_bindings: &HashMap<String, Binding>,
    bridge_class: Option<String>,
    kind: MethodKind<'_>,
    registry: &SyntaxRegistry,
) -> syn::Result<(TokenStream2, Vec<Ident>)> {
    let is_instance = matches!(kind, MethodKind::Instance | MethodKind::Constructor(_));
    let mut super_arg_count = 0usize;
    if matches!(kind, MethodKind::Constructor(_)) {
        let mut kept = Vec::with_capacity(function.attrs.len());
        for attr in function.attrs.drain(..) {
            if attr.path().is_ident("super_args") {
                let lit: syn::LitInt = attr.parse_args()?;
                super_arg_count = lit.base10_parse::<usize>()?;
            } else {
                kept.push(attr);
            }
        }
        function.attrs = kept;
    }
    let vis = &function.vis;
    let ident = &function.sig.ident;

    let mut bindings = static_bindings.clone();
    let mut rust_params = Vec::new();
    let mut jvm_arg_types: Vec<(u16, JvmValType, TokenStream2)> = Vec::new();
    let mut jvm_arg_index = 0usize;
    let mut next_local = u16::from(is_instance);

    for (idx, input) in function.sig.inputs.iter().enumerate() {
        if idx == 0 && matches!(input, FnArg::Receiver(_)) {
            if !is_instance {
                return Err(syn::Error::new_spanned(
                    input,
                    "#[mocha_jvm] standalone functions cannot take `&self`; use `this` in the body instead",
                ));
            }
            continue;
        }
        let FnArg::Typed(pat_type) = input else {
            return Err(syn::Error::new_spanned(
                input,
                "`&self` may only appear as the first parameter",
            ));
        };
        let Pat::Ident(pat_ident) = pat_type.pat.as_ref() else {
            return Err(syn::Error::new_spanned(
                &pat_type.pat,
                "#[mocha_jvm] parameter must be a simple identifier",
            ));
        };
        let is_rust_const = pat_type
            .attrs
            .iter()
            .any(|attr| attr.path().is_ident("rust"));
        let param_ident = pat_ident.ident.clone();
        let param_name = param_ident.to_string();
        let ty = parse_val_type(&pat_type.ty)?;

        if is_rust_const {
            let param_ty = &pat_type.ty;
            rust_params.push(quote! { #param_ident: #param_ty });
            bindings.insert(
                param_name,
                Binding::RustConst {
                    ident: param_ident,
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

    let expected_return = match &function.sig.output {
        ReturnType::Default => JvmValType::Void,
        ReturnType::Type(_, ty) => parse_val_type(ty)?,
    };

    let mut lifted = LiftedNatives::new(ident.to_string(), bridge_class);
    let ops = translate_stmts_with_registry(
        &function.block.stmts,
        bindings,
        siblings,
        &mut lifted,
        next_local,
        expected_return,
        registry,
    )?;
    let lifted_items = lifted.items;
    let registrars = lifted.registrars;

    let (ctor_prelude, ctor_epilogue) = match kind {
        MethodKind::Constructor(super_tokens) => {
            if super_arg_count > jvm_arg_types.len() {
                return Err(syn::Error::new_spanned(
                    &function.sig,
                    format!(
                        "#[super_args({super_arg_count})] exceeds constructor JVM parameter count ({})",
                        jvm_arg_types.len()
                    ),
                ));
            }
            let mut desc_pushes = Vec::with_capacity(super_arg_count);
            let mut load_ops = Vec::with_capacity(super_arg_count);
            for (slot, ty, desc_tok) in &jvm_arg_types[..super_arg_count] {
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
                    #[allow(unused_imports)]
                    use super::*;
                    let mut __super_desc = ::std::string::String::from("(");
                    #(#desc_pushes)*
                    __super_desc.push_str(")V");
                    __code.load_this();
                    #(#load_ops)*
                    __code.invoke_special(#super_tokens, "<init>", &__super_desc);
                },
                quote! { __code.return_void(); },
            )
        }
        MethodKind::ClassStatic | MethodKind::Instance => (
            quote! {
                #[allow(unused_imports)]
                use super::*;
            },
            quote!(),
        ),
        MethodKind::Standalone => (quote!(), quote!()),
    };

    let rt = crate::parse::runtime_crate();
    Ok((
        quote! {
            #(#lifted_items)*

            #rt::__if_pack! {
                #[allow(unused_variables)]
                #vis fn #ident(#(#rust_params),*) -> #rt::mocha_bytecode::CodeBuilder {
                    let mut __code = #rt::mocha_bytecode::CodeBuilder::new();
                    #ctor_prelude
                    #(#ops)*
                    #ctor_epilogue
                    __code
                }
            }
        },
        registrars,
    ))
}
