# Installing Mocha from Git

Mocha is currently in early development and not yet published to crates.io. You can install the CLI and depend on any Mocha crate directly from Git.

---

## 1. Prerequisites

- **Rust toolchain** supporting **Rust 2024 edition** (Rust 1.85+).
- **JDK 8–25** (`java`, `jps`, `jcmd`) — only needed for `mocha doctor` / `sniff` / `launch` / `apply`.
  - Pure `mocha pack` and `mocha bindgen` have **zero JDK dependency**.

---

## 2. Install the `mocha` CLI

### Option A: `cargo install` (fastest for `mocha pack` & `mocha bindgen`)

```bash
cargo install --git https://github.com/H2Sxxa/mocha.git mocha-cli --locked
```

Verify the installation:

```bash
mocha --help
```

> [!NOTE]
> `--locked` tells Cargo to use Mocha's checked-in `Cargo.lock` (including the patched `ristretto_classfile` revision).

### Option B: Clone & build from source (includes `mocha_agent` JVMTI library & built-in plugins)

If you also use `mocha apply` / `mocha launch` (hot-patching running JVMs via JVMTI), build both `mocha-cli` and `mocha-agent` so `mocha_agent.dll` / `libmocha_agent.so` / `libmocha_agent.dylib` sits next to the `mocha` binary:

```bash
git clone https://github.com/H2Sxxa/mocha.git
cd mocha
cargo build --release -p mocha-cli -p mocha-agent
```

The binaries are placed in `target/release/`:
- `mocha` (`mocha.exe` on Windows)
- `mocha_agent.dll` / `libmocha_agent.so` / `libmocha_agent.dylib`

Add `target/release` to your `PATH`, or point `MOCHA_AGENT_LIB` to the agent library.

---

## 3. Depend on Mocha Crates via Git

> [!IMPORTANT]
> Until `ristretto_classfile` 0.36+ (with `compute_stack_map` / `compute_stack_maps`) is published to crates.io, Cargo requires the `[patch.crates-io]` block below in your **workspace root `Cargo.toml`** (Cargo does not inherit `[patch]` tables from dependencies).

### A. Standalone Rust ↔ JVM Hybrid `.jar` (`mocha-jvm`)

For building standalone JARs, Minecraft/NeoForge mods, or Rust-backed JVM libraries with `mocha pack` (zero `mocha-agent` dependency):

```toml
[package]
name = "my-jvm-mod"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
mocha-jvm = { git = "https://github.com/H2Sxxa/mocha.git", branch = "main" }
mocha-bytecode = { git = "https://github.com/H2Sxxa/mocha.git", branch = "main" }

[package.metadata.mocha]
output = "target/my-jvm-mod.jar"
resources = "resources" # optional: bundled into the JAR root (e.g. META-INF/neoforge.mods.toml)

[patch.crates-io]
ristretto_classfile = { git = "https://github.com/theseus-rs/ristretto", branch = "main" }
```

### B. Mocha Agent Plugin (`mocha-plugin-sdk`)

For hot-patching running JVMs through `mocha-agent` (`mocha apply` / `mocha launch`):

```toml
[package]
name = "my-mocha-plugin"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
mocha-plugin-sdk = { git = "https://github.com/H2Sxxa/mocha.git", branch = "main" }
mocha-bytecode = { git = "https://github.com/H2Sxxa/mocha.git", branch = "main" }

[patch.crates-io]
ristretto_classfile = { git = "https://github.com/theseus-rs/ristretto", branch = "main" }
```

### C. Pure JVM Bytecode Generation / Patching Only (`mocha-bytecode`)

```toml
[dependencies]
mocha-bytecode = { git = "https://github.com/H2Sxxa/mocha.git", branch = "main" }

[patch.crates-io]
ristretto_classfile = { git = "https://github.com/theseus-rs/ristretto", branch = "main" }
```

### Pinning & Updating Versions

- **Pin to a specific commit** for reproducible builds:
  ```toml
  mocha-jvm = { git = "https://github.com/H2Sxxa/mocha.git", rev = "1b29176" }
  ```
- **Pull latest changes** when tracking `branch = "main"`:
  ```bash
  cargo update -p mocha-jvm -p mocha-bytecode
  ```
- **Upgrade the CLI**:
  ```bash
  cargo install --git https://github.com/H2Sxxa/mocha.git mocha-cli --locked --force
  ```

---

## 4. First Project from Scratch (Zero to `.jar`)

```bash
# 1. Create a new Rust library crate
cargo new --lib my-jvm-mod
cd my-jvm-mod
```

Replace `Cargo.toml` with the `mocha-jvm` template in Section 3A, then optionally generate bindings from any target Java API JAR(s):

```bash
# 2. (Optional) Generate typed Rust bindings from Java JARs
mocha bindgen path/to/api.jar -o src/bindings
```

Write `src/lib.rs`:

```rust
use mocha_jvm::{mocha_class, mocha_class_impl, mocha_native};

mocha_jvm::export!();

#[mocha_native(class = "dev/example/NativeBridge")]
pub fn greet(name: String) -> String {
    format!("Hello from Rust, {name}!")
}

#[mocha_class("dev/example/HelloMod")]
pub struct HelloMod;

#[mocha_class_impl]
impl HelloMod {
    pub fn run(name: String) -> String {
        greet(name)
    }
}
```

Package into a self-extracting `.jar`:

```bash
# 3. Build native cdylib + synthesize JVM bytecode + pack into target/my-jvm-mod.jar
mocha pack --release
```

---

## 5. Next Steps

- [Generated Java Bindings (`mocha bindgen`)](bindgen.md) — generate strongly-typed bindings and standalone binding crates from JARs.
- [Standalone Rust ↔ JVM Guide (`mocha-jvm`)](jvm/README.md) — full walkthrough of `#[mocha_class]`, `#[mocha_class_impl]`, `#[mocha_annotation]`, `#[mocha_shared]`, `.java` interop, and offline AOT JAR patching.
- [Getting Started](getting-started.md) — `mocha doctor`, `sniff`, `apply`, and `launch`.
- [Plugin Authoring Guide (`mocha-plugin-sdk`)](plugin/README.md) — building `mocha-agent` plugins.
