# Patch Packages

A patch package is a directory. Mocha reads the directory recursively, indexes
every file, and treats every `.class` file as a class overlay.

## Layout

```text
my-patch/
  mocha.json
  native.json
  com/example/Service.class
```

All files participate in the package content hash. Paths in the manifest must
be relative to the package directory and must not escape it.

## Manifest

```json
{
  "schema": "mocha.patch/v1",
  "id": "example-patch",
  "stages": [
    {
      "id": "print-on-call",
      "order": 100,
      "engine": "native",
      "entry": "native.json",
      "targets": ["com.example.Service"]
    }
  ]
}
```

The manifest fields are:

- `schema`: must be `mocha.patch/v1` when present. It defaults to that value.
- `id`: patch identifier. If omitted, Mocha uses the directory name.
- `stages`: ordered transformation stages.

Each stage has:

- `id`: unique, non-empty stage identifier.
- `order`: execution order, ascending. Equal orders are ordered by stage ID.
- `engine`: required engine ID. `native` and `provision` are built in; other
  IDs, including `asm`, come from plugins.
- `entry`: optional package-relative file passed to the engine. The native and
  ASM engines require it.
- `targets`: optional fully qualified class names. For native and ASM stages, an
  empty list is derived from the transforms in the entry file.
- `mode`: accepted as `runtime` or `precompiled` stage metadata. The current
  execution path uses the runtime transform pipeline for both values.
  `provision` marks a stage that defines generated classes instead of
  transforming existing ones; see [Provision Stages](#provision-stages).
- `options`: arbitrary JSON included in the stage description passed to plugin
  engines.
- `imports`: reserved for module binding metadata. It is validated but not
  consumed by the current host.

Unknown manifest fields are rejected.

## Class Overlays

Every `.class` file in the package is parsed and indexed by its internal class
name. Class overlays replace the class bytes before stages run.

Generated classfiles for provision stages must use the `.chocolate` extension so
they are not indexed as overlays.

Provisioned classes may declare native methods in `provision.json`. The agent
binds them to plugin-provided Rust handlers with `RegisterNatives`; see
[Provision Stages](#provision-stages) and the
[Plugin Authoring Guide](plugin/02-native-and-inject.md).

- Duplicate internal class names anywhere in the package are an error.
- The class file major version and member counts are available through
  `mocha check`.
- JDWP can apply class overlays only to already-loaded classes and does not
  execute stages.

## Content Hash and Idempotency

The hash covers the manifest, class overlays, engine entries, and every other
file in the package, using sorted relative paths and file contents. Reapplying
the same package to a JVM with a matching active Mocha state is reported as a
reuse rather than a second transform.

## Built-in Native Engine

A native stage points `entry` at a JSON transform specification:

```json
{
  "transforms": [
    {
      "class": "com.example.Service",
      "method": "value",
      "descriptor": "()I",
      "at": "head",
      "instructions": [
        {
          "op": "get-static",
          "owner": "java/lang/System",
          "name": "out",
          "descriptor": "Ljava/io/PrintStream;"
        },
        {
          "op": "ldc-string",
          "value": "Service.value() called"
        },
        {
          "op": "invoke-virtual",
          "owner": "java/io/PrintStream",
          "name": "println",
          "descriptor": "(Ljava/lang/String;)V"
        }
      ]
    }
  ]
}
```

### Transform fields

- `class`: binary class name. Dots and slashes are both accepted.
- `method`: method name.
- `descriptor`: optional JVM method descriptor. An empty descriptor matches
  every overload with that name.
- `at`: insertion point.
- `slice`: optional `[start, end]` half-open range over the ordered matching
  insertion sites.
- `ordinal`: optional zero-based index within the sliced sites. `slice` is
  applied first, then `ordinal`.
- `replace`: when true, the instructions replace each selected site instead
  of being inserted next to it. Replacement is supported at `return`,
  `invoke`, and `index` sites; `head`, `after invoke`, and `after index` are
  insertion-only.
- `instructions`: symbolic instructions to insert.

### Insertion points

- `"head"`: before the first real bytecode instruction.
- `"return"`: before every return instruction in the method.
- `{"invoke": {"owner": "...", "name": "...", "descriptor": "..."}}`: before
  every matching method invocation. `owner` and `descriptor` are optional
  filters; `name` is required. Add `"after": true` to insert immediately after
  each match instead.
- `{"index": 12, "after": false}`: before or after the instruction at this
  zero-based index. Labels and other non-instruction entries are not counted.

### Instructions

- `label`, `branch` (`eq`, `ne`, `lt`, `ge`, `gt`, `le`, `icmp-eq`, `icmp-ne`,
  `icmp-lt`, `icmp-ge`, `icmp-gt`, `icmp-le`, `acmp-eq`, `acmp-ne`, `null`,
  `non-null`, `goto`; non-`goto` branches use the 16-bit form)
- `ldc-string`, `ldc-int`, `ldc-long`, `ldc-float`, `ldc-double`
- `load-args`: load all method arguments in declaration order
- `load-arg`: load one method argument by logical index
- `load-receiver`: load `this`; valid only in instance methods
- `load-local`, `store-local`: access a local slot with an explicit JVM type
- `invoke-static`, `invoke-virtual`, `invoke-interface`, `invoke-special`
- `get-static`, `get-field`, `put-static`, `put-field`
- `new`, `new-array`, `check-cast`, `instance-of`
- `raw`: emit a whitelisted JVM instruction by name. Arithmetic, conversion,
  and comparison instructions are available, including `iadd`, `isub`, `imul`,
  `ladd`, `fadd`, `dadd`, `i2l`, `d2i`, `i2b`, `lcmp`, `fcmpl`, and `dcmpg`.
- `invoke-dynamic`: emit an `invokedynamic` call site. `bootstrap` describes
  the bootstrap method handle and its static arguments (`string`, `int`,
  `long`, `float`, `double`, `class`, `method-type`, `method-handle`).
- `lambda`: emit a `LambdaMetafactory.metafactory` call site. Use
  `implementation` to point at an existing method handle, or `body` to have
  the engine materialize a static synthetic method. `captured` lists
  the descriptors of values already on the operand stack; `instantiated`
  defaults to `sam`.
- `return`, `return-int`, `return-long`, `return-float`, `return-double`,
  `return-object`
- `pop`, `dup`

For example, a conditional skip within an inserted sequence is written as:

```json
{"op": "load-receiver"},
{"op": "branch", "kind": "non-null", "target": "after"},
{"op": "ldc-string", "value": "unexpected"},
{"op": "label", "name": "after"}
```

A lambda with an inline body:

```json
{
  "op": "lambda",
  "interface": "java/util/function/IntSupplier",
  "method": "getAsInt",
  "sam": "()I",
  "body": [
    {"op": "ldc-int", "value": 7},
    {"op": "return-int"}
  ]
}
```

The lambda factory descriptor is derived from `captured` and `interface`, so a
lambda that captures one `int` uses a descriptor such as
`(I)Ljava/util/function/IntUnaryOperator;`. The same shape is available to the
Rust builder through `CodeBuilder::invoke_dynamic` and `BootstrapSpec`.

An inline `body` is emitted as a generated static synthetic method in the
target class. JVMTI retransformation cannot add methods to an already-loaded
class, so attach-time stages must use `implementation` to point at an existing
method handle. Patches applied through `launch` or during class loading can use
`body`. Mocha reports `JVMTI_ERROR_UNSUPPORTED_REDEFINITION_METHOD_ADDED` with
this explanation when an attach-time patch tries to add methods.

The instruction list is a small bytecode insertion DSL, not arbitrary ASM source.
Instructions are emitted in order. Labels are local to one inserted sequence;
branches may target labels inside that sequence, but not arbitrary offsets in
the host method. Use an external engine plugin for exception-region editing,
locals capture, or other transformations that need a full CFG editor.

The native engine edits class bytes directly in Rust. It relocates branch
targets, exception ranges, line and local-variable tables, and stack-map
offsets. When an insertion adds branches, writes local variables, or changes
the net operand-stack depth at the insertion point, it recomputes the method's
`StackMapTable` with the verifier supplied by `ristretto_classfile`. Stack
neutral insertions without branches or local writes preserve and relocate the
existing frames.

## ASM Plugin Engine

`plugins/asm` is an external plugin that provides the `asm` engine. It accepts
the same JSON transform specification and instruction set as the native
engine, but performs the edit through ASM in a JVM host class. Build the
plugin and pass its library with `--plugin`:

```sh
cargo build -p mocha-asm-plugin
mocha --plugin target/debug/mocha_asm_plugin.dll apply \
  --pid 1234 --patch path/to/asm-patch --backend native-agent
```

Use the ASM engine when a stage needs ASM-specific behavior or when the target
JVM already has a suitable ASM-based workflow. The native engine has no Java or
ASM runtime dependency. The ASM engine computes stack-map frames with ASM and
resolves common superclasses through the thread context class loader, falling
back to `java/lang/Object` when a type cannot be loaded.

## Provision Stages

Provision stages define new helper classes at runtime via `JNIEnv::DefineClass`
instead of transforming existing ones. Note that for pure `#[mocha_native]`
bridge classes, `mocha-agent` synthesizes and binds them automatically in
memory—you only need an explicit `provision` stage for custom generated classes
(e.g., `#[mocha_jvm_class]` or `#[mocha_shared]`).

```json
{
  "id": "bridge",
  "order": 10,
  "engine": "provision",
  "mode": "provision",
  "entry": "provision.json"
}
```

Example `provision.json`:

```json
{
  "host": "com/example/Main",
  "classes": [
    {
      "name": "mocha/generated/Helper",
      "asset": "classes/mocha/generated/Helper.chocolate",
      "natives": [
        { "name": "hello", "descriptor": "()Ljava/lang/String;" }
      ]
    }
  ]
}
```

- `host`: internal name of an already-loaded class whose `ClassLoader` receives
  the defined class (omit for the bootstrap loader; may be overridden per class).
- `classes[].asset`: package-relative path with `.chocolate` extension (so it
  is not indexed as a `.class` overlay).
- `classes[].natives`: every `ACC_NATIVE` method declared by the classfile;
  bound via `RegisterNatives` against handlers registered by plugins.
- Repeated applies skip classes already defined by this agent.

In Rust, `mocha_bytecode::PatchBuilder::provision` + `ClassBuilder` emit
`mocha.json`, `provision.json`, and `.chocolate` assets automatically.

## Stage Composition

Stages run in `order` sequence. The class overlay, when present, is the input
to the first matching stage. Each stage receives the previous stage's output
for the same class. A stage may return no new bytes, in which case the current
bytes are unchanged.
