# `mocha-plugin-sdk`

**Safe Rust authoring SDK for `mocha-agent` plugins (startup `-agentpath` and live JVMTI Attach).**

`mocha-plugin-sdk` builds on top of [`mocha-jvm`](../mocha-jvm/README.md) (re-exporting all Rust ↔ JVM hybrid macros, safe JNI types, `SharedState`, and `InjectHook`) and `mocha-plugin-abi`, adding the Mocha Agent plugin host layer:

- **`#[mocha_plugin]` & `PluginContext`** — generates ABI v1 exports (`mocha_plugin_descriptor_v1`, `mocha_plugin_init_v1`, `mocha_plugin_shutdown_v1`) with panic isolation.
- **`Engine` & `Module` traits** — safe transformation engines and inter-plugin module providers backed by ABI trampolines.
- **`HostClient` & `module_json!`** — RAII-managed cross-plugin module calls.
- **`QueryClient` & `RuntimeClient`** — typed clients for built-in `mocha/query` and `mocha/runtime` host modules.
- **`register_injects!`** — registers `#[mocha_inject]` and `#[mocha_jvm_inject]` hooks directly as a Mocha Agent transformation engine.

> If you only need standalone `.jar` generation, `JNI_OnLoad` native bindings,
> or offline AOT JAR patching **without** `mocha-agent`, use
> [`mocha-jvm`](../mocha-jvm/README.md) directly.

## Minimal Plugin Example

```rust
use mocha_plugin_sdk::{
    NativeError, PluginContext, mocha_native, mocha_plugin, register_natives,
};

#[mocha_plugin(id = "example.hello")]
fn init(ctx: &PluginContext<'_>) -> Result<(), NativeError> {
    register_natives!(ctx, greet)?;
    Ok(())
}

#[mocha_native]
fn greet(name: String) -> String {
    format!("hello, {name}")
}
```

For the full 5-step walkthrough, see the [Plugin Authoring Guide](../../docs/plugin/README.md).
