# Step 4: Custom Engines, Modules & Mixin

## 1. Custom Transformation Engine (`mocha_plugin_sdk::Engine`)

Implement `Engine` when you need custom stage configuration files or full
control over `ClassPatcher`:

```rust
use mocha_bytecode::ClassPatcher;
use mocha_plugin_sdk::{
    Engine, EngineContext, PluginError, StageAssets, StageInfo, TransformRequest, mocha_fn,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Config {
    method: String,
    descriptor: String,
    message: String,
}

pub struct BannerEngine {
    config: Config,
    targets: Vec<String>,
}

impl Engine for BannerEngine {
    const ID: &'static str = "banner";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn prepare(
        _context: &EngineContext<'_>,
        stage: &StageInfo,
        assets: &StageAssets<'_>,
    ) -> Result<Self, PluginError> {
        let entry = stage.require_entry()?;
        let config: Config = serde_json::from_slice(assets.require(entry)?)?;
        Ok(Self {
            config,
            targets: stage.targets.clone(),
        })
    }

    fn targets(&self) -> Vec<String> {
        self.targets.clone()
    }

    fn transform(&mut self, request: &TransformRequest<'_>) -> Result<Option<Vec<u8>>, PluginError> {
        let mut patcher = ClassPatcher::parse(request.bytes())
            .map_err(|e| PluginError::new(e.to_string()))?;
        let code = log_banner(self.config.message.as_str());
        patcher
            .insert_head(&self.config.method, &self.config.descriptor, &code.to_insns())
            .map_err(|e| PluginError::new(e.to_string()))?;
        let bytes = patcher.finish().map_err(|e| PluginError::new(e.to_string()))?;
        Ok(Some(bytes))
    }
}

#[mocha_fn]
fn log_banner(#[rust] message: &str) {
    mocha_plugin_sdk::java_println!(message);
}
```

Register it in `init` with `context.register_engine::<BannerEngine>()?;`.

## 2. Module Providers (`mocha_plugin_sdk::Module`)

Implement `Module` to expose functions callable by other plugins via
`HostClient`:

```rust
use mocha_plugin_sdk::{
    HostClient, Module, ModuleContext, ModuleScope, ModuleValue, ModuleValueRef, PluginError,
    module_json,
};

pub struct InfoModule;

impl Module for InfoModule {
    const ID: &'static str = "acme/info";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");
    const SCOPE: ModuleScope = ModuleScope::Global;

    fn create(_context: &ModuleContext<'_>) -> Result<Self, PluginError> {
        Ok(Self)
    }

    fn call(
        &mut self,
        host: HostClient<'_>,
        function: &str,
        args: &[ModuleValueRef<'_>],
    ) -> Result<ModuleValue, PluginError> {
        match function {
            "info" => module_json!({ "module": Self::ID }),
            "class" => {
                let name = args
                    .first()
                    .ok_or_else(|| PluginError::new("missing class name"))?
                    .as_str()?;
                let query = host.resolve_module("mocha/query", ModuleScope::Global)?;
                let req = module_json!({ "query": "class", "arguments": { "class": name } })?;
                host.call_module(query, "class", &[req])
            }
            _ => Err(PluginError::new(format!("unknown function `{function}`"))),
        }
    }
}
```

`HostClient::call_module` automatically copies and releases host-returned values
via an RAII guard, and `ModuleScope` models JVM-level scopes (`Global`,
`ClassLoader`, or `Custom(u32)`). In addition to `mocha/query`, the host also
exposes `mocha/runtime` (`info`, `agent`, `process`, `jvm`, `property`, `env`)
for inspecting agent state, OS launch environment, and JVM system properties.

## 3. Pure-Java Mixin Plugin (`plugins/mixin`)

When writing complex Java hot-path hooks, build `mocha-mixin-plugin` and author
pure-Java Mixin classes using the annotations in `plugins/mixin/java/mocha/mixin/`:

- `@Mixin("com/example/Counter")`
- `@Inject(method = "add", descriptor = "(I)I", at = "head" | "return" | "invoke" | "after-invoke")`
- `@Redirect(method = "compute", descriptor = "()I", targetOwner = "...", targetName = "...", targetDescriptor = "...")`
- `@ModifyReturnValue(method = "greet", descriptor = "()Ljava/lang/String;")`
- `@Overwrite(method = "label", descriptor = "()Ljava/lang/String;")`

`plugins/mixin` defines each Mixin helper class into the **target class's own
`ClassLoader`** (process-wide deduplicated for repeated `apply`) and weaves
zero-JNI `invokestatic` calls or method-body replacements. Instance methods
automatically pass `this` as argument 0 when the Mixin method declares
`target_params + 1` parameters.

Next: [Step 5: Packaging & Verification](05-packaging-and-testing.md).
