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
use mocha_bytecode::JarBuilder;
use mocha_core::error::MochaError;
use serde::Deserialize;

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
}

struct CrateMeta {
    package_name: String,
    lib_name: String,
    version: String,
    manifest_dir: PathBuf,
    target_dir: PathBuf,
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

pub(crate) fn run(
    path: PathBuf,
    output_override: Option<PathBuf>,
    release: bool,
    extra_natives: Vec<String>,
    offline: bool,
) -> Result<(), MochaError> {
    let started = Instant::now();
    let manifest_path = resolve_manifest_path(&path)?;

    let pb = new_spinner("[1/4] Reading crate metadata...");
    let meta = load_crate_metadata(&manifest_path, offline).inspect_err(|_| pb.finish_and_clear())?;
    pb.finish_with_message(format!(
        "[1/4] Loaded {} v{}",
        meta.package_name, meta.version
    ));

    let profile = if release { "release" } else { "debug" };
    let build_started = Instant::now();
    let pb = new_spinner(format!("[2/4] Building {} ({profile})...", meta.package_name));
    let cdylib_path = build_cdylib(&manifest_path, &meta.package_name, release, offline, &pb)
        .inspect_err(|_| pb.finish_and_clear())?;
    let lib_file_name = cdylib_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&meta.lib_name);
    pb.finish_with_message(format!(
        "[2/4] Built {lib_file_name} ({:.2}s)",
        build_started.elapsed().as_secs_f64()
    ));

    let pb = new_spinner("[3/4] Synthesizing JVM classes...");
    let (raw_jar, has_natives) =
        invoke_cdylib_pack(&cdylib_path, &meta.lib_name).inspect_err(|_| pb.finish_and_clear())?;
    let mut jar = JarBuilder::from_bytes(&raw_jar).map_err(|error| {
        pb.finish_and_clear();
        MochaError::InvalidInput(format!("invalid JAR from mocha_pack!: {error}"))
    })?;
    pb.finish_with_message("[3/4] Synthesized JVM classes");

    let pb = new_spinner("[4/4] Packaging JAR & bundling resources...");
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
        let file_name = cdylib_path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| {
                pb.finish_and_clear();
                MochaError::InvalidInput(format!(
                    "non-UTF-8 native library filename: {}",
                    cdylib_path.display()
                ))
            })?;
        let entry_path = format!(
            "META-INF/natives/{}-{}/{file_name}",
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        let native_bytes = fs::read(&cdylib_path).inspect_err(|_| pb.finish_and_clear())?;
        jar = jar.add_entry(entry_path.clone(), native_bytes);
        bundled_natives.push(entry_path);
    }

    if has_natives {
        for spec in &extra_natives {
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
            let entry_path = format!("META-INF/natives/{platform}/{file_name}");
            jar = jar.add_entry(entry_path.clone(), native_bytes);
            bundled_natives.push(entry_path);
        }
    }

    let out_path = output_override.unwrap_or_else(|| {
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
        pb.finish_with_message(format!("[4/4] {summary}"));
    }

    if !has_natives {
        println!("  mode           : pure JVM (no native methods)");
    }
    if resource_count > 0 {
        println!("  resources      : {resource_count} file(s)");
    }
    for entry in bundled_natives {
        println!("  bundled native : {entry}");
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
        mocha,
    })
}

fn build_cdylib(
    manifest_path: &Path,
    package_name: &str,
    release: bool,
    offline: bool,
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
                pb.set_message(format!(
                    "[2/4] Building {package_name} ({profile}): {target_name}"
                ));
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
    // SAFETY: Loading the just-compiled cdylib to call its `mocha_pack_jar_v1`
    // and `mocha_pack_free_v1` C-ABI symbols.
    let library = unsafe { Library::new(cdylib_path) }.map_err(|error| {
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
