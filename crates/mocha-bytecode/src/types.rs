use std::fmt;

use ristretto_classfile::{BaseType, FieldType, JavaStr};

use crate::error::BuildError;

/// A JVM type used by field and method descriptors.
///
/// Class names use the internal form (`java/lang/String`) and arrays are built with
/// [`Type::array`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    Void,
    Boolean,
    Byte,
    Char,
    Short,
    Int,
    Long,
    Float,
    Double,
    Object(String),
    Array(Box<Type>),
}

impl Type {
    pub fn object(name: impl Into<String>) -> Self {
        Self::Object(name.into())
    }

    pub fn array(component: Type) -> Self {
        Self::Array(Box::new(component))
    }

    /// Number of local-variable slots occupied by this type.
    #[must_use]
    pub fn slots(&self) -> u16 {
        match self {
            Self::Void => 0,
            Self::Long | Self::Double => 2,
            _ => 1,
        }
    }

    fn from_field_type(field_type: FieldType) -> Self {
        match field_type {
            FieldType::Base(base) => match base {
                BaseType::Boolean => Self::Boolean,
                BaseType::Byte => Self::Byte,
                BaseType::Char => Self::Char,
                BaseType::Short => Self::Short,
                BaseType::Int => Self::Int,
                BaseType::Long => Self::Long,
                BaseType::Float => Self::Float,
                BaseType::Double => Self::Double,
            },
            FieldType::Object(name) => Self::Object(name.to_string()),
            FieldType::Array(component) => Self::Array(Box::new(Self::from_field_type(*component))),
        }
    }
}

impl fmt::Display for Type {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Void => formatter.write_str("V"),
            Self::Boolean => formatter.write_str("Z"),
            Self::Byte => formatter.write_str("B"),
            Self::Char => formatter.write_str("C"),
            Self::Short => formatter.write_str("S"),
            Self::Int => formatter.write_str("I"),
            Self::Long => formatter.write_str("J"),
            Self::Float => formatter.write_str("F"),
            Self::Double => formatter.write_str("D"),
            Self::Object(name) => write!(formatter, "L{name};"),
            Self::Array(component) => write!(formatter, "[{component}"),
        }
    }
}

/// A method signature with typed parameters and return value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodSig {
    parameters: Vec<Type>,
    returns: Type,
}

impl MethodSig {
    pub fn new(parameters: impl IntoIterator<Item = Type>, returns: Type) -> Self {
        Self {
            parameters: parameters.into_iter().collect(),
            returns,
        }
    }

    pub fn void(parameters: impl IntoIterator<Item = Type>) -> Self {
        Self::new(parameters, Type::Void)
    }

    /// Parse a JVM method descriptor such as `(I[Ljava/lang/String;)V`.
    pub fn parse(descriptor: &str) -> Result<Self, BuildError> {
        let descriptor = JavaStr::from_mutf8(descriptor.as_bytes())
            .map_err(|_| invalid_descriptor(descriptor))?;
        let (parameters, returns) = FieldType::parse_method_descriptor(descriptor)
            .map_err(|_| invalid_descriptor(descriptor))?;
        Ok(Self {
            parameters: parameters.into_iter().map(Type::from_field_type).collect(),
            returns: returns.map_or(Type::Void, Type::from_field_type),
        })
    }

    #[must_use]
    pub fn parameters(&self) -> &[Type] {
        &self.parameters
    }

    #[must_use]
    pub fn returns(&self) -> &Type {
        &self.returns
    }

    /// Total number of local-variable slots used by the parameters.
    #[must_use]
    pub fn parameter_slots(&self) -> u16 {
        self.parameters.iter().map(Type::slots).sum()
    }
}

impl fmt::Display for MethodSig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("(")?;
        for parameter in &self.parameters {
            write!(formatter, "{parameter}")?;
        }
        write!(formatter, "){}", self.returns)
    }
}

/// A value that can be used as a field or method descriptor.
pub trait IntoDescriptor {
    fn into_descriptor(self) -> String;
}

/// The operand kind used by local-variable load and store instructions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LocalKind {
    Int,
    Long,
    Float,
    Double,
    Reference,
}

impl IntoDescriptor for String {
    fn into_descriptor(self) -> String {
        self
    }
}

impl IntoDescriptor for &String {
    fn into_descriptor(self) -> String {
        self.clone()
    }
}

impl IntoDescriptor for &str {
    fn into_descriptor(self) -> String {
        self.to_string()
    }
}

impl IntoDescriptor for Type {
    fn into_descriptor(self) -> String {
        self.to_string()
    }
}

impl IntoDescriptor for &Type {
    fn into_descriptor(self) -> String {
        self.to_string()
    }
}

impl IntoDescriptor for MethodSig {
    fn into_descriptor(self) -> String {
        self.to_string()
    }
}

impl IntoDescriptor for &MethodSig {
    fn into_descriptor(self) -> String {
        self.to_string()
    }
}

impl IntoDescriptor for FieldType {
    fn into_descriptor(self) -> String {
        self.to_string()
    }
}

impl IntoDescriptor for &FieldType {
    fn into_descriptor(self) -> String {
        self.to_string()
    }
}

pub(crate) fn method_arguments(descriptor: &str) -> Result<Vec<Type>, BuildError> {
    let descriptor =
        JavaStr::from_mutf8(descriptor.as_bytes()).map_err(|_| invalid_descriptor(descriptor))?;
    let (parameters, _) = FieldType::parse_method_descriptor(descriptor)
        .map_err(|_| invalid_descriptor(descriptor))?;
    Ok(parameters.into_iter().map(Type::from_field_type).collect())
}

fn invalid_descriptor(descriptor: impl fmt::Display) -> BuildError {
    BuildError::Descriptor(descriptor.to_string())
}

#[cfg(test)]
mod tests {
    use super::{MethodSig, Type};

    #[test]
    fn renders_method_descriptors() {
        let signature = MethodSig::new(
            [
                Type::Int,
                Type::array(Type::object("java/lang/String")),
                Type::Long,
            ],
            Type::Object("java/lang/Object".to_string()),
        );
        assert_eq!(
            signature.to_string(),
            "(I[Ljava/lang/String;J)Ljava/lang/Object;"
        );
    }
}
