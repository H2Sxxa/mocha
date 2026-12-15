# Step 5: Migrating to Mocha Agent

If your project later needs **startup `-agentpath` injection** or **live JVMTI
Attach** (without modifying `.jar` files on disk), you do **not** need to
rewrite any of your `#[mocha_native]`, `#[mocha_shared]`, `#[mocha_class]`,
`#[mocha_class_impl]`, `#[mocha_fn]`, `#[mocha_bind]`,
`#[mocha_inject]`, or `#[mocha_jvm_inject]` code.

## What Changes

1. Replace `mocha-jvm` with `mocha-plugin-sdk` in `Cargo.toml`
   (`mocha-plugin-sdk` re-exports everything from `mocha-jvm`).
2. Replace `mocha_jni_onload!` with `#[mocha_plugin(...)]` + `register_injects!`:

```rust
use mocha_plugin_sdk::{
    NativeError, PluginContext, mocha_plugin, register_injects, register_natives,
};

#[mocha_plugin(id = "demo.hybrid", engines = ["demo-hooks"])]
fn init(ctx: &PluginContext<'_>) -> Result<(), NativeError> {
    register_natives!(ctx, hello, add)?;
    Config::register(ctx)?;
    register_injects!(ctx, "demo-hooks", guard_damage)?;
    Ok(())
}
```

3. Use `Config::class_builder()` (without `System.loadLibrary`) when
   provisioning via `PatchBuilder`, since `mocha-agent` binds native methods
   directly in memory without calling `System.loadLibrary`.

See the [Plugin Authoring Guide](../plugin/README.md) for `mocha check`,
`mocha launch`, and `mocha apply`.
