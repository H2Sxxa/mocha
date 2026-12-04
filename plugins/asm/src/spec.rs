use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransformSpec {
    pub transforms: Vec<MethodTransform>,
}

impl TransformSpec {
    pub fn parse(bytes: &[u8], label: &str) -> Result<Self, String> {
        let spec: Self = serde_json::from_slice(bytes)
            .map_err(|error| format!("failed to parse `{label}`: {error}"))?;
        if spec.transforms.is_empty() {
            return Err(format!("`{label}` does not contain any transforms"));
        }
        spec.encode_protocol()?;
        Ok(spec)
    }

    pub fn class_names(&self) -> impl Iterator<Item = &str> {
        self.transforms
            .iter()
            .map(|transform| transform.class.as_str())
    }

    pub fn encode_protocol(&self) -> Result<String, String> {
        let mut output = String::new();
        let mut next_bootstrap = 0usize;
        let mut next_synthetic = 0usize;

        for transform in &self.transforms {
            let class = transform.class.replace('.', "/");
            require_field(&class, "class")?;
            require_field(&transform.method, "method")?;
            require_field(&transform.descriptor, "descriptor")?;

            let (point, invoke) = match &transform.at {
                InsertPoint::Simple(SimpleInsertPoint::Head) => ("head", None),
                InsertPoint::Simple(SimpleInsertPoint::Return) => ("return", None),
                InsertPoint::Invoke(target) => (
                    if target.after {
                        "invoke-after"
                    } else {
                        "invoke"
                    },
                    Some(target),
                ),
                InsertPoint::Index(_) => ("index", None),
            };

            let owner = invoke
                .map(|target| target.invoke.owner.as_str())
                .unwrap_or("");
            let name = invoke
                .map(|target| target.invoke.name.as_str())
                .unwrap_or("");
            let descriptor = invoke
                .map(|target| target.invoke.descriptor.as_str())
                .unwrap_or("");
            if invoke.is_some() {
                require_field(name, "invoke name")?;
            }
            let ordinal = transform
                .ordinal
                .map(|ordinal| ordinal.to_string())
                .unwrap_or_default();
            let slice = transform
                .slice
                .map(|[start, end]| format!("{start}:{end}"))
                .unwrap_or_default();
            let (index, index_after) = match &transform.at {
                InsertPoint::Index(target) => (
                    target.index.to_string(),
                    if target.after { "1" } else { "0" }.to_string(),
                ),
                InsertPoint::Simple(_) | InsertPoint::Invoke(_) => (String::new(), String::new()),
            };
            let replace = if transform.replace { "1" } else { "0" };

            output.push_str(&format!(
                "T\t{class}\t{}\t{}\t{point}\t{owner}\t{name}\t{descriptor}\t{ordinal}\t{slice}\t{index}\t{index_after}\t{replace}\n",
                transform.method, transform.descriptor
            ));

            for instruction in &transform.instructions {
                output.push_str(&encode_instruction(
                    instruction,
                    &mut next_bootstrap,
                    &mut next_synthetic,
                    &class,
                )?);
            }
        }

        Ok(output)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MethodTransform {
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
    pub instructions: Vec<TransformInstruction>,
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
pub enum TransformInstruction {
    Label {
        name: String,
    },
    Branch {
        kind: BranchOp,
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
        kind: LocalKind,
        slot: u16,
    },
    StoreLocal {
        kind: LocalKind,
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
        bootstrap: Bootstrap,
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
        implementation: Option<MethodHandle>,
        #[serde(default)]
        body: Option<Vec<TransformInstruction>>,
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
pub enum LocalKind {
    Int,
    Long,
    Float,
    Double,
    Reference,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BranchOp {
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
pub struct Bootstrap {
    pub handle: MethodHandle,
    #[serde(default)]
    pub arguments: Vec<BootstrapArgument>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MethodHandle {
    pub kind: MethodHandleKind,
    pub owner: String,
    pub name: String,
    pub descriptor: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MethodHandleKind {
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
pub enum BootstrapArgument {
    String { value: String },
    Int { value: i32 },
    Long { value: i64 },
    Float { value: f32 },
    Double { value: f64 },
    Class { value: String },
    MethodType { value: String },
    MethodHandle { value: MethodHandle },
}

impl LocalKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Int => "int",
            Self::Long => "long",
            Self::Float => "float",
            Self::Double => "double",
            Self::Reference => "reference",
        }
    }
}

impl BranchOp {
    fn as_str(self) -> &'static str {
        match self {
            Self::Eq => "eq",
            Self::Ne => "ne",
            Self::Lt => "lt",
            Self::Ge => "ge",
            Self::Gt => "gt",
            Self::Le => "le",
            Self::IcmpEq => "icmp-eq",
            Self::IcmpNe => "icmp-ne",
            Self::IcmpLt => "icmp-lt",
            Self::IcmpGe => "icmp-ge",
            Self::IcmpGt => "icmp-gt",
            Self::IcmpLe => "icmp-le",
            Self::AcmpEq => "acmp-eq",
            Self::AcmpNe => "acmp-ne",
            Self::Null => "null",
            Self::NonNull => "non-null",
            Self::Goto => "goto",
        }
    }
}

impl MethodHandleKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::GetField => "get-field",
            Self::GetStatic => "get-static",
            Self::PutField => "put-field",
            Self::PutStatic => "put-static",
            Self::InvokeVirtual => "invoke-virtual",
            Self::InvokeStatic => "invoke-static",
            Self::InvokeSpecial => "invoke-special",
            Self::NewInvokeSpecial => "new-invoke-special",
            Self::InvokeInterface => "invoke-interface",
        }
    }
}

fn require_field(value: &str, label: &str) -> Result<(), String> {
    if value.is_empty() {
        return Err(format!("transform {label} must not be empty"));
    }
    if value.contains(|character| matches!(character, '\t' | '\r' | '\n')) {
        return Err(format!("transform {label} contains a control character"));
    }
    Ok(())
}

fn encode_instruction(
    instruction: &TransformInstruction,
    next_bootstrap: &mut usize,
    next_synthetic: &mut usize,
    class_name: &str,
) -> Result<String, String> {
    let line = match instruction {
        TransformInstruction::Label { name } => {
            require_field(name, "label name")?;
            format!("I\tlabel\t{name}\n")
        }
        TransformInstruction::Branch { kind, target } => {
            require_field(target, "branch target")?;
            format!("I\tbranch\t{}\t{target}\n", kind.as_str())
        }
        TransformInstruction::LdcString { value } => {
            format!("I\tldc-string\t{}\n", hex_encode(value.as_bytes()))
        }
        TransformInstruction::LdcInt { value } => format!("I\tldc-int\t{value}\n"),
        TransformInstruction::LdcLong { value } => format!("I\tldc-long\t{value}\n"),
        TransformInstruction::LdcFloat { value } => format!("I\tldc-float\t{value}\n"),
        TransformInstruction::LdcDouble { value } => format!("I\tldc-double\t{value}\n"),
        TransformInstruction::LoadArgs => "I\tload-args\n".to_string(),
        TransformInstruction::LoadArg { index } => format!("I\tload-arg\t{index}\n"),
        TransformInstruction::LoadReceiver => "I\tload-receiver\n".to_string(),
        TransformInstruction::LoadLocal { kind, slot } => {
            format!("I\tload-local\t{}\t{slot}\n", kind.as_str())
        }
        TransformInstruction::StoreLocal { kind, slot } => {
            format!("I\tstore-local\t{}\t{slot}\n", kind.as_str())
        }
        TransformInstruction::InvokeStatic {
            owner,
            name,
            descriptor,
        } => encode_member("invoke-static", owner, name, descriptor)?,
        TransformInstruction::InvokeVirtual {
            owner,
            name,
            descriptor,
        } => encode_member("invoke-virtual", owner, name, descriptor)?,
        TransformInstruction::InvokeInterface {
            owner,
            name,
            descriptor,
        } => encode_member("invoke-interface", owner, name, descriptor)?,
        TransformInstruction::InvokeSpecial {
            owner,
            name,
            descriptor,
        } => encode_member("invoke-special", owner, name, descriptor)?,
        TransformInstruction::GetStatic {
            owner,
            name,
            descriptor,
        } => encode_member("get-static", owner, name, descriptor)?,
        TransformInstruction::GetField {
            owner,
            name,
            descriptor,
        } => encode_member("get-field", owner, name, descriptor)?,
        TransformInstruction::PutStatic {
            owner,
            name,
            descriptor,
        } => encode_member("put-static", owner, name, descriptor)?,
        TransformInstruction::PutField {
            owner,
            name,
            descriptor,
        } => encode_member("put-field", owner, name, descriptor)?,
        TransformInstruction::New { class } => encode_class("new", class)?,
        TransformInstruction::NewArray { class } => encode_class("new-array", class)?,
        TransformInstruction::CheckCast { class } => encode_class("check-cast", class)?,
        TransformInstruction::InstanceOf { class } => encode_class("instance-of", class)?,
        TransformInstruction::Raw { name } => {
            require_field(name, "raw instruction name")?;
            format!("I\traw\t{name}\n")
        }
        TransformInstruction::InvokeDynamic {
            name,
            descriptor,
            bootstrap,
        } => encode_invoke_dynamic(name, descriptor, bootstrap, next_bootstrap)?,
        TransformInstruction::Lambda {
            interface,
            method,
            sam,
            instantiated,
            captured,
            implementation,
            body,
        } => {
            if let Some(body) = body {
                let name = format!("mocha$lambda${}", *next_synthetic);
                *next_synthetic += 1;
                let body_descriptor = lambda_body_descriptor(captured, sam)?;
                let mut output = format!("M\t{name}\t{body_descriptor}\n");
                for instruction in body {
                    output.push_str(&encode_instruction(
                        instruction,
                        next_bootstrap,
                        next_synthetic,
                        class_name,
                    )?);
                }
                output.push_str("ME\n");
                let bootstrap = lambda_bootstrap(
                    sam,
                    instantiated.as_deref().unwrap_or(sam),
                    MethodHandle {
                        kind: MethodHandleKind::InvokeStatic,
                        owner: class_name.to_string(),
                        name,
                        descriptor: body_descriptor,
                    },
                );
                let mut factory_descriptor = String::from("(");
                for descriptor in captured {
                    factory_descriptor.push_str(descriptor);
                }
                factory_descriptor.push(')');
                factory_descriptor.push('L');
                factory_descriptor.push_str(interface);
                factory_descriptor.push(';');
                output.push_str(&encode_invoke_dynamic(
                    method,
                    &factory_descriptor,
                    &bootstrap,
                    next_bootstrap,
                )?);
                return Ok(output);
            }
            let implementation = implementation
                .clone()
                .ok_or_else(|| "lambda requires `implementation` or `body`".to_string())?;
            let bootstrap =
                lambda_bootstrap(sam, instantiated.as_deref().unwrap_or(sam), implementation);
            let mut factory_descriptor = String::from("(");
            for descriptor in captured {
                factory_descriptor.push_str(descriptor);
            }
            factory_descriptor.push(')');
            factory_descriptor.push('L');
            factory_descriptor.push_str(interface);
            factory_descriptor.push(';');
            encode_invoke_dynamic(method, &factory_descriptor, &bootstrap, next_bootstrap)?
        }
        TransformInstruction::Return => "I\treturn\n".to_string(),
        TransformInstruction::ReturnInt => "I\treturn-int\n".to_string(),
        TransformInstruction::ReturnLong => "I\treturn-long\n".to_string(),
        TransformInstruction::ReturnFloat => "I\treturn-float\n".to_string(),
        TransformInstruction::ReturnDouble => "I\treturn-double\n".to_string(),
        TransformInstruction::ReturnObject => "I\treturn-object\n".to_string(),
        TransformInstruction::Pop => "I\tpop\n".to_string(),
        TransformInstruction::Dup => "I\tdup\n".to_string(),
    };

    Ok(line)
}

fn lambda_body_descriptor(captured: &[String], sam: &str) -> Result<String, String> {
    let parameters = sam
        .strip_prefix('(')
        .ok_or_else(|| format!("invalid lambda SAM descriptor `{sam}`"))?;
    Ok(format!("({}{parameters}", captured.concat()))
}

fn lambda_bootstrap(sam: &str, instantiated: &str, implementation: MethodHandle) -> Bootstrap {
    Bootstrap {
        handle: MethodHandle {
            kind: MethodHandleKind::InvokeStatic,
            owner: "java/lang/invoke/LambdaMetafactory".to_string(),
            name: "metafactory".to_string(),
            descriptor: "(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;Ljava/lang/invoke/MethodType;Ljava/lang/invoke/MethodHandle;Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/CallSite;".to_string(),
        },
        arguments: vec![
            BootstrapArgument::MethodType {
                value: sam.to_string(),
            },
            BootstrapArgument::MethodHandle {
                value: implementation,
            },
            BootstrapArgument::MethodType {
                value: instantiated.to_string(),
            },
        ],
    }
}

fn encode_invoke_dynamic(
    name: &str,
    descriptor: &str,
    bootstrap: &Bootstrap,
    next_bootstrap: &mut usize,
) -> Result<String, String> {
    require_field(name, "invoke-dynamic name")?;
    require_field(descriptor, "invoke-dynamic descriptor")?;
    require_field(&bootstrap.handle.owner, "bootstrap handle owner")?;
    require_field(&bootstrap.handle.name, "bootstrap handle name")?;
    require_field(&bootstrap.handle.descriptor, "bootstrap handle descriptor")?;
    let id = *next_bootstrap;
    *next_bootstrap += 1;
    let mut output = String::new();
    output.push_str(&format!(
        "B\t{id}\t{}\t{}\t{}\t{}\n",
        bootstrap.handle.kind.as_str(),
        bootstrap.handle.owner,
        bootstrap.handle.name,
        bootstrap.handle.descriptor
    ));
    for argument in &bootstrap.arguments {
        output.push_str(&encode_bootstrap_argument(id, argument)?);
    }
    output.push_str(&format!("I\tinvoke-dynamic\t{id}\t{name}\t{descriptor}\n"));
    Ok(output)
}

fn encode_bootstrap_argument(id: usize, argument: &BootstrapArgument) -> Result<String, String> {
    let line = match argument {
        BootstrapArgument::String { value } => {
            format!("BA\t{id}\tstring\t{}\n", hex_encode(value.as_bytes()))
        }
        BootstrapArgument::Int { value } => format!("BA\t{id}\tint\t{value}\n"),
        BootstrapArgument::Long { value } => format!("BA\t{id}\tlong\t{value}\n"),
        BootstrapArgument::Float { value } => format!("BA\t{id}\tfloat\t{value}\n"),
        BootstrapArgument::Double { value } => format!("BA\t{id}\tdouble\t{value}\n"),
        BootstrapArgument::Class { value } => format!("BA\t{id}\tclass\t{value}\n"),
        BootstrapArgument::MethodType { value } => {
            format!("BA\t{id}\tmethod-type\t{value}\n")
        }
        BootstrapArgument::MethodHandle { value } => {
            require_field(&value.owner, "bootstrap handle owner")?;
            require_field(&value.name, "bootstrap handle name")?;
            require_field(&value.descriptor, "bootstrap handle descriptor")?;
            format!(
                "BA\t{id}\tmethod-handle\t{}\t{}\t{}\t{}\n",
                value.kind.as_str(),
                value.owner,
                value.name,
                value.descriptor
            )
        }
    };
    Ok(line)
}

fn encode_class(opcode: &str, class: &str) -> Result<String, String> {
    require_field(class, "instruction class")?;
    Ok(format!("I\t{opcode}\t{class}\n"))
}

fn encode_member(
    opcode: &str,
    owner: &str,
    name: &str,
    descriptor: &str,
) -> Result<String, String> {
    require_field(owner, "instruction owner")?;
    require_field(name, "instruction name")?;
    require_field(descriptor, "instruction descriptor")?;
    Ok(format!("I\t{opcode}\t{owner}\t{name}\t{descriptor}\n"))
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push_str(&format!("{byte:02x}"));
    }
    output
}

#[cfg(test)]
mod tests {
    use super::TransformSpec;

    #[test]
    fn encodes_site_selection_and_after() {
        let spec = TransformSpec::parse(
            br#"{
                "transforms": [{
                    "class": "com.example.Main",
                    "method": "value",
                    "descriptor": "()I",
                    "at": {
                        "invoke": {
                            "owner": "com/example/Main",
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
            "asm-after-test",
        )
        .expect("spec should parse");

        assert_eq!(
            spec.encode_protocol().expect("spec should encode"),
            "T\tcom/example/Main\tvalue\t()I\tinvoke-after\tcom/example/Main\tload\t()I\t2\t1:4\t\t\t0\nI\tpop\n"
        );
    }

    #[test]
    fn encodes_index_replacement() {
        let spec = TransformSpec::parse(
            br#"{
                "transforms": [{
                    "class": "com.example.Main",
                    "method": "value",
                    "descriptor": "()I",
                    "at": {"index": 3, "after": true},
                    "replace": true,
                    "instructions": [{"op": "pop"}]
                }]
            }"#,
            "asm-index-test",
        )
        .expect("spec should parse");

        assert_eq!(
            spec.encode_protocol().expect("spec should encode"),
            "T\tcom/example/Main\tvalue\t()I\tindex\t\t\t\t\t\t3\t1\t1\nI\tpop\n"
        );
    }

    #[test]
    fn encodes_invoke_dynamic_bootstrap() {
        let spec = TransformSpec::parse(
            br#"
            {
                "transforms": [{
                    "class": "com.example.Main",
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
                                        "owner": "com/example/Main",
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
            "asm-invoke-dynamic-test",
        )
        .expect("spec should parse");

        let protocol = spec.encode_protocol().expect("spec should encode");
        assert!(
            protocol
                .contains("B\t0\tinvoke-static\tjava/lang/invoke/LambdaMetafactory\tmetafactory\t")
        );
        assert!(protocol.contains("BA\t0\tmethod-type\t()V\n"));
        assert!(
            protocol.contains("BA\t0\tmethod-handle\tinvoke-static\tcom/example/Main\trun\t()V\n")
        );
        assert!(protocol.ends_with("I\tinvoke-dynamic\t0\trun\t()Ljava/lang/Runnable;\n"));
    }

    #[test]
    fn encodes_inline_lambda_body() {
        let spec = TransformSpec::parse(
            br#"
            {
                "transforms": [{
                    "class": "com.example.Main",
                    "method": "value",
                    "descriptor": "()I",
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
            "asm-inline-lambda-test",
        )
        .expect("spec should parse");

        let protocol = spec.encode_protocol().expect("spec should encode");
        assert!(protocol.contains("M\tmocha$lambda$0\t()I\n"));
        assert!(protocol.contains("I\tldc-int\t7\nI\treturn-int\nME\n"));
        assert!(protocol.contains(
            "BA\t0\tmethod-handle\tinvoke-static\tcom/example/Main\tmocha$lambda$0\t()I\n"
        ));
    }

    #[test]
    fn encodes_raw_instruction() {
        let spec = TransformSpec::parse(
            br#"
            {
                "transforms": [{
                    "class": "com/example/Main",
                    "method": "add",
                    "descriptor": "(II)I",
                    "instructions": [{"op": "raw", "name": "iadd"}]
                }]
            }"#,
            "asm-raw-test",
        )
        .expect("spec should parse");

        assert!(
            spec.encode_protocol()
                .expect("spec should encode")
                .ends_with("I\traw\tiadd\n")
        );
    }
}
