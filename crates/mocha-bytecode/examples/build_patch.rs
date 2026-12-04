use std::env;

use mocha_bytecode::{
    BranchOp, ClassAccessFlags, ClassBuilder, CodeBuilder, MethodSig, MethodSpec, PatchBuilder,
    Type,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let output = env::args()
        .nth(1)
        .unwrap_or_else(|| "examples/provision".to_string());

    let mut hello = CodeBuilder::new();
    hello.string("hello from generated").return_object();

    let mut size = CodeBuilder::new();
    size.load_arg(0)
        .invoke_virtual("java/lang/String", "length", "()I")
        .return_int();

    let mut pick = CodeBuilder::new();
    pick.load_arg(0)
        .if_else(
            BranchOp::Eq,
            |code| {
                code.int(7);
            },
            |code| {
                code.int(9);
            },
        )
        .return_int();

    let bridge = ClassBuilder::new("mocha/generated/Bridge")
        .access(ClassAccessFlags::PUBLIC | ClassAccessFlags::FINAL | ClassAccessFlags::SUPER)
        .method(
            MethodSpec::public_static(
                "hello",
                MethodSig::new([], Type::object("java/lang/String")),
            )
            .code(hello),
        )
        .method(
            MethodSpec::public_static(
                "size",
                MethodSig::new([Type::object("java/lang/String")], Type::Int),
            )
            .code(size),
        )
        .method(
            MethodSpec::public_static("pick", MethodSig::new([Type::Int], Type::Int)).code(pick),
        );

    PatchBuilder::new("provision-example")
        .provision("java/lang/Object", bridge)
        .write(&output)?;
    println!("wrote patch to {output}");
    Ok(())
}
