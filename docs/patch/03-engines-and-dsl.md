# Step 3: Engine Stages & Built-in `native` Bytecode DSL

Stages in `mocha.json` run in ascending `order` sequence. When a `.class`
overlay is present, it is the input to the first matching stage; each stage
receives the previous stage's output bytes and returns either replacement bytes
or no change.

## 1. Plugin Engine Stages (Recommended)

### Rust `#[mocha_jvm_inject]` / `#[mocha_inject]`
```json
{ "id": "hooks", "order": 100, "engine": "my-hooks" }
```

### Pure-Java `plugins/mixin` (`mocha-mixin-plugin`)
```json
{ "id": "mixins", "order": 100, "engine": "mixin", "entry": "mixins.json" }
```

### External `plugins/asm` (`mocha-asm-plugin`)
Accepts the same JSON transform specification as the built-in `native` engine,
computing stack-map frames via ASM's `ClassWriter`:
```sh
cargo build -p mocha-asm-plugin
mocha -p target/debug/mocha_asm_plugin.dll apply <PID|keyword> path/to/asm-patch
```

---

## 2. Built-in `native` Engine (Zero-Build JSON Bytecode DSL)

When you want to apply a quick declarative hotfix without compiling any Rust or
Java plugin, point a `native` stage's `entry` at a JSON transform file:

```json
{
  "transforms": [
    {
      "class": "com.example.Service",
      "method": "value",
      "descriptor": "()I",
      "at": "head",
      "instructions": [
        { "op": "get-static", "owner": "java/lang/System", "name": "out", "descriptor": "Ljava/io/PrintStream;" },
        { "op": "ldc-string", "value": "Service.value() called" },
        { "op": "invoke-virtual", "owner": "java/io/PrintStream", "name": "println", "descriptor": "(Ljava/lang/String;)V" }
      ]
    }
  ]
}
```

### Transform Fields
- `class`: binary or internal class name (dots and slashes both accepted).
- `method`: method name.
- `descriptor`: optional JVM descriptor (empty matches every overload).
- `at`: insertion point (`"head"`, `"return"`, `{"invoke": {"owner", "name", "descriptor", "after": false}}`, or `{"index": 12, "after": false}`).
- `slice`: optional `[start, end]` half-open range over matching sites.
- `ordinal`: optional zero-based index applied after `slice`.
- `replace`: when `true`, replaces each selected site (`return`, `invoke`, `index` only; `head` and `after` sites are insertion-only).
- `instructions`: ordered instruction list.

### Supported Instructions
- **Control flow**: `label`, `branch` (`eq`, `ne`, `lt`, `ge`, `gt`, `le`, `icmp-eq`, `icmp-ne`, `icmp-lt`, `icmp-ge`, `icmp-gt`, `icmp-le`, `acmp-eq`, `acmp-ne`, `null`, `non-null`, `goto`). Labels are local to one inserted sequence.
- **Constants**: `ldc-string`, `ldc-int`, `ldc-long`, `ldc-float`, `ldc-double`.
- **Locals & arguments**: `load-args`, `load-arg`, `load-receiver` (`this`), `load-local`, `store-local`.
- **Calls & fields**: `invoke-static`, `invoke-virtual`, `invoke-interface`, `invoke-special`, `get-static`, `get-field`, `put-static`, `put-field`.
- **Objects & stack**: `new`, `new-array`, `check-cast`, `instance-of`, `pop`, `dup`, `return`, `return-int`, `return-long`, `return-float`, `return-double`, `return-object`.
- **Arithmetic / conversions (`raw`)**: whitelisted JVM opcodes such as `iadd`, `isub`, `imul`, `ladd`, `fadd`, `dadd`, `i2l`, `d2i`, `i2b`, `lcmp`, `fcmpl`, `dcmpg`.
- **`invoke-dynamic` & `lambda`**:
  - `invoke-dynamic`: emits an `invokedynamic` call site with `bootstrap` method handle and static arguments (`string`, `int`, `long`, `float`, `double`, `class`, `method-type`, `method-handle`).
  - `lambda`: emits `LambdaMetafactory.metafactory` using `implementation` (existing method handle — works in both Launch and Attach) or inline `body` (synthesizes a static helper method on the target class — **Launch / class-load time only**, since JVMTI `RetransformClasses` cannot add methods to already-loaded classes).

### Stack-Map Recomputation

The built-in `native` engine edits classfiles directly in Rust, relocating
branch targets, exception ranges, line/local-variable tables, and stack-map
offsets. Whenever an insertion introduces branches, local writes, or net stack
changes (or replaces an instruction), it recomputes `StackMapTable` for
classfile version 50+ using `ristretto_classfile` and the superclass/interface
hierarchy observed by `mocha/query`.
