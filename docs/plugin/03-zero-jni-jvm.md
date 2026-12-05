# Step 3: Zero-JNI Bytecode (`#[mocha_jvm]`)

For hot paths where crossing the JNI boundary is undesirable, `mocha-plugin-sdk`
provides compile-time Rust-to-JVM-bytecode macros. The generated code runs
100% inside the JVM (0 JNI) and can be inlined by HotSpot's C2 JIT.

## 1. Standalone Bytecode Functions (`#[mocha_jvm]`)

`#[mocha_jvm]` compiles a Rust function into a builder returning
`mocha_bytecode::CodeBuilder`:

```rust
use mocha_plugin_sdk::mocha_jvm;

#[mocha_jvm]
fn log_entry(#[rust] message: &str) {
    println!(message);
}

#[mocha_jvm]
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
- `println!(expr)` automatically selects the matching `PrintStream.println`
  overload.
- Unsupported Rust syntax fails fast at compile time with spanned compiler
  errors.

## 2. Calling Java Methods and Fields Inside `#[mocha_jvm]`

### Reusable Cross-Module Java Bindings (`#[mocha_java]`)

Declare Java class or interface bindings once on a `trait` in any module or
crate, then import and call them from any `#[mocha_jvm]`, `#[mocha_jvm_class]`,
or `#[mocha_inject(..., jvm = true)]` function without writing JVM descriptors
by hand:

```rust
use mocha_plugin_sdk::{mocha_java, mocha_jvm};

#[mocha_java("java/lang/Math")]
pub trait JMath {
    fn max(a: i32, b: i32) -> i32; // no &self -> invokestatic (II)I
}

#[mocha_java("java/lang/String")]
pub trait JString {
    fn length(&self) -> i32; // &self -> invokevirtual ()I

    #[java(name = "startsWith")]
    fn starts_with(&self, prefix: String) -> bool;
}

// For Java interfaces, use `#[mocha_java(interface = "java/util/List")]`.

#[mocha_jvm]
fn clamp_with_len(a: i32, b: i32, text: String) -> i32 {
    let max: i32 = JMath::max(a, b);
    let len: i32 = JString::length(text);
    println!(JMath::max(max, len));
    max + len
}
```

### Low-Level Java Helpers

For one-off calls or field access without a binding trait, `#[mocha_jvm]` also
supports `invoke_static`, `invoke_virtual`, `invoke_interface`,
`invoke_special`, `get_static`, `put_static`, `get_field`, `put_field`,
`new_object`, `check_cast`, and `instance_of`.

## 3. Pure-JVM Helper Classes (`#[mocha_jvm_class]`)

Use `#[mocha_jvm_class("...")]` on an inline `mod` so sibling functions can
call each other directly (compiled to `invokestatic`):

```rust
use mocha_plugin_sdk::mocha_jvm_class;

#[mocha_jvm_class("acme/generated/MathHelper")]
mod math {
    pub fn double(x: i32) -> i32 {
        x * 2
    }

    pub fn calc(n: i32) -> i32 {
        let mut acc = 0;
        let mut i = 0;
        while i < n {
            acc += double(i);
            i += 1;
        }
        acc
    }
}

// Produces a verified JVM .class byte vector:
let class_bytes = math::build_bytes()?;
```

## 4. Zero-JNI Injection & Overwrite (`#[mocha_inject(..., jvm = true)]`)

Combine `#[mocha_inject]` with `jvm = true` to weave pure JVM bytecode without
writing a custom `Engine`:

```rust
#[mocha_inject(
    class = "com/example/Service",
    method = "answer",
    descriptor = "()I",
    at = "overwrite",
    jvm = true,
)]
fn fast_answer() -> i32 {
    42
}
```

For non-`overwrite` insertion points (`head`, `return`, `invoke`), `InjectEngine`
automatically offsets any `let mut` local variable slots above the target
method's `max_locals` so target locals are never overwritten.

Next: [Step 4: Custom Engines, Modules & Mixin](04-engine-and-module.md).
