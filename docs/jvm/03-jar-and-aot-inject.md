# Step 3: JAR Packaging & Offline AOT Injection

## 1. Packaging a Standalone `.jar` (`JvmJarBuilder`)

Add a small binary target (e.g. `src/bin/build_jar.rs`) that packages your
bridge classes, `#[mocha_jvm_class]` classes, and `#[mocha_shared]` classes
into a standard `.jar` — no `javac` or `jar` command needed:

```rust
use mocha_jvm::JvmJarBuilder;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let manifest = my_hybrid::collect_natives();

    JvmJarBuilder::new()
        // Synthesizes demo/Bridge.class with static { System.loadLibrary("my_hybrid"); }
        .add_native_manifest(&manifest, Some("my_hybrid"))?
        .add_class(my_hybrid::fast_math::class_builder())?
        .add_class(my_hybrid::Config::class_builder_with_library("my_hybrid"))?
        .write("target/my-hybrid.jar")?;

    Ok(())
}
```

Build and run with standard `java`:

```powershell
cargo build --release --lib
cargo run --bin build_jar

java -Djava.library.path=target/release -cp "target/my-hybrid.jar;app.jar" com.app.Main
```

> [!TIP]
> If you only need a **compile-time API stub `.jar`** for Java/Kotlin IDE
> autocomplete (`compileOnly`), pass `None` instead of `Some("my_hybrid")` to
> `add_native_manifest`.

## 2. Offline AOT Injection into an Existing `.jar`

You can also weave `#[mocha_jvm_inject]` (including inline `native!(...)`
blocks) and `#[mocha_inject]` (including `this: JvmObject`) directly into an
existing `.jar` at build time — producing a patched `.jar` that runs with **no
JVMTI agent at runtime**:

```rust
// In src/lib.rs:
use mocha_jvm::{mocha_jni_onload, mocha_jvm_inject, inject_hooks, register_inject_natives};

#[mocha_jvm_inject(
    class = "com/app/Combat",
    method = "applyDamage",
    descriptor = "(I)I",
    at = "head",
)]
pub fn guard_damage(damage: i32) -> i32 {
    if damage > 1000 {
        let blocked: bool = native!(|damage| -> bool { damage > 5000 });
        if blocked {
            return 0;
        }
    }
    damage
}

mocha_jni_onload!(|reg| {
    let hooks = inject_hooks!(guard_damage);
    register_inject_natives(reg, &hooks)?;
    Ok(())
});
```

Then patch the JAR offline in `src/bin/build_jar.rs`:

```rust
use mocha_jvm::{JvmJarBuilder, inject_hooks};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let hooks = inject_hooks!(my_hybrid::guard_damage);

    JvmJarBuilder::open("app.jar")?
        .apply_inject_hooks(&hooks, Some("my_hybrid"))?
        .write("target/app-patched.jar")?;

    Ok(())
}
```

`apply_inject_hooks` automatically:
1. Weaves every matching `#[mocha_jvm_inject]` / `#[mocha_inject]` hook into
   the target `.class` entries (relocating branches, exception tables, and
   recomputing `StackMapTable`).
2. Synthesizes any required native bridge `.class` files (for `#[mocha_inject]`
   or inline `native!(...)` blocks) with `System.loadLibrary("my_hybrid")` and
   adds them into the output JAR.

> [!NOTE]
> `JvmJarBuilder::open` currently reads uncompressed (ZIP Store) `.jar`
> archives (e.g., produced by `JvmJarBuilder` or `jar cf0`).

Next: [Step 4: Migrating to Mocha Agent](04-migrating-to-agent.md).
