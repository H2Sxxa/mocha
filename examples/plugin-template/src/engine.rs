//! Custom bytecode transformation engine (`template`) implemented via `mocha-plugin-sdk`.
//!
//! Reads its JSON configuration from the stage `entry` file (`template.json`)
//! and injects a `System.out.println(...)` call at the start of the configured
//! target method (`mocha/template/Host.message()`).

use mocha_bytecode::{ClassPatcher, CodeBuilder};
use mocha_plugin_sdk::{
    Engine, EngineContext, PluginError, StageAssets, StageInfo, TransformRequest,
};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct EngineConfig {
    method: String,
    descriptor: String,
    message: String,
}

pub(super) struct TemplateEngine {
    stage_id: String,
    config: EngineConfig,
    targets: Vec<String>,
}

impl Engine for TemplateEngine {
    const ID: &'static str = "template";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn prepare(
        _context: &EngineContext<'_>,
        stage: &StageInfo,
        assets: &StageAssets<'_>,
    ) -> Result<Self, PluginError> {
        let entry = stage.require_entry()?;
        let entry_bytes = assets.require(entry)?;
        let config: EngineConfig = serde_json::from_slice(entry_bytes).map_err(|error| {
            PluginError::new(format!(
                "stage `{}` (engine `{}`) failed to parse `{entry}`: {error}",
                stage.id,
                Self::ID
            ))
        })?;
        Ok(Self {
            stage_id: stage.id.clone(),
            config,
            targets: stage.targets.clone(),
        })
    }

    fn targets(&self) -> Vec<String> {
        self.targets.clone()
    }

    fn transform(
        &mut self,
        request: &TransformRequest<'_>,
    ) -> Result<Option<Vec<u8>>, PluginError> {
        let mut patcher = ClassPatcher::parse(request.bytes()).map_err(|error| {
            PluginError::new(format!(
                "stage `{}` (engine `{}`) failed to parse class bytes: {error}",
                self.stage_id,
                Self::ID
            ))
        })?;
        let class_name = patcher.class_name().map_err(|error| {
            PluginError::new(format!(
                "stage `{}` (engine `{}`) failed to read class name: {error}",
                self.stage_id,
                Self::ID
            ))
        })?;
        if !matches_target(&self.targets, &class_name) {
            return Ok(None);
        }

        let mut code = CodeBuilder::new();
        code.get_static("java/lang/System", "out", "Ljava/io/PrintStream;")
            .string(self.config.message.clone())
            .invoke_virtual("java/io/PrintStream", "println", "(Ljava/lang/String;)V");

        let inserted = patcher
            .insert_head(
                &self.config.method,
                &self.config.descriptor,
                &code.to_insns(),
            )
            .map_err(|error| {
                PluginError::new(format!(
                    "stage `{}` (engine `{}`) failed to patch `{class_name}.{}{} `: {error}",
                    self.stage_id,
                    Self::ID,
                    self.config.method,
                    self.config.descriptor
                ))
            })?;
        if inserted == 0 {
            return Err(PluginError::new(format!(
                "stage `{}` (engine `{}`) found no insertion site for `{class_name}.{}{}`",
                self.stage_id,
                Self::ID,
                self.config.method,
                self.config.descriptor
            )));
        }
        let bytes = patcher.finish().map_err(|error| {
            PluginError::new(format!(
                "stage `{}` (engine `{}`) failed to serialize `{class_name}`: {error}",
                self.stage_id,
                Self::ID
            ))
        })?;
        Ok(Some(bytes))
    }
}

fn matches_target(targets: &[String], class_name: &str) -> bool {
    targets.is_empty()
        || targets
            .iter()
            .any(|target| target.replace('.', "/") == class_name)
}
