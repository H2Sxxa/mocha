# Mocha

English | [简体中文](README.zh.md)

**Write JVM bytecode and native Rust in one file — ship as a standalone `.jar` or hot-patch live JVMs (JDK 8–25).**

Mocha lets you author **zero-JNI JVM bytecode** and **safe native Rust** in the
same `.rs` file—and ship it either as a **standalone, self-contained `.jar`**
(`mocha-jvm` + `mocha pack`, zero `javac`, zero agent) or as a **runtime
launch/attach hot-patch** (`mocha-agent` + `mocha-plugin-sdk`, zero classpath
pollution).

---

## Two Ways to Use Mocha

| Mode | Crate & Tool | Runtime Requirement | Best For |
| --- | --- | --- | --- |
| **Standalone Hybrid `.jar`** | `mocha-jvm` + `mocha pack` | Standard `java` only (no agent) | Minecraft/NeoForge/Bukkit mods, standalone JNI/hybrid libraries, offline AOT JAR patching |
| **Dynamic Launch & Live Attach** | `mocha-plugin-sdk` + `mocha-agent` | `-agentpath` or live JVMTI Attach | Hot-patching running JVMs, runtime `ClassFileLoadHook`, `plugins/mixin`, `mocha/query` / `mocha/runtime` |

Both modes share the **exact same Rust ↔ JVM authoring macros**—zero business
logic rewrites when moving between standalone `.jar` and live `mocha-agent`.

---

## Why Mocha

- **Compile-time Rust → JVM bytecode.** Write normal Rust (`struct`, `impl`, `fn`,
  `if`/`while`/`loop`, `pub fn new() -> Self`, `&self`, direct typed field and
  method access, `const`, `JvmStatic<T>`, `extends`, `implements`,
  `#[mocha_annotation]`, `#[mocha_bind]`) compiled directly into verified JVM `.class` bytecode
  (**0 JNI**, HotSpot C2 JIT inlined).
- **Automatic zero-JNI Panama FFM (`critical(true)`) with seamless JNI fallback.**
  Infallible `#[mocha_native]` functions taking scalars and primitive slices
  (`&[T]` / `&mut [T]`) automatically probe Panama FFM (`Linker.Option.critical(true)`)
  on **Java 22+** for zero-copy, zero-JNI `MethodHandle` dispatch (C2 constant-folded),
  and silently fall back to `GetPrimitiveArrayCritical` JNI on **Java 8–21** or
  restricted runtimes—zero downstream config required.
- **One-line native escape hatch.** Drop into full Rust with inline `mocha_jvm::native!(...)`
  or `#[mocha_native]`, and share lock-free off-heap memory at **0 JNI / 0 GC**
  via `#[mocha_shared]` (`DirectByteBuffer`).
- **Zero-boilerplate packaging (`mocha pack`).** Add `mocha_jvm::export!()`
  and `[package.metadata.mocha]` in `Cargo.toml`—Mocha auto-discovers every
  class, shared state, and native handler, embeds multi-platform native libs
  with a built-in self-extracting `NativeLoader`, and skips native bundling
  automatically for pure-JVM crates.
- **Launch *and* live Attach with zero classpath pollution.** `mocha-agent`
  parses, recomputes `StackMapTable`, synthesizes native bridges, and weaves
  bytecode natively inside JVMTI across **JDK 8, 17, 21, and 25** on Windows,
  Linux, and macOS.

---

## Showcase: Standalone NeoForge Hybrid Mod (Zero `javac`, Zero Agent)

See [`examples/neoforge-mod`](examples/neoforge-mod/README.md) for the complete
runnable crate:

```rust
use mocha_jvm::{
    mocha_annotation, mocha_bind, mocha_class, mocha_class_impl, mocha_native, mocha_shared,
};

mocha_jvm::export!(); // Auto-exports JNI_OnLoad + mocha pack metadata

#[mocha_annotation("net/neoforged/fml/common/Mod")]
pub struct Mod(pub &'static str);

#[mocha_annotation("net/neoforged/fml/common/EventBusSubscriber")]
pub struct EventBusSubscriber { pub modid: &'static str }

#[mocha_annotation("net/neoforged/bus/api/SubscribeEvent")]
pub struct SubscribeEvent;

#[mocha_bind("net/neoforged/neoforge/event/tick/ServerTickEvent$Post")]
pub trait ServerTickEventPost {}

#[mocha_class("dev/mocha/demo/MochaDemoMod")]
#[annotate(Mod("mocha_demo"))]
pub struct MochaDemoMod;

#[mocha_class_impl]
impl MochaDemoMod {
    pub fn new() -> Self {
        on_mod_init();
        Self
    }
}

#[mocha_shared(class = "dev/mocha/demo/ModConfig")]
pub struct ModConfig {
    pub enabled: bool,
    pub tick_count: i64,
}

#[mocha_native(class = "dev/mocha/demo/NativeBridge")]
pub fn on_mod_init() { ModConfig::set_enabled(true); }

#[mocha_native(class = "dev/mocha/demo/NativeBridge")]
pub fn on_milestone_tick(tick: i64) { eprintln!("milestone tick: {tick}"); }

#[mocha_class("dev/mocha/demo/ModEvents")]
#[annotate(EventBusSubscriber { modid: "mocha_demo" })]
pub struct ModEvents;

#[mocha_class_impl]
impl ModEvents {
    #[annotate(SubscribeEvent)]
    pub fn on_server_tick(_event: ServerTickEventPost) {
        if ModConfig::enabled() {
            let next: i64 = ModConfig::tick_count() + 1i64;
            ModConfig::set_tick_count(next);
            if next % 1000i64 == 0i64 {
                on_milestone_tick(next);
            }
        }
    }
}
```

Package into a single self-extracting `.jar`:

```powershell
mocha pack examples/neoforge-mod --release
```

---

## Three Tiers of Instrumentation

1. **Zero-JNI Rust → JVM Bytecode (`#[mocha_class]`, `#[mocha_class_impl]`, `#[mocha_fn]`, `#[mocha_jvm_inject]`, `mocha_jvm::native!`)**
   - Supports `extends = Base`, `implements = [Interface]`, `pub fn new(...) -> Self`,
     `&self` instance methods, typed cross-class field/method calls, `const`,
     `JvmStatic<T>`, `#[rename("...")]`, `#[mocha_annotation]` / `#[annotate(...)]`,
     `#[mocha_bind]` bytecode + cached runtime JNI bindings, `#[mocha_shared]` off-heap state, and inline
     `mocha_jvm::native!(|x| -> bool { ... })` cold-path blocks.
2. **Zero-JNI Pure-Java Mixin Engine (`plugins/mixin`)**
   - `@Mixin`, `@Inject`, `@Redirect`, `@ModifyReturnValue`, and `@Overwrite`
     parsed and woven in Rust, defined into the target `ClassLoader`, with full
     Launch & Attach support.
3. **Safe Rust Native Handlers (`#[mocha_native]`, `#[mocha_inject]`)**
   - Automatic JVM descriptor derivation (including `Vec<u8>` / `[B` and
     `this: JvmObject`), panic-safe JNI thunks, `Result::Err` → Java exceptions,
     and dynamic bridge class synthesis.

---

## CLI Commands

- **`mocha pack [DIR] [--release] [--native <os-arch>=<path>]`** — build a `mocha-jvm` `cdylib` and package a standalone `.jar` from `[package.metadata.mocha]`.
- **`mocha bindgen <INPUTS>... [-o <DIR|FILE.rs>] [--crate-name <NAME>] [--filter <PREFIX>]`** — generate strongly-typed, proc-macro-free Rust bindings from one or more `.jar` / `.class` inputs.
- **`mocha doctor`** — check local `java` / `jps` / `jcmd`, `mocha_agent`, and `MOCHA_PLUGINS`.
- **`mocha sniff [FILTER]`** — discover running JVMs (supports keyword filter, `--pid`, `--json`).
- **`mocha check <PATCH>`** — validate `mocha.json`, class overlays, stages, and SHA-256 hash.
- **`mocha apply <PID|keyword> <PATCH> [-f]`** — hot-patch a running JVM via JVMTI Attach (idempotent, or `-f/--force`).
- **`mocha launch [PATCH] -- <java-args...>`** — start a JVM with `-agentpath` (patch optional when `-p/--plugin` is given).
- **`mocha plugin <DLL|DIR>`** — inspect plugin descriptors offline without starting a JVM.
- **`mocha init <DIR> [--id <ID>]`** — scaffold a minimal plugin crate.

---

## Quick Start

```powershell
# Build CLI, JVMTI agent, and examples
cargo build -p mocha-cli -p mocha-agent

# A) Pack the standalone NeoForge hybrid mod into a single self-extracting JAR
.\target\debug\mocha.exe pack examples\neoforge-mod

# B) Or check your local JVM environment and discover running JVMs
.\target\debug\mocha.exe doctor
.\target\debug\mocha.exe sniff
```

---

## Documentation

- [Installing from Git](docs/installation.md) — install `mocha` CLI and add `mocha-jvm` / `mocha-plugin-sdk` / `mocha-bytecode` via Git dependencies
- [Standalone Rust ↔ JVM Guide (`mocha-jvm`)](docs/jvm/README.md) — 5-step guide for `mocha_jvm::export!()`, `mocha pack`, `#[mocha_annotation]`, `extends`/`implements`, `.java` interop, and offline AOT JAR patching
- [Plugin Authoring Guide (`mocha-plugin-sdk`)](docs/plugin/README.md) — 5-step guide for `mocha-agent` plugins, `Engine`, `Module`, and `plugins/mixin`
- [NeoForge Hybrid Mod Example](examples/neoforge-mod/README.md) — complete zero-`javac` NeoForge 1.21+ mod
- [Getting Started](docs/getting-started.md) — build, CLI commands, discovery, launch, and attach
- [Architecture](docs/architecture.md) — workspace crates, layered agent DAG, execution paths, and versioned contracts
- [Patch Packages Guide](docs/patch/README.md) — 3-step guide for `mocha.patch/v1`, `.chocolate` files, `PatchBuilder` / `PluginPackageBuilder`, and the `native` bytecode DSL
- [Generated Java Bindings (`mocha bindgen`)](docs/bindgen.md) — generate strongly-typed, proc-macro-free Rust bindings and standalone binding crates from one or more `.jar` / `.class` inputs
- [Cookbook](docs/cookbook/README.md) — focused recipes for Access Widening, `QueryClient` / `RuntimeClient`, and `plugins/mixin`
- [Plugins & Host ABI](docs/plugins.md) — plugin loading, C ABI v1, and built-in `mocha/query` & `mocha/runtime` modules
- [Backends](docs/backends.md) — discovery, native-agent startup/attach, stack-map recomputation, and JDWP
- Crate READMEs: [`mocha-jvm`](crates/mocha-jvm/README.md) | [`mocha-plugin-sdk`](crates/mocha-plugin-sdk/README.md)
