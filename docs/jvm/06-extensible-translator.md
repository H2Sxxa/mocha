# Step 6: Extending the `#[mocha_class]` Bytecode Translator (`mocha-jvm-translator`)

The Rust-to-JVM bytecode compiler behind `#[mocha_class]` and `#[mocha_fn]` lives in the standalone library crate **`mocha-jvm-translator`**. Downstream crates can use it to add custom native Rust syntax rules without waiting for upstream macro releases.

## 1. Three-Stage Pipeline

```text
Rust AST (syn::Stmt / syn::Expr)
   │
   ▼  Stage 1: Lowerer + SyntaxRegistry (pluggable StmtRule / ExprRule)
Core HIR (HirStmt / HirExpr — small, desugared AST with Spans)
   │
   ▼  Stage 2: TypeChecker (bidirectional type resolution & normalization)
Typed IR (TirStmt / TirExpr — resolved types, slots, casts, pop/pop2)
   │
   ▼  Stage 3: Codegen (pure CodeBuilder token emitter)
TokenStream (mocha_bytecode::CodeBuilder calls)
```

Because high-level syntax desugars into the small Core HIR in Stage 1, adding a new syntax construct requires neither modifying type checking nor emitting raw JVM instructions manually.

## 2. Built-in Language Features

Out of the box (`SyntaxRegistry::standard()`), `#[mocha_class]` / `#[mocha_fn]` supports:

- **Short-circuit booleans & comparisons**: `&&`, `||`, `!`, `==`, `!=`, `<`, `<=`, `>`, `>=`, `== null` / `!= null`, and reference equality (`ACmpEq` / `ACmpNe`), both in control-flow conditions and value expressions (`let ok: bool = a > 0 && b < 10;`).
- **Type-directed & large unsuffixed integer literals**: unsuffixed integers automatically adapt to `i64` contexts (`let x: i64 = 0;`, `x + 1`), fall back to `i64` (`ldc2_w`) when exceeding `i32::MAX` (`3_000_000_000`, `0x1_0000_0000`), and fold negative boundary literals directly (`-2147483648` as `i32::MIN`, `-9223372036854775808` as `i64::MIN`).
- **Loops & control flow**: `if` / `else if` / `else` (statements and value expressions), `while`, `loop`, `for i in start..end` / `start..=end`, `break`, `continue`, `return`, and compound assignments (`+=`, `-=`, `*=`, `/=`, `%=`) on locals and fields.
- **Inline `jvm!` escape hatch**: emit raw `mocha_bytecode::CodeBuilder` calls directly when you need a JVM instruction not yet mapped to Rust syntax:
  ```rust
  // Statement form (void)
  jvm!(|code| {
      code.raw(mocha_bytecode::Instruction::Nop);
  });

  // Expression form (declares stack return type)
  let extra = jvm!(|code| -> i32 {
      code.int(7);
  });
  ```

## 3. Extending Native Rust Syntax in a Downstream Crate

In Rust, proc-macro crates are compiled before their callers, so a downstream crate cannot pass trait objects directly into `#[mocha_class]`. Instead, create a thin downstream proc-macro crate that depends on `mocha-jvm-translator`, register your own `StmtRule` / `ExprRule` implementations on `SyntaxRegistry`, and delegate to `expand_jvm_class_with_registry` (or `expand_jvm_fn_with_registry`).

### Example: Adding a custom `match` expression rule

```toml
# my-mocha-macros/Cargo.toml
[lib]
proc-macro = true

[dependencies]
mocha-jvm-translator = "0.1"
syn = { version = "2", features = ["full"] }
```

```rust
use proc_macro::TokenStream;
use mocha_jvm_translator::{
    CmpOp, ExprRule, HirExpr, HirExprKind, IntSign, JvmClassArgs, Lowerer, SyntaxRegistry,
    expand_jvm_class_with_registry,
};
use syn::{Expr, ItemMod, Pat, parse_macro_input, spanned::Spanned};

struct SimpleIntMatchRule;

impl ExprRule for SimpleIntMatchRule {
    fn try_lower(&self, lowerer: &Lowerer<'_>, expr: &Expr) -> Option<syn::Result<HirExpr>> {
        let Expr::Match(expr_match) = expr else {
            return None;
        };
        Some(lower_match(lowerer, expr_match))
    }
}

fn lower_match(lowerer: &Lowerer<'_>, expr_match: &syn::ExprMatch) -> syn::Result<HirExpr> {
    // Desugar `match x { 0 => 100, 1 => 200, _ => -1 }` into nested `HirExprKind::IfExpr`.
    // See `crates/mocha-jvm-translator/tests/extensible_rules.rs` for the full implementation.
    let _ = (lowerer, expr_match);
    todo!()
}

#[proc_macro_attribute]
pub fn my_mocha_class(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attr as JvmClassArgs);
    let module = parse_macro_input!(item as ItemMod);

    let mut registry = SyntaxRegistry::standard();
    registry.push_expr_rule(Box::new(SimpleIntMatchRule));

    expand_jvm_class_with_registry(args, module, &registry)
        .unwrap_or_else(|err| err.to_compile_error())
        .into()
}
```

### Rule Priority on `SyntaxRegistry`

| Method | Behavior |
| --- | --- |
| `SyntaxRegistry::standard()` | Includes built-in rules (`for` range, `loop`, `if` value expr, `jvm!`). |
| `SyntaxRegistry::empty()` | Starts with no pluggable rules (core lowering only). |
| `push_stmt_rule` / `push_expr_rule` | Appends a rule after existing rules, before core lowering fallback. |
| `prepend_stmt_rule` / `prepend_expr_rule` | Inserts at highest priority, allowing overrides of built-in rules. |
| `extend_stmt_rules` / `extend_expr_rules` | Appends a batch of rules (e.g. `vec![Box::new(RuleA), Box::new(RuleB)]`). |
