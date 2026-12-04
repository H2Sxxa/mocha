# Mocha

English | [简体中文](README.zh.md)

**A Rust-native JVM hot-patching and hybrid instrumentation toolchain for JDK 8–25.**

Mocha discovers live JVMs, injects versioned patch packages at startup or into
already-running processes, and lets you author JVM instrumentation across three
seamless tiers—from **zero-JNI pure JVM bytecode** to **safe Rust native
bridges**—without polluting the target JVM's classpath.

---

## Why Mocha

Traditional JVM instrumentation forces an awkward trade-off: heavy Java-side
frameworks (ASM/Mixin jars injected into the target app, startup-only,
ClassLoader conflicts) or brittle hand-written JNI/JVMTI C code.

Mocha replaces both with a single Rust-powered runtime:

- **Zero classpath pollution.** Bytecode parsing, stack-map recomputation, and
  weaving happen inside Mocha's native JVMTI agent and `cdylib` plugins—no
  Guava, Gson, or ASM jars forced onto the target JVM.
- **Launch *and* live Attach.** Works via `-agentpath` at startup and via
  JVMTI `RetransformClasses` on already-running JVMs across **JDK 8, 17, 21,
  and 25** on Windows, Linux, and macOS.
- **Three-tier hybrid authoring.** Pick the exact performance and ergonomics
  model per hook—zero-JNI JIT-inlined bytecode on hot paths, full Rust
  ecosystem when you need native power.
- **Dynamic native bridge synthesis.** Register `#[mocha_native]` handlers in
  Rust and Mocha synthesizes and binds the Java bridge class in memory at
  runtime—no hand-written Java stubs or `.chocolate` files required.
- **Reproducible, idempotent packages.** Every patch package is content-hashed;
  re-applying an active package is detected and reused automatically.

---

## Three Tiers of Instrumentation

### 1. Zero-JNI Rust → JVM Bytecode (`#[mocha_jvm]`, `#[mocha_jvm_class]`, `#[mocha_inject(..., jvm = true)]`)

Write normal Rust control flow, math, `println!`, and Java calls—compiled at
build time directly into verified JVM bytecode (**0 JNI**, HotSpot C2 JIT
inlined):

```rust
use mocha_plugin_sdk::{mocha_inject, mocha_jvm_class};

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

#[mocha_inject(
    class = "com/example/Service",
    method = "answer",
    descriptor = "()I",
    at = "overwrite",
    jvm = true,
)]
fn fast_answer() -> i32 {
    42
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

### 3. Safe Rust Native Handlers (`#[mocha_native]`, `#[mocha_inject]`)

Need Rust crates, OS APIs, or native compute? `mocha-plugin-sdk` derives JVM
descriptors, generates panic-safe `extern "system"` JNI thunks, maps
`Result::Err` to Java exceptions, and dynamically synthesizes the Java bridge
class at runtime:

```rust
use mocha_plugin_sdk::{NativeError, PluginContext, mocha_native, mocha_plugin, register_natives};

#[mocha_plugin(id = "acme.bridge")]
fn init(context: &PluginContext<'_>) -> Result<(), NativeError> {
    register_natives!(context, hello, add)?;
    Ok(())
}

#[mocha_native(class = "acme/generated/Bridge")]
fn hello() -> String { "hello from rust".to_string() }

#[mocha_native(class = "acme/generated/Bridge")]
fn add(left: i32, right: i32) -> i32 { left + right }
```

---

## Core Capabilities

- **Live JVM Discovery (`mocha sniff`).** Enumerates running Java processes,
  resolves JDK tools, inspects JDWP/JMX/Attach/JVMTI support, active Mocha
  agent state, and available backends.
- **Persistent Transform Pipeline.** Ordered multi-stage transformation across
  built-in native patching, class overlays, and external `cdylib` engines
  (including `plugins/mixin` and `plugins/asm`).
- **Extensible Plugin Host (`Engine` & `Module`).** Safe traits in
  `mocha-plugin-sdk` with panic isolation, RAII host value cleanup, and a
  built-in `mocha/query` class metadata module.
- **Versioned Contracts.** Patch manifests (`mocha.patch/v1`), control channel
  (`mocha-control/v1`), and plugin C ABI (`ABI_VERSION = 1`) are explicitly
  versioned and isolated.
- **Complete Starter Template.** `examples/plugin-template` demonstrates
  `#[mocha_native]`, `#[mocha_jvm]`, `Engine`, `Module`, and
  `PluginPackageBuilder` end to end.

---

## Quick Start

```powershell
# Build CLI, JVMTI agent, and the starter plugin template
$env:MOCHA_PLUGIN_TEMPLATE_OUT = '.\target\plugin-template-package'
cargo build -p mocha-cli -p mocha-agent -p mocha-plugin-template

# Validate the generated patch
.\target\debug\mocha.exe check .\target\plugin-template-package\patch

# Launch a JVM with the agent and plugin
.\target\debug\mocha.exe `
  --agent-lib .\target\debug\mocha_agent.dll `
  --plugin .\target\debug\mocha_plugin_template.dll `
  launch --patch .\target\plugin-template-package\patch -- `
  -cp .\target\plugin-template-package\sample\classes mocha.template.Harness
```

---

## Attach Capability Matrix

Attach-time patching targets an already-running JVM via JVMTI
`RetransformClasses`, so it can replace method bodies without altering class
schemas.

**Supported in both Launch and Attach:**
- Method-body weaving (`head`, `return`, `invoke`, `after-invoke`, `index`, `replace`, `overwrite`) with automatic branch/exception/debug relocation and `StackMapTable` recomputation.
- `plugins/mixin` (`@Inject`, `@Redirect`, `@ModifyReturnValue`, `@Overwrite`) defined into the target `ClassLoader`.
- `#[mocha_jvm]`, `#[mocha_jvm_class]`, `#[mocha_native]`, `#[mocha_inject]`, and dynamic bridge class synthesis.
- `provision` stages defining new helper classes via `DefineClass`.
- `invoke-dynamic` and `lambda` referencing an existing `implementation` handle.

**Launch / class-load time only:**
- Schema-changing edits on an already-loaded class (adding/removing fields or methods, changing descriptors, superclasses, or interfaces).
- Inline `lambda` `body` synthesis (generates a synthetic method on the target class; use `implementation` or a provisioned helper for Attach).

See [Backends](docs/backends.md) for the full matrix and
[Patch Packages](docs/patch-packages.md) for the DSL reference.

---

## Documentation

- [Getting Started](docs/getting-started.md) — build, discover JVMs, launch, and attach
- [Plugin Authoring Guide](docs/plugin/README.md) — 5-step tutorial for `#[mocha_native]`, `#[mocha_inject]`, `#[mocha_jvm]`, `Engine`, `Module`, and `plugins/mixin`
- [Architecture](docs/architecture.md) — workspace crates and execution flow
- [Patch Packages](docs/patch-packages.md) — manifest schema and bytecode DSL
- [Plugins](docs/plugins.md) — ABI, host API, and built-in `mocha/query` module
- [Provisioning](docs/provisioning.md) — runtime class generation and native binding
- [Versioning](docs/versioning.md) — frozen wire and ABI contracts
