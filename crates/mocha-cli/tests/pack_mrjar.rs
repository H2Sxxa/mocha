use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use mocha_bytecode::JarBuilder;
use ristretto_classfile::{ClassFile, Version};
use tempfile::TempDir;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

fn toml_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn run_mocha_pack(fixture_dir: &Path, out_jar: &Path, target_dir: &Path) {
    let mocha_bin = env!("CARGO_BIN_EXE_mocha");
    let output = Command::new(mocha_bin)
        .arg("pack")
        .arg(fixture_dir)
        .arg("--offline")
        .arg("-o")
        .arg(out_jar)
        .env("CARGO_TARGET_DIR", target_dir)
        .output()
        .expect("failed to execute mocha pack");

    assert!(
        output.status.success(),
        "mocha pack failed (status: {:?})\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[test]
fn pack_preserves_multi_release_manifest_with_custom_resources_manifest() {
    let tmp = TempDir::new().expect("create tempdir");
    let fixture_dir = tmp.path().join("ffm-fixture");
    let src_dir = fixture_dir.join("src");
    let resources_meta_inf = fixture_dir.join("resources").join("META-INF");
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&resources_meta_inf).unwrap();

    let mocha_jvm_path = toml_path(&workspace_root().join("crates").join("mocha-jvm"));
    let cargo_toml = format!(
        r#"[workspace]

[package]
name = "ffm-pack-fixture"
version = "0.1.0"
edition = "2024"

[lib]
name = "ffm_pack_fixture"
crate-type = ["cdylib"]

[package.metadata.mocha]
resources = "resources"
bundle_native = false

[dependencies]
mocha-jvm = {{ path = "{mocha_jvm_path}" }}

[patch.crates-io]
ristretto_classfile = {{ git = "https://github.com/theseus-rs/ristretto", branch = "main" }}
"#
    );
    fs::write(fixture_dir.join("Cargo.toml"), cargo_toml).unwrap();
    fs::copy(workspace_root().join("Cargo.lock"), fixture_dir.join("Cargo.lock")).unwrap();

    let lib_rs = r#"mocha_jvm::export!();

#[mocha_jvm::mocha_bind("demo/FfmFixtureTarget", backend = "auto", lazy = true)]
pub trait JFfmFixtureTarget {
    #[ffm]
    fn health(&self) -> i32;
}
"#;
    fs::write(src_dir.join("lib.rs"), lib_rs).unwrap();

    let custom_manifest = concat!(
        "Manifest-Version: 1.0\r\n",
        "Implementation-Title: FfmPackFixture\r\n",
        "Implementation-Version: 9.8.7\r\n",
        "X-Custom-Mod: preserved\r\n",
        "\r\n",
    );
    fs::write(resources_meta_inf.join("MANIFEST.MF"), custom_manifest).unwrap();

    let out_jar = tmp.path().join("out.jar");
    let target_dir = tmp.path().join("target");
    run_mocha_pack(&fixture_dir, &out_jar, &target_dir);

    let jar = JarBuilder::open(&out_jar).expect("open packed JAR");
    let manifest_bytes = jar
        .entry("META-INF/MANIFEST.MF")
        .expect("packed JAR must contain META-INF/MANIFEST.MF");
    let manifest = std::str::from_utf8(manifest_bytes).expect("MANIFEST.MF should be UTF-8");

    assert!(
        manifest.contains("Multi-Release: true"),
        "packed MR-JAR manifest must declare Multi-Release: true, got:\n{manifest}"
    );
    assert!(
        manifest.contains("Implementation-Title: FfmPackFixture"),
        "custom Implementation-Title lost:\n{manifest}"
    );
    assert!(
        manifest.contains("Implementation-Version: 9.8.7"),
        "custom Implementation-Version lost:\n{manifest}"
    );
    assert!(
        manifest.contains("X-Custom-Mod: preserved"),
        "custom X-Custom-Mod lost:\n{manifest}"
    );

    let base_path = "mocha/generated/ffm_pack_fixture/FfmUpcallRuntime.class";
    let versioned_path = "META-INF/versions/22/mocha/generated/ffm_pack_fixture/FfmUpcallRuntime.class";

    let base_bytes = jar
        .entry(base_path)
        .expect("root FfmUpcallRuntime.class should exist");
    let versioned_bytes = jar
        .entry(versioned_path)
        .expect("META-INF/versions/22/.../FfmUpcallRuntime.class should exist");

    let base_cf = ClassFile::from_bytes(base_bytes).expect("parse base FfmUpcallRuntime");
    let versioned_cf =
        ClassFile::from_bytes(versioned_bytes).expect("parse versioned FfmUpcallRuntime");

    assert_eq!(base_cf.version, Version::Java8 { minor: 0 });
    assert!(
        base_cf.methods.len() < 5,
        "base stub should only contain no-op methods, found {}",
        base_cf.methods.len()
    );
    assert!(
        !String::from_utf8_lossy(base_bytes).contains("java/lang/foreign"),
        "Java 8 base FfmUpcallRuntime stub must not reference java/lang/foreign"
    );
    assert!(
        versioned_cf.methods.len() >= 20,
        "versioned Java 22 FfmUpcallRuntime should contain full FFM runtime methods, found {}",
        versioned_cf.methods.len()
    );
    assert!(
        String::from_utf8_lossy(versioned_bytes).contains("java/lang/foreign"),
        "versioned Java 22 FfmUpcallRuntime should reference java/lang/foreign"
    );
}

#[test]
fn pack_without_versioned_entries_preserves_custom_manifest_verbatim() {
    let tmp = TempDir::new().expect("create tempdir");
    let fixture_dir = tmp.path().join("plain-fixture");
    let src_dir = fixture_dir.join("src");
    let resources_meta_inf = fixture_dir.join("resources").join("META-INF");
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&resources_meta_inf).unwrap();

    let mocha_jvm_path = toml_path(&workspace_root().join("crates").join("mocha-jvm"));
    let cargo_toml = format!(
        r#"[workspace]

[package]
name = "plain-pack-fixture"
version = "0.1.0"
edition = "2024"

[lib]
name = "plain_pack_fixture"
crate-type = ["cdylib"]

[package.metadata.mocha]
resources = "resources"
bundle_native = false

[dependencies]
mocha-jvm = {{ path = "{mocha_jvm_path}" }}

[patch.crates-io]
ristretto_classfile = {{ git = "https://github.com/theseus-rs/ristretto", branch = "main" }}
"#
    );
    fs::write(fixture_dir.join("Cargo.toml"), cargo_toml).unwrap();
    fs::copy(workspace_root().join("Cargo.lock"), fixture_dir.join("Cargo.lock")).unwrap();

    let lib_rs = r#"mocha_jvm::export!();

#[mocha_jvm::mocha_class("demo/PlainFixture")]
pub struct PlainFixture;

#[mocha_jvm::mocha_class_impl]
impl PlainFixture {
    pub fn double(x: i32) -> i32 {
        x * 2
    }
}
"#;
    fs::write(src_dir.join("lib.rs"), lib_rs).unwrap();

    let custom_manifest = b"Manifest-Version: 1.0\nZ-Order: first\nA-Order: second\n";
    fs::write(resources_meta_inf.join("MANIFEST.MF"), custom_manifest).unwrap();

    let out_jar = tmp.path().join("plain.jar");
    let target_dir = tmp.path().join("target");
    run_mocha_pack(&fixture_dir, &out_jar, &target_dir);

    let jar = JarBuilder::open(&out_jar).expect("open packed plain JAR");
    assert!(
        !jar.has_versioned_entries(),
        "plain fixture should not produce META-INF/versions/ entries"
    );
    assert_eq!(
        jar.entry("META-INF/MANIFEST.MF"),
        Some(custom_manifest.as_slice()),
        "plain JAR manifest must not be rewritten"
    );
}
