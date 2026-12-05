# Pure-Java Mixin Engine (`plugins/mixin`)

Use `plugins/mixin` when you prefer writing hot-path hooks in standard Java
while letting Mocha weave them natively in Rust (zero classpath pollution,
Launch and Attach compatible).

## 1. Author a Mixin Class in Java

Compile against the annotations in `plugins/mixin/java/mocha/mixin/`
(`@Mixin`, `@Inject`, `@Redirect`, `@ModifyReturnValue`, `@Overwrite`):

```java
import mocha.mixin.*;

@Mixin("com/example/Counter")
public final class CounterMixin {
    // Instance methods receive `this` automatically when declaring target_params + 1 args:
    @Inject(method = "add", descriptor = "(I)I", at = "head")
    public static void beforeAdd(Object self, int delta) {
        System.out.println("adding " + delta);
    }

    @ModifyReturnValue(method = "label", descriptor = "()Ljava/lang/String;")
    public static String decorate(String original) {
        return "[patched] " + original;
    }

    @Redirect(
        method = "compute",
        descriptor = "()I",
        targetOwner = "java/lang/Math",
        targetName = "max",
        targetDescriptor = "(II)I"
    )
    public static int replaceMax(int a, int b) {
        return a + b;
    }

    @Overwrite(method = "version", descriptor = "()I")
    public static int version() {
        return 2;
    }
}
```

## 2. Configure `mixins.json` and `mocha.json`

Place the compiled mixin `.class` bytes in your patch directory with a
non-`.class` suffix (such as `.mixin`) so Mocha does not index it as a class
overlay:

```json
// mixins.json
{
  "mixins": [
    "mixins/CounterMixin.mixin"
  ]
}
```

```json
// mocha.json
{
  "schema": "mocha.patch/v1",
  "id": "counter-mixin",
  "stages": [
    {
      "id": "mixin",
      "order": 100,
      "engine": "mixin",
      "entry": "mixins.json"
    }
  ]
}
```

## 3. Run with `mocha-mixin-plugin`

```sh
cargo build -p mocha-mixin-plugin
mocha -p target/debug/mocha_mixin_plugin.dll apply <PID|keyword> path/to/counter-mixin
```
