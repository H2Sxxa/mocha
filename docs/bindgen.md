# Generated Java Bindings (`mocha bindgen`)

`mocha bindgen` inspects one or more `.jar` archives (including standard Deflate-compressed JARs), `.class` files, or `.class` directories and generates strongly-typed Rust bindings directly consumable by `#[mocha_fn]`, `#[mocha_class]`, `#[mocha_class_impl]`, and `#[mocha_jvm_inject]`.

Generated class and interface bindings emit **proc-macro-free plain Rust** (`pub struct` + `impl`) so large APIs (thousands of classes) check quickly and provide full `rust-analyzer` autocompletion, parameter names, hover docs, and jump-to-definition.

---

## 1. Quick Start

### Multi-JAR into a standalone binding crate (recommended for large APIs)

For large frameworks such as NeoForge + FML + EventBus, generate a dedicated binding crate once and depend on it from your mod crate:

```bash
mocha bindgen \
  neoforge-universal.jar \
  fml_loader.jar \
  bus.jar \
  -o crates/neoforge-bindings \
  --crate-name neoforge-bindings
```

This scaffolds `crates/neoforge-bindings/Cargo.toml` (only if it does not already exist) and writes the full package tree under `crates/neoforge-bindings/src/lib.rs`. Your mod crate gets:

- Full IDE autocompletion across every class, interface, field, method, and `@interface` annotation.
- Zero incremental recompile overhead on the bindings when editing your mod code.

### Multi-file module directory inside an existing crate

```bash
mocha bindgen api.jar extra.jar -o src/bindings
```

Any `-o` path that does not end in `.rs` writes a Rust module directory tree (`src/bindings/mod.rs`, `src/bindings/com/example/api.rs`, etc.). Leaf packages are written directly as `<pkg>.rs` to avoid unnecessary empty folders.

### Single file or stdout (small JARs)

```bash
# Single file (ends with .rs)
mocha bindgen api.jar -o src/bindings.rs

# Print to stdout
mocha bindgen api.jar
```

---

## 2. Inputs & Multi-JAR Merging

You can pass any number of positional inputs:

```bash
mocha bindgen a.jar b.jar build/classes/ Foo.class -o src/bindings
```

- Supported input types: `.jar` (Stored and Deflate), `.class`, and directories of `.class` files (recursively).
- When the same class appears in multiple inputs, the **first input wins**.
- Anonymous inner classes (`Outer$1`), synthetic classes/members, bridge methods, `module-info`, and `package-info` are skipped automatically.

---

## 3. What Gets Generated

### Classes & Interfaces (proc-macro-free)

For each Java class or interface, `mocha bindgen` emits plain Rust with zero `#[mocha_bind]` proc-macro invocations:

```rust
#[derive(Debug, Clone, Copy)]
pub struct ServerTickEvent(pub ::mocha_jvm::JvmObject);

impl ServerTickEvent {
    pub const CLASS_NAME: &'static str = "net/neoforged/neoforge/event/tick/ServerTickEvent";
    pub const DESCRIPTOR: &'static str = "Lnet/neoforged/neoforge/event/tick/ServerTickEvent;";

    /// JVM method `hasTime()Z`.
    #[inline]
    #[allow(unused_variables)]
    pub fn hasTime(this: Self) -> bool {
        ::core::unreachable!("call inside #[mocha_fn] / #[mocha_class]")
    }

    ::mocha_jvm::if_pack! {
        #[doc(hidden)]
        #[inline]
        pub fn __mocha_emit_hasTime(
            code: &mut ::mocha_jvm::mocha_bytecode::CodeBuilder,
        ) -> ::mocha_jvm::__private::JavaValueKind {
            code.invoke_virtual(
                "net/neoforged/neoforge/event/tick/ServerTickEvent",
                "hasTime",
                "()Z",
            );
            ::mocha_jvm::__private::JavaValueKind::Int
        }
    }
}

impl ::mocha_jvm::JvmClass for ServerTickEvent {
    const CLASS_NAME: &'static str = Self::CLASS_NAME;
}
```

- **IDE-visible `pub fn`**: provides full `rust-analyzer` autocompletion, real parameter names, and typed signatures.
- **`#[doc(hidden)] #[inline] __mocha_emit_*`**: gated by `::mocha_jvm::if_pack!` and invoked automatically when `#[mocha_fn]` / `#[mocha_class]` translates `ServerTickEvent::hasTime(event)` into JVM bytecode; `#[inline]` ensures LLVM skips codegen for unused methods.
- **Fields**: public fields generate getters (`Player::health(player)`); non-`final` fields also generate `set_*` setters (`Player::set_health(player, 20.0)`).
- **Overloads**: overloaded Java methods are disambiguated as `damage`, `damage_1`, `damage_2`, each emitting its exact JVM descriptor.
- **Rust keywords**: Java names like `type` or `match` are escaped as `r#type`, `r#match`.

### Type Mapping & External Stubs

| Java Type | Generated Rust Type |
|---|---|
| `boolean`, `byte`, `short`, `char`, `int`, `long`, `float`, `double`, `void` | `bool`, `i8`, `i16`, `u16`, `i32`, `i64`, `f32`, `f64`, `()` |
| `java.lang.String` | `::std::string::String` |
| `java.lang.Object` | `::mocha_jvm::JvmObject` |
| `T[]`, `T[][]` | `::mocha_jvm::Array<T>`, `::mocha_jvm::Array<::mocha_jvm::Array<T>>` |
| Same-package class `Foo` | `Foo` |
| Cross-package class `java.nio.ByteBuffer` | Relative path (`super::...::java::nio::ByteBuffer`) |

Any referenced class not present in your input JARs (such as `java.nio.ByteBuffer` or `net.minecraft.world.level.Level`) automatically gets a lightweight stub struct with `CLASS_NAME` in its package module so every signature compiles cleanly.

### Real Parameter Names

Parameter names are extracted from `.class` metadata in priority order:

1. Java 8+ `MethodParameters` attribute (`javac -parameters`).
2. `Code` → `LocalVariableTable` (`javac -g` debug symbols, accounting for `this` and 2-slot `long`/`double` locals).
3. Fallback to `arg0`, `arg1`, ... only when bytecode is stripped of both attributes.

### Annotations (`@interface`)

Java `@interface` types are emitted as typed `#[mocha_jvm::mocha_annotation("...")]` structs:

- Marker annotation → `pub struct Marker;`
- Single `value()` element → `pub struct Mod(pub &'static str);`
- Multi-element annotation → named struct fields, wrapping elements with `AnnotationDefault` in `Option<T>`.

---

## 4. Using Generated Bindings in `#[mocha_class]`

```rust
use neoforge_bindings::net::neoforged::bus::api::{IEventBus, SubscribeEvent};
use neoforge_bindings::net::neoforged::fml::common::{EventBusSubscriber, Mod};
use neoforge_bindings::net::neoforged::neoforge::event::tick::{
    ServerTickEvent,
};
use mocha_jvm::{mocha_class, mocha_class_impl};

#[mocha_class("dev/mocha/demo/DemoMod")]
#[annotate(Mod("mocha_demo"))]
pub struct DemoMod;

#[mocha_class_impl]
impl DemoMod {
    pub fn new(_mod_bus: IEventBus) -> Self {
        Self
    }
}

#[mocha_class("dev/mocha/demo/DemoEvents")]
#[annotate(EventBusSubscriber { modid: "mocha_demo" })]
pub struct DemoEvents;

#[mocha_class_impl]
impl DemoEvents {
    #[annotate(SubscribeEvent)]
    pub fn on_server_tick(event: ServerTickEvent) -> bool {
        ServerTickEvent::hasTime(event)
    }
}
```

Because `ServerTickEvent` carries `CLASS_NAME` and `DESCRIPTOR` (and implements `JvmType` and `JvmClass`), `#[mocha_class_impl]` automatically emits the exact JVM method descriptor `(Lnet/neoforged/neoforge/event/tick/ServerTickEvent;)Z` required by NeoForge's event bus scanner.

---

## 5. CLI Options & Incremental Regeneration

```text
mocha bindgen [OPTIONS] <INPUTS>...
```

| Flag | Description |
|---|---|
| `<INPUTS>...` | One or more `.jar` files, `.class` files, or `.class` directories. |
| `-o, --output <PATH>` | Output `.rs` file (single-file) or directory (multi-file module tree). Prints to stdout when omitted. |
| `-f, --filter <PREFIX>` | Repeatable package/class prefix filter (dots or slashes, e.g. `-f net.neoforged.neoforge.event`). |
| `--crate-name <NAME>` | Scaffold a standalone Cargo crate (`Cargo.toml` + `src/lib.rs`) at `-o <DIR>`. |
| `--crate-path <CRATE>` | Runtime macro crate path (default `mocha_jvm`; use `mocha_plugin_sdk` inside Mocha Agent plugins). |
| `--include-private` | Include non-public classes, fields, and methods (useful alongside access widening). |

When regenerating into an existing directory:

- **Unchanged files are skipped** (preserving file `mtime` so Cargo incremental builds stay fast).
- **Stale generated files are pruned**: `.rs` files under the output directory that carry the `// Auto-generated by \`mocha bindgen\`` header but are no longer emitted are removed automatically; hand-written files without that header are never touched.
