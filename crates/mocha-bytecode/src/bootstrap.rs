use ristretto_classfile::{
    ConstantPool, ReferenceKind, Version,
    attributes::{Attribute, BootstrapMethod},
};

use crate::error::BuildError;

/// A JVM method-handle reference kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    fn reference_kind(self) -> ReferenceKind {
        match self {
            Self::GetField => ReferenceKind::GetField,
            Self::GetStatic => ReferenceKind::GetStatic,
            Self::PutField => ReferenceKind::PutField,
            Self::PutStatic => ReferenceKind::PutStatic,
            Self::InvokeVirtual => ReferenceKind::InvokeVirtual,
            Self::InvokeStatic => ReferenceKind::InvokeStatic,
            Self::InvokeSpecial => ReferenceKind::InvokeSpecial,
            Self::NewInvokeSpecial => ReferenceKind::NewInvokeSpecial,
            Self::InvokeInterface => ReferenceKind::InvokeInterface,
        }
    }

    fn is_field(self) -> bool {
        matches!(
            self,
            Self::GetField | Self::GetStatic | Self::PutField | Self::PutStatic
        )
    }
}

/// A symbolic method handle used by a bootstrap method or argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodHandleSpec {
    pub kind: MethodHandleKind,
    pub owner: String,
    pub name: String,
    pub descriptor: String,
}

impl MethodHandleSpec {
    fn resolve(&self, pool: &mut ConstantPool<'_>) -> Result<u16, BuildError> {
        let class = pool.add_class(&self.owner)?;
        let reference = if self.kind.is_field() {
            pool.add_field_ref(class, &self.name, &self.descriptor)?
        } else if self.kind == MethodHandleKind::InvokeInterface {
            pool.add_interface_method_ref(class, &self.name, &self.descriptor)?
        } else {
            pool.add_method_ref(class, &self.name, &self.descriptor)?
        };
        Ok(pool.add_method_handle(self.kind.reference_kind(), reference)?)
    }
}

/// A static bootstrap argument.
#[derive(Debug, Clone, PartialEq)]
pub enum BootstrapArgument {
    String(String),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Class(String),
    MethodType(String),
    MethodHandle(MethodHandleSpec),
}

impl BootstrapArgument {
    fn resolve(&self, pool: &mut ConstantPool<'_>) -> Result<u16, BuildError> {
        Ok(match self {
            Self::String(value) => pool.add_string(value)?,
            Self::Int(value) => pool.add_integer(*value)?,
            Self::Long(value) => pool.add_long(*value)?,
            Self::Float(value) => pool.add_float(*value)?,
            Self::Double(value) => pool.add_double(*value)?,
            Self::Class(value) => pool.add_class(value)?,
            Self::MethodType(value) => pool.add_method_type(value)?,
            Self::MethodHandle(value) => value.resolve(pool)?,
        })
    }
}

/// An `invokedynamic` bootstrap method and its static arguments.
#[derive(Debug, Clone, PartialEq)]
pub struct BootstrapSpec {
    pub handle: MethodHandleSpec,
    pub arguments: Vec<BootstrapArgument>,
}

/// Appends `invokedynamic` bootstraps to the class-level `BootstrapMethods` attribute.
pub(crate) struct BootstrapTable<'a> {
    attributes: &'a mut Vec<Attribute>,
    version: Version,
    base: usize,
    pending: Vec<BootstrapMethod>,
}

impl<'a> BootstrapTable<'a> {
    pub(crate) fn new(attributes: &'a mut Vec<Attribute>, version: Version) -> Self {
        let base = attributes
            .iter()
            .find_map(|attribute| match attribute {
                Attribute::BootstrapMethods { methods, .. } => Some(methods.len()),
                _ => None,
            })
            .unwrap_or(0);
        Self {
            attributes,
            version,
            base,
            pending: Vec::new(),
        }
    }

    pub(crate) fn add(
        &mut self,
        spec: &BootstrapSpec,
        pool: &mut ConstantPool<'_>,
    ) -> Result<u16, BuildError> {
        if self.version.major() < 51 {
            return Err(BuildError::InvokeDynamicUnsupported(self.version.major()));
        }
        let bootstrap_method_ref = spec.handle.resolve(pool)?;
        let arguments = spec
            .arguments
            .iter()
            .map(|argument| argument.resolve(pool))
            .collect::<Result<Vec<_>, _>>()?;
        let index = u16::try_from(self.base + self.pending.len())
            .map_err(|_| BuildError::BootstrapCount)?;
        self.pending.push(BootstrapMethod {
            bootstrap_method_ref,
            arguments,
        });
        Ok(index)
    }

    pub(crate) fn commit(self, pool: &mut ConstantPool<'_>) -> Result<(), BuildError> {
        if self.pending.is_empty() {
            return Ok(());
        }
        if let Some(Attribute::BootstrapMethods { methods, .. }) = self
            .attributes
            .iter_mut()
            .find(|attribute| matches!(attribute, Attribute::BootstrapMethods { .. }))
        {
            methods.extend(self.pending);
            return Ok(());
        }
        let name_index = pool.add_utf8("BootstrapMethods")?;
        self.attributes.push(Attribute::BootstrapMethods {
            name_index,
            methods: self.pending,
        });
        Ok(())
    }
}
