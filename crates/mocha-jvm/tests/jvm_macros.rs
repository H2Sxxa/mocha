use mocha_bytecode::{ClassBuilder, MethodSig, MethodSpec, Type};
use mocha_jvm::{InjectAction, mocha_inject, mocha_fn, mocha_class, mocha_jvm_inject};

mod java_bindings {
    use mocha_jvm::mocha_bind;

    #[mocha_bind("java/lang/Math")]
    pub trait JMath {
        fn max(a: i32, b: i32) -> i32;
    }

    #[mocha_bind("java/lang/String")]
    pub trait JString {
        fn length(&self) -> i32;

        #[java(name = "startsWith")]
        fn starts_with(&self, prefix: String) -> bool;
    }
}

use java_bindings::{JMath, JString};

#[mocha_fn]
fn score_with_bindings(a: i32, b: i32, text: String) -> i32 {
    let m: i32 = JMath::max(a, b);
    let len: i32 = JString::length(text);
    println!(JMath::max(m, len));
    m + len
}

#[mocha_class("mocha/generated/MathHelper")]
mod math {
    pub fn double(x: i32) -> i32 {
        x * 2
    }

    pub fn calc(n: i32) -> i32 {
        let mut acc = 0;
        let mut i = 0;
        while i < n {
            acc += double(i);
            i += 1;
        }
        acc
    }
}

#[mocha_fn]
fn greet_and_return(#[rust] message: &str, x: i32) -> i32 {
    println!(message);
    if x < 0 {
        return 0;
    }
    x + 1
}

#[mocha_jvm_inject(
    class = "demo/Target",
    method = "answer",
    descriptor = "()I",
    at = "overwrite"
)]
fn overwrite_answer() -> i32 {
    42
}

#[test]
fn mocha_class_supports_sibling_calls() {
    let bytes = math::build_bytes().expect("sibling-calling JVM class should build");
    assert!(!bytes.is_empty());
    assert_eq!(math::CLASS_NAME, "mocha/generated/MathHelper");
}

const BARE_CLASS_NAME: &str = "mocha/generated/BareClassName";

#[mocha_class(BARE_CLASS_NAME)]
mod bare_class_name {
    pub fn answer() -> i32 {
        42
    }
}

#[test]
fn mocha_class_accepts_bare_const_class_name() {
    assert_eq!(bare_class_name::CLASS_NAME, "mocha/generated/BareClassName");
    let bytes = bare_class_name::build_bytes().expect("bare const class name should build");
    assert!(!bytes.is_empty());
}

#[test]
fn mocha_jvm_function_builds_valid_method() {
    let bytes = ClassBuilder::new("mocha/generated/Greet")
        .method(
            MethodSpec::public_static("run", MethodSig::new([Type::Int], Type::Int))
                .code(greet_and_return("hello from mocha_jvm")),
        )
        .build()
        .expect("mocha_jvm method should build");
    assert!(!bytes.is_empty());
}

#[test]
fn mocha_inject_with_jvm_flag_produces_bytecode_action() {
    let hook = __mocha_inject_spec_overwrite_answer();
    assert_eq!(hook.target_class, "demo/Target");
    assert_eq!(hook.target_method, "answer");
    assert!(matches!(hook.action, InjectAction::Bytecode { .. }));
}

#[test]
fn mocha_bind_cross_module_bindings_build_valid_bytecode() {
    let bytes = ClassBuilder::new("mocha/generated/JavaBindingsTest")
        .method(
            MethodSpec::public_static(
                "score",
                MethodSig::new(
                    [Type::Int, Type::Int, Type::object("java/lang/String")],
                    Type::Int,
                ),
            )
            .code(score_with_bindings()),
        )
        .build()
        .expect("cross-module #[mocha_bind] method should build");
    assert!(!bytes.is_empty());
    assert_eq!(JMath::CLASS_NAME, "java/lang/Math");
    assert_eq!(JString::CLASS_NAME, "java/lang/String");
}

#[mocha_jvm::mocha_shared(class = "mocha/generated/SharedTickState")]
struct SharedTickState {
    enabled: bool,
    count: i32,
    speed: f32,
    ticks: i64,
    gravity: f64,
}

#[test]
fn mocha_shared_state_reads_writes_and_builds_jvm_class() {
    assert_eq!(SharedTickState::CLASS_NAME, "mocha/generated/SharedTickState");
    assert!(!SharedTickState::enabled());

    SharedTickState::set_enabled(true);
    SharedTickState::set_count(42);
    SharedTickState::set_speed(2.5);
    SharedTickState::set_ticks(999_999_999);
    SharedTickState::set_gravity(9.81);

    assert!(SharedTickState::enabled());
    assert_eq!(SharedTickState::count(), 42);
    assert!((SharedTickState::speed() - 2.5).abs() < f32::EPSILON);
    assert_eq!(SharedTickState::ticks(), 999_999_999);
    assert!((SharedTickState::gravity() - 9.81).abs() < f64::EPSILON);

    let bytes = SharedTickState::class_bytes().expect("shared state class should assemble");
    assert!(!bytes.is_empty());
}

#[mocha_jvm::mocha_bind("mocha/generated/SecretTarget", widen = "extendable")]
trait JSecretTarget {
    #[java(name = "secretStep", widen = "accessible")]
    fn secret_step(&self, delta: i32) -> i32;

    #[java(field = "fps", widen = "mutable")]
    fn fps(&self) -> i32;

    #[java(field = "fps", setter)]
    fn set_fps(&self, value: i32);
}

#[mocha_fn]
fn boost_fps(target: Object, delta: i32) -> i32 {
    let cur: i32 = JSecretTarget::fps(target);
    let next: i32 = JSecretTarget::secret_step(target, delta);
    JSecretTarget::set_fps(target, cur + next);
    cur + next
}

#[test]
fn mocha_bind_widen_and_field_bindings_apply_to_class_patcher() {
    use mocha_bytecode::{
        ClassAccessFlags, ClassPatcher, CodeBuilder, FieldAccessFlags, FieldSpec,
        MethodAccessFlags,
    };

    let mut secret_body = CodeBuilder::new();
    secret_body.load_arg(0).return_int();

    let original = ClassBuilder::new("mocha/generated/SecretTarget")
        .access(ClassAccessFlags::FINAL | ClassAccessFlags::SUPER)
        .field(FieldSpec::new(
            "fps",
            "I",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::FINAL,
        ))
        .method(
            MethodSpec::new(
                "secretStep",
                "(I)I",
                MethodAccessFlags::PRIVATE | MethodAccessFlags::FINAL,
            )
            .code(secret_body),
        )
        .build()
        .expect("target class should build");

    let spec = JSecretTarget::widen_spec();
    let mut patcher = ClassPatcher::parse(&original).expect("target class should parse");
    assert!(patcher.apply_widen(&spec).expect("widen should succeed"));
    let widened_bytes = patcher.finish().expect("widened class should assemble");

    let inspected = ClassPatcher::parse(&widened_bytes).expect("widened class should re-parse");
    let fields = inspected.fields().expect("fields should decode");
    assert!(fields[0].access.contains(FieldAccessFlags::PUBLIC));
    assert!(!fields[0].access.contains(FieldAccessFlags::PRIVATE));
    assert!(!fields[0].access.contains(FieldAccessFlags::FINAL));

    let methods = inspected.methods().expect("methods should decode");
    assert!(methods[0].access.contains(MethodAccessFlags::PUBLIC));
    assert!(!methods[0].access.contains(MethodAccessFlags::PRIVATE));

    let caller = ClassBuilder::new("mocha/generated/SecretCaller")
        .method(
            MethodSpec::public_static(
                "boost",
                MethodSig::new(
                    [Type::object("mocha/generated/SecretTarget"), Type::Int],
                    Type::Int,
                ),
            )
            .code(boost_fps()),
        )
        .build()
        .expect("caller bytecode using #[mocha_bind] field/method bindings should assemble");
    assert!(!caller.is_empty());
}

#[mocha_jvm::mocha_native]
fn report_anomaly(value: i32) -> bool {
    value > 100
}

#[mocha_fn]
fn direct_hybrid_call(x: i32) -> i32 {
    let doubled: i32 = math::double(x);
    let enabled: bool = SharedTickState::enabled();
    if enabled {
        let flagged: bool = report_anomaly(doubled);
        if flagged {
            SharedTickState::set_count(doubled);
            return 0;
        }
    }
    doubled
}

#[test]
fn mocha_jvm_calls_native_shared_and_jvm_class_without_mocha_bind() {
    assert!(report_anomaly(200));
    let bytes = ClassBuilder::new("mocha/generated/DirectHybridCaller")
        .method(
            MethodSpec::public_static("run", MethodSig::new([Type::Int], Type::Int))
                .code(direct_hybrid_call()),
        )
        .build()
        .expect("direct hybrid caller without #[mocha_bind] should assemble");
    assert!(!bytes.is_empty());
}

#[mocha_inject(
    class = "demo/Entity",
    method = "tick",
    descriptor = "(F)V",
    at = "head"
)]
fn on_entity_tick(this: mocha_jvm::JvmObject, delta: f32) {
    let _ = (this.is_null(), delta);
}

#[test]
fn mocha_inject_native_supports_this_receiver() {
    let spec = __mocha_inject_spec_on_entity_tick();
    match spec.action {
        InjectAction::NativeBridge {
            bridge_descriptor,
            pass_this,
            arg_count,
            ..
        } => {
            assert!(pass_this);
            assert_eq!(arg_count, 1);
            assert_eq!(bridge_descriptor, "(Ljava/lang/Object;F)V");
        }
        InjectAction::Bytecode { .. } => panic!("expected NativeBridge action"),
    }
    on_entity_tick(mocha_jvm::JvmObject::null(), 0.05);
}

#[mocha_jvm_inject(
    class = "demo/Combat",
    method = "applyDamage",
    descriptor = "(I)I",
    at = "overwrite"
)]
fn guard_damage_inline_native(damage: i32) -> i32 {
    if damage > 1000 {
        native!({
            let _ = "logged anomaly";
        });
        let blocked: bool = native!(|damage| -> bool { damage > 5000 });
        if blocked {
            return 0;
        }
    }
    damage
}

#[test]
fn mocha_jvm_inline_native_blocks_lift_and_register_automatically() {
    let spec = __mocha_inject_spec_guard_damage_inline_native();
    match spec.action {
        InjectAction::Bytecode {
            build_code,
            native_registrars,
            ..
        } => {
            assert_eq!(native_registrars.len(), 2);
            let bytes = ClassBuilder::new("mocha/generated/InlineNativeTest")
                .method(
                    MethodSpec::public_static("guard", MethodSig::new([Type::Int], Type::Int))
                        .code(build_code()),
                )
                .build()
                .expect("inline native!() bytecode should assemble");
            assert!(!bytes.is_empty());
        }
        InjectAction::NativeBridge { .. } => panic!("expected Bytecode action"),
    }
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

#[mocha_jvm::mocha_annotation("net/minecraftforge/fml/common/Mod")]
struct ForgeMod {
    modid: &'static str,
    version: &'static str,
    #[java(name = "serverSideOnly")]
    server_side_only: bool,
    tags: &'static [&'static str],
    optional_deps: Option<&'static str>,
}

#[mocha_jvm::mocha_annotation("net/minecraftforge/fml/relauncher/IFMLLoadingPlugin$SortingIndex")]
struct SortingIndex(i32);

#[mocha_jvm::mocha_annotation("net/minecraftforge/fml/common/eventhandler/SubscribeEvent")]
struct SubscribeEvent;

#[mocha_class("demo/annotated/MyMod")]
#[jvm(ForgeMod {
    modid: "demo_mod",
    version: "1.0",
    server_side_only: false,
    tags: &["a", "b"],
    optional_deps: None,
})]
#[jvm(SortingIndex(1001))]
mod annotated_mod {
    #[jvm(SubscribeEvent)]
    pub fn on_tick(x: i32) -> i32 {
        x + 1
    }
}

#[test]
fn jvm_class_emits_runtime_visible_annotations_for_loader_scanning() {
    use ristretto_classfile::{
        ClassFile,
        attributes::{AnnotationElement, Attribute},
    };

    let bytes = annotated_mod::build_bytes().expect("annotated class should build");
    let parsed = ClassFile::from_bytes(&bytes).expect("parse generated classfile");

    let class_annos = parsed
        .attributes
        .iter()
        .find_map(|attr| match attr {
            Attribute::RuntimeVisibleAnnotations { annotations, .. } => Some(annotations),
            _ => None,
        })
        .expect("expected class-level RuntimeVisibleAnnotations");
    assert_eq!(class_annos.len(), 2);

    let mod_type = parsed
        .constant_pool
        .try_get_utf8(class_annos[0].type_index)
        .expect("mod annotation type")
        .to_str_lossy();
    assert_eq!(mod_type, "Lnet/minecraftforge/fml/common/Mod;");
    assert_eq!(class_annos[0].elements.len(), 4);

    let sort_type = parsed
        .constant_pool
        .try_get_utf8(class_annos[1].type_index)
        .expect("sorting index type")
        .to_str_lossy();
    assert_eq!(
        sort_type,
        "Lnet/minecraftforge/fml/relauncher/IFMLLoadingPlugin$SortingIndex;"
    );
    assert!(matches!(
        class_annos[1].elements[0].value,
        AnnotationElement::Int { .. }
    ));

    let method = parsed
        .methods
        .iter()
        .find(|m| {
            parsed
                .constant_pool
                .try_get_utf8(m.name_index)
                .map(|s| s.to_str_lossy() == "on_tick")
                .unwrap_or(false)
        })
        .expect("find on_tick method");
    let method_annos = method
        .attributes
        .iter()
        .find_map(|attr| match attr {
            Attribute::RuntimeVisibleAnnotations { annotations, .. } => Some(annotations),
            _ => None,
        })
        .expect("expected method-level RuntimeVisibleAnnotations");
    assert_eq!(method_annos.len(), 1);
    let sub_type = parsed
        .constant_pool
        .try_get_utf8(method_annos[0].type_index)
        .expect("subscribe annotation type")
        .to_str_lossy();
    assert_eq!(
        sub_type,
        "Lnet/minecraftforge/fml/common/eventhandler/SubscribeEvent;"
    );
}

#[mocha_jvm::mocha_bind("java/lang/Thread")]
trait JThread {}

#[mocha_jvm::mocha_bind(interface = "java/lang/Runnable")]
trait JRunnable {
    fn run(&self);
}

#[mocha_class(
    "demo/oop/MyTask",
    extends = JThread,
    implements = [JRunnable, "java/io/Serializable"]
)]
mod my_task {
    pub fn new() {}

    pub fn run(&self) {
        println!("running task");
    }

    pub fn add_bonus(&self, x: i32) -> i32 {
        let bonus: i32 = 10;
        x + bonus
    }
}

#[test]
fn jvm_class_supports_extends_implements_and_instance_methods() {
    use ristretto_classfile::{ClassFile, MethodAccessFlags};

    let bytes = my_task::build_bytes().expect("oop class should build");
    let parsed = ClassFile::from_bytes(&bytes).expect("parse generated classfile");

    let super_name = parsed
        .constant_pool
        .try_get_class(parsed.super_class)
        .expect("super_class")
        .to_str_lossy();
    assert_eq!(super_name, "java/lang/Thread");

    let ifaces = parsed
        .interfaces
        .iter()
        .map(|&idx| {
            parsed
                .constant_pool
                .try_get_class(idx)
                .expect("interface")
                .to_str_lossy()
                .into_owned()
        })
        .collect::<Vec<_>>();
    assert_eq!(ifaces, vec!["java/lang/Runnable", "java/io/Serializable"]);

    let run_method = parsed
        .methods
        .iter()
        .find(|m| {
            parsed
                .constant_pool
                .try_get_utf8(m.name_index)
                .map(|s| s.to_str_lossy() == "run")
                .unwrap_or(false)
        })
        .expect("find run method");
    assert!(run_method.access_flags.contains(MethodAccessFlags::PUBLIC));
    assert!(!run_method.access_flags.contains(MethodAccessFlags::STATIC));

    let bonus_method = parsed
        .methods
        .iter()
        .find(|m| {
            parsed
                .constant_pool
                .try_get_utf8(m.name_index)
                .map(|s| s.to_str_lossy() == "add_bonus")
                .unwrap_or(false)
        })
        .expect("find add_bonus method");
    let bonus_desc = parsed
        .constant_pool
        .try_get_utf8(bonus_method.descriptor_index)
        .expect("descriptor")
        .to_str_lossy();
    assert_eq!(bonus_desc, "(I)I");
    assert!(!bonus_method.access_flags.contains(MethodAccessFlags::STATIC));
}

#[mocha_jvm::mocha_bind("demo/FfmPlayer", backend = "auto", lazy = true)]
pub trait JFfmPlayer {
    #[ffm]
    #[ctor]
    fn new(hp: i32) -> JFfmPlayer;

    #[ffm]
    fn health(&self) -> i32;

    #[ffm]
    #[rename("setHealth")]
    fn set_health(&self, value: i32);

    #[ffm]
    #[field("hp")]
    fn hp_field(&self) -> i32;

    #[ffm]
    #[field("hp", setter)]
    fn set_hp_field(&self, value: i32);

    fn display_name(&self) -> String;
}

#[mocha_jvm::mocha_native(class = "demo/FfmBridge", ffm = "standard")]
fn ffm_standard_with_ctx(ctx: &mut mocha_jvm::NativeContext, x: i32) -> i32 {
    let _ = ctx.has_jni_env();
    x + 1
}

#[test]
fn mocha_bind_ffm_packs_upcall_runtime_and_compiles_all_member_kinds() {
    let jar = mocha_jvm::build_auto_jar(mocha_jvm::JvmJarBuilder::new(), "ffmtest")
        .expect("build_auto_jar should succeed");
    assert!(
        jar.entry("mocha/generated/ffmtest/FfmUpcallRuntime.class")
            .is_some(),
        "FfmUpcallRuntime.class should be packed when #[ffm] bindings exist"
    );
    assert!(
        jar.entry("mocha/generated/ffmtest/NativeLoader.class")
            .is_some(),
        "NativeLoader.class should be packed"
    );
    // Reference generated FFM methods to ensure type-checking across all kinds
    let _ = JFfmPlayer::new;
    let _ = JFfmPlayer::health;
    let _ = JFfmPlayer::set_health;
    let _ = JFfmPlayer::hp_field;
    let _ = JFfmPlayer::set_hp_field;
    let _ = JFfmPlayer::prewarm_ffm;
    let _ = JFfmPlayer::display_name;

    // F1: Verify Multi-Release JAR layout:
    // - META-INF/versions/22/... holds the full Panama FFM classes
    // - Base FfmUpcallRuntime.class and FfmBinder.class have ZERO java/lang/foreign references
    let mr_upcall = jar
        .entry("META-INF/versions/22/mocha/generated/ffmtest/FfmUpcallRuntime.class")
        .expect("versioned FfmUpcallRuntime.class should be packed under META-INF/versions/22");
    assert!(!mr_upcall.is_empty());
    let mr_binder = jar
        .entry("META-INF/versions/22/mocha/generated/ffmtest/FfmBinder.class")
        .expect("versioned FfmBinder.class should be packed under META-INF/versions/22");
    assert!(!mr_binder.is_empty());

    let base_upcall = jar
        .entry("mocha/generated/ffmtest/FfmUpcallRuntime.class")
        .unwrap();
    let base_upcall_str = String::from_utf8_lossy(base_upcall);
    assert!(
        !base_upcall_str.contains("java/lang/foreign"),
        "Java 8 base FfmUpcallRuntime stub must not reference java/lang/foreign"
    );
    let base_binder = jar.entry("mocha/generated/ffmtest/FfmBinder.class").unwrap();
    let base_binder_str = String::from_utf8_lossy(base_binder);
    assert!(
        !base_binder_str.contains("java/lang/foreign"),
        "Java 8 base FfmBinder stub must not reference java/lang/foreign"
    );

    let jar_bytes = jar.build_bytes().expect("MRJAR should serialize");
    let parsed_jar =
        mocha_jvm::JvmJarBuilder::from_bytes(&jar_bytes).expect("MRJAR should round-trip");
    let manifest = std::str::from_utf8(
        parsed_jar
            .entry("META-INF/MANIFEST.MF")
            .expect("MANIFEST.MF should exist"),
    )
    .expect("MANIFEST.MF should be UTF-8");
    assert!(
        manifest.contains("Multi-Release: true"),
        "MANIFEST.MF must declare Multi-Release: true, got:\n{manifest}"
    );
}

// ---------------------------------------------------------------------------
// B0 (array parameter element inference) + B2 (typed local checkcast) + M5 (SourceFile)
// ---------------------------------------------------------------------------

#[mocha_jvm::mocha_bind("demo/GuiGraphics")]
trait JGuiGraphics {
    fn fill(&self, x1: i32, y1: i32, x2: i32, y2: i32, color: i32);
    #[rename("drawString")]
    fn draw_string(&self, font: JFont, text: JComponent, x: i32, y: i32, color: i32);
}

#[mocha_jvm::mocha_bind("demo/Font")]
trait JFont {}

#[mocha_jvm::mocha_bind("demo/Component")]
trait JComponent {}

#[mocha_jvm::mocha_class("demo/ArrayArgAndCastHelper")]
mod array_arg_and_cast_helper {
    use super::{JComponent, JFont, JGuiGraphics};
    use mocha_jvm::{Array, Object};

    pub fn sum_and_cast(
        receiver: Object,
        refs: Array<Object>,
        log: Array<i32>,
        idx: i32,
    ) -> i32 {
        let g: JGuiGraphics = receiver;
        let f: JFont = refs[0];
        let c: JComponent = refs[1];
        let v: i32 = log[idx];
        log[idx] = v + 1;
        JGuiGraphics::draw_string(g, f, c, v, 0, -1);
        v
    }
}

#[test]
fn array_arg_inference_and_typed_checkcast_verify() {
    let bytes = array_arg_and_cast_helper::build_bytes()
        .expect("array_arg_and_cast_helper should pass bytecode verification");
    let cf = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("valid classfile");

    // M5: SourceFile attribute is present.
    assert!(
        cf.attributes
            .iter()
            .any(|a| matches!(a, ristretto_classfile::attributes::Attribute::SourceFile { .. })),
        "generated #[mocha_class] should include SourceFile attribute"
    );

    let method = cf
        .methods
        .iter()
        .find(|m| cf.constant_pool.try_get_utf8(m.name_index).ok().map(|s| s.to_str_lossy()) == Some(std::borrow::Cow::Borrowed("sum_and_cast")))
        .expect("sum_and_cast method should exist");
    let code = method
        .attributes
        .iter()
        .find_map(|a| match a {
            ristretto_classfile::attributes::Attribute::Code { code, .. } => Some(code),
            _ => None,
        })
        .expect("Code attribute should exist");

    // B0: Array<i32> param uses Iaload/Iastore and Array<Object> param uses Aaload.
    assert!(code.contains(&ristretto_classfile::attributes::Instruction::Iaload));
    assert!(code.contains(&ristretto_classfile::attributes::Instruction::Iastore));
    assert!(code.contains(&ristretto_classfile::attributes::Instruction::Aaload));
    // B2: Typed locals emit Checkcast automatically.
    let checkcasts = code
        .iter()
        .filter(|i| matches!(i, ristretto_classfile::attributes::Instruction::Checkcast(_)))
        .count();
    assert!(
        checkcasts >= 3,
        "expected >= 3 checkcast instructions for JGuiGraphics/JFont/JComponent, got {checkcasts}"
    );
}

// ---------------------------------------------------------------------------
// T1 / T2 / T3 / T4 / T5: #[mocha_txn] + TxnEncoder + TxnContext
// ---------------------------------------------------------------------------

#[mocha_jvm::mocha_txn(class = "demo/DemoGuiTxn", receiver = JGuiGraphics)]
pub trait DemoGuiTxn {
    fn fill(&mut self, x1: i32, y1: i32, x2: i32, y2: i32, color: i32);

    #[rename("drawString")]
    fn text(&mut self, font: JFont, text: JComponent, x: i32, y: i32, color: i32);
}

#[test]
fn mocha_txn_generates_verified_replay_bytecode_and_encodes_records() {
    // 1. Verify generated replay class passes ristretto_classfile verification
    let bytes = DemoGuiTxn::build_bytes().expect("DemoGuiTxn replay class should verify");
    let cf = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("valid classfile");

    assert!(
        cf.attributes
            .iter()
            .any(|a| matches!(a, ristretto_classfile::attributes::Attribute::SourceFile { .. })),
        "generated #[mocha_txn] class should include SourceFile attribute"
    );

    let replay = cf
        .methods
        .iter()
        .find(|m| {
            cf.constant_pool
                .try_get_utf8(m.name_index)
                .ok()
                .map(|s| s.to_str_lossy())
                == Some(std::borrow::Cow::Borrowed("replay"))
        })
        .expect("replay method should exist");
    let desc = cf
        .constant_pool
        .try_get_utf8(replay.descriptor_index)
        .unwrap()
        .to_str_lossy();
    assert_eq!(desc, mocha_jvm::TXN_REPLAY_DESCRIPTOR);

    let code = replay
        .attributes
        .iter()
        .find_map(|a| match a {
            ristretto_classfile::attributes::Attribute::Code { code, .. } => Some(code),
            _ => None,
        })
        .expect("replay Code attribute should exist");

    // Verify IALOAD + AALOAD + CHECKCAST + INVOKEVIRTUAL and zero boxing (no Integer.valueOf)
    assert!(code.contains(&ristretto_classfile::attributes::Instruction::Iaload));
    assert!(code.contains(&ristretto_classfile::attributes::Instruction::Aaload));
    assert!(
        code.iter()
            .any(|i| matches!(i, ristretto_classfile::attributes::Instruction::Checkcast(_)))
    );
    assert!(
        code.iter()
            .any(|i| matches!(i, ristretto_classfile::attributes::Instruction::Invokevirtual(_)))
    );
    let raw_str = String::from_utf8_lossy(&bytes);
    assert!(
        !raw_str.contains("java/lang/Integer"),
        "replay bytecode must not box integers"
    );

    // 2. Verify native recording & stride layout (both stateless and TxnContext-backed)
    assert_eq!(DemoGuiTxn::STRIDE, 6);
    let mut txn = DemoGuiTxn::begin();
    txn.fill(1, 2, 3, 4, -1);
    let null_obj = mocha_jvm::jni::objects::JObject::null();
    txn.text(&null_obj, &null_obj, 10, 20, 0xFF00);
    assert_eq!(txn.op_count(), 2);
    assert_eq!(
        txn.encoder().log_slice(),
        &[
            0, 1, 2, 3, 4, -1, // op 0: fill
            1, 0, 1, 10, 20, 0xFF00, // op 1: text(ref0=0, ref1=1, x=10, y=20, color=0xFF00)
        ]
    );
    assert_eq!(txn.encoder().ref_slice().len(), 2);
    txn.abort();
    assert!(txn.is_empty());

    // 3. Verify TxnContext reusable recording
    let mut ctx = mocha_jvm::TxnContext::<{ DemoGuiTxn::STRIDE }>::with_capacity(8, 4);
    {
        let mut rec = DemoGuiTxn::begin_in(&mut ctx);
        rec.fill(0, 0, 100, 50, 0x112233);
        assert_eq!(rec.op_count(), 1);
    }
    assert_eq!(ctx.encoder().op_count(), 1);
    ctx.abort();
    assert!(ctx.encoder().is_empty());
}

#[mocha_jvm::mocha_txn(class = "demo/DemoNonVoidGuiTxn", receiver = JGuiGraphics)]
pub trait DemoNonVoidGuiTxn {
    fn fill(&mut self, x1: i32, y1: i32, x2: i32, y2: i32, color: i32);

    /// Fabric/Mojmap left-aligned text returns `int` width; replay must discard it with `pop`.
    #[rename("drawString")]
    fn draw_string(
        &mut self,
        font: JFont,
        text: JComponent,
        x: i32,
        y: i32,
        color: i32,
        shadow: bool,
    ) -> i32;

    /// Explicit non-void JVM descriptor on a `()` trait method also discards with `pop`.
    #[java(
        name = "drawString",
        descriptor = "(Ldemo/Font;Ljava/lang/String;IIIZ)I"
    )]
    fn draw_raw_string(
        &mut self,
        font: JFont,
        text: String,
        x: i32,
        y: i32,
        color: i32,
        shadow: bool,
    );

    /// 2-slot return types (`i64` / `f64`) must discard with `pop2`.
    #[rename("measureLong")]
    fn measure_long(&mut self, x: i32) -> i64;

    #[rename("measureDouble")]
    fn measure_double(&mut self, x: i32) -> f64;

    /// Reference return types must discard with `pop`.
    #[rename("label")]
    fn label(&mut self, x: i32) -> JComponent;
}

#[test]
fn mocha_txn_discards_non_void_return_values_in_replay() {
    use ristretto_classfile::attributes::Instruction;

    let bytes = DemoNonVoidGuiTxn::build_bytes()
        .expect("DemoNonVoidGuiTxn replay class with non-void commands should verify");
    let cf = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("valid classfile");

    let replay = cf
        .methods
        .iter()
        .find(|m| {
            cf.constant_pool
                .try_get_utf8(m.name_index)
                .ok()
                .map(|s| s.to_str_lossy())
                == Some(std::borrow::Cow::Borrowed("replay"))
        })
        .expect("replay method should exist");

    let code = replay
        .attributes
        .iter()
        .find_map(|a| match a {
            ristretto_classfile::attributes::Attribute::Code { code, .. } => Some(code),
            _ => None,
        })
        .expect("replay Code attribute should exist");

    let pop_count = code.iter().filter(|i| matches!(i, Instruction::Pop)).count();
    let pop2_count = code
        .iter()
        .filter(|i| matches!(i, Instruction::Pop2))
        .count();
    assert_eq!(
        pop_count, 3,
        "expected 3 POP instructions (draw_string -> i32, draw_raw_string explicit )I, label -> JComponent)"
    );
    assert_eq!(
        pop2_count, 2,
        "expected 2 POP2 instructions (measure_long -> i64, measure_double -> f64)"
    );

    // Verify generated descriptors appear in the constant pool.
    let raw_str = String::from_utf8_lossy(&bytes);
    assert!(raw_str.contains("(Ldemo/Font;Ldemo/Component;IIIZ)I"));
    assert!(raw_str.contains("(Ldemo/Font;Ljava/lang/String;IIIZ)I"));
    assert!(raw_str.contains("(I)J"));
    assert!(raw_str.contains("(I)D"));
    assert!(raw_str.contains("(I)Ldemo/Component;"));

    // Verify recorder methods still return `()` and encode records properly.
    let mut txn = DemoNonVoidGuiTxn::begin();
    let null_obj = mocha_jvm::jni::objects::JObject::null();
    let () = txn.draw_string(&null_obj, &null_obj, 10, 20, -1, true);
    let () = txn.draw_raw_string(&null_obj, &null_obj, 12, 24, -1, false);
    let () = txn.measure_long(7);
    let () = txn.measure_double(8);
    let () = txn.label(9);
    assert_eq!(txn.op_count(), 5);
}

#[mocha_class("mocha/generated/ShortCircuitAndLongLiterals")]
mod short_circuit_and_long_literals {
    pub fn probe(x: i32) -> i32 {
        x + 1
    }

    pub fn short_circuit_and(a: i32, b: i32) -> i32 {
        if a > 0 && probe(b) > 0 {
            return 1;
        }
        0
    }

    pub fn short_circuit_or(a: i32, b: i32) -> i32 {
        if a > 0 || probe(b) > 0 {
            return 1;
        }
        0
    }

    pub fn nested_bool_expr(a: i32, b: i32, c: i32) -> bool {
        let ok: bool = (a > 0 || b > 0) && !(c == 0 || a == b);
        ok && (a < 100 || b < 100)
    }

    pub fn while_short_circuit(n: i32, limit: i32) -> i32 {
        let mut i = 0;
        while i < n && i < limit {
            i += 1;
        }
        i
    }

    pub fn unsuffixed_long_literals(x: i64) -> i64 {
        let inferred = 3_000_000_000;
        let hex_val: i64 = 0x1_0000_0000;
        let mut acc: i64 = 0;
        acc += 1;
        if x > 3_000_000_000 && x < 9_000_000_000 {
            acc = x + 1 + (1 + 3_000_000_000);
        }
        let shifted = (acc << 1) + inferred + hex_val;
        if shifted == -9223372036854775808 || shifted == -2147483649 {
            return 3_000_000_000;
        }
        shifted
    }

    pub fn i32_min_literal(x: i32) -> bool {
        x == -2147483648
    }
}

#[test]
fn mocha_class_supports_short_circuit_booleans_and_large_unsuffixed_literals() {
    use ristretto_classfile::attributes::{Attribute, Instruction};

    let bytes = short_circuit_and_long_literals::build_bytes()
        .expect("class with short-circuit booleans and >i32 unsuffixed literals should verify");
    let cf = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("valid classfile");

    let method_code = |name: &str| -> Vec<Instruction> {
        let method = cf
            .methods
            .iter()
            .find(|m| {
                cf.constant_pool
                    .try_get_utf8(m.name_index)
                    .ok()
                    .map(|s| s.to_str_lossy())
                    == Some(std::borrow::Cow::Borrowed(name))
            })
            .unwrap_or_else(|| panic!("method `{name}` should exist"));
        method
            .attributes
            .iter()
            .find_map(|a| match a {
                Attribute::Code { code, .. } => Some(code.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("method `{name}` should have Code attribute"))
    };

    // Short-circuit `&&`: conditional branch on `a > 0` must precede `invokestatic probe`.
    let and_code = method_code("short_circuit_and");
    let and_branch_idx = and_code
        .iter()
        .position(|i| matches!(i, Instruction::If_icmple(_) | Instruction::Ifle(_)))
        .expect("short_circuit_and should branch on LHS before calling RHS");
    let and_call_idx = and_code
        .iter()
        .position(|i| matches!(i, Instruction::Invokestatic(_)))
        .expect("short_circuit_and should invoke probe");
    assert!(
        and_branch_idx < and_call_idx,
        "&& must branch before evaluating RHS call"
    );

    // Short-circuit `||`: conditional branch on `a > 0` must precede `invokestatic probe`.
    let or_code = method_code("short_circuit_or");
    let or_branch_idx = or_code
        .iter()
        .position(|i| matches!(i, Instruction::If_icmpgt(_) | Instruction::Ifgt(_)))
        .expect("short_circuit_or should branch on LHS before calling RHS");
    let or_call_idx = or_code
        .iter()
        .position(|i| matches!(i, Instruction::Invokestatic(_)))
        .expect("short_circuit_or should invoke probe");
    assert!(
        or_branch_idx < or_call_idx,
        "|| must branch before evaluating RHS call"
    );

    // Large unsuffixed literals must emit Ldc2_w / Lcmp / Lshl / Lreturn.
    let long_code = method_code("unsuffixed_long_literals");
    assert!(
        long_code.iter().any(|i| matches!(i, Instruction::Ldc2_w(_))),
        "large unsuffixed literals should load long constants via ldc2_w"
    );
    assert!(
        long_code.iter().any(|i| matches!(i, Instruction::Lcmp)),
        "comparisons against large unsuffixed literals should use lcmp"
    );
    assert!(
        long_code.iter().any(|i| matches!(i, Instruction::Lshl)),
        "long shift should use lshl with int shift count"
    );
    assert!(
        long_code.iter().any(|i| matches!(i, Instruction::Lreturn)),
        "method should return long via lreturn"
    );

    // `-2147483648` (`i32::MIN`) should parse as i32 without overflowing or emitting `ineg`.
    let min_code = method_code("i32_min_literal");
    assert!(
        !min_code.iter().any(|i| matches!(i, Instruction::Ineg)),
        "negative i32::MIN literal should fold directly without ineg"
    );
}

#[mocha_class("mocha/generated/ExtensibleSyntaxDemo")]
mod extensible_syntax_demo {
    pub fn sum_range(n: i32) -> i32 {
        let mut acc = 0;
        for i in 0..n {
            if i == 2 {
                continue;
            }
            if i == 10 {
                break;
            }
            acc += i;
        }
        acc
    }

    pub fn sum_inclusive(n: i32) -> i32 {
        let mut acc = 0;
        for i in 1..=n {
            acc += i;
        }
        acc
    }

    pub fn loop_with_break(n: i32) -> i32 {
        let mut i = 0;
        loop {
            if i >= n {
                break;
            }
            i += 1;
        }
        i
    }

    pub fn if_value_expr(a: i32, b: i32) -> i64 {
        let max: i64 = if a > b { 3_000_000_000 } else { 1 };
        if a == b { max + 1 } else { max }
    }

    pub fn inline_jvm_escape_hatch(x: i32) -> i32 {
        jvm!(|code| {
            code.raw(mocha_bytecode::Instruction::Nop);
        });
        let extra = jvm!(|code| -> i32 {
            code.int(7);
        });
        x + extra
    }
}

#[test]
fn mocha_class_extensible_syntax_rules_build_and_verify() {
    use ristretto_classfile::attributes::{Attribute, Instruction};

    let bytes = extensible_syntax_demo::build_bytes()
        .expect("extensible syntax rules (for, loop, break/continue, if-expr, jvm!) should verify");
    let cf = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("valid classfile");

    let jvm_method = cf
        .methods
        .iter()
        .find(|m| {
            cf.constant_pool
                .try_get_utf8(m.name_index)
                .ok()
                .map(|s| s.to_str_lossy())
                == Some(std::borrow::Cow::Borrowed("inline_jvm_escape_hatch"))
        })
        .expect("inline_jvm_escape_hatch method should exist");
    let code = jvm_method
        .attributes
        .iter()
        .find_map(|a| match a {
            Attribute::Code { code, .. } => Some(code),
            _ => None,
        })
        .expect("Code attribute should exist");
    assert!(
        code.iter().any(|i| matches!(i, Instruction::Nop)),
        "jvm! escape hatch should emit raw Nop instruction"
    );
}
