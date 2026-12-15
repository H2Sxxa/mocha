# Architecture

Mocha is organized as a Rust workspace split into CLI, core library, JVMTI
agent, bytecode engine, plugin ABI/macros/SDK, and external plugins.

## Workspace Crates

| Crate | Role |
| --- | --- |
| `crates/mocha-cli` | CLI (`sniff`, `check`, `apply`, `launch`, `doctor`, `plugin`, `init`). |
| `crates/mocha-core` | Process discovery, patch loading & SHA-256 hashing, control channel (`mocha-control/v1`), and backends (`native-agent`, `jdwp`, `mock`). |
| `crates/mocha-patch-schema` | Shared `mocha.patch/v1` manifest and stage schema types. |
| `crates/mocha-bytecode` | Fluent `ClassBuilder` / `CodeBuilder` synthesis, `ClassPatcher` native bytecode editor, `JarBuilder`, and `PluginPackageBuilder`. |
| `crates/mocha-agent` | Native JVMTI agent (`cdylib`) running inside the target JVM. |
| `crates/mocha-plugin-abi` | Versioned C ABI (`ABI_VERSION = 1`) between agent and external plugins. |
| `crates/mocha-jvm-macros` | Standalone proc-macros (`#[mocha_native]`, `#[mocha_shared]`, `#[mocha_class]`, `#[mocha_class_impl]`, `#[mocha_fn]`, `#[mocha_bind]`, `#[mocha_jvm_inject]`, `#[mocha_inject]`, `register_natives!`, `inject_hooks!`). |
| `crates/mocha-jvm` | Standalone Rust ↔ JVM hybrid authoring crate (`NativeContext`, `NativeRegistrar`, `SharedState`, `mocha_jni_onload!`, `JvmJarBuilder`, offline AOT patching) with zero `mocha-agent` dependency. |
| `crates/mocha-plugin-macros` | Mocha Agent plugin entry-point macro (`#[mocha_plugin]`). |
| `crates/mocha-plugin-sdk` | Thin Mocha Agent plugin host layer on top of `mocha-jvm` + `mocha-plugin-abi` (`PluginContext`, `Engine`, `Module`, `HostClient`, `QueryClient`, `RuntimeClient`). |
| `plugins/mixin` | Pure-Java `@Mixin` / `@Inject` / `@Redirect` / `@ModifyReturnValue` / `@Overwrite` engine plugin. |
| `plugins/asm` | External ASM engine plugin backed by a JVM host class. |
| `examples/custom-syntax-macros` / `examples/custom-syntax` | Downstream proc-macro syntax extension registering a custom `match` rule on `SyntaxRegistry`. |
| `examples/plugin-template` | Starter plugin demonstrating native handlers, custom engine, module, and `PluginPackageBuilder`. |

## Agent Layered Architecture (`mocha-agent`)

`mocha-agent` follows a strict acyclic module DAG:

```text
lifecycle/   (Agent_OnLoad, Agent_OnAttach, control handshake, apply orchestration)
    │
    ▼
transform/   (ClassFileLoadHook, persistent pipeline, provisioning, dynamic native bridges)
    │
    ▼
plugin/      (cdylib loader, dependency topo-sort, Engine & Module host adapters)
    │
    ├──► engine/    (built-in `native` bytecode engine)
    ├──► builtins/  (shared ABI glue, `mocha/query` bounded index, `mocha/runtime`)
    │
    ▼
jvm/         (JVMTI/JNI wrappers, agent global state, `mocha.agent.*` system properties)
```

## Execution Paths

### Apply Path (Launch & Attach)

```text
CLI
  load patch directory -> compute SHA-256 content hash
  sniff target & select backend -> open loopback control channel
       │
       ▼ (mocha-control/v1)
mocha-agent
  receive package frame (or run plugin-only OnLoad)
  load plugins & topologically sort `requires`
  prepare stages in `order` sequence
  define provisioned classes & synthesize missing native bridge classes
  bind declared native methods via RegisterNatives
  install/update persistent ClassFileLoadHook
  retransform already-loaded target classes
  publish `mocha.agent.*` JVM system properties
       │
       ▼
CLI
  print apply report
```

### Transform Path

```text
ClassFileLoadHook
  -> current class bytes
  -> optional class overlay (.class)
  -> stage 1 engine -> stage 2 engine -> ...
  -> replacement bytes (or unchanged)
```

### Native Bridge Path

```text
plugin author
  -> #[mocha_native] / #[mocha_inject] / #[mocha_shared]
  -> mocha-plugin-sdk generates panic-safe extern "system" JNI thunk
  -> host.register_native(class, method, descriptor, fn_ptr)

agent apply
  -> DefineClass (explicit provision.json or auto-synthesized bridge class)
  -> retain GlobalRef to jclass
  -> RegisterNatives (idempotent per (class, method, descriptor))
```

## Published Agent State

After a successful apply, the agent publishes JVM system properties via
`crates/mocha-agent/src/jvm/state.rs`:

- `mocha.agent.mode` (`startup` or `attach`)
- `mocha.agent.persistent`
- `mocha.agent.status`
- `mocha.agent.patch_id`
- `mocha.agent.patch_hash`
- `mocha.agent.version`

A failed apply clears `patch_id` and `patch_hash`. `mocha sniff` and
`mocha/runtime` read these properties to inspect active state and avoid
redundant reapplies.

## Versioned Contracts

Mocha maintains three independently versioned contracts:

| Contract | Marker | Source of Truth |
| --- | --- | --- |
| Patch package | `mocha.patch/v1` | `crates/mocha-patch-schema` |
| Agent control channel | `mocha-control/v1` | `crates/mocha-core/src/control/versions/v1.rs` |
| Plugin C ABI | `ABI_VERSION = 1` | `crates/mocha-plugin-abi/src/versions/v1.rs` |

**Versioning Policy:**

1. Published versions are frozen; breaking layout changes introduce `v2.rs` and
   new exported symbols (e.g. `mocha_plugin_init_v2`).
2. Crate roots re-export the latest version; callers needing a pinned layout
   import `versions::v1` directly.
3. Unknown protocol or ABI versions fail fast with an explicit error.

### Control Channel Framing (`mocha-control/v1`)

1. CLI listens on `tcp://127.0.0.1:<port>/<token>`.
2. Agent connects and sends `mocha-control/v1 <token>`.
3. CLI validates the token and streams the package frame: big-endian file count,
   followed per file by big-endian path length, UTF-8 relative path, big-endian
   byte length, and raw bytes (rejecting absolute or `..` paths).
4. Agent replies with a big-endian JSON length + serialized `ControlResult`.
