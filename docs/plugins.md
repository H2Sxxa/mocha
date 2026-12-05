# Plugins & Host ABI

Mocha does not embed JavaScript, Python, or other language runtimes. Engines
and language-facing modules are external `cdylib` plugins loaded into the
target JVM process.

> For a step-by-step Rust plugin tutorial (`#[mocha_native]`, `#[mocha_inject]`,
> `#[mocha_jvm_inject]`, `#[mocha_shared]`, `Engine`, `Module`), see the
> [Plugin Authoring Guide](plugin/README.md). This page documents plugin
> loading, the raw C ABI (`mocha-plugin-abi`), and built-in host modules.

## Loading Plugins

Plugins can be supplied in three ways:

- `-p` / `--plugin <path>` on the CLI (repeatable).
- `MOCHA_PLUGINS` (CLI) or `MOCHA_PLUGIN_PATH` (agent), separated by the
  platform path separator (`;` on Windows, `:` on Unix).
- Agent option `plugin=<path>` (generated automatically by the CLI).

A path may be a library file (`.dll`, `.so`, `.dylib`) or a directory of
plugins (expanded deterministically and deduplicated). Inspect any plugin
offline with `mocha plugin <path>`.

## Plugin C ABI (`ABI_VERSION = 1`)

Every plugin `cdylib` exports:

- `mocha_plugin_descriptor_v1() -> MochaSlice` — returns a UTF-8 JSON descriptor:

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

- `mocha_plugin_init_v1(host: *const MochaHostApi) -> i32` — registers engines,
  modules, and native handlers; non-zero return aborts loading and rolls back
  previously initialized plugins.
- `mocha_plugin_shutdown_v1()` (optional) — cleanup hook.

The host validates `abi == 1`, rejects empty or duplicate plugin IDs, resolves
`requires` topologically, and rejects missing dependencies or cycles.

### Host API (`MochaHostApi`)

During `init`, the host passes callbacks for:

- `java_vm` / `jni_env`: access to the current JVM and thread `JNIEnv`.
- `register_engine` / `register_module`: register transformation engine and
  module vtables.
- `register_native`: register a native method pointer keyed by
  `(class, method, descriptor)` (idempotent; re-registering updates the pointer).
- `resolve_module` / `call_module` / `release_value`: inter-plugin module calls.
- `log` / `last_error`: structured host logging and error reporting.

### Engine & Module Vtables

For Rust plugins, prefer the safe `mocha_plugin_sdk::Engine` and `Module`
traits. At the raw ABI level:

- `MochaEngineProvider` supplies `abi_version`, `id`, `version`, `create`,
  `targets`, `transform`, and optional `destroy` / `last_error`. Returned class
  byte buffers are owned by the plugin until the host invokes their release
  callback.
- `MochaModuleProvider` supplies `abi_version`, `id`, `version`, `scope`,
  `create`, `call`, and optional `destroy` / `last_error` / `release_value`.
  Modules resolve by `(id, scope)` with `Global` fallback. Values carry null,
  boolean, integer, float, bytes, JSON, or an opaque handle.

### Threading & Unwind Safety

- The host passes the `JNIEnv` for the invoking JVM thread and serializes
  `transform` calls per engine instance.
- Loaded plugin libraries stay resident for the lifetime of the agent so
  registered native function pointers remain valid.
- Code called across FFI **must not unwind** into the JVM. `mocha-plugin-sdk`
  wraps all entry points in `catch_unwind`; raw ABI users must guard panics
  themselves. The workspace release profile uses `panic = "unwind"` so guarded
  handlers recover instead of aborting the target JVM.

## Built-in Host Modules

The agent registers two global modules automatically:

### `mocha/query`

Bounded JVMTI class and member metadata index collected from loaded classes and
`ClassFileLoadHook` (feeds the native engine's `StackMapTable` hierarchy as
well):

| Function | Request | Response |
| --- | --- | --- |
| `classes` | *(none)* | All indexed class names and loader IDs |
| `class` | `{"query":"class","arguments":{"class":"com.example.Service"}}` | Existence, loaders, superclass, interfaces, fields, methods |
| `method` | `{"query":"method","arguments":{"class":"...","method":"value","descriptor":"()I"}}` | Matching methods |
| `field` | `{"query":"field","arguments":{"class":"...","field":"count","descriptor":"I"}}` | Matching fields |

`loader_id` is optional (decimal string in responses). Classes indexed only
from the loaded-class list report `metadata_available: false`.

### `mocha/runtime`

Exposes Mocha agent state, OS process launch environment, JVM properties, and
environment variables:

| Function | Argument | Response |
| --- | --- | --- |
| `info` | *(none)* | Combined `{ "agent", "process", "jvm" }` snapshot |
| `agent` | *(none)* | Agent `version`, `abi_version`, `mode`, `persistent`, `endpoint`, `status`, `patch_id`, `patch_hash` |
| `process` | *(none)* | OS `pid`, `os`, `arch`, `executable`, `cwd`, `cmdline` |
| `jvm` | *(none)* | `version`, `specification_version`, `vm_name`, `vm_vendor`, `vm_version`, `home`, `user_dir`, `command`, `class_path` |
| `property` | key (bytes or JSON string / `{"key":"..."}`) | `{ "key", "value" }` from JVMTI `GetSystemProperty` |
| `env` | key (bytes or JSON string / `{"key":"..."}`) | `{ "key", "value" }` from process environment |

## Bundled External Plugins

- **`plugins/mixin`** (`mocha-mixin-plugin`): pure-Java `@Mixin`, `@Inject`,
  `@Redirect`, `@ModifyReturnValue`, and `@Overwrite` engine woven in Rust with
  zero classpath pollution and full Attach support.
- **`plugins/asm`** (`mocha-asm-plugin`): ASM-backed engine accepting the same
  JSON transform DSL as the built-in `native` engine, computing frames via
  ASM's `ClassWriter`.
- **`examples/plugin-template`**: complete reference crate exercising
  `#[mocha_native]`, `Engine`, `Module`, and `PluginPackageBuilder`.
