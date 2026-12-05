use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::quote;
use syn::{
    FnArg, ItemFn, LitByteStr, LitStr, Meta, Token,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
};

use crate::parse::{
    expression_string, expression_strings, reference_path, result_value_type, return_type,
    validate_function,
};

pub(crate) struct PluginArgs {
    id: LitStr,
    engines: Vec<String>,
    modules: Vec<String>,
    requires: Vec<String>,
}

impl Parse for PluginArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut id = None;
        let mut engines = Vec::new();
        let mut modules = Vec::new();
        let mut requires = Vec::new();
        for meta in Punctuated::<Meta, Token![,]>::parse_terminated(input)? {
            let Meta::NameValue(value) = meta else {
                return Err(syn::Error::new_spanned(meta, "expected `key = value`"));
            };
            let Some(ident) = value.path.get_ident().map(ToString::to_string) else {
                return Err(syn::Error::new_spanned(value.path, "unknown plugin option"));
            };
            match ident.as_str() {
                "id" => id = Some(expression_string(&value.value)?),
                "engines" => engines = expression_strings(&value.value)?,
                "modules" => modules = expression_strings(&value.value)?,
                "requires" => requires = expression_strings(&value.value)?,
                _ => {
                    return Err(syn::Error::new_spanned(
                        value.path,
                        format!("unknown plugin option `{ident}`"),
                    ));
                }
            }
        }
        let Some(id) = id else {
            return Err(syn::Error::new(
                Span::call_site(),
                "mocha_plugin requires `id = \"plugin.id\"`",
            ));
        };
        Ok(Self {
            id,
            engines,
            modules,
            requires,
        })
    }
}

pub(crate) fn expand_plugin(args: PluginArgs, function: ItemFn) -> syn::Result<TokenStream2> {
    validate_function(&function)?;
    let ident = &function.sig.ident;
    let return_type = return_type(&function.sig.output);
    let is_result = result_value_type(&return_type).is_some();
    let call = match function.sig.inputs.len() {
        0 => quote!(#ident()),
        1 => {
            let FnArg::Typed(parameter) = &function.sig.inputs[0] else {
                return Err(syn::Error::new_spanned(
                    &function.sig.inputs[0],
                    "plugin init cannot take `self`",
                ));
            };
            if !reference_path(&parameter.ty, "PluginContext") {
                return Err(syn::Error::new_spanned(
                    &parameter.ty,
                    "plugin init must take `&PluginContext` or no arguments",
                ));
            }
            quote!(#ident(&__mocha_plugin_context))
        }
        _ => {
            return Err(syn::Error::new_spanned(
                &function.sig.inputs,
                "plugin init must take `&PluginContext` or no arguments",
            ));
        }
    };
    let result = if is_result {
        quote! {
            (#call).map_err(|__mocha_error| {
                ::core::convert::Into::<::mocha_plugin_sdk::NativeError>::into(__mocha_error)
            })
        }
    } else {
        quote! {{
            let _ = #call;
            ::core::result::Result::<(), ::mocha_plugin_sdk::NativeError>::Ok(())
        }}
    };
    let descriptor = serde_json::json!({
        "id": args.id.value(),
        "abi": 1,
        "provides": {
            "engines": args.engines,
            "modules": args.modules,
        },
        "requires": args.requires,
    });
    let descriptor = serde_json::to_vec(&descriptor).map_err(|error| {
        syn::Error::new(
            Span::call_site(),
            format!("failed to encode plugin descriptor: {error}"),
        )
    })?;
    let descriptor = LitByteStr::new(&descriptor, Span::call_site());

    Ok(quote! {
        #function

        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn mocha_plugin_descriptor_v1()
            -> ::mocha_plugin_sdk::__private::MochaSlice
        {
            const __MOCHA_PLUGIN_DESCRIPTOR: &[u8] = #descriptor;
            ::mocha_plugin_sdk::__private::MochaSlice::from_static(
                __MOCHA_PLUGIN_DESCRIPTOR,
            )
        }

        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn mocha_plugin_init_v1(
            host: *const ::mocha_plugin_sdk::__private::MochaHostApi,
        ) -> i32 {
            let Some(__mocha_plugin_context) = (unsafe {
                ::mocha_plugin_sdk::PluginContext::from_raw(host)
            }) else {
                return ::mocha_plugin_sdk::__private::STATUS_ERROR;
            };
            let __mocha_result: ::core::result::Result<
                (),
                ::mocha_plugin_sdk::NativeError,
            > = #result;
            match __mocha_result {
                ::core::result::Result::Ok(()) => {
                    ::mocha_plugin_sdk::__private::STATUS_OK
                }
                ::core::result::Result::Err(error) => {
                    __mocha_plugin_context.log_error(&error);
                    ::mocha_plugin_sdk::__private::STATUS_ERROR
                }
            }
        }

        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn mocha_plugin_shutdown_v1() {}
    })
}
