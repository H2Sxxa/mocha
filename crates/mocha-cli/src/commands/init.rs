use std::{fs, path::PathBuf};

use mocha_core::error::MochaError;

pub(crate) fn run(dir: PathBuf, id: Option<String>) -> Result<(), MochaError> {
    if dir.exists() {
        return Err(MochaError::InvalidInput(format!(
            "target directory `{}` already exists",
            dir.display()
        )));
    }
    let dir_name = dir
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            MochaError::InvalidInput(format!("invalid plugin directory `{}`", dir.display()))
        })?;
    let crate_name = dir_name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>();
    let plugin_id = id.unwrap_or_else(|| crate_name.replace('-', "."));
    let engine_id = plugin_id.clone();

    fs::create_dir_all(dir.join("src"))?;

    let cargo_toml = format!(
        r#"[package]
name = "{crate_name}"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
mocha-bytecode = "0.1"
mocha-plugin-sdk = "0.1"

[build-dependencies]
mocha-bytecode = "0.1"
"#
    );

    let lib_rs = format!(
        r#"use mocha_plugin_sdk::{{
    NativeError, PluginContext, mocha_jvm_inject, mocha_plugin, register_injects,
}};

#[mocha_jvm_inject(
    class = "com/example/App",
    method = "greet",
    descriptor = "(Ljava/lang/String;)Ljava/lang/String;",
    at = "head"
)]
fn on_greet(name: String) {{
    native!(|name| {{
        println!("[{plugin_id}] greet called with: {{name}}");
    }});
}}

#[mocha_plugin(id = "{plugin_id}", engines = ["{engine_id}"])]
fn init(ctx: &PluginContext<'_>) -> Result<(), NativeError> {{
    register_injects!(ctx, "{engine_id}", env!("CARGO_PKG_VERSION"), [on_greet])?;
    Ok(())
}}
"#
    );

    let build_rs = format!(
        r#"use mocha_bytecode::{{PatchBuilder, PatchStage}};

fn main() {{
    PatchBuilder::new("{crate_name}-patch")
        .stage(
            PatchStage::new("inject", "{engine_id}")
                .target("com/example/App"),
        )
        .write("target/patch")
        .expect("failed to write patch package");
}}
"#
    );

    fs::write(dir.join("Cargo.toml"), cargo_toml)?;
    fs::write(dir.join("src/lib.rs"), lib_rs)?;
    fs::write(dir.join("build.rs"), build_rs)?;

    println!("created Mocha plugin `{plugin_id}` in {}", dir.display());
    println!("  Cargo.toml");
    println!("  src/lib.rs");
    println!("  build.rs");
    Ok(())
}
