# Step 1: Setup, `#[mocha_native]` & `JNI_OnLoad`

## 1. Create a Hybrid Crate (`cdylib` + `rlib`)

Configure your crate with both `cdylib` (produces the `.dll`/`.so`/`.dylib`
loaded by the JVM) and `rlib` (lets a small `bin` tool or `xtask` in the same
package read your metadata and emit the `.jar`):

```toml
[package]
name = "my-hybrid"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib", "rlib"]

[dependencies]
mocha-jvm = { path = "../mocha/crates/mocha-jvm" }
mocha-bytecode = { path = "../mocha/crates/mocha-bytecode" }
```

> [!NOTE]
> `mocha-jvm` has **zero dependency** on `mocha-agent` or `mocha-plugin-abi`.
> In `[profile.release]`, keep `panic = "unwind"` so `#[mocha_native]` can catch
> panics and convert them into `java/lang/RuntimeException` instead of aborting
> the JVM.

## 2. Write Panic-Safe Native Functions (`#[mocha_native]`)

Annotate normal Rust functions with `#[mocha_native(class = "...")]`.
`mocha-jvm` derives JVM descriptors automatically, generates panic-isolated
`extern "system"` JNI thunks, and converts `Result::Err` into Java exceptions:

```rust
use mocha_jvm::{NativeContext, NativeError, mocha_native};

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
`i64`, `f32`, `f64`, `String`, and `JvmObject` (plus optional `&mut NativeContext`
as the first parameter).

## 3. Bind via Standard `JNI_OnLoad` (`mocha_jni_onload!`)

When the JVM loads your native library via `System.loadLibrary("my_hybrid")`,
it calls `JNI_OnLoad`. Use `mocha_jni_onload!` + `register_natives!` to bind
every handler via standard JNI `RegisterNatives`:

```rust
use mocha_jvm::{mocha_jni_onload, register_natives};

mocha_jni_onload!(|reg| {
    register_natives!(reg, hello, add, check_class)?;
    Ok(())
});
```

Inside `mocha_jni_onload!`, `reg` is a `&JniRegistrar<'_>` implementing
`NativeRegistrar`. If any registration fails, `mocha_jni_onload!` logs the
error and returns `JNI_ERR`.

## 4. Export a `NativeManifest` for JAR Generation

The exact same `register_natives!` macro also works on `NativeManifest` to
collect `(class, name, descriptor)` metadata offline for `JvmJarBuilder`:

```rust
use mocha_jvm::{NativeManifest, register_natives};

pub fn collect_natives() -> NativeManifest {
    let manifest = NativeManifest::new();
    register_natives!(&manifest, hello, add, check_class).expect("collect natives");
    manifest
}
```

Next: [Step 2: Zero-JNI Bytecode & `#[mocha_shared]`](02-hybrid-bytecode.md).
