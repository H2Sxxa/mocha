use ristretto_classfile::{
    ConstantPool,
    attributes::{Annotation, AnnotationElement, AnnotationValuePair, Attribute},
};

use crate::error::BuildError;

/// A single JVM annotation (`RuntimeVisibleAnnotations`) that can be attached
/// to a [`ClassBuilder`](crate::ClassBuilder), [`MethodSpec`](crate::MethodSpec),
/// or [`FieldSpec`](crate::FieldSpec) for runtime reflection and loader scanning
/// (e.g. Forge `@Mod`, `@SubscribeEvent`, `@IFMLLoadingPlugin.MCVersion`).
#[derive(Debug, Clone, PartialEq)]
pub struct AnnotationSpec {
    pub type_descriptor: String,
    pub elements: Vec<(String, AnnotationValue)>,
    pub visible: bool,
}

impl AnnotationSpec {
    /// Creates a runtime-visible annotation (`RuntimeVisibleAnnotations`) for
    /// `type_name` (accepts internal names like `"com/example/MyAnno"`, binary
    /// names `"com.example.MyAnno"`, or raw descriptors `"Lcom/example/MyAnno;"`).
    pub fn new(type_name: impl AsRef<str>) -> Self {
        Self {
            type_descriptor: normalize_object_descriptor(type_name.as_ref()),
            elements: Vec::new(),
            visible: true,
        }
    }

    /// Marks this annotation as class-retention (`RuntimeInvisibleAnnotations`),
    /// required by `@Retention(RetentionPolicy.CLASS)` annotations such as
    /// SpongePowered `@Mixin`.
    pub fn invisible(mut self) -> Self {
        self.visible = false;
        self
    }

    /// Adds a named element (`key = value`) to this annotation.
    pub fn attr(mut self, name: impl Into<String>, value: impl Into<AnnotationValue>) -> Self {
        self.elements.push((name.into(), value.into()));
        self
    }

    /// Shorthand for `.attr("value", value)` for single-element annotations.
    pub fn value(self, value: impl Into<AnnotationValue>) -> Self {
        self.attr("value", value)
    }
}

/// Typed value for a JVM annotation element.
#[derive(Debug, Clone, PartialEq)]
pub enum AnnotationValue {
    Byte(i8),
    Char(u16),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Boolean(bool),
    String(String),
    Enum {
        type_descriptor: String,
        const_name: String,
    },
    Class(String),
    Annotation(AnnotationSpec),
    Array(Vec<AnnotationValue>),
}

impl AnnotationValue {
    pub fn enum_const(type_name: impl AsRef<str>, const_name: impl Into<String>) -> Self {
        Self::Enum {
            type_descriptor: normalize_object_descriptor(type_name.as_ref()),
            const_name: const_name.into(),
        }
    }

    pub fn class(type_name: impl AsRef<str>) -> Self {
        let raw = type_name.as_ref();
        let descriptor = if raw.len() == 1 || raw.starts_with('[') || raw.ends_with(';') {
            raw.to_string()
        } else {
            normalize_object_descriptor(raw)
        };
        Self::Class(descriptor)
    }
}

impl From<i8> for AnnotationValue {
    fn from(value: i8) -> Self {
        Self::Byte(value)
    }
}
impl From<u16> for AnnotationValue {
    fn from(value: u16) -> Self {
        Self::Char(value)
    }
}
impl From<i16> for AnnotationValue {
    fn from(value: i16) -> Self {
        Self::Short(value)
    }
}
impl From<i32> for AnnotationValue {
    fn from(value: i32) -> Self {
        Self::Int(value)
    }
}
impl From<i64> for AnnotationValue {
    fn from(value: i64) -> Self {
        Self::Long(value)
    }
}
impl From<f32> for AnnotationValue {
    fn from(value: f32) -> Self {
        Self::Float(value)
    }
}
impl From<f64> for AnnotationValue {
    fn from(value: f64) -> Self {
        Self::Double(value)
    }
}
impl From<bool> for AnnotationValue {
    fn from(value: bool) -> Self {
        Self::Boolean(value)
    }
}
impl From<&str> for AnnotationValue {
    fn from(value: &str) -> Self {
        Self::String(value.to_string())
    }
}
impl From<String> for AnnotationValue {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}
impl From<AnnotationSpec> for AnnotationValue {
    fn from(value: AnnotationSpec) -> Self {
        Self::Annotation(value)
    }
}
impl<T: Into<AnnotationValue>> From<Vec<T>> for AnnotationValue {
    fn from(value: Vec<T>) -> Self {
        Self::Array(value.into_iter().map(Into::into).collect())
    }
}
impl<T: Into<AnnotationValue> + Clone> From<&[T]> for AnnotationValue {
    fn from(value: &[T]) -> Self {
        Self::Array(value.iter().cloned().map(Into::into).collect())
    }
}
impl<T: Into<AnnotationValue>, const N: usize> From<[T; N]> for AnnotationValue {
    fn from(value: [T; N]) -> Self {
        Self::Array(value.into_iter().map(Into::into).collect())
    }
}

fn normalize_object_descriptor(name: &str) -> String {
    if name.starts_with('L') && name.ends_with(';') {
        name.to_string()
    } else {
        format!("L{};", name.replace('.', "/"))
    }
}

pub(crate) fn build_annotation_attributes(
    pool: &mut ConstantPool<'_>,
    specs: &[AnnotationSpec],
) -> Result<Vec<Attribute>, BuildError> {
    if specs.is_empty() {
        return Ok(Vec::new());
    }
    let mut visible = Vec::new();
    let mut invisible = Vec::new();
    for spec in specs {
        let encoded = encode_annotation(pool, spec)?;
        if spec.visible {
            visible.push(encoded);
        } else {
            invisible.push(encoded);
        }
    }
    let mut attrs = Vec::new();
    if !visible.is_empty() {
        let name_index = pool.add_utf8("RuntimeVisibleAnnotations")?;
        attrs.push(Attribute::RuntimeVisibleAnnotations {
            name_index,
            annotations: visible,
        });
    }
    if !invisible.is_empty() {
        let name_index = pool.add_utf8("RuntimeInvisibleAnnotations")?;
        attrs.push(Attribute::RuntimeInvisibleAnnotations {
            name_index,
            annotations: invisible,
        });
    }
    Ok(attrs)
}

fn encode_annotation(
    pool: &mut ConstantPool<'_>,
    spec: &AnnotationSpec,
) -> Result<Annotation, BuildError> {
    let type_index = pool.add_utf8(&spec.type_descriptor)?;
    let mut elements = Vec::with_capacity(spec.elements.len());
    for (name, value) in &spec.elements {
        elements.push(AnnotationValuePair {
            name_index: pool.add_utf8(name)?,
            value: encode_element(pool, value)?,
        });
    }
    Ok(Annotation {
        type_index,
        elements,
    })
}

fn encode_element(
    pool: &mut ConstantPool<'_>,
    value: &AnnotationValue,
) -> Result<AnnotationElement, BuildError> {
    Ok(match value {
        AnnotationValue::Byte(v) => AnnotationElement::Byte {
            const_value_index: pool.add_integer(i32::from(*v))?,
        },
        AnnotationValue::Char(v) => AnnotationElement::Char {
            const_value_index: pool.add_integer(i32::from(*v))?,
        },
        AnnotationValue::Short(v) => AnnotationElement::Short {
            const_value_index: pool.add_integer(i32::from(*v))?,
        },
        AnnotationValue::Int(v) => AnnotationElement::Int {
            const_value_index: pool.add_integer(*v)?,
        },
        AnnotationValue::Long(v) => AnnotationElement::Long {
            const_value_index: pool.add_long(*v)?,
        },
        AnnotationValue::Float(v) => AnnotationElement::Float {
            const_value_index: pool.add_float(*v)?,
        },
        AnnotationValue::Double(v) => AnnotationElement::Double {
            const_value_index: pool.add_double(*v)?,
        },
        AnnotationValue::Boolean(v) => AnnotationElement::Boolean {
            const_value_index: pool.add_integer(i32::from(*v))?,
        },
        AnnotationValue::String(v) => AnnotationElement::String {
            const_value_index: pool.add_utf8(v)?,
        },
        AnnotationValue::Enum {
            type_descriptor,
            const_name,
        } => AnnotationElement::Enum {
            type_name_index: pool.add_utf8(type_descriptor)?,
            const_name_index: pool.add_utf8(const_name)?,
        },
        AnnotationValue::Class(descriptor) => AnnotationElement::Class {
            class_info_index: pool.add_utf8(descriptor)?,
        },
        AnnotationValue::Annotation(nested) => AnnotationElement::Annotation {
            annotation: encode_annotation(pool, nested)?,
        },
        AnnotationValue::Array(items) => {
            let mut values = Vec::with_capacity(items.len());
            for item in items {
                values.push(encode_element(pool, item)?);
            }
            AnnotationElement::Array { values }
        }
    })
}
