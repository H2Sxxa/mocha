//! Safe Java -> Rust native method handlers bound to `mocha/generated/TemplateBridge`.
//!
//! `mocha-agent` dynamically synthesizes `mocha/generated/TemplateBridge` in the
//! target JVM's bootstrap loader from the handlers registered via
//! `register_natives!`, then binds them with `RegisterNatives`. No offline
//! `.chocolate` file or `provision.json` is needed for pure native bridge classes.

use mocha_plugin_sdk::{NativeContext, NativeError, mocha_native};

#[mocha_native(class = "mocha/generated/TemplateBridge")]
pub(crate) fn hello() -> String {
    "hello from template".to_string()
}

#[mocha_native(class = "mocha/generated/TemplateBridge")]
pub(crate) fn add(left: i32, right: i32) -> i32 {
    left.saturating_add(right)
}

#[mocha_native(class = "mocha/generated/TemplateBridge")]
pub(crate) fn echo(value: String) -> String {
    format!("rust:{value}")
}

#[mocha_native(class = "mocha/generated/TemplateBridge")]
pub(crate) fn context_echo(
    context: &mut NativeContext,
    value: String,
) -> Result<String, NativeError> {
    let mut env = context.env()?;
    env.find_class("java/lang/String")?;
    Ok(format!("context:{value}"))
}

#[mocha_native(class = "mocha/generated/TemplateBridge")]
pub(crate) fn version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}
