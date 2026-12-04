//! Plugin entry point loaded as a `cdylib` into the target JVM by `mocha-agent`.
//!
//! `#[mocha_plugin]` generates the ABI v1 exports (`descriptor`, `init`,
//! `shutdown`), and `init` registers all three extension points demonstrated by
//! this template:
//! - [`native`]: safe Java -> Rust native method handlers
//! - [`engine`]: custom bytecode transformation engine (`template`)
//! - [`module`]: plugin-provided module (`template/info`)

mod engine;
mod module;
mod native;

use mocha_plugin_sdk::{NativeError, PluginContext, mocha_plugin, register_natives};

#[mocha_plugin(
    id = "mocha.template",
    engines = ["template"],
    modules = ["template/info"]
)]
fn init(context: &PluginContext<'_>) -> Result<(), NativeError> {
    register_natives!(
        context,
        native::hello,
        native::add,
        native::echo,
        native::context_echo,
        native::version
    )?;

    context.register_engine::<engine::TemplateEngine>()?;
    context.register_module::<module::TemplateInfoModule>()?;
    Ok(())
}
