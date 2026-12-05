# Step 1: Project Setup

## 1. Create a `cdylib` Crate

You can scaffold a minimal plugin crate in one command:

```sh
mocha init my-mocha-plugin --id acme.my-plugin
```

Or create it manually. Mocha loads external plugins as platform dynamic
libraries (`.dll`, `.so`, or `.dylib`) inside the target JVM process; configure
your crate with `crate-type = ["cdylib"]`:

```toml
[package]
name = "my-mocha-plugin"
version = "0.1.0"
edition = "2024"
# Optional: only needed if you generate patch/sample assets in `build.rs`.
# build = "build.rs"

[lib]
crate-type = ["cdylib"]

[dependencies]
mocha-bytecode = { path = "../../crates/mocha-bytecode" }
mocha-plugin-sdk = { path = "../../crates/mocha-plugin-sdk" }
serde = { version = "1", features = ["derive"] }
serde_json = "1"

# Optional: only needed when using `PluginPackageBuilder` in `build.rs`.
# [build-dependencies]
# mocha-bytecode = { path = "../../crates/mocha-bytecode" }
# serde_json = "1"
```

> [!NOTE]
> The plugin binary must match the target JVM's OS and CPU architecture
> (for example, x86_64 Windows DLL for a 64-bit Windows JDK).
>
> `build.rs` is **optional**. If you author `mocha.json` by hand and rely on
> dynamic native bridge synthesis, you do not need a `build.rs` at all. See
> [Step 5: Packaging & Verification](05-packaging-and-testing.md) for when and
> how to write `build.rs`.

## 2. Declare the Plugin Entry Point (`#[mocha_plugin]`)

Annotate your initialization function in `src/lib.rs` with `#[mocha_plugin(...)]`.
The macro generates the required ABI v1 C exports
(`mocha_plugin_descriptor_v1`, `mocha_plugin_init_v1`,
`mocha_plugin_shutdown_v1`) and catches panics before they can unwind across
FFI into the JVM:

```rust
use mocha_plugin_sdk::{NativeError, PluginContext, mocha_plugin};

#[mocha_plugin(
    id = "acme.my-plugin",
    engines = ["my-engine"],
    modules = ["my-plugin/info"],
    requires = ["other.plugin"],
)]
fn init(context: &PluginContext<'_>) -> Result<(), NativeError> {
    // Register native handlers, inject hooks, engines, and modules here.
    let _ = context;
    Ok(())
}
```

### `#[mocha_plugin]` Parameter Reference

| Parameter | Required | Type | What it does |
| --- | --- | --- | --- |
| `id` | **Yes** | `"string"` | Globally unique plugin identifier (e.g. `"acme.my-plugin"`). Must be non-empty; `mocha-agent` rejects duplicate plugin IDs. |
| `engines` | No (default `[]`) | `["id1", ...]` | Transformation engine IDs this plugin provides (referenced by `stage.engine` in `mocha.json`). Every ID listed here **must** be registered in `init` via `context.register_engine::<E>()` or `register_injects!`, otherwise loading fails. |
| `modules` | No (default `[]`) | `["id1", ...]` | Module provider IDs this plugin exposes to other plugins (resolved via `HostClient::resolve_module`). Every ID listed here **must** be registered in `init` via `context.register_module::<M>()`, otherwise loading fails. |
| `requires` | No (default `[]`) | `["plugin.id", ...]` | IDs of other plugins that must be loaded and initialized **before** this plugin. `mocha-agent` topologically sorts plugins by `requires` and rejects missing dependencies or cycles. |

> [!TIP]
> Returning `Err(NativeError)` from `init` aborts plugin loading, rolls back
> already-initialized plugins by calling their shutdown hooks, and surfaces the
> error message back to the CLI.

## 3. Build, Inspect, and Pass to Mocha

```sh
cargo build -p my-mocha-plugin
mocha plugin target/debug/my_mocha_plugin.dll
mocha -p target/debug/my_mocha_plugin.dll sniff
```

You can repeat `-p` / `--plugin <path>` (file or directory) or set
`MOCHA_PLUGINS` / `MOCHA_PLUGIN_PATH`.

Next: [Step 2: Native Handlers & `#[mocha_inject]`](02-native-and-inject.md).
