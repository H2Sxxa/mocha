use std::env;

use mocha_bytecode::{ClassBuilder, MethodSig, MethodSpec, PatchBuilder, Type};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let output = env::args()
        .nth(1)
        .unwrap_or_else(|| "examples/bridge".to_string());

    let bridge = ClassBuilder::new("mocha/generated/Bridge")
        .method(MethodSpec::public_static_native(
            "hello",
            MethodSig::new([], Type::object("java/lang/String")),
        ))
        .method(MethodSpec::public_static_native(
            "add",
            MethodSig::new([Type::Int, Type::Int], Type::Int),
        ))
        .method(MethodSpec::public_static_native(
            "echo",
            MethodSig::new(
                [Type::object("java/lang/String")],
                Type::object("java/lang/String"),
            ),
        ))
        .method(MethodSpec::public_static_native(
            "context_echo",
            MethodSig::new(
                [Type::object("java/lang/String")],
                Type::object("java/lang/String"),
            ),
        ))
        .method(MethodSpec::public_static_native(
            "fail",
            MethodSig::new([], Type::object("java/lang/String")),
        ))
        .method(MethodSpec::public_static_native(
            "boom",
            MethodSig::new([], Type::Void),
        ));

    PatchBuilder::new("native-bridge-example")
        .provision("java/lang/Object", bridge)
        .write(&output)?;
    println!("wrote patch to {output}");
    Ok(())
}
