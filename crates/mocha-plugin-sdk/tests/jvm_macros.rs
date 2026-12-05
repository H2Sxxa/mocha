use mocha_bytecode::{ClassBuilder, MethodSig, MethodSpec, Type};
use mocha_plugin_sdk::{InjectAction, mocha_inject, mocha_jvm, mocha_jvm_class};

mod java_bindings {
    use mocha_plugin_sdk::mocha_java;

    #[mocha_java("java/lang/Math")]
    pub trait JMath {
        fn max(a: i32, b: i32) -> i32;
    }

    #[mocha_java("java/lang/String")]
    pub trait JString {
        fn length(&self) -> i32;

        #[java(name = "startsWith")]
        fn starts_with(&self, prefix: String) -> bool;
    }
}

use java_bindings::{JMath, JString};

#[mocha_jvm]
fn score_with_bindings(a: i32, b: i32, text: String) -> i32 {
    let m: i32 = JMath::max(a, b);
    let len: i32 = JString::length(text);
    println!(JMath::max(m, len));
    m + len
}

#[mocha_jvm_class("mocha/generated/MathHelper")]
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

#[mocha_jvm]
fn greet_and_return(#[rust] message: &str, x: i32) -> i32 {
    println!(message);
    if x < 0 {
        return 0;
    }
    x + 1
}

#[mocha_inject(
    class = "demo/Target",
    method = "answer",
    descriptor = "()I",
    at = "overwrite",
    jvm = true
)]
fn overwrite_answer() -> i32 {
    42
}

#[test]
fn mocha_jvm_class_supports_sibling_calls() {
    let bytes = math::build_bytes().expect("sibling-calling JVM class should build");
    assert!(!bytes.is_empty());
    assert_eq!(math::CLASS_NAME, "mocha/generated/MathHelper");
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
fn mocha_java_cross_module_bindings_build_valid_bytecode() {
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
        .expect("cross-module #[mocha_java] method should build");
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

#[mocha_plugin_sdk::mocha_java("mocha/generated/SecretTarget", widen = "extendable")]
trait JSecretTarget {
    #[java(name = "secretStep", widen = "accessible")]
    fn secret_step(&self, delta: i32) -> i32;

    #[java(field = "fps", widen = "mutable")]
    fn fps(&self) -> i32;

    #[java(field = "fps", setter)]
    fn set_fps(&self, value: i32);
}

#[mocha_jvm]
fn boost_fps(target: Object, delta: i32) -> i32 {
    let cur: i32 = JSecretTarget::fps(target);
    let next: i32 = JSecretTarget::secret_step(target, delta);
    JSecretTarget::set_fps(target, cur + next);
    cur + next
}

#[test]
fn mocha_java_widen_and_field_bindings_apply_to_class_patcher() {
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
        .expect("caller bytecode using #[mocha_java] field/method bindings should assemble");
    assert!(!caller.is_empty());
}
