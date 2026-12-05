# Mocha Cookbook

Focused, self-contained recipes for specific Mocha capabilities across both
`mocha-jvm` and `mocha-plugin-sdk`.

## Recipes

- [Access Widening & Field Bindings (`#[mocha_java]`)](access-widening.md) — widen `private`/`final` classes, methods, and fields (`accessible`, `extendable`, `mutable`) and generate zero-JNI field getters/setters.
- [Typed Host Queries (`QueryClient` & `RuntimeClient`)](query-and-runtime.md) — inspect live JVM classes, members, agent state, OS process info, and JVM system properties without hand-writing JSON.
- [Pure-Java Mixin Engine (`plugins/mixin`)](java-mixin.md) — author `@Mixin`, `@Inject`, `@Redirect`, `@ModifyReturnValue`, and `@Overwrite` in standard Java with `mixins.json` and zero classpath pollution.
