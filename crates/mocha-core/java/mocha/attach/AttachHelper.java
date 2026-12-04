package mocha.attach;

import com.sun.tools.attach.VirtualMachine;

public final class AttachHelper {
    private AttachHelper() {
    }

    public static void main(String[] args) throws Exception {
        if (args.length != 3) {
            throw new IllegalArgumentException("usage: AttachHelper <pid> <agent> <options>");
        }

        VirtualMachine vm = VirtualMachine.attach(args[0]);
        try {
            vm.loadAgentPath(args[1], args[2]);
        } finally {
            vm.detach();
        }
    }
}
