use std::{env, fs, path::PathBuf};

use mocha_bytecode::{
    ClassAccessFlags, ClassBuilder, CodeBuilder, Instruction, MethodAccessFlags, MethodSpec,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let output = env::args()
        .nth(1)
        .ok_or("usage: emit_bridge <output.chocolate>")?;

    let mut hello = CodeBuilder::new();
    hello.string("hello from generated").return_object();

    let mut size = CodeBuilder::new();
    size.raw(Instruction::Aload_0)
        .invoke_virtual("java/lang/String", "length", "()I")
        .return_int();

    let bytes = ClassBuilder::new("mocha/generated/Bridge")
        .access(ClassAccessFlags::PUBLIC | ClassAccessFlags::FINAL | ClassAccessFlags::SUPER)
        .method(
            MethodSpec::new(
                "hello",
                "()Ljava/lang/String;",
                MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC,
            )
            .code(hello),
        )
        .method(
            MethodSpec::new(
                "size",
                "(Ljava/lang/String;)I",
                MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC,
            )
            .code(size),
        )
        .build()?;

    let output = PathBuf::from(output);
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&output, bytes)?;
    println!("wrote {}", output.display());
    Ok(())
}
