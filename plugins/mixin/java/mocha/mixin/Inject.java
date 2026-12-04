package mocha.mixin;

import java.lang.annotation.ElementType;
import java.lang.annotation.Retention;
import java.lang.annotation.RetentionPolicy;
import java.lang.annotation.Target;

/** Injects a static mixin hook at `head`, `return`, `invoke`, or `after-invoke`. */
@Retention(RetentionPolicy.RUNTIME)
@Target(ElementType.METHOD)
public @interface Inject {
    String method();
    String descriptor() default "";
    String at() default "head";
    String targetOwner() default "";
    String targetName() default "";
    String targetDescriptor() default "";
}
