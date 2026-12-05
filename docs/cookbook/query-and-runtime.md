# Typed Host Queries (`QueryClient` & `RuntimeClient`)

Inside a `mocha-plugin-sdk` `Engine`, `Module`, or `PluginContext`, use
`QueryClient` and `RuntimeClient` instead of hand-building `mocha/query` or
`mocha/runtime` JSON requests:

```rust
use mocha_plugin_sdk::{HostClient, PluginError, QueryClient, RuntimeClient};

pub fn inspect_target(host: HostClient<'_>) -> Result<(), PluginError> {
    // 1. Inspect agent mode, OS process, and JVM properties (0 JNI)
    let rt = RuntimeClient::new(host);
    let info = rt.info()?;
    eprintln!(
        "JVM={} pid={} mode={}",
        info.jvm.version.as_deref().unwrap_or("?"),
        info.process.pid,
        info.agent.mode,
    );

    // 2. Query indexed class/method/field metadata from mocha/query
    let query = QueryClient::new(host);
    let service = query.class("com/example/Service")?;
    if service.exists {
        let methods = query.method("com/example/Service", "compute", None)?;
        eprintln!("found {} compute() overload(s)", methods.methods.len());
    }
    Ok(())
}
```

## Available Methods

- **`RuntimeClient`** (`mocha/runtime`): `.info()`, `.agent()`, `.process()`, `.jvm()`, `.property("java.home")`, `.env("PATH")`.
- **`QueryClient`** (`mocha/query`): `.class("pkg/Class")`, `.method("pkg/Class", "name", descriptor)`, `.field("pkg/Class", "name", descriptor)`, `.classes()`.
