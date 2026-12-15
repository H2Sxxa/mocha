# Step 3: `mocha pack`, Multi-Platform Fat JARs & Offline AOT Injection

## 1. One-Command Packaging (`mocha pack`)

With `mocha_jvm::export!()` in `src/lib.rs` and `[package.metadata.mocha]` in
`Cargo.toml`, pack your crate with a single command:

```powershell
mocha pack --release
```

`mocha pack` automatically:
1. Builds the `cdylib` via `cargo build --lib`.
2. Calls `mocha_pack_jar_v1` to synthesize every `#[mocha_class]`,
   `#[mocha_class_impl]`, `#[mocha_fn]`, `#[mocha_shared]`, and
   `#[mocha_native]` bridge class.
3. Merges `[package.metadata.mocha].resources` (e.g.
   `META-INF/neoforge.mods.toml`, `pack.mcmeta`).
4. When `bundle_native = true` and the crate has native methods, embeds the
   native binary at `META-INF/natives/<os>-<arch>/<lib>` together with a
   self-extracting `NativeLoader` class so `java -cp out.jar ...` works with
   **no `-Djava.library.path`**.
5. For pure-JVM crates with no native methods, skips native bundling
   automatically and emits a platform-independent `.jar`.

### Multi-Platform Fat JARs

Merge pre-built native libraries from other platforms (e.g. a CI matrix) into
the same Fat JAR with repeatable `--native <os>-<arch>=<path>`:

```sh
mocha pack --release \
  --native linux-x86_64=artifacts/libmy_hybrid.so \
  --native macos-aarch64=artifacts/libmy_hybrid.dylib
```

See [`examples/neoforge-mod`](../../examples/neoforge-mod/README.md) for a
complete working project.

## 2. Offline AOT Injection into an Existing `.jar`

You can also weave `#[mocha_jvm_inject]` (including inline `mocha_jvm::native!(...)`
blocks) and `#[mocha_inject]` (including `this: JvmObject`) directly into an
existing `.jar` at build time via `JvmJarBuilder::open(...).apply_inject_hooks(...)`:

```rust
use mocha_jvm::{JvmJarBuilder, inject_hooks, mocha_jvm_inject};

#[mocha_jvm_inject(
    class = "com/app/Combat",
    method = "applyDamage",
    descriptor = "(I)I",
    at = "overwrite",
)]
pub fn guard_damage(damage: i32) -> i32 {
    if damage > 1000 {
        let blocked: bool = mocha_jvm::native!(|damage| -> bool { damage > 5000 });
        if blocked {
            return 0;
        }
    }
    damage
}

pub fn patch_app_jar() -> Result<(), Box<dyn std::error::Error>> {
    let hooks = inject_hooks!(guard_damage);
    JvmJarBuilder::open("app.jar")?
        .apply_inject_hooks(&hooks, Some("my_hybrid"))?
        .write("target/app-patched.jar")?;
    Ok(())
}
```

Or pass raw class bytes from a Java loader (`IClassTransformer` /
`ClassFileTransformer`) at runtime using `Vec<u8>` (`[B`) +
`apply_inject_hooks_to_bytes`:

```rust
#[mocha_native(class = "demo/TransformerBridge")]
pub fn transform(class_bytes: Vec<u8>) -> Result<Vec<u8>, mocha_jvm::NativeError> {
    let hooks = mocha_jvm::collect_all_inject_hooks();
    mocha_jvm::apply_inject_hooks_to_bytes(&class_bytes, &hooks)
        .map(|updated| updated.unwrap_or(class_bytes))
        .map_err(mocha_jvm::NativeError::runtime)
}
```

Next: [Step 4: Mixing Rust with Existing `.java` Sources](04-java-interop.md).
