use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{format_ident, quote};
use syn::{
    Expr, FnArg, ItemFn, LitStr, Meta, PathArguments, PathSegment, Token,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
};

use crate::parse::{
    expression_string, reference_path, result_value_type, return_type, validate_function,
};

pub(crate) fn default_bridge_class(suffix: &str) -> String {
    let pkg = std::env::var("CARGO_PKG_NAME")
        .unwrap_or_else(|_| "Plugin".to_string())
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect::<String>();
    format!("mocha/generated/{pkg}_{suffix}")
}

pub(crate) struct NativeArgs {
    pub(crate) class: LitStr,
    pub(crate) name: Option<LitStr>,
    pub(crate) descriptor: Option<LitStr>,
}

impl Parse for NativeArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut class = None;
        let mut name = None;
        let mut descriptor = None;
        for meta in Punctuated::<Meta, Token![,]>::parse_terminated(input)? {
            let Meta::NameValue(value) = meta else {
                return Err(syn::Error::new_spanned(meta, "expected `key = \"value\"`"));
            };
            let Some(ident) = value.path.get_ident().map(ToString::to_string) else {
                return Err(syn::Error::new_spanned(value.path, "unknown native option"));
            };
            let string = expression_string(&value.value)?;
            match ident.as_str() {
                "class" => class = Some(string),
                "name" => name = Some(string),
                "descriptor" => descriptor = Some(string),
                _ => {
                    return Err(syn::Error::new_spanned(
                        value.path,
                        format!("unknown native option `{ident}`"),
                    ));
                }
            }
        }
        let class = class.unwrap_or_else(|| {
            LitStr::new(&default_bridge_class("NativeBridge"), Span::call_site())
        });
        Ok(Self {
            class,
            name,
            descriptor,
        })
    }
}

pub(crate) struct RegisterNativesInput {
    context: Expr,
    handlers: Punctuated<syn::Path, Token![,]>,
}

impl Parse for RegisterNativesInput {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let context = input.parse()?;
        if input.is_empty() {
            return Err(syn::Error::new(
                Span::call_site(),
                "register_natives! expects a context and at least one handler",
            ));
        }
        input.parse::<Token![,]>()?;
        let handlers = Punctuated::parse_terminated(input)?;
        Ok(Self { context, handlers })
    }
}

pub(crate) fn expand_native(args: NativeArgs, function: ItemFn) -> syn::Result<TokenStream2> {
    validate_function(&function)?;

    let ident = &function.sig.ident;
    let ident_text = ident.to_string();
    let ident_text = ident_text.trim_start_matches("r#");
    let thunk_ident = format_ident!("__mocha_native_thunk_{ident_text}");
    let register_ident = format_ident!("__mocha_native_register_{ident_text}");
    let emit_ident = format_ident!("__mocha_emit_{ident_text}");
    let visibility = &function.vis;
    let class = &args.class;
    let name = args
        .name
        .unwrap_or_else(|| LitStr::new(ident_text, ident.span()));

    let mut java_parameters = Vec::new();
    let mut raw_parameters = Vec::new();
    let mut conversions = Vec::new();
    let mut call_arguments = Vec::new();
    let mut context_index = None;

    for (index, input) in function.sig.inputs.iter().enumerate() {
        let FnArg::Typed(parameter) = input else {
            return Err(syn::Error::new_spanned(
                input,
                "mocha_native handlers cannot take `self`",
            ));
        };
        if reference_path(&parameter.ty, "NativeContext") {
            if context_index.replace(index).is_some() {
                return Err(syn::Error::new_spanned(
                    &parameter.ty,
                    "a native handler may take at most one `NativeContext` parameter",
                ));
            }
            call_arguments.push(quote!(&mut __mocha_ctx));
            continue;
        }
        let ty = &parameter.ty;
        let raw_ident = format_ident!("__mocha_arg_{index}");
        java_parameters.push((*ty).clone());
        raw_parameters.push(quote!(#raw_ident: <#ty as ::mocha_plugin_sdk::JvmType>::Raw));
        conversions.push(quote! {
            let #raw_ident = unsafe {
                <#ty as ::mocha_plugin_sdk::JvmType>::from_jvm(&mut __mocha_ctx, #raw_ident)
            }?;
        });
        call_arguments.push(quote!(#raw_ident));
    }

    let return_type = return_type(&function.sig.output);
    let value_type = result_value_type(&return_type).unwrap_or(&return_type);
    let is_result = result_value_type(&return_type).is_some();
    let call = quote!(#ident(#(#call_arguments),*));
    let value = if is_result {
        quote! {
            (#call).map_err(|__mocha_error| {
                ::core::convert::Into::<::mocha_plugin_sdk::NativeError>::into(__mocha_error)
            })?
        }
    } else {
        quote!(#call)
    };
    let descriptor = match args.descriptor {
        Some(descriptor) => quote!(::std::string::String::from(#descriptor)),
        None => quote!({
            let mut descriptor = ::std::string::String::from("(");
            #(
                descriptor.push_str(
                    <#java_parameters as ::mocha_plugin_sdk::JvmType>::DESCRIPTOR,
                );
            )*
            descriptor.push(')');
            descriptor.push_str(
                <#value_type as ::mocha_plugin_sdk::JvmType>::DESCRIPTOR,
            );
            descriptor
        }),
    };

    let expanded = quote! {
        #function

        #[allow(improper_ctypes_definitions, clippy::too_many_arguments)]
        unsafe extern "system" fn #thunk_ident(
            __mocha_raw_env: *mut ::mocha_plugin_sdk::__private::RawJniEnv,
            _class: ::mocha_plugin_sdk::__private::jobject,
            #(#raw_parameters),*
        ) -> <#value_type as ::mocha_plugin_sdk::JvmType>::Raw {
            let __mocha_outcome = ::std::panic::catch_unwind(
                ::std::panic::AssertUnwindSafe(
                    || -> ::core::result::Result<
                        <#value_type as ::mocha_plugin_sdk::JvmType>::Raw,
                        ::mocha_plugin_sdk::NativeError,
                    > {
                        let mut __mocha_ctx = unsafe {
                            ::mocha_plugin_sdk::NativeContext::from_raw(__mocha_raw_env)
                        }
                        .ok_or_else(|| {
                            ::mocha_plugin_sdk::NativeError::runtime(
                                "JVM supplied a null JNIEnv",
                            )
                        })?;
                        #(#conversions)*
                        let __mocha_value = #value;
                        <#value_type as ::mocha_plugin_sdk::JvmType>::into_jvm(
                            __mocha_value,
                            &mut __mocha_ctx,
                        )
                    },
                ),
            );
            match __mocha_outcome {
                ::core::result::Result::Ok(::core::result::Result::Ok(value)) => value,
                ::core::result::Result::Ok(::core::result::Result::Err(error)) => {
                    unsafe {
                        ::mocha_plugin_sdk::__private::throw(__mocha_raw_env, &error);
                    }
                    ::core::default::Default::default()
                }
                ::core::result::Result::Err(payload) => {
                    unsafe {
                        ::mocha_plugin_sdk::__private::throw(
                            __mocha_raw_env,
                            &::mocha_plugin_sdk::__private::panic_error(payload),
                        );
                    }
                    ::core::default::Default::default()
                }
            }
        }

        #[doc(hidden)]
        #[allow(dead_code, non_snake_case)]
        #visibility fn #emit_ident(
            code: &mut ::mocha_bytecode::CodeBuilder,
        ) -> ::mocha_plugin_sdk::__private::JavaValueKind {
            let __mocha_descriptor: ::std::string::String = #descriptor;
            code.invoke_static(#class, #name, &__mocha_descriptor);
            <#value_type as ::mocha_plugin_sdk::JvmType>::JAVA_VALUE_KIND
        }

        #[doc(hidden)]
        #visibility fn #register_ident(
            __mocha_ctx: &::mocha_plugin_sdk::PluginContext<'_>,
        ) -> ::core::result::Result<(), ::mocha_plugin_sdk::NativeError> {
            let __mocha_descriptor: ::std::string::String = #descriptor;
            unsafe {
                __mocha_ctx.register_native_raw(
                    #class,
                    #name,
                    &__mocha_descriptor,
                    #thunk_ident as *mut ::core::ffi::c_void,
                )
            }
        }
    };
    Ok(expanded)
}

pub(crate) fn expand_register_natives(input: RegisterNativesInput) -> syn::Result<TokenStream2> {
    let context = input.context;
    let mut registrations = Vec::with_capacity(input.handlers.len());
    for handler in input.handlers {
        registrations.push(register_function_path(handler)?);
    }
    Ok(quote! {{
        let __mocha_plugin_context = #context;
        (|| -> ::core::result::Result<(), ::mocha_plugin_sdk::NativeError> {
            #(
                #registrations(__mocha_plugin_context)?;
            )*
            ::core::result::Result::Ok(())
        })()
    }})
}

fn register_function_path(mut path: syn::Path) -> syn::Result<syn::Path> {
    let Some(PathSegment { ident, arguments }) = path.segments.last_mut() else {
        return Err(syn::Error::new_spanned(
            path,
            "expected a native handler path",
        ));
    };
    if !matches!(arguments, PathArguments::None) {
        return Err(syn::Error::new_spanned(
            path,
            "native handler paths cannot have generic arguments",
        ));
    }
    let name = ident.to_string();
    let name = name.trim_start_matches("r#");
    *ident = format_ident!("__mocha_native_register_{name}");
    Ok(path)
}
