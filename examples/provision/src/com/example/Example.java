package com.example;

public final class Example {
    private Example() {
    }

    public static void main(String[] args) throws Exception {
        Class<?> bridge = Class.forName("mocha.generated.Bridge");
        Object value = bridge.getMethod("hello").invoke(null);
        System.out.println(value);
        Object size = bridge.getMethod("size", String.class).invoke(null, "abcd");
        System.out.println(size);
        Object zero = bridge.getMethod("pick", int.class).invoke(null, 0);
        System.out.println(zero);
        Object one = bridge.getMethod("pick", int.class).invoke(null, 1);
        System.out.println(one);
    }
}
