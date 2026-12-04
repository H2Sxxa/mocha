use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeSpec {
    pub transforms: Vec<NativeTransform>,
}

impl NativeSpec {
    pub fn parse(bytes: &[u8], label: &str) -> Result<Self, String> {
        let spec: Self = serde_json::from_slice(bytes)
            .map_err(|error| format!("failed to parse `{label}`: {error}"))?;
        if spec.transforms.is_empty() {
            return Err(format!("`{label}` does not contain any transforms"));
        }
        Ok(spec)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeTransform {
    pub class: String,
    pub method: String,
    #[serde(default)]
    pub descriptor: String,
    #[serde(default = "default_insert_point")]
    pub at: InsertPoint,
    #[serde(default)]
    pub ordinal: Option<usize>,
    #[serde(default)]
    pub slice: Option<[usize; 2]>,
    #[serde(default)]
    pub replace: bool,
    #[serde(default)]
    pub instructions: Vec<NativeInstruction>,
}

fn default_insert_point() -> InsertPoint {
    InsertPoint::Simple(SimpleInsertPoint::Head)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum InsertPoint {
    Simple(SimpleInsertPoint),
    Invoke(InvokeInsertPoint),
    Index(IndexInsertPoint),
}

impl Default for InsertPoint {
    fn default() -> Self {
        default_insert_point()
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SimpleInsertPoint {
    Head,
    Return,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InvokeInsertPoint {
    pub invoke: InvokeTarget,
    #[serde(default)]
    pub after: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexInsertPoint {
    pub index: usize,
    #[serde(default)]
    pub after: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InvokeTarget {
    #[serde(default)]
    pub owner: String,
    pub name: String,
    #[serde(default)]
    pub descriptor: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case", deny_unknown_fields)]
pub enum NativeInstruction {
    Label {
        name: String,
    },
    Branch {
        kind: NativeBranchOp,
        target: String,
    },
    LdcString {
        value: String,
    },
    LdcInt {
        value: i32,
    },
    LdcLong {
        value: i64,
    },
    LdcFloat {
        value: f32,
    },
    LdcDouble {
        value: f64,
    },
    LoadArgs,
    LoadArg {
        index: usize,
    },
    LoadReceiver,
    LoadLocal {
        kind: NativeLocalKind,
        slot: u16,
    },
    StoreLocal {
        kind: NativeLocalKind,
        slot: u16,
    },
    InvokeStatic {
        owner: String,
        name: String,
        descriptor: String,
    },
    InvokeVirtual {
        owner: String,
        name: String,
        descriptor: String,
    },
    InvokeInterface {
        owner: String,
        name: String,
        descriptor: String,
    },
    InvokeSpecial {
        owner: String,
        name: String,
        descriptor: String,
    },
    GetStatic {
        owner: String,
        name: String,
        descriptor: String,
    },
    GetField {
        owner: String,
        name: String,
        descriptor: String,
    },
    PutStatic {
        owner: String,
        name: String,
        descriptor: String,
    },
    PutField {
        owner: String,
        name: String,
        descriptor: String,
    },
    New {
        class: String,
    },
    NewArray {
        class: String,
    },
    CheckCast {
        class: String,
    },
    InstanceOf {
        class: String,
    },
    Raw {
        name: String,
    },
    InvokeDynamic {
        name: String,
        descriptor: String,
        bootstrap: NativeBootstrap,
    },
    Lambda {
        interface: String,
        method: String,
        sam: String,
        #[serde(default)]
        instantiated: Option<String>,
        #[serde(default)]
        captured: Vec<String>,
        #[serde(default)]
        implementation: Option<NativeMethodHandle>,
        #[serde(default)]
        body: Option<Vec<NativeInstruction>>,
    },
    Return,
    ReturnInt,
    ReturnLong,
    ReturnFloat,
    ReturnDouble,
    ReturnObject,
    Pop,
    Dup,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NativeLocalKind {
    Int,
    Long,
    Float,
    Double,
    Reference,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NativeBranchOp {
    Eq,
    Ne,
    Lt,
    Ge,
    Gt,
    Le,
    IcmpEq,
    IcmpNe,
    IcmpLt,
    IcmpGe,
    IcmpGt,
    IcmpLe,
    AcmpEq,
    AcmpNe,
    Null,
    NonNull,
    Goto,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeBootstrap {
    pub handle: NativeMethodHandle,
    #[serde(default)]
    pub arguments: Vec<NativeBootstrapArgument>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeMethodHandle {
    pub kind: NativeMethodHandleKind,
    pub owner: String,
    pub name: String,
    pub descriptor: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NativeMethodHandleKind {
    GetField,
    GetStatic,
    PutField,
    PutStatic,
    InvokeVirtual,
    InvokeStatic,
    InvokeSpecial,
    NewInvokeSpecial,
    InvokeInterface,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum NativeBootstrapArgument {
    String { value: String },
    Int { value: i32 },
    Long { value: i64 },
    Float { value: f32 },
    Double { value: f64 },
    Class { value: String },
    MethodType { value: String },
    MethodHandle { value: NativeMethodHandle },
}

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
                    op: (*kind).into(),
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
                    kind: (*kind).into(),
                    slot: *slot,
                });
            }
            NativeInstruction::StoreLocal { kind, slot } => {
                output.push(mocha_bytecode::Insn::Store {
                    kind: (*kind).into(),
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
                    bootstrap: bootstrap.into(),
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
            mocha_bytecode::BootstrapArgument::MethodHandle(implementation.into()),
            mocha_bytecode::BootstrapArgument::MethodType(instantiated.to_string()),
        ],
    }
}

impl From<NativeLocalKind> for mocha_bytecode::LocalKind {
    fn from(kind: NativeLocalKind) -> Self {
        match kind {
            NativeLocalKind::Int => Self::Int,
            NativeLocalKind::Long => Self::Long,
            NativeLocalKind::Float => Self::Float,
            NativeLocalKind::Double => Self::Double,
            NativeLocalKind::Reference => Self::Reference,
        }
    }
}

impl From<NativeBranchOp> for mocha_bytecode::BranchOp {
    fn from(op: NativeBranchOp) -> Self {
        match op {
            NativeBranchOp::Eq => Self::Eq,
            NativeBranchOp::Ne => Self::Ne,
            NativeBranchOp::Lt => Self::Lt,
            NativeBranchOp::Ge => Self::Ge,
            NativeBranchOp::Gt => Self::Gt,
            NativeBranchOp::Le => Self::Le,
            NativeBranchOp::IcmpEq => Self::ICmpEq,
            NativeBranchOp::IcmpNe => Self::ICmpNe,
            NativeBranchOp::IcmpLt => Self::ICmpLt,
            NativeBranchOp::IcmpGe => Self::ICmpGe,
            NativeBranchOp::IcmpGt => Self::ICmpGt,
            NativeBranchOp::IcmpLe => Self::ICmpLe,
            NativeBranchOp::AcmpEq => Self::ACmpEq,
            NativeBranchOp::AcmpNe => Self::ACmpNe,
            NativeBranchOp::Null => Self::Null,
            NativeBranchOp::NonNull => Self::NonNull,
            NativeBranchOp::Goto => Self::Goto,
        }
    }
}

impl From<NativeMethodHandleKind> for mocha_bytecode::MethodHandleKind {
    fn from(kind: NativeMethodHandleKind) -> Self {
        match kind {
            NativeMethodHandleKind::GetField => Self::GetField,
            NativeMethodHandleKind::GetStatic => Self::GetStatic,
            NativeMethodHandleKind::PutField => Self::PutField,
            NativeMethodHandleKind::PutStatic => Self::PutStatic,
            NativeMethodHandleKind::InvokeVirtual => Self::InvokeVirtual,
            NativeMethodHandleKind::InvokeStatic => Self::InvokeStatic,
            NativeMethodHandleKind::InvokeSpecial => Self::InvokeSpecial,
            NativeMethodHandleKind::NewInvokeSpecial => Self::NewInvokeSpecial,
            NativeMethodHandleKind::InvokeInterface => Self::InvokeInterface,
        }
    }
}

impl From<&NativeMethodHandle> for mocha_bytecode::MethodHandleSpec {
    fn from(handle: &NativeMethodHandle) -> Self {
        Self {
            kind: handle.kind.into(),
            owner: handle.owner.clone(),
            name: handle.name.clone(),
            descriptor: handle.descriptor.clone(),
        }
    }
}

impl From<&NativeBootstrapArgument> for mocha_bytecode::BootstrapArgument {
    fn from(argument: &NativeBootstrapArgument) -> Self {
        match argument {
            NativeBootstrapArgument::String { value } => Self::String(value.clone()),
            NativeBootstrapArgument::Int { value } => Self::Int(*value),
            NativeBootstrapArgument::Long { value } => Self::Long(*value),
            NativeBootstrapArgument::Float { value } => Self::Float(*value),
            NativeBootstrapArgument::Double { value } => Self::Double(*value),
            NativeBootstrapArgument::Class { value } => Self::Class(value.clone()),
            NativeBootstrapArgument::MethodType { value } => Self::MethodType(value.clone()),
            NativeBootstrapArgument::MethodHandle { value } => Self::MethodHandle(value.into()),
        }
    }
}

impl From<&NativeBootstrap> for mocha_bytecode::BootstrapSpec {
    fn from(bootstrap: &NativeBootstrap) -> Self {
        Self {
            handle: (&bootstrap.handle).into(),
            arguments: bootstrap
                .arguments
                .iter()
                .map(mocha_bytecode::BootstrapArgument::from)
                .collect(),
        }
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
