use mocha_plugin_sdk::{
    NativeContext, NativeError, PluginContext, mocha_native, mocha_plugin, register_natives,
};

#[mocha_plugin(id = "mocha.bridge")]
fn init(context: &PluginContext<'_>) -> Result<(), NativeError> {
    register_natives!(context, hello, add, echo, context_echo, fail, boom)?;
    Ok(())
}

#[mocha_native(class = "mocha/generated/Bridge")]
fn hello() -> String {
    "hello from rust".to_string()
}

#[mocha_native(class = "mocha/generated/Bridge")]
fn add(left: i32, right: i32) -> i32 {
    left.saturating_add(right)
}

#[mocha_native(class = "mocha/generated/Bridge")]
fn echo(value: String) -> String {
    format!("rust:{value}")
}

#[mocha_native(class = "mocha/generated/Bridge")]
fn context_echo(context: &mut NativeContext, value: String) -> Result<String, NativeError> {
    let mut env = context.env()?;
    env.find_class("java/lang/String")?;
    Ok(format!("context:{value}"))
}

#[mocha_native(class = "mocha/generated/Bridge")]
fn fail() -> Result<String, NativeError> {
    Err(NativeError::java(
        "java/lang/IllegalArgumentException",
        "expected failure",
    ))
}

#[mocha_native(class = "mocha/generated/Bridge")]
fn boom() {
    panic!("boom from rust");
}
