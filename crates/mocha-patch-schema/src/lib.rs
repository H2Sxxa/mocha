//! Shared patch manifest schema types (`mocha.patch/v1`).
//!
//! Both `mocha-core` (package loading and validation) and `mocha-bytecode`
//! (programmatic patch generation) share these definitions so the manifest
//! wire format cannot drift between producer and consumer.

pub mod transform;

use std::{collections::BTreeMap, path::PathBuf};

use serde::{Deserialize, Serialize};

/// Current patch manifest schema identifier.
pub const PATCH_SCHEMA_V1: &str = "mocha.patch/v1";

fn default_schema() -> String {
    PATCH_SCHEMA_V1.to_string()
}

/// Top-level `mocha.json` patch package manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchManifest {
    #[serde(default = "default_schema")]
    pub schema: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default)]
    pub stages: Vec<StageSpec>,
}

/// One ordered transformation or provisioning stage inside `mocha.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageSpec {
    pub id: String,
    #[serde(default)]
    pub order: i32,
    pub engine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<PathBuf>,
    #[serde(default)]
    pub mode: StageMode,
    #[serde(default)]
    pub targets: Vec<String>,
    #[serde(default)]
    pub imports: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub options: serde_json::Value,
}

impl StageSpec {
    /// Creates a runtime stage specification with default order and empty metadata.
    pub fn new(id: impl Into<String>, engine: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            order: 0,
            engine: engine.into(),
            entry: None,
            mode: StageMode::Runtime,
            targets: Vec::new(),
            imports: BTreeMap::new(),
            options: serde_json::Value::Null,
        }
    }
}

/// Execution mode recorded for a [`StageSpec`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StageMode {
    #[default]
    Runtime,
    Precompiled,
    Provision,
}

impl StageMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Runtime => "runtime",
            Self::Precompiled => "precompiled",
            Self::Provision => "provision",
        }
    }
}
