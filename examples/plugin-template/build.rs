use std::{
    env,
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use mocha_bytecode::{
    ClassBuilder, CodeBuilder, MethodSig, MethodSpec, PatchBuilder, PatchStage, Type,
};
use serde_json::json;

const PLUGIN_ID: &str = "mocha.template";
const PLUGIN_LIBRARY: &str = "mocha_plugin_template";
const PATCH_ID: &str = "plugin-template";
const HOST_CLASS: &str = "mocha/template/Host";

fn main() -> Result<(), Box<dyn Error>> {
    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").ok_or("missing manifest dir")?);
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing OUT_DIR")?);
    let package_dir = env::var_os("MOCHA_PLUGIN_TEMPLATE_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| out_dir.join("package"));

    let patch_dir = package_dir.join("patch");
    let sample_dir = package_dir.join("sample");
    reset_dir(&patch_dir)?;
    reset_dir(&sample_dir)?;

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=java/mocha/template/Host.java");
    println!("cargo:rerun-if-changed=java/mocha/template/Harness.java");
    println!("cargo:rerun-if-env-changed=JAVA_HOME");
    println!("cargo:rerun-if-env-changed=MOCHA_PLUGIN_TEMPLATE_OUT");

    let bridge = ClassBuilder::new("mocha/generated/TemplateBridge")
        .method(MethodSpec::public_static_native(
            "hello",
            MethodSig::new([], Type::object("java/lang/String")),
        ))
        .method(MethodSpec::public_static_native(
            "add",
            MethodSig::new([Type::Int, Type::Int], Type::Int),
        ))
        .method(MethodSpec::public_static_native(
            "echo",
            MethodSig::new(
                [Type::object("java/lang/String")],
                Type::object("java/lang/String"),
            ),
        ))
        .method(MethodSpec::public_static_native(
            "context_echo",
            MethodSig::new(
                [Type::object("java/lang/String")],
                Type::object("java/lang/String"),
            ),
        ))
        .method(
            MethodSpec::public_static(
                "version",
                MethodSig::new([], Type::object("java/lang/String")),
            )
            .code({
                let mut code = CodeBuilder::new();
                code.string(env!("CARGO_PKG_VERSION")).return_object();
                code
            }),
        );

    let stub_bytes = bridge.build()?;

    PatchBuilder::new(PATCH_ID)
        .provision_bootstrap(bridge)
        .stage(
            PatchStage::new("template", "template")
                .order(100)
                .entry("template.json")
                .target(HOST_CLASS),
        )
        .write(&patch_dir)?;

    write_file(
        &patch_dir.join("template.json"),
        serde_json::to_vec_pretty(&json!({
            "method": "message",
            "descriptor": "()Ljava/lang/String;",
            "message": "template engine: patched Host.message()",
        }))?,
    )?;

    compile_sample(&manifest_dir, &sample_dir, &stub_bytes)?;

    write_file(
        &package_dir.join("plugin.json"),
        serde_json::to_vec_pretty(&json!({
            "schema": "mocha.plugin-package/v1",
            "id": PLUGIN_ID,
            "version": env!("CARGO_PKG_VERSION"),
            "library": PLUGIN_LIBRARY,
            "patch": "patch",
            "sample": "sample",
        }))?,
    )?;

    println!(
        "cargo:rustc-env=MOCHA_PLUGIN_TEMPLATE_PACKAGE={}",
        package_dir.display()
    );
    Ok(())
}

fn compile_sample(
    manifest_dir: &Path,
    sample_dir: &Path,
    template_bridge: &[u8],
) -> Result<(), Box<dyn Error>> {
    let stub_dir = sample_dir.join("stubs");
    let classes = sample_dir.join("classes");
    let stub_class = stub_dir.join("mocha/generated/TemplateBridge.class");
    write_file(&stub_class, template_bridge.to_vec())?;
    fs::create_dir_all(&classes)?;

    let java_dir = manifest_dir.join("java/mocha/template");
    let javac = tool("javac");
    run(
        Command::new(&javac)
            .arg("-source")
            .arg("8")
            .arg("-target")
            .arg("8")
            .arg("-Xlint:-options")
            .arg("-cp")
            .arg(&stub_dir)
            .arg("-d")
            .arg(&classes)
            .arg(java_dir.join("Host.java"))
            .arg(java_dir.join("Harness.java")),
        "compile plugin-template sample",
    )?;
    fs::remove_dir_all(&stub_dir)?;
    Ok(())
}

fn tool(name: &str) -> PathBuf {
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

fn run(command: &mut Command, action: &str) -> Result<(), Box<dyn Error>> {
    let status = command
        .status()
        .map_err(|error| format!("failed to {action}: {error}"))?;
    if !status.success() {
        return Err(format!("failed to {action}: {status}").into());
    }
    Ok(())
}

fn reset_dir(dir: &Path) -> std::io::Result<()> {
    if dir.exists() {
        fs::remove_dir_all(dir)?;
    }
    fs::create_dir_all(dir)
}

fn write_file(path: &Path, bytes: Vec<u8>) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, bytes)
}
