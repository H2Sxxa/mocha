# Backends

Mocha separates process discovery, patch transport, and bytecode transformation.
The CLI probes a target once and then selects a backend for the patch.

## Discovery

`sniff` enumerates Java processes using the native platform facility:

- Windows process snapshot for `java.exe`, `javaw.exe`, and `javaws.exe`.
- Linux `/proc` executable and command-name checks.
- Generic Unix `ps` fallback.

It then resolves the JDK associated with each process and probes through
`jcmd`:

- `VM.command_line`
- `VM.system_properties`
- `ManagementAgent.status`
- `help`, to detect `JVMTI.agent_load`

The resulting snapshot contains the main class, Java version, VM name and
vendor, JVM arguments, JDWP/JMX endpoints, Attach and JVMTI support, active
Mocha state, and usable backends.

## Native Agent

The native agent is a JVMTI agent built as a Rust `cdylib`.

### Startup mode

`mocha launch` starts the JVM with:

```text
-agentpath:<agent> =control=<loopback-endpoint>,plugin=<path>,...
```

`Agent_OnLoad` validates the options, stores the control endpoint, and waits for
`VM_INIT`. At VM initialization it connects back to the CLI, receives the patch
package, prepares the transform pipeline, and registers a persistent
`ClassFileLoadHook`.

### Attach mode

`mocha apply --backend native-agent` first prefers:

```text
jcmd <pid> JVMTI.agent_load <agent> control:<endpoint>,plugin:<path>
```

If the target JDK does not expose `JVMTI.agent_load`, Mocha runs an embedded
Attach API helper with the target JDK's own `java` executable. JDK 8 uses
`lib/tools.jar`; newer JDKs use the `jdk.attach` module.

`Agent_OnAttach` connects to the control channel immediately, receives the
package, and reports the result. If the same JVM already has a startup agent,
the attach path reuses its persistent pipeline.

### Apply behavior

The agent:

1. Loads external plugins from the configured paths.
2. Resolves the engines required by the patch stages.
3. Builds an ordered pipeline of class replacements and transform stages.
4. Installs or updates the class-file hook.
5. Retransforms matching classes that are already loaded.
6. Publishes patch state as `mocha.agent.*` system properties.

The hook remains active after the request. Classes loaded later pass through the
same pipeline.

### Attach instruction support

JVMTI retransformation permits method-body changes but not class-schema
changes. The native and ASM engines therefore have the same attach-time
boundaries.

| Capability | Attach, class already loaded | Launch or class loaded later |
|---|---|---|
| Replace or insert method-body instructions | Yes | Yes |
| Branches, locals, stack-map recomputation | Yes | Yes |
| Constant-pool additions | Yes | Yes |
| `invoke-dynamic` on classfile version 51+ | Yes | Yes |
| `lambda` with `implementation` | Yes | Yes |
| `lambda` with inline `body` | No | Yes |
| Add or remove methods or fields | No | Yes, before definition |
| Change descriptors, modifiers, superclass, or interfaces | No | Yes, before definition |
| Define a new class with `provision` | Yes | Yes |
| Apply a class overlay that adds members | No | Yes, before definition |

The supported body-level instruction groups are labels and branches,
`ldc-*`, argument and local loads/stores, `invoke-*`, field access, `new`,
`new-array`, `check-cast`, `instance-of`, numeric `raw` instructions, returns,
`pop`, and `dup`.

An inline lambda body is compiled to a new static synthetic method in the
target class. Use `implementation` to reference an existing method handle, or
define a helper class in a provision stage and reference that helper. The
latter keeps inline-style lambda code attach-compatible without changing the
target class schema.

The current `Agent_OnAttach` path passes `allow_missing=false`. An explicit
target that is not loaded causes the apply to fail rather than installing the
hook for a future class load. Relaxing that would let attach pre-arm the
pipeline for classes that have not been defined yet; those classes would then
use the full transform instruction set because they are loaded through the
class-file hook rather than retransformed.

Class metadata observed by the hook is also recorded in the built-in
`mocha/query` module. Plugin modules and language runtimes can query class
existence, loaders, superclass/interfaces, and method or field signatures to
implement APIs such as `require("loader/item")`. The ASM engine is an external
plugin; the built-in `native` engine has no Java toolchain dependency.

### Stack-map recomputation

The built-in native engine edits classfiles in Rust. When an insertion adds
control flow, writes a local, emits `iinc`, or changes the net operand-stack
shape, or when a replacement removes an existing instruction, the engine
recomputes `StackMapTable` for classfile version 50 and above with the verifier
from `ristretto_classfile`. Insertions that only preserve the existing control
flow and stack shape keep the original frames and relocate their offsets.

Frame recomputation needs to answer subclass and common-superclass questions.
The hierarchy starts from class overlays in the patch package and is extended
with the superclass and interface metadata observed by the class-file hook.
This covers JDK and dependency classes loaded after the agent starts, including
classes retransformed during attach. A type that was never observed is treated
as unrelated, so a merge falls back to `java/lang/Object`; the resulting frames
are conservative but valid.

The ASM plugin does not use this hierarchy. Its `ClassWriter` resolves types
through the target class loader with `Class.forName`.

## JDWP

The JDWP backend connects to an existing debug endpoint and applies class
overlays with `RedefineClasses`.

- It requires a running JDWP server endpoint.
- It checks the VM's redefine capability when available.
- It resolves classes by JVM signature and rejects ambiguous matches across
  multiple class loaders.
- It does not execute stages. A package containing stages must use the native
  agent.

This backend is useful when a process already exposes JDWP and only class
replacement is needed.

## Mock

The mock backend validates and reports a package without modifying any JVM. It
is intended for CLI workflow checks and deterministic tests.

## Selection

`--backend auto` tries the native agent first and then JDWP. A backend that
cannot support patch stages is skipped when the package has stages.

Explicit selections are strict:

- `native-agent`: requires an attachable JVM and a resolvable agent library.
- `jdwp`: requires a JDWP endpoint and a package without stages.
- `mock`: always reports success without touching the target.

## Control Channel

The agent connects back to the CLI over loopback TCP. The endpoint includes a
random token, and the agent must present that token in the `mocha-control/v1`
handshake before it can receive or return a package.
