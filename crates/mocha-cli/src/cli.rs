use std::{ffi::OsString, path::PathBuf};

use clap::{Parser, Subcommand, ValueEnum};
use mocha_core::model::BackendKind;

#[derive(Parser)]
#[command(
    name = "mocha",
    version,
    about = "Sniff running JVMs and hot-patch them through pluggable backends"
)]
pub(crate) struct Cli {
    #[arg(long, global = true)]
    pub(crate) jps: Option<PathBuf>,

    #[arg(long, global = true)]
    pub(crate) jcmd: Option<PathBuf>,

    #[arg(long, global = true)]
    pub(crate) java: Option<PathBuf>,

    #[arg(long, global = true)]
    pub(crate) agent_lib: Option<PathBuf>,

    /// Load external engine/module providers from a dll/so/dylib or directory.
    #[arg(long = "plugin", global = true, value_name = "PATH")]
    pub(crate) plugins: Vec<PathBuf>,

    #[command(subcommand)]
    pub(crate) command: Command,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Enumerate running JVMs and probe their hot-patch capabilities.
    Sniff {
        #[arg(long)]
        pid: Option<u32>,

        #[arg(long)]
        json: bool,
    },

    /// Validate a patch directory and print class metadata.
    Check { patch: PathBuf },

    /// Apply a patch directory to a running JVM.
    Apply {
        #[arg(long)]
        pid: u32,

        #[arg(long)]
        patch: PathBuf,

        #[arg(long, value_enum, default_value_t = BackendArg::Auto)]
        backend: BackendArg,

        #[arg(long)]
        jdwp: Option<String>,

        #[arg(long, default_value_t = 2000)]
        timeout_ms: u64,
    },

    /// Launch a JVM with the native agent loaded at startup.
    Launch {
        #[arg(long)]
        patch: PathBuf,

        #[arg(long, default_value_t = 5000)]
        wait_result_ms: u64,

        #[arg(last = true, required = true)]
        args: Vec<OsString>,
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
