# Documentation

- [Installing from Git](installation.md) — install `mocha` CLI and depend on `mocha-jvm` / `mocha-plugin-sdk` / `mocha-bytecode` via Git (including required `[patch.crates-io]`).
- [Getting Started](getting-started.md) — build, CLI commands, discovery, launch, and attach.
- [Standalone Rust ↔ JVM Guide (`mocha-jvm`)](jvm/README.md) — 5-step guide for standalone `.jar` + `mocha pack`, zero-JNI hybrid bytecode, `.java` interop, and offline AOT JAR injection without `mocha-agent`.
- [Plugin Authoring Guide](plugin/README.md) — 5-step tutorial for `#[mocha_native]`, `#[mocha_inject]`, `#[mocha_jvm_inject]`, `#[mocha_fn]`, `#[mocha_class]`, `#[mocha_shared]`, custom engines/modules, and `plugins/mixin`.
- [Architecture](architecture.md) — workspace crates, layered agent DAG, execution paths, and versioned contracts.
- [Patch Packages Guide](patch/README.md) — 3-step guide covering `mocha.patch/v1` layout, `.chocolate` files, programmatic generation (`PatchBuilder` / `PluginPackageBuilder`), and engine stages / `native` DSL.
- [Generated Java Bindings (`mocha bindgen`)](bindgen.md) — generate strongly-typed, proc-macro-free Rust bindings and standalone binding crates from one or more `.jar` / `.class` inputs.
- [Cookbook](cookbook/README.md) — focused recipes for Access Widening (`#[mocha_bind]`), `QueryClient` / `RuntimeClient`, and `plugins/mixin`.
- [Plugins & Host ABI](plugins.md) — plugin loading, C ABI v1, and built-in `mocha/query` & `mocha/runtime` modules.
- [Backends](backends.md) — discovery, native-agent startup/attach, stack-map recomputation, and JDWP.
