mod engine;
mod module;
mod native;

use mocha_plugin_abi::versions::v1::STATUS_OK;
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
        native::context_echo
    )?;

    let host = context.host();
    let register_engine = host
        .register_engine
        .ok_or_else(|| NativeError::runtime("host does not support engine registration"))?;
    if unsafe { register_engine(host.host_data, &engine::provider()) } != STATUS_OK {
        return Err(NativeError::runtime("host rejected engine `template`"));
    }

    let register_module = host
        .register_module
        .ok_or_else(|| NativeError::runtime("host does not support module registration"))?;
    if unsafe { register_module(host.host_data, &module::provider()) } != STATUS_OK {
        return Err(NativeError::runtime("host rejected module `template/info`"));
    }
    Ok(())
}
