# Step 2: Zero-JNI Bytecode, `#[mocha_annotation]` & `#[mocha_shared]`

Hot paths belong inside the JVM where HotSpot's C2 JIT can inline them.
`mocha-jvm` compiles a Rust subset directly into verified JVM `.class` files
with `StackMapTable` frames.

## 1. Declare External Java API Bindings (`#[mocha_bind]`)

`#[mocha_bind]` generates both compile-time bytecode emitters and `OnceLock`-cached
runtime JNI accessors (`jclass`, `is_instance`, fields via `#[field]`, constructors
via `#[ctor]`, and Java name overrides via `#[rename("...")]`):

```rust
use mocha_jvm::mocha_bind;

#[mocha_bind("java/lang/Math")]
pub trait JMath {
    fn max(a: i32, b: i32) -> i32; // static -> invokestatic & cached JNI
}

#[mocha_bind(interface = "java/lang/Runnable")]
pub trait JRunnable {
    fn run(&self); // interface -> invokeinterface & cached JNI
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

## 4. Pure-JVM & Hybrid Classes (`#[mocha_class]`)

`#[mocha_class]` supports:
- `extends = SuperClass` and `implements = [Iface1, Iface2]` (either `#[mocha_bind]` type paths or string literals),
- `#[annotate(<expr>)]` class-level and method-level Java annotations,
- `#[rename("javaMethodName")]` so Rust methods stay idiomatic `snake_case`,
- `pub fn new(...)` constructors (with optional `#[super_args(N)]` for forwarding args to `super(...)`),
- `&self` instance methods (`self` / `this` emit `aload_0`), and
- direct calls to `#[mocha_bind]`, `#[mocha_shared]`, and `#[mocha_native]`:

```rust
use mocha_jvm::mocha_class;

#[mocha_class("demo/MyTask", implements = [JRunnable])]
#[annotate(Mod("demo"))]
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
