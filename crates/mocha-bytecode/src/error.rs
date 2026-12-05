use std::fmt;

#[derive(Debug)]
pub enum BuildError {
    ClassFile(ristretto_classfile::Error),
    Descriptor(String),
    DuplicateLabel(u32),
    UnknownLabel(u32),
    BranchOutOfRange(u32),
    StackUnderflow(u32),
    ConflictingStackDepth {
        offset: u32,
        first: i32,
        second: i32,
    },
    MissingSuccessor(u32),
    StackTooDeep(i32),
    StackMap {
        offset: u32,
        reason: String,
    },
    MissingCode(String),
    UnexpectedCode(String),
    EmptyCode(String),
    CodeTooLarge(usize),
    ArgumentOutOfRange {
        method: String,
        index: usize,
        count: usize,
    },
    LoadThisInStatic(String),
    LocalIndex(u16),
    VoidLocal,
    MethodNotFound {
        class: String,
        method: String,
        descriptor: String,
    },
    AmbiguousMethod {
        class: String,
        method: String,
        descriptor: String,
    },
    AbstractOrNative(String),
    NoReturn(String),
    InvokeNotFound(String),
    SiteSelection {
        method: String,
        start: usize,
        end: usize,
        matches: usize,
    },
    UnsupportedBranch,
    InvalidOffset(usize),
    InstructionIndex {
        index: usize,
        count: usize,
    },
    InvalidReplacePoint(String),
    OffsetOverflow,
    HierarchyLock,
    InvokeDynamicUnsupported(u16),
    BootstrapCount,
    MethodAlreadyExists {
        class: String,
        method: String,
        descriptor: String,
    },
    FieldNotFound {
        class: String,
        field: String,
        descriptor: String,
    },
    AmbiguousField {
        class: String,
        field: String,
        descriptor: String,
    },
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ClassFile(error) => write!(f, "classfile error: {error}"),
            Self::Descriptor(descriptor) => write!(f, "invalid method descriptor `{descriptor}`"),
            Self::DuplicateLabel(label) => write!(f, "label {label} was placed more than once"),
            Self::UnknownLabel(label) => write!(f, "label {label} was referenced but never placed"),
            Self::BranchOutOfRange(label) => {
                write!(f, "branch to label {label} exceeds the 16-bit offset range")
            }
            Self::StackUnderflow(offset) => {
                write!(f, "operand stack underflows at bytecode offset {offset}")
            }
            Self::ConflictingStackDepth {
                offset,
                first,
                second,
            } => write!(
                f,
                "bytecode offset {offset} is reached with stack depth {first} and {second}"
            ),
            Self::MissingSuccessor(offset) => {
                write!(f, "branch target {offset} is not an instruction boundary")
            }
            Self::StackTooDeep(depth) => {
                write!(f, "operand stack depth {depth} exceeds the JVM limit")
            }
            Self::StackMap { offset, reason } => {
                write!(f, "stack map analysis failed at offset {offset}: {reason}")
            }
            Self::MissingCode(method) => {
                write!(
                    f,
                    "method `{method}` is not abstract or native but has no code"
                )
            }
            Self::UnexpectedCode(method) => {
                write!(f, "abstract or native method `{method}` must not have code")
            }
            Self::EmptyCode(method) => write!(f, "method `{method}` has an empty body"),
            Self::CodeTooLarge(length) => {
                write!(f, "method code is {length} bytes; the JVM limit is 65535")
            }
            Self::ArgumentOutOfRange {
                method,
                index,
                count,
            } => write!(
                f,
                "method `{method}` has {count} parameter(s); argument index {index} is out of range"
            ),
            Self::LoadThisInStatic(method) => {
                write!(f, "static method `{method}` has no `this` receiver")
            }
            Self::LocalIndex(index) => {
                write!(f, "local index {index} exceeds the 255 limit")
            }
            Self::VoidLocal => write!(f, "void cannot be loaded from or stored into a local"),
            Self::MethodNotFound {
                class,
                method,
                descriptor,
            } => write!(f, "method `{class}.{method}{descriptor}` was not found"),
            Self::AmbiguousMethod {
                class,
                method,
                descriptor,
            } => write!(
                f,
                "method `{class}.{method}{descriptor}` matches more than one declaration"
            ),
            Self::AbstractOrNative(method) => {
                write!(f, "method `{method}` is abstract or native and has no code")
            }
            Self::NoReturn(method) => {
                write!(f, "method `{method}` has no return instruction")
            }
            Self::InvokeNotFound(target) => {
                write!(f, "invocation `{target}` was not found")
            }
            Self::SiteSelection {
                method,
                start,
                end,
                matches,
            } => write!(
                f,
                "method `{method}` has {matches} matching insertion site(s); range {start}..{end} is invalid"
            ),
            Self::UnsupportedBranch => {
                write!(f, "branch instruction cannot be relocated by the patcher")
            }
            Self::InvalidOffset(offset) => {
                write!(f, "bytecode offset {offset} is not an instruction boundary")
            }
            Self::InstructionIndex { index, count } => write!(
                f,
                "instruction index {index} is out of range for a method with {count} instruction(s)"
            ),
            Self::InvalidReplacePoint(point) => {
                write!(
                    f,
                    "cannot replace instructions at insertion point `{point}`"
                )
            }
            Self::OffsetOverflow => write!(f, "bytecode offset exceeds the 16-bit range"),
            Self::HierarchyLock => write!(f, "class hierarchy lock was poisoned"),
            Self::InvokeDynamicUnsupported(version) => write!(
                f,
                "invokedynamic requires classfile version 51 or newer; input uses version {version}"
            ),
            Self::BootstrapCount => {
                write!(f, "classfile cannot hold more than 65535 bootstrap methods")
            }
            Self::MethodAlreadyExists {
                class,
                method,
                descriptor,
            } => write!(
                f,
                "method `{class}.{method}{descriptor}` already exists in the class"
            ),
            Self::FieldNotFound {
                class,
                field,
                descriptor,
            } => write!(f, "field `{class}.{field} {descriptor}` was not found"),
            Self::AmbiguousField {
                class,
                field,
                descriptor,
            } => write!(
                f,
                "field `{class}.{field} {descriptor}` matched multiple declarations"
            ),
        }
    }
}

impl std::error::Error for BuildError {}

impl From<ristretto_classfile::Error> for BuildError {
    fn from(error: ristretto_classfile::Error) -> Self {
        Self::ClassFile(error)
    }
}

impl From<ristretto_classfile::verifiers::VerifyError> for BuildError {
    fn from(error: ristretto_classfile::verifiers::VerifyError) -> Self {
        Self::ClassFile(error.into())
    }
}
