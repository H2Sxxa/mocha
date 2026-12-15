use mocha_bytecode::{ClassBuilder, MethodSig, MethodSpec, Type};
use mocha_jvm::mocha_jvm_inject;

#[mocha_jvm_inject(
    class = "demo/Combat",
    method = "applyDamage",
    descriptor = "(I)I",
    at = "overwrite"
)]
fn guard_damage_inline_native(damage: i32) -> i32 {
    if damage > 1000 {
        mocha_jvm::native!({
            let _ = "logged anomaly";
        });
        let blocked: bool = mocha_jvm::native!(|damage| -> bool { damage > 5000 });
        if blocked {
            return 0;
        }
    }
    damage
}

#[mocha_jvm::mocha_native(class = "demo/standalone/NativeBridge")]
fn standalone_add(a: i32, b: i32) -> i32 {
    a + b
}

#[mocha_jvm::mocha_native(class = "demo/standalone/TransformerBridge")]
fn transform_class_bytes(bytes: Vec<u8>) -> Result<Vec<u8>, mocha_jvm::NativeError> {
    let hooks = mocha_jvm::inject_hooks!(guard_damage_inline_native);
    mocha_jvm::apply_inject_hooks_to_bytes(&bytes, &hooks)
        .map(|updated| updated.unwrap_or(bytes))
        .map_err(mocha_jvm::NativeError::runtime)
}

#[test]
fn standalone_jar_builder_packages_native_bridge_and_offline_aot_inject() {
    use mocha_bytecode::CodeBuilder;
    use mocha_jvm::{JvmJarBuilder, NativeManifest, inject_hooks, register_natives};

    // 1. Build an input JAR containing a target class `demo/Combat.applyDamage(I)I`.
    let mut orig_code = CodeBuilder::new();
    orig_code.load_arg(0).return_int();
    let target_class = ClassBuilder::new("demo/Combat").method(
        MethodSpec::public_static("applyDamage", MethodSig::new([Type::Int], Type::Int))
            .code(orig_code),
    );
    let orig_class_bytes = target_class.build().expect("build original class");
    let input_jar_bytes = JvmJarBuilder::new()
        .add_class(target_class)
        .expect("build target class")
        .build_bytes()
        .expect("build input jar");

    // 2. Collect standalone #[mocha_native] signatures + offline AOT #[mocha_jvm_inject] hooks.
    let manifest = NativeManifest::new();
    register_natives!(&manifest, standalone_add, transform_class_bytes)
        .expect("collect native manifest");
    assert!(
        manifest
            .entries()
            .iter()
            .any(|e| e.name == "transform_class_bytes" && e.descriptor == "([B)[B")
    );
    let hooks = inject_hooks!(guard_damage_inline_native);

    let patched_jar_bytes = JvmJarBuilder::from_bytes(&input_jar_bytes)
        .expect("open input jar")
        .add_native_manifest(&manifest, Some("my_standalone_lib"))
        .expect("add native bridge")
        .apply_inject_hooks(&hooks, Some("my_standalone_lib"))
        .expect("apply AOT inject hooks")
        .build_bytes()
        .expect("build patched jar");

    // 3. Re-open patched JAR and verify all expected classes and manifest exist.
    let reopened = JvmJarBuilder::from_bytes(&patched_jar_bytes).expect("reopen patched jar");
    assert!(reopened.entry("META-INF/MANIFEST.MF").is_some());
    let patched_combat = reopened
        .entry("demo/Combat.class")
        .expect("patched Combat.class");
    assert!(
        patched_combat.len() > orig_class_bytes.len(),
        "expected offline AOT inject to weave bytecode into demo/Combat.class"
    );
    assert!(reopened.entry("demo/standalone/NativeBridge.class").is_some());
    assert!(
        reopened
            .entry("demo/standalone/TransformerBridge.class")
            .is_some()
    );
    assert!(
        reopened
            .entry("mocha/generated/mocha_jvm_NativeBridge.class")
            .is_some()
    );
}
