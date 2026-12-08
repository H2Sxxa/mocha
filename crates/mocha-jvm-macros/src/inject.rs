use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{format_ident, quote};
use syn::{
    Expr, ExprLit, FnArg, ItemFn, Lit, LitBool, LitStr, Meta, Path, Token,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
};

use crate::{
    native::{NativeArgs, default_bridge_class, expand_native},
    parse::{expression_string, is_native_context, result_value_type, return_type},
};

pub(crate) struct InjectArgs {
    class: LitStr,
    method: LitStr,
    descriptor: LitStr,
    at: LitStr,
    invoke_owner: Option<LitStr>,
    invoke_name: Option<LitStr>,
    invoke_descriptor: Option<LitStr>,
    replace: bool,
    bridge: Option<LitStr>,
}

impl Parse for InjectArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut class = None;
        let mut method = None;
        let mut descriptor = None;
        let mut at = None;
        let mut invoke_owner = None;
        let mut invoke_name = None;
        let mut invoke_descriptor = None;
        let mut replace = false;
        let mut bridge = None;

        for meta in Punctuated::<Meta, Token![,]>::parse_terminated(input)? {
            let Meta::NameValue(value) = meta else {
                return Err(syn::Error::new_spanned(meta, "expected `key = value`"));
            };
            let Some(ident) = value.path.get_ident().map(ToString::to_string) else {
                return Err(syn::Error::new_spanned(value.path, "unknown inject option"));
            };
            match ident.as_str() {
                "class" => class = Some(expression_string(&value.value)?),
                "method" => method = Some(expression_string(&value.value)?),
                "descriptor" => descriptor = Some(expression_string(&value.value)?),
                "at" => at = Some(expression_string(&value.value)?),
                "invoke_owner" => invoke_owner = Some(expression_string(&value.value)?),
                "invoke_name" => invoke_name = Some(expression_string(&value.value)?),
                "invoke_descriptor" => invoke_descriptor = Some(expression_string(&value.value)?),
                "bridge" => bridge = Some(expression_string(&value.value)?),
                "replace" => replace = parse_bool(&value.value)?,
                "jvm" => {
                    return Err(syn::Error::new_spanned(
                        value.path,
                        "`jvm = true` was replaced by `#[mocha_jvm_inject(...)]`",
                    ));
                }
                _ => {
                    return Err(syn::Error::new_spanned(
                        value.path,
                        format!("unknown inject option `{ident}`"),
                    ));
                }
            }
        }

        let class = class.ok_or_else(|| {
            syn::Error::new(
                Span::call_site(),
                "inject attribute requires `class = \"internal/TargetClass\"`",
            )
        })?;
        let method = method.ok_or_else(|| {
            syn::Error::new(
                Span::call_site(),
                "inject attribute requires `method = \"targetMethod\"`",
            )
        })?;
        let descriptor = descriptor.unwrap_or_else(|| LitStr::new("", Span::call_site()));
        let at = at.unwrap_or_else(|| LitStr::new("head", Span::call_site()));

        Ok(Self {
            class,
            method,
            descriptor,
            at,
            invoke_owner,
            invoke_name,
            invoke_descriptor,
            replace,
            bridge,
        })
    }
}

pub(crate) struct RegisterInjectsInput {
    context: Expr,
    engine_id: LitStr,
    handlers: Vec<Path>,
}

impl Parse for RegisterInjectsInput {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let context: Expr = input.parse()?;
        input.parse::<Token![,]>()?;
        let engine_id: LitStr = input.parse()?;
        input.parse::<Token![,]>()?;
        let handlers = Punctuated::<Path, Token![,]>::parse_terminated(input)?
            .into_iter()
            .collect::<Vec<_>>();
        if handlers.is_empty() {
            return Err(syn::Error::new(
                Span::call_site(),
                "register_injects! requires at least one handler",
            ));
        }
        Ok(Self {
            context,
            engine_id,
            handlers,
        })
    }
}

pub(crate) struct CollectInjectsInput {
    handlers: Vec<syn::Path>,
}

impl Parse for CollectInjectsInput {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let handlers = Punctuated::<syn::Path, Token![,]>::parse_terminated(input)?
            .into_iter()
            .collect::<Vec<_>>();
        if handlers.is_empty() {
            return Err(syn::Error::new(
                Span::call_site(),
                "inject_hooks! requires at least one handler",
            ));
        }
        Ok(Self { handlers })
    }
}

pub(crate) fn expand_jvm_inject(args: InjectArgs, function: ItemFn) -> syn::Result<TokenStream2> {
    let rt = crate::parse::runtime_crate();
    let ident = function.sig.ident.clone();
    let ident_text = ident.to_string();
    let visibility = function.vis.clone();
    let spec_ident = format_ident!("__mocha_inject_spec_{ident_text}");

    let point_tokens = build_point_tokens(&args, &rt)?;
    let target_class = &args.class;
    let target_method = &args.method;
    let target_descriptor = &args.descriptor;
    let replace = args.replace;
    let bridge_class = args.bridge.map(|lit| lit.value());
    let (jvm_fn, native_registrars) =
        crate::jvm::expand_jvm_fn_with_natives(function, bridge_class)?;

    let auto_inject = crate::parse::emit_auto_submit(
        &rt,
        &format!("jvm_inject_{ident_text}"),
        quote!(#rt::__private::AutoItem::Inject(#spec_ident)),
    );

    Ok(quote! {
        #jvm_fn

        #rt::__if_pack! {
            #auto_inject

            #[doc(hidden)]
            #visibility fn #spec_ident() -> #rt::InjectHook {
                #rt::InjectHook {
                    target_class: ::std::string::String::from(#target_class),
                    target_method: ::std::string::String::from(#target_method),
                    target_descriptor: ::std::string::String::from(#target_descriptor),
                    point: #point_tokens,
                    replace: #replace,
                    action: #rt::InjectAction::Bytecode {
                        hook_name: #ident_text,
                        build_code: #ident,
                        native_registrars: ::std::vec![#(#native_registrars),*],
                    },
                }
            }
        }
    })
}

pub(crate) fn expand_inject(args: InjectArgs, function: ItemFn) -> syn::Result<TokenStream2> {
    let rt = crate::parse::runtime_crate();
    let ident = function.sig.ident.clone();
    let ident_text = ident.to_string();
    let visibility = function.vis.clone();
    let register_ident = format_ident!("__mocha_native_register_{ident_text}");
    let spec_ident = format_ident!("__mocha_inject_spec_{ident_text}");

    let point_tokens = build_point_tokens(&args, &rt)?;
    let target_class = &args.class;
    let target_method = &args.method;
    let target_descriptor = &args.descriptor;
    let replace = args.replace;

    if args.at.value() == "overwrite" {
        return Err(syn::Error::new_spanned(
            &args.at,
            "`at = \"overwrite\"` requires `#[mocha_jvm_inject(...)]` (zero-JNI bytecode overwrite)",
        ));
    }

    let mut java_parameters = Vec::new();
    let mut pass_this = false;
    for input in &function.sig.inputs {
        let FnArg::Typed(parameter) = input else {
            return Err(syn::Error::new_spanned(
                input,
                "mocha_inject handlers cannot take `self`; use `this: JvmObject` instead",
            ));
        };
        if is_native_context(&parameter.ty) {
            continue;
        }
        if java_parameters.is_empty()
            && matches!(parameter.pat.as_ref(), syn::Pat::Ident(pat) if pat.ident == "this")
        {
            pass_this = true;
        }
        java_parameters.push((*parameter.ty).clone());
    }
    let arg_count = java_parameters.len() - usize::from(pass_this);
    let return_ty = return_type(&function.sig.output);
    let value_ty = result_value_type(&return_ty).unwrap_or(&return_ty).clone();

    let bridge_method = LitStr::new(&ident_text, ident.span());
    let bridge_class = args
        .bridge
        .unwrap_or_else(|| LitStr::new(&default_bridge_class("InjectBridge"), Span::call_site()));

    let native_tokens = expand_native(
        NativeArgs {
            class: syn::parse_quote!(#bridge_class),
            name: Some(bridge_method.clone()),
            descriptor: None,
            ffm: None,
        },
        function,
    )?;

    let auto_inject = crate::parse::emit_auto_submit(
        &rt,
        &format!("inject_{ident_text}"),
        quote!(#rt::__private::AutoItem::Inject(#spec_ident)),
    );

    Ok(quote! {
        #native_tokens

        #rt::__if_pack! {
            #auto_inject

            #[doc(hidden)]
            #visibility fn #spec_ident() -> #rt::InjectHook {
                let mut __bridge_desc = ::std::string::String::from("(");
                #(
                    __bridge_desc.push_str(
                        <#java_parameters as #rt::JvmType>::DESCRIPTOR,
                    );
                )*
                __bridge_desc.push(')');
                __bridge_desc.push_str(<#value_ty as #rt::JvmType>::DESCRIPTOR);

                #rt::InjectHook {
                    target_class: ::std::string::String::from(#target_class),
                    target_method: ::std::string::String::from(#target_method),
                    target_descriptor: ::std::string::String::from(#target_descriptor),
                    point: #point_tokens,
                    replace: #replace,
                    action: #rt::InjectAction::NativeBridge {
                        bridge_class: ::std::string::String::from(#bridge_class),
                        bridge_method: ::std::string::String::from(#bridge_method),
                        bridge_descriptor: __bridge_desc,
                        pass_this: #pass_this,
                        arg_count: #arg_count,
                        register_native: #register_ident,
                    },
                }
            }
        }
    })
}

pub(crate) fn expand_collect_injects(input: CollectInjectsInput) -> syn::Result<TokenStream2> {
    let mut specs = Vec::with_capacity(input.handlers.len());
    for mut handler in input.handlers {
        let Some(last) = handler.segments.last_mut() else {
            return Err(syn::Error::new_spanned(handler, "empty handler path"));
        };
        last.ident = format_ident!("__mocha_inject_spec_{}", last.ident);
        specs.push(handler);
    }
    Ok(quote!(::std::vec![ #( #specs() ),* ]))
}

pub(crate) fn expand_register_injects(input: RegisterInjectsInput) -> syn::Result<TokenStream2> {
    let context = input.context;
    let engine_id = input.engine_id;
    let mut specs = Vec::with_capacity(input.handlers.len());
    for mut handler in input.handlers {
        let Some(last) = handler.segments.last_mut() else {
            return Err(syn::Error::new_spanned(handler, "empty handler path"));
        };
        last.ident = format_ident!("__mocha_inject_spec_{}", last.ident);
        specs.push(handler);
    }

    Ok(quote! {{
        let __mocha_plugin_context = #context;
        let __mocha_hooks = ::std::vec![
            #( #specs() ),*
        ];
        __mocha_plugin_context.register_injects(
            #engine_id,
            env!("CARGO_PKG_VERSION"),
            __mocha_hooks,
        )
    }})
}

fn build_point_tokens(args: &InjectArgs, rt: &TokenStream2) -> syn::Result<TokenStream2> {
    match args.at.value().as_str() {
        "head" => Ok(quote!(#rt::InjectPoint::Head)),
        "return" => Ok(quote!(#rt::InjectPoint::Return)),
        "overwrite" => Ok(quote!(#rt::InjectPoint::Overwrite)),
        "invoke" | "after-invoke" => {
            let Some(name) = &args.invoke_name else {
                return Err(syn::Error::new_spanned(
                    &args.at,
                    "`at = \"invoke\"` / `\"after-invoke\"` requires `invoke_name = \"...\"`",
                ));
            };
            let owner = match &args.invoke_owner {
                Some(owner) => {
                    quote!(::core::option::Option::Some(::std::string::String::from(#owner)))
                }
                None => quote!(::core::option::Option::None),
            };
            let desc = match &args.invoke_descriptor {
                Some(desc) => {
                    quote!(::core::option::Option::Some(::std::string::String::from(#desc)))
                }
                None => quote!(::core::option::Option::None),
            };
            if args.at.value() == "after-invoke" {
                Ok(quote!(#rt::InjectPoint::AfterInvoke {
                    owner: #owner,
                    name: ::std::string::String::from(#name),
                    descriptor: #desc,
                }))
            } else {
                Ok(quote!(#rt::InjectPoint::Invoke {
                    owner: #owner,
                    name: ::std::string::String::from(#name),
                    descriptor: #desc,
                }))
            }
        }
        other => Err(syn::Error::new_spanned(
            &args.at,
            format!(
                "unsupported `at = \"{other}\"`; expected head, return, invoke, or after-invoke"
            ),
        )),
    }
}

fn parse_bool(expr: &Expr) -> syn::Result<bool> {
    let Expr::Lit(ExprLit {
        lit: Lit::Bool(LitBool { value, .. }),
        ..
    }) = expr
    else {
        return Err(syn::Error::new_spanned(expr, "expected boolean literal"));
    };
    Ok(*value)
}
