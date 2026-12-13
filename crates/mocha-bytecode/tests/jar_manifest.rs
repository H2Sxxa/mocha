use mocha_bytecode::{ClassBuilder, JarBuilder};

fn manifest_text(jar_bytes: &[u8]) -> String {
    let jar = JarBuilder::from_bytes(jar_bytes).expect("valid JAR");
    let raw = jar
        .entry("META-INF/MANIFEST.MF")
        .expect("MANIFEST.MF should exist");
    String::from_utf8(raw.to_vec()).expect("MANIFEST.MF should be UTF-8")
}

#[test]
fn merging_custom_manifest_into_mrjar_preserves_multi_release_and_custom_attrs() {
    let base = JarBuilder::new()
        .add_class(ClassBuilder::new("demo/Runtime"))
        .unwrap()
        .add_versioned_class(22, ClassBuilder::new("demo/Runtime"))
        .unwrap()
        .build_bytes()
        .expect("base MRJAR should build");

    let custom_manifest = b"Manifest-Version: 1.0\r\nImplementation-Title: CustomMod\r\nImplementation-Version: 2.3.4\r\n\r\n".to_vec();
    let repacked = JarBuilder::from_bytes(&base)
        .expect("reopen base MRJAR")
        .add_entry("META-INF/MANIFEST.MF", custom_manifest)
        .build_bytes()
        .expect("repacked MRJAR should build");

    let manifest = manifest_text(&repacked);
    assert!(
        manifest.contains("Multi-Release: true"),
        "expected Multi-Release: true, got:\n{manifest}"
    );
    assert!(
        manifest.contains("Implementation-Title: CustomMod"),
        "expected custom Implementation-Title, got:\n{manifest}"
    );
    assert!(
        manifest.contains("Implementation-Version: 2.3.4"),
        "expected custom Implementation-Version, got:\n{manifest}"
    );
}

#[test]
fn versioned_entries_force_multi_release_even_if_project_manifest_disables_it() {
    let base = JarBuilder::new()
        .add_versioned_class(22, ClassBuilder::new("demo/Runtime"))
        .unwrap()
        .build_bytes()
        .expect("base MRJAR should build");

    let conflicting_manifest =
        b"Manifest-Version: 1.0\nMulti-Release: false\nX-Project: keep-me\n".to_vec();
    let repacked = JarBuilder::from_bytes(&base)
        .expect("reopen base MRJAR")
        .add_entry("META-INF/MANIFEST.MF", conflicting_manifest)
        .build_bytes()
        .expect("repacked MRJAR should build");

    let manifest = manifest_text(&repacked);
    assert!(
        manifest.contains("Multi-Release: true"),
        "expected Multi-Release: true to override false, got:\n{manifest}"
    );
    assert!(
        !manifest.contains("Multi-Release: false"),
        "expected no stale Multi-Release: false, got:\n{manifest}"
    );
    assert!(
        manifest.contains("X-Project: keep-me"),
        "expected project attribute preserved, got:\n{manifest}"
    );
}

#[test]
fn raw_versioned_entry_sets_multi_release_automatically() {
    let jar_bytes = JarBuilder::new()
        .add_entry("META-INF/versions/22/demo/Foo.class", vec![0xCA, 0xFE, 0xBA, 0xBE])
        .build_bytes()
        .expect("build JAR with raw versioned entry");

    let manifest = manifest_text(&jar_bytes);
    assert!(
        manifest.contains("Multi-Release: true"),
        "expected Multi-Release: true, got:\n{manifest}"
    );
}

#[test]
fn merge_preserves_generated_attrs_and_prefers_project_attrs_on_non_structural_conflict() {
    let base = JarBuilder::new()
        .main_class("generated.Main")
        .manifest_attr("X-Generated", "from-builder")
        .build_bytes()
        .expect("base JAR should build");

    let project_manifest =
        b"Manifest-Version: 1.0\r\nMain-Class: project.Main\r\nX-Project: from-resources\r\n\r\n"
            .to_vec();
    let repacked = JarBuilder::from_bytes(&base)
        .expect("reopen base JAR")
        .add_entry("META-INF/MANIFEST.MF", project_manifest)
        .build_bytes()
        .expect("repacked JAR should build");

    let manifest = manifest_text(&repacked);
    assert!(manifest.contains("Main-Class: project.Main"), "got:\n{manifest}");
    assert!(!manifest.contains("Main-Class: generated.Main"), "got:\n{manifest}");
    assert!(manifest.contains("X-Generated: from-builder"), "got:\n{manifest}");
    assert!(manifest.contains("X-Project: from-resources"), "got:\n{manifest}");
    assert!(!manifest.contains("Multi-Release"), "got:\n{manifest}");
}

#[test]
fn non_mrjar_custom_manifest_is_not_rewritten() {
    let raw_custom = b"Manifest-Version: 1.0\nZ-Last: 1\nA-First: 2\n\nName: demo/Plain.class\nCustom-Section: untouched\n";

    let base = JarBuilder::new()
        .add_class(ClassBuilder::new("demo/Plain"))
        .unwrap()
        .build_bytes()
        .expect("plain JAR should build");

    let repacked = JarBuilder::from_bytes(&base)
        .expect("reopen plain JAR")
        .add_entry("META-INF/MANIFEST.MF", raw_custom.to_vec())
        .build_bytes()
        .expect("repacked plain JAR should build");

    let reopened = JarBuilder::from_bytes(&repacked).expect("reopen repacked JAR");
    assert_eq!(
        reopened.entry("META-INF/MANIFEST.MF"),
        Some(raw_custom.as_slice()),
        "custom manifest without versioned entries must remain byte-for-byte identical"
    );

    // A second round-trip without edits must also remain byte-for-byte identical.
    let round_tripped = reopened.build_bytes().expect("second round-trip");
    let reopened2 = JarBuilder::from_bytes(&round_tripped).expect("reopen round-tripped JAR");
    assert_eq!(
        reopened2.entry("META-INF/MANIFEST.MF"),
        Some(raw_custom.as_slice())
    );
}
