use proc_macro2::TokenStream as TokenStream2;
use syn::{ItemImpl, ItemStruct};

use super::{JvmClassArgs, translator::SyntaxRegistry};

mod builder;
mod helpers;
mod impl_block;

pub fn expand_jvm_class(args: JvmClassArgs, item: ItemStruct) -> syn::Result<TokenStream2> {
    let registry = SyntaxRegistry::standard();
    expand_jvm_class_with_registry(args, item, &registry)
}

pub fn expand_jvm_class_impl(item: ItemImpl) -> syn::Result<TokenStream2> {
    let registry = SyntaxRegistry::standard();
    expand_jvm_class_impl_with_registry(item, &registry)
}

pub fn expand_jvm_class_with_registry(
    args: JvmClassArgs,
    item: ItemStruct,
    registry: &SyntaxRegistry,
) -> syn::Result<TokenStream2> {
    builder::expand_jvm_class_with_registry(args, item, registry)
}

pub fn expand_jvm_class_impl_with_registry(
    item: ItemImpl,
    registry: &SyntaxRegistry,
) -> syn::Result<TokenStream2> {
    impl_block::expand_jvm_class_impl_with_registry(item, registry)
}
