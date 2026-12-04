# Plugins

Mocha does not embed JavaScript, Python, or other language runtimes. Engines and
language-facing modules are external `cdylib` plugins. A plugin can register
transformation engines, module providers, or both.

The host also registers one built-in module, `mocha/query`, which exposes the
class and member index collected by the class-file hook. Plugins can resolve it
through the host API to build loader-facing APIs.

## Loading

Plugins can be supplied in three ways:

- `--plugin <path>` on the CLI, repeated as needed.
- `MOCHA_PLUGIN_PATH`, using the platform path separator.
- The agent option `plugin=<path>`, which the CLI generates from `--plugin`.

A path may be a library file or a directory containing `dll`, `so`, or `dylib`
files. Plugin directories are expanded deterministically and duplicate paths
are removed.

## Descriptor

Every plugin exports:

```text
mocha_plugin_descriptor_v1
```

The function returns a JSON descriptor:

```json
{
  "id": "mocha.example",
  "abi": 1,
  "requires": [],
  "provides": {
    "engines": ["example"],
    "modules": ["loader/item"]
  }
}
```

The host validates the ABI, requires non-empty IDs, rejects duplicate plugin
IDs, resolves `requires` dependencies, and rejects dependency cycles.

The initialization export is:

```text
mocha_plugin_init_v1(const MochaHostApi *) -> i32
```

An optional shutdown export is:

```text
mocha_plugin_shutdown_v1()
```

## Host API

During initialization the host provides callbacks for:

- obtaining the `JavaVM`
- obtaining the current thread's `JNIEnv`
- registering module providers
- registering engine providers
- registering native method handlers
- resolving a module by ID and scope
- calling a module function
- releasing a returned module value
- logging through the agent
- reading the last host error

The host API is the boundary for plugin-provided language runtimes. A runtime
plugin can expose modules such as `loader/item`; other plugins can resolve and
call those modules through the same API.

## Native Handlers

Use `mocha-plugin-sdk` for the normal native-bridge path. Handlers are safe
Rust functions; the macros generate the JNI thunk, descriptor, panic boundary,
Java exception conversion, and plugin exports.

```rust
use mocha_plugin_sdk::{
    NativeError, PluginContext, mocha_native, mocha_plugin, register_natives,
};

#[mocha_plugin(id = "mocha.example")]
fn init(context: &PluginContext<'_>) -> Result<(), NativeError> {
    register_natives!(context, hello, add, echo)?;
    Ok(())
}

#[mocha_native(class = "mocha/generated/Bridge")]
fn hello() -> String {
    "hello from rust".to_string()
}

#[mocha_native(class = "mocha/generated/Bridge")]
fn add(left: i32, right: i32) -> i32 {
    left + right
}

#[mocha_native(class = "mocha/generated/Bridge")]
fn echo(value: String) -> String {
    format!("rust:{value}")
}
```

The macro derives descriptors from the Rust types:

- `()` → `V`
- `bool` → `Z`
- `i8` / `i16` / `i32` / `i64` → `B` / `S` / `I` / `J`
- `u16` → `C`
- `f32` / `f64` → `F` / `D`
- `String` → `Ljava/lang/String;`

Use `descriptor = "..."` when a custom type needs an explicit JVM descriptor.
Advanced handlers can take `&mut NativeContext`; it is not a Java parameter and
provides access to `JNIEnv` only when needed.

Returning `Result<T, E>` where `E: Into<NativeError>` throws a Java exception on
`Err`. Panics are caught and converted to `java/lang/RuntimeException`. The
`#[mocha_plugin]` macro generates `mocha_plugin_descriptor_v1`,
`mocha_plugin_init_v1`, and `mocha_plugin_shutdown_v1`.

The raw `mocha-plugin-abi` API remains available for engine plugins, custom
language runtimes, and native signatures that need direct control. Registration
is keyed by internal class name, method name, and descriptor; re-registering the
same key replaces the function pointer. The plugin library must stay loaded for
as long as the JVM may call the function pointer, and the agent keeps loaded
plugin libraries alive for its lifetime.

Native handlers run on a JVM thread with the `JNIEnv` supplied by the JVM. They
must not unwind across the FFI boundary. The SDK macros enforce that boundary;
raw ABI users must use `catch_unwind` themselves. The workspace release profile
uses `panic = "unwind"` so a guarded handler can recover instead of aborting the
target JVM.

## Built-in Query Module

The host registers `mocha/query` in global scope. It exposes class metadata
collected from loaded classes and from the class-file hook:

- `classes`: returns every indexed class name and its loader IDs.
- `class`: returns existence, loaders, superclass, interfaces, fields, and
  methods for one class.
- `method`: filters indexed methods by name and optional descriptor.
- `field`: filters indexed fields by name and optional descriptor.

The per-class functions take a JSON request:

```json
{
  "query": "method",
  "arguments": {
    "class": "com.example.Service",
    "method": "value",
    "descriptor": "()I"
  }
}
```

Set `query` to `class`, `method`, or `field`. `class` and `name` are accepted as
the class name. `loader_id` is optional and uses a decimal string in responses.
Metadata is available for classes observed by the hook; classes indexed only
from the loaded-class list report `metadata_available: false`.

The same observed superclass and interface metadata feeds the built-in native
engine's stack-map hierarchy, so plugin-visible class information and native
frame recomputation stay consistent.

## Engine Provider

Use `mocha_plugin_sdk::Engine` and `context.register_engine::<MyEngine>()` for
normal Rust engine plugins. The SDK generates the ABI trampolines, isolates
panics, parses stage metadata, and exposes package assets through `StageAssets`.

At the raw ABI level (`mocha-plugin-abi`), an engine provider supplies:

- `abi_version`
- `id`
- `version`
- `create`
- `targets`
- `transform`
- optional `destroy`
- optional `last_error`

At patch preparation, the host passes:

- the stage description as JSON
- every package file as a path/bytes asset
- a module context containing the host API, `JavaVM`, and current `JNIEnv`

The engine returns its target class set and, for each matching class, either new
class bytes or no change. Returned buffers use the ABI release callback and must
not be freed by the host.

## Module Provider

Use `mocha_plugin_sdk::Module` and `context.register_module::<MyModule>()` for
normal Rust module providers. The SDK manages instance lifetime, owned value
release, and `HostClient` calls with RAII value cleanup.

At the raw ABI level (`mocha-plugin-abi`), a module provider supplies:

- `abi_version`
- `id`
- `version`
- `scope`
- `create`
- `call`
- optional `destroy`
- optional `last_error`
- optional `release_value`

Modules are resolved by `(id, scope)`, with global scope as a fallback. Values
can carry null, boolean, integer, float, bytes, JSON, or an opaque handle. The
host copies returned byte and JSON values before releasing them.

## Plugin Template

`examples/plugin-template` is the starting point for a distributable plugin.
It demonstrates all three plugin extension points through `mocha-plugin-sdk`
without raw `unsafe` ABI boilerplate:

- safe native handlers (`#[mocha_native]`)
- the `template` engine provider (`mocha_plugin_sdk::Engine`)
- the `template/info` module provider (`mocha_plugin_sdk::Module`)

The template's `build.rs` generates the provisioned bridge class, the patch
manifest, the engine entry file, the sample harness classes, and a
`plugin.json` package manifest.

`build.rs` cannot reliably copy the final plugin library because Cargo runs it
before linking the `cdylib`. Keep asset generation in `build.rs` and copy the
library in your release job. Set `MOCHA_PLUGIN_TEMPLATE_OUT` when you want the
generated assets in a stable directory:

```powershell
$env:MOCHA_PLUGIN_TEMPLATE_OUT = '.\target\plugin-template-package'
cargo build -p mocha-plugin-template
```

The generated layout is:

```text
target/plugin-template-package/
  plugin.json
  patch/
    mocha.json
    provision.json
    template.json
    classes/mocha/generated/TemplateBridge.chocolate
  sample/classes/
    mocha/template/Host.class
    mocha/template/Harness.class
```

The patch contains two stages. The generated `provision` stage defines
`mocha/generated/TemplateBridge` and binds its native methods. The `template`
stage prints a line from the plugin engine before `mocha.template.Host.message`
runs.

After building, copy the platform library from `target/debug` next to the
generated package and run the sample:

```powershell
.\target\debug\mocha.exe `
  --agent-lib .\target\debug\mocha_agent.dll `
  --plugin .\target\debug\mocha_plugin_template.dll `
  launch --patch .\target\plugin-template-package\patch -- `
  -cp .\target\plugin-template-package\sample\classes mocha.template.Harness
```

When copying the template into a new project, rename the package, plugin ID,
engine/module IDs, generated class, and patch ID together. The IDs are part of
the descriptor, manifest, and native registration keys.

## ASM Plugin

`plugins/asm` demonstrates a real engine plugin. It provides the `asm` engine,
loads its Java host class and ASM jars in the target JVM, and implements the
same JSON transform specification and instruction set as the built-in native
engine. Build it with `cargo build -p mocha-asm-plugin` and pass the resulting
library through `--plugin`.

## Threading and Ownership

- The host passes the `JNIEnv` for the thread that invokes plugin code.
- The current plugin engine host serializes transform calls per engine instance.
- Module byte and JSON values are copied by the host at the call boundary.
- Plugins own the buffers they return until the registered release callback is
  invoked by the host.
- Plugin loading and dependency ordering happen inside the target JVM process,
  so library ABI and architecture must match the target JVM.
