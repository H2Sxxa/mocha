# Provisioning

Provisioning defines new classes at runtime instead of transforming existing
ones. It replaces hand-written Java helper classes: `mocha-bytecode` emits the
classfile, the patch package carries the bytes, and the agent defines them into
a live JVM with `JNIEnv::DefineClass`.

## When to use it

- Creating an entry point that transform stages or modules can reference.
- Generating `$Helper` classes, extension holders, or registration shims.
- Emitting prebuilt bytecode without compiling Java at build time.

Provisioning does not modify existing classes. Use a native transform stage or
an external engine for that.

## Stage

```json
{
  "schema": "mocha.patch/v1",
  "id": "my-patch",
  "stages": [
    {
      "id": "bridge",
      "order": 10,
      "engine": "provision",
      "mode": "provision",
      "entry": "provision.json"
    }
  ]
}
```

Provision stages run once during apply, before the class hook is enabled, and
ignore `targets`.

## Spec

```json
{
  "host": "net/minecraft/client/Main",
  "classes": [
    {
      "name": "mocha/generated/Items",
      "asset": "classes/Items.chocolate"
    }
  ]
}
```

- `host`: internal name of an already-loaded class. The generated class is
  defined into that class's loader. Omit it to use the bootstrap loader.
- `classes[].name`: internal class name. It must match the asset.
- `classes[].asset`: package-relative classfile bytes. Use the `.chocolate`
  extension; `.class` files are indexed as class overlays.
- `classes[].host`: per-class override of the top-level `host`.
- `classes[].natives`: native methods declared by the class. Every
  `ACC_NATIVE` method in the classfile must be listed here. Each entry has a
  `name` and a JVM `descriptor`.

Repeated applies skip classes this agent has already defined, so the same
package can be applied again safely.

## Generating a patch

```rust
use mocha_bytecode::{
    BranchOp, ClassBuilder, CodeBuilder, MethodSig, MethodSpec, PatchBuilder, Type,
};

let mut hello = CodeBuilder::new();
hello.string("hello").return_object();

let bridge = ClassBuilder::new("mocha/generated/Bridge")
    .method(
        MethodSpec::public_static(
            "hello",
            MethodSig::new([], Type::object("java/lang/String")),
        )
        .code(hello),
    );

PatchBuilder::new("my-patch")
    .provision("net/minecraft/client/Main", bridge)
    .write("patch/my-patch")?;
```

`write` emits the manifest, provision spec, and every `.chocolate` asset in one
call. The files are laid out as:

```text
patch/my-patch/
  mocha.json
  provision.json
  classes/mocha/generated/Bridge.chocolate
```

Use `provision_bootstrap` instead of `provision` to define a class into the
bootstrap loader. `mocha check` parses the spec and validates that each asset
exists, is a classfile, and declares the expected class name.

### Native methods

`ClassBuilder` emits `natives` metadata automatically for methods declared with
`MethodSpec::public_static_native` or
`MethodSpec::public_instance_native`. A generated class can therefore expose a
typed bridge to Rust without a hand-written Java helper:

```rust
let bridge = ClassBuilder::new("mocha/generated/Bridge")
    .method(MethodSpec::public_static_native(
        "hello",
        MethodSig::new([], Type::object("java/lang/String")),
    ));

PatchBuilder::new("native-bridge")
    .provision("java/lang/Object", bridge)
    .write("patch/native-bridge")?;
```

The resulting `provision.json` contains:

```json
{
  "host": "java/lang/Object",
  "classes": [
    {
      "name": "mocha/generated/Bridge",
      "asset": "classes/mocha/generated/Bridge.chocolate",
      "natives": [
        {"name": "hello", "descriptor": "()Ljava/lang/String;"}
      ]
    }
  ]
}
```

At apply time the agent defines the class, keeps a global reference to its
`jclass`, and calls `RegisterNatives`. The function pointers come from plugins:
each plugin registers them through `mocha-plugin-sdk`, which derives the
descriptor from the Rust function signature and generates the JNI thunk. If a
declared native has no registered handler, the apply fails before the class hook
is enabled.

`examples/bridge` and `examples/bridge-plugin` demonstrate the complete path.
The same package works in both launch and attach mode on JDK 8+.

`examples/provision` is a runnable patch. Regenerate it with
`cargo run -p mocha-bytecode --example build_patch -- examples/provision`.
`emit_bridge` is still available when only the raw classfile bytes are needed.

### Building method bodies

`MethodSig` removes raw descriptors from the common path. `CodeBuilder` also
provides typed helpers for the parts that dominated hand-written bytecode:

```rust
let mut pick = CodeBuilder::new();
pick.load_arg(0)
    .if_else(
        BranchOp::Eq,
        |code| {
            code.int(7);
        },
        |code| {
            code.int(9);
        },
    )
    .return_int();
```

- `load_arg(n)` indexes declared parameters; `load_this()` loads the receiver.
- `iload` / `lload` / `fload` / `dload` / `aload` and the matching stores take
  explicit local slots.
- `iadd`, `l2i`, `lcmp`, and the other numeric operations map one-to-one to
  JVM instructions.
- `if_then`, `if_else`, and `while_loop` allocate their own labels; `goto` and
  `branch` remain available for custom control flow.

## Limits

- `mocha-bytecode` computes `max_stack`, `max_locals`, and `StackMapTable`
  frames for classfile version 50 (Java 6) and above. Methods without control
  flow still omit the attribute; `JAVA_5` output never contains one.
- Exception handlers are not exposed by the builder yet. `invokedynamic`
  call sites are available through `CodeBuilder::invoke_dynamic` and
  `BootstrapSpec`; frames are computed for branches and switches without
  handlers.
- The host class must already be loaded when the patch is applied.
- Native handlers must match the JNI ABI exactly and must not unwind across the
  FFI boundary. Wrap fallible handler bodies in `catch_unwind`.
