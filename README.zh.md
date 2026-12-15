# Mocha

[English](README.md) | 简体中文

**基于 Rust 的 JVM 字节码混编、独立 `.jar` 打包与运行时热补丁工具链（JDK 8–25）。**

Mocha 让你在同一个 `.rs` 文件里同时编写 **零 JNI 纯 JVM 字节码** 与 **安全原生 Rust**——既可以通过 `mocha-jvm` + `mocha pack` 直接打包成**独立自包含的单文件 `.jar`**（零 `javac`、零 Agent），也可以通过 `mocha-agent` + `mocha-plugin-sdk` 在**启动期或运行时热 Attach 织入**（零 classpath 污染）。

---

## 两种使用模式

| 模式 | 核心 Crate 与命令 | 运行时要求 | 适用场景 |
| --- | --- | --- | --- |
| **独立混编 `.jar`** | `mocha-jvm` + `mocha pack` | 仅需标准 `java`（无需 Agent） | Minecraft / NeoForge / Bukkit 模组、独立 JNI/混编库、构建期离线 AOT 改包 |
| **启动期 / 运行时热 Attach** | `mocha-plugin-sdk` + `mocha-agent` | `-agentpath` 或 JVMTI Attach | 热修改运行中的 JVM、`ClassFileLoadHook` 拦截、`plugins/mixin`、`mocha/query` / `mocha/runtime` |

两种模式共享**完全一致的编写宏**，业务代码零改动即可在“独立 `.jar`”与“动态 `mocha-agent`”之间切换。

---

## 核心亮点

- **编译期 Rust → JVM 字节码**：直接用标准 Rust 语法（`struct`、`impl`、`fn`、`if`/`while`/`loop`、`pub fn new() -> Self`、`&self`、类型化的跨类字段/方法访问、`const`、`JvmStatic<T>`、`extends`、`implements`、`#[rename("...")]`、`#[mocha_annotation]` + `#[annotate(...)]`、`#[mocha_bind]`）在编译期生成带 `StackMapTable` 的 `.class` 字节码（**0 JNI**，HotSpot C2 JIT 原生内联），同时 `#[mocha_bind]` 自动生成带 `OnceLock` 缓存的运行期 JNI 访问器。
- **自动零 JNI Panama FFM（`critical(true)`）与无缝 JNI 回退**：不带 `NativeContext` / `Result`、参数为标量与原始切片（`&[T]` / `&mut [T]`）的 `#[mocha_native]` 函数，在 **Java 22+** 上由内置隔离 `FfmBinder` 自动探测并绑定 `Linker.Option.critical(true)` 零拷贝 `MethodHandle`（`static final` 经 C2 常量折叠零分支开销、**彻底 0 JNI**），在 **Java 8–21** 或受限环境下静默回退到 `GetPrimitiveArrayCritical` JNI，下游完全无感知。
- **一行切回完整 Rust + 零 JNI 共享内存**：用内联 `mocha_jvm::native!(...)` / `mocha_plugin_sdk::native!(...)` 或 `#[mocha_native]` 调用完整 Rust 生态；高频状态共享用 `#[mocha_shared]`（堆外 `DirectByteBuffer` + 原子操作，**0 JNI / 0 GC**）。
- **零样板一键出包（`mocha pack`）**：`lib.rs` 放一行 `mocha_jvm::export!()`、`Cargo.toml` 配 `[package.metadata.mocha]`，自动发现全项目所有类、共享状态与原生方法，内置自解压 `NativeLoader` 支持单 JAR 开箱加载（也支持 `--native` 多平台 Fat JAR；纯 JVM 项目自动跳过原生库）。
- **Launch 与运行时 Attach 零 Classpath 污染**：`mocha-agent` 在原生 JVMTI 内完成字节码解析、栈映射重算、动态桥接类合成与织入，覆盖 Windows / Linux / macOS 上的 **JDK 8、17、21、25**。

---

## 示例：纯 Rust 编写 NeoForge 混编模组（零 `javac`、零 Agent）

完整可运行项目见 [`examples/neoforge-mod`](examples/neoforge-mod/README.md)：

```rust
use mocha_jvm::{
    mocha_annotation, mocha_bind, mocha_class, mocha_class_impl, mocha_native, mocha_shared,
};

mocha_jvm::export!(); // 一行自动导出 JNI_OnLoad 与 mocha pack 元数据

#[mocha_annotation("net/neoforged/fml/common/Mod")]
pub struct Mod(pub &'static str);

#[mocha_annotation("net/neoforged/fml/common/EventBusSubscriber")]
pub struct EventBusSubscriber { pub modid: &'static str }

#[mocha_annotation("net/neoforged/bus/api/SubscribeEvent")]
pub struct SubscribeEvent;

#[mocha_bind("net/neoforged/neoforge/event/tick/ServerTickEvent$Post")]
pub trait ServerTickEventPost {}

#[mocha_class("dev/mocha/demo/MochaDemoMod")]
#[annotate(Mod("mocha_demo"))]
pub struct MochaDemoMod;

#[mocha_class_impl]
impl MochaDemoMod {
    pub fn new() -> Self {
        on_mod_init();
        Self
    }
}

#[mocha_shared(class = "dev/mocha/demo/ModConfig")]
pub struct ModConfig {
    pub enabled: bool,
    pub tick_count: i64,
}

#[mocha_native(class = "dev/mocha/demo/NativeBridge")]
pub fn on_mod_init() { ModConfig::set_enabled(true); }

#[mocha_native(class = "dev/mocha/demo/NativeBridge")]
pub fn on_milestone_tick(tick: i64) { eprintln!("milestone tick: {tick}"); }

#[mocha_class("dev/mocha/demo/ModEvents")]
#[annotate(EventBusSubscriber { modid: "mocha_demo" })]
pub struct ModEvents;

#[mocha_class_impl]
impl ModEvents {
    #[annotate(SubscribeEvent)]
    pub fn on_server_tick(_event: ServerTickEventPost) {
        if ModConfig::enabled() {
            let next: i64 = ModConfig::tick_count() + 1i64;
            ModConfig::set_tick_count(next);
            if next % 1000i64 == 0i64 {
                on_milestone_tick(next);
            }
        }
    }
}
```

一条命令打成自解压单文件 `.jar`：

```powershell
mocha pack examples/neoforge-mod --release
```

---

## 三层混合织入能力

1. **零 JNI Rust → JVM 字节码（`#[mocha_class]`、`#[mocha_class_impl]`、`#[mocha_fn]`、`#[mocha_jvm_inject]`、`mocha_jvm::native!`）**
   - 支持 `extends`、`implements`（支持字符串或 `#[mocha_bind]` 类型路径）、`pub fn new(...) -> Self` 构造器、`&self` 实例方法、类型化跨类字段/方法调用、`const`、`JvmStatic<T>`、`#[rename("...")]`、`#[mocha_annotation]` / `#[annotate(...)]`、`#[mocha_shared]` 与内联 `mocha_jvm::native!(|x| -> bool { ... })`。
2. **零 JNI 纯 Java Mixin 引擎（`plugins/mixin`）**
   - 原生侧解析并织入 `@Mixin`、`@Inject`、`@Redirect`、`@ModifyReturnValue` 与 `@Overwrite`，辅助类定义到目标 `ClassLoader`，Launch 与 Attach 均完整支持。
3. **安全 Rust 原生处理器（`#[mocha_native]`、`#[mocha_inject]`）**
   - 自动推导 JVM 描述符（支持 `Vec<u8>` / `[B` 与 `this: JvmObject`）、panic 隔离、异常映射与运行时动态桥接类合成。

---

## CLI 命令

- **`mocha pack [DIR] [--release] [--native <os-arch>=<path>]`** — 编译 `mocha-jvm` `cdylib` 并按 `[package.metadata.mocha]` 打包单文件 `.jar`。
- **`mocha bindgen <INPUTS>... [-o <DIR|FILE.rs>] [--crate-name <NAME>] [--filter <PREFIX>]`** — 从一个或多个 `.jar` / `.class` 生成无过程宏开销、带 IDE 补全的强类型 Rust 绑定。
- **`mocha doctor`** — 诊断本机 `java` / `jps` / `jcmd`、`mocha_agent` 与 `MOCHA_PLUGINS`。
- **`mocha sniff [FILTER]`** — 探测运行中 JVM（支持关键词过滤、`--pid`、`--json`）。
- **`mocha check <PATCH>`** — 校验 `mocha.json`、类覆盖与确定性 SHA-256 哈希。
- **`mocha apply <PID|keyword> <PATCH> [-f]`** — 按 PID 或主类关键词热挂载（幂等复用，`-f/--force` 强制重打）。
- **`mocha launch [PATCH] -- <java-args...>`** — 以 `-agentpath` 启动 JVM（携带 `-p/--plugin` 时补丁目录可选）。
- **`mocha plugin <DLL|DIR>`** — 离线检查插件描述符。
- **`mocha init <DIR> [--id <ID>]`** — 初始化最小插件项目骨架。

---

## 快速开始

```powershell
# 构建 CLI 与 JVMTI Agent
cargo build -p mocha-cli -p mocha-agent

# A) 一键打包独立的 NeoForge 混编模组（单文件自解压 JAR）
.\target\debug\mocha.exe pack examples\neoforge-mod

# B) 或检查本机 JDK 环境并探测运行中的 JVM
.\target\debug\mocha.exe doctor
.\target\debug\mocha.exe sniff
```

---

## 文档导航

- [从 Git 安装与引入依赖](docs/installation.md) — 安装 `mocha` CLI、通过 Git 引入 `mocha-jvm` / `mocha-plugin-sdk` / `mocha-bytecode`（含 `[patch.crates-io]` 配置）与首个项目快速上手
- [独立混编指南（`mocha-jvm`）](docs/jvm/README.md) — 5 步教程：`mocha_jvm::export!()`、`mocha pack`、`#[mocha_annotation]`、`extends`/`implements`、与 `.java` 双向混编及离线 AOT 注入
- [插件开发指南（`mocha-plugin-sdk`）](docs/plugin/README.md) — 5 步教程：`mocha-agent` 插件、`Engine`、`Module` 与 `plugins/mixin`
- [NeoForge 混编模组示例](examples/neoforge-mod/README.md) — 零 `javac` 的 NeoForge 1.21+ 完整示例
- [Getting Started](docs/getting-started.md) — 构建、CLI 命令、探测 JVM、Launch 与 Attach
- [Architecture](docs/architecture.md) — Workspace 分层、Agent DAG、执行链路与版本契约
- [Patch Packages 指南](docs/patch/README.md) — 3 步指南：`mocha.patch/v1`、`.chocolate` 说明、`PatchBuilder` 程序化生成与 `native` 字节码 DSL
- [Java 绑定生成（`mocha bindgen`）](docs/bindgen.md) — 从一个或多个 `.jar` / `.class` 生成无过程宏开销的强类型 Rust 绑定与独立 binding crate
- [Cookbook 实用配方](docs/cookbook/README.md) — Access Widening、`QueryClient` / `RuntimeClient` 与 `plugins/mixin` 专题用法
- [Plugins & Host ABI](docs/plugins.md) — 插件加载、C ABI v1 与内置 `mocha/query` / `mocha/runtime` 模块
- [Backends](docs/backends.md) — JVM 探测、Native Agent、栈映射重算与 JDWP
- Crate 说明：[`mocha-jvm`](crates/mocha-jvm/README.md) | [`mocha-plugin-sdk`](crates/mocha-plugin-sdk/README.md)
