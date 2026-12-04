//! Parses `@Mixin`, `@Inject`, `@Redirect`, `@ModifyReturnValue`, and
//! `@Overwrite` annotations directly from compiled JVM `.class` bytes.

use mocha_bytecode::InsertPoint;
use mocha_plugin_sdk::PluginError;
use ristretto_classfile::{
    ClassFile, ConstantPool, MethodAccessFlags,
    attributes::{Annotation, AnnotationElement, Attribute},
};

const ANN_MIXIN: &str = "Lmocha/mixin/Mixin;";
const ANN_INJECT: &str = "Lmocha/mixin/Inject;";
const ANN_REDIRECT: &str = "Lmocha/mixin/Redirect;";
const ANN_MODIFY_RETURN: &str = "Lmocha/mixin/ModifyReturnValue;";
const ANN_OVERWRITE: &str = "Lmocha/mixin/Overwrite;";

/// Parsed pure-Java Mixin class and its declared weaving hooks.
#[derive(Debug, Clone)]
pub struct ParsedMixin {
    /// Internal name of the mixin helper class (e.g. `com/example/HostMixin`).
    pub mixin_class: String,
    /// Internal name of the target class (e.g. `com/example/Host`).
    pub target_class: String,
    /// Raw `.class` bytes defined into the target JVM as a pure-Java helper.
    pub bytes: Vec<u8>,
    /// Ordered hooks declared by methods on this mixin class.
    pub hooks: Vec<MixinHook>,
}

/// One weaving hook declared on a mixin method.
#[derive(Debug, Clone)]
pub struct MixinHook {
    pub mixin_method: String,
    pub mixin_descriptor: String,
    pub target_method: String,
    pub target_descriptor: String,
    pub kind: MixinHookKind,
}

/// Supported zero-JNI Mixin weaving modes (all compatible with both `launch` and `attach`).
#[derive(Debug, Clone)]
pub enum MixinHookKind {
    Inject {
        point: InsertPoint,
    },
    Redirect {
        target_owner: Option<String>,
        target_name: String,
        target_descriptor: Option<String>,
    },
    ModifyReturnValue,
    Overwrite,
}

/// Parses a compiled Java Mixin `.class` file and extracts its target class and hooks.
pub fn parse_mixin_class(bytes: &[u8], asset_label: &str) -> Result<ParsedMixin, PluginError> {
    let class = ClassFile::from_bytes(bytes).map_err(|error| {
        PluginError::new(format!(
            "failed to parse mixin classfile `{asset_label}`: {error}"
        ))
    })?;
    let pool = &class.constant_pool;
    let mixin_class = class
        .class_name()
        .map_err(|error| {
            PluginError::new(format!(
                "failed to read mixin class name from `{asset_label}`: {error}"
            ))
        })?
        .to_string();

    let target_class = find_annotation(&class.attributes, pool, ANN_MIXIN)
        .and_then(|annotation| read_string_element(annotation, pool, "value"))
        .map(|name| name.trim().replace('.', "/"))
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            PluginError::new(format!(
                "mixin `{mixin_class}` (`{asset_label}`) is missing `@mocha.mixin.Mixin(\"target\")`"
            ))
        })?;

    let mut hooks = Vec::new();
    for method in &class.methods {
        let mixin_method = pool
            .try_get_utf8(method.name_index)
            .map_err(|error| PluginError::new(format!("invalid method name UTF-8: {error}")))?
            .to_string();
        let mixin_descriptor = pool
            .try_get_utf8(method.descriptor_index)
            .map_err(|error| PluginError::new(format!("invalid method descriptor UTF-8: {error}")))?
            .to_string();

        let hook_spec = parse_method_hook(&method.attributes, pool, &mixin_class, &mixin_method)?;
        let Some((target_method, target_descriptor, kind)) = hook_spec else {
            continue;
        };
        if !method
            .access_flags
            .contains(MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC)
        {
            return Err(PluginError::new(format!(
                "mixin hook `{mixin_class}.{mixin_method}{mixin_descriptor}` must be `public static`"
            )));
        }
        hooks.push(MixinHook {
            mixin_method,
            mixin_descriptor,
            target_method,
            target_descriptor,
            kind,
        });
    }

    if hooks.is_empty() {
        return Err(PluginError::new(format!(
            "mixin `{mixin_class}` (`{asset_label}`) declares no @Inject/@Redirect/@ModifyReturnValue/@Overwrite hooks"
        )));
    }

    Ok(ParsedMixin {
        mixin_class,
        target_class,
        bytes: bytes.to_vec(),
        hooks,
    })
}

fn parse_method_hook(
    attributes: &[Attribute],
    pool: &ConstantPool<'_>,
    mixin_class: &str,
    mixin_method: &str,
) -> Result<Option<(String, String, MixinHookKind)>, PluginError> {
    if let Some(ann) = find_annotation(attributes, pool, ANN_INJECT) {
        let method = require_string_element(ann, pool, "method", mixin_class, mixin_method)?;
        let descriptor = read_string_element(ann, pool, "descriptor").unwrap_or_default();
        let at = read_string_element(ann, pool, "at").unwrap_or_else(|| "head".to_string());
        let point = parse_insert_point(ann, pool, &at, mixin_class, mixin_method)?;
        return Ok(Some((method, descriptor, MixinHookKind::Inject { point })));
    }
    if let Some(ann) = find_annotation(attributes, pool, ANN_REDIRECT) {
        let method = require_string_element(ann, pool, "method", mixin_class, mixin_method)?;
        let descriptor = read_string_element(ann, pool, "descriptor").unwrap_or_default();
        let target_name =
            require_string_element(ann, pool, "targetName", mixin_class, mixin_method)?;
        let target_owner = non_empty(read_string_element(ann, pool, "targetOwner"))
            .map(|owner| owner.replace('.', "/"));
        let target_descriptor = non_empty(read_string_element(ann, pool, "targetDescriptor"));
        return Ok(Some((
            method,
            descriptor,
            MixinHookKind::Redirect {
                target_owner,
                target_name,
                target_descriptor,
            },
        )));
    }
    if let Some(ann) = find_annotation(attributes, pool, ANN_MODIFY_RETURN) {
        let method = require_string_element(ann, pool, "method", mixin_class, mixin_method)?;
        let descriptor = read_string_element(ann, pool, "descriptor").unwrap_or_default();
        return Ok(Some((method, descriptor, MixinHookKind::ModifyReturnValue)));
    }
    if let Some(ann) = find_annotation(attributes, pool, ANN_OVERWRITE) {
        let method = require_string_element(ann, pool, "method", mixin_class, mixin_method)?;
        let descriptor = read_string_element(ann, pool, "descriptor").unwrap_or_default();
        return Ok(Some((method, descriptor, MixinHookKind::Overwrite)));
    }
    Ok(None)
}

fn parse_insert_point(
    ann: &Annotation,
    pool: &ConstantPool<'_>,
    at: &str,
    mixin_class: &str,
    mixin_method: &str,
) -> Result<InsertPoint, PluginError> {
    match at {
        "head" => Ok(InsertPoint::Head),
        "return" => Ok(InsertPoint::Return),
        "invoke" | "after-invoke" => {
            let name = require_string_element(ann, pool, "targetName", mixin_class, mixin_method)?;
            let owner = non_empty(read_string_element(ann, pool, "targetOwner"))
                .map(|owner| owner.replace('.', "/"));
            let descriptor = non_empty(read_string_element(ann, pool, "targetDescriptor"));
            if at == "after-invoke" {
                Ok(InsertPoint::AfterInvoke {
                    owner,
                    name,
                    descriptor,
                })
            } else {
                Ok(InsertPoint::Invoke {
                    owner,
                    name,
                    descriptor,
                })
            }
        }
        other => Err(PluginError::new(format!(
            "mixin `{mixin_class}.{mixin_method}` uses unsupported `@Inject(at = \"{other}\")`"
        ))),
    }
}

fn find_annotation<'a>(
    attributes: &'a [Attribute],
    pool: &ConstantPool<'_>,
    expected_descriptor: &str,
) -> Option<&'a Annotation> {
    for attribute in attributes {
        let annotations = match attribute {
            Attribute::RuntimeVisibleAnnotations { annotations, .. }
            | Attribute::RuntimeInvisibleAnnotations { annotations, .. } => annotations,
            _ => continue,
        };
        for annotation in annotations {
            if pool
                .try_get_utf8(annotation.type_index)
                .is_ok_and(|desc| desc == expected_descriptor)
            {
                return Some(annotation);
            }
        }
    }
    None
}

fn read_string_element(
    annotation: &Annotation,
    pool: &ConstantPool<'_>,
    key: &str,
) -> Option<String> {
    for pair in &annotation.elements {
        if !pool
            .try_get_utf8(pair.name_index)
            .is_ok_and(|name| name == key)
        {
            continue;
        }
        if let AnnotationElement::String { const_value_index } = pair.value {
            return pool
                .try_get_utf8(const_value_index)
                .ok()
                .map(ToString::to_string);
        }
    }
    None
}

fn require_string_element(
    annotation: &Annotation,
    pool: &ConstantPool<'_>,
    key: &str,
    mixin_class: &str,
    mixin_method: &str,
) -> Result<String, PluginError> {
    non_empty(read_string_element(annotation, pool, key)).ok_or_else(|| {
        PluginError::new(format!(
            "mixin `{mixin_class}.{mixin_method}` annotation is missing required `{key}`"
        ))
    })
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|s| !s.is_empty())
}
