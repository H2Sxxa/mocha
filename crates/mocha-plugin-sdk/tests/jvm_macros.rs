use mocha_bytecode::{ClassBuilder, MethodSig, MethodSpec, Type};
use mocha_plugin_sdk::{
    InjectAction, mocha_class, mocha_class_impl, mocha_fn, mocha_inject, mocha_jvm_inject,
};

mod java_bindings {
    use mocha_plugin_sdk::mocha_bind;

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
    mocha_plugin_sdk::java_println!(JMath::max(m, len));
    m + len
}

#[mocha_class("mocha/generated/MathHelper")]
pub struct MathHelper;

#[mocha_class_impl]
impl MathHelper {
    pub fn double(x: i32) -> i32 {
        x * 2
    }

    pub fn calc(n: i32) -> i32 {
        let mut acc = 0;
        let mut i = 0;
        while i < n {
            acc += Self::double(i);
            i += 1;
        }
        acc
    }
}

#[mocha_fn]
fn greet_and_return(#[rust] message: &str, x: i32) -> i32 {
    mocha_plugin_sdk::java_println!(message);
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
    let bytes = MathHelper::build_bytes().expect("sibling-calling JVM class should build");
    assert!(!bytes.is_empty());
    assert_eq!(MathHelper::CLASS_NAME, "mocha/generated/MathHelper");
}

const BARE_CLASS_NAME: &str = "mocha/generated/BareClassName";

#[mocha_class(BARE_CLASS_NAME)]
pub struct BareClassName;

#[mocha_class_impl]
impl BareClassName {
    pub fn answer() -> i32 {
        42
    }
}

#[test]
fn mocha_class_accepts_bare_const_class_name() {
    assert_eq!(BareClassName::CLASS_NAME, "mocha/generated/BareClassName");
    let bytes = BareClassName::build_bytes().expect("bare const class name should build");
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

#[mocha_plugin_sdk::mocha_shared(class = "mocha/generated/SharedTickState")]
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

#[mocha_plugin_sdk::mocha_bind("mocha/generated/SecretTarget", widen = "extendable")]
trait JSecretTarget {
    #[java(name = "secretStep", widen = "accessible")]
    fn secret_step(&self, delta: i32) -> i32;

    #[java(field = "fps", widen = "mutable")]
    fn fps(&self) -> i32;

    #[java(field = "fps", setter)]
    fn set_fps(&self, value: i32);
}

#[mocha_fn]
fn boost_fps(target: mocha_plugin_sdk::JvmObject, delta: i32) -> i32 {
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

#[mocha_plugin_sdk::mocha_native]
fn report_anomaly(value: i32) -> bool {
    value > 100
}

#[mocha_fn]
fn direct_hybrid_call(x: i32) -> i32 {
    let doubled: i32 = MathHelper::double(x);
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
fn on_entity_tick(this: mocha_plugin_sdk::JvmObject, delta: f32) {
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
    on_entity_tick(mocha_plugin_sdk::JvmObject::null(), 0.05);
}

#[mocha_jvm_inject(
    class = "demo/Combat",
    method = "applyDamage",
    descriptor = "(I)I",
    at = "head"
)]
fn guard_damage_inline_native(damage: i32) -> i32 {
    if damage > 1000 {
        mocha_plugin_sdk::native!({
            let _ = "logged anomaly";
        });
        let blocked: bool = mocha_plugin_sdk::native!(|damage| -> bool { damage > 5000 });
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
