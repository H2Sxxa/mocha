# NeoForge Hybrid Mod Example (`mocha-jvm` + `mocha pack`)

A minimal **NeoForge 1.21+ hybrid mod** authored 100% in Rust using
[`mocha-jvm`](../../crates/mocha-jvm/README.md) — **no `javac`, no `.java`,
no `build.rs`, no `bin` target, and no `mocha-agent` required**.

## What It Demonstrates

- **Declarative `Cargo.toml` packaging (`[package.metadata.mocha]`)**:
  points `mocha pack` at `resources/` (`META-INF/neoforge.mods.toml`,
  `pack.mcmeta`) and enables `bundle_native = true` to embed the compiled
  `.dll`/`.so`/`.dylib` inside the `.jar`.
- **Typed loader annotations (`#[mocha_annotation]` + `#[jvm(...)]`)** in
  [src/neoforge.rs](src/neoforge.rs): `@Mod("mocha_demo")`,
  `@EventBusSubscriber(modid = "mocha_demo")`, and `@SubscribeEvent`.
- **Zero-JNI hot path** in [src/lib.rs](src/lib.rs): `ModEvents.on_server_tick`
  compiles directly to JVM bytecode and reads/updates `#[mocha_shared]` off-heap
  state without crossing JNI, dipping into Rust (`#[mocha_native]`) only every
  1000 ticks.

## Build & Inspect

```powershell
# One command builds the cdylib, synthesizes all .class files, merges resources/,
# bundles the native binary, and emits the final NeoForge mod JAR:
mocha pack examples/neoforge-mod --release

# Inspect the generated JAR and RuntimeVisibleAnnotations
jar tf target/mocha_demo_mod-0.1.0.jar
javap -v -cp target/mocha_demo_mod-0.1.0.jar dev.mocha.demo.MochaDemoMod dev.mocha.demo.ModEvents
```
