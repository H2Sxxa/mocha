//! Typed, bytecode-only JVM operation stubs.
//!
//! These functions exist so `#[mocha_class]` / `#[mocha_fn]` bodies can call
//! fully qualified, Rust-visible APIs instead of implicit bare names. The
//! enclosing Mocha macro lowers these calls to JVM bytecode; invoking them at
//! normal Rust runtime is intentionally unsupported.

use crate::JvmClass;

/// Marker trait for Rust types accepted as JVM object receivers in typed
/// bytecode-only operations.
pub trait JvmRef {}

impl<T: JvmClass> JvmRef for T {}

#[doc = "Reads a JVM instance field (bytecode-only)."]
pub fn get_field<T>(
    _obj: impl JvmRef,
    _owner: &str,
    _name: &str,
    _descriptor: &str,
) -> T {
    ::core::unreachable!(
        "mocha_jvm::get_field is only valid inside #[mocha_class] / #[mocha_fn]"
    )
}

#[doc = "Writes a JVM instance field (bytecode-only)."]
pub fn put_field<T>(
    _obj: impl JvmRef,
    _owner: &str,
    _name: &str,
    _descriptor: &str,
    _value: T,
) {
    ::core::unreachable!(
        "mocha_jvm::put_field is only valid inside #[mocha_class] / #[mocha_fn]"
    )
}

#[doc = "Reads a JVM static field (bytecode-only)."]
pub fn get_static<T>(_owner: &str, _name: &str, _descriptor: &str) -> T {
    ::core::unreachable!(
        "mocha_jvm::get_static is only valid inside #[mocha_class] / #[mocha_fn]"
    )
}

#[doc = "Writes a JVM static field (bytecode-only)."]
pub fn put_static<T>(_owner: &str, _name: &str, _descriptor: &str, _value: T) {
    ::core::unreachable!(
        "mocha_jvm::put_static is only valid inside #[mocha_class] / #[mocha_fn]"
    )
}
