use std::sync::{Arc, RwLock};

use ristretto_classfile::{
    ClassFile, FieldAccessFlags, Method, MethodAccessFlags, attributes::Attribute,
};

use crate::{
    bootstrap::BootstrapTable, code::CodeBuilder, error::BuildError, hierarchy::ClassHierarchy,
};

use code::{code_attribute, code_length};

mod code;
mod insert;
mod relocation;
mod stack_map;
mod widen;

/// A method declaration read from an existing classfile.
#[derive(Debug, Clone)]
pub struct MethodInfo {
    pub name: String,
    pub descriptor: String,
    pub access: MethodAccessFlags,
    pub is_static: bool,
    pub code_len: u16,
}

/// A field declaration read from an existing classfile.
#[derive(Debug, Clone)]
pub struct FieldInfo {
    pub name: String,
    pub descriptor: String,
    pub access: FieldAccessFlags,
}

/// A place where instructions can be inserted.
#[derive(Debug, Clone)]
pub enum InsertPoint {
    Head,
    Return,
    Invoke {
        owner: Option<String>,
        name: String,
        descriptor: Option<String>,
    },
    AfterInvoke {
        owner: Option<String>,
        name: String,
        descriptor: Option<String>,
    },
    /// Before or after the instruction at this zero-based index.
    Index {
        index: usize,
        after: bool,
    },
}

/// Selects a subset of matching insertion sites.
///
/// `slice` is a half-open range over the ordered matches. `ordinal` is then
/// applied to the sliced matches.
#[derive(Debug, Clone, Copy, Default)]
pub struct SiteSelection {
    pub slice: Option<(usize, usize)>,
    pub ordinal: Option<usize>,
}

impl SiteSelection {
    fn select(self, mut sites: Vec<usize>, method: &str) -> Result<Vec<usize>, BuildError> {
        if let Some((start, end)) = self.slice {
            if start >= end || end > sites.len() {
                return Err(BuildError::SiteSelection {
                    method: method.to_string(),
                    start,
                    end,
                    matches: sites.len(),
                });
            }
            sites = sites[start..end].to_vec();
        }
        if let Some(ordinal) = self.ordinal {
            sites = vec![
                *sites
                    .get(ordinal)
                    .ok_or_else(|| BuildError::SiteSelection {
                        method: method.to_string(),
                        start: ordinal,
                        end: ordinal + 1,
                        matches: sites.len(),
                    })?,
            ];
        }
        Ok(sites)
    }
}

/// A parsed classfile that can be queried and edited in place.
///
/// Inserted sequences may contain branches whose labels are placed within the same sequence.
/// Existing branch offsets, exception ranges, debug tables, and type annotations are relocated.
/// When an insertion introduces control flow or writes locals, the method's `StackMapTable` is
/// recomputed; otherwise existing frame deltas are relocated.
pub struct ClassPatcher {
    class: ClassFile<'static>,
    hierarchy: HierarchySource,
}

enum HierarchySource {
    Owned(ClassHierarchy),
    Shared(Arc<RwLock<ClassHierarchy>>),
}

impl ClassPatcher {
    pub fn parse(bytes: &[u8]) -> Result<Self, BuildError> {
        let class = ClassFile::from_bytes(bytes)?;
        let mut hierarchy = ClassHierarchy::new();
        hierarchy.insert_class(&class)?;
        Ok(Self {
            class,
            hierarchy: HierarchySource::Owned(hierarchy),
        })
    }

    /// Parse a class and use `hierarchy` when recomputing stack-map frames.
    ///
    /// The parsed class is added to the hierarchy automatically.
    pub fn parse_with_hierarchy(
        bytes: &[u8],
        mut hierarchy: ClassHierarchy,
    ) -> Result<Self, BuildError> {
        let class = ClassFile::from_bytes(bytes)?;
        hierarchy.insert_class(&class)?;
        Ok(Self {
            class,
            hierarchy: HierarchySource::Owned(hierarchy),
        })
    }

    /// Parse a class and share a hierarchy that is updated by the JVM hook.
    ///
    /// The parsed class is inserted into the shared hierarchy before this
    /// function returns. Stack-map recomputation then keeps a read lock only
    /// for the duration of the analysis.
    pub fn parse_with_shared_hierarchy(
        bytes: &[u8],
        hierarchy: Arc<RwLock<ClassHierarchy>>,
    ) -> Result<Self, BuildError> {
        let class = ClassFile::from_bytes(bytes)?;
        hierarchy
            .write()
            .map_err(|_| BuildError::HierarchyLock)?
            .insert_class(&class)?;
        Ok(Self {
            class,
            hierarchy: HierarchySource::Shared(hierarchy),
        })
    }

    pub fn class(&self) -> &ClassFile<'static> {
        &self.class
    }

    pub fn class_name(&self) -> Result<String, BuildError> {
        Ok(self.class.class_name()?.to_string())
    }

    pub fn super_name(&self) -> Result<Option<String>, BuildError> {
        if self.class.super_class == 0 {
            return Ok(None);
        }
        Ok(Some(
            self.class
                .constant_pool
                .try_get_class(self.class.super_class)?
                .to_string(),
        ))
    }

    pub fn interfaces(&self) -> Result<Vec<String>, BuildError> {
        self.class
            .interfaces
            .iter()
            .map(|index| Ok(self.class.constant_pool.try_get_class(*index)?.to_string()))
            .collect()
    }

    pub fn methods(&self) -> Result<Vec<MethodInfo>, BuildError> {
        self.class
            .methods
            .iter()
            .map(|method| {
                let name = self
                    .class
                    .constant_pool
                    .try_get_utf8(method.name_index)?
                    .to_string();
                let descriptor = self
                    .class
                    .constant_pool
                    .try_get_utf8(method.descriptor_index)?
                    .to_string();
                let code_len = code_attribute(method)
                    .map(|(_, code)| code_length(code))
                    .unwrap_or(0);
                Ok(MethodInfo {
                    name,
                    descriptor,
                    access: method.access_flags,
                    is_static: method.access_flags.contains(MethodAccessFlags::STATIC),
                    code_len: u16::try_from(code_len).unwrap_or(u16::MAX),
                })
            })
            .collect()
    }

    pub fn fields(&self) -> Result<Vec<FieldInfo>, BuildError> {
        self.class
            .fields
            .iter()
            .map(|field| {
                Ok(FieldInfo {
                    name: self
                        .class
                        .constant_pool
                        .try_get_utf8(field.name_index)?
                        .to_string(),
                    descriptor: self
                        .class
                        .constant_pool
                        .try_get_utf8(field.descriptor_index)?
                        .to_string(),
                    access: field.access_flags,
                })
            })
            .collect()
    }

    pub fn method_index(&self, name: &str, descriptor: &str) -> Result<usize, BuildError> {
        let mut found = None;
        for (index, method) in self.class.methods.iter().enumerate() {
            let method_name = self.class.constant_pool.try_get_utf8(method.name_index)?;
            if method_name != name {
                continue;
            }
            let method_descriptor = self
                .class
                .constant_pool
                .try_get_utf8(method.descriptor_index)?;
            if descriptor.is_empty() || method_descriptor == descriptor {
                if found.is_some() {
                    return Err(BuildError::AmbiguousMethod {
                        class: self.class_name()?,
                        method: name.to_string(),
                        descriptor: descriptor.to_string(),
                    });
                }
                found = Some(index);
            }
        }
        found.ok_or_else(|| BuildError::MethodNotFound {
            class: self.class_name().unwrap_or_default(),
            method: name.to_string(),
            descriptor: descriptor.to_string(),
        })
    }

    pub fn has_method(&self, name: &str) -> bool {
        self.class.methods.iter().any(|method| {
            self.class
                .constant_pool
                .try_get_utf8(method.name_index)
                .is_ok_and(|method_name| method_name == name)
        })
    }

    /// Returns the current `max_locals` of a non-abstract, non-native method.
    pub fn method_max_locals(&self, name: &str, descriptor: &str) -> Result<u16, BuildError> {
        let index = self.method_index(name, descriptor)?;
        let method = &self.class.methods[index];
        code_attribute(method)
            .map(|(max_locals, _)| max_locals)
            .ok_or_else(|| BuildError::MissingCode(name.to_string()))
    }

    /// Returns whether the matched method declaration is `static`.
    pub fn method_is_static(&self, name: &str, descriptor: &str) -> Result<bool, BuildError> {
        let index = self.method_index(name, descriptor)?;
        Ok(self.class.methods[index]
            .access_flags
            .contains(MethodAccessFlags::STATIC))
    }

    /// Returns the resolved JVM descriptor of the matched method declaration.
    pub fn method_descriptor(&self, name: &str, descriptor: &str) -> Result<String, BuildError> {
        let index = self.method_index(name, descriptor)?;
        let method = &self.class.methods[index];
        Ok(self
            .class
            .constant_pool
            .try_get_utf8(method.descriptor_index)?
            .to_string())
    }

    /// Add a method with a newly assembled body.
    ///
    /// The method is appended to the class and its `StackMapTable` is computed
    /// from the current hierarchy. Adding methods to an already-loaded class is
    /// subject to JVMTI retransformation restrictions.
    pub fn add_method(
        &mut self,
        name: &str,
        descriptor: &str,
        access: MethodAccessFlags,
        code: &CodeBuilder,
    ) -> Result<usize, BuildError> {
        if self.class.methods.iter().any(|method| {
            self.class
                .constant_pool
                .try_get_utf8(method.name_index)
                .is_ok_and(|method_name| method_name == name)
                && self
                    .class
                    .constant_pool
                    .try_get_utf8(method.descriptor_index)
                    .is_ok_and(|method_descriptor| method_descriptor == descriptor)
        }) {
            return Err(BuildError::MethodAlreadyExists {
                class: self.class_name()?,
                method: name.to_string(),
                descriptor: descriptor.to_string(),
            });
        }
        if access.intersects(MethodAccessFlags::ABSTRACT | MethodAccessFlags::NATIVE) {
            return Err(BuildError::MissingCode(name.to_string()));
        }

        let is_static = access.contains(MethodAccessFlags::STATIC);
        let mut bootstraps = BootstrapTable::new(&mut self.class.attributes, self.class.version);
        let resolved = code.resolve(
            &mut self.class.constant_pool,
            name,
            descriptor,
            is_static,
            &mut bootstraps,
        )?;
        bootstraps.commit(&mut self.class.constant_pool)?;

        let name_index = self.class.constant_pool.add_utf8(name)?;
        let descriptor_index = self.class.constant_pool.add_utf8(descriptor)?;
        let code_name_index = self.class.constant_pool.add_utf8("Code")?;
        let index = self.class.methods.len();
        self.class.methods.push(Method {
            access_flags: access,
            name_index,
            descriptor_index,
            attributes: vec![Attribute::Code {
                name_index: code_name_index,
                max_stack: resolved.max_stack,
                max_locals: resolved.max_locals,
                code: resolved.instructions,
                exception_table: Vec::new(),
                attributes: Vec::new(),
            }],
        });
        self.recompute_stack_map(index)?;
        Ok(index)
    }

    /// Replaces the entire bytecode body of an existing non-abstract, non-native
    /// method with `code`, clearing obsolete exception/debug tables and
    /// recomputing `StackMapTable` for classfile version 50+.
    pub fn replace_method_body(
        &mut self,
        name: &str,
        descriptor: &str,
        code: &CodeBuilder,
    ) -> Result<(), BuildError> {
        let index = self.method_index(name, descriptor)?;
        let method = &self.class.methods[index];
        if method
            .access_flags
            .intersects(MethodAccessFlags::ABSTRACT | MethodAccessFlags::NATIVE)
        {
            return Err(BuildError::AbstractOrNative(name.to_string()));
        }
        let is_static = method.access_flags.contains(MethodAccessFlags::STATIC);
        let method_descriptor = self
            .class
            .constant_pool
            .try_get_utf8(method.descriptor_index)?
            .to_string();

        let mut bootstraps = BootstrapTable::new(&mut self.class.attributes, self.class.version);
        let resolved = code.resolve(
            &mut self.class.constant_pool,
            name,
            &method_descriptor,
            is_static,
            &mut bootstraps,
        )?;
        bootstraps.commit(&mut self.class.constant_pool)?;

        let method = &mut self.class.methods[index];
        let Some(Attribute::Code {
            max_stack,
            max_locals,
            code: code_slot,
            exception_table,
            attributes,
            ..
        }) = method
            .attributes
            .iter_mut()
            .find(|attribute| matches!(attribute, Attribute::Code { .. }))
        else {
            return Err(BuildError::MissingCode(name.to_string()));
        };
        *max_stack = resolved.max_stack;
        *max_locals = resolved.max_locals;
        *code_slot = resolved.instructions;
        exception_table.clear();
        attributes.clear();
        self.recompute_stack_map(index)?;
        Ok(())
    }

    pub fn finish(self) -> Result<Vec<u8>, BuildError> {
        self.class.verify_format()?;
        let mut bytes = Vec::new();
        self.class.to_bytes(&mut bytes)?;
        Ok(bytes)
    }
}
