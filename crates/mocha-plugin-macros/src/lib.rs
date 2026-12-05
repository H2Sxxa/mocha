mod parse;
mod plugin;

use proc_macro::TokenStream;
use syn::{ItemFn, parse_macro_input};

#[proc_macro_attribute]
pub fn mocha_plugin(attribute: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attribute as plugin::PluginArgs);
    let function = parse_macro_input!(item as ItemFn);
    match plugin::expand_plugin(args, function) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}
