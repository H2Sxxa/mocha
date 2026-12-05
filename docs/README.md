# Documentation

- [Getting Started](getting-started.md) — build, CLI commands, discovery, launch, and attach.
- [Standalone Rust ↔ JVM Guide (`mocha-jvm`)](jvm/README.md) — 4-step guide for standalone `.jar` + `JNI_OnLoad`, zero-JNI hybrid bytecode, `#[mocha_shared]`, and offline AOT JAR injection without `mocha-agent`.
- [Plugin Authoring Guide](plugin/README.md) — 5-step tutorial for `#[mocha_native]`, `#[mocha_inject]`, `#[mocha_jvm_inject]`, `native!`, `#[mocha_shared]`, custom engines/modules, and `plugins/mixin`.
- [Architecture](architecture.md) — workspace crates, layered agent DAG, execution paths, and versioned contracts.
- [Patch Packages](patch-packages.md) — `mocha.patch/v1` layout, class overlays, `provision` stages, and the native bytecode DSL.
- [Plugins & Host ABI](plugins.md) — plugin loading, C ABI v1, and built-in `mocha/query` & `mocha/runtime` modules.
- [Backends](backends.md) — discovery, native-agent startup/attach, stack-map recomputation, and JDWP.
