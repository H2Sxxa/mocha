use std::{ffi::OsString, path::PathBuf};

use clap::{Parser, Subcommand, ValueEnum};
use mocha_core::model::BackendKind;

#[derive(Parser)]
#[command(
    name = "mocha",
    version,
    about = "Sniff running JVMs, hot-patch bytecode, and manage Mocha plugins"
)]
pub(crate) struct Cli {
    #[arg(long, global = true)]
    pub(crate) jps: Option<PathBuf>,

    #[arg(long, global = true)]
    pub(crate) jcmd: Option<PathBuf>,

    #[arg(long, global = true)]
    pub(crate) java: Option<PathBuf>,

    /// Path to the native agent library (falls back to MOCHA_AGENT_LIB).
    #[arg(long, global = true)]
    pub(crate) agent_lib: Option<PathBuf>,

    /// Load external engine/module providers from a dll/so/dylib or directory (also reads MOCHA_PLUGINS).
    #[arg(short = 'p', long = "plugin", global = true, value_name = "PATH")]
    pub(crate) plugins: Vec<PathBuf>,

    #[command(subcommand)]
    pub(crate) command: Command,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Enumerate running JVMs and probe their hot-patch capabilities.
    Sniff {
        /// Optional case-insensitive filter matching main class or arguments.
        filter: Option<String>,

        #[arg(long)]
        pid: Option<u32>,

        #[arg(long)]
        json: bool,
    },

    /// Validate a patch directory and print class metadata.
    Check { patch: PathBuf },

    /// Apply a patch directory to a running JVM (by PID or main-class keyword).
    Apply {
        /// Target PID or case-insensitive main-class keyword.
        #[arg(value_name = "TARGET")]
        target: Option<String>,

        /// Path to the patch directory.
        #[arg(value_name = "PATCH")]
        patch_pos: Option<PathBuf>,

        /// Explicit target PID (alternative to positional TARGET).
        #[arg(long)]
        pid: Option<u32>,

        /// Explicit patch directory (alternative to positional PATCH).
        #[arg(long)]
        patch: Option<PathBuf>,

        /// Force re-applying even when the target already has the same patch hash.
        #[arg(short = 'f', long)]
        force: bool,

        #[arg(long, value_enum, default_value_t = BackendArg::Auto)]
        backend: BackendArg,

        #[arg(long)]
        jdwp: Option<String>,

        #[arg(long, default_value_t = 2000)]
        timeout_ms: u64,
    },

    /// Launch a JVM with the native agent loaded at startup.
    Launch {
        /// Patch directory to apply at startup (optional when --plugin is provided).
        #[arg(value_name = "PATCH")]
        patch_pos: Option<PathBuf>,

        /// Explicit patch directory (alternative to positional PATCH).
        #[arg(long)]
        patch: Option<PathBuf>,

        #[arg(long, default_value_t = 5000)]
        wait_result_ms: u64,

        #[arg(last = true, required = true)]
        args: Vec<OsString>,
    },

    /// Check local Java tools, native agent library, and plugin paths.
    Doctor,

    /// Inspect plugin DLL/SO/DYLIB descriptors offline without starting a JVM.
    Plugin {
        /// Plugin library file or directory of plugins.
        path: PathBuf,

        #[arg(long)]
        json: bool,
    },

    /// Scaffold a minimal Mocha plugin crate.
    Init {
        /// Target directory for the new plugin crate.
        dir: PathBuf,

        /// Plugin ID (defaults to directory name).
        #[arg(long)]
        id: Option<String>,
    },

    /// Build a mocha-jvm cdylib crate and package its `.jar` using `[package.metadata.mocha]`.
    Pack {
        /// Path to the crate directory or `Cargo.toml` (defaults to current directory).
        #[arg(default_value = ".")]
        path: PathBuf,

        /// Override output `.jar` path (overrides `[package.metadata.mocha].output`).
        #[arg(short = 'o', long)]
        output: Option<PathBuf>,

        /// Build the native `cdylib` in release mode.
        #[arg(long)]
        release: bool,

        /// Bundle extra platform native binaries as `<os>-<arch>=<path>` (repeatable, e.g. `linux-x86_64=libfoo.so`).
        #[arg(long = "native", value_name = "OS-ARCH=PATH")]
        extra_natives: Vec<String>,

        /// Pass `--offline` to Cargo.
        #[arg(long)]
        offline: bool,

        /// Force two-stage build (strip build-time bytecode generator from runtime native).
        #[arg(long, conflicts_with = "no_split_runtime")]
        split_runtime: bool,

        /// Force single-stage full build (keep bytecode generator in runtime native).
        #[arg(long, conflicts_with = "split_runtime")]
        no_split_runtime: bool,

        /// Store `META-INF/natives/...` entries uncompressed instead of using Deflate.
        #[arg(long)]
        no_compress_natives: bool,
    },

    /// Generate typed Rust `#[mocha_bind]` and `#[mocha_annotation]` bindings from `.jar` archives, `.class` files, or directories.
    Bindgen {
        /// One or more `.jar` archives, `.class` files, or directories of `.class` files (optional when `--manifest` supplies `inputs`).
        inputs: Vec<PathBuf>,

        /// Path to a `.toml` or `.json` bindgen manifest specifying `filters`, `output`, `crate_name`, and optional relative `inputs`.
        #[arg(short = 'm', long, value_name = "FILE")]
        manifest: Option<PathBuf>,

        /// Base directory for resolving relative `inputs` in `--manifest` (overrides `MOCHA_BINDGEN_ROOT`).
        #[arg(long, value_name = "DIR")]
        input_root: Option<PathBuf>,

        /// Output `.rs` file (single-file) or directory (multi-file module tree, e.g. `src/bindings/`). Prints to stdout when omitted.
        #[arg(short = 'o', long)]
        output: Option<PathBuf>,

        /// Only include classes matching these package/class prefixes (repeatable, dots or slashes).
        #[arg(short = 'f', long = "filter", value_name = "PREFIX")]
        filters: Vec<String>,

        /// Macro runtime crate path to import from (e.g. `mocha_jvm` or `mocha_plugin_sdk`).
        #[arg(long)]
        crate_path: Option<String>,

        /// Include non-public classes and members.
        #[arg(long)]
        include_private: bool,

        /// Scaffold a standalone Cargo binding crate (`Cargo.toml` + `src/lib.rs`) at `-o <DIR>`.
        #[arg(long, value_name = "NAME")]
        crate_name: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum BackendArg {
    Auto,
    Jdwp,
    NativeAgent,
    Mock,
}

impl BackendArg {
    pub(crate) fn kind(self) -> Option<BackendKind> {
        match self {
            Self::Auto => None,
            Self::Jdwp => Some(BackendKind::Jdwp),
            Self::NativeAgent => Some(BackendKind::NativeAgent),
            Self::Mock => Some(BackendKind::Mock),
        }
    }
}
