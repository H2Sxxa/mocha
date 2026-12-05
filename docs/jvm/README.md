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
`#[mocha_shared]`, `#[mocha_jvm]`, `#[mocha_jvm_class]`, `#[mocha_java]`,
`#[mocha_inject]`, `#[mocha_jvm_inject]`, `native!(...)`), so code written for
`mocha-jvm` moves to `mocha-plugin-sdk` without rewriting business logic.

## Steps

1. [Setup, `#[mocha_native]` & `JNI_OnLoad`](01-setup-and-jni.md) — configure `cdylib` + `rlib`, write panic-safe JNI handlers, and bind them with `mocha_jni_onload!`.
2. [Zero-JNI Bytecode & `#[mocha_shared]`](02-hybrid-bytecode.md) — compile hot paths to JVM bytecode (`#[mocha_jvm_class]`, `#[mocha_java]`) and share lock-free off-heap state (`#[mocha_shared]`).
3. [JAR Packaging & Offline AOT Injection](03-jar-and-aot-inject.md) — package standalone `.jar`s with `JvmJarBuilder`, and AOT-patch existing `.jar`s with `#[mocha_jvm_inject]` / `#[mocha_inject]` + inline `native!(...)`.
4. [Migrating to Mocha Agent](04-migrating-to-agent.md) — switch the exact same code to dynamic startup/attach hot-patching when needed.
