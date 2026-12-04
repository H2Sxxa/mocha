public final class BridgeAttachHarness {
    private BridgeAttachHarness() {
    }

    public static void main(String[] args) throws Exception {
        System.out.println("ready");
        System.out.flush();
        Thread.sleep(8000);

        Class<?> bridge = Class.forName("mocha.generated.Bridge");
        System.out.println(bridge.getMethod("hello").invoke(null));
        System.out.println(bridge.getMethod("add", int.class, int.class).invoke(null, 20, 22));
        System.out.println(
            bridge.getMethod("echo", String.class).invoke(null, "attach"));
        System.out.println(
            bridge.getMethod("context_echo", String.class).invoke(null, "attach"));
    }
}
