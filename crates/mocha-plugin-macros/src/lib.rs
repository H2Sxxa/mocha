mod inject;
mod java;
mod jvm;
mod shared;

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{format_ident, quote};
use syn::{
    Expr, ExprArray, ExprLit, FnArg, GenericArgument, ItemFn, Lit, LitByteStr, LitStr, Meta,
    PathArguments, PathSegment, ReturnType, Token, Type, parse::Parse, parse::ParseStream,
    parse_macro_input, punctuated::Punctuated,
};

#[proc_macro_attribute]
pub fn mocha_native(attribute: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attribute as NativeArgs);
    let function = parse_macro_input!(item as ItemFn);
    match expand_native(args, function) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

#[proc_macro]
pub fn register_natives(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as RegisterNativesInput);
    match expand_register_natives(input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

#[proc_macro_attribute]
pub fn mocha_plugin(attribute: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attribute as PluginArgs);
    let function = parse_macro_input!(item as ItemFn);
    match expand_plugin(args, function) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Compiles a Rust function at build time into a zero-JNI
/// `mocha_bytecode::CodeBuilder` builder function.
///
/// Normal parameters map to JVM method arguments (`load_arg`); parameters marked
/// with `#[rust]` remain Rust builder arguments embedded as JVM constants.
#[proc_macro_attribute]
pub fn mocha_jvm(_attribute: TokenStream, item: TokenStream) -> TokenStream {
    let function = parse_macro_input!(item as ItemFn);
    match jvm::expand_jvm_fn(function) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Compiles an inline Rust module into a pure-JVM helper class (`ClassBuilder`),
/// allowing sibling functions in the module to call each other directly via
/// `invokestatic` with zero JNI overhead.
#[proc_macro_attribute]
pub fn mocha_jvm_class(attribute: TokenStream, item: TokenStream) -> TokenStream {
    let class_name = parse_macro_input!(attribute as LitStr);
    let module = parse_macro_input!(item as syn::ItemMod);
    match jvm::expand_jvm_class(class_name, module) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Declares reusable, cross-module Java method bindings on a `trait` for use
/// inside `#[mocha_jvm]`, `#[mocha_jvm_class]`, and `#[mocha_inject(..., jvm = true)]`.
#[proc_macro_attribute]
pub fn mocha_java(attribute: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attribute as java::JavaClassArgs);
    let item = parse_macro_input!(item as syn::ItemTrait);
    match java::expand_java_binding(args, item) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Declares a Rust native hook and its target bytecode injection site in one
/// attribute. Register hooks via [`register_injects!`].
#[proc_macro_attribute]
pub fn mocha_inject(attribute: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attribute as inject::InjectArgs);
    let function = parse_macro_input!(item as ItemFn);
    match inject::expand_inject(args, function) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Declares a zero-JNI shared state struct backed by aligned off-heap memory
/// (`SharedState`) and generates a companion JVM class with typed static
/// getters and setters.
#[proc_macro_attribute]
pub fn mocha_shared(attribute: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attribute as shared::SharedArgs);
    let item = parse_macro_input!(item as syn::ItemStruct);
    match shared::expand_shared(args, item) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Registers one or more [`mocha_inject`] handlers (both native bindings and an
/// automatic bytecode weaving engine).
#[proc_macro]
pub fn register_injects(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as inject::RegisterInjectsInput);
    match inject::expand_register_injects(input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

struct NativeArgs {
    class: LitStr,
    name: Option<LitStr>,
    descriptor: Option<LitStr>,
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
        let Some(class) = class else {
            return Err(syn::Error::new(
                Span::call_site(),
                "mocha_native requires `class = \"internal/ClassName\"`",
            ));
        };
        Ok(Self {
            class,
            name,
            descriptor,
        })
    }
}

struct PluginArgs {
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

struct RegisterNativesInput {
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

fn expand_native(args: NativeArgs, function: ItemFn) -> syn::Result<TokenStream2> {
    validate_function(&function)?;

    let ident = &function.sig.ident;
    let ident_text = ident.to_string();
    let ident_text = ident_text.trim_start_matches("r#");
    let thunk_ident = format_ident!("__mocha_native_thunk_{ident_text}");
    let register_ident = format_ident!("__mocha_native_register_{ident_text}");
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
        if is_native_context(&parameter.ty) {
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

fn expand_register_natives(input: RegisterNativesInput) -> syn::Result<TokenStream2> {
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

fn expand_plugin(args: PluginArgs, function: ItemFn) -> syn::Result<TokenStream2> {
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
            if !is_plugin_context(&parameter.ty) {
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

fn validate_function(function: &ItemFn) -> syn::Result<()> {
    if function.sig.asyncness.is_some() {
        return Err(syn::Error::new_spanned(
            &function.sig,
            "Mocha plugin functions cannot be async",
        ));
    }
    if function.sig.unsafety.is_some() {
        return Err(syn::Error::new_spanned(
            &function.sig,
            "Mocha plugin functions must be safe Rust functions",
        ));
    }
    if function.sig.abi.is_some() {
        return Err(syn::Error::new_spanned(
            &function.sig,
            "Mocha plugin functions must use the Rust ABI",
        ));
    }
    if !function.sig.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &function.sig.generics,
            "Mocha plugin functions cannot be generic",
        ));
    }
    if function.sig.variadic.is_some() {
        return Err(syn::Error::new_spanned(
            &function.sig,
            "Mocha plugin functions cannot be variadic",
        ));
    }
    Ok(())
}

fn expression_string(expression: &Expr) -> syn::Result<LitStr> {
    match expression {
        Expr::Lit(ExprLit {
            lit: Lit::Str(value),
            ..
        }) => Ok(value.clone()),
        _ => Err(syn::Error::new_spanned(
            expression,
            "expected a string literal",
        )),
    }
}

fn expression_strings(expression: &Expr) -> syn::Result<Vec<String>> {
    let Expr::Array(ExprArray { elems, .. }) = expression else {
        return Err(syn::Error::new_spanned(
            expression,
            "expected an array of string literals",
        ));
    };
    elems
        .iter()
        .map(expression_string)
        .map(|value| value.map(|value| value.value()))
        .collect()
}

fn return_type(output: &ReturnType) -> Type {
    match output {
        ReturnType::Default => syn::parse_quote!(()),
        ReturnType::Type(_, ty) => (**ty).clone(),
    }
}

fn result_value_type(ty: &Type) -> Option<&Type> {
    let Type::Path(path) = ty else {
        return None;
    };
    let segment = path.path.segments.last()?;
    if segment.ident != "Result" {
        return None;
    }
    let PathArguments::AngleBracketed(arguments) = &segment.arguments else {
        return None;
    };
    match arguments.args.first()? {
        GenericArgument::Type(value) => Some(value),
        _ => None,
    }
}

fn is_native_context(ty: &Type) -> bool {
    reference_path(ty, "NativeContext")
}

fn is_plugin_context(ty: &Type) -> bool {
    reference_path(ty, "PluginContext")
}

fn reference_path(ty: &Type, name: &str) -> bool {
    let Type::Reference(reference) = ty else {
        return false;
    };
    let Type::Path(path) = reference.elem.as_ref() else {
        return false;
    };
    path.path
        .segments
        .last()
        .is_some_and(|segment| segment.ident == name)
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
