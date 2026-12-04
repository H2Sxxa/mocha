//! Pure-JVM Mixin engine plugin (`mocha.mixin`).
//!
//! Provides the `mixin` engine, which parses `@Mixin`, `@Inject`, `@Redirect`,
//! `@ModifyReturnValue`, and `@Overwrite` annotations from compiled Java classes
//! and weaves zero-JNI bytecode calls via `mocha-bytecode`.

pub mod annotations;
pub mod engine;

use mocha_plugin_sdk::{NativeError, PluginContext, mocha_plugin};

#[mocha_plugin(id = "mocha.mixin", engines = ["mixin"])]
fn init(context: &PluginContext<'_>) -> Result<(), NativeError> {
    context.register_engine::<engine::MixinEngine>()?;
    Ok(())
}
