# `mocha-jvm`

**Standalone Rust ↔ JVM hybrid authoring, zero-JNI bytecode compilation, safe JNI bindings, and `.jar` packaging — with zero dependency on `mocha-agent`.**

Use `mocha-jvm` whenever you want Mocha's Rust-to-JVM syntax to build:
- **Standard JNI libraries** (`.jar` + `.dll`/`.so`/`.dylib`, loaded via `System.loadLibrary` + `JNI_OnLoad`, zero hand-written Java stubs or `javac`).
- **Pure-JVM / hybrid `.jar` libraries** (hot paths compiled directly to verified JVM bytecode, cold paths dipping into Rust via inline `native!(...)` or `#[mocha_native]`, and lock-free `#[mocha_shared]` off-heap memory).
- **Offline AOT patched `.jar`s** (weave `#[mocha_jvm_inject]` / `#[mocha_inject]` directly into an existing `.jar` at build time so the output runs on any JVM without a JVMTI agent).

---

## 1. Safe Native JNI + Standalone `JNI_OnLoad`

```rust
use mocha_jvm::{mocha_jni_onload, mocha_native, register_natives};

#[mocha_native(class = "com/example/Bridge")]
fn hello() -> String {
    "hello from rust".to_string()
}

#[mocha_native(class = "com/example/Bridge")]
fn add(a: i32, b: i32) -> i32 {
    a + b
}

// Exports standard `JNI_OnLoad` and binds every handler via `RegisterNatives`.
mocha_jni_onload!(|reg| {
    register_natives!(reg, hello, add)?;
    Ok(())
});
```

---

## 2. Zero-JNI JVM Classes & Hybrid `native!(...)`

```rust
use mocha_jvm::{mocha_java, mocha_jvm_class, mocha_jvm_inject};

#[mocha_java("java/lang/Math")]
pub trait JMath {
    fn max(a: i32, b: i32) -> i32;
}

#[mocha_jvm_class("com/example/MathHelper")]
pub mod math {
    pub fn clamp_pos(x: i32) -> i32 {
        super::JMath::max(x, 0)
    }
}

#[mocha_jvm_inject(
    class = "com/example/Combat",
    method = "applyDamage",
    descriptor = "(I)I",
    at = "head",
)]
fn guard_damage(damage: i32) -> i32 {
    if damage > 1000 {
        let blocked: bool = native!(|damage| -> bool { damage > 5000 });
        if blocked {
            return 0;
        }
    }
    damage
}
```

---

## 3. Zero-JNI Off-Heap Shared State (`#[mocha_shared]`)

```rust
use mocha_jvm::mocha_shared;

#[mocha_shared(class = "com/example/TickState")]
pub struct TickState {
    pub enabled: bool,
    pub speed: f32,
}
```

Register inside `mocha_jni_onload!` with `TickState::register(reg)?;`, and emit
the companion JVM class with `TickState::class_builder_with_library("my_lib")`.

---

## 4. Packaging a `.jar` or Offline AOT Patching (`JvmJarBuilder`)

```rust
use mocha_jvm::{JvmJarBuilder, NativeManifest, inject_hooks, register_natives};

// Collect #[mocha_native] signatures for bridge class synthesis
let manifest = NativeManifest::new();
register_natives!(&manifest, hello, add)?;

// A) Build a brand-new standalone JAR
JvmJarBuilder::new()
    .add_native_manifest(&manifest, Some("my_lib"))?
    .add_class(math::class_builder())?
    .add_class(TickState::class_builder_with_library("my_lib"))?
    .write("target/my-lib.jar")?;

// B) Offline AOT-patch an existing JAR (no runtime agent required)
let hooks = inject_hooks!(guard_damage);
JvmJarBuilder::open("input.jar")?
    .apply_inject_hooks(&hooks, Some("my_lib"))?
    .write("target/output-patched.jar")?;
```

---

## Full Guide & Using the Same Code Inside a Mocha Agent Plugin

- For the full 4-step walkthrough (setup, hybrid bytecode, JAR packaging, offline AOT patching, and migration), see the [Standalone Rust ↔ JVM Guide](../../docs/jvm/README.md).
- Need runtime `-agentpath` startup or live JVMTI Attach? Keep your exact same
  `#[mocha_native]`, `#[mocha_shared]`, `#[mocha_jvm_class]`, `#[mocha_inject]`,
  and `#[mocha_jvm_inject]` code and depend on [`mocha-plugin-sdk`](../mocha-plugin-sdk/README.md).
