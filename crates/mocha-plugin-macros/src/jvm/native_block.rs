use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{format_ident, quote};
use syn::{
    Block, Ident, ItemFn, LitStr, ReturnType, Token, Type,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
};

use crate::native::{NativeArgs, expand_native};

use super::types::{JvmValType, parse_val_type};

pub(super) struct LiftedNatives {
    owner_fn: String,
    bridge_class: String,
    pub(super) items: Vec<TokenStream2>,
    pub(super) registrars: Vec<Ident>,
}

impl LiftedNatives {
    pub(super) fn new(owner_fn: String, bridge_class: Option<String>) -> Self {
        let bridge_class = bridge_class.unwrap_or_else(|| {
            let pkg = std::env::var("CARGO_PKG_NAME")
                .unwrap_or_else(|_| "Plugin".to_string())
                .chars()
                .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
                .collect::<String>();
            format!("mocha/generated/{pkg}_NativeBridge")
        });
        Self {
            owner_fn,
            bridge_class,
            items: Vec::new(),
            registrars: Vec::new(),
        }
    }

    pub(super) fn lift(
        &mut self,
        captures: Vec<(Ident, Type)>,
        ret_rust_ty: Type,
        body: Block,
    ) -> syn::Result<TokenStream2> {
        let index = self.items.len();
        let fn_name = format!("__mocha_inline_native_{}_{index}", self.owner_fn);
        let fn_ident = format_ident!("{fn_name}");
        let register_ident = format_ident!("__mocha_native_register_{fn_name}");
        let bridge_class = self.bridge_class.clone();
        let bridge_lit = LitStr::new(&bridge_class, Span::call_site());
        let name_lit = LitStr::new(&fn_name, Span::call_site());

        let param_tokens = captures.iter().map(|(ident, ty)| quote!(#ident: #ty));
        let param_types = captures.iter().map(|(_, ty)| ty);
        let synthetic_fn: ItemFn = syn::parse_quote! {
            #[allow(unused_variables)]
            fn #fn_ident(#(#param_tokens),*) -> #ret_rust_ty #body
        };

        let expanded = expand_native(
            NativeArgs {
                class: bridge_lit,
                name: Some(name_lit),
                descriptor: None,
            },
            synthetic_fn,
        )?;
        self.items.push(expanded);
        self.registrars.push(register_ident);

        Ok(quote! {{
            let mut __desc = ::std::string::String::from("(");
            #(
                __desc.push_str(<#param_types as ::mocha_plugin_sdk::JvmType>::DESCRIPTOR);
            )*
            __desc.push(')');
            __desc.push_str(<#ret_rust_ty as ::mocha_plugin_sdk::JvmType>::DESCRIPTOR);
            __code.invoke_static(#bridge_class, #fn_name, &__desc);
        }})
    }
}

pub(super) struct NativeCapture {
    pub(super) ident: Ident,
    pub(super) ty: Option<Type>,
}

impl Parse for NativeCapture {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let ident: Ident = input.parse()?;
        let ty = if input.peek(Token![:]) {
            let _colon: Token![:] = input.parse()?;
            Some(input.parse()?)
        } else {
            None
        };
        Ok(Self { ident, ty })
    }
}

pub(super) struct NativeBlockInput {
    pub(super) captures: Vec<NativeCapture>,
    pub(super) return_type: ReturnType,
    pub(super) body: Block,
}

impl Parse for NativeBlockInput {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut captures = Vec::new();
        if input.peek(Token![||]) {
            let _empty: Token![||] = input.parse()?;
        } else if input.peek(Token![|]) {
            let _open: Token![|] = input.parse()?;
            if !input.peek(Token![|]) {
                let mut list = Punctuated::<NativeCapture, Token![,]>::new();
                while !input.peek(Token![|]) {
                    list.push_value(input.parse()?);
                    if input.peek(Token![,]) {
                        list.push_punct(input.parse()?);
                    } else {
                        break;
                    }
                }
                captures = list.into_iter().collect();
            }
            let _close: Token![|] = input.parse()?;
        }

        let return_type: ReturnType = if input.peek(Token![->]) {
            input.parse()?
        } else {
            ReturnType::Default
        };
        let body: Block = input.parse()?;
        Ok(Self {
            captures,
            return_type,
            body,
        })
    }
}

pub(super) fn rust_type_for_val(ty: JvmValType) -> syn::Result<Type> {
    match ty {
        JvmValType::Int => Ok(syn::parse_quote!(i32)),
        JvmValType::Long => Ok(syn::parse_quote!(i64)),
        JvmValType::Float => Ok(syn::parse_quote!(f32)),
        JvmValType::Double => Ok(syn::parse_quote!(f64)),
        JvmValType::StringRef => Ok(syn::parse_quote!(::std::string::String)),
        JvmValType::Ref | JvmValType::Dynamic => Ok(syn::parse_quote!(::mocha_plugin_sdk::JvmObject)),
        JvmValType::Void => Err(syn::Error::new(
            Span::call_site(),
            "cannot capture a void expression in `native!(...)`",
        )),
    }
}

pub(super) fn parse_return_types(output: &ReturnType) -> syn::Result<(JvmValType, Type)> {
    match output {
        ReturnType::Default => Ok((JvmValType::Void, syn::parse_quote!(()))),
        ReturnType::Type(_, ty) => {
            let val_ty = parse_val_type(ty)?;
            let rust_ty = if matches!(ty.as_ref(), Type::Path(p) if p.path.is_ident("Object") || p.path.is_ident("Ref"))
            {
                syn::parse_quote!(::mocha_plugin_sdk::JvmObject)
            } else {
                (**ty).clone()
            };
            Ok((val_ty, rust_ty))
        }
    }
}
