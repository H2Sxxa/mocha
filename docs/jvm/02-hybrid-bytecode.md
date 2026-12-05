# Step 2: Zero-JNI Bytecode & `#[mocha_shared]`

Crossing JNI on every call is fine for coarse-grained operations, but hot paths
belong inside the JVM where HotSpot's C2 JIT can inline them. `mocha-jvm` lets
you mix zero-JNI JVM bytecode, Java API calls, off-heap shared state, and
Rust native calls in the same Rust file.

## 1. Declare Java API Bindings (`#[mocha_java]`)

Declare Java classes or interfaces once on a `trait` so you can call them from
`#[mocha_jvm]` / `#[mocha_jvm_class]` / `#[mocha_jvm_inject]` without writing
JVM descriptors manually:

```rust
use mocha_jvm::mocha_java;

#[mocha_java("java/lang/Math")]
pub trait JMath {
    fn max(a: i32, b: i32) -> i32; // static -> invokestatic
}

#[mocha_java("java/lang/String")]
pub trait JString {
    fn length(&self) -> i32; // instance -> invokevirtual
}
```

For Java interfaces, use `#[mocha_java(interface = "java/util/List")]`.

## 2. Zero-JNI Off-Heap Shared State (`#[mocha_shared]`)

When Rust background threads need to update state that JVM hot paths read on
every tick (config toggles, multipliers, counters), use `#[mocha_shared]`:

```rust
use mocha_jvm::mocha_shared;

#[mocha_shared(class = "demo/Config")]
pub struct Config {
    pub enabled: bool,
    pub multiplier: i32,
    pub speed: f32,
}
```

- **Rust side** (any thread, 0 JNI, lock-free atomics):
  `Config::set_multiplier(3); Config::enabled();`
- **JVM side** (0 JNI, 0 GC, native-endian `DirectByteBuffer`):
  `Config::multiplier()`, `Config::set_enabled(...)`.
- Bind the one-time `<clinit>` buffer initializer inside `mocha_jni_onload!`:
  ```rust
  mocha_jni_onload!(|reg| {
      Config::register(reg)?;
      Ok(())
  });
  ```
- When packaging a standalone `.jar`, emit the class with
  `Config::class_builder_with_library("my_hybrid")` so `<clinit>` calls
  `System.loadLibrary("my_hybrid")` before binding the buffer.

## 3. Hybrid Pure-JVM Classes (`#[mocha_jvm_class]`)

Write a Rust `mod` annotated with `#[mocha_jvm_class("...")]`. Every function
in the module compiles to verified JVM bytecode (`StackMapTable` included), and
can directly call:
- sibling functions in the same module (`invokestatic`),
- `#[mocha_java]` trait methods and fields,
- `#[mocha_shared]` getters and setters (0 JNI), and
- `#[mocha_native]` Rust functions (crossing JNI only on cold branches):

```rust
use mocha_jvm::mocha_jvm_class;

#[mocha_jvm_class("demo/FastMath")]
pub mod fast_math {
    pub fn clamp(x: i32) -> i32 {
        super::JMath::max(x, 0)
    }

    pub fn compute(x: i32) -> i32 {
        let scaled = x * super::Config::multiplier();
        if scaled > 5000 {
            return super::add(scaled, 1); // calls #[mocha_native]
        }
        clamp(scaled)
    }
}
```

`fast_math::class_builder()` returns a `mocha_bytecode::ClassBuilder` ready to
pass directly into `JvmJarBuilder`.

Next: [Step 3: JAR Packaging & Offline AOT Injection](03-jar-and-aot-inject.md).
