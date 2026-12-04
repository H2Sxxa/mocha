package mocha.mixin;

import java.lang.annotation.ElementType;
import java.lang.annotation.Retention;
import java.lang.annotation.RetentionPolicy;
import java.lang.annotation.Target;

/** Replaces a matching invocation site inside the target method with the mixin method. */
@Retention(RetentionPolicy.RUNTIME)
@Target(ElementType.METHOD)
public @interface Redirect {
    String method();
    String descriptor() default "";
    String targetOwner() default "";
    String targetName();
    String targetDescriptor() default "";
}
