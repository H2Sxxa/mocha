# Mocha (Mocaccino)

Mocha is a Rust-based JVM hot-patching toolchain. It discovers running JVMs,
probes the mechanisms available for reaching them, and applies versioned patch
packages to class loading and already-loaded classes.

The runtime is engine-driven. Mocha's native agent provides a JVMTI
`ClassFileLoadHook`, a persistent transform pipeline, and a built-in native
class patcher. External `cdylib` plugins can add transformation engines and
module providers without rebuilding the agent; the ASM backend ships as one
such plugin.

## What It Does

- **Discovers live JVMs.** Enumerates Java processes, resolves the matching JDK
  tools, and reports Java/JVM metadata, JDWP and JMX endpoints, Attach and
  JVMTI support, Mocha agent state, and available backends.
- **Applies hot patches without restarting the target.** Supports startup
  injection with `-agentpath` and attach-time injection into an already-running
  JVM.
- **Transforms new and existing classes.** Registers a persistent JVMTI class
  hook and retransforms matching classes that are already loaded.
- **Generates new classes.** Synthesizes classfiles in Rust and defines them
  into the loader of a live host class, replacing hand-written Java helpers.
- **Bridges Java and Rust.** Generated classes can declare native methods that
  are bound through `RegisterNatives` to plugin-provided Rust handlers. This
  completes the Java→Rust direction alongside existing Rust→Java JNI access.
- **Keeps plugin handlers safe.** `mocha-plugin-sdk` derives JVM descriptors,
  generates JNI thunks, and maps panics and `Result::Err` to Java exceptions, so
  normal handlers do not name raw JNI types.
- **Packages changes reproducibly.** A patch directory can contain class
  overlays, ordered transform stages, engine entry files, and a manifest. Its
  deterministic content hash is used to detect and reuse already-applied
  patches.
- **Runs multiple transformation backends.** The native agent supports class
  replacement and staged bytecode transforms. JDWP supports class redefinition
  for targets with an existing debug endpoint. A mock backend supports local
  workflow and integration checks.
- **Extends behavior through plugins.** External engines can implement custom
  bytecode transformations or language runtimes, and external module providers
  can expose `require`-style APIs to other plugins.
- **Starts from a complete plugin template.** `examples/plugin-template`
  packages safe native handlers, an engine, a module, a generated patch, and a
  sample harness through `build.rs`.
- **Keeps wire contracts versioned.** Patch schemas, the agent control channel,
  and the plugin ABI have explicit versioned entry points.

## Attach Capability

Attach-time patching targets a JVM that is already running. It uses JVMTI
`RetransformClasses`, so it can replace method bodies in loaded classes but
cannot change their schema.

Supported:

- Method-body instructions: labels and branches, constants, argument and local
  loads/stores, method invocations, field access, object and array creation,
  casts, `instanceof`, numeric `raw` instructions, returns, `pop`, and `dup`.
- `invoke-dynamic` and `lambda` with an existing `implementation` method handle.
- Insert and replace operations at `head`, `return`, `invoke`, and `index`
  sites.
- `provision` stages, which define new helper classes with `DefineClass`.

Not supported on an already-loaded class:

- Adding or removing methods or fields, or changing method descriptors, class
  modifiers, superclasses, or interfaces.
- Inline `lambda` bodies. They generate a synthetic method in the target class;
  use `implementation`, or put the body in a provisioned helper class.
- JDWP does not execute the instruction DSL at all; it only applies whole-class
  overlays.

The current explicit-target attach path also requires the target class to be
loaded already. Applying to a class that will be loaded later currently fails
instead of pre-arming the hook. See [Backends](docs/backends.md) for the full
matrix and [Patch Packages](docs/patch-packages.md) for the DSL reference.

## Scope

Mocha targets JDK 8 and newer on Windows, Linux, and macOS. Staged bytecode
transformation requires the native-agent backend. Language runtimes are not
embedded in Mocha; engines such as V8 or QuickJS are expected to be supplied as
external plugins.

The project is under active development and has not been released.

## Documentation

Instructions, package formats, backend behavior, and plugin contracts live in
[`docs/`](docs/README.md).
