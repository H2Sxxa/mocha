# Step 1: Layout, `.class` Overlays & `.chocolate` Explained

## 1. Package Directory Layout

A patch package is a plain directory. Every file inside it contributes to the
package's deterministic SHA-256 content hash:

```text
my-patch/
  mocha.json                                  # manifest (mocha.patch/v1)
  provision.json                              # optional: new classes to DefineClass
  classes/
    mocha/generated/Helper.chocolate          # newly provisioned classfile bytes
  native.json                                 # optional: engine config / DSL entry
  com/example/Service.class                   # optional: class overlay
```

Paths referenced by `mocha.json` or `provision.json` must be relative to the
package root and must not escape it (`..` or absolute paths are rejected).

## 2. What Is a `.chocolate` File?

**A `.chocolate` file is a 100% standard JVM `.class` bytecode file** — only
its filename extension is changed from `.class` to `.chocolate`.

### Why Does Mocha Use `.chocolate` Instead of `.class`?

Mocha scans every file in a patch directory and treats **`.class`** and
**`.chocolate`** very differently:

| Extension | Role | How `mocha-agent` Loads It |
| --- | --- | --- |
| **`.class`** | **Class Overlay** (replaces an *existing* class) | Automatically indexed at package load time; intercepts that class in `ClassFileLoadHook` (or `RedefineClasses` under JDWP) and replaces its bytes *before* stages run. |
| **`.chocolate`** | **Provisioned Class** (defines a *brand-new* helper class) | Ignored by the overlay scanner; explicitly referenced by `provision.json` and defined once into a target `ClassLoader` via `JNIEnv::DefineClass`. |

If a newly generated helper class (such as a `#[mocha_jvm_class]` or
`#[mocha_shared]` class) were saved with a `.class` extension, Mocha would
mistakenly treat it as a class overlay expecting an existing class to be
retransformed. Giving it the `.chocolate` extension makes the intent explicit
and prevents accidental overlay collisions.

> [!NOTE]
> You do **not** need `.chocolate` files for pure `#[mocha_native]` bridge
> classes—`mocha-agent` synthesizes and binds those automatically in memory.
> You only need `.chocolate` (via `PatchBuilder::provision`) for custom
> generated classes like `#[mocha_jvm_class]` or `#[mocha_shared]`.

## 3. `mocha.json` Manifest (`mocha.patch/v1`)

```json
{
  "schema": "mocha.patch/v1",
  "id": "example-patch",
  "stages": [
    {
      "id": "provision",
      "order": 0,
      "engine": "provision",
      "mode": "provision",
      "entry": "provision.json"
    },
    {
      "id": "hooks",
      "order": 100,
      "engine": "my-hooks",
      "targets": ["com.example.Service"]
    }
  ]
}
```

### Top-Level Fields
- `schema`: `"mocha.patch/v1"` (default when omitted).
- `id`: patch identifier (defaults to the directory name).
- `stages`: ordered list of transformation or provisioning stages. Unknown
  fields are rejected.

### Stage Fields
- `id`: unique, non-empty stage identifier.
- `order`: ascending execution order (ties broken by `id`).
- `engine`: required engine ID. Built-ins are `native` and `provision`; other
  IDs (`mixin`, `asm`, or your `register_injects!` / `Engine` ID) come from
  loaded plugins.
- `entry`: optional package-relative file passed to the engine (`provision`,
  `native`, `mixin`, and `asm` require it).
- `targets`: optional class names; when omitted for `native` / `asm` /
  `register_injects!`, targets are derived automatically.
- `mode`: `runtime` (default), `precompiled`, or `provision`.
- `options`: arbitrary JSON forwarded to plugin engines.

## 4. `provision.json` Specification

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
  the defined class (omit for the bootstrap loader; may be overridden per entry).
- `classes[].name`: internal class name (must match the `.chocolate` bytecode).
- `classes[].asset`: package-relative `.chocolate` path.
- `classes[].natives`: every `ACC_NATIVE` method declared by the classfile;
  bound via `RegisterNatives` against handlers registered by plugins.
- Provision stages run once before `ClassFileLoadHook` is enabled, and repeated
  applies skip already-defined classes safely.

## 5. Content Hash & Idempotency

Mocha hashes sorted relative paths and file contents across the entire patch
directory into `mocha.agent.patch_hash`. Re-applying an identical patch to a JVM
that already has that hash active is detected and reused automatically (pass
`-f/--force` to `mocha apply` to force re-application).

Next: [Step 2: Programmatic Generation & Where Code Lives](02-programmatic-generation.md).
