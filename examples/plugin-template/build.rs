//! Build-time asset generator for the distributable plugin template.
//!
//! Writes the patch package (`patch/`), compiles the sample Java harness
//! (`sample/classes/`), and emits `plugin.json`.
//!
//! Note: `mocha/generated/TemplateBridge` is synthesized dynamically at runtime
//! by `mocha-agent` from `register_natives!` in `src/lib.rs`, so the patch does
//! not need a `provision` stage or `.chocolate` file. The stub class below is
//! only used as a compile-time classpath entry so `javac` can compile the sample
//! `Harness.java` (pure bytecode-injection plugins do not need a stub at all).

use std::error::Error;

use mocha_bytecode::{
    ClassBuilder, MethodSig, PatchBuilder, PatchStage, PluginPackageBuilder, Type,
};
use serde_json::json;

fn main() -> Result<(), Box<dyn Error>> {
    let string = Type::object("java/lang/String");

    // 1. Assemble the patch package: only the `template` engine stage is needed;
    //    `mocha/generated/TemplateBridge` is synthesized dynamically at runtime.
    let patch = PatchBuilder::new("plugin-template").stage(
        PatchStage::new("template", "template")
            .order(100)
            .entry("template.json")
            .target("mocha/template/Host"),
    );

    // 2. Compile-time stub used solely by `javac` when compiling `sample/classes/Harness.class`.
    //    It is NOT packaged into `patch/` and is removed immediately after `javac` finishes.
    let compile_stub = ClassBuilder::new("mocha/generated/TemplateBridge")
        .native("hello", MethodSig::new([], string.clone()))
        .native("add", MethodSig::new([Type::Int, Type::Int], Type::Int))
        .native("echo", MethodSig::new([string.clone()], string.clone()))
        .native(
            "context_echo",
            MethodSig::new([string.clone()], string.clone()),
        )
        .native("version", MethodSig::new([], string));

    // 3. Materialize the distributable package layout (`plugin.json`, `patch/`, `sample/classes/`):
    //    - Uses `MOCHA_PLUGIN_TEMPLATE_OUT` when set, otherwise falls back to `$OUT_DIR/package`.
    //    - Writes `template.json` as the config entry consumed by `TemplateEngine`.
    //    - Compiles the sample Java sources against `compile_stub`.
    PluginPackageBuilder::new(
        "mocha.template",
        env!("CARGO_PKG_VERSION"),
        "mocha_plugin_template",
    )
    .out_dir_env("MOCHA_PLUGIN_TEMPLATE_OUT")
    .export_package_dir_env("MOCHA_PLUGIN_TEMPLATE_PACKAGE")
    .patch(patch)
    .patch_json_asset(
        "template.json",
        &json!({
            "method": "message",
            "descriptor": "()Ljava/lang/String;",
            "message": "template engine: patched Host.message()",
        }),
    )?
    .sample_java(
        &[
            "java/mocha/template/Host.java",
            "java/mocha/template/Harness.java",
        ],
        &[compile_stub],
    )
    .build()?;

    Ok(())
}
