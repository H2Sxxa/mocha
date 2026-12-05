use serde::Deserialize;

use crate::{HostClient, PluginError};

use super::call_builtin_json;

const MODULE_ID: &str = "mocha/query";

/// Typed shortcut client for the built-in `mocha/query` global module.
#[derive(Clone, Copy)]
pub struct QueryClient<'a> {
    host: HostClient<'a>,
}

/// Result of `mocha/query` `"class"` lookup.
#[derive(Debug, Clone, Deserialize)]
pub struct ClassQueryResult {
    pub name: String,
    pub exists: bool,
    pub loaders: Vec<String>,
    pub records: Vec<ClassQueryRecord>,
}

/// Metadata for a single loaded class definition in a specific `ClassLoader`.
#[derive(Debug, Clone, Deserialize)]
pub struct ClassQueryRecord {
    pub loader_id: String,
    pub source: String,
    pub metadata_available: bool,
    #[serde(default)]
    pub major: Option<u16>,
    #[serde(default)]
    pub minor: Option<u16>,
    #[serde(default)]
    pub access: Option<u16>,
    #[serde(default, rename = "super")]
    pub super_class: Option<String>,
    #[serde(default)]
    pub interfaces: Vec<String>,
    #[serde(default)]
    pub fields: Vec<QueriedField>,
    #[serde(default)]
    pub methods: Vec<QueriedMethod>,
}

/// Field entry inside [`ClassQueryRecord`].
#[derive(Debug, Clone, Deserialize)]
pub struct QueriedField {
    pub name: String,
    pub descriptor: String,
    pub access: u16,
}

/// Method entry inside [`ClassQueryRecord`].
#[derive(Debug, Clone, Deserialize)]
pub struct QueriedMethod {
    pub name: String,
    pub descriptor: String,
    pub access: u16,
    #[serde(rename = "static")]
    pub is_static: bool,
}

/// Result of `mocha/query` `"method"` lookup.
#[derive(Debug, Clone, Deserialize)]
pub struct MethodQueryResult {
    pub class: String,
    pub exists: bool,
    pub methods: Vec<QueriedMethodMatch>,
}

/// Matching method entry returned by [`QueryClient::method`].
#[derive(Debug, Clone, Deserialize)]
pub struct QueriedMethodMatch {
    pub loader_id: String,
    pub name: String,
    pub descriptor: String,
    pub access: u16,
    #[serde(rename = "static")]
    pub is_static: bool,
}

/// Result of `mocha/query` `"field"` lookup.
#[derive(Debug, Clone, Deserialize)]
pub struct FieldQueryResult {
    pub class: String,
    pub exists: bool,
    pub fields: Vec<QueriedFieldMatch>,
}

/// Matching field entry returned by [`QueryClient::field`].
#[derive(Debug, Clone, Deserialize)]
pub struct QueriedFieldMatch {
    pub loader_id: String,
    pub name: String,
    pub descriptor: String,
    pub access: u16,
}

/// Result of `mocha/query` `"classes"` enumeration.
#[derive(Debug, Clone, Deserialize)]
pub struct ClassesQueryResult {
    pub classes: Vec<QueriedClassEntry>,
}

/// Loaded class summary entry returned by [`QueryClient::classes`].
#[derive(Debug, Clone, Deserialize)]
pub struct QueriedClassEntry {
    pub name: String,
    pub loaders: Vec<String>,
}

impl<'a> QueryClient<'a> {
    /// Creates a typed client for the built-in `mocha/query` module.
    pub fn new(host: HostClient<'a>) -> Self {
        Self { host }
    }

    /// Queries metadata for a loaded class (accepts `"pkg/Class"` or `"pkg.Class"`).
    pub fn class(&self, name: &str) -> Result<ClassQueryResult, PluginError> {
        let req = crate::module_json!({
            "query": "class",
            "arguments": { "class": name },
        })?;
        call_builtin_json(self.host, MODULE_ID, "class", &[req])
    }

    /// Queries methods matching `method` (and optional `descriptor`) on `class`.
    pub fn method(
        &self,
        class: &str,
        method: &str,
        descriptor: Option<&str>,
    ) -> Result<MethodQueryResult, PluginError> {
        let req = crate::module_json!({
            "query": "method",
            "arguments": {
                "class": class,
                "method": method,
                "descriptor": descriptor,
            },
        })?;
        call_builtin_json(self.host, MODULE_ID, "method", &[req])
    }

    /// Queries fields matching `field` (and optional `descriptor`) on `class`.
    pub fn field(
        &self,
        class: &str,
        field: &str,
        descriptor: Option<&str>,
    ) -> Result<FieldQueryResult, PluginError> {
        let req = crate::module_json!({
            "query": "field",
            "arguments": {
                "class": class,
                "field": field,
                "descriptor": descriptor,
            },
        })?;
        call_builtin_json(self.host, MODULE_ID, "field", &[req])
    }

    /// Lists all loaded classes and their defining `ClassLoader` IDs.
    pub fn classes(&self) -> Result<ClassesQueryResult, PluginError> {
        call_builtin_json(self.host, MODULE_ID, "classes", &[])
    }
}
