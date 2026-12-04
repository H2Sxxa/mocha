use std::sync::{Arc, RwLock};

use mocha_bytecode::{
    Attribute, BranchOp, ClassBuilder, ClassHierarchy, ClassPatcher, CodeBuilder, Insn,
    Instruction, InvokeOp, MethodSig, MethodSpec, SiteSelection, Type,
};

fn code<'a>(class: &'a ristretto_classfile::ClassFile<'_>) -> &'a [Instruction] {
    match &class.methods[0].attributes[0] {
        Attribute::Code { code, .. } => code,
        other => panic!("expected Code attribute, found {other:?}"),
    }
}

#[test]
fn inserts_at_head_and_refreshes_max_stack() {
    let mut body = CodeBuilder::new();
    body.int(42).return_int();
    let bytes = ClassBuilder::new("mocha/generated/Edited")
        .method(MethodSpec::public_static("answer", MethodSig::new([], Type::Int)).code(body))
        .build()
        .expect("class should build");

    let mut patcher = ClassPatcher::parse(&bytes).expect("class should parse");
    let inserted = patcher
        .insert_head(
            "answer",
            "()I",
            &[Insn::Int(1), Insn::Raw(Instruction::Pop)],
        )
        .expect("insertion should succeed");
    assert_eq!(inserted, 1);
    let output = patcher.finish().expect("edited class should serialize");

    let class = ristretto_classfile::ClassFile::from_bytes(&output).expect("class should parse");
    assert_eq!(
        code(&class),
        &[
            Instruction::Iconst_1,
            Instruction::Pop,
            Instruction::Bipush(42),
            Instruction::Ireturn,
        ]
    );
    match &class.methods[0].attributes[0] {
        Attribute::Code { max_stack, .. } => assert_eq!(*max_stack, 1),
        other => panic!("expected Code attribute, found {other:?}"),
    }
}

#[test]
fn relocates_branches_and_stack_maps_when_inserting_before_returns() {
    let mut body = CodeBuilder::new();
    body.raw(Instruction::Iload_0);
    let target = body.new_label();
    body.branch(BranchOp::Eq, target);
    body.int(7).return_int();
    body.place(target);
    body.int(9).return_int();
    let bytes = ClassBuilder::new("mocha/generated/BranchEdit")
        .method(
            MethodSpec::public_static("pick", MethodSig::new([Type::Int], Type::Int)).code(body),
        )
        .build()
        .expect("class should build");

    let mut patcher = ClassPatcher::parse(&bytes).expect("class should parse");
    patcher
        .insert_before_returns("pick", "(I)I", &[Insn::Int(1), Insn::Raw(Instruction::Pop)])
        .expect("insertion should succeed");
    let output = patcher.finish().expect("edited class should serialize");

    let class = ristretto_classfile::ClassFile::from_bytes(&output).expect("class should parse");
    assert_eq!(code(&class)[0], Instruction::Iload_0);
    assert_eq!(code(&class)[1], Instruction::Ifeq(8));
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
fn inserts_before_a_matching_invocation() {
    let mut body = CodeBuilder::new();
    body.load_arg(0)
        .invoke(InvokeOp::Virtual, "java/lang/String", "length", "()I")
        .return_int();
    let bytes = ClassBuilder::new("mocha/generated/InvokeEdit")
        .method(
            MethodSpec::public_static(
                "size",
                MethodSig::new([Type::object("java/lang/String")], Type::Int),
            )
            .code(body),
        )
        .build()
        .expect("class should build");

    let mut patcher = ClassPatcher::parse(&bytes).expect("class should parse");
    patcher
        .insert_before_invoke(
            "size",
            "(Ljava/lang/String;)I",
            Some("java/lang/String"),
            "length",
            Some("()I"),
            &[Insn::Int(1), Insn::Raw(Instruction::Pop)],
        )
        .expect("insertion should succeed");
    let output = patcher.finish().expect("edited class should serialize");

    let class = ristretto_classfile::ClassFile::from_bytes(&output).expect("class should parse");
    let code = code(&class);
    assert_eq!(code[0], Instruction::Aload_0);
    assert_eq!(code[1], Instruction::Iconst_1);
    assert_eq!(code[2], Instruction::Pop);
    assert!(matches!(code[3], Instruction::Invokevirtual(_)));
}

#[test]
fn inserts_after_a_matching_invocation() {
    let mut body = CodeBuilder::new();
    body.load_arg(0)
        .invoke(InvokeOp::Virtual, "java/lang/String", "length", "()I")
        .return_int();
    let bytes = ClassBuilder::new("mocha/generated/AfterInvokeEdit")
        .method(
            MethodSpec::public_static(
                "size",
                MethodSig::new([Type::object("java/lang/String")], Type::Int),
            )
            .code(body),
        )
        .build()
        .expect("class should build");

    let mut patcher = ClassPatcher::parse(&bytes).expect("class should parse");
    patcher
        .insert_after_invoke(
            "size",
            "(Ljava/lang/String;)I",
            Some("java/lang/String"),
            "length",
            Some("()I"),
            &[Insn::Int(7), Insn::Raw(Instruction::Pop)],
        )
        .expect("insertion should succeed");
    let output = patcher.finish().expect("edited class should serialize");

    let class = ristretto_classfile::ClassFile::from_bytes(&output).expect("class should parse");
    let code = code(&class);
    assert!(matches!(code[1], Instruction::Invokevirtual(_)));
    assert_eq!(code[2], Instruction::Bipush(7));
    assert_eq!(code[3], Instruction::Pop);
    assert_eq!(code[4], Instruction::Ireturn);
}

#[test]
fn inserts_a_branch_and_recomputes_the_stack_map() {
    let mut body = CodeBuilder::new();
    body.load_arg(0).return_int();
    let bytes = ClassBuilder::new("mocha/generated/BranchInsert")
        .method(
            MethodSpec::public_static("pick", MethodSig::new([Type::Int], Type::Int)).code(body),
        )
        .build()
        .expect("class should build");

    let mut insertion = CodeBuilder::new();
    let skip = insertion.new_label();
    insertion.load_arg(0).branch(BranchOp::Eq, skip);
    insertion.int(1).return_int();
    insertion.place(skip);

    let mut patcher = ClassPatcher::parse(&bytes).expect("class should parse");
    patcher
        .insert_head("pick", "(I)I", &insertion.to_insns())
        .expect("branched insertion should succeed");
    let output = patcher.finish().expect("edited class should serialize");

    let class = ristretto_classfile::ClassFile::from_bytes(&output).expect("class should parse");
    assert_eq!(
        code(&class),
        &[
            Instruction::Iload_0,
            Instruction::Ifeq(5),
            Instruction::Iconst_1,
            Instruction::Ireturn,
            Instruction::Iload_0,
            Instruction::Ireturn,
        ]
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
fn inserts_only_at_the_selected_return_site() {
    let mut body = CodeBuilder::new();
    body.load_arg(0);
    let otherwise = body.new_label();
    body.branch(BranchOp::Eq, otherwise);
    body.int(1).return_int();
    body.place(otherwise);
    body.int(2).return_int();
    let bytes = ClassBuilder::new("mocha/generated/SelectedReturn")
        .method(
            MethodSpec::public_static("pick", MethodSig::new([Type::Int], Type::Int)).code(body),
        )
        .build()
        .expect("class should build");

    let mut patcher = ClassPatcher::parse(&bytes).expect("class should parse");
    patcher
        .insert_with_selection(
            "pick",
            "(I)I",
            &mocha_bytecode::InsertPoint::Return,
            SiteSelection {
                ordinal: Some(1),
                slice: None,
            },
            &[Insn::Int(7), Insn::Raw(Instruction::Pop)],
        )
        .expect("selected insertion should succeed");
    let output = patcher.finish().expect("edited class should serialize");

    let class = ristretto_classfile::ClassFile::from_bytes(&output).expect("class should parse");
    let code = code(&class);
    let inserted = code
        .iter()
        .position(|instruction| *instruction == Instruction::Bipush(7))
        .expect("selected site should contain the inserted constant");
    assert_eq!(code[inserted + 1], Instruction::Pop);
    assert_eq!(
        code.iter()
            .filter(|instruction| **instruction == Instruction::Bipush(7))
            .count(),
        1
    );
}

#[test]
fn shared_hierarchy_tracks_the_parsed_class() {
    let bytes = ClassBuilder::new("mocha/generated/SharedHierarchy")
        .build()
        .expect("class should build");
    let hierarchy = Arc::new(RwLock::new(ClassHierarchy::new()));

    ClassPatcher::parse_with_shared_hierarchy(&bytes, Arc::clone(&hierarchy))
        .expect("class should parse");
    assert!(
        hierarchy
            .read()
            .expect("hierarchy lock should be readable")
            .contains("mocha/generated/SharedHierarchy")
    );
}

#[test]
fn inserts_at_an_instruction_index() {
    let mut body = CodeBuilder::new();
    body.load_arg(0).return_int();
    let bytes = ClassBuilder::new("mocha/generated/IndexInsert")
        .method(
            MethodSpec::public_static("add_one", MethodSig::new([Type::Int], Type::Int)).code(body),
        )
        .build()
        .expect("class should build");

    let mut patcher = ClassPatcher::parse(&bytes).expect("class should parse");
    patcher
        .insert(
            "add_one",
            "(I)I",
            &mocha_bytecode::InsertPoint::Index {
                index: 1,
                after: false,
            },
            &[Insn::Int(1), Insn::Raw(Instruction::Iadd)],
        )
        .expect("index insertion should succeed");
    let output = patcher.finish().expect("edited class should serialize");

    let class = ristretto_classfile::ClassFile::from_bytes(&output).expect("class should parse");
    assert_eq!(
        code(&class),
        &[
            Instruction::Iload_0,
            Instruction::Iconst_1,
            Instruction::Iadd,
            Instruction::Ireturn,
        ]
    );
}

#[test]
fn replaces_a_matching_invocation() {
    let mut body = CodeBuilder::new();
    body.load_arg(0)
        .invoke(InvokeOp::Virtual, "java/lang/String", "length", "()I")
        .return_int();
    let bytes = ClassBuilder::new("mocha/generated/ReplaceInvoke")
        .method(
            MethodSpec::public_static(
                "size",
                MethodSig::new([Type::object("java/lang/String")], Type::Int),
            )
            .code(body),
        )
        .build()
        .expect("class should build");

    let mut patcher = ClassPatcher::parse(&bytes).expect("class should parse");
    patcher
        .replace(
            "size",
            "(Ljava/lang/String;)I",
            &mocha_bytecode::InsertPoint::Invoke {
                owner: Some("java/lang/String".to_string()),
                name: "length".to_string(),
                descriptor: Some("()I".to_string()),
            },
            &[Insn::Raw(Instruction::Pop), Insn::Int(7)],
        )
        .expect("replacement should succeed");
    let output = patcher.finish().expect("edited class should serialize");

    let class = ristretto_classfile::ClassFile::from_bytes(&output).expect("class should parse");
    let code = code(&class);
    assert_eq!(code[0], Instruction::Aload_0);
    assert_eq!(code[1], Instruction::Pop);
    assert_eq!(code[2], Instruction::Bipush(7));
    assert_eq!(code[3], Instruction::Ireturn);
    assert!(
        !code
            .iter()
            .any(|instruction| matches!(instruction, Instruction::Invokevirtual(_)))
    );
}
