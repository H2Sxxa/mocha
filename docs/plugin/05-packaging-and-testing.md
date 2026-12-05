# Step 5: Packaging & Verification

## 1. When Do You Need `build.rs`?

- **No `build.rs` needed** if you maintain `mocha.json` by hand and rely on
  `mocha-agent`'s dynamic native bridge synthesis (or `plugins/mixin`).
- **Use `build.rs`** when you want `cargo build` to automatically generate a
  complete distributable folder (`plugin.json`, `patch/`, engine config assets,
  and optionally compiled Java sample classes).

Add `[build-dependencies]` to `Cargo.toml`:

```toml
[package]
build = "build.rs"

[build-dependencies]
mocha-bytecode = { path = "../../crates/mocha-bytecode" }
serde_json = "1"
```

## 2. Writing `build.rs` with `PluginPackageBuilder`

`mocha_bytecode::PluginPackageBuilder` handles `CARGO_MANIFEST_DIR` / `OUT_DIR`
resolution, `cargo:rerun-if-*` directives, directory resets, `mocha.json` +
asset writing, `plugin.json`, and optional `javac` sample compilation:

```rust
use std::error::Error;

use mocha_bytecode::{PatchBuilder, PatchStage, PluginPackageBuilder};
use serde_json::json;

fn main() -> Result<(), Box<dyn Error>> {
    // 1. Describe the patch stages written into `patch/mocha.json`.
    let patch = PatchBuilder::new("my-plugin-patch").stage(
        PatchStage::new("banner", "banner")
            .order(100)
            .entry("banner.json")
            .target("com/example/Service"),
    );

    // 2. Materialize `plugin.json` and `patch/` into `$MY_PLUGIN_OUT` (or `$OUT_DIR/package`).
    PluginPackageBuilder::new(
        "acme.my-plugin",         // plugin id (matches #[mocha_plugin(id = ...)])
        env!("CARGO_PKG_VERSION"),
        "my_mocha_plugin",        // library stem without lib/dll/so/dylib prefix/suffix
    )
    .out_dir_env("MY_PLUGIN_OUT")
    .export_package_dir_env("MY_PLUGIN_PACKAGE")
    .patch(patch)
    .patch_json_asset(
        "banner.json",
        &json!({
            "method": "message",
            "descriptor": "()Ljava/lang/String;",
            "message": "patched!",
        }),
    )?
    // Optional: compile Java sample classes (only needed for a runnable demo harness):
    // .sample_java(&["java/demo/Host.java", "java/demo/Harness.java"], &[compile_stub])
    .build()?;

    Ok(())
}
```

See [examples/plugin-template/build.rs](../../examples/plugin-template/build.rs)
for a complete working example.

> [!NOTE]
> Cargo runs `build.rs` before linking the final `cdylib`. Copy the built
> library (`target/release/<lib>.dll`/`.so`/`.dylib`) next to `plugin.json` in
> your release workflow.

## 3. Validate the Patch & Inspect the Plugin

```sh
mocha check path/to/package/patch
mocha plugin target/debug/my_mocha_plugin.dll
```

`mocha check` validates `mocha.json`, checks stage ordering and entries, and
prints the deterministic package content hash. `mocha plugin` verifies the
exported `mocha_plugin_descriptor_v1` offline without starting a JVM.

## 4. Verify Launch and Attach

### Launch mode (startup `-agentpath`)

```sh
mocha -p target/debug/my_mocha_plugin.dll \
  launch path/to/package/patch -- \
  -cp path/to/classes com.example.Main
```

### Attach mode (live JVM `RetransformClasses`)

```sh
mocha -p target/debug/my_mocha_plugin.dll \
  apply <PID|keyword> path/to/package/patch --backend native-agent
```

## 5. Release Checklist

- Verify `cargo clippy -p <your-plugin> -- -D warnings` is clean.
- Test both `launch` and `apply` (attach), including re-applying the patch to
  verify idempotency.
- Test on the lowest and highest target JDKs (Mocha supports JDK 8+).
- Copy the release `cdylib` built with `panic = "unwind"` alongside
  `plugin.json` and `patch/`.
