use std::collections::BTreeMap;

pub use mocha_patch_schema::transform::{
    Bootstrap as NativeBootstrap, BootstrapArgument as NativeBootstrapArgument,
    BranchOp as NativeBranchOp, InsertPoint, LocalKind as NativeLocalKind,
    MethodHandle as NativeMethodHandle, MethodHandleKind as NativeMethodHandleKind,
    SimpleInsertPoint, TransformInstruction as NativeInstruction, TransformSpec as NativeSpec,
};

pub fn to_insns(
    instructions: &[NativeInstruction],
    descriptor: &str,
) -> Result<Vec<mocha_bytecode::Insn>, String> {
    let mut labels = BTreeMap::<String, mocha_bytecode::Label>::new();
    let mut next_label = 0u32;
    let argument_count = mocha_bytecode::MethodSig::parse(descriptor)
        .map_err(|error| error.to_string())?
        .parameters()
        .len();
    let mut output = Vec::new();
    for instruction in instructions {
        match instruction {
            NativeInstruction::Label { name } => {
                let label = *labels.entry(name.clone()).or_insert_with(|| {
                    let label = mocha_bytecode::Label::new(next_label);
                    next_label += 1;
                    label
                });
                output.push(mocha_bytecode::Insn::Label(label));
            }
            NativeInstruction::Branch { kind, target } => {
                let label = *labels.entry(target.clone()).or_insert_with(|| {
                    let label = mocha_bytecode::Label::new(next_label);
                    next_label += 1;
                    label
                });
                output.push(mocha_bytecode::Insn::Branch {
                    op: to_branch_op(*kind),
                    target: label,
                });
            }
            NativeInstruction::LdcString { value } => {
                output.push(mocha_bytecode::Insn::String(value.clone()));
            }
            NativeInstruction::LdcInt { value } => {
                output.push(mocha_bytecode::Insn::Int(*value));
            }
            NativeInstruction::LdcLong { value } => {
                output.push(mocha_bytecode::Insn::Long(*value));
            }
            NativeInstruction::LdcFloat { value } => {
                output.push(mocha_bytecode::Insn::Float(*value));
            }
            NativeInstruction::LdcDouble { value } => {
                output.push(mocha_bytecode::Insn::Double(*value));
            }
            NativeInstruction::LoadArgs => {
                output.extend((0..argument_count).map(mocha_bytecode::Insn::LoadArg));
            }
            NativeInstruction::LoadArg { index } => {
                output.push(mocha_bytecode::Insn::LoadArg(*index));
            }
            NativeInstruction::LoadReceiver => output.push(mocha_bytecode::Insn::LoadThis),
            NativeInstruction::LoadLocal { kind, slot } => {
                output.push(mocha_bytecode::Insn::Load {
                    kind: to_local_kind(*kind),
                    slot: *slot,
                });
            }
            NativeInstruction::StoreLocal { kind, slot } => {
                output.push(mocha_bytecode::Insn::Store {
                    kind: to_local_kind(*kind),
                    slot: *slot,
                });
            }
            NativeInstruction::InvokeStatic {
                owner,
                name,
                descriptor,
            } => output.push(invoke(
                mocha_bytecode::InvokeOp::Static,
                owner,
                name,
                descriptor,
            )),
            NativeInstruction::InvokeVirtual {
                owner,
                name,
                descriptor,
            } => output.push(invoke(
                mocha_bytecode::InvokeOp::Virtual,
                owner,
                name,
                descriptor,
            )),
            NativeInstruction::InvokeInterface {
                owner,
                name,
                descriptor,
            } => output.push(invoke(
                mocha_bytecode::InvokeOp::Interface,
                owner,
                name,
                descriptor,
            )),
            NativeInstruction::InvokeSpecial {
                owner,
                name,
                descriptor,
            } => output.push(invoke(
                mocha_bytecode::InvokeOp::Special,
                owner,
                name,
                descriptor,
            )),
            NativeInstruction::GetStatic {
                owner,
                name,
                descriptor,
            } => output.push(mocha_bytecode::Insn::Field {
                op: mocha_bytecode::FieldOp::GetStatic,
                owner: owner.clone(),
                name: name.clone(),
                descriptor: descriptor.clone(),
            }),
            NativeInstruction::GetField {
                owner,
                name,
                descriptor,
            } => output.push(mocha_bytecode::Insn::Field {
                op: mocha_bytecode::FieldOp::GetField,
                owner: owner.clone(),
                name: name.clone(),
                descriptor: descriptor.clone(),
            }),
            NativeInstruction::PutStatic {
                owner,
                name,
                descriptor,
            } => output.push(mocha_bytecode::Insn::Field {
                op: mocha_bytecode::FieldOp::PutStatic,
                owner: owner.clone(),
                name: name.clone(),
                descriptor: descriptor.clone(),
            }),
            NativeInstruction::PutField {
                owner,
                name,
                descriptor,
            } => output.push(mocha_bytecode::Insn::Field {
                op: mocha_bytecode::FieldOp::PutField,
                owner: owner.clone(),
                name: name.clone(),
                descriptor: descriptor.clone(),
            }),
            NativeInstruction::New { class } => {
                output.push(mocha_bytecode::Insn::New(class.clone()));
            }
            NativeInstruction::NewArray { class } => {
                output.push(mocha_bytecode::Insn::NewArray(class.clone()));
            }
            NativeInstruction::CheckCast { class } => {
                output.push(mocha_bytecode::Insn::CheckCast(class.clone()));
            }
            NativeInstruction::InstanceOf { class } => {
                output.push(mocha_bytecode::Insn::InstanceOf(class.clone()));
            }
            NativeInstruction::Raw { name } => {
                output.push(mocha_bytecode::Insn::Raw(raw_instruction(name)?));
            }
            NativeInstruction::InvokeDynamic {
                name,
                descriptor,
                bootstrap,
            } => {
                output.push(mocha_bytecode::Insn::InvokeDynamic {
                    bootstrap: to_bootstrap_spec(bootstrap),
                    name: name.clone(),
                    descriptor: descriptor.clone(),
                });
            }
            NativeInstruction::Lambda {
                interface,
                method,
                sam,
                instantiated,
                captured,
                implementation,
                body: _,
            } => {
                let implementation = implementation.as_ref().ok_or_else(|| {
                    "lambda without `implementation` must be lowered before assembly".to_string()
                })?;
                let mut factory_descriptor = String::from("(");
                for descriptor in captured {
                    factory_descriptor.push_str(descriptor);
                }
                factory_descriptor.push(')');
                factory_descriptor.push('L');
                factory_descriptor.push_str(interface);
                factory_descriptor.push(';');
                output.push(mocha_bytecode::Insn::InvokeDynamic {
                    bootstrap: lambda_bootstrap(
                        sam,
                        instantiated.as_deref().unwrap_or(sam),
                        implementation,
                    ),
                    name: method.clone(),
                    descriptor: factory_descriptor,
                });
            }
            NativeInstruction::Return => {
                output.push(mocha_bytecode::Insn::Raw(
                    mocha_bytecode::Instruction::Return,
                ));
            }
            NativeInstruction::ReturnInt => {
                output.push(mocha_bytecode::Insn::Raw(
                    mocha_bytecode::Instruction::Ireturn,
                ));
            }
            NativeInstruction::ReturnLong => {
                output.push(mocha_bytecode::Insn::Raw(
                    mocha_bytecode::Instruction::Lreturn,
                ));
            }
            NativeInstruction::ReturnFloat => {
                output.push(mocha_bytecode::Insn::Raw(
                    mocha_bytecode::Instruction::Freturn,
                ));
            }
            NativeInstruction::ReturnDouble => {
                output.push(mocha_bytecode::Insn::Raw(
                    mocha_bytecode::Instruction::Dreturn,
                ));
            }
            NativeInstruction::ReturnObject => {
                output.push(mocha_bytecode::Insn::Raw(
                    mocha_bytecode::Instruction::Areturn,
                ));
            }
            NativeInstruction::Pop => {
                output.push(mocha_bytecode::Insn::Raw(mocha_bytecode::Instruction::Pop));
            }
            NativeInstruction::Dup => {
                output.push(mocha_bytecode::Insn::Raw(mocha_bytecode::Instruction::Dup));
            }
        }
    }
    Ok(output)
}

macro_rules! raw_instructions {
    ($($name:literal => $variant:ident),+ $(,)?) => {
        fn raw_instruction(name: &str) -> Result<mocha_bytecode::Instruction, String> {
            Ok(match name {
                $($name => mocha_bytecode::Instruction::$variant,)+
                other => return Err(format!("unknown raw instruction `{other}`")),
            })
        }
    };
}

raw_instructions! {
    "iadd" => Iadd, "isub" => Isub, "imul" => Imul, "idiv" => Idiv, "irem" => Irem,
    "ineg" => Ineg, "iand" => Iand, "ior" => Ior, "ixor" => Ixor, "ishl" => Ishl,
    "ishr" => Ishr, "iushr" => Iushr,
    "ladd" => Ladd, "lsub" => Lsub, "lmul" => Lmul, "ldiv" => Ldiv, "lrem" => Lrem,
    "lneg" => Lneg, "land" => Land, "lor" => Lor, "lxor" => Lxor, "lshl" => Lshl,
    "lshr" => Lshr, "lushr" => Lushr,
    "fadd" => Fadd, "fsub" => Fsub, "fmul" => Fmul, "fdiv" => Fdiv, "frem" => Frem,
    "fneg" => Fneg,
    "dadd" => Dadd, "dsub" => Dsub, "dmul" => Dmul, "ddiv" => Ddiv, "drem" => Drem,
    "dneg" => Dneg,
    "i2l" => I2l, "i2f" => I2f, "i2d" => I2d, "l2i" => L2i, "l2f" => L2f,
    "l2d" => L2d, "f2i" => F2i, "f2l" => F2l, "f2d" => F2d, "d2i" => D2i,
    "d2l" => D2l, "d2f" => D2f, "i2b" => I2b, "i2c" => I2c, "i2s" => I2s,
    "lcmp" => Lcmp, "fcmpl" => Fcmpl, "fcmpg" => Fcmpg, "dcmpl" => Dcmpl, "dcmpg" => Dcmpg,
}

fn lambda_bootstrap(
    sam: &str,
    instantiated: &str,
    implementation: &NativeMethodHandle,
) -> mocha_bytecode::BootstrapSpec {
    mocha_bytecode::BootstrapSpec {
        handle: mocha_bytecode::MethodHandleSpec {
            kind: mocha_bytecode::MethodHandleKind::InvokeStatic,
            owner: "java/lang/invoke/LambdaMetafactory".to_string(),
            name: "metafactory".to_string(),
            descriptor: "(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;Ljava/lang/invoke/MethodType;Ljava/lang/invoke/MethodHandle;Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/CallSite;".to_string(),
        },
        arguments: vec![
            mocha_bytecode::BootstrapArgument::MethodType(sam.to_string()),
            mocha_bytecode::BootstrapArgument::MethodHandle(to_method_handle_spec(implementation)),
            mocha_bytecode::BootstrapArgument::MethodType(instantiated.to_string()),
        ],
    }
}

fn to_local_kind(kind: NativeLocalKind) -> mocha_bytecode::LocalKind {
    match kind {
        NativeLocalKind::Int => mocha_bytecode::LocalKind::Int,
        NativeLocalKind::Long => mocha_bytecode::LocalKind::Long,
        NativeLocalKind::Float => mocha_bytecode::LocalKind::Float,
        NativeLocalKind::Double => mocha_bytecode::LocalKind::Double,
        NativeLocalKind::Reference => mocha_bytecode::LocalKind::Reference,
    }
}

fn to_branch_op(op: NativeBranchOp) -> mocha_bytecode::BranchOp {
    match op {
        NativeBranchOp::Eq => mocha_bytecode::BranchOp::Eq,
        NativeBranchOp::Ne => mocha_bytecode::BranchOp::Ne,
        NativeBranchOp::Lt => mocha_bytecode::BranchOp::Lt,
        NativeBranchOp::Ge => mocha_bytecode::BranchOp::Ge,
        NativeBranchOp::Gt => mocha_bytecode::BranchOp::Gt,
        NativeBranchOp::Le => mocha_bytecode::BranchOp::Le,
        NativeBranchOp::IcmpEq => mocha_bytecode::BranchOp::ICmpEq,
        NativeBranchOp::IcmpNe => mocha_bytecode::BranchOp::ICmpNe,
        NativeBranchOp::IcmpLt => mocha_bytecode::BranchOp::ICmpLt,
        NativeBranchOp::IcmpGe => mocha_bytecode::BranchOp::ICmpGe,
        NativeBranchOp::IcmpGt => mocha_bytecode::BranchOp::ICmpGt,
        NativeBranchOp::IcmpLe => mocha_bytecode::BranchOp::ICmpLe,
        NativeBranchOp::AcmpEq => mocha_bytecode::BranchOp::ACmpEq,
        NativeBranchOp::AcmpNe => mocha_bytecode::BranchOp::ACmpNe,
        NativeBranchOp::Null => mocha_bytecode::BranchOp::Null,
        NativeBranchOp::NonNull => mocha_bytecode::BranchOp::NonNull,
        NativeBranchOp::Goto => mocha_bytecode::BranchOp::Goto,
    }
}

fn to_method_handle_kind(kind: NativeMethodHandleKind) -> mocha_bytecode::MethodHandleKind {
    match kind {
        NativeMethodHandleKind::GetField => mocha_bytecode::MethodHandleKind::GetField,
        NativeMethodHandleKind::GetStatic => mocha_bytecode::MethodHandleKind::GetStatic,
        NativeMethodHandleKind::PutField => mocha_bytecode::MethodHandleKind::PutField,
        NativeMethodHandleKind::PutStatic => mocha_bytecode::MethodHandleKind::PutStatic,
        NativeMethodHandleKind::InvokeVirtual => mocha_bytecode::MethodHandleKind::InvokeVirtual,
        NativeMethodHandleKind::InvokeStatic => mocha_bytecode::MethodHandleKind::InvokeStatic,
        NativeMethodHandleKind::InvokeSpecial => mocha_bytecode::MethodHandleKind::InvokeSpecial,
        NativeMethodHandleKind::NewInvokeSpecial => {
            mocha_bytecode::MethodHandleKind::NewInvokeSpecial
        }
        NativeMethodHandleKind::InvokeInterface => {
            mocha_bytecode::MethodHandleKind::InvokeInterface
        }
    }
}

fn to_method_handle_spec(handle: &NativeMethodHandle) -> mocha_bytecode::MethodHandleSpec {
    mocha_bytecode::MethodHandleSpec {
        kind: to_method_handle_kind(handle.kind),
        owner: handle.owner.clone(),
        name: handle.name.clone(),
        descriptor: handle.descriptor.clone(),
    }
}

fn to_bootstrap_argument(argument: &NativeBootstrapArgument) -> mocha_bytecode::BootstrapArgument {
    match argument {
        NativeBootstrapArgument::String { value } => {
            mocha_bytecode::BootstrapArgument::String(value.clone())
        }
        NativeBootstrapArgument::Int { value } => mocha_bytecode::BootstrapArgument::Int(*value),
        NativeBootstrapArgument::Long { value } => mocha_bytecode::BootstrapArgument::Long(*value),
        NativeBootstrapArgument::Float { value } => {
            mocha_bytecode::BootstrapArgument::Float(*value)
        }
        NativeBootstrapArgument::Double { value } => {
            mocha_bytecode::BootstrapArgument::Double(*value)
        }
        NativeBootstrapArgument::Class { value } => {
            mocha_bytecode::BootstrapArgument::Class(value.clone())
        }
        NativeBootstrapArgument::MethodType { value } => {
            mocha_bytecode::BootstrapArgument::MethodType(value.clone())
        }
        NativeBootstrapArgument::MethodHandle { value } => {
            mocha_bytecode::BootstrapArgument::MethodHandle(to_method_handle_spec(value))
        }
    }
}

fn to_bootstrap_spec(bootstrap: &NativeBootstrap) -> mocha_bytecode::BootstrapSpec {
    mocha_bytecode::BootstrapSpec {
        handle: to_method_handle_spec(&bootstrap.handle),
        arguments: bootstrap
            .arguments
            .iter()
            .map(to_bootstrap_argument)
            .collect(),
    }
}

fn invoke(
    op: mocha_bytecode::InvokeOp,
    owner: &str,
    name: &str,
    descriptor: &str,
) -> mocha_bytecode::Insn {
    mocha_bytecode::Insn::Invoke {
        op,
        owner: owner.to_string(),
        name: name.to_string(),
        descriptor: descriptor.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{InsertPoint, NativeInstruction, NativeSpec, to_insns};

    #[test]
    fn lowers_named_labels_and_branches() {
        let spec: NativeSpec = serde_json::from_str(
            r#"{
                "transforms": [{
                    "class": "com/example/Service",
                    "method": "value",
                    "instructions": [
                        {"op": "load-receiver"},
                        {"op": "branch", "kind": "non-null", "target": "after"},
                        {"op": "pop"},
                        {"op": "label", "name": "after"}
                    ]
                }]
            }"#,
        )
        .expect("spec should parse");

        let instructions =
            to_insns(&spec.transforms[0].instructions, "()V").expect("instructions should lower");
        assert!(matches!(instructions[0], mocha_bytecode::Insn::LoadThis));
        assert!(matches!(
            instructions[1],
            mocha_bytecode::Insn::Branch {
                op: mocha_bytecode::BranchOp::NonNull,
                ..
            }
        ));
        assert!(matches!(instructions[3], mocha_bytecode::Insn::Label(_)));
    }

    #[test]
    fn parses_site_selection_and_after_invoke() {
        let spec: NativeSpec = serde_json::from_str(
            r#"{
                "transforms": [{
                    "class": "com/example/Service",
                    "method": "value",
                    "descriptor": "()I",
                    "at": {
                        "invoke": {
                            "owner": "com/example/Service",
                            "name": "load",
                            "descriptor": "()I"
                        },
                        "after": true
                    },
                    "slice": [1, 4],
                    "ordinal": 2,
                    "instructions": [{"op": "pop"}]
                }]
            }"#,
        )
        .expect("spec should parse");

        let transform = &spec.transforms[0];
        assert_eq!(transform.slice, Some([1, 4]));
        assert_eq!(transform.ordinal, Some(2));
        match &transform.at {
            InsertPoint::Invoke(point) => {
                assert!(point.after);
                assert_eq!(point.invoke.owner, "com/example/Service");
                assert_eq!(point.invoke.name, "load");
                assert_eq!(point.invoke.descriptor, "()I");
            }
            InsertPoint::Simple(_) | InsertPoint::Index(_) => {
                panic!("expected invoke insertion point")
            }
        }
    }

    #[test]
    fn parses_index_insertion_and_replacement() {
        let spec: NativeSpec = serde_json::from_str(
            r#"{
                "transforms": [{
                    "class": "com/example/Service",
                    "method": "value",
                    "at": {"index": 3, "after": true},
                    "replace": true,
                    "instructions": [{"op": "pop"}]
                }]
            }"#,
        )
        .expect("spec should parse");

        let transform = &spec.transforms[0];
        assert!(transform.replace);
        match &transform.at {
            InsertPoint::Index(point) => {
                assert_eq!(point.index, 3);
                assert!(point.after);
            }
            InsertPoint::Simple(_) | InsertPoint::Invoke(_) => {
                panic!("expected index insertion point")
            }
        }
    }

    #[test]
    fn parses_invoke_dynamic_bootstrap() {
        let spec: NativeSpec = serde_json::from_str(
            r#"
            {
                "transforms": [{
                    "class": "com/example/Service",
                    "method": "make",
                    "descriptor": "()Ljava/lang/Runnable;",
                    "instructions": [{
                        "op": "invoke-dynamic",
                        "name": "run",
                        "descriptor": "()Ljava/lang/Runnable;",
                        "bootstrap": {
                            "handle": {
                                "kind": "invoke-static",
                                "owner": "java/lang/invoke/LambdaMetafactory",
                                "name": "metafactory",
                                "descriptor": "(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;Ljava/lang/invoke/MethodType;Ljava/lang/invoke/MethodHandle;Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/CallSite;"
                            },
                            "arguments": [
                                {"kind": "method-type", "value": "()V"},
                                {
                                    "kind": "method-handle",
                                    "value": {
                                        "kind": "invoke-static",
                                        "owner": "com/example/Service",
                                        "name": "run",
                                        "descriptor": "()V"
                                    }
                                },
                                {"kind": "method-type", "value": "()V"}
                            ]
                        }
                    }]
                }]
            }"#,
        )
        .expect("spec should parse");

        let instructions = to_insns(&spec.transforms[0].instructions, "()Ljava/lang/Runnable;")
            .expect("instructions should lower");
        match &instructions[0] {
            mocha_bytecode::Insn::InvokeDynamic {
                name,
                descriptor,
                bootstrap,
            } => {
                assert_eq!(name, "run");
                assert_eq!(descriptor, "()Ljava/lang/Runnable;");
                assert_eq!(bootstrap.arguments.len(), 3);
            }
            other => panic!("expected invoke-dynamic, found {other:?}"),
        }
    }

    #[test]
    fn parses_inline_lambda_body() {
        let spec: NativeSpec = serde_json::from_str(
            r#"
            {
                "transforms": [{
                    "class": "com/example/Service",
                    "method": "make",
                    "instructions": [{
                        "op": "lambda",
                        "interface": "java/util/function/IntSupplier",
                        "method": "getAsInt",
                        "sam": "()I",
                        "body": [
                            {"op": "ldc-int", "value": 7},
                            {"op": "return-int"}
                        ]
                    }]
                }]
            }"#,
        )
        .expect("spec should parse");

        match &spec.transforms[0].instructions[0] {
            NativeInstruction::Lambda {
                body: Some(body),
                implementation: None,
                ..
            } => assert_eq!(body.len(), 2),
            other => panic!("expected inline lambda, found {other:?}"),
        }
    }

    #[test]
    fn lowers_raw_arithmetic() {
        let spec: NativeSpec = serde_json::from_str(
            r#"
            {
                "transforms": [{
                    "class": "com/example/Service",
                    "method": "add",
                    "descriptor": "(II)I",
                    "instructions": [
                        {"op": "load-arg", "index": 0},
                        {"op": "load-arg", "index": 1},
                        {"op": "raw", "name": "iadd"},
                        {"op": "return-int"}
                    ]
                }]
            }"#,
        )
        .expect("spec should parse");

        let instructions =
            to_insns(&spec.transforms[0].instructions, "(II)I").expect("instructions should lower");
        assert!(matches!(
            instructions[2],
            mocha_bytecode::Insn::Raw(mocha_bytecode::Instruction::Iadd)
        ));
    }
}
