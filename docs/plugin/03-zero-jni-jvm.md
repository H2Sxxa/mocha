# Step 3: Zero-JNI Bytecode (`#[mocha_fn]`, `#[mocha_class]`)

For hot paths where crossing the JNI boundary is undesirable,
`mocha-plugin-sdk` re-exports the `mocha-jvm` bytecode macros. Generated code
runs 100% inside the JVM (0 JNI) and can be inlined by HotSpot's C2 JIT.

## 1. Standalone Bytecode Functions (`#[mocha_fn]`)

`#[mocha_fn]` compiles a Rust function into a builder returning
`mocha_bytecode::CodeBuilder`:

```rust
use mocha_plugin_sdk::mocha_fn;

#[mocha_fn]
fn log_entry(#[rust] message: &str) {
    mocha_plugin_sdk::java_println!(message);
}

#[mocha_fn]
fn clamp_and_sum(n: i32) -> i32 {
    if n <= 0 {
        return 0;
    }
    let mut acc = 0;
    let mut i = 0;
    while i < n {
        acc += i;
        i += 1;
    }
    acc
}
```

- Normal parameters (`n: i32`) bind to JVM arguments (`load_arg`).
- `#[rust]` parameters (`#[rust] message: &str`) remain Rust arguments to the
  builder function and are embedded as JVM constants (`ldc`).
- Use the qualified `mocha_plugin_sdk::java_println!` /
  `mocha_plugin_sdk::native!` / `mocha_plugin_sdk::jvm!` /
  `mocha_plugin_sdk::try_catch!` macros inside bytecode bodies. Bare `println!` /
  `native!` / `jvm!` are not accepted.
- Unsupported Rust syntax fails fast at compile time with spanned compiler
  errors.
- A shadow type-check module preserves the original body spans so rust-analyzer
  can highlight identifiers and jump to definitions without affecting the
  generated JVM bytecode.

## 2. Calling Java Methods and Fields Inside Bytecode Bodies

### Reusable Java Bindings (`#[mocha_bind]`)

Declare Java class or interface bindings once on a `trait`, then call them from
any `#[mocha_fn]` function, `#[mocha_class_impl]` method, or
`#[mocha_jvm_inject]` hook without writing JVM descriptors by hand:

```rust
use mocha_plugin_sdk::{mocha_bind, mocha_fn};

#[mocha_bind("java/lang/Math")]
pub trait JMath {
    fn max(a: i32, b: i32) -> i32; // no &self -> invokestatic (II)I
}

#[mocha_bind("java/lang/String")]
pub trait JString {
    fn length(&self) -> i32; // &self -> invokevirtual ()I

    #[java(name = "startsWith")]
    fn starts_with(&self, prefix: String) -> bool;
}

#[mocha_fn]
fn clamp_with_len(a: i32, b: i32, text: String) -> i32 {
    let max: i32 = JMath::max(a, b);
    let len: i32 = JString::length(text);
    mocha_plugin_sdk::java_println!(JMath::max(max, len));
    max + len
}
```

`#[mocha_bind]` also keeps generating the runtime JNI/FFM accessors used by
`#[mocha_native]` code. Inside
bytecode bodies, the same path uses the Mocha call form shown above.

### Low-Level Typed Helpers

For field access or casts without a binding trait, use the explicit typed
helpers:

- `JvmObject::null()`, `obj.cast::<T>()`, `obj.is_instance::<T>()`
- `mocha_plugin_sdk::get_field::<T>(obj, owner, name, descriptor)`
- `mocha_plugin_sdk::put_field::<T>(obj, owner, name, descriptor, value)`
- `mocha_plugin_sdk::get_static::<T>(owner, name, descriptor)`
- `mocha_plugin_sdk::put_static::<T>(owner, name, descriptor, value)`
- `mocha_plugin_sdk::jvm!` / `mocha_plugin_sdk::native!` /
  `mocha_plugin_sdk::java_println!` for raw bytecode, native, and printing escape
  hatches, plus `mocha_plugin_sdk::try_catch!` for structured `try / catch /
  finally`

## 3. Pure-JVM Helper Classes (`#[mocha_class]` + `#[mocha_class_impl]`)

Use `#[mocha_class]` on a `struct` for the class fields and
`#[mocha_class_impl]` on its `impl` for constructors, methods, constants, and
`JvmStatic<T>` static fields:

```rust
use mocha_plugin_sdk::{mocha_class, mocha_class_impl};

#[mocha_class("acme/generated/MathHelper")]
pub struct MathHelper;

#[mocha_class_impl]
impl MathHelper {
    pub fn double(x: i32) -> i32 {
        x * 2
    }

    pub fn calc(n: i32) -> i32 {
        let mut acc = 0;
        let mut i = 0;
        while i < n {
            acc += Self::double(i);
            i += 1;
        }
        acc
    }
}

// Produces a verified JVM .class byte vector:
let class_bytes = MathHelper::build_bytes()?;
```

For a class with instance fields:

```rust
use mocha_plugin_sdk::{mocha_class, mocha_class_impl};

#[mocha_class("acme/generated/Counter")]
pub struct Counter {
    pub value: i32,
}

#[mocha_class_impl]
impl Counter {
    pub fn new(value: i32) -> Self {
        Self { value }
    }

    pub fn increment(&self) {
        self.value = self.value + 1;
    }
}
```

`Counter` is also the typed handle for other bytecode classes: pass it as a
parameter, read or assign `counter.value`, call `counter.increment()`, and use
`JvmStatic<T>` constants for JVM static fields. `const` items are inlined at
compile time and do not become JVM fields.

## 4. Zero-JNI Injection & Overwrite (`#[mocha_jvm_inject]`)

Use `#[mocha_jvm_inject]` to weave pure JVM bytecode without writing a custom
`Engine`:

```rust
use mocha_plugin_sdk::mocha_jvm_inject;

#[mocha_jvm_inject(
    class = "com/example/Service",
    method = "answer",
    descriptor = "()I",
    at = "overwrite",
)]
fn fast_answer() -> i32 {
    42
}
```

For non-`overwrite` insertion points (`head`, `return`, `invoke`), `InjectEngine`
automatically offsets any `let mut` local variable slots above the target
method's `max_locals` so target locals are never overwritten.

## 5. Inline `mocha_plugin_sdk::native!(...)` Blocks (Hybrid Hot/Cold Path)

Inside `#[mocha_fn]`, `#[mocha_class_impl]`, or `#[mocha_jvm_inject]`, embed Rust
native logic directly with `mocha_plugin_sdk::native!(...)` — keeping the hot
path in zero-JNI JVM bytecode and crossing JNI only when a cold branch is hit:

```rust
use mocha_plugin_sdk::mocha_jvm_inject;

#[mocha_jvm_inject(
    class = "com/example/Combat",
    method = "applyDamage",
    descriptor = "(I)I",
    at = "head",
)]
fn guard_damage(damage: i32) -> i32 {
    if damage > 1000 {
        mocha_plugin_sdk::native!({ eprintln!("[Rust] anomaly detected"); });
        let blocked: bool = mocha_plugin_sdk::native!(|damage| -> bool { damage > 5000 });
        if blocked {
            return 0;
        }
    }
    damage
}
```

Supported `mocha_plugin_sdk::native!(...)` forms:
- `mocha_plugin_sdk::native!({ ... })` — no captures, `()` return.
- `mocha_plugin_sdk::native!(|a, b| { ... })` — captures local/parameter variables (types inferred automatically; add `: bool` if you need `bool` instead of `i32`).
- `mocha_plugin_sdk::native!(|a| -> bool { ... })` / `mocha_plugin_sdk::native!(|| -> i32 { ... })` — explicit return type (`bool`, `i32`, `i64`, `f32`, `f64`, `String`, `JvmObject`).
- Capturing `this` maps to `JvmObject`.

When used inside `#[mocha_jvm_inject]`, all lifted native bridge functions are
registered automatically by `register_injects!`.

You can call standalone `#[mocha_native]` functions, `#[mocha_class]` methods,
and `#[mocha_shared]` methods directly from `#[mocha_fn]` /
`#[mocha_class_impl]` / `#[mocha_jvm_inject]` without declaring a `#[mocha_bind]`
trait.

## 6. Zero-JNI Shared State (`#[mocha_shared]`)

For high-frequency state read on every JVM tick and mutated from Rust (e.g.
config toggles or multipliers), declare a `#[mocha_shared]` struct backed by
aligned off-heap memory (`DirectByteBuffer` with native byte order):

```rust
use mocha_plugin_sdk::mocha_shared;

#[mocha_shared(class = "mocha/generated/TickState")]
pub struct TickState {
    pub enabled: bool,
    pub speed: f32,
}
```

- **Rust side** (any thread, 0 JNI, lock-free): `TickState::set_speed(2.5)`, `TickState::enabled()`.
- **JVM side** (`#[mocha_jvm_inject]` or Mixin, 0 JNI, 0 GC): `TickState::speed()`, `TickState::set_enabled(...)`.
- Call `TickState::register(ctx)?` during `init` and provision `TickState::class_builder()` via `PatchBuilder::provision(...)`.

Next: [Step 4: Custom Engines, Modules & Mixin](04-engine-and-module.md).
