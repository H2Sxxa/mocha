# `mocha-jvm`

**Standalone Rust ↔ JVM hybrid authoring, zero-JNI bytecode compilation, safe JNI bindings, and self-contained `.jar` toolkit — with zero dependency on `mocha-agent`.**

Use `mocha-jvm` + `mocha pack` to build:
- **Zero-`javac` hybrid `.jar`s & mods** (NeoForge / Forge / Fabric / Bukkit / desktop Java) with `#[mocha_class]` + `#[mocha_class_impl]` (`extends`, `implements`, `pub fn new() -> Self`, `&self`, typed cross-class field/method access, `const`, `JvmStatic<T>`, `#[rename("...")]`), `#[mocha_bind]` (bytecode emitters + `OnceLock`-cached runtime JNI accessors), typed `#[mocha_annotation]` + `#[annotate(...)]`, lock-free `#[mocha_shared]` off-heap state, and `#[mocha_native]` Rust functions.
- **Automatic zero-JNI Panama FFM (`critical(true)`) on Java 22+** — infallible `#[mocha_native]` functions taking scalars and zero-copy primitive slices (`&[T]` / `&mut [T]`) auto-probe `Linker.Option.critical(true)` via an isolated `FfmBinder` helper class and silently fall back to `GetPrimitiveArrayCritical` JNI on Java 8–21 (zero `NoClassDefFoundError`, zero downstream flags).
- **Single-file self-extracting Fat JARs** (built-in `NativeLoader` automatically extracts `/META-INF/natives/<os>-<arch>/<lib>`, and pure-JVM crates automatically omit native bundling).
- **Offline AOT patched `.jar`s** (weave `#[mocha_jvm_inject]` / `#[mocha_inject]` directly into an existing `.jar` at build time so the output runs on any JVM with no agent).

---

## 1. Configure `Cargo.toml`

```toml
[lib]
crate-type = ["cdylib"]

[package.metadata.mocha]
resources = "resources"   # e.g. META-INF/neoforge.mods.toml, pack.mcmeta
bundle_native = true      # embeds .dll/.so/.dylib + self-extracting NativeLoader
```

---

## 2. Write Hybrid Rust + JVM Code (`src/lib.rs`)

No manual `register_natives!`, `JNI_OnLoad`, `build.rs`, or `bin` needed—one
line `mocha_jvm::export!()` auto-discovers every annotated item in your crate:

```rust
use mocha_jvm::{
    mocha_annotation, mocha_bind, mocha_class, mocha_class_impl, mocha_native, mocha_shared,
};

mocha_jvm::export!();

#[mocha_bind(interface = "java/lang/Runnable")]
pub trait JRunnable {
    fn run(&self);
}

#[mocha_annotation("com/example/EntryPoint")]
pub struct EntryPoint(pub &'static str);

#[mocha_shared(class = "demo/Config")]
pub struct Config {
    pub enabled: bool,
    pub speed: f32,
}

#[mocha_native(class = "demo/Bridge")]
pub fn log_from_rust(msg: String) {
    eprintln!("[Rust] {msg}");
}

#[mocha_class("demo/MyTask", implements = [JRunnable])]
#[annotate(EntryPoint("demo"))]
pub struct MyTask;

#[mocha_class_impl]
impl MyTask {
    pub fn new() -> Self {
        Self
    }

    pub fn run(&self) {
        if Config::enabled() {
            log_from_rust("hello from JVM bytecode");
        }
    }
}
```

---

## 3. Pack with One Command

```powershell
# Builds cdylib, synthesizes all .class files, merges resources/,
# bundles native binary + NativeLoader, and writes the final .jar:
mocha pack --release

# Multi-platform Fat JAR (e.g. from CI matrix artifacts):
mocha pack --release --native linux-x86_64=libmy_mod.so --native macos-aarch64=libmy_mod.dylib
```

See [`examples/neoforge-mod`](../../examples/neoforge-mod/README.md) for a
complete runnable NeoForge 1.21+ hybrid mod.

---

## Full Guide & Migrating to Mocha Agent

- Full 5-step walkthrough (including `.java` / Gradle interop): [Standalone Rust ↔ JVM Guide](../../docs/jvm/README.md).
- Need runtime `-agentpath` startup or live JVMTI Attach? Keep your exact same
  `#[mocha_native]`, `#[mocha_shared]`, `#[mocha_class]`, `#[mocha_class_impl]`, `#[mocha_fn]`,
  `#[mocha_bind]`, `#[mocha_inject]`,
  and `#[mocha_jvm_inject]` code and depend on [`mocha-plugin-sdk`](../mocha-plugin-sdk/README.md).
