# Architecture

Mocha is split into a CLI, a core library, a JVMTI agent, a plugin ABI crate,
a bytecode crate, and external plugins.

```text
mocha-cli
  -> mocha-core
       discovery
       patch loading and hashing
       control server
       backends

mocha-agent
  -> mocha-core
  -> mocha-plugin-abi
  -> mocha-bytecode
       JVMTI hooks
       transform pipeline
       built-in native engine
       class/member query module
       provisioning
       plugin host

mocha-bytecode
  -> ristretto_classfile
       classfile synthesis
       native bytecode editing

plugins/asm
  -> mocha-plugin-abi
       ASM engine backed by a JVM host class

external plugin
  -> mocha-plugin-abi
       custom engines and module providers
```

## Crates

- `mocha-cli`: command parsing, target discovery presentation, patch
  validation, launch, and apply commands.
- `mocha-patch-schema`: shared `mocha.patch/v1` manifest and stage schema types
  consumed by both `mocha-core` and `mocha-bytecode`.
- `mocha-core`: shared models, classfile parsing, patch package loading,
  process discovery, control-channel framing, and backends.
- `mocha-agent`: the JVMTI agent, startup and attach entry points (`startup.rs`,
  `attach.rs`, `apply.rs`, `state.rs`), persistent class hook, transform
  pipeline, built-in native engine, class/member query module, provisioning, and
  plugin host.
- `mocha-bytecode`: fluent classfile synthesis and the native class patcher
  used to generate classes and splice instructions without compiling Java.
- `mocha-plugin-abi`: the versioned C ABI used by external plugins.
- `mocha-plugin-sdk`: safe Rust authoring layer for native handlers, engines,
  and module providers.
- `plugins/asm`: the ASM engine packaged as an external plugin.
- `examples/plugin-template`: a distributable plugin template using
  `mocha-plugin-sdk` with a build script that generates patch assets and a
  sample harness.

## Apply Path

```text
CLI
  load patch directory
  compute content hash
  sniff target
  select backend
  open loopback control channel
       |
       v
agent
  read package frame
  load plugins
  prepare stages in order
  define generated classes
  bind declared native methods
  register/update ClassFileLoadHook
  retransform loaded target classes
  publish agent state
       |
       v
CLI
  print apply report
```

## Transform Path

```text
ClassFileLoadHook
  -> current class bytes
  -> optional class overlay
  -> stage 1 engine
  -> stage 2 engine
  -> ...
  -> replacement bytes or original bytes
```

The built-in native engine edits class bytes in Rust. Plugin engines receive
class bytes plus the current `JNIEnv`; the ASM plugin uses that environment to
call its JVM host class.

## Native Bridge Path

```text
plugin author
  -> safe Rust handler
  -> mocha-plugin-sdk
  -> generated extern "system" thunk
  -> mocha-plugin-abi
  -> host.register_native

provision stage
  -> ClassBuilder declares native methods
  -> PatchBuilder writes `natives` metadata
  -> agent DefineClass
  -> agent retains a GlobalRef to the jclass
  -> agent RegisterNatives
  -> Java invokes the native method
  -> generated thunk converts arguments
  -> safe Rust handler runs
```

The classfile carries standard `ACC_NATIVE` methods; the `natives` list in
`provision.json` tells the agent which methods to bind. The agent keeps
provisioned classes alive through global references so repeated applies can
rebind handlers without defining the class again. Native registration is
idempotent per `(class, method, descriptor)`: registering the same key again
replaces the function pointer, which is how patch re-application updates a
handler without unloading the plugin library.

`mocha-plugin-sdk` is the authoring layer: it maps Rust argument and return
types to JVM descriptors, catches panics, converts `Result::Err` into Java
exceptions, and hides `JNIEnv` unless a handler asks for `NativeContext`. The
raw ABI stays available for engine plugins and unusual JNI signatures.

## State

After a successful apply, the agent publishes:

- `mocha.agent.mode`
- `mocha.agent.persistent`
- `mocha.agent.status`
- `mocha.agent.patch_id`
- `mocha.agent.patch_hash`
- `mocha.agent.version`

`publish_state()` and `publish_failure()` in `crates/mocha-agent/src/state.rs`
write these properties through the JVM system properties API.
`mocha.agent.patch_id` comes from `PatchPackage.id`; `mocha.agent.patch_hash`
comes from `PatchPackage.content_hash`. A failed apply clears both values.
Discovery reads these properties to show active state and to reuse an already
applied package.
