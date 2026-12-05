# Patch Packages Guide (`mocha.patch/v1`)

A **patch package** is a directory consumed by `mocha check`, `mocha apply`
(live JVMTI Attach), and `mocha launch <PATCH>` (startup `-agentpath`). Mocha
indexes every file recursively, computes a deterministic SHA-256 content hash
for idempotency, and executes the declared stages in order inside `mocha-agent`.

## When Do You Need a Patch Package?

| Goal | Recommended Path | Needs a Patch Package? |
| --- | --- | --- |
| Standalone `.jar` + `.dll/.so` (no `mocha-agent`) | `mocha-jvm` + `mocha pack` ([Standalone Guide](../jvm/README.md)) | **No** |
| Startup `-agentpath` with plugin-only hooks | `mocha -p plugin.dll launch -- <java-args>` | **Optional** |
| Live Attach (`mocha apply`) or reproducible multi-stage hot-patching | `mocha-agent` + Patch Package | **Yes** |

## Recommended Authoring Order

1. **Hooks in Rust (`#[mocha_jvm_inject]` / `#[mocha_inject]`)** — let your
   plugin own the bytecode; `mocha.json` only needs a 1-line stage referencing
   your engine ID, and `#[mocha_native]` bridges are synthesized automatically
   in memory (no `.chocolate` files needed).
2. **Hooks in Java (`plugins/mixin`)** — author `@Mixin`, `@Inject`, `@Redirect`,
   `@ModifyReturnValue`, and `@Overwrite` in standard Java; `mocha.json` points
   at `mixins.json`.
3. **Programmatic generation (`PatchBuilder` / `PluginPackageBuilder`)** —
   generate `mocha.json`, `provision.json`, and `.chocolate` assets from Rust
   code instead of hand-editing JSON.
4. **Zero-build declarative hotfix (`native` JSON DSL)** — hand-write a small
   `native.json` when you want to patch a live JVM without compiling any Rust
   or Java plugin.

## Steps

1. [Layout, `.class` Overlays & `.chocolate` Explained](01-layout-and-chocolate.md) — package structure, SHA-256 idempotency, what `.chocolate` files are and why they exist, `mocha.json`, and `provision.json`.
2. [Programmatic Generation & Where Code Lives](02-programmatic-generation.md) — using `PatchBuilder` and `PluginPackageBuilder`, and choosing between `build.rs`, `src/bin` / `xtask`, and standalone generators.
3. [Engine Stages & Built-in `native` Bytecode DSL](03-engines-and-dsl.md) — wiring `#[mocha_jvm_inject]`, `mixin`, `asm`, and full reference for the built-in `native` JSON transform DSL.
