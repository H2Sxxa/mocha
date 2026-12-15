# Plugin Authoring Guide

This step-by-step guide walks through building Mocha plugins with
`mocha-plugin-sdk`, from a minimal `cdylib` to zero-JNI bytecode weaving,
custom engines, modules, and distributable packages.

## Choosing the Right Approach

| Goal | Recommended Tool | Runtime Overhead | Works in Attach? |
| --- | --- | --- | --- |
| Call Rust from Java (`std`, OS APIs, native libs) | `#[mocha_native]` + dynamic bridge synthesis | JNI boundary | Yes |
| Hook a Java method with a Rust function in one attribute | `#[mocha_inject]` + `register_injects!` | JNI boundary | Yes |
| Zero-JNI lightweight hook or method overwrite in Rust | `#[mocha_fn]`, `#[mocha_class]` + `#[mocha_class_impl]`, `#[mocha_jvm_inject]` | **0 JNI** (JIT-inlined) | Yes |
| Complex Java/Kotlin hot-path hooks | `plugins/mixin` (`@Mixin`, `@Inject`, `@Redirect`, `@ModifyReturnValue`, `@Overwrite`) | **0 JNI** (JIT-inlined) | Yes |
| Full custom bytecode pipeline / custom config format | `mocha_plugin_sdk::Engine` + `ClassPatcher` | **0 JNI** (weaving runs once at load/retransform) | Yes |
| Expose reusable APIs to other plugins | `mocha_plugin_sdk::Module` + `HostClient` | Native host call | Yes |

## Steps

1. [Project Setup](01-setup.md) — create the `cdylib` crate and `#[mocha_plugin]` entry point.
2. [Native Handlers & `#[mocha_inject]`](02-native-and-inject.md) — bind Java→Rust handlers with automatic dynamic bridge synthesis.
3. [Zero-JNI Bytecode (`#[mocha_fn]`, `#[mocha_class]`)](03-zero-jni-jvm.md) — compile Rust subsets into pure JVM bytecode and helper classes.
4. [Custom Engines, Modules & Mixin](04-engine-and-module.md) — implement `Engine`, `Module`, and pure-Java Mixin weaving.
5. [Packaging & Verification](05-packaging-and-testing.md) — generate packages with `PluginPackageBuilder`, validate with `mocha check`, and test launch/attach.

For a complete working reference, see `examples/plugin-template`.
