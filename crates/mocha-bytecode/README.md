# `mocha-bytecode`

**Pure-Rust JVM classfile synthesis, bytecode patching, `StackMapTable` recomputation, and `.jar` packaging — with zero `javac` or JVM runtime dependency.**

## Features

- **`ClassBuilder` & `CodeBuilder`** — build verified JVM `.class` files from scratch (`super_class`, `interface`, `FieldSpec`, `MethodSpec`, `AnnotationSpec` / `RuntimeVisibleAnnotations`, `if`/`while` structured control flow, `invokedynamic` / `BootstrapSpec`, automatic `max_stack`, `max_locals`, and `StackMapTable`).
- **`ClassPatcher`** — parse and weave existing `.class` bytes (`head`, `return`, `invoke`, `after-invoke`, `index`, `replace`, `overwrite`, access widening) with automatic branch/exception/debug relocation and `StackMapTable` recomputation.
- **`JarBuilder`** — zero-dependency `.jar` archive reader, writer, and offline `.class` transformer (`transform_classes`).
- **`PatchBuilder` & `PluginPackageBuilder`** — emit `mocha.patch/v1` packages and plugin bundles.

## Quick Example

```rust
use mocha_bytecode::{
    AnnotationSpec, ClassBuilder, CodeBuilder, JarBuilder, MethodSig, MethodSpec, Type,
};

let mut code = CodeBuilder::new();
code.load_arg(0).int(2).imul().return_int();

let class = ClassBuilder::new("demo/MathHelper")
    .annotation(AnnotationSpec::new("demo/Generated").value("mocha"))
    .method(
        MethodSpec::public_static("doubleIt", MethodSig::new([Type::Int], Type::Int))
            .code(code),
    );

JarBuilder::new()
    .add_class(class)?
    .write("target/math-helper.jar")?;
```

For higher-level Rust-to-JVM macros (`#[mocha_class]` + `#[mocha_class_impl]`, `#[mocha_fn]`, `#[mocha_native]`, `#[mocha_shared]`), see [`mocha-jvm`](../mocha-jvm/README.md).
