use mocha_bytecode::{ClassBuilder, MethodSig, MethodSpec, Type};
use mocha_jvm::{mocha_class, mocha_class_impl, mocha_fn};

#[mocha_class("mocha/generated/QualifiedMacrosDemo")]
pub struct QualifiedMacrosDemo;

#[mocha_class_impl]
impl QualifiedMacrosDemo {
    pub fn run() -> i32 {
        let value = mocha_jvm::jvm!(|code| -> i32 {
            code.int(7);
        });
        mocha_jvm::java_println!(value);
        value + 1
    }
}

#[test]
fn qualified_jvm_and_println_macros_build_and_verify() {
    let bytes = QualifiedMacrosDemo::build_bytes()
        .expect("qualified jvm! / java_println! should produce verifier-valid bytecode");
    assert!(!bytes.is_empty());
}

#[mocha_fn]
fn qualified_native_add(x: i32) -> i32 {
    let extra: i32 = mocha_jvm::native!(|x| -> i32 { x + 2 });
    x + extra
}

#[test]
fn qualified_native_macro_builds_and_verifies() {
    let bytes = ClassBuilder::new("mocha/generated/QualifiedNativeCaller")
        .method(
            MethodSpec::public_static("add", MethodSig::new([Type::Int], Type::Int))
                .code(qualified_native_add()),
        )
        .build()
        .expect("qualified native! should produce verifier-valid bytecode");
    assert!(!bytes.is_empty());
}
