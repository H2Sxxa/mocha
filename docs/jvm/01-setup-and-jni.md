# Step 1: Setup, `#[mocha_native]` & `mocha_jvm::export!()`

## 1. Create a `cdylib` Crate with `[package.metadata.mocha]`

Configure your crate as a `cdylib` and declare packaging metadata directly in
`Cargo.toml` (no `build.rs` and no `bin` target required):

```toml
[package]
name = "my-hybrid"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[package.metadata.mocha]
resources = "resources"   # optional: directory merged into the JAR root
bundle_native = true      # optional: embeds the cdylib + self-extracting NativeLoader

[dependencies]
mocha-jvm = { path = "../mocha/crates/mocha-jvm" }
```

> [!NOTE]
> `mocha-jvm` has **zero dependency** on `mocha-agent` or `mocha-plugin-abi`.
> Keep `panic = "unwind"` in `[profile.release]` so `#[mocha_native]` catches
> panics and converts them into `java/lang/RuntimeException`.

## 2. Write Panic-Safe Native Functions (`#[mocha_native]`)

Annotate normal Rust functions with `#[mocha_native(class = "...")]`.
`mocha-jvm` derives JVM descriptors automatically, generates panic-isolated
`extern "system"` JNI thunks, and converts `Result::Err` into Java exceptions:

```rust
use mocha_jvm::{NativeContext, NativeError, mocha_native};

mocha_jvm::export!();

#[mocha_native(class = "demo/Bridge")]
pub fn hello() -> String {
    "hello from rust".to_string()
}

#[mocha_native(class = "demo/Bridge")]
pub fn add(a: i32, b: i32) -> i32 {
    a.saturating_add(b)
}

#[mocha_native(class = "demo/Bridge")]
pub fn check_class(ctx: &mut NativeContext, name: String) -> Result<bool, NativeError> {
    let mut env = ctx.env()?;
    Ok(env.find_class(&name).is_ok())
}
```

Supported Rust ↔ JVM types: `()`, `bool`, `i8`, `i16`, `u16` (`char`), `i32`,
`i64`, `f32`, `f64`, `String`, `Vec<u8>` (`[B`), and `JvmObject` (plus optional
`&mut NativeContext` as the first parameter).

## 3. Zero-Boilerplate Auto-Registration (`mocha_jvm::export!()`)

Every `#[mocha_native]`, `#[mocha_shared]`, `#[mocha_jvm_class]`,
`#[mocha_inject]`, and `#[mocha_jvm_inject]` across all modules in your crate
automatically registers itself into a lock-free linker registry.

Adding `mocha_jvm::export!();` at your crate root exports both:
- **`JNI_OnLoad`** — binds every native method via `Class.forName(name, false, loader)` + `RegisterNatives` (avoiding premature `<clinit>` re-entry).
- **`mocha_pack_jar_v1`** — feeds all synthesized `.class` files directly to `mocha pack`.

> For manual control without auto-registration, `mocha_jni_onload!`,
> `register_natives!`, and `NativeManifest` remain available.

Next: [Step 2: Zero-JNI Bytecode, `#[mocha_annotation]` & `#[mocha_shared]`](02-hybrid-bytecode.md).
