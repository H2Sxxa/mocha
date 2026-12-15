//! Example downstream proc-macro that teaches Mocha's JVM class compiler one
//! extra expression form: `match variable { 0 => ..., _ => ... }`.
//!
//! A proc macro cannot pass rule objects from the calling crate into
//! `#[mocha_jvm::mocha_class_impl]`, so this crate owns a `SyntaxRegistry` and
//! exposes its own `#[mocha_class_impl]` attribute. The actual lowering still
//! runs through Mocha's standard HIR, type checker, and code generator.

mod match_rule;

use match_rule::IntMatchRule;
use mocha_jvm_translator::{SyntaxRegistry, expand_jvm_class_impl_with_registry};
use proc_macro::TokenStream;
use syn::{ItemImpl, parse_macro_input};

/// Expands a `#[mocha_class_impl]` block using the standard syntax rules plus
/// the custom integer-`match` rule.
#[proc_macro_attribute]
pub fn mocha_class_impl(_attribute: TokenStream, item: TokenStream) -> TokenStream {
    // Parse the impl block; the matching `#[mocha_jvm::mocha_class]` struct is
    // normally declared next to it in the calling crate.
    let item = parse_macro_input!(item as ItemImpl);

    // Keep every built-in Mocha rule and append one downstream rule.
    let mut registry = SyntaxRegistry::standard();
    registry.push_expr_rule(Box::new(IntMatchRule));

    // Reuse the full lowering -> type-check -> codegen pipeline.
    expand_jvm_class_impl_with_registry(item, &registry)
        .unwrap_or_else(|error| error.to_compile_error())
        .into()
}
