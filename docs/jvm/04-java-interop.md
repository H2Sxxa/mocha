# Step 4: Mixing Rust with Existing `.java` Sources

You don't have to write your entire JVM project in Rust. The most practical
workflow for large apps or mods is **two-way hybrid development**: keep complex
object-oriented code, UI, or framework glue in normal `.java` (or Kotlin) files,
and use `mocha-jvm` for performance-critical Rust logic, off-heap `#[mocha_shared]`
state, and zero-JNI bytecode helpers.

## 1. Calling Rust (`mocha-jvm`) from `.java`

`mocha pack` produces a standard `.jar` containing real `.class` files for every
`#[mocha_native]`, `#[mocha_shared]`, `#[mocha_class]`, and
`#[mocha_fn]` item—plus the bundled native binary and self-extracting
`NativeLoader`.

### Step A: Pack the Rust library

```sh
mocha pack rust-core --release -o libs/my-hybrid.jar
```

### Step B: Call it from normal `.java`

Compile and run with `my-hybrid.jar` on the classpath (full IDE autocomplete and
`javac` type checking work out of the box—no hand-written Java stubs, and no
`-Djava.library.path` needed when `bundle_native = true`):

```java
// src/main/java/com/app/Main.java
package com.app;

import demo.Bridge;
import demo.Config;
import demo.FastMath;

public class Main {
    public static void main(String[] args) {
        // 1. Calls #[mocha_native] — first call auto-extracts & loads the .dll/.so from the JAR
        System.out.println(Bridge.hello());

        // 2. Updates #[mocha_shared] off-heap memory (0 JNI, 0 GC)
        Config.set_enabled(true);
        Config.set_multiplier(3);

        // 3. Calls #[mocha_class] pure-JVM bytecode (0 JNI, JIT-inlined)
        System.out.println("result = " + FastMath.compute(42));
    }
}
```

```sh
javac -cp libs/my-hybrid.jar -d build/classes src/main/java/com/app/Main.java
java -cp "build/classes:libs/my-hybrid.jar" com.app.Main
```

*(On Windows, separate `-cp` entries with `;` instead of `:`.)*

---

## 2. Calling Your `.java` Classes from Rust

Rust does **not** need `.java` to be compiled first. Declare the Java class or
interface signature once with `#[mocha_bind]` and call it directly from
`#[mocha_fn]`, `#[mocha_class_impl]` methods, or `#[mocha_jvm_inject]` hooks:

```java
// src/main/java/com/app/Player.java
package com.app;

public class Player {
    public int health = 100;

    public String displayName() {
        return "Steve";
    }
}
```

```rust
// rust-core/src/lib.rs
use mocha_jvm::{
    JvmObject, NativeContext, NativeError, mocha_bind, mocha_class, mocha_class_impl,
    mocha_native,
};

mocha_jvm::export!();

#[mocha_bind("com/app/Player")]
pub trait JPlayer {
    #[java(field)]
    fn health(&self) -> i32;

    #[java(field = "health", setter)]
    fn set_health(&self, value: i32);

    #[java(name = "displayName")]
    fn display_name(&self) -> String;
}

// Zero-JNI bytecode calling your .java class's fields and methods directly:
#[mocha_class("demo/CombatHelper")]
pub struct CombatHelper;

#[mocha_class_impl]
impl CombatHelper {
    pub fn heal(player: JvmObject, amount: i32) {
        let hp: i32 = JPlayer::health(player) + amount;
        JPlayer::set_health(player, hp);
        mocha_jvm::java_println!(JPlayer::display_name(player));
    }
}

// Or inspect any .java object from native Rust via JNIEnv when needed:
#[mocha_native(class = "demo/Bridge")]
pub fn inspect_player(ctx: &mut NativeContext, player: JvmObject) -> Result<i32, NativeError> {
    let mut env = ctx.env()?;
    player.with_jobject(|obj| Ok(env.get_field(obj, "health", "I")?.i()?))
}
```

---

## 3. Gradle Integration (`build.gradle.kts`)

Wire `mocha pack` into Gradle so `./gradlew build` automatically rebuilds the
Rust library and bundles it alongside your `.java` sources:

```kotlin
val mochaJar = layout.buildDirectory.file("mocha/my-hybrid.jar")

val mochaPack by tasks.registering(Exec::class) {
    workingDir = file("rust-core")
    commandLine("mocha", "pack", "--release", "-o", mochaJar.get().asFile.absolutePath)
    outputs.file(mochaJar)
}

dependencies {
    implementation(files(mochaJar).builtBy(mochaPack))
}
```

For Minecraft / NeoForge / Fabric mods, you can embed `my-hybrid.jar` via
`jarJar` / `include` (or unpack its classes + `META-INF/natives/` into your mod
JAR with Shadow/Jar tasks).

---

## 4. Runtime Bytecode Weaving from a Java Loader (`IClassTransformer` / `-javaagent`)

If your `.java` project already runs inside a class-transforming loader
(LaunchWrapper `IClassTransformer`, ModLauncher, or a `-javaagent`
`ClassFileTransformer`), forward `byte[]` directly to Rust via `Vec<u8>` (`[B`):

```rust
// rust-core/src/lib.rs
use mocha_jvm::{NativeError, apply_inject_hooks_to_bytes, collect_all_inject_hooks, mocha_native};

#[mocha_native(class = "demo/TransformerBridge")]
pub fn transform(class_bytes: Vec<u8>) -> Result<Vec<u8>, NativeError> {
    let hooks = collect_all_inject_hooks();
    apply_inject_hooks_to_bytes(&class_bytes, &hooks)
        .map(|updated| updated.unwrap_or(class_bytes))
        .map_err(NativeError::runtime)
}
```

```java
// Inside your Java IClassTransformer / ClassFileTransformer:
@Override
public byte[] transform(String name, String transformedName, byte[] basicClass) {
    if (basicClass == null) return null;
    return demo.TransformerBridge.transform(basicClass);
}
```

> [!TIP]
> In LaunchWrapper / Forge CoreMods, call
> `Launch.classLoader.addTransformerExclusion("demo.")` and
> `addTransformerExclusion("mocha.generated.")` so the transformer does not
> recursively transform its own bridge or `NativeLoader` classes.

Next: [Step 5: Migrating to Mocha Agent](05-migrating-to-agent.md).
