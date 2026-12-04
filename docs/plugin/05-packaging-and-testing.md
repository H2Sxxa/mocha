# Step 5: Packaging & Verification

## 1. Generate Package Assets in `build.rs`

Use `mocha_bytecode::PluginPackageBuilder` to generate `plugin.json`, `patch/`,
and optional compiled Java sample classes from `build.rs`:

```rust
use std::error::Error;
use mocha_bytecode::{PatchBuilder, PatchStage, PluginPackageBuilder};
use serde_json::json;

fn main() -> Result<(), Box<dyn Error>> {
    let patch = PatchBuilder::new("my-plugin-patch").stage(
        PatchStage::new("banner", "banner")
            .order(100)
            .entry("banner.json")
            .target("com/example/Service"),
    );

    PluginPackageBuilder::new("acme.my-plugin", env!("CARGO_PKG_VERSION"), "my_mocha_plugin")
        .out_dir_env("MY_PLUGIN_OUT")
        .patch(patch)
        .patch_json_asset(
            "banner.json",
            &json!({
                "method": "message",
                "descriptor": "()Ljava/lang/String;",
                "message": "patched!",
            }),
        )?
        .build()?;
    Ok(())
}
```

> [!NOTE]
> Cargo runs `build.rs` before linking the final `cdylib`. Copy the built
> library (`target/release/<lib>.dll`/`.so`/`.dylib`) next to `plugin.json` in
> your release workflow.

## 2. Validate the Patch Package

```sh
mocha check path/to/package/patch
```

`mocha check` validates `mocha.json`, checks stage ordering and entries, and
prints the deterministic package content hash.

## 3. Verify Launch and Attach

### Launch mode (startup `-agentpath`)

```sh
mocha \
  --agent-lib target/debug/mocha_agent.dll \
  --plugin target/debug/my_mocha_plugin.dll \
  launch --patch path/to/package/patch -- \
  -cp path/to/classes com.example.Main
```

### Attach mode (live JVM `RetransformClasses`)

```sh
mocha \
  --agent-lib target/debug/mocha_agent.dll \
  --plugin target/debug/my_mocha_plugin.dll \
  apply --pid <PID> --patch path/to/package/patch --backend native-agent
```

## 4. Release Checklist

- Verify `cargo clippy -p <your-plugin> -- -D warnings` is clean.
- Test both `launch` and `apply` (attach), including re-applying the patch to
  verify idempotency.
- Test on the lowest and highest target JDKs (Mocha supports JDK 8+).
- Copy the release `cdylib` built with `panic = "unwind"` alongside
  `plugin.json` and `patch/`.
