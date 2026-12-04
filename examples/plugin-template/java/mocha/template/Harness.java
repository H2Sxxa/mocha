package mocha.template;

public final class Harness {
    private Harness() {
    }

    public static void main(String[] args) throws Exception {
        Class.forName("mocha.template.Host");
        if (args.length > 0) {
            System.out.println("ready");
            Thread.sleep(Long.parseLong(args[0]));
        }

        System.out.println("message=" + Host.message());
        System.out.println("hello=" + mocha.generated.TemplateBridge.hello());
        System.out.println("add=" + mocha.generated.TemplateBridge.add(20, 22));
        System.out.println("echo=" + mocha.generated.TemplateBridge.echo("mocha"));
        System.out.println("version=" + mocha.generated.TemplateBridge.version());
    }
}
