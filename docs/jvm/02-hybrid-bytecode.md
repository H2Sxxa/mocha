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

Classes use the normal Rust `struct` + `impl` model:

- `#[mocha_class("pkg/Name", extends = SuperClass, implements = [Iface1, Iface2])]`
  on a named-field or unit `struct`. Struct fields are real Rust fields and real
  JVM instance fields.
- `#[mocha_class_impl]` on an `impl` block for methods, constructors, compile-time
  `const` items, and `JvmStatic<T>` static fields.
- Compile-time `const` items (primitives, `bool`, and strings) are inlined into
  bytecode and do not create JVM static fields. String constants also fold
  inside descriptor arguments and `concat!` expressions.
- `pub fn new(...) -> Self` constructors finish with `Self { field: value, ... }`
  (or `Self` for a unit struct). Use `#[super_args(N)]` to forward arguments to
  `super(...)`.
- `&self` instance methods (`self` emits `aload_0`), static methods callable as
  `Self::method(...)` or `Type::method(...)`, direct fields and methods on typed
  class handles, and cross-class calls.
- `#[annotate(<expr>)]` class/field/const/method annotations,
  `#[rename("javaName")]` Java name overrides, and `JvmStatic<T>` associated constants:
  `Self::COUNTER.get()` lowers to `getstatic` and `Self::COUNTER.set(value)` to
  `putstatic`; the same syntax also accesses `JvmStatic<T>` fields owned by
  another class.
- `JvmObject` is the explicit JVM object-reference type. Use
  `JvmObject::null()`, `obj.cast::<T>()`, and `obj.is_instance::<T>()` for
  reference operations, qualified low-level helpers such as
  `mocha_jvm::get_field::<T>(...)` / `mocha_jvm::put_field::<T>(...)`, and the
  namespaced `mocha_jvm::jvm!` / `mocha_jvm::native!` /
  `mocha_jvm::java_println!` / `mocha_jvm::try_catch!` macros.

The struct itself is the typed handle used by other classes and by normal Rust
code. The legacy module DSL, `Fields` view, implicit `this` receiver, `Object`
marker type, and bare helper names are removed.

```rust
use mocha_jvm::{
    JvmObject, JvmStatic, mocha_annotation, mocha_bind, mocha_class, mocha_class_impl,
    mocha_shared,
};

#[mocha_bind("java/lang/Runnable")]
pub trait JRunnable {
    fn run(&self);
}

#[mocha_annotation("net/neoforged/fml/common/Mod")]
pub struct Mod(pub &'static str);

#[mocha_shared(class = "demo/Config")]
pub struct Config {
    pub enabled: bool,
    pub tick_count: i64,
}

#[mocha_class("demo/MyTask", implements = [JRunnable])]
#[annotate(Mod("demo"))]
pub struct MyTask;

#[mocha_class_impl]
impl MyTask {
    pub const READY: i32 = 1;
    pub const RETRIES: JvmStatic<i32> = JvmStatic::new();

    pub fn new() -> Self {
        Config::set_enabled(true);
        Self
    }

    pub fn run(&self) {
        if Config::enabled() {
            let next: i64 = Config::tick_count() + 1i64;
            Config::set_tick_count(next);
            let retries: i32 = Self::RETRIES.get();
            Self::RETRIES.set(retries + 1);
        }
    }
}
```

### Typed class types and cross-class calls

The declared struct is the class type. Other `#[mocha_class_impl]` methods can
accept it as a parameter, access fields directly, and call methods with normal
Rust syntax:

```rust
#[mocha_class("scheduler/SchedulerNode")]
pub struct SchedulerNode {
    pub state: i32,
    pub queued: bool,
}

#[mocha_class_impl]
impl SchedulerNode {
    pub fn new(state: i32) -> Self {
        Self {
            state,
            queued: false,
        }
    }

    pub fn mark_queued(&self, queued: bool) {
        self.queued = queued;
    }
}

#[mocha_class("scheduler/SchedulerHost")]
pub struct SchedulerHost;

#[mocha_class_impl]
impl SchedulerHost {
    pub fn enqueue(node: SchedulerNode) {
        node.state = 1;
        node.mark_queued(true);
    }

    pub fn from_object(obj: mocha_jvm::JvmObject) -> SchedulerNode {
        obj.cast::<SchedulerNode>()
    }
}
```

The struct gives Rust Analyzer real field/method signatures, so `node.state`,
`node.mark_queued(...)`, and cross-class calls highlight and support Ctrl+Click.
Inside Mocha bodies, field and method accesses lower to verifier-checked
`getfield` / `putfield` / `invokevirtual` instructions. Generated shadow
type-check modules preserve original source spans without adding any JVM runtime
cost; they only add proc-macro expansion and type-checking work at compile time.

Control flow includes `if` / `else`, `while`, `loop`, bounded `for` ranges,
`break`, `continue`, `return`, and structured exception handling through
`mocha_jvm::try_catch!`:

```rust
mocha_jvm::try_catch! {
    try {
        // protected bytecode range
    }
    catch (err: SomeException) {
        // typed Java class handle
    }
    catch (err: JvmObject) {
        // catches Throwable
    }
    finally {
        // runs on normal exit, return, break, continue, and exceptions
    }
}
```

At least one `catch` or `finally` clause is required. Catch types must be
`JvmObject` or a Java class handle such as a `#[mocha_bind]` type. The `finally`
block runs before `return` / `break` / `continue` leaves the protected region;
uncaught exceptions are rethrown after cleanup.

Use `mocha_jvm::jvm!`, `mocha_jvm::native!`, and `mocha_jvm::java_println!` for
explicit escape hatches. Bare legacy names (`get_field`, `check_cast`,
`construct`, `jvm!`, `native!`, `println!`, ...) are not accepted.

Next: [Step 3: `mocha pack`, Multi-Platform Fat JARs & Offline AOT Injection](03-jar-and-aot-inject.md).
