# Step 2: Zero-JNI Bytecode, `#[mocha_annotation]` & `#[mocha_shared]`

Hot paths belong inside the JVM where HotSpot's C2 JIT can inline them.
`mocha-jvm` compiles a Rust dialect directly into verified JVM `.class` files
with `StackMapTable` frames.

## 1. Declare Java API Bindings (`#[mocha_java]`)

```rust
use mocha_jvm::mocha_java;

#[mocha_java("java/lang/Math")]
pub trait JMath {
    fn max(a: i32, b: i32) -> i32; // static -> invokestatic
}

#[mocha_java(interface = "java/lang/Runnable")]
pub trait JRunnable {
    fn run(&self); // interface -> invokeinterface
}
```

## 2. Declare Typed Loader Annotations (`#[mocha_annotation]`)

Declare JVM annotations once as Rust structs (`From<T> for AnnotationSpec`) for
full IDE autocomplete and compile-time checking:

```rust
use mocha_jvm::mocha_annotation;

#[mocha_annotation("net/neoforged/fml/common/Mod")]
pub struct Mod(pub &'static str);

#[mocha_annotation("net/neoforged/fml/common/EventBusSubscriber")]
pub struct EventBusSubscriber {
    pub modid: &'static str,
}

#[mocha_annotation("net/neoforged/bus/api/SubscribeEvent")]
pub struct SubscribeEvent;
```

Named structs also support `#[java(name = "camelCase")]` and `Option<T>`
optional attributes.

## 3. Zero-JNI Off-Heap Shared State (`#[mocha_shared]`)

```rust
use mocha_jvm::mocha_shared;

#[mocha_shared(class = "demo/Config")]
pub struct Config {
    pub enabled: bool,
    pub tick_count: i64,
    pub speed: f32,
}
```

- **Rust side** (any thread, 0 JNI, lock-free atomics): `Config::set_enabled(true)`.
- **JVM side** (0 JNI, 0 GC, native-endian `DirectByteBuffer`): `Config::enabled()`.
- Auto-registered by `mocha_jvm::export!()`—no manual `Config::register(...)` needed.

## 4. Pure-JVM & Hybrid Classes (`#[mocha_jvm_class]`)

`#[mocha_jvm_class]` supports:
- `extends = SuperClass` and `implements = [Iface1, Iface2]` (either `#[mocha_java]` type paths or string literals),
- `#[jvm(<expr>)]` class-level and method-level annotations,
- `pub fn new(...)` constructors (automatically calls `super()` on `extends`),
- `&self` instance methods (`self` / `this` emit `aload_0`), and
- direct calls to `#[mocha_java]`, `#[mocha_shared]`, and `#[mocha_native]`:

```rust
use mocha_jvm::mocha_jvm_class;

#[mocha_jvm_class("demo/MyTask", implements = [JRunnable])]
#[jvm(Mod("demo"))]
pub mod my_task {
    pub fn new() {
        super::Config::set_enabled(true);
    }

    pub fn run(&self) {
        if super::Config::enabled() {
            let next: i64 = super::Config::tick_count() + 1i64;
            super::Config::set_tick_count(next);
        }
    }
}
```

Next: [Step 3: `mocha pack`, Multi-Platform Fat JARs & Offline AOT Injection](03-jar-and-aot-inject.md).
