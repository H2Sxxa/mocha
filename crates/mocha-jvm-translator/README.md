# `mocha-jvm-translator`

Standalone, extensible Rust-to-JVM bytecode translator powering `#[mocha_class]` and `#[mocha_fn]` in `mocha-jvm-macros`.

## Architecture

1. **Lowering (`lower`)**: converts `syn::Stmt` / `syn::Expr` into Core HIR (`HirStmt` / `HirExpr`) through a pluggable `SyntaxRegistry` (`StmtRule` / `ExprRule`).
2. **Type Checking (`typecheck`)**: bidirectional type resolution, local slot allocation, literal typing (including `> i32::MAX` unsuffixed `i64` literals and negative bounds), and automatic `checkcast` insertion.
3. **Codegen (`codegen`)**: pure emission from Typed IR to `mocha_bytecode::CodeBuilder` tokens.

## Extending Syntax

Downstream proc-macro crates can register custom syntax rules without modifying `mocha`:

```rust
let mut registry = mocha_jvm_translator::SyntaxRegistry::standard();
registry.extend_expr_rules(vec![Box::new(MyCustomExprRule)]);
mocha_jvm_translator::expand_jvm_class_with_registry(args, module, &registry)
```

See [docs/jvm/06-extensible-translator.md](../../docs/jvm/06-extensible-translator.md) and [tests/extensible_rules.rs](tests/extensible_rules.rs) for full examples.
