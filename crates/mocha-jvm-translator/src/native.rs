use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{ToTokens, format_ident, quote};
use syn::{
    Expr, FnArg, ItemFn, LitStr, Meta, PathArguments, PathSegment, Token, Type,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
};

use crate::parse::{
    expression_string, reference_path, result_value_type, return_type, validate_function,
};

#[derive(Clone, Copy)]
enum FfmScalar {
    Bool,
    I8,
    I16,
    U16,
    I32,
    I64,
    F32,
    F64,
}

#[derive(Clone, Copy)]
enum FfmSliceElem {
    U8,
    I8,
    I16,
    U16,
    I32,
    I64,
    U64,
    F32,
    F64,
}

impl FfmSliceElem {
    fn descriptor(self) -> &'static str {
        match self {
            Self::U8 | Self::I8 => "[B",
            Self::I16 => "[S",
            Self::U16 => "[C",
            Self::I32 => "[I",
            Self::I64 | Self::U64 => "[J",
            Self::F32 => "[F",
            Self::F64 => "[D",
        }
    }

    fn rust_elem(self) -> TokenStream2 {
        match self {
            Self::U8 => quote!(u8),
            Self::I8 => quote!(i8),
            Self::I16 => quote!(i16),
            Self::U16 => quote!(u16),
            Self::I32 => quote!(i32),
            Self::I64 => quote!(i64),
            Self::U64 => quote!(u64),
            Self::F32 => quote!(f32),
            Self::F64 => quote!(f64),
        }
    }
}

fn classify_ffm_scalar(ty: &Type) -> Option<FfmScalar> {
    let Type::Path(tp) = ty else {
        return None;
    };
    if tp.qself.is_some() || tp.path.segments.len() != 1 {
        return None;
    }
    let seg = tp.path.segments.first()?;
    if !matches!(seg.arguments, PathArguments::None) {
        return None;
    }
    match seg.ident.to_string().as_str() {
        "bool" => Some(FfmScalar::Bool),
        "i8" => Some(FfmScalar::I8),
        "i16" => Some(FfmScalar::I16),
        "u16" => Some(FfmScalar::U16),
        "i32" => Some(FfmScalar::I32),
        "i64" => Some(FfmScalar::I64),
        "f32" => Some(FfmScalar::F32),
        "f64" => Some(FfmScalar::F64),
        _ => None,
    }
}

fn classify_ffm_slice(ty: &Type) -> Option<(FfmSliceElem, bool)> {
    let Type::Reference(r) = ty else {
        return None;
    };
    let Type::Slice(s) = r.elem.as_ref() else {
        return None;
    };
    let Type::Path(tp) = s.elem.as_ref() else {
        return None;
    };
    if tp.qself.is_some() || tp.path.segments.len() != 1 {
        return None;
    }
    let seg = tp.path.segments.first()?;
    if !matches!(seg.arguments, PathArguments::None) {
        return None;
    }
    let elem = match seg.ident.to_string().as_str() {
        "u8" => FfmSliceElem::U8,
        "i8" => FfmSliceElem::I8,
        "i16" => FfmSliceElem::I16,
        "u16" => FfmSliceElem::U16,
        "i32" => FfmSliceElem::I32,
        "i64" => FfmSliceElem::I64,
        "u64" => FfmSliceElem::U64,
        "f32" => FfmSliceElem::F32,
        "f64" => FfmSliceElem::F64,
        _ => return None,
    };
    Some((elem, r.mutability.is_some()))
}

fn is_unit_type(ty: &Type) -> bool {
    matches!(ty, Type::Tuple(t) if t.elems.is_empty())
}

fn ffm_c_scalar_ty(s: FfmScalar) -> TokenStream2 {
    match s {
        FfmScalar::Bool => quote!(u8),
        FfmScalar::I8 => quote!(i8),
        FfmScalar::I16 => quote!(i16),
        FfmScalar::U16 => quote!(u16),
        FfmScalar::I32 => quote!(i32),
        FfmScalar::I64 => quote!(i64),
        FfmScalar::F32 => quote!(f32),
        FfmScalar::F64 => quote!(f64),
    }
}

fn fnv1a_32(input: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for b in input.bytes() {
        hash ^= u32::from(b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

fn sanitize_symbol_part(raw: &str) -> String {
    raw.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

pub fn default_bridge_class(suffix: &str) -> String {
    let pkg = std::env::var("CARGO_PKG_NAME")
        .unwrap_or_else(|_| "Plugin".to_string())
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect::<String>();
    format!("mocha/generated/{pkg}_{suffix}")
}

#[derive(Clone, Copy)]
pub enum FfmOption {
    Auto,
    Standard,
    Critical,
    CriticalHeap,
    Off,
}

pub struct NativeArgs {
    pub class: Expr,
    pub name: Option<LitStr>,
    pub descriptor: Option<LitStr>,
    pub ffm: Option<(FfmOption, Span)>,
}

impl Parse for NativeArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut class: Option<Expr> = None;
        let mut name = None;
        let mut descriptor = None;
        let mut ffm = None;
        for meta in Punctuated::<Meta, Token![,]>::parse_terminated(input)? {
            let Meta::NameValue(value) = meta else {
                return Err(syn::Error::new_spanned(meta, "expected `key = value`"));
            };
            let Some(ident) = value.path.get_ident().map(ToString::to_string) else {
                return Err(syn::Error::new_spanned(value.path, "unknown native option"));
            };
            match ident.as_str() {
                "class" => class = Some(value.value),
                "name" => name = Some(expression_string(&value.value)?),
                "descriptor" => descriptor = Some(expression_string(&value.value)?),
                "ffm" => {
                    let lit = expression_string(&value.value)?;
                    let opt = match lit.value().as_str() {
                        "auto" => FfmOption::Auto,
                        "standard" => FfmOption::Standard,
                        "critical" => FfmOption::Critical,
                        "critical_heap" => FfmOption::CriticalHeap,
                        "off" => FfmOption::Off,
                        other => {
                            return Err(syn::Error::new(
                                lit.span(),
                                format!(
                                    "unknown `ffm` mode `{other}`; expected `auto`, `standard`, `critical`, `critical_heap`, or `off`"
                                ),
                            ));
                        }
                    };
                    ffm = Some((opt, lit.span()));
                }
                _ => {
                    return Err(syn::Error::new_spanned(
                        value.path,
                        format!("unknown native option `{ident}`"),
                    ));
                }
            }
        }
        let class = class.unwrap_or_else(|| {
            let lit = LitStr::new(&default_bridge_class("NativeBridge"), Span::call_site());
            syn::parse_quote!(#lit)
        });
        Ok(Self {
            class,
            name,
            descriptor,
            ffm,
        })
    }
}

pub struct RegisterNativesInput {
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

pub fn expand_native(args: NativeArgs, function: ItemFn) -> syn::Result<TokenStream2> {
    validate_function(&function)?;
    let rt = crate::parse::runtime_crate();

    let ident = &function.sig.ident;
    let ident_text = ident.to_string();
    let ident_text = ident_text.trim_start_matches("r#");
    let thunk_ident = format_ident!("__mocha_native_thunk_{ident_text}");
    let ffm_thunk_ident = format_ident!("__mocha_ffm_thunk_{ident_text}");
    let register_ident = format_ident!("__mocha_native_register_{ident_text}");
    let emit_ident = format_ident!("__mocha_emit_{ident_text}");
    let kind_ident = format_ident!("__mocha_kind_{ident_text}");
    let desc_ident = format_ident!("__mocha_desc_{ident_text}");
    let visibility = &function.vis;
    let class = &args.class;
    let name = args
        .name
        .unwrap_or_else(|| LitStr::new(ident_text, ident.span()));

    let mut param_descriptors = Vec::new();
    let mut raw_parameters = Vec::new();
    let mut conversions = Vec::new();
    let mut call_arguments = Vec::new();
    let mut context_index = None;
    let mut has_slice_param = false;

    let mut ffm_eligible = args.descriptor.is_none();
    let mut ffm_params = Vec::new();
    let mut ffm_conversions = Vec::new();
    let mut ffm_call_args = Vec::new();
    let mut ffm_sig_fingerprint = String::new();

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
            ffm_conversions.push(quote!(let mut __mocha_ctx = #rt::NativeContext::detached();));
            ffm_call_args.push(quote!(&mut __mocha_ctx));
            continue;
        }
        let ty = &parameter.ty;
        let raw_ident = format_ident!("__mocha_arg_{index}");

        if let Some((elem, is_mut)) = classify_ffm_slice(ty) {
            has_slice_param = true;
            let desc_lit = elem.descriptor();
            let elem_ty = elem.rust_elem();
            let guard_ident = format_ident!("__mocha_guard_{index}");
            let ptr_ident = format_ident!("__mocha_ptr_{index}");
            let len_ident = format_ident!("__mocha_len_{index}");

            param_descriptors.push(quote!(#desc_lit));
            raw_parameters.push(quote!(#raw_ident: #rt::__private::jarray));
            if is_mut {
                conversions.push(quote! {
                    let mut #guard_ident = unsafe {
                        #rt::__private::CriticalArrayGuard::<#elem_ty>::acquire(
                            __mocha_raw_env,
                            #raw_ident,
                            true,
                        )
                    }?;
                });
                call_arguments.push(quote!(#guard_ident.as_mut_slice()));

                ffm_params.push(quote!(#ptr_ident: *mut #elem_ty, #len_ident: i32));
                ffm_conversions.push(quote! {
                    let #raw_ident: &mut [#elem_ty] = if #len_ident <= 0 || #ptr_ident.is_null() {
                        &mut []
                    } else {
                        unsafe { ::core::slice::from_raw_parts_mut(#ptr_ident, #len_ident as usize) }
                    };
                });
                ffm_call_args.push(quote!(#raw_ident));
            } else {
                conversions.push(quote! {
                    let #guard_ident = unsafe {
                        #rt::__private::CriticalArrayGuard::<#elem_ty>::acquire(
                            __mocha_raw_env,
                            #raw_ident,
                            false,
                        )
                    }?;
                });
                call_arguments.push(quote!(#guard_ident.as_slice()));

                ffm_params.push(quote!(#ptr_ident: *const #elem_ty, #len_ident: i32));
                ffm_conversions.push(quote! {
                    let #raw_ident: &[#elem_ty] = if #len_ident <= 0 || #ptr_ident.is_null() {
                        &[]
                    } else {
                        unsafe { ::core::slice::from_raw_parts(#ptr_ident, #len_ident as usize) }
                    };
                });
                ffm_call_args.push(quote!(#raw_ident));
            }
            ffm_sig_fingerprint.push_str(desc_lit);
            continue;
        }

        param_descriptors.push(quote!(<#ty as #rt::JvmType>::DESCRIPTOR));
        raw_parameters.push(quote!(#raw_ident: <#ty as #rt::JvmType>::Raw));
        conversions.push(quote! {
            let #raw_ident = unsafe {
                <#ty as #rt::JvmType>::from_jvm(&mut __mocha_ctx, #raw_ident)
            }?;
        });
        call_arguments.push(quote!(#raw_ident));

        if let Some(scalar) = classify_ffm_scalar(ty) {
            let c_ty = ffm_c_scalar_ty(scalar);
            ffm_params.push(quote!(#raw_ident: #c_ty));
            if matches!(scalar, FfmScalar::Bool) {
                ffm_conversions.push(quote!(let #raw_ident = #raw_ident != 0;));
            }
            ffm_call_args.push(quote!(#raw_ident));
            ffm_sig_fingerprint.push_str(&ty.to_token_stream().to_string());
        } else {
            ffm_eligible = false;
        }
    }

    if has_slice_param && context_index.is_some() {
        return Err(syn::Error::new_spanned(
            &function.sig,
            "primitive slice parameters (`&[T]` / `&mut [T]`) cannot be combined with `NativeContext` (no JNI calls are allowed while primitive arrays are pinned)",
        ));
    }

    let return_type = return_type(&function.sig.output);
    let value_type = result_value_type(&return_type).unwrap_or(&return_type);
    let is_result = result_value_type(&return_type).is_some();
    if is_result {
        // Functions returning Result<T, E> must stay on JNI so Err can throw a Java exception.
        ffm_eligible = false;
    }

    let ffm_ret = if is_unit_type(value_type) {
        Some(None)
    } else {
        classify_ffm_scalar(value_type).map(Some)
    };
    if ffm_ret.is_none() {
        ffm_eligible = false;
    }

    let call = quote!(#ident(#(#call_arguments),*));
    let value = if is_result {
        quote! {
            (#call).map_err(|__mocha_error| {
                ::core::convert::Into::<#rt::NativeError>::into(__mocha_error)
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
                descriptor.push_str(#param_descriptors);
            )*
            descriptor.push(')');
            descriptor.push_str(
                <#value_type as #rt::JvmType>::DESCRIPTOR,
            );
            descriptor
        }),
    };

    let auto_submit = crate::parse::emit_auto_submit(
        &rt,
        &format!("native_{ident}"),
        quote!(#rt::__private::AutoItem::Native(#register_ident)),
    );

    let resolved_ffm_mode = match args.ffm {
        Some((FfmOption::Off, _)) => None,
        Some((FfmOption::Standard, span)) => {
            if !ffm_eligible {
                return Err(syn::Error::new(
                    span,
                    "`ffm = \"standard\"` requires an FFM-eligible signature (scalars + optional `NativeContext`, no `Result`)",
                ));
            }
            if has_slice_param {
                return Err(syn::Error::new(
                    span,
                    "primitive slice parameters (`&[T]` / `&mut [T]`) require `ffm = \"critical_heap\"` (or default `\"auto\"`) because Panama FFM only allows heap segments with `Linker.Option.critical(true)`",
                ));
            }
            Some(quote!(#rt::FfmMode::Standard))
        }
        Some((FfmOption::Critical, span)) => {
            if context_index.is_some() {
                return Err(syn::Error::new(
                    span,
                    "`NativeContext` is not allowed in `ffm = \"critical\"` mode (use `ffm = \"standard\"` or `ffm = \"off\"`)",
                ));
            }
            if !ffm_eligible {
                return Err(syn::Error::new(
                    span,
                    "`ffm = \"critical\"` requires an FFM-eligible signature (scalars only, no `NativeContext` or `Result`)",
                ));
            }
            if has_slice_param {
                return Err(syn::Error::new(
                    span,
                    "primitive slice parameters (`&[T]` / `&mut [T]`) require `ffm = \"critical_heap\"` (or default `\"auto\"`) because Panama FFM only allows heap segments with `Linker.Option.critical(true)`",
                ));
            }
            Some(quote!(#rt::FfmMode::Critical))
        }
        Some((FfmOption::CriticalHeap, span)) => {
            if context_index.is_some() {
                return Err(syn::Error::new(
                    span,
                    "`NativeContext` is not allowed in `ffm = \"critical_heap\"` mode (use `ffm = \"standard\"` or `ffm = \"off\"`)",
                ));
            }
            if !ffm_eligible {
                return Err(syn::Error::new(
                    span,
                    "`ffm = \"critical_heap\"` requires an FFM-eligible signature (scalars/slices only, no `NativeContext` or `Result`)",
                ));
            }
            Some(quote!(#rt::FfmMode::CriticalHeap))
        }
        Some((FfmOption::Auto, _)) | None => {
            if ffm_eligible {
                if has_slice_param {
                    Some(quote!(#rt::FfmMode::CriticalHeap))
                } else {
                    Some(quote!(#rt::FfmMode::Standard))
                }
            } else {
                None
            }
        }
    };

    let (ffm_thunk_tokens, register_call) = if let Some(ffm_mode_tokens) = resolved_ffm_mode {
        let pkg = std::env::var("CARGO_PKG_NAME").unwrap_or_else(|_| "mocha".to_string());
        let class_str = class.to_token_stream().to_string();
        let name_val = name.value();
        let hash = fnv1a_32(&format!(
            "{pkg}:{class_str}:{name_val}:{ffm_sig_fingerprint}"
        ));
        let ffm_symbol = format!(
            "__mocha_ffm_{}_{}_{:08x}",
            sanitize_symbol_part(&pkg),
            sanitize_symbol_part(&name_val),
            hash
        );
        let ffm_symbol_lit = LitStr::new(&ffm_symbol, ident.span());

        let (ffm_ret_ty, ffm_ret_convert) = match ffm_ret.unwrap() {
            None => (quote!(()), quote!(val)),
            Some(FfmScalar::Bool) => (quote!(u8), quote!(u8::from(val))),
            Some(s) => (ffm_c_scalar_ty(s), quote!(val)),
        };

        let ffm_thunk = quote! {
            #[unsafe(export_name = #ffm_symbol_lit)]
            #[allow(improper_ctypes_definitions, clippy::too_many_arguments)]
            pub unsafe extern "C" fn #ffm_thunk_ident(
                #(#ffm_params),*
            ) -> #ffm_ret_ty {
                let __mocha_outcome = ::std::panic::catch_unwind(
                    ::std::panic::AssertUnwindSafe(|| {
                        #(#ffm_conversions)*
                        let val = #ident(#(#ffm_call_args),*);
                        #ffm_ret_convert
                    }),
                );
                match __mocha_outcome {
                    ::core::result::Result::Ok(v) => v,
                    ::core::result::Result::Err(_) => ::core::default::Default::default(),
                }
            }
        };

        let reg = quote! {
            unsafe {
                __mocha_ctx.register_native_ffm_with_mode(
                    #class,
                    #name,
                    &__mocha_descriptor,
                    #thunk_ident as *mut ::core::ffi::c_void,
                    #ffm_symbol_lit,
                    #ffm_mode_tokens,
                )
            }
        };
        (ffm_thunk, reg)
    } else {
        let reg = quote! {
            unsafe {
                __mocha_ctx.register_native_raw(
                    #class,
                    #name,
                    &__mocha_descriptor,
                    #thunk_ident as *mut ::core::ffi::c_void,
                )
            }
        };
        (quote!(), reg)
    };

    let expanded = quote! {
        #function

        #auto_submit

        #ffm_thunk_tokens

        #[allow(improper_ctypes_definitions, clippy::too_many_arguments)]
        unsafe extern "system" fn #thunk_ident(
            __mocha_raw_env: *mut #rt::__private::RawJniEnv,
            _class: #rt::__private::jobject,
            #(#raw_parameters),*
        ) -> <#value_type as #rt::JvmType>::Raw {
            let __mocha_outcome = ::std::panic::catch_unwind(
                ::std::panic::AssertUnwindSafe(
                    || -> ::core::result::Result<
                        <#value_type as #rt::JvmType>::Raw,
                        #rt::NativeError,
                    > {
                        let mut __mocha_ctx = unsafe {
                            #rt::NativeContext::from_raw(__mocha_raw_env)
                        }
                        .ok_or_else(|| {
                            #rt::NativeError::runtime(
                                "JVM supplied a null JNIEnv",
                            )
                        })?;
                        #(#conversions)*
                        let __mocha_value = #value;
                        <#value_type as #rt::JvmType>::into_jvm(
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
                        #rt::__private::throw(__mocha_raw_env, &error);
                    }
                    ::core::default::Default::default()
                }
                ::core::result::Result::Err(payload) => {
                    unsafe {
                        #rt::__private::throw(
                            __mocha_raw_env,
                            &#rt::__private::panic_error(payload),
                        );
                    }
                    ::core::default::Default::default()
                }
            }
        }

        #rt::__if_pack! {
            #[doc(hidden)]
            #[allow(dead_code, non_snake_case)]
            #visibility fn #kind_ident() -> #rt::__private::JavaValueKind {
                <#value_type as #rt::JvmType>::JAVA_VALUE_KIND
            }

            #[doc(hidden)]
            #[allow(dead_code, non_snake_case)]
            #visibility fn #desc_ident() -> ::std::string::String {
                ::std::string::String::from(<#value_type as #rt::JvmType>::DESCRIPTOR)
            }

            #[doc(hidden)]
            #[allow(dead_code, non_snake_case)]
            #visibility fn #emit_ident(
                code: &mut #rt::mocha_bytecode::CodeBuilder,
            ) -> #rt::__private::JavaValueKind {
                let __mocha_descriptor: ::std::string::String = #descriptor;
                code.invoke_static(#class, #name, &__mocha_descriptor);
                <#value_type as #rt::JvmType>::JAVA_VALUE_KIND
            }
        }

        #[doc(hidden)]
        #visibility fn #register_ident(
            __mocha_ctx: &dyn #rt::NativeRegistrar,
        ) -> ::core::result::Result<(), #rt::NativeError> {
            let __mocha_descriptor: ::std::string::String = #descriptor;
            #register_call
        }
    };
    Ok(expanded)
}

pub fn expand_register_natives(input: RegisterNativesInput) -> syn::Result<TokenStream2> {
    let rt = crate::parse::runtime_crate();
    let context = input.context;
    let mut registrations = Vec::with_capacity(input.handlers.len());
    for handler in input.handlers {
        registrations.push(register_function_path(handler)?);
    }
    Ok(quote! {{
        let __mocha_registrar = #context;
        (|| -> ::core::result::Result<(), #rt::NativeError> {
            #(
                #registrations(&__mocha_registrar)?;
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
