use proc_macro2::TokenStream as TokenStream2;
use syn::{ItemImpl, ItemStruct};

use super::{JvmClassArgs, translator::SyntaxRegistry};

mod builder;
mod constructor;
mod impl_block;
mod method_signature;
mod static_field;

pub fn expand_jvm_class(args: JvmClassArgs, item: ItemStruct) -> syn::Result<TokenStream2> {
    builder::expand_jvm_class(args, item)
}

pub fn expand_jvm_class_impl(item: ItemImpl) -> syn::Result<TokenStream2> {
    let registry = SyntaxRegistry::standard();
    expand_jvm_class_impl_with_registry(item, &registry)
}

pub fn expand_jvm_class_impl_with_registry(
    item: ItemImpl,
    registry: &SyntaxRegistry,
) -> syn::Result<TokenStream2> {
    impl_block::expand_jvm_class_impl_with_registry(item, registry)
}
