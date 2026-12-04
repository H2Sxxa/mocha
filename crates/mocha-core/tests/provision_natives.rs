use std::path::PathBuf;

use mocha_bytecode::{ClassBuilder, MethodSig, MethodSpec, Type};
use mocha_core::{
    model::{PatchFile, PatchPackage},
    provision::ProvisionSpec,
};

fn native_class() -> Vec<u8> {
    ClassBuilder::new("mocha/test/Native")
        .method(MethodSpec::public_static_native(
            "hello",
            MethodSig::new([], Type::object("java/lang/String")),
        ))
        .build()
        .expect("native class should build")
}

fn package(provision: &str) -> PatchPackage {
    let manifest = r#"{
  "schema": "mocha.patch/v1",
  "id": "native-provision-test",
  "stages": [
    {
      "id": "provision",
      "engine": "provision",
      "mode": "provision",
      "entry": "provision.json"
    }
  ]
}"#;
    let files = vec![
        PatchFile {
            relative: PathBuf::from("mocha.json"),
            bytes: manifest.as_bytes().to_vec().into(),
        },
        PatchFile {
            relative: PathBuf::from("provision.json"),
            bytes: provision.as_bytes().to_vec().into(),
        },
        PatchFile {
            relative: PathBuf::from("classes/mocha/test/Native.chocolate"),
            bytes: native_class().into(),
        },
    ];
    PatchPackage::from_files(None, files).expect("package should load")
}

fn resolve(provision: &str) -> Result<(), String> {
    let package = package(provision);
    let bytes = package
        .entry_bytes(std::path::Path::new("provision.json"))
        .expect("provision spec should exist");
    let spec = ProvisionSpec::parse(bytes, std::path::Path::new("provision.json"))
        .map_err(|error| error.to_string())?;
    spec.resolve(&package, "provision")
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[test]
fn resolves_declared_native_methods() {
    resolve(
        r#"{
  "host": "java/lang/Object",
  "classes": [
    {
      "name": "mocha/test/Native",
      "asset": "classes/mocha/test/Native.chocolate",
      "natives": [
        {"name": "hello", "descriptor": "()Ljava/lang/String;"}
      ]
    }
  ]
}"#,
    )
    .expect("declared native should resolve");
}

#[test]
fn rejects_undeclared_native_methods() {
    let error = resolve(
        r#"{
  "host": "java/lang/Object",
  "classes": [
    {
      "name": "mocha/test/Native",
      "asset": "classes/mocha/test/Native.chocolate"
    }
  ]
}"#,
    )
    .expect_err("undeclared native should fail");
    assert!(error.contains("is not declared in `natives`"), "{error}");
}

#[test]
fn rejects_descriptor_mismatches() {
    let error = resolve(
        r#"{
  "host": "java/lang/Object",
  "classes": [
    {
      "name": "mocha/test/Native",
      "asset": "classes/mocha/test/Native.chocolate",
      "natives": [
        {"name": "hello", "descriptor": "()V"}
      ]
    }
  ]
}"#,
    )
    .expect_err("descriptor mismatch should fail");
    assert!(error.contains("has no method"), "{error}");
}

#[test]
fn rejects_duplicate_native_declarations() {
    let error = resolve(
        r#"{
  "host": "java/lang/Object",
  "classes": [
    {
      "name": "mocha/test/Native",
      "asset": "classes/mocha/test/Native.chocolate",
      "natives": [
        {"name": "hello", "descriptor": "()Ljava/lang/String;"},
        {"name": "hello", "descriptor": "()Ljava/lang/String;"}
      ]
    }
  ]
}"#,
    )
    .expect_err("duplicate native should fail");
    assert!(error.contains("more than once"), "{error}");
}
