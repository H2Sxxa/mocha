# Standalone Rust ↔ JVM Hybrid Guide (`mocha-jvm`)

This guide walks through using **`mocha-jvm`** completely **without
`mocha-agent` or `mocha-cli`** to build:

- **Standard JNI libraries** (`.jar` + `.dll`/`.so`/`.dylib` with zero
  hand-written Java stubs or `javac`).
- **Hybrid Rust + JVM `.jar` libraries** (hot paths compiled directly to
  verified JVM bytecode, cold paths dipping into Rust, lock-free `#[mocha_shared]`
  off-heap state).
- **Offline AOT patched `.jar`s** (weave `#[mocha_jvm_inject]` /
  `#[mocha_inject]` directly into an existing `.jar` at build time so the
  output runs on any JVM with no agent).

## `mocha-jvm` vs `mocha-plugin-sdk`

| Need | Crate | Runtime Requirement |
| --- | --- | --- |
| Standalone `.jar` + `.dll/.so`, `System.loadLibrary`, offline AOT JAR patching | **`mocha-jvm`** | Standard `java` only (no agent) |
| Startup `-agentpath` or live JVMTI Attach hot-patching, `Engine`/`Module`, `mocha/query` | **`mocha-plugin-sdk`** | `mocha-agent` |

Both crates share the exact same authoring macros (`#[mocha_native]`,
`#[mocha_shared]`, `#[mocha_class]`, `#[mocha_class_impl]`, `#[mocha_fn]`,
`#[mocha_bind]`, `#[mocha_inject]`, `#[mocha_jvm_inject]`, and qualified
`mocha_jvm::native!` / `mocha_jvm::jvm!` / `mocha_jvm::java_println!` /
`mocha_jvm::try_catch!` macros),
so code written for `mocha-jvm` moves to `mocha-plugin-sdk` without rewriting
business logic.

## Steps

1. [Setup, `#[mocha_native]` & `mocha_jvm::export!()`](01-setup-and-jni.md) — configure `cdylib` + `[package.metadata.mocha]`, write panic-safe JNI handlers, and auto-export `JNI_OnLoad` + `mocha pack`.
2. [Zero-JNI Bytecode, `#[mocha_annotation]` & `#[mocha_shared]`](02-hybrid-bytecode.md) — compile hot paths to JVM bytecode (`#[mocha_class]` + `#[mocha_class_impl]` with real struct fields, `extends`/`implements`, constructors, `&self`, `JvmStatic<T>`), typed annotations, and off-heap shared state.
3. [`mocha pack`, Multi-Platform Fat JARs & Offline AOT Injection](03-jar-and-aot-inject.md) — one-command self-extracting `.jar` packaging, `--native` multi-platform merging, and offline AOT patching.
4. [Mixing Rust with Existing `.java` Sources](04-java-interop.md) — two-way interop between `.java` and `mocha-jvm`, Gradle integration, and `IClassTransformer` / `ClassFileTransformer` runtime hooks.
5. [Migrating to Mocha Agent](05-migrating-to-agent.md) — switch the exact same code to dynamic startup/attach hot-patching when needed.
6. [Extending the `#[mocha_class]` Bytecode Translator (`mocha-jvm-translator`)](06-extensible-translator.md) — three-stage IR pipeline, `mocha_jvm::jvm!` escape hatch, and registering custom `StmtRule` / `ExprRule` syntax extensions in downstream crates.
