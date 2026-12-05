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
