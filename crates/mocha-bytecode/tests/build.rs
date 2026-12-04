use mocha_bytecode::{
    Attribute, BootstrapArgument, BootstrapSpec, BranchOp, ClassBuilder, CodeBuilder,
    FieldAccessFlags, FieldSpec, Instruction, JAVA_5, JAVA_8, MethodAccessFlags, MethodHandleKind,
    MethodHandleSpec, MethodSig, MethodSpec, PatchBuilder, PatchStage, Type,
};

fn code_attributes<'a>(
    class: &'a ristretto_classfile::ClassFile<'_>,
    method: usize,
) -> (u16, u16, &'a [Instruction]) {
    match &class.methods[method].attributes[0] {
        Attribute::Code {
            max_stack,
            max_locals,
            code,
            ..
        } => (*max_stack, *max_locals, code.as_slice()),
        other => panic!("expected Code attribute, found {other:?}"),
    }
}

#[test]
fn builds_straight_line_method() {
    let mut body = CodeBuilder::new();
    body.int(42).return_int();

    let bytes = ClassBuilder::new("mocha/generated/Answer")
        .method(
            MethodSpec::new(
                "answer",
                "()I",
                MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC,
            )
            .code(body),
        )
        .build()
        .expect("class should build");

    let class = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("class should parse");
    assert_eq!(
        class.class_name().unwrap().as_str(),
        Some("mocha/generated/Answer")
    );
    let (max_stack, max_locals, code) = code_attributes(&class, 0);
    assert_eq!(max_stack, 1);
    assert_eq!(max_locals, 0);
    assert_eq!(code, &[Instruction::Bipush(42), Instruction::Ireturn]);
}

#[test]
fn resolves_branch_offsets() {
    let mut body = CodeBuilder::new();
    body.raw(Instruction::Iload_0);
    let target = body.new_label();
    body.branch(mocha_bytecode::BranchOp::Eq, target);
    body.int(7).return_int();
    body.place(target);
    body.int(9).return_int();

    let bytes = ClassBuilder::new("mocha/generated/Branch")
        .version(JAVA_5)
        .method(
            MethodSpec::new(
                "pick",
                "(I)I",
                MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC,
            )
            .code(body),
        )
        .build()
        .expect("class should build");

    let class = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("class should parse");
    let (max_stack, max_locals, code) = code_attributes(&class, 0);
    assert_eq!(max_stack, 1);
    assert_eq!(max_locals, 1);
    assert_eq!(code[0], Instruction::Iload_0);
    assert_eq!(code[1], Instruction::Ifeq(6));
}

#[test]
fn builds_java8_control_flow_with_stack_map() {
    let mut body = CodeBuilder::new();
    body.raw(Instruction::Iload_0);
    let target = body.new_label();
    body.branch(mocha_bytecode::BranchOp::Eq, target);
    body.int(7).return_int();
    body.place(target);
    body.int(9).return_int();

    let bytes = ClassBuilder::new("mocha/generated/Branch")
        .version(JAVA_8)
        .method(
            MethodSpec::new(
                "pick",
                "(I)I",
                MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC,
            )
            .code(body),
        )
        .build()
        .expect("Java 8 control flow should build");

    let class = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("class should parse");
    let has_stack_map = class.methods[0].attributes.iter().any(|attribute| {
        matches!(
            attribute,
            Attribute::Code { attributes, .. }
                if attributes
                    .iter()
                    .any(|inner| matches!(inner, Attribute::StackMapTable { .. }))
        )
    });
    assert!(has_stack_map, "Java 8 branch requires a StackMapTable");
}

#[test]
fn builds_invokedynamic_with_bootstrap_methods() {
    let mut lambda_body = CodeBuilder::new();
    lambda_body.return_void();
    let mut body = CodeBuilder::new();
    body.invoke_dynamic(
        BootstrapSpec {
            handle: MethodHandleSpec {
                kind: MethodHandleKind::InvokeStatic,
                owner: "java/lang/invoke/LambdaMetafactory".to_string(),
                name: "metafactory".to_string(),
                descriptor: "(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;Ljava/lang/invoke/MethodType;Ljava/lang/invoke/MethodHandle;Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/CallSite;".to_string(),
            },
            arguments: vec![
                BootstrapArgument::MethodType("()V".to_string()),
                BootstrapArgument::MethodHandle(MethodHandleSpec {
                    kind: MethodHandleKind::InvokeStatic,
                    owner: "mocha/generated/Lambda".to_string(),
                    name: "run".to_string(),
                    descriptor: "()V".to_string(),
                }),
                BootstrapArgument::MethodType("()V".to_string()),
            ],
        },
        "run",
        "()Ljava/lang/Runnable;",
    )
    .return_object();

    let bytes = ClassBuilder::new("mocha/generated/Lambda")
        .method(
            MethodSpec::new(
                "run",
                "()V",
                MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC,
            )
            .code(lambda_body),
        )
        .method(
            MethodSpec::new(
                "make",
                "()Ljava/lang/Runnable;",
                MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC,
            )
            .code(body),
        )
        .build()
        .expect("invokedynamic class should build");

    let class = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("class should parse");
    assert!(class.attributes.iter().any(|attribute| matches!(
        attribute,
        Attribute::BootstrapMethods { methods, .. } if methods.len() == 1
    )));
    let (_, _, code) = code_attributes(&class, 1);
    assert!(matches!(code[0], Instruction::Invokedynamic(_)));
}

#[test]
fn builds_java8_branch_with_category2_locals() {
    let mut body = CodeBuilder::new();
    body.raw(Instruction::Lload_0)
        .raw(Instruction::Lconst_0)
        .raw(Instruction::Lcmp);
    let zero = body.new_label();
    body.branch(BranchOp::Eq, zero);
    body.raw(Instruction::Lload_0).return_long();
    body.place(zero);
    body.raw(Instruction::Lconst_0).return_long();

    let bytes = ClassBuilder::new("mocha/generated/LongBranch")
        .version(JAVA_8)
        .method(
            MethodSpec::new(
                "pick",
                "(J)J",
                MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC,
            )
            .code(body),
        )
        .build()
        .expect("Java 8 branch with a category-2 local should build");

    let class = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("class should parse");
    let frames = class.methods[0]
        .attributes
        .iter()
        .find_map(|attribute| match attribute {
            Attribute::Code { attributes, .. } => attributes.iter().find_map(|inner| match inner {
                Attribute::StackMapTable { frames, .. } => Some(frames),
                _ => None,
            }),
            _ => None,
        })
        .expect("StackMapTable should be present");
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].offset_delta(), 8);
    assert!(matches!(
        &frames[0],
        ristretto_classfile::attributes::StackFrame::SameFrame { frame_type: 8 }
    ));
}

#[test]
fn resolves_uninitialized_objects_in_constructors() {
    let mut body = CodeBuilder::new();
    body.new_object("java/lang/Object")
        .dup()
        .invoke_special("java/lang/Object", "<init>", "()V")
        .return_object();

    let bytes = ClassBuilder::new("mocha/generated/Make")
        .version(JAVA_8)
        .method(
            MethodSpec::new(
                "make",
                "()Ljava/lang/Object;",
                MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC,
            )
            .code(body),
        )
        .build()
        .expect("constructor invocation should build");

    let class = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("class should parse");
    assert_eq!(code_attributes(&class, 0).0, 2);
}

#[test]
fn counts_argument_slots() {
    let mut static_body = CodeBuilder::new();
    static_body.return_void();
    let mut instance_body = CodeBuilder::new();
    instance_body.return_void();

    let bytes = ClassBuilder::new("mocha/generated/Slots")
        .method(
            MethodSpec::new(
                "staticWide",
                "(J)V",
                MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC,
            )
            .code(static_body),
        )
        .method(
            MethodSpec::new("instanceWide", "(J)V", MethodAccessFlags::PUBLIC).code(instance_body),
        )
        .field(FieldSpec::new(
            "VALUE",
            "J",
            FieldAccessFlags::PUBLIC | FieldAccessFlags::STATIC,
        ))
        .build()
        .expect("class should build");

    let class = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("class should parse");
    assert_eq!(code_attributes(&class, 0).1, 2);
    assert_eq!(code_attributes(&class, 1).1, 3);
    assert_eq!(class.fields.len(), 1);
}

#[test]
fn builds_typed_method_signature() {
    let mut body = CodeBuilder::new();
    body.load_arg(0)
        .invoke_virtual("java/lang/String", "length", "()I")
        .return_int();

    let bytes = ClassBuilder::new("mocha/generated/Typed")
        .method(
            MethodSpec::public_static(
                "size",
                MethodSig::new([Type::object("java/lang/String")], Type::Int),
            )
            .code(body),
        )
        .build()
        .expect("typed signature should build");

    let class = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("class should parse");
    let descriptor = class
        .constant_pool
        .try_get_utf8(class.methods[0].descriptor_index)
        .expect("descriptor should resolve");
    assert_eq!(descriptor, "(Ljava/lang/String;)I");
    assert_eq!(code_attributes(&class, 0).0, 1);
    assert_eq!(code_attributes(&class, 0).1, 1);
}

#[test]
fn resolves_arguments_through_category2_slots() {
    let mut body = CodeBuilder::new();
    body.load_arg(0).lstore(4).load_arg(1).return_int();

    let bytes = ClassBuilder::new("mocha/generated/Arguments")
        .method(
            MethodSpec::public_instance("pick", MethodSig::new([Type::Long, Type::Int], Type::Int))
                .code(body),
        )
        .build()
        .expect("arguments should resolve");

    let class = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("class should parse");
    let (_, max_locals, code) = code_attributes(&class, 0);
    assert_eq!(max_locals, 6);
    assert_eq!(code[0], Instruction::Lload_1);
    assert_eq!(code[1], Instruction::Lstore(4));
    assert_eq!(code[2], Instruction::Iload_3);
}

#[test]
fn loads_this_receiver() {
    let mut body = CodeBuilder::new();
    body.load_this().return_object();

    let bytes = ClassBuilder::new("mocha/generated/Receiver")
        .method(
            MethodSpec::public_instance(
                "self",
                MethodSig::new([], Type::object("mocha/generated/Receiver")),
            )
            .code(body),
        )
        .build()
        .expect("receiver should resolve");

    let class = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("class should parse");
    assert_eq!(
        code_attributes(&class, 0).2,
        &[Instruction::Aload_0, Instruction::Areturn]
    );
}

#[test]
fn structured_if_else_joins_values() {
    let mut body = CodeBuilder::new();
    body.load_arg(0)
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

    let bytes = ClassBuilder::new("mocha/generated/Choice")
        .method(
            MethodSpec::public_static("pick", MethodSig::new([Type::Int], Type::Int)).code(body),
        )
        .build()
        .expect("structured control flow should build");

    let class = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("class should parse");
    let code = code_attributes(&class, 0).2;
    assert!(
        code.iter()
            .any(|instruction| matches!(instruction, Instruction::Ifeq(_)))
    );
    assert!(
        code.iter()
            .any(|instruction| matches!(instruction, Instruction::Goto(_)))
    );
    assert!(class.methods[0].attributes.iter().any(|attribute| {
        matches!(
            attribute,
            Attribute::Code { attributes, .. }
                if attributes
                    .iter()
                    .any(|inner| matches!(inner, Attribute::StackMapTable { .. }))
        )
    }));
}

#[test]
fn structured_if_else_with_returning_branches_skips_the_join_jump() {
    let mut body = CodeBuilder::new();
    body.load_arg(0).if_else(
        BranchOp::Eq,
        |code| {
            code.int(7).return_int();
        },
        |code| {
            code.int(9).return_int();
        },
    );

    let bytes = ClassBuilder::new("mocha/generated/Returns")
        .method(
            MethodSpec::public_static("pick", MethodSig::new([Type::Int], Type::Int)).code(body),
        )
        .build()
        .expect("returning branches should build");

    let class = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("class should parse");
    assert!(
        !code_attributes(&class, 0)
            .2
            .iter()
            .any(|instruction| matches!(instruction, Instruction::Goto(_)))
    );
}

#[test]
fn while_loop_emits_a_back_edge() {
    let mut body = CodeBuilder::new();
    body.int(0);
    body.while_loop(
        |code| {
            code.load_arg(0);
        },
        BranchOp::Eq,
        |code| {
            code.int(1).iadd();
        },
    );
    body.return_int();

    let bytes = ClassBuilder::new("mocha/generated/Loop")
        .method(
            MethodSpec::public_static("count", MethodSig::new([Type::Int], Type::Int)).code(body),
        )
        .build()
        .expect("loop should build");

    let class = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("class should parse");
    let code = code_attributes(&class, 0).2;
    assert!(code.iter().any(|instruction| matches!(
        instruction,
        Instruction::Goto(offset) if *offset < 0
    )));
}

#[test]
fn numeric_helpers_emit_instructions() {
    let mut body = CodeBuilder::new();
    body.int(1).int(2).iadd().return_int();

    let bytes = ClassBuilder::new("mocha/generated/Numeric")
        .method(MethodSpec::public_static("sum", MethodSig::new([], Type::Int)).code(body))
        .build()
        .expect("numeric helpers should build");

    let class = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("class should parse");
    assert_eq!(
        code_attributes(&class, 0).2,
        &[
            Instruction::Iconst_1,
            Instruction::Iconst_2,
            Instruction::Iadd,
            Instruction::Ireturn,
        ]
    );
}

#[test]
fn patch_builder_emits_native_metadata() {
    let bridge = ClassBuilder::new("mocha/generated/NativeBridge")
        .method(MethodSpec::public_static_native(
            "hello",
            MethodSig::new([], Type::object("java/lang/String")),
        ))
        .method(MethodSpec::public_static_native(
            "add",
            MethodSig::new([Type::Int, Type::Int], Type::Int),
        ));

    let directory = tempfile::tempdir().expect("temp directory should be created");
    PatchBuilder::new("native-bridge")
        .provision("java/lang/Object", bridge)
        .write(directory.path())
        .expect("patch should be written");

    let spec: serde_json::Value = serde_json::from_slice(
        &std::fs::read(directory.path().join("provision.json"))
            .expect("provision spec should exist"),
    )
    .expect("provision spec should be JSON");
    let natives = spec["classes"][0]["natives"]
        .as_array()
        .expect("natives should be an array");
    assert_eq!(natives.len(), 2);
    assert_eq!(natives[0]["name"], "hello");
    assert_eq!(natives[0]["descriptor"], "()Ljava/lang/String;");
    assert_eq!(natives[1]["name"], "add");
    assert_eq!(natives[1]["descriptor"], "(II)I");

    let bytes = std::fs::read(
        directory
            .path()
            .join("classes/mocha/generated/NativeBridge.chocolate"),
    )
    .expect("generated class should exist");
    let class = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("class should parse");
    assert!(
        class
            .methods
            .iter()
            .all(|method| method.access_flags.contains(MethodAccessFlags::NATIVE))
    );
}

#[test]
fn patch_builder_emits_additional_stages() {
    let bridge = ClassBuilder::new("mocha/generated/StagedBridge").method(
        MethodSpec::public_static(
            "hello",
            MethodSig::new([], Type::object("java/lang/String")),
        )
        .code({
            let mut code = CodeBuilder::new();
            code.string("hello").return_object();
            code
        }),
    );

    let directory = tempfile::tempdir().expect("temp directory should be created");
    PatchBuilder::new("staged-patch")
        .provision_bootstrap(bridge)
        .stage(
            PatchStage::new("template", "template")
                .order(100)
                .entry("template.json")
                .target("mocha/template/Host")
                .options(serde_json::json!({"message": "hello"})),
        )
        .write(directory.path())
        .expect("patch should be written");

    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(directory.path().join("mocha.json")).expect("manifest should exist"),
    )
    .expect("manifest should be JSON");
    let stages = manifest["stages"]
        .as_array()
        .expect("stages should be an array");
    assert_eq!(stages.len(), 2);
    assert_eq!(stages[0]["engine"], "provision");
    assert_eq!(stages[1]["id"], "template");
    assert_eq!(stages[1]["engine"], "template");
    assert_eq!(stages[1]["order"], 100);
    assert_eq!(stages[1]["entry"], "template.json");
    assert_eq!(stages[1]["targets"][0], "mocha/template/Host");
    assert_eq!(stages[1]["options"]["message"], "hello");
}
