//! Declarative Cargo `build.rs` helper for generating distributable Mocha plugin
//! packages (`plugin.json`, `patch/`, and optional compiled Java sample classes).

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

use serde_json::{Value, json};

use crate::{ClassBuilder, PatchBuilder, PatchError};

const PLUGIN_PACKAGE_SCHEMA: &str = "mocha.plugin-package/v1";

/// Structured error returned by [`PluginPackageBuilder::build`], always naming
/// the failing build step and relevant filesystem path.
#[derive(Debug, thiserror::Error)]
pub enum PackageBuildError {
    #[error("plugin package build step `{step}` failed: {detail}")]
    Step { step: &'static str, detail: String },
    #[error("plugin package build step `{step}` failed at `{path}`: {detail}")]
    AtPath {
        step: &'static str,
        path: PathBuf,
        detail: String,
    },
    #[error("plugin package build step `write patch` failed at `{path}`: {source}")]
    Patch {
        path: PathBuf,
        #[source]
        source: Box<PatchError>,
    },
}

struct SampleJavaConfig {
    sources: Vec<PathBuf>,
    stubs: Vec<ClassBuilder>,
    java_release: String,
}

/// Generates a Mocha plugin package from a Cargo `build.rs` script.
///
/// Emits `cargo:rerun-if-changed` / `cargo:rerun-if-env-changed` directives,
/// writes the patch package and any extra JSON/binary assets, optionally
/// compiles Java sample sources against generated classfile stubs, and writes
/// `plugin.json`.
///
/// Note: Cargo runs `build.rs` before linking the final `cdylib`, so copying
/// the compiled library next to `plugin.json` remains part of the release step.
pub struct PluginPackageBuilder {
    plugin_id: String,
    version: String,
    library: String,
    out_dir_env: Option<String>,
    export_package_dir_env: Option<String>,
    patch: Option<PatchBuilder>,
    patch_assets: Vec<(PathBuf, Vec<u8>)>,
    sample_java: Option<SampleJavaConfig>,
}

impl PluginPackageBuilder {
    pub fn new(
        plugin_id: impl Into<String>,
        version: impl Into<String>,
        library: impl Into<String>,
    ) -> Self {
        Self {
            plugin_id: plugin_id.into(),
            version: version.into(),
            library: library.into(),
            out_dir_env: None,
            export_package_dir_env: None,
            patch: None,
            patch_assets: Vec::new(),
            sample_java: None,
        }
    }

    /// Reads the output directory from `env_var` when set (falling back to
    /// `$OUT_DIR/package`) and emits `cargo:rerun-if-env-changed`.
    pub fn out_dir_env(mut self, env_var: impl Into<String>) -> Self {
        self.out_dir_env = Some(env_var.into());
        self
    }

    /// Emits `cargo:rustc-env=<env_var>=<package_dir>` after writing the package.
    pub fn export_package_dir_env(mut self, env_var: impl Into<String>) -> Self {
        self.export_package_dir_env = Some(env_var.into());
        self
    }

    /// Sets the [`PatchBuilder`] to materialize under `<package_dir>/patch`.
    pub fn patch(mut self, patch: PatchBuilder) -> Self {
        self.patch = Some(patch);
        self
    }

    /// Adds a pretty-printed JSON asset under `<package_dir>/patch/<relative>`.
    pub fn patch_json_asset(
        mut self,
        relative: impl Into<PathBuf>,
        payload: &Value,
    ) -> Result<Self, PackageBuildError> {
        let relative = relative.into();
        let bytes =
            serde_json::to_vec_pretty(payload).map_err(|error| PackageBuildError::AtPath {
                step: "serialize patch JSON asset",
                path: relative.clone(),
                detail: error.to_string(),
            })?;
        self.patch_assets.push((relative, bytes));
        Ok(self)
    }

    /// Compiles Java sample sources (relative to `CARGO_MANIFEST_DIR`) into
    /// `<package_dir>/sample/classes` using `stubs` as compile-time classpath
    /// entries, then removes the temporary stubs directory.
    pub fn sample_java(mut self, sources: &[impl AsRef<Path>], stubs: &[ClassBuilder]) -> Self {
        self.sample_java = Some(SampleJavaConfig {
            sources: sources
                .iter()
                .map(|path| path.as_ref().to_path_buf())
                .collect(),
            stubs: stubs.to_vec(),
            java_release: "8".to_string(),
        });
        self
    }

    /// Executes the package generation steps and returns the resolved package directory.
    pub fn build(self) -> Result<PathBuf, PackageBuildError> {
        let manifest_dir = env::var_os("CARGO_MANIFEST_DIR")
            .map(PathBuf::from)
            .ok_or_else(|| PackageBuildError::Step {
                step: "resolve layout",
                detail: "CARGO_MANIFEST_DIR is not set".to_string(),
            })?;
        let out_dir =
            env::var_os("OUT_DIR")
                .map(PathBuf::from)
                .ok_or_else(|| PackageBuildError::Step {
                    step: "resolve layout",
                    detail: "OUT_DIR is not set".to_string(),
                })?;

        self.emit_rerun_directives();

        let package_dir = self
            .out_dir_env
            .as_deref()
            .and_then(env::var_os)
            .map(PathBuf::from)
            .unwrap_or_else(|| out_dir.join("package"));

        let patch_dir = package_dir.join("patch");
        reset_dir(&patch_dir, "reset patch directory")?;

        if let Some(patch) = self.patch {
            patch
                .write(&patch_dir)
                .map_err(|source| PackageBuildError::Patch {
                    path: patch_dir.clone(),
                    source: Box::new(source),
                })?;
        }

        for (relative, bytes) in &self.patch_assets {
            write_file(&patch_dir.join(relative), bytes, "write patch asset")?;
        }

        let has_sample = if let Some(sample) = &self.sample_java {
            let sample_dir = package_dir.join("sample");
            reset_dir(&sample_dir, "reset sample directory")?;
            compile_sample_java(&manifest_dir, &sample_dir, sample)?;
            true
        } else {
            false
        };

        let mut manifest = json!({
            "schema": PLUGIN_PACKAGE_SCHEMA,
            "id": self.plugin_id,
            "version": self.version,
            "library": self.library,
            "patch": "patch",
        });
        if has_sample {
            manifest["sample"] = json!("sample");
        }
        let manifest_path = package_dir.join("plugin.json");
        let manifest_bytes =
            serde_json::to_vec_pretty(&manifest).map_err(|error| PackageBuildError::AtPath {
                step: "serialize plugin manifest",
                path: manifest_path.clone(),
                detail: error.to_string(),
            })?;
        write_file(&manifest_path, &manifest_bytes, "write plugin manifest")?;

        if let Some(export_var) = &self.export_package_dir_env {
            println!("cargo:rustc-env={export_var}={}", package_dir.display());
        }
        Ok(package_dir)
    }

    fn emit_rerun_directives(&self) {
        println!("cargo:rerun-if-changed=build.rs");
        println!("cargo:rerun-if-changed=src");
        if let Some(sample) = &self.sample_java {
            for source in &sample.sources {
                println!(
                    "cargo:rerun-if-changed={}",
                    source.to_string_lossy().replace('\\', "/")
                );
            }
            println!("cargo:rerun-if-env-changed=JAVA_HOME");
        }
        if let Some(env_var) = &self.out_dir_env {
            println!("cargo:rerun-if-env-changed={env_var}");
        }
    }
}

fn compile_sample_java(
    manifest_dir: &Path,
    sample_dir: &Path,
    sample: &SampleJavaConfig,
) -> Result<(), PackageBuildError> {
    let stub_dir = sample_dir.join("stubs");
    let classes_dir = sample_dir.join("classes");

    for stub in &sample.stubs {
        let bytes = stub.build().map_err(|error| PackageBuildError::Step {
            step: "build compile-time bridge stub",
            detail: format!("failed to build `{}`: {error}", stub.name()),
        })?;
        let stub_path = stub_dir.join(format!("{}.class", stub.name()));
        write_file(&stub_path, &bytes, "write compile-time bridge stub")?;
    }

    fs::create_dir_all(&classes_dir).map_err(|error| PackageBuildError::AtPath {
        step: "create sample classes directory",
        path: classes_dir.clone(),
        detail: error.to_string(),
    })?;

    let javac = resolve_jdk_tool("javac");
    let mut command = Command::new(&javac);
    command
        .arg("-source")
        .arg(&sample.java_release)
        .arg("-target")
        .arg(&sample.java_release)
        .arg("-Xlint:-options");
    if !sample.stubs.is_empty() {
        command.arg("-cp").arg(&stub_dir);
    }
    command.arg("-d").arg(&classes_dir);
    for source in &sample.sources {
        command.arg(manifest_dir.join(source));
    }

    let status = command
        .status()
        .map_err(|error| PackageBuildError::AtPath {
            step: "compile sample Java classes",
            path: javac.clone(),
            detail: error.to_string(),
        })?;
    if !status.success() {
        return Err(PackageBuildError::AtPath {
            step: "compile sample Java classes",
            path: javac,
            detail: format!("process exited with {status}"),
        });
    }

    if stub_dir.exists() {
        fs::remove_dir_all(&stub_dir).map_err(|error| PackageBuildError::AtPath {
            step: "remove temporary stub directory",
            path: stub_dir,
            detail: error.to_string(),
        })?;
    }
    Ok(())
}

fn resolve_jdk_tool(name: &str) -> PathBuf {
    let executable = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };

    if let Some(java_home) = env::var_os("JAVA_HOME") {
        let candidate = PathBuf::from(java_home).join("bin").join(&executable);
        if candidate.is_file() {
            return candidate;
        }
    }

    PathBuf::from(executable)
}

fn reset_dir(dir: &Path, step: &'static str) -> Result<(), PackageBuildError> {
    if dir.exists() {
        fs::remove_dir_all(dir).map_err(|error| PackageBuildError::AtPath {
            step,
            path: dir.to_path_buf(),
            detail: error.to_string(),
        })?;
    }
    fs::create_dir_all(dir).map_err(|error| PackageBuildError::AtPath {
        step,
        path: dir.to_path_buf(),
        detail: error.to_string(),
    })
}

fn write_file(path: &Path, bytes: &[u8], step: &'static str) -> Result<(), PackageBuildError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| PackageBuildError::AtPath {
            step,
            path: parent.to_path_buf(),
            detail: error.to_string(),
        })?;
    }
    fs::write(path, bytes).map_err(|error| PackageBuildError::AtPath {
        step,
        path: path.to_path_buf(),
        detail: error.to_string(),
    })
}
