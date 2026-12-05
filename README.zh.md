# Mocha

[English](README.md) | 简体中文

**基于 Rust 的通用 JVM 热补丁与混合织入工具链，原生支持 JDK 8–25。**

Mocha 能够自动发现运行中的 JVM，在启动期或运行时热注入版本化补丁包，并提供从 **零 JNI 纯 JVM 字节码** 到 **安全 Rust 原生桥接** 的三层混合织入模型——全程不污染目标 JVM 的 classpath。

---

## 为什么选择 Mocha

传统的 JVM 插桩与热修改往往陷入两难：要么往目标应用塞入一整套臃肿的 Java 侧框架（ASM / Mixin / Guava 等 jar，易与宿主冲突且仅支持启动期），要么手写脆弱的 C/C++ JVMTI 与裸 JNI 样板代码。

Mocha 用一套 Rust 驱动的原生运行时同时解决这两个问题：

- **零 Classpath 污染**：字节码解析、`StackMapTable` 重算与织入全部在原生 JVMTI Agent 与 `cdylib` 插件内完成，不向目标 JVM 注入任何第三方 jar。
- **同时支持 Launch 与运行时 Attach**：既支持启动期 `-agentpath` 注入（也支持无补丁包的纯插件启动），也支持通过 JVMTI `RetransformClasses` 直接热挂载到运行中的 JVM，覆盖 Windows / Linux / macOS 上的 **JDK 8、17、21、25**。
- **三层混合开发模型**：按钩子场景自由选择性能模型——热路径用零 JNI 字节码（HotSpot C2 JIT 直接内联），冷路径用内联 `native!(...)` 或安全 Rust 桥接，高频状态共享用 `#[mocha_shared]` 无锁堆外内存。
- **动态原生桥接类合成**：在 Rust 里注册 `#[mocha_native]` 后，Mocha 会在运行时自动于内存中合成并绑定对应的 Java 桥接类，无需手写 Java stub 或离线 `.chocolate` 文件。
- **脱离 Agent 的独立模式（`mocha-jvm`）**：无需 `mocha-agent`，即可直接用整套 Rust ↔ JVM 语法（`#[mocha_native]`、`#[mocha_shared]`、`#[mocha_jvm_class]`、`#[mocha_jvm_inject]`、`native!(...)`）配合 `mocha_jni_onload!` 与 `JvmJarBuilder` 生成标准 `.jar` + `.dll/.so`，或构建期离线改写已有 `.jar`。详见 [`crates/mocha-jvm/README.md`](crates/mocha-jvm/README.md)。
- **可复现、幂等的补丁包**：所有补丁包按内容计算确定性 SHA-256 哈希；重复应用相同补丁时自动检测并复用（也支持 `-f/--force` 强制重打）。

---

## 三层混合织入能力

### 1. 零 JNI：Rust 编译期直出 JVM 字节码（`#[mocha_jvm]`、`#[mocha_jvm_class]`、`#[mocha_jvm_inject]`）

直接用标准 Rust 编写控制流、算术运算、`println!`、`#[mocha_java]` 绑定与 `#[mocha_shared]` 读取，在编译期翻译为经过校验的纯 JVM 字节码（**运行时 0 JNI**，由 HotSpot C2 JIT 原生内联）；冷分支可直接用 `native!(...)` 切回 Rust：

```rust
use mocha_plugin_sdk::{mocha_jvm_class, mocha_jvm_inject};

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

#[mocha_jvm_inject(
    class = "com/example/Combat",
    method = "applyDamage",
    descriptor = "(I)I",
    at = "head",
)]
fn guard_damage(damage: i32) -> i32 {
    if damage > 1000 {
        native!({ eprintln!("[Rust] anomaly detected"); });
        let blocked: bool = native!(|damage| -> bool { damage > 5000 });
        if blocked {
            return 0;
        }
    }
    damage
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

### 3. 安全 Rust 原生处理器（`#[mocha_native]`、`#[mocha_inject]`、`#[mocha_shared]`）

需要调用 Rust 生态库、系统 API 或执行原生重计算时，`mocha-plugin-sdk` 自动推导 JVM 方法描述符、生成带 panic 隔离的 `extern "system"` JNI thunk、将 `Result::Err` 转为 Java 异常、通过 `this: JvmObject` 透传实例引用，并由 Agent 在运行时自动合成桥接类：

```rust
use mocha_plugin_sdk::{
    JvmObject, NativeContext, NativeError, PluginContext,
    mocha_inject, mocha_native, mocha_plugin, register_injects, register_natives,
};

#[mocha_plugin(id = "acme.bridge", engines = ["acme-hooks"])]
fn init(context: &PluginContext<'_>) -> Result<(), NativeError> {
    register_natives!(context, hello, add)?;
    register_injects!(context, "acme-hooks", on_tick)?;
    Ok(())
}

#[mocha_native]
fn hello() -> String { "hello from rust".to_string() }

#[mocha_native]
fn add(left: i32, right: i32) -> i32 { left + right }

#[mocha_inject(class = "com/example/Entity", method = "tick", descriptor = "(F)V", at = "head")]
fn on_tick(ctx: &mut NativeContext, this: JvmObject, delta: f32) -> Result<(), NativeError> {
    let mut env = ctx.env()?;
    this.with_jobject(|obj| {
        let hp = env.get_field(obj, "health", "F")?.f()?;
        eprintln!("entity hp={hp}, delta={delta}");
        Ok(())
    })
}
```

---

## CLI 与核心能力

- **`mocha doctor`** — 一键诊断本机 `java` / `jps` / `jcmd`、`mocha_agent` 动态库与 `MOCHA_PLUGINS` 配置。
- **`mocha sniff [FILTER]`** — 探测运行中 JVM（支持关键词过滤、`--pid` 与 `--json`），展示 Java 版本、JDWP/JMX、Attach/JVMTI 能力与 Mocha 激活状态。
- **`mocha check <PATCH>`** — 校验 `mocha.json`、类覆盖与阶段顺序，输出确定性 SHA-256 哈希。
- **`mocha apply <PID|keyword> <PATCH> [-f]`** — 按 PID 或主类关键词热挂载到运行中 JVM，支持幂等复用与 `-f/--force` 强制重打。
- **`mocha launch [PATCH] -- <java-args...>`** — 以 `-agentpath` 启动 JVM（携带 `-p/--plugin` 时补丁目录可选）。
- **`mocha plugin <DLL|DIR>`** — 无需启动 JVM，离线检查插件描述符（`id`、`abi`、`engines`、`modules`、`requires`）。
- **`mocha init <DIR> [--id <ID>]`** — 快速生成最小可编译的 `cdylib` 插件骨架。
- **内置宿主模块**：`mocha/query`（有界 JVMTI 类/成员元数据索引）与 `mocha/runtime`（Agent 状态、进程信息、JVM 属性与环境变量）。

---

## 快速开始

```powershell
# 1. 构建 CLI、JVMTI Agent 与插件模板
$env:MOCHA_PLUGIN_TEMPLATE_OUT = '.\target\plugin-template-package'
cargo build -p mocha-cli -p mocha-agent -p mocha-plugin-template

# 2. 诊断本机环境并离线检查构建出的插件
.\target\debug\mocha.exe doctor
.\target\debug\mocha.exe plugin .\target\debug\mocha_plugin_template.dll

# 3. 校验补丁包并启动目标 JVM
.\target\debug\mocha.exe check .\target\plugin-template-package\patch
.\target\debug\mocha.exe -p .\target\debug\mocha_plugin_template.dll `
  launch .\target\plugin-template-package\patch -- `
  -cp .\target\plugin-template-package\sample\classes mocha.template.Harness
```

也可以直接初始化一个新的插件项目：

```powershell
mocha init my-plugin --id acme.my-plugin
```

---

## Attach 能力边界

运行时 `attach` 通过 JVMTI `RetransformClasses` 作用于已经加载的类，因此支持替换方法体但不能修改已加载类的 schema。

**Launch 与 Attach 均支持：**
- 方法体织入（`head`、`return`、`invoke`、`after-invoke`、`index`、`replace`、`overwrite`），自动重定位分支/异常表/调试表并按需重算 `StackMapTable`。
- `plugins/mixin`（`@Inject`、`@Redirect`、`@ModifyReturnValue`、`@Overwrite`），辅助类自动定义到目标 `ClassLoader`。
- `#[mocha_jvm]`、`#[mocha_jvm_class]`、`#[mocha_jvm_inject]`（含内联 `native!(...)`）、`#[mocha_native]`、`#[mocha_inject]`、`#[mocha_shared]` 以及运行时动态合成桥接类。
- `provision` 阶段通过 `DefineClass` 定义新辅助类。
- 指向已有 `implementation` 方法句柄的 `invoke-dynamic` 与 `lambda`。

**仅限 Launch / 类加载期支持：**
- 对已加载类做 schema 变更（增删字段/方法、修改方法描述符、继承关系或接口）。
- 内联 `lambda` `body`（会在目标类上生成合成方法；Attach 场景请改用 `implementation` 或独立辅助类）。

---

## 文档导航

- [独立混编指南（`mocha-jvm`）](docs/jvm/README.md) — 4 步教程：脱离 `mocha-agent` 生成 `.jar` + `JNI_OnLoad`、零 JNI 混编与离线 AOT 注入
- [`mocha-jvm` README](crates/mocha-jvm/README.md) & [`mocha-plugin-sdk` README](crates/mocha-plugin-sdk/README.md)
- [Getting Started](docs/getting-started.md) — 构建、CLI 命令、探测 JVM、Launch 与 Attach
- [Plugin Authoring Guide](docs/plugin/README.md) — 5 步插件开发指南（`#[mocha_native]`、`#[mocha_inject]`、`#[mocha_jvm_inject]`、`native!`、`#[mocha_shared]`、`Engine`、`Module`、`plugins/mixin`）
- [Architecture](docs/architecture.md) — Workspace 分层、Agent DAG、执行链路与版本契约
- [Patch Packages](docs/patch-packages.md) — `mocha.patch/v1` 清单、`provision` 阶段与字节码指令 DSL
- [Plugins & Host ABI](docs/plugins.md) — 插件加载、C ABI v1 与内置 `mocha/query` / `mocha/runtime` 模块
- [Backends](docs/backends.md) — JVM 探测、Native Agent、栈映射重算与 JDWP
