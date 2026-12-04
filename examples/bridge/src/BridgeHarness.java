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
    }
}
