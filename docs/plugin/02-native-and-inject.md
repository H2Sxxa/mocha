# Step 2: Native Handlers & `#[mocha_inject]`

## 1. Safe Native Handlers (`#[mocha_native]`)

Declare Rust functions with `#[mocha_native(class = "...")]` and register them
in `init` via `register_natives!`:

```rust
use mocha_plugin_sdk::{
    NativeContext, NativeError, PluginContext, mocha_native, mocha_plugin, register_natives,
};

#[mocha_native(class = "acme/generated/Bridge")]
fn hello() -> String {
    "hello from rust".to_string()
}

#[mocha_native(class = "acme/generated/Bridge")]
fn add(left: i32, right: i32) -> i32 {
    left.saturating_add(right)
}

#[mocha_native(class = "acme/generated/Bridge")]
fn with_jni(ctx: &mut NativeContext, input: String) -> Result<String, NativeError> {
    let mut env = ctx.env()?;
    env.find_class("java/lang/String")?;
    Ok(format!("jni:{input}"))
}

#[mocha_plugin(id = "acme.bridge")]
fn init(context: &PluginContext<'_>) -> Result<(), NativeError> {
    register_natives!(context, hello, add, with_jni)?;
    Ok(())
}
```

### Automatic Dynamic Bridge Synthesis

When `mocha-agent` applies a patch, it checks all registered native handlers.
For any class that is **not** already explicitly declared in `provision.json`,
the agent synthesizes a `public static native` class in memory using
`ClassBuilder`, defines it into the bootstrap loader, and binds every method
via `RegisterNatives` automatically. You do not need to ship `.chocolate` files
or `provision.json` for pure native bridge classes.

## 2. One-Step Method Hooking (`#[mocha_inject]`)

To both register a native handler **and** weave a call into an existing Java
method without writing a custom `Engine`, use `#[mocha_inject]` +
`register_injects!`:

```rust
use mocha_plugin_sdk::{NativeError, PluginContext, mocha_inject, mocha_plugin, register_injects};

#[mocha_inject(
    class = "com/example/Service",
    method = "compute",
    descriptor = "(I)I",
    at = "head",
)]
fn on_compute(input: i32) {
    eprintln!("Service.compute({input}) called");
}

#[mocha_plugin(id = "acme.hooks", engines = ["acme-hooks"])]
fn init(context: &PluginContext<'_>) -> Result<(), NativeError> {
    register_injects!(context, "acme-hooks", on_compute)?;
    Ok(())
}
```

Supported `#[mocha_inject]` options:

- `class`: internal target class name (`com/example/Service`).
- `method`: target method name.
- `descriptor`: optional JVM descriptor (empty matches any single overload).
- `at`: `"head"` (default), `"return"`, `"invoke"`, or `"after-invoke"` (for `"overwrite"`, use `#[mocha_jvm_inject]`).
- `invoke_owner` / `invoke_name` / `invoke_descriptor`: target call filter for `"invoke"` / `"after-invoke"`.
- `replace = true`: replaces the matched site instead of inserting before it.
- `bridge = "acme/generated/CustomBridge"`: optional custom bridge class (defaults to `mocha/generated/<CARGO_PKG_NAME>_InjectBridge` so plugins do not collide).
- For zero-JNI JVM bytecode injection (without a native JNI call), use `#[mocha_jvm_inject]` (see Step 3).

### Instance Method `this` Passthrough

To receive the target instance (`this`) in a `#[mocha_inject]` handler, name
the first non-`NativeContext` parameter `this` with type `JvmObject`:

```rust
use mocha_plugin_sdk::{JvmObject, NativeContext, NativeError, mocha_inject};

#[mocha_inject(class = "com/example/Entity", method = "tick", descriptor = "(F)V", at = "head")]
fn on_tick(ctx: &mut NativeContext, this: JvmObject, delta: f32) -> Result<(), NativeError> {
    let mut env = ctx.env()?;
    this.with_jobject(|obj| {
        let hp = env.get_field(obj, "health", "F")?.f()?;
        eprintln!("entity hp={hp}, delta={delta}");
        Ok(())
    })
}
```

`#[mocha_native]` also makes `class = "..."` optional (defaulting to
`mocha/generated/<CARGO_PKG_NAME>_NativeBridge`) and can be called directly from
`#[mocha_fn]` / `#[mocha_class_impl]` / `#[mocha_jvm_inject]` without writing a
`#[mocha_bind]` trait.

Next: [Step 3: Zero-JNI Bytecode (`#[mocha_fn]`, `#[mocha_class]`)](03-zero-jni-jvm.md).
