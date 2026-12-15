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

Supported Rust ↔ JVM types:
- Scalars: `()`, `bool`, `i8`, `i16`, `u16` (`char`), `i32`, `i64`, `f32`, `f64`
- Zero-copy primitive slices (when `NativeContext` is not used): `&[u8]` / `&mut [u8]`, `&[i8]` / `&mut [i8]` (`[B`), `&[i16]` / `&mut [i16]` (`[S`), `&[u16]` / `&mut [u16]` (`[C`), `&[i32]` / `&mut [i32]` (`[I`), `&[i64]` / `&mut [i64]`, `&[u64]` / `&mut [u64]` (`[J`), `&[f32]` / `&mut [f32]` (`[F`), `&[f64]` / `&mut [f64]` (`[D`)
- JVM references: `String`, `Vec<u8>` (`[B`), and `JvmObject` (plus optional `&mut NativeContext` as the first parameter).

### Automatic Panama FFM (`critical(true)`) & Seamless JNI Fallback

Any infallible `#[mocha_native]` function without `NativeContext` whose parameters
are scalars and/or primitive slices is **automatically upgraded** by `mocha`:

```rust
#[mocha_native(class = "demo/Bridge")]
pub fn scale_in_place(data: &[f32], factor: f32, out: &mut [f32]) -> bool {
    let n = data.len().min(out.len());
    for i in 0..n {
        out[i] = data[i] * factor;
    }
    true
}
```

How it works with **zero downstream configuration**:
1. **Rust side**: `#[mocha_native]` emits both an exported `extern "C"` symbol (taking `(ptr, len)` pairs for slices) and a panic-safe JNI fallback thunk using `GetPrimitiveArrayCritical` RAII guards.
2. **Java bytecode side**: The synthesized bridge class declares a `private static final MethodHandle __ffm_N` initialized via `NativeLoader.tryBindFfm(...)`, which probes an isolated `FfmBinder` helper class inside `try { ... } catch (Throwable)`.
3. **Java 22+**: `FfmBinder` binds the exported symbol with `Linker.Option.critical(true)` and adapts Java primitive arrays via `MethodHandles.filterArguments(MemorySegment::ofArray, MethodHandles::arrayLength)` + `permuteArguments`. Because `__ffm_N` is `static final`, HotSpot C2 constant-folds the null check away—**0 JNI, 0 array copies, 0 branch overhead**.
4. **Java 8–21 (or restricted runtimes)**: `FfmBinder` is never verified or fails cleanly inside `catch (Throwable)`, `__ffm_N` stays `null`, and calls route directly to the registered `private static native __jni_<name>` fallback.

> [!NOTE]
> Functions taking `&mut NativeContext` or returning `Result<T, E>` remain on the
> JNI path so they can access `JNIEnv` and throw typed Java exceptions.

## 3. Zero-Boilerplate Auto-Registration (`mocha_jvm::export!()`)

Every `#[mocha_native]`, `#[mocha_shared]`, `#[mocha_class_impl]`,
`#[mocha_inject]`, and `#[mocha_jvm_inject]` across all modules in your crate
automatically registers itself into a lock-free linker registry.

Adding `mocha_jvm::export!();` at your crate root exports both:
- **`JNI_OnLoad`** — binds every native method via `Class.forName(name, false, loader)` + `RegisterNatives` (avoiding premature `<clinit>` re-entry).
- **`mocha_pack_jar_v1`** — feeds all synthesized `.class` files directly to `mocha pack`.

> For manual control without auto-registration, `mocha_jni_onload!`,
> `register_natives!`, and `NativeManifest` remain available.

Next: [Step 2: Zero-JNI Bytecode, `#[mocha_annotation]` & `#[mocha_shared]`](02-hybrid-bytecode.md).
