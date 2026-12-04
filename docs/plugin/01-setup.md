# Step 1: Project Setup

## 1. Create a `cdylib` Crate

Mocha loads external plugins as platform dynamic libraries (`.dll`, `.so`, or
`.dylib`) inside the target JVM process. Configure your crate with
`crate-type = ["cdylib"]`:

```toml
[package]
name = "my-mocha-plugin"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
mocha-bytecode = { path = "../../crates/mocha-bytecode" }
mocha-plugin-sdk = { path = "../../crates/mocha-plugin-sdk" }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
```

> [!NOTE]
> The plugin binary must match the target JVM's OS and CPU architecture
> (for example, x86_64 Windows DLL for a 64-bit Windows JDK).

## 2. Declare the Plugin Entry Point

Use `#[mocha_plugin]` in `src/lib.rs`. The macro generates the required ABI v1
exports (`mocha_plugin_descriptor_v1`, `mocha_plugin_init_v1`,
`mocha_plugin_shutdown_v1`) and isolates panics at the FFI boundary:

```rust
use mocha_plugin_sdk::{NativeError, PluginContext, mocha_plugin};

#[mocha_plugin(
    id = "acme.my-plugin",
    engines = ["my-engine"],
    modules = ["my-plugin/info"],
    // requires = ["other.plugin"], // optional plugin dependencies
)]
fn init(context: &PluginContext<'_>) -> Result<(), NativeError> {
    // Register native handlers, inject hooks, engines, and modules here.
    let _ = context;
    Ok(())
}
```

Every engine or module declared in `engines = [...]` / `modules = [...]` must
be registered during `init`, or `mocha-agent` will reject the plugin with a
capability mismatch error.

## 3. Build and Pass to Mocha

```sh
cargo build -p my-mocha-plugin
mocha --plugin target/debug/my_mocha_plugin.dll sniff
```

You can repeat `--plugin <path>` (file or directory) or set `MOCHA_PLUGIN_PATH`.

Next: [Step 2: Native Handlers & `#[mocha_inject]`](02-native-and-inject.md).
