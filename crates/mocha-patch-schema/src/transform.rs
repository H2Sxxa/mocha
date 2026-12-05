//! Shared JSON transform and instruction DSL schema used by both the built-in
//! `native` engine (`mocha-agent`) and the external `asm` engine (`plugins/asm`).

use serde::{Deserialize, Serialize};

/// Top-level JSON transform specification (`native.json` / `asm.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransformSpec {
    #[serde(default)]
    pub transforms: Vec<MethodTransform>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub widen: Vec<ClassAccessWiden>,
}

impl TransformSpec {
    /// Parses a JSON transform specification and rejects empty specifications.
    pub fn parse_json(bytes: &[u8], label: &str) -> Result<Self, String> {
        let spec: Self = serde_json::from_slice(bytes)
            .map_err(|error| format!("failed to parse `{label}`: {error}"))?;
        if spec.transforms.is_empty() && spec.widen.is_empty() {
            return Err(format!(
                "`{label}` does not contain any transforms or access widen rules"
            ));
        }
        Ok(spec)
    }

    /// Iterates over every declared target class name across transforms and widen rules.
    pub fn class_names(&self) -> impl Iterator<Item = &str> {
        self.transforms
            .iter()
            .map(|transform| transform.class.as_str())
            .chain(self.widen.iter().map(|rule| rule.class.as_str()))
    }
}

/// Access widening mode for a JVM class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClassWiden {
    Accessible,
    Extendable,
}

/// Access widening mode for a JVM method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MethodWiden {
    Accessible,
    Extendable,
}

/// Access widening mode for a JVM field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FieldWiden {
    Accessible,
    Mutable,
}

/// Access widening rules targeting one JVM class and its members.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClassAccessWiden {
    pub class: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<ClassWiden>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub methods: Vec<MethodAccessWiden>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FieldAccessWiden>,
}

/// Access widening rule for a single method.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MethodAccessWiden {
    pub name: String,
    #[serde(default)]
    pub descriptor: String,
    pub access: MethodWiden,
}

/// Access widening rule for a single field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldAccessWiden {
    pub name: String,
    #[serde(default)]
    pub descriptor: String,
    pub access: FieldWiden,
}

/// One method-body transformation entry inside [`TransformSpec`].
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

/// Insertion or replacement site selector.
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

/// Symbolic bytecode instruction in the JSON transform DSL.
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

impl LocalKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Int => "int",
            Self::Long => "long",
            Self::Float => "float",
            Self::Double => "double",
            Self::Reference => "reference",
        }
    }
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

impl BranchOp {
    pub const fn as_str(self) -> &'static str {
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

impl MethodHandleKind {
    pub const fn as_str(self) -> &'static str {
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
