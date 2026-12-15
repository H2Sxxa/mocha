mod annotation;
mod inject;
mod java;
mod shared;
mod txn;

use mocha_jvm_translator::{jvm, native, parse};

use proc_macro::TokenStream;
use syn::{ItemFn, ItemStruct, ItemTrait, parse_macro_input};

#[proc_macro_attribute]
pub fn mocha_native(attribute: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attribute as native::NativeArgs);
    let function = parse_macro_input!(item as ItemFn);
    match native::expand_native(args, function) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

#[proc_macro]
pub fn register_natives(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as native::RegisterNativesInput);
    match native::expand_register_natives(input) {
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
pub fn mocha_fn(_attribute: TokenStream, item: TokenStream) -> TokenStream {
    let function = parse_macro_input!(item as ItemFn);
    match jvm::expand_jvm_fn(function) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Compiles a Rust function into zero-JNI JVM bytecode and weaves it directly
/// into a target JVM method. Supports inline `native!(...)` blocks and
/// `at = "overwrite"`. Register via [`register_injects!`] or collect for
/// offline JAR patching via [`inject_hooks!`].
#[proc_macro_attribute]
pub fn mocha_jvm_inject(attribute: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attribute as inject::InjectArgs);
    let function = parse_macro_input!(item as ItemFn);
    match inject::expand_jvm_inject(args, function) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Declares a JVM class and its instance fields from a Rust struct.
///
/// Combine with [`mocha_class_impl`] for methods, constructors, constants, and
/// `JvmStatic<T>` static fields.
#[proc_macro_attribute]
pub fn mocha_class(attribute: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attribute as jvm::JvmClassArgs);
    let item = parse_macro_input!(item as ItemStruct);
    match jvm::expand_jvm_class(args, item) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Implements JVM methods, constructors, constants, and `JvmStatic<T>` fields
/// for a struct declared with [`mocha_class`].
#[proc_macro_attribute]
pub fn mocha_class_impl(_attribute: TokenStream, item: TokenStream) -> TokenStream {
    let item = parse_macro_input!(item as syn::ItemImpl);
    match jvm::expand_jvm_class_impl(item) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Declares a typed JVM annotation struct implementing
/// `Into<mocha_bytecode::AnnotationSpec>`, usable with `#[annotate(...)]` on
/// `#[mocha_class]` items or `ClassBuilder::annotation(...)`.
#[proc_macro_attribute]
pub fn mocha_annotation(attribute: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attribute as annotation::AnnotationAttrArgs);
    let item = parse_macro_input!(item as ItemStruct);
    match annotation::expand_annotation(args, item) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Declares reusable bindings for an existing external Java class or interface
/// (without generating a `.class`), providing both compile-time bytecode
/// emitters and `OnceLock`-cached runtime JNI accessors.
///
/// Supports `#[rename("...")]`, `#[field]` / `#[field("...")]`, `#[setter]`,
/// and `#[ctor]` on trait items.
#[proc_macro_attribute]
pub fn mocha_bind(attribute: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attribute as java::JavaClassArgs);
    let item = parse_macro_input!(item as ItemTrait);
    match java::expand_java_binding(args, item) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Declares a Rust native hook and its target bytecode injection site in one
/// attribute. Register via [`register_injects!`] or collect for offline JAR
/// patching via [`inject_hooks!`].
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
    let item = parse_macro_input!(item as ItemStruct);
    match shared::expand_shared(args, item) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Declares a typed call transaction (`#[mocha_txn(class = "...", receiver = ...)]`)
/// that records adjacent JVM calls on a single receiver and replays them
/// across one JNI boundary via generated JVM bytecode (`replay(Object, Object[], int[], int)`).
/// Non-`void` JVM return values are discarded (`pop` / `pop2`) during replay.
#[proc_macro_attribute]
pub fn mocha_txn(attribute: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attribute as txn::TxnArgs);
    let item = parse_macro_input!(item as ItemTrait);
    match txn::expand_txn(args, item) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Registers one or more [`mocha_inject`] / [`mocha_jvm_inject`] handlers with
/// a Mocha `PluginContext`.
#[proc_macro]
pub fn register_injects(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as inject::RegisterInjectsInput);
    match inject::expand_register_injects(input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Collects one or more [`mocha_inject`] / [`mocha_jvm_inject`] handlers into
/// a `Vec<InjectHook>` for offline JAR patching (`JarBuilder`) or standalone
/// `JNI_OnLoad` registration.
#[proc_macro]
pub fn inject_hooks(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as inject::CollectInjectsInput);
    match inject::expand_collect_injects(input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Raw bytecode escape hatch inside `#[mocha_class]` / `#[mocha_fn]`:
/// `jvm!(|code| -> T { ... })`.
///
/// This macro is consumed by the enclosing Mocha bytecode macro; invoking it
/// outside that context is a compile-time error.
#[proc_macro]
pub fn jvm(_input: TokenStream) -> TokenStream {
    syn::Error::new(
        proc_macro2::Span::call_site(),
        "`mocha_jvm::jvm!` is only valid inside `#[mocha_class]` / `#[mocha_fn]`",
    )
    .to_compile_error()
    .into()
}

/// Inline native escape hatch inside `#[mocha_class]` / `#[mocha_fn]`:
/// `native!(|captures| -> T { ... })`.
///
/// This macro is consumed by the enclosing Mocha bytecode macro; invoking it
/// outside that context is a compile-time error.
#[proc_macro]
pub fn native(_input: TokenStream) -> TokenStream {
    syn::Error::new(
        proc_macro2::Span::call_site(),
        "`mocha_jvm::native!` is only valid inside `#[mocha_class]` / `#[mocha_fn]`",
    )
    .to_compile_error()
    .into()
}

/// JVM `System.out.println` escape hatch inside `#[mocha_class]` /
/// `#[mocha_fn]`.
///
/// Prefer this namespaced form over bare `println!`, which resolves to the
/// standard Rust macro outside Mocha bytecode bodies.
#[proc_macro]
pub fn java_println(_input: TokenStream) -> TokenStream {
    syn::Error::new(
        proc_macro2::Span::call_site(),
        "`mocha_jvm::java_println!` is only valid inside `#[mocha_class]` / `#[mocha_fn]`",
    )
    .to_compile_error()
    .into()
}

/// Structured JVM `try / catch / finally` inside `#[mocha_class]` /
/// `#[mocha_fn]` bodies.
///
/// This macro is consumed by the enclosing Mocha bytecode macro; invoking it
/// outside that context is a compile-time error.
#[proc_macro]
pub fn try_catch(_input: TokenStream) -> TokenStream {
    syn::Error::new(
        proc_macro2::Span::call_site(),
        "`mocha_jvm::try_catch!` is only valid inside `#[mocha_class]` / `#[mocha_fn]`",
    )
    .to_compile_error()
    .into()
}
