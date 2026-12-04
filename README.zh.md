# Mocha

[English](README.md) | 简体中文

**基于 Rust 的通用 JVM 热补丁与混合织入工具链，原生支持 JDK 8–25。**

Mocha 能够自动发现运行中的 JVM，在启动期或运行时热注入版本化补丁包，并提供从 **零 JNI 纯 JVM 字节码** 到 **安全 Rust 原生桥接** 的三层混合织入模型——全程不污染目标 JVM 的 classpath。

---

## 为什么选择 Mocha

传统的 JVM 插桩与热修改往往陷入两难：要么往目标应用塞入一整套臃肿的 Java 侧框架（ASM / Mixin / Guava 等 jar，易与宿主冲突且仅支持启动期），要么手写脆弱的 C/C++ JVMTI 与裸 JNI 样板代码。

Mocha 用一套 Rust 驱动的原生运行时同时解决这两个问题：

- **零 Classpath 污染**：字节码解析、栈映射（`StackMapTable`）重算与织入全部在原生 JVMTI Agent 与 `cdylib` 插件内完成，不向目标 JVM 注入任何第三方 jar。
- **同时支持 Launch 与运行时 Attach**：既支持启动期 `-agentpath` 注入，也支持通过 JVMTI `RetransformClasses` 直接热挂载到运行中的 JVM，覆盖 Windows / Linux / macOS 上的 **JDK 8、17、21、25**。
- **三层混合开发模型**：按每个钩子的性能与场景自由选择——热路径用零 JNI（HotSpot C2 JIT 直接内联），需要原生能力时用安全 Rust 桥接。
- **动态原生桥接类合成**：在 Rust 里注册 `#[mocha_native]` 后，Mocha 会在运行时自动于内存中合成并绑定对应的 Java 桥接类，无需手写 Java stub 或离线 `.chocolate` 文件。
- **可复现、幂等的补丁包**：所有补丁包按内容计算确定性 SHA-256 哈希；重复应用相同补丁时自动检测并复用，不会二次织入。

---

## 三层混合织入能力

### 1. 零 JNI：Rust 编译期直出 JVM 字节码（`#[mocha_jvm]`、`#[mocha_jvm_class]`、`#[mocha_inject(..., jvm = true)]`）

直接用标准 Rust 编写控制流、算术运算、`println!` 与 Java 成员调用，在编译期翻译为经过校验的纯 JVM 字节码（**运行时 0 JNI**，由 HotSpot JIT 原生内联）：

```rust
use mocha_plugin_sdk::{mocha_inject, mocha_jvm_class};

#[mocha_jvm_class("acme/generated/MathHelper")]
mod math {
    pub fn double(x: i32) -> i32 { x * 2 }

    pub fn sum_doubled(n: i32) -> i32 {
        let mut acc = 0;
        let mut i = 0;
        while i < n {
            acc += double(i);
            i += 1;
        }
        acc
    }
}

#[mocha_inject(
    class = "com/example/Service",
    method = "answer",
    descriptor = "()I",
    at = "overwrite",
    jvm = true,
)]
fn fast_answer() -> i32 {
    42
}
```

### 2. 零 JNI：纯 Java Mixin 引擎（`plugins/mixin`）

用纯 Java 注解编写 `@Mixin`、`@Inject`、`@Redirect`、`@ModifyReturnValue` 与 `@Overwrite`——由 Rust 在原生侧解析并织入，辅助类直接定义到目标类所属的 `ClassLoader`，自动支持实例方法 `this` 透传，且 **Launch 与 Attach 均完整支持**：

```java
@Mixin("com/example/Counter")
public final class CounterMixin {
    @Inject(method = "add", descriptor = "(I)I", at = "head")
    public static void beforeAdd(Counter self, int delta) {
        System.out.println("adding " + delta + " to " + self.value);
    }

    @ModifyReturnValue(method = "label", descriptor = "()Ljava/lang/String;")
    public static String decorate(String original) {
        return "[patched] " + original;
    }
}
```

### 3. 安全 Rust 原生处理器（`#[mocha_native]`、`#[mocha_inject]`）

需要调用 Rust 生态库、系统 API 或执行原生重计算时，`mocha-plugin-sdk` 自动推导 JVM 方法描述符、生成带 panic 隔离的 `extern "system"` JNI thunk、将 `Result::Err` 转为 Java 异常，并由 Agent 在运行时自动合成桥接类：

```rust
use mocha_plugin_sdk::{NativeError, PluginContext, mocha_native, mocha_plugin, register_natives};

#[mocha_plugin(id = "acme.bridge")]
fn init(context: &PluginContext<'_>) -> Result<(), NativeError> {
    register_natives!(context, hello, add)?;
    Ok(())
}

#[mocha_native(class = "acme/generated/Bridge")]
fn hello() -> String { "hello from rust".to_string() }

#[mocha_native(class = "acme/generated/Bridge")]
fn add(left: i32, right: i32) -> i32 { left + right }
```

---

## 核心特性

- **运行中 JVM 探测（`mocha sniff`）**：枚举本机 Java 进程，自动解析 JDK 工具链，输出 Java 版本、JDWP/JMX 端点、Attach/JVMTI 能力、当前激活的 Mocha Agent 状态与可用后端。
- **持久化多阶段转换管线**：按顺序组合类覆盖（overlay）、内置 native 字节码引擎以及外部 `cdylib` 引擎插件（含 `plugins/mixin` 与 `plugins/asm`）。
- **可扩展插件宿主（`Engine` & `Module`）**：`mocha-plugin-sdk` 提供安全的 trait 抽象、panic 隔离、RAII 宿主返回值释放守卫，以及内置类元数据查询模块 `mocha/query`。
- **显式版本化契约**：补丁清单（`mocha.patch/v1`）、控制通道（`mocha-control/v1`）与插件 C ABI（`ABI_VERSION = 1`）各自独立版本化并冻结演进。
- **开箱即用的插件模板**：`examples/plugin-template` 完整演示 `#[mocha_native]`、`#[mocha_jvm]`、`Engine`、`Module` 与 `PluginPackageBuilder`。

---

## 快速开始

```powershell
# 构建 CLI、JVMTI Agent 与插件模板
$env:MOCHA_PLUGIN_TEMPLATE_OUT = '.\target\plugin-template-package'
cargo build -p mocha-cli -p mocha-agent -p mocha-plugin-template

# 校验生成的补丁包
.\target\debug\mocha.exe check .\target\plugin-template-package\patch

# 启动目标 JVM 并挂载 Agent 与插件
.\target\debug\mocha.exe `
  --agent-lib .\target\debug\mocha_agent.dll `
  --plugin .\target\debug\mocha_plugin_template.dll `
  launch --patch .\target\plugin-template-package\patch -- `
  -cp .\target\plugin-template-package\sample\classes mocha.template.Harness
```

---

## Attach 能力边界

运行时 `attach` 通过 JVMTI `RetransformClasses` 作用于已经加载的类，因此支持替换方法体但不能修改已加载类的 schema。

**Launch 与 Attach 均支持：**
- 方法体织入（`head`、`return`、`invoke`、`after-invoke`、`index`、`replace`、`overwrite`），自动重定位分支/异常表/调试表并按需重算 `StackMapTable`。
- `plugins/mixin`（`@Inject`、`@Redirect`、`@ModifyReturnValue`、`@Overwrite`），辅助类自动定义到目标 `ClassLoader`。
- `#[mocha_jvm]`、`#[mocha_jvm_class]`、`#[mocha_native]`、`#[mocha_inject]` 以及运行时动态合成桥接类。
- `provision` 阶段通过 `DefineClass` 定义新辅助类。
- 指向已有 `implementation` 方法句柄的 `invoke-dynamic` 与 `lambda`。

**仅限 Launch / 类加载期支持：**
- 对已加载类做 schema 变更（增删字段/方法、修改方法描述符、继承关系或接口）。
- 内联 `lambda` `body`（会在目标类上生成合成方法；Attach 场景请改用 `implementation` 或独立辅助类）。

完整后端矩阵见 [Backends](docs/backends.md)，指令 DSL 参考见 [Patch Packages](docs/patch-packages.md)。

---

## 文档导航

- [Getting Started](docs/getting-started.md) — 构建、探测 JVM、Launch 与 Attach
- [Plugin Authoring Guide](docs/plugin/README.md) — 5 步插件开发指南（`#[mocha_native]`、`#[mocha_inject]`、`#[mocha_jvm]`、`Engine`、`Module` 与 `plugins/mixin`）
- [Architecture](docs/architecture.md) — Workspace 分层与执行链路
- [Patch Packages](docs/patch-packages.md) — 清单 schema 与字节码指令 DSL
- [Plugins](docs/plugins.md) — 插件 ABI、Host API 与内置 `mocha/query` 模块
- [Provisioning](docs/provisioning.md) — 运行时类生成与原生绑定
- [Versioning](docs/versioning.md) — 协议与 ABI 版本策略
