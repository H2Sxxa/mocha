# Getting Started

> Installing into your own project from Git (CLI + `Cargo.toml` dependencies)? See [Installing from Git](installation.md).

## Requirements

- Rust toolchain supporting Rust 2024 edition.
- JDK 8 or newer with `java`, `jps`, and `jcmd` (`JAVA_HOME` set, or explicit
  `--java` / `--jps` / `--jcmd`).

Building `plugins/asm` also requires `javac` and `jar` (for its JVM host
class). `mocha-agent` and `plugins/mixin` have no Java build-time dependency.

## Build

```sh
cargo build --workspace
```

Key outputs under `target/debug` (or `target/release`):

- `mocha` (`mocha.exe` on Windows) — CLI
- `mocha_agent.dll` / `libmocha_agent.so` / `libmocha_agent.dylib` — JVMTI agent
- `mocha_mixin_plugin.*` — pure-Java Mixin engine plugin
- `mocha_asm_plugin.*` — ASM engine plugin
- `mocha_plugin_template.*` — starter plugin template

The CLI resolves `mocha_agent` next to its own executable, or via `--agent-lib`
/ `MOCHA_AGENT_LIB`.

## Environment Check

```sh
mocha doctor
```

Checks local `java`, `jps`, `jcmd`, the resolved `mocha_agent` library, and any
plugins configured via `-p/--plugin` or `MOCHA_PLUGINS`.

## Discover Running JVMs

```sh
mocha sniff                 # list all running JVMs
mocha sniff minecraft       # case-insensitive filter by main class or args
mocha sniff --pid 1234 --json
```

The report includes the main class, Java version, JVM name/vendor, JDWP/JMX
endpoints, Attach/JVMTI support, active Mocha agent state, and usable backends.

## Validate a Patch & Inspect Plugins

```sh
mocha check path/to/patch
mocha plugin path/to/plugin.dll          # or a directory of plugins
mocha plugin path/to/plugin.dll --json
```

`check` validates `mocha.json`, class overlays, stages, and prints the
deterministic SHA-256 content hash. `plugin` reads `mocha_plugin_descriptor_v1`
offline without starting a JVM.

## Apply a Patch to a Running JVM (Attach)

Target a JVM by PID or unique main-class keyword:

```sh
mocha apply 1234 path/to/patch
mocha apply MyServer path/to/patch
mocha -p path/to/plugin.dll apply MyServer path/to/patch -f
```

- `--backend auto` (default) prefers `native-agent` and falls back to `jdwp`
  for overlay-only packages.
- If the target already has the same patch content hash active, Mocha reuses it
  unless `-f/--force` is passed.
- Explicit flags (`--pid <PID> --patch <DIR>`) remain supported.

## Launch a JVM with the Agent (Startup)

```sh
# With a patch directory (and optional plugins)
mocha -p target/debug/mocha_plugin_template.dll \
  launch target/plugin-template-package/patch -- \
  -cp target/plugin-template-package/sample/classes mocha.template.Harness

# Plugin-only startup (no patch directory required)
mocha -p target/debug/my_plugin.dll launch -- -jar app.jar
```

## Pack a Standalone `mocha-jvm` JAR

Build a `mocha-jvm` `cdylib` crate and package its synthesized `.class` files,
`[package.metadata.mocha].resources`, and optional self-extracting native
library into a single `.jar` (no `mocha-agent` required at runtime):

```sh
mocha pack examples/neoforge-mod --release

# Merge extra platform native libraries into a multi-platform Fat JAR:
mocha pack examples/neoforge-mod --release \
  --native linux-x86_64=libmocha_demo_mod.so \
  --native macos-aarch64=libmocha_demo_mod.dylib
```

## Scaffold a New Plugin

```sh
mocha init my-plugin --id acme.my-plugin
```

Generates a minimal `cdylib` crate with `Cargo.toml` and `src/lib.rs` ready to
build. For a full example including `build.rs` packaging, see
`examples/plugin-template` and the [Plugin Authoring Guide](plugin/README.md).

## Global Options & Environment Variables

| Option | Env Fallback | Purpose |
| --- | --- | --- |
| `--agent-lib <path>` | `MOCHA_AGENT_LIB` | Path to `mocha_agent` library |
| `-p, --plugin <path>` | `MOCHA_PLUGINS` / `MOCHA_PLUGIN_PATH` | Plugin library or directory (repeatable; env uses OS path separator) |
| `--java <path>` | `JAVA_HOME` | Java executable for `launch` and Attach helper |
| `--jps <path>` | `JAVA_HOME` | `jps` executable |
| `--jcmd <path>` | `JAVA_HOME` | `jcmd` executable |

## Attach Troubleshooting

- `jcmd` must be able to see the target JVM (on Unix, run as the same user).
- JDK 8 attach uses `lib/tools.jar`; JDK 9+ uses the `jdk.attach` module.
- If `JVMTI.agent_load` is unavailable, Mocha falls back to its embedded Attach
  API helper.
- The agent control channel binds to `127.0.0.1` and requires a per-invocation
  random token.
