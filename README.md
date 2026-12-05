# Mocha

English | [简体中文](README.zh.md)

**A Rust-native JVM hot-patching and hybrid instrumentation toolchain for JDK 8–25.**

Mocha discovers live JVMs, injects versioned patch packages at startup or into
already-running processes, and lets you author JVM instrumentation across three
seamless tiers—from **zero-JNI pure JVM bytecode** to **safe Rust native
bridges**—without polluting the target JVM's classpath.

---

## Why Mocha

Traditional JVM instrumentation forces a trade-off: heavy Java-side frameworks
(ASM/Mixin jars injected into the target app, startup-only, ClassLoader
conflicts) or brittle hand-written JNI/JVMTI C code.

Mocha replaces both with a single Rust-powered runtime:

- **Zero classpath pollution.** Bytecode parsing, `StackMapTable` recomputation,
  and weaving happen inside Mocha's native JVMTI agent and `cdylib` plugins—no
  Guava, Gson, or ASM jars forced onto the target JVM.
- **Launch *and* live Attach.** Works via `-agentpath` at startup (including
  plugin-only startup with no patch directory) and via JVMTI
  `RetransformClasses` on already-running JVMs across **JDK 8, 17, 21, and 25**
  on Windows, Linux, and macOS.
- **Three-tier hybrid authoring.** Pick the exact performance model per hook—
  zero-JNI JIT-inlined bytecode on hot paths, inline `native!(...)` or full Rust
  bridges on cold paths, and `#[mocha_shared]` off-heap state for lock-free
  zero-JNI data sharing.
- **Dynamic native bridge synthesis.** Register `#[mocha_native]` handlers in
  Rust and Mocha synthesizes and binds the Java bridge class in memory at
  runtime—no hand-written Java stubs or `.chocolate` files required.
- **`mocha-jvm` standalone mode.** Use all of Mocha's Rust ↔ JVM syntax
  (`#[mocha_native]`, `#[mocha_shared]`, `#[mocha_jvm_class]`, `#[mocha_jvm_inject]`,
  `native!(...)`) completely **without `mocha-agent`** via `mocha_jni_onload!`
  and `JvmJarBuilder` (build standalone `.jar` + `.dll`/`.so` or offline
  AOT-patch existing JARs). See [`crates/mocha-jvm/README.md`](crates/mocha-jvm/README.md).
- **Reproducible, idempotent packages.** Every patch package is content-hashed;
  re-applying an active package is detected and reused automatically (or forced
  with `-f/--force`).

---

## Three Tiers of Instrumentation

### 1. Zero-JNI Rust → JVM Bytecode (`#[mocha_jvm]`, `#[mocha_jvm_class]`, `#[mocha_jvm_inject]`)

Write normal Rust control flow, math, `println!`, `#[mocha_java]` bindings, and
`#[mocha_shared]` reads—compiled at build time directly into verified JVM
bytecode (**0 JNI**, HotSpot C2 JIT inlined). Drop into Rust only on cold
branches with inline `native!(...)`:

```rust
use mocha_plugin_sdk::{mocha_jvm_class, mocha_jvm_inject};

#[mocha_jvm_class("acme/generated/MathHelper")]
mod math {
    pub fn double(x: i32) -> i32 { x * 2 }

    pub fn sum_doubled(n: i32) -> i32 {
        let mut acc = 0;
        let mut i = 0;
        while i < n {
            acc += double(i);
            i += 1;
        }
        acc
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
        native!({ eprintln!("[Rust] anomaly detected"); });
        let blocked: bool = native!(|damage| -> bool { damage > 5000 });
        if blocked {
            return 0;
        }
    }
    damage
}
```

### 2. Zero-JNI Pure-Java Mixin Engine (`plugins/mixin`)

Author `@Mixin`, `@Inject`, `@Redirect`, `@ModifyReturnValue`, and `@Overwrite`
in pure Java—parsed and woven in Rust, defined into the target class's own
`ClassLoader`, with automatic instance `this` passthrough and **full Attach
compatibility**:

```java
@Mixin("com/example/Counter")
public final class CounterMixin {
    @Inject(method = "add", descriptor = "(I)I", at = "head")
    public static void beforeAdd(Counter self, int delta) {
        System.out.println("adding " + delta + " to " + self.value);
    }

    @ModifyReturnValue(method = "label", descriptor = "()Ljava/lang/String;")
    public static String decorate(String original) {
        return "[patched] " + original;
    }
}
```

### 3. Safe Rust Native Handlers (`#[mocha_native]`, `#[mocha_inject]`, `#[mocha_shared]`)

Need Rust crates, OS APIs, or native compute? `mocha-plugin-sdk` derives JVM
descriptors, generates panic-safe `extern "system"` JNI thunks, maps
`Result::Err` to Java exceptions, passes `this: JvmObject` for instance hooks,
and synthesizes the Java bridge class dynamically at runtime:

```rust
use mocha_plugin_sdk::{
    JvmObject, NativeContext, NativeError, PluginContext,
    mocha_inject, mocha_native, mocha_plugin, register_injects, register_natives,
};

#[mocha_plugin(id = "acme.bridge", engines = ["acme-hooks"])]
fn init(context: &PluginContext<'_>) -> Result<(), NativeError> {
    register_natives!(context, hello, add)?;
    register_injects!(context, "acme-hooks", on_tick)?;
    Ok(())
}

#[mocha_native]
fn hello() -> String { "hello from rust".to_string() }

#[mocha_native]
fn add(left: i32, right: i32) -> i32 { left + right }

#[mocha_inject(class = "com/example/Entity", method = "tick", descriptor = "(F)V", at = "head")]
fn on_tick(ctx: &mut NativeContext, this: JvmObject, delta: f32) -> Result<(), NativeError> {
    let mut env = ctx.env()?;
    this.with_jobject(|obj| {
        let hp = env.get_field(obj, "health", "F")?.f()?;
        eprintln!("entity hp={hp}, delta={delta}");
        Ok(())
    })
}
```

---

## CLI & Core Capabilities

- **`mocha doctor`** — verify local `java` / `jps` / `jcmd`, `mocha_agent` library, and `MOCHA_PLUGINS` paths.
- **`mocha sniff [FILTER]`** — discover running JVMs (with optional keyword filter or `--pid` / `--json`), inspect JDK version, JDWP/JMX, Attach/JVMTI support, and active Mocha state.
- **`mocha check <PATCH>`** — validate `mocha.json`, class overlays, stages, and deterministic SHA-256 content hash.
- **`mocha apply <PID|keyword> <PATCH> [-f]`** — attach to a running JVM by PID or main-class keyword, with automatic idempotency or `-f/--force` reapply.
- **`mocha launch [PATCH] -- <java-args...>`** — start a JVM with `-agentpath` (patch is optional when `-p/--plugin` is given).
- **`mocha plugin <DLL|DIR>`** — inspect plugin descriptors (`id`, `abi`, `engines`, `modules`, `requires`) offline without starting a JVM.
- **`mocha init <DIR> [--id <ID>]`** — scaffold a minimal `cdylib` plugin crate.
- **Built-in Host Modules.** `mocha/query` (bounded JVMTI class/member metadata index) and `mocha/runtime` (agent state, process info, JVM properties, and env vars).

---

## Quick Start

```powershell
# 1. Build CLI, JVMTI agent, and the starter plugin template
$env:MOCHA_PLUGIN_TEMPLATE_OUT = '.\target\plugin-template-package'
cargo build -p mocha-cli -p mocha-agent -p mocha-plugin-template

# 2. Check environment and inspect the built plugin
.\target\debug\mocha.exe doctor
.\target\debug\mocha.exe plugin .\target\debug\mocha_plugin_template.dll

# 3. Validate the patch and launch a JVM with the agent + plugin
.\target\debug\mocha.exe check .\target\plugin-template-package\patch
.\target\debug\mocha.exe -p .\target\debug\mocha_plugin_template.dll `
  launch .\target\plugin-template-package\patch -- `
  -cp .\target\plugin-template-package\sample\classes mocha.template.Harness
```

Or scaffold a new plugin project directly:

```powershell
mocha init my-plugin --id acme.my-plugin
```

---

## Attach Capability Matrix

Attach-time patching targets an already-running JVM via JVMTI
`RetransformClasses`, so it can replace method bodies without altering class
schemas.

**Supported in both Launch and Attach:**
- Method-body weaving (`head`, `return`, `invoke`, `after-invoke`, `index`, `replace`, `overwrite`) with automatic branch/exception/debug relocation and `StackMapTable` recomputation.
- `plugins/mixin` (`@Inject`, `@Redirect`, `@ModifyReturnValue`, `@Overwrite`) defined into the target `ClassLoader`.
- `#[mocha_jvm]`, `#[mocha_jvm_class]`, `#[mocha_jvm_inject]` (including inline `native!(...)`), `#[mocha_native]`, `#[mocha_inject]`, `#[mocha_shared]`, and dynamic bridge class synthesis.
- `provision` stages defining new helper classes via `DefineClass`.
- `invoke-dynamic` and `lambda` referencing an existing `implementation` handle.

**Launch / class-load time only:**
- Schema-changing edits on an already-loaded class (adding/removing fields or methods, changing descriptors, superclasses, or interfaces).
- Inline `lambda` `body` synthesis (generates a synthetic method on the target class; use `implementation` or a provisioned helper for Attach).

---

## Documentation

- [Standalone Rust ↔ JVM Guide (`mocha-jvm`)](docs/jvm/README.md) — 4-step tutorial for standalone `.jar` + `JNI_OnLoad`, hybrid bytecode, and offline AOT JAR patching (no `mocha-agent`)
- [`mocha-jvm` Crate README](crates/mocha-jvm/README.md) & [`mocha-plugin-sdk` Crate README](crates/mocha-plugin-sdk/README.md)
- [Getting Started](docs/getting-started.md) — build, CLI commands, discovery, launch, and attach
- [Plugin Authoring Guide](docs/plugin/README.md) — 5-step tutorial (`#[mocha_native]`, `#[mocha_inject]`, `#[mocha_jvm_inject]`, `native!`, `#[mocha_shared]`, `Engine`, `Module`, `plugins/mixin`)
- [Architecture](docs/architecture.md) — workspace crates, layered agent DAG, execution paths, and versioned contracts
- [Patch Packages](docs/patch-packages.md) — `mocha.patch/v1` manifest, `provision` stages, and bytecode DSL
- [Plugins & Host ABI](docs/plugins.md) — plugin loading, C ABI v1, and built-in `mocha/query` & `mocha/runtime` modules
- [Backends](docs/backends.md) — discovery, native-agent startup/attach, stack-map recomputation, and JDWP
