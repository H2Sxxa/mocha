use ristretto_classfile::{
    ClassAccessFlags, ClassFile, ConstantPool, Field, FieldAccessFlags, FieldType, JAVA_8, Method,
    MethodAccessFlags, Version,
    attributes::{Attribute, MethodParameter, MethodParameterAccessFlags},
    verifiers::{
        bytecode::compute_stack_maps,
        context::{MemberAccess, VerificationContext},
        error::Result as VerifyResult,
    },
};
use ristretto_classfile::{JavaStr, JavaString};

use crate::{
    annotation::{AnnotationSpec, build_annotation_attributes},
    bootstrap::BootstrapTable,
    code::CodeBuilder,
    error::BuildError,
    types::IntoDescriptor,
};

/// A field to declare on a generated class.
#[derive(Debug, Clone)]
pub struct FieldSpec {
    pub name: String,
    pub descriptor: String,
    pub access: FieldAccessFlags,
    pub annotations: Vec<AnnotationSpec>,
}

impl FieldSpec {
    pub fn new(
        name: impl Into<String>,
        descriptor: impl IntoDescriptor,
        access: FieldAccessFlags,
    ) -> Self {
        Self {
            name: name.into(),
            descriptor: descriptor.into_descriptor(),
            access,
            annotations: Vec::new(),
        }
    }

    pub fn annotation(mut self, annotation: impl Into<AnnotationSpec>) -> Self {
        self.annotations.push(annotation.into());
        self
    }
}

/// A method to declare on a generated class.
#[derive(Debug, Clone)]
pub struct MethodSpec {
    pub name: String,
    pub descriptor: String,
    pub access: MethodAccessFlags,
    pub code: Option<CodeBuilder>,
    pub annotations: Vec<AnnotationSpec>,
    pub parameter_names: Vec<String>,
    pub signature: Option<String>,
}

impl MethodSpec {
    pub fn new(
        name: impl Into<String>,
        descriptor: impl IntoDescriptor,
        access: MethodAccessFlags,
    ) -> Self {
        Self {
            name: name.into(),
            descriptor: descriptor.into_descriptor(),
            access,
            code: None,
            annotations: Vec::new(),
            parameter_names: Vec::new(),
            signature: None,
        }
    }

    pub fn public_static(name: impl Into<String>, descriptor: impl IntoDescriptor) -> Self {
        Self::new(
            name,
            descriptor,
            MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC,
        )
    }

    pub fn public_instance(name: impl Into<String>, descriptor: impl IntoDescriptor) -> Self {
        Self::new(name, descriptor, MethodAccessFlags::PUBLIC)
    }

    pub fn public_static_native(name: impl Into<String>, descriptor: impl IntoDescriptor) -> Self {
        Self::new(
            name,
            descriptor,
            MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC | MethodAccessFlags::NATIVE,
        )
    }

    pub fn public_instance_native(
        name: impl Into<String>,
        descriptor: impl IntoDescriptor,
    ) -> Self {
        Self::new(
            name,
            descriptor,
            MethodAccessFlags::PUBLIC | MethodAccessFlags::NATIVE,
        )
    }

    pub fn code(mut self, code: CodeBuilder) -> Self {
        self.code = Some(code);
        self
    }

    pub fn annotation(mut self, annotation: impl Into<AnnotationSpec>) -> Self {
        self.annotations.push(annotation.into());
        self
    }

    /// Sets formal parameter names emitted in the JVM `MethodParameters` attribute (Java 8+).
    pub fn parameter_names(mut self, names: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.parameter_names = names.into_iter().map(Into::into).collect();
        self
    }

    /// Sets an optional JVM generic `Signature` attribute (e.g. for `Consumer<T>` / `Predicate<T>`).
    pub fn signature(mut self, signature: impl Into<String>) -> Self {
        self.signature = Some(signature.into());
        self
    }
}

/// Builds a classfile from scratch.
///
/// The default is a public, non-final class extending `java/lang/Object` at Java 8.
#[derive(Debug, Clone)]
pub struct ClassBuilder {
    name: String,
    super_name: String,
    interfaces: Vec<String>,
    version: Version,
    access: ClassAccessFlags,
    fields: Vec<FieldSpec>,
    methods: Vec<MethodSpec>,
    annotations: Vec<AnnotationSpec>,
    source_file: Option<String>,
}

impl ClassBuilder {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            super_name: "java/lang/Object".to_string(),
            interfaces: Vec::new(),
            version: JAVA_8,
            access: ClassAccessFlags::PUBLIC | ClassAccessFlags::SUPER,
            fields: Vec::new(),
            methods: Vec::new(),
            annotations: Vec::new(),
            source_file: None,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn version(mut self, version: Version) -> Self {
        self.version = version;
        self
    }

    pub fn access(mut self, access: ClassAccessFlags) -> Self {
        self.access = access;
        self
    }

    pub fn super_class(mut self, name: impl Into<String>) -> Self {
        self.super_name = name.into();
        self
    }

    pub fn interface(mut self, name: impl Into<String>) -> Self {
        self.interfaces.push(name.into());
        self
    }

    pub fn field(mut self, field: FieldSpec) -> Self {
        self.fields.push(field);
        self
    }

    pub fn method(mut self, method: MethodSpec) -> Self {
        self.methods.push(method);
        self
    }

    pub fn annotation(mut self, annotation: impl Into<AnnotationSpec>) -> Self {
        self.annotations.push(annotation.into());
        self
    }

    /// Sets the JVM `SourceFile` attribute for stack traces and `javap` diagnostics.
    pub fn source_file(mut self, file: impl Into<String>) -> Self {
        self.source_file = Some(file.into());
        self
    }

    /// Shorthand for declaring a `public static native` method on this class.
    pub fn native(self, name: impl Into<String>, descriptor: impl IntoDescriptor) -> Self {
        self.method(MethodSpec::public_static_native(name, descriptor))
    }

    /// Native methods declared on this class, as `(name, descriptor)` pairs.
    pub fn native_methods(&self) -> impl Iterator<Item = (&str, &str)> {
        self.methods
            .iter()
            .filter(|method| method.access.contains(MethodAccessFlags::NATIVE))
            .map(|method| (method.name.as_str(), method.descriptor.as_str()))
    }

    pub fn build(&self) -> Result<Vec<u8>, BuildError> {
        let mut pool = ConstantPool::new();
        let this_class = pool.add_class(&self.name)?;
        let super_class = if self.name == "java/lang/Object" {
            0
        } else {
            pool.add_class(&self.super_name)?
        };
        let interfaces = self
            .interfaces
            .iter()
            .map(|name| pool.add_class(name))
            .collect::<ristretto_classfile::Result<Vec<_>>>()?;

        let mut attributes = Vec::new();
        let mut bootstraps = BootstrapTable::new(&mut attributes, self.version);

        let mut fields = Vec::with_capacity(self.fields.len());
        for field in &self.fields {
            let mut field_attrs = Vec::new();
            field_attrs.extend(build_annotation_attributes(&mut pool, &field.annotations)?);
            fields.push(Field {
                access_flags: field.access,
                name_index: pool.add_utf8(&field.name)?,
                descriptor_index: pool.add_utf8(&field.descriptor)?,
                field_type: FieldType::parse(&field.descriptor)?,
                attributes: field_attrs,
            });
        }

        let mut methods = Vec::with_capacity(self.methods.len());
        for method in &self.methods {
            let abstract_or_native = method.access.contains(MethodAccessFlags::ABSTRACT)
                || method.access.contains(MethodAccessFlags::NATIVE);
            let mut method_attrs = match (&method.code, abstract_or_native) {
                (None, true) => Vec::new(),
                (None, false) => return Err(BuildError::MissingCode(method.name.clone())),
                (Some(_), true) => return Err(BuildError::UnexpectedCode(method.name.clone())),
                (Some(code), false) => {
                    let is_static = method.access.contains(MethodAccessFlags::STATIC);
                    let resolved = code.resolve(
                        &mut pool,
                        &method.name,
                        &method.descriptor,
                        is_static,
                        &mut bootstraps,
                    )?;
                    vec![Attribute::Code {
                        name_index: pool.add_utf8("Code")?,
                        max_stack: resolved.max_stack,
                        max_locals: resolved.max_locals,
                        code: resolved.instructions,
                        exception_table: resolved.exception_table,
                        attributes: Vec::new(),
                    }]
                }
            };
            if !method.parameter_names.is_empty() {
                let mut params = Vec::with_capacity(method.parameter_names.len());
                for param_name in &method.parameter_names {
                    let name_index = if param_name.is_empty() {
                        0
                    } else {
                        pool.add_utf8(param_name)?
                    };
                    params.push(MethodParameter {
                        name_index,
                        access_flags: MethodParameterAccessFlags::empty(),
                    });
                }
                method_attrs.push(Attribute::MethodParameters {
                    name_index: pool.add_utf8("MethodParameters")?,
                    parameters: params,
                });
            }
            if let Some(ref sig) = method.signature {
                method_attrs.push(Attribute::Signature {
                    name_index: pool.add_utf8("Signature")?,
                    signature_index: pool.add_utf8(sig)?,
                });
            }
            method_attrs.extend(build_annotation_attributes(&mut pool, &method.annotations)?);

            methods.push(Method {
                access_flags: method.access,
                name_index: pool.add_utf8(&method.name)?,
                descriptor_index: pool.add_utf8(&method.descriptor)?,
                attributes: method_attrs,
            });
        }

        bootstraps.commit(&mut pool)?;
        if let Some(ref sf) = self.source_file {
            attributes.push(Attribute::SourceFile {
                name_index: pool.add_utf8("SourceFile")?,
                source_file_index: pool.add_utf8(sf)?,
            });
        }
        attributes.extend(build_annotation_attributes(&mut pool, &self.annotations)?);
        let mut class = ClassFile {
            version: self.version,
            constant_pool: pool,
            access_flags: self.access,
            this_class,
            super_class,
            interfaces,
            fields,
            methods,
            attributes,
            code_source_url: None,
        };
        attach_stack_maps(&mut class)?;
        class.verify()?;

        let mut bytes = Vec::new();
        class.to_bytes(&mut bytes)?;
        Ok(bytes)
    }
}

fn attach_stack_maps(class: &mut ClassFile<'_>) -> Result<(), BuildError> {
    if class.version.major() < 50 {
        return Ok(());
    }
    let context = GenerationContext;
    compute_stack_maps(class, &context)?;
    Ok(())
}

struct GenerationContext;

impl VerificationContext for GenerationContext {
    fn verify_member_access(&self, _access: &MemberAccess<'_>) -> VerifyResult<()> {
        Ok(())
    }

    fn is_subclass(&self, subclass: &JavaStr, superclass: &JavaStr) -> VerifyResult<bool> {
        Ok(subclass == superclass || superclass == "java/lang/Object")
    }

    fn is_assignable(&self, target: &JavaStr, source: &JavaStr) -> VerifyResult<bool> {
        Ok(target == source || target == "java/lang/Object" || source != "java/lang/Object")
    }

    fn common_superclass(&self, class1: &JavaStr, class2: &JavaStr) -> VerifyResult<JavaString> {
        if class1 == class2 {
            Ok(class1.to_owned())
        } else {
            Ok(JavaString::from("java/lang/Object"))
        }
    }
}
