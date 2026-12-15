# Access Widening & Field Bindings (`#[mocha_bind]`)

`#[mocha_bind]` can both bind Java fields/methods for zero-JNI bytecode calls
**and** generate `ClassAccessWiden` rules (similar to Fabric Access Widener) to
make `private`/`final` classes, methods, or fields public and mutable/extendable
at class-load time:

```rust
use mocha_bytecode::ClassPatcher;
use mocha_jvm::mocha_bind;

#[mocha_bind("com/example/SecretBox", widen = "extendable")]
pub trait SecretBox {
    #[java(field, widen = "mutable")]
    fn count(&self) -> i32;

    #[java(field = "count", setter)]
    fn set_count(&self, value: i32);

    #[java(widen = "accessible")]
    fn internal_reset(&self);
}

// Inside a custom Engine::transform (or offline JarBuilder::transform_classes):
pub fn widen_secret_box(class_bytes: &[u8]) -> Result<Vec<u8>, mocha_bytecode::BuildError> {
    let mut patcher = ClassPatcher::parse(class_bytes)?;
    let spec = SecretBox::widen_spec();
    patcher.apply_widen(&spec)?;
    patcher.finish()
}
```

## Supported `widen` Modes

| Target | Mode | Effect |
| --- | --- | --- |
| Class | `"accessible"` | Makes class `public` |
| Class | `"extendable"` | Makes class `public` and removes `final` |
| Method | `"accessible"` | Makes method `public` |
| Method | `"extendable"` | Makes method `public` and removes `final` |
| Field | `"accessible"` | Makes field `public` |
| Field | `"mutable"` | Makes field `public` and removes `final` |

> [!NOTE]
> Access widening modifies class/member flags, so it applies at **Launch /
> class-load time** or during **offline AOT JAR patching** (JVMTI Attach
> `RetransformClasses` cannot change modifiers on already-loaded classes).
