import java.lang.reflect.InvocationTargetException;

public final class BridgeHarness {
    private BridgeHarness() {
    }

    public static void main(String[] args) throws Exception {
        Class<?> bridge = Class.forName("mocha.generated.Bridge");

        Object hello = bridge.getMethod("hello").invoke(null);
        if (!"hello from rust".equals(hello)) {
            throw new IllegalStateException("unexpected hello: " + hello);
        }
        System.out.println(hello);

        Object sum = bridge.getMethod("add", int.class, int.class).invoke(null, 20, 22);
        if (!Integer.valueOf(42).equals(sum)) {
            throw new IllegalStateException("unexpected add result: " + sum);
        }
        System.out.println(sum);

        Object echoed = bridge.getMethod("echo", String.class).invoke(null, "mocha");
        if (!"rust:mocha".equals(echoed)) {
            throw new IllegalStateException("unexpected echo: " + echoed);
        }
        System.out.println(echoed);

        Object contextual = bridge.getMethod("context_echo", String.class).invoke(null, "mocha");
        if (!"context:mocha".equals(contextual)) {
            throw new IllegalStateException("unexpected context echo: " + contextual);
        }
        System.out.println(contextual);

        InvocationTargetException failure = expectFailure(bridge, "fail");
        if (!(failure.getCause() instanceof IllegalArgumentException)
            || !"expected failure".equals(failure.getCause().getMessage())) {
            throw new IllegalStateException("unexpected fail result", failure);
        }
        System.out.println("fail: " + failure.getCause());

        InvocationTargetException panic = expectFailure(bridge, "boom");
        if (!(panic.getCause() instanceof RuntimeException)
            || !panic.getCause().getMessage().contains("boom from rust")) {
            throw new IllegalStateException("unexpected panic result", panic);
        }
        System.out.println("panic: " + panic.getCause().getMessage());
    }

    private static InvocationTargetException expectFailure(Class<?> bridge, String method)
        throws Exception {
        try {
            bridge.getMethod(method).invoke(null);
        } catch (InvocationTargetException error) {
            return error;
        }
        throw new IllegalStateException(method + " did not throw");
    }
}
