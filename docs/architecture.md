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
- `mocha-core`: shared models, classfile parsing, patch package loading,
  process discovery, control-channel framing, and backends.
- `mocha-agent`: the JVMTI agent, startup and attach entry points, persistent
  class hook, transform pipeline, built-in native engine, class/member query
  module, provisioning, and plugin host.
- `mocha-bytecode`: fluent classfile synthesis and the native class patcher
  used to generate classes and splice instructions without compiling Java.
- `mocha-plugin-abi`: the versioned C ABI used by external plugins.
- `plugins/asm`: the ASM engine packaged as an external plugin.
- `examples/plugin`: a Rust `cdylib` demonstrating an engine and a module
  provider.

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

## State

After a successful apply, the agent publishes:

- `mocha.agent.mode`
- `mocha.agent.persistent`
- `mocha.agent.status`
- `mocha.agent.patch_id`
- `mocha.agent.patch_hash`
- `mocha.agent.version`

`publish_state()` and `publish_failure()` in `crates/mocha-agent/src/lib.rs`
write these properties through the JVM system properties API.
`mocha.agent.patch_id` comes from `PatchPackage.id`; `mocha.agent.patch_hash`
comes from `PatchPackage.content_hash`. A failed apply clears both values.
Discovery reads these properties to show active state and to reuse an already
applied package.
