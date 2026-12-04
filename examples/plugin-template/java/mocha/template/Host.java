package mocha.template;

/**
 * Sample target class patched by the `template` engine stage.
 *
 * The engine injects a println statement at the head of {@link #message()}.
 */
public final class Host {
    private Host() {
    }

    public static String message() {
        return "host says hello";
    }
}
