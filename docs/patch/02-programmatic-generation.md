# Step 2: Programmatic Generation & Where Code Lives

In real projects you rarely write `mocha.json`, `provision.json`, or
`.chocolate` files by hand. `mocha-bytecode` provides two builders—
`PatchBuilder` and `PluginPackageBuilder`—to generate validated patch
directories directly from Rust.

## 1. Where Should the Patch-Generation Code Live?

Because Cargo compiles **`build.rs` before `src/lib.rs`**, the right place for
your patch generator depends on whether it needs to reference items defined in
`src/lib.rs` (like `#[mocha_class]` or `#[mocha_shared]`):

| Where to Put It | Builder | Can Call `src/lib.rs` Macros? | Best For |
| --- | --- | --- | --- |
| **`build.rs`** | `PluginPackageBuilder` | **No** (`build.rs` runs before `src/lib.rs`) | Plugin crates where patch metadata / JSON configs / standalone `ClassBuilder`s are self-contained (like `examples/plugin-template`). |
| **`src/bin/emit_patch.rs`** (or workspace **`xtask`**) | `PatchBuilder` | **Yes** (`bin` compiles after `lib`, requires `crate-type = ["cdylib", "rlib"]`) | Plugins that provision `#[mocha_class]` or `#[mocha_shared]` classes defined in `src/lib.rs` without duplicating definitions. |
| **Standalone Rust CLI / CI script** | `PatchBuilder` | N/A | Generating data-driven or config-driven patches in CI without a custom plugin. |

---

## 2. Option A: `src/bin/emit_patch.rs` (Reusing `src/lib.rs` Macros — Recommended for `#[mocha_shared]` / `#[mocha_class]`)

Configure your plugin crate with `crate-type = ["cdylib", "rlib"]`:

```toml
[lib]
crate-type = ["cdylib", "rlib"]

[dependencies]
mocha-bytecode = { path = "../mocha/crates/mocha-bytecode" }
mocha-plugin-sdk = { path = "../mocha/crates/mocha-plugin-sdk" }
```

In `src/lib.rs`, define your `#[mocha_shared]`, `#[mocha_class]`, and
`#[mocha_jvm_inject]` hooks:

```rust
use mocha_plugin_sdk::{
    NativeError, PluginContext, mocha_class, mocha_class_impl, mocha_jvm_inject, mocha_plugin,
    mocha_shared, register_injects,
};

#[mocha_shared(class = "demo/TickState")]
pub struct TickState {
    pub enabled: bool,
    pub speed: f32,
}

#[mocha_class("demo/MathHelper")]
pub struct MathHelper;

#[mocha_class_impl]
impl MathHelper {
    pub fn double(x: i32) -> i32 { x * 2 }
}

#[mocha_jvm_inject(class = "com/app/Game", method = "tick", descriptor = "()V", at = "head")]
pub fn on_tick() {
    if TickState::enabled() {
        let _: i32 = MathHelper::double(1);
    }
}

#[mocha_plugin(id = "demo.game", engines = ["demo-hooks"])]
fn init(ctx: &PluginContext<'_>) -> Result<(), NativeError> {
    TickState::register(ctx)?;
    register_injects!(ctx, "demo-hooks", on_tick)?;
    Ok(())
}
```

Then in `src/bin/emit_patch.rs`, call `PatchBuilder` using the exact same
`class_builder()` definitions from `src/lib.rs`:

```rust
use mocha_bytecode::{PatchBuilder, PatchStage};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    PatchBuilder::new("demo-game-patch")
        // Automatically writes `provision.json` + `classes/demo/TickState.chocolate`
        // + `classes/demo/MathHelper.chocolate` + `natives` metadata for TickState.__mocha_bind:
        .provision("com/app/Main", my_plugin::TickState::class_builder())
        .provision("com/app/Main", my_plugin::MathHelper::class_builder())
        // Registers the runtime engine stage in `mocha.json`:
        .stage(
            PatchStage::new("hooks", "demo-hooks")
                .order(100)
                .target("com/app/Game"),
        )
        .write("target/demo-patch")?;

    Ok(())
}
```

Run it and validate with `mocha check`:

```sh
cargo build --release --lib
cargo run --bin emit_patch
mocha check target/demo-patch
```

---

## 3. Option B: `build.rs` with `PluginPackageBuilder` (Zero Extra Binaries)

When your patch only needs `mocha.json`, engine JSON assets, or standalone
`ClassBuilder`s (no `src/lib.rs` macro reuse), put it directly in `build.rs` so
every `cargo build` refreshes the package automatically:

```rust
// build.rs
use std::error::Error;
use mocha_bytecode::{PatchBuilder, PatchStage, PluginPackageBuilder};
use serde_json::json;

fn main() -> Result<(), Box<dyn Error>> {
    let patch = PatchBuilder::new("banner-patch").stage(
        PatchStage::new("banner", "banner")
            .order(100)
            .entry("banner.json")
            .target("com/example/Service"),
    );

    PluginPackageBuilder::new("demo.banner", env!("CARGO_PKG_VERSION"), "my_banner_plugin")
        .out_dir_env("MY_PLUGIN_OUT")
        .patch(patch)
        .patch_json_asset("banner.json", &json!({ "message": "patched!" }))?
        .build()?;
    Ok(())
}
```

See [examples/plugin-template/build.rs](../../examples/plugin-template/build.rs)
for a complete working reference.

> [!NOTE]
> Use `PatchBuilder::provision_bootstrap(class)` instead of `.provision(host, class)`
> when you want the `.chocolate` class defined into the JVM bootstrap
> `ClassLoader` rather than a specific host class's loader.

Next: [Step 3: Engine Stages & Built-in `native` Bytecode DSL](03-engines-and-dsl.md).
