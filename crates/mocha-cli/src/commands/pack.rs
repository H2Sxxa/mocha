use std::{
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    slice,
    time::{Duration, Instant},
};

use indicatif::{ProgressBar, ProgressStyle};
use libloading::Library;
use mocha_bytecode::{CompressionMethod, JarBuilder};
use mocha_core::error::MochaError;
use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuntimeMode {
    Split,
    Single,
}

pub(crate) struct PackOptions {
    pub(crate) path: PathBuf,
    pub(crate) output_override: Option<PathBuf>,
    pub(crate) release: bool,
    pub(crate) extra_natives: Vec<String>,
    pub(crate) offline: bool,
    pub(crate) split_override: Option<RuntimeMode>,
    pub(crate) native_compression: CompressionMethod,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BuildKind {
    PackStage { enable_pack_feature: bool },
    RuntimeStage,
    SingleFull,
}

#[repr(C)]
struct MochaPackBuffer {
    ptr: *mut u8,
    len: usize,
    cap: usize,
    is_error: bool,
    has_natives: bool,
}

type PackJarFn = unsafe extern "C" fn(*const u8, usize) -> MochaPackBuffer;
type PackFreeFn = unsafe extern "C" fn(MochaPackBuffer);

#[derive(Debug, Default, Deserialize)]
struct MochaPackMetadata {
    output: Option<String>,
    resources: Option<String>,
    #[serde(default)]
    bundle_native: bool,
    #[serde(default)]
    runtime_bytecode: bool,
}

struct CrateMeta {
    package_name: String,
    lib_name: String,
    version: String,
    manifest_dir: PathBuf,
    target_dir: PathBuf,
    mocha_jvm_default_features_disabled: bool,
    mocha: MochaPackMetadata,
}

fn new_spinner(message: impl Into<String>) -> ProgressBar {
    let pb = ProgressBar::new_spinner();
    pb.set_style(
        ProgressStyle::with_template("{spinner:.cyan} {msg}")
            .expect("valid indicatif template")
            .tick_strings(&["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏", "✔"]),
    );
    pb.enable_steady_tick(Duration::from_millis(80));
    pb.set_message(message.into());
    pb
}

pub(crate) fn run(options: PackOptions) -> Result<(), MochaError> {
    let started = Instant::now();
    let manifest_path = resolve_manifest_path(&options.path)?;

    let pb = new_spinner("[1/4] Reading crate metadata...");
    let meta = load_crate_metadata(&manifest_path, options.offline)
        .inspect_err(|_| pb.finish_and_clear())?;

    let mode = options.split_override.unwrap_or_else(|| {
        if meta.mocha.runtime_bytecode {
            RuntimeMode::Single
        } else {
            RuntimeMode::Split
        }
    });
    let will_split = mode == RuntimeMode::Split && meta.mocha.bundle_native;
    let total_steps = if will_split { 5 } else { 4 };

    pb.finish_with_message(format!(
        "[1/{total_steps}] Loaded {} v{}",
        meta.package_name, meta.version
    ));

    // Stage 1: Build a cdylib capable of running `mocha_pack_jar_v1`.
    // In split mode, use debug profile for speed since this binary is only used
    // to synthesize `.class` files and is never bundled into the final JAR.
    let pack_release = match mode {
        RuntimeMode::Split => false,
        RuntimeMode::Single => options.release,
    };
    let pack_kind = match mode {
        RuntimeMode::Split => BuildKind::PackStage {
            enable_pack_feature: meta.mocha_jvm_default_features_disabled,
        },
        RuntimeMode::Single => BuildKind::SingleFull,
    };
    let pack_profile = if pack_release { "release" } else { "debug" };
    let build_started = Instant::now();
    let stage1_label = match mode {
        RuntimeMode::Split => format!(
            "[2/{total_steps}] Building {} pack stage ({pack_profile})...",
            meta.package_name
        ),
        RuntimeMode::Single => format!(
            "[2/{total_steps}] Building {} ({pack_profile})...",
            meta.package_name
        ),
    };
    let pb = new_spinner(stage1_label);
    let pack_cdylib_path = build_cdylib(
        &manifest_path,
        &meta.package_name,
        pack_release,
        options.offline,
        pack_kind,
        2,
        total_steps,
        &pb,
    )
    .inspect_err(|_| pb.finish_and_clear())?;
    let lib_file_name = pack_cdylib_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&meta.lib_name);
    pb.finish_with_message(format!(
        "[2/{total_steps}] Built {lib_file_name} ({:.2}s)",
        build_started.elapsed().as_secs_f64()
    ));

    let pb = new_spinner(format!("[3/{total_steps}] Synthesizing JVM classes..."));
    let (raw_jar, has_natives) =
        invoke_cdylib_pack(&pack_cdylib_path, &meta.lib_name).inspect_err(|_| pb.finish_and_clear())?;
    let mut jar = JarBuilder::from_bytes(&raw_jar).map_err(|error| {
        pb.finish_and_clear();
        MochaError::InvalidInput(format!("invalid JAR from mocha_pack!: {error}"))
    })?;
    pb.finish_with_message(format!("[3/{total_steps}] Synthesized JVM classes"));

    // Stage 2: Build the slim runtime-only cdylib (no bytecode generator).
    let runtime_cdylib_path = if will_split && has_natives {
        let rt_profile = if options.release { "release" } else { "debug" };
        let rt_started = Instant::now();
        let pb = new_spinner(format!(
            "[4/{total_steps}] Building {} runtime native ({rt_profile})...",
            meta.package_name
        ));
        let path = build_cdylib(
            &manifest_path,
            &meta.package_name,
            options.release,
            options.offline,
            BuildKind::RuntimeStage,
            4,
            total_steps,
            &pb,
        )
        .inspect_err(|_| pb.finish_and_clear())?;
        let rt_size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        pb.finish_with_message(format!(
            "[4/{total_steps}] Built slim runtime {lib_file_name} ({:.1} KiB, {:.2}s)",
            rt_size as f64 / 1024.0,
            rt_started.elapsed().as_secs_f64()
        ));
        path
    } else {
        pack_cdylib_path
    };

    let final_step = total_steps;
    let pb = new_spinner(format!(
        "[{final_step}/{total_steps}] Packaging JAR & bundling resources..."
    ));
    let mut resource_count = 0usize;
    if let Some(resources_rel) = &meta.mocha.resources {
        let resources_dir = meta.manifest_dir.join(resources_rel);
        if !resources_dir.is_dir() {
            pb.finish_and_clear();
            return Err(MochaError::InvalidInput(format!(
                "[package.metadata.mocha].resources directory not found: {}",
                resources_dir.display()
            )));
        }
        resource_count = add_dir_entries(&mut jar, &resources_dir, &resources_dir)
            .inspect_err(|_| pb.finish_and_clear())?;
    }

    let mut bundled_natives = Vec::new();
    if meta.mocha.bundle_native && has_natives {
        let file_name = runtime_cdylib_path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| {
                pb.finish_and_clear();
                MochaError::InvalidInput(format!(
                    "non-UTF-8 native library filename: {}",
                    runtime_cdylib_path.display()
                ))
            })?;
        let entry_path = format!(
            "META-INF/natives/{}-{}/{file_name}",
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        let native_bytes = fs::read(&runtime_cdylib_path).inspect_err(|_| pb.finish_and_clear())?;
        let raw_len = native_bytes.len();
        jar = jar.add_entry_with_compression(
            entry_path.clone(),
            native_bytes,
            options.native_compression,
        );
        bundled_natives.push((entry_path, raw_len));
    }

    if has_natives {
        for spec in &options.extra_natives {
            let Some((platform, file_str)) = spec.split_once('=') else {
                pb.finish_and_clear();
                return Err(MochaError::InvalidInput(format!(
                    "invalid --native `{spec}`; expected `<os>-<arch>=<path>`"
                )));
            };
            let platform = platform.trim();
            let file_path = PathBuf::from(file_str.trim());
            let file_name = file_path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| {
                    pb.finish_and_clear();
                    MochaError::InvalidInput(format!(
                        "invalid native path in --native `{spec}`"
                    ))
                })?;
            let native_bytes = fs::read(&file_path).map_err(|error| {
                pb.finish_and_clear();
                MochaError::InvalidInput(format!(
                    "failed to read --native file `{}`: {error}",
                    file_path.display()
                ))
            })?;
            let raw_len = native_bytes.len();
            let entry_path = format!("META-INF/natives/{platform}/{file_name}");
            jar = jar.add_entry_with_compression(
                entry_path.clone(),
                native_bytes,
                options.native_compression,
            );
            bundled_natives.push((entry_path, raw_len));
        }
    }

    let out_path = options.output_override.unwrap_or_else(|| {
        if let Some(configured) = &meta.mocha.output {
            let p = PathBuf::from(configured);
            if p.is_absolute() {
                p
            } else {
                meta.manifest_dir.join(p)
            }
        } else {
            meta.target_dir
                .join(format!("{}-{}.jar", meta.lib_name, meta.version))
        }
    });

    if jar.has_versioned_entries() {
        jar = jar.multi_release();
    }

    jar.write(&out_path).map_err(|error| {
        pb.finish_and_clear();
        MochaError::InvalidInput(format!("failed to write {}: {error}", out_path.display()))
    })?;
    let jar_size = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
    let summary = format!(
        "Packed {} ({:.1} KiB) in {:.2}s",
        out_path.display(),
        jar_size as f64 / 1024.0,
        started.elapsed().as_secs_f64()
    );
    if pb.is_hidden() {
        println!("{summary}");
    } else {
        pb.finish_with_message(format!("[{final_step}/{total_steps}] {summary}"));
    }

    if !has_natives {
        println!("  mode           : pure JVM (no native methods)");
    } else if will_split {
        println!("  runtime mode   : split (bytecode generator stripped)");
    } else {
        println!("  runtime mode   : single (full)");
    }
    if resource_count > 0 {
        println!("  resources      : {resource_count} file(s)");
    }
    let compression_label = match options.native_compression {
        CompressionMethod::Deflated => "deflate",
        CompressionMethod::Stored => "stored",
    };
    for (entry, raw_len) in bundled_natives {
        println!(
            "  bundled native : {entry} ({:.1} KiB raw, {compression_label})",
            raw_len as f64 / 1024.0
        );
    }
    Ok(())
}

fn resolve_manifest_path(path: &Path) -> Result<PathBuf, MochaError> {
    let candidate = if path.is_dir() {
        path.join("Cargo.toml")
    } else {
        path.to_path_buf()
    };
    if !candidate.is_file() {
        return Err(MochaError::InvalidInput(format!(
            "Cargo.toml not found at {}",
            candidate.display()
        )));
    }
    Ok(fs::canonicalize(&candidate).unwrap_or(candidate))
}

fn load_crate_metadata(manifest_path: &Path, offline: bool) -> Result<CrateMeta, MochaError> {
    let mut cmd = Command::new("cargo");
    cmd.args(["metadata", "--no-deps", "--format-version", "1", "--manifest-path"])
        .arg(manifest_path);
    if offline {
        cmd.arg("--offline");
    }
    let output = cmd.output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(MochaError::InvalidInput(format!(
            "cargo metadata failed: {}",
            stderr.trim()
        )));
    }

    let root: serde_json::Value = serde_json::from_slice(&output.stdout).map_err(|error| {
        MochaError::InvalidInput(format!("failed to parse cargo metadata JSON: {error}"))
    })?;
    let target_dir = PathBuf::from(
        root.get("target_directory")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| MochaError::InvalidInput("cargo metadata missing target_directory".into()))?,
    );
    let packages = root
        .get("packages")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| MochaError::InvalidInput("cargo metadata missing packages".into()))?;

    let canonical_target = fs::canonicalize(manifest_path).unwrap_or_else(|_| manifest_path.to_path_buf());
    let package = packages
        .iter()
        .find(|pkg| {
            pkg.get("manifest_path")
                .and_then(serde_json::Value::as_str)
                .map(|p| fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p)) == canonical_target)
                .unwrap_or(false)
        })
        .or_else(|| packages.first())
        .ok_or_else(|| MochaError::InvalidInput("no package found in cargo metadata".into()))?;

    let package_name = package
        .get("name")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| MochaError::InvalidInput("package missing name".into()))?
        .to_string();
    let version = package
        .get("version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("0.1.0")
        .to_string();

    let lib_name = package
        .get("targets")
        .and_then(serde_json::Value::as_array)
        .and_then(|targets| {
            targets.iter().find_map(|target| {
                let kinds = target.get("kind")?.as_array()?;
                let is_cdylib = kinds.iter().any(|k| k.as_str() == Some("cdylib"));
                if is_cdylib {
                    target.get("name")?.as_str().map(ToString::to_string)
                } else {
                    None
                }
            })
        })
        .ok_or_else(|| {
            MochaError::InvalidInput(format!(
                "crate `{package_name}` does not define a `cdylib` library target"
            ))
        })?;

    let mocha_jvm_default_features_disabled = package
        .get("dependencies")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|deps| {
            deps.iter().any(|dep| {
                dep.get("name").and_then(serde_json::Value::as_str) == Some("mocha-jvm")
                    && dep
                        .get("uses_default_features")
                        .and_then(serde_json::Value::as_bool)
                        == Some(false)
            })
        });

    let mocha = match package.get("metadata").and_then(|m| m.get("mocha")) {
        Some(value) => serde_json::from_value::<MochaPackMetadata>(value.clone()).map_err(|error| {
            MochaError::InvalidInput(format!("invalid [package.metadata.mocha]: {error}"))
        })?,
        None => MochaPackMetadata::default(),
    };

    let manifest_dir = manifest_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    Ok(CrateMeta {
        package_name,
        lib_name,
        version,
        manifest_dir,
        target_dir,
        mocha_jvm_default_features_disabled,
        mocha,
    })
}

fn encoded_rustflags_with_runtime_cfg() -> String {
    let mut parts: Vec<String> = if let Ok(encoded) = std::env::var("CARGO_ENCODED_RUSTFLAGS") {
        if encoded.is_empty() {
            Vec::new()
        } else {
            encoded.split('\x1f').map(ToString::to_string).collect()
        }
    } else if let Ok(flags) = std::env::var("RUSTFLAGS") {
        flags.split_whitespace().map(ToString::to_string).collect()
    } else {
        Vec::new()
    };
    parts.push("--cfg".to_string());
    parts.push("mocha_runtime".to_string());
    parts.join("\x1f")
}

#[allow(clippy::too_many_arguments)]
fn build_cdylib(
    manifest_path: &Path,
    package_name: &str,
    release: bool,
    offline: bool,
    kind: BuildKind,
    step: usize,
    total_steps: usize,
    pb: &ProgressBar,
) -> Result<PathBuf, MochaError> {
    let mut cmd = Command::new("cargo");
    cmd.args(["build", "--manifest-path"])
        .arg(manifest_path)
        .args(["--lib", "--message-format=json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if release {
        cmd.arg("--release");
    }
    if offline {
        cmd.arg("--offline");
    }
    match kind {
        BuildKind::PackStage {
            enable_pack_feature: true,
        } => {
            cmd.args(["--features", "mocha-jvm/pack"]);
        }
        BuildKind::RuntimeStage => {
            cmd.env("CARGO_ENCODED_RUSTFLAGS", encoded_rustflags_with_runtime_cfg())
                .env_remove("RUSTFLAGS");
        }
        BuildKind::PackStage {
            enable_pack_feature: false,
        }
        | BuildKind::SingleFull => {}
    }
    let mut child = cmd.spawn()?;

    let mut stderr_handle = child.stderr.take().map(|mut stderr| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = stderr.read_to_string(&mut buf);
            buf
        })
    });

    let mut artifact: Option<PathBuf> = None;
    let profile = if release { "release" } else { "debug" };
    let stage_desc = match kind {
        BuildKind::PackStage { .. } => "pack stage",
        BuildKind::RuntimeStage => "runtime native",
        BuildKind::SingleFull => "",
    };
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let Ok(msg) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            if msg.get("reason").and_then(serde_json::Value::as_str) != Some("compiler-artifact") {
                continue;
            }
            if let Some(target_name) = msg
                .get("target")
                .and_then(|t| t.get("name"))
                .and_then(serde_json::Value::as_str)
            {
                if stage_desc.is_empty() {
                    pb.set_message(format!(
                        "[{step}/{total_steps}] Building {package_name} ({profile}): {target_name}"
                    ));
                } else {
                    pb.set_message(format!(
                        "[{step}/{total_steps}] Building {package_name} {stage_desc} ({profile}): {target_name}"
                    ));
                }
            }
            let Some(filenames) = msg.get("filenames").and_then(serde_json::Value::as_array) else {
                continue;
            };
            for file in filenames.iter().filter_map(serde_json::Value::as_str) {
                let path = PathBuf::from(file);
                let is_shared_lib = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| matches!(ext, "dll" | "so" | "dylib"));
                if is_shared_lib {
                    artifact = Some(path);
                }
            }
        }
    }

    let status = child.wait()?;
    let stderr = stderr_handle
        .take()
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    if !status.success() {
        return Err(MochaError::InvalidInput(format!(
            "cargo build failed for `{package_name}`:\n{}",
            stderr.trim()
        )));
    }

    artifact.ok_or_else(|| {
        MochaError::InvalidInput(format!(
            "cargo build did not produce a cdylib (.dll/.so/.dylib) for `{package_name}`"
        ))
    })
}

fn invoke_cdylib_pack(cdylib_path: &Path, lib_name: &str) -> Result<(Vec<u8>, bool), MochaError> {
    // Copy the shared library to a temp file before loading so the OS (notably
    // Windows) never keeps a file lock on `target/debug/<lib>.dll` when Stage 2
    // rebuilds the same artifact path.
    let ext = cdylib_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    let temp_lib = tempfile::Builder::new()
        .prefix("mocha-pack-")
        .suffix(&ext)
        .tempfile()?;
    let temp_path = temp_lib.into_temp_path();
    fs::copy(cdylib_path, &temp_path)?;

    // SAFETY: Loading the just-compiled cdylib copy to call its `mocha_pack_jar_v1`
    // and `mocha_pack_free_v1` C-ABI symbols.
    let library = unsafe { Library::new(&temp_path) }.map_err(|error| {
        MochaError::InvalidInput(format!(
            "failed to load built library {}: {error}",
            cdylib_path.display()
        ))
    })?;

    // SAFETY: `mocha_pack_jar_v1` and `mocha_pack_free_v1` are generated by `mocha_jvm::mocha_pack!`.
    let pack_fn: libloading::Symbol<'_, PackJarFn> =
        unsafe { library.get(b"mocha_pack_jar_v1\0") }.map_err(|_| {
            MochaError::InvalidInput(format!(
                "{} does not export `mocha_pack_jar_v1` (add `mocha_jvm::export!()` in src/lib.rs)",
                cdylib_path.display()
            ))
        })?;
    // SAFETY: Paired deallocator symbol exported by `mocha_jvm::mocha_pack!`.
    let free_fn: libloading::Symbol<'_, PackFreeFn> =
        unsafe { library.get(b"mocha_pack_free_v1\0") }.map_err(|_| {
            MochaError::InvalidInput(format!(
                "{} does not export `mocha_pack_free_v1`",
                cdylib_path.display()
            ))
        })?;

    // SAFETY: `lib_name` is a valid UTF-8 byte slice for the duration of the call.
    let buf = unsafe { pack_fn(lib_name.as_ptr(), lib_name.len()) };
    let copied = if buf.ptr.is_null() || buf.len == 0 {
        Vec::new()
    } else {
        // SAFETY: `buf.ptr` is valid for `buf.len` bytes until `free_fn(buf)` is called.
        unsafe { slice::from_raw_parts(buf.ptr, buf.len) }.to_vec()
    };
    let is_error = buf.is_error;
    let has_natives = buf.has_natives;
    // SAFETY: `buf` was returned by `pack_fn` from this same library and freed exactly once.
    unsafe { free_fn(buf) };

    if is_error {
        let msg = String::from_utf8_lossy(&copied);
        return Err(MochaError::InvalidInput(format!("mocha_pack! failed: {msg}")));
    }
    Ok((copied, has_natives))
}

fn add_dir_entries(jar: &mut JarBuilder, root: &Path, dir: &Path) -> Result<usize, MochaError> {
    let mut count = 0usize;
    let mut entries = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.path());

    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            count += add_dir_entries(jar, root, &path)?;
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|error| MochaError::InvalidInput(error.to_string()))?;
            let zip_path = rel.to_string_lossy().replace('\\', "/");
            let bytes = fs::read(&path)?;
            *jar = std::mem::take(jar).add_entry(zip_path, bytes);
            count += 1;
        }
    }
    Ok(count)
}
