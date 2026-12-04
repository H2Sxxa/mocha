package mocha.agent;

import java.nio.charset.StandardCharsets;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Deque;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

import org.objectweb.asm.ClassReader;
import org.objectweb.asm.ClassWriter;
import org.objectweb.asm.Handle;
import org.objectweb.asm.Opcodes;
import org.objectweb.asm.Type;
import org.objectweb.asm.tree.AbstractInsnNode;
import org.objectweb.asm.tree.ClassNode;
import org.objectweb.asm.tree.FieldInsnNode;
import org.objectweb.asm.tree.FrameNode;
import org.objectweb.asm.tree.InsnList;
import org.objectweb.asm.tree.InsnNode;
import org.objectweb.asm.tree.InvokeDynamicInsnNode;
import org.objectweb.asm.tree.JumpInsnNode;
import org.objectweb.asm.tree.LabelNode;
import org.objectweb.asm.tree.LdcInsnNode;
import org.objectweb.asm.tree.LineNumberNode;
import org.objectweb.asm.tree.MethodInsnNode;
import org.objectweb.asm.tree.MethodNode;
import org.objectweb.asm.tree.TypeInsnNode;
import org.objectweb.asm.tree.VarInsnNode;

public final class Transformer {
    private static volatile List<Patch> patches = Collections.emptyList();

    private Transformer() {
    }

    public static void setSpec(String spec) {
        patches = parse(spec);
    }

    public static void warmup() {
        ClassWriter writer = new ClassWriter(0);
        writer.visit(
                Opcodes.V1_8,
                Opcodes.ACC_PUBLIC,
                "mocha/agent/Warmup",
                null,
                "java/lang/Object",
                null);
        MethodNode method = new MethodNode(
                Opcodes.ACC_PUBLIC | Opcodes.ACC_STATIC,
                "warmup",
                "(IJLjava/lang/String;)V",
                null,
                null);
        method.instructions.add(new LabelNode());
        method.instructions.add(new LineNumberNode(1, new LabelNode()));
        method.instructions.add(new FrameNode(Opcodes.F_NEW, 0, null, 0, null));
        method.instructions.add(new InsnNode(Opcodes.NOP));
        method.instructions.add(new VarInsnNode(Opcodes.ILOAD, 0));
        method.instructions.add(new InsnNode(Opcodes.POP));
        method.instructions.add(new LdcInsnNode("warmup"));
        method.instructions.add(new InsnNode(Opcodes.POP));
        method.instructions.add(new MethodInsnNode(
                Opcodes.INVOKESTATIC,
                "mocha/agent/Transformer",
                "setSpec",
                "(Ljava/lang/String;)V",
                false));
        method.instructions.add(new FieldInsnNode(
                Opcodes.GETSTATIC,
                "java/lang/System",
                "out",
                "Ljava/io/PrintStream;"));
        method.instructions.add(new InsnNode(Opcodes.POP));
        method.instructions.add(new InsnNode(Opcodes.RETURN));
        method.maxStack = 2;
        method.maxLocals = 4;
        method.visitEnd();
        method.accept(writer);
        writer.visitEnd();

        byte[] sample = writer.toByteArray();
        ClassNode node = new ClassNode(Opcodes.ASM9);
        new ClassReader(sample).accept(node, 0);
        new InsnList();
        Type.getArgumentTypes("(IJLjava/lang/String;)V");
    }

    public static byte[] transform(byte[] original) {
        List<Patch> active = patches;
        if (active.isEmpty()) {
            return original;
        }

        ClassReader reader = new ClassReader(original);
        ClassNode node = new ClassNode(Opcodes.ASM9);
        reader.accept(node, ClassReader.SKIP_FRAMES);

        boolean changed = false;
        for (Patch patch : active) {
            if (patch.className.equals(node.name)) {
                changed |= patch.apply(node);
            }
        }
        if (!changed) {
            return original;
        }

        ClassLoader loader = Thread.currentThread().getContextClassLoader();
        ClassWriter writer = new FrameClassWriter(
                ClassWriter.COMPUTE_FRAMES | ClassWriter.COMPUTE_MAXS, loader);
        node.accept(writer);
        return writer.toByteArray();
    }

    private static final class FrameClassWriter extends ClassWriter {
        private final ClassLoader loader;

        private FrameClassWriter(int flags, ClassLoader loader) {
            super(flags);
            this.loader = loader;
        }

        @Override
        protected String getCommonSuperClass(String type1, String type2) {
            try {
                ClassLoader effective = loader == null ? Transformer.class.getClassLoader() : loader;
                Class<?> left = Class.forName(type1.replace('/', '.'), false, effective);
                Class<?> right = Class.forName(type2.replace('/', '.'), false, effective);
                if (left.isAssignableFrom(right)) {
                    return type1;
                }
                if (right.isAssignableFrom(left)) {
                    return type2;
                }
                if (left.isInterface() || right.isInterface()) {
                    return "java/lang/Object";
                }
                do {
                    left = left.getSuperclass();
                } while (left != null && !left.isAssignableFrom(right));
                return left == null ? "java/lang/Object" : left.getName().replace('.', '/');
            } catch (Throwable ignored) {
                return "java/lang/Object";
            }
        }
    }

    private static List<Patch> parse(String spec) {
        List<Patch> parsed = new ArrayList<Patch>();
        Map<String, Bootstrap> bootstraps = new HashMap<String, Bootstrap>();
        Patch current = null;
        Deque<Synthetic> syntheticStack = new ArrayDeque<Synthetic>();

        String[] lines = spec.split("\n", -1);
        for (String line : lines) {
            if (line.length() == 0) {
                continue;
            }

            String[] fields = line.split("\t", -1);
            if ("T".equals(fields[0])) {
                if (!syntheticStack.isEmpty()) {
                    throw new IllegalArgumentException("transform header inside a synthetic method");
                }
                if (fields.length != 8 && fields.length != 10 && fields.length != 13) {
                    throw new IllegalArgumentException("invalid transform header: " + line);
                }
                String ordinal = fields.length >= 10 ? fields[8] : "";
                String slice = fields.length >= 10 ? fields[9] : "";
                String index = fields.length == 13 ? fields[10] : "";
                String indexAfter = fields.length == 13 ? fields[11] : "";
                String replace = fields.length == 13 ? fields[12] : "";
                current = new Patch(
                        fields[1],
                        fields[2],
                        fields[3],
                        fields[4],
                        fields[5],
                        fields[6],
                        fields[7],
                        ordinal,
                        slice,
                        index,
                        indexAfter,
                        replace);
                parsed.add(current);
            } else if ("I".equals(fields[0])) {
                if (current == null) {
                    throw new IllegalArgumentException("instruction appears before a transform header");
                }
                Instruction instruction = parseInstruction(fields, bootstraps);
                if (syntheticStack.isEmpty()) {
                    current.instructions.add(instruction);
                } else {
                    syntheticStack.peek().instructions.add(instruction);
                }
            } else if ("B".equals(fields[0])) {
                requireLength(fields, 6);
                bootstraps.put(fields[1], new Bootstrap(parseHandle(fields, 2)));
            } else if ("BA".equals(fields[0])) {
                if (fields.length < 4) {
                    throw new IllegalArgumentException("invalid bootstrap argument: " + line);
                }
                Bootstrap bootstrap = bootstraps.get(fields[1]);
                if (bootstrap == null) {
                    throw new IllegalArgumentException("unknown bootstrap id: " + fields[1]);
                }
                bootstrap.arguments.add(parseBootstrapArgument(fields));
            } else if ("M".equals(fields[0])) {
                if (current == null) {
                    throw new IllegalArgumentException("synthetic method declared in an invalid scope");
                }
                requireLength(fields, 3);
                Synthetic synthetic = new Synthetic(fields[1], fields[2]);
                current.synthetics.add(synthetic);
                syntheticStack.push(synthetic);
            } else if ("ME".equals(fields[0])) {
                requireLength(fields, 1);
                if (syntheticStack.isEmpty()) {
                    throw new IllegalArgumentException("synthetic method end without a start");
                }
                syntheticStack.pop();
            } else {
                throw new IllegalArgumentException("unknown transform record: " + fields[0]);
            }
        }

        for (Patch patch : parsed) {
            patch.freeze();
        }
        if (!syntheticStack.isEmpty()) {
            throw new IllegalArgumentException("unterminated synthetic method");
        }
        return Collections.unmodifiableList(parsed);
    }

    private static Instruction parseInstruction(
            String[] fields, Map<String, Bootstrap> bootstraps) {
        String opcode = fields[1];
        if ("label".equals(opcode)) {
            requireLength(fields, 3);
            return Instruction.label(fields[2]);
        }
        if ("branch".equals(opcode)) {
            requireLength(fields, 4);
            return Instruction.branch(fields[2], fields[3]);
        }
        if ("ldc-string".equals(opcode)) {
            requireLength(fields, 3);
            return Instruction.ldc(new String(decodeHex(fields[2]), StandardCharsets.UTF_8));
        }
        if ("ldc-int".equals(opcode)) {
            requireLength(fields, 3);
            return Instruction.ldc(Integer.valueOf(fields[2]));
        }
        if ("ldc-long".equals(opcode)) {
            requireLength(fields, 3);
            return Instruction.ldc(Long.valueOf(fields[2]));
        }
        if ("ldc-float".equals(opcode)) {
            requireLength(fields, 3);
            return Instruction.ldc(Float.valueOf(fields[2]));
        }
        if ("ldc-double".equals(opcode)) {
            requireLength(fields, 3);
            return Instruction.ldc(Double.valueOf(fields[2]));
        }
        if ("load-args".equals(opcode)) {
            requireLength(fields, 2);
            return Instruction.loadArgs();
        }
        if ("load-arg".equals(opcode)) {
            requireLength(fields, 3);
            return Instruction.loadArg(Integer.parseInt(fields[2]));
        }
        if ("load-receiver".equals(opcode)) {
            requireLength(fields, 2);
            return Instruction.loadReceiver();
        }
        if ("load-local".equals(opcode)) {
            requireLength(fields, 4);
            return Instruction.local("load-local", fields[2], Integer.parseInt(fields[3]));
        }
        if ("store-local".equals(opcode)) {
            requireLength(fields, 4);
            return Instruction.local("store-local", fields[2], Integer.parseInt(fields[3]));
        }
        if ("invoke-static".equals(opcode)) {
            requireLength(fields, 5);
            return Instruction.method(Opcodes.INVOKESTATIC, fields[2], fields[3], fields[4]);
        }
        if ("invoke-virtual".equals(opcode)) {
            requireLength(fields, 5);
            return Instruction.method(Opcodes.INVOKEVIRTUAL, fields[2], fields[3], fields[4]);
        }
        if ("invoke-interface".equals(opcode)) {
            requireLength(fields, 5);
            return Instruction.method(Opcodes.INVOKEINTERFACE, fields[2], fields[3], fields[4]);
        }
        if ("invoke-special".equals(opcode)) {
            requireLength(fields, 5);
            return Instruction.method(Opcodes.INVOKESPECIAL, fields[2], fields[3], fields[4]);
        }
        if ("get-static".equals(opcode)) {
            requireLength(fields, 5);
            return Instruction.field(Opcodes.GETSTATIC, fields[2], fields[3], fields[4]);
        }
        if ("get-field".equals(opcode)) {
            requireLength(fields, 5);
            return Instruction.field(Opcodes.GETFIELD, fields[2], fields[3], fields[4]);
        }
        if ("put-static".equals(opcode)) {
            requireLength(fields, 5);
            return Instruction.field(Opcodes.PUTSTATIC, fields[2], fields[3], fields[4]);
        }
        if ("put-field".equals(opcode)) {
            requireLength(fields, 5);
            return Instruction.field(Opcodes.PUTFIELD, fields[2], fields[3], fields[4]);
        }
        if ("new".equals(opcode)) {
            requireLength(fields, 3);
            return Instruction.type(Opcodes.NEW, fields[2]);
        }
        if ("new-array".equals(opcode)) {
            requireLength(fields, 3);
            return Instruction.type(Opcodes.ANEWARRAY, fields[2]);
        }
        if ("check-cast".equals(opcode)) {
            requireLength(fields, 3);
            return Instruction.type(Opcodes.CHECKCAST, fields[2]);
        }
        if ("instance-of".equals(opcode)) {
            requireLength(fields, 3);
            return Instruction.type(Opcodes.INSTANCEOF, fields[2]);
        }
        if ("raw".equals(opcode)) {
            requireLength(fields, 3);
            return Instruction.raw(fields[2]);
        }
        if ("invoke-dynamic".equals(opcode)) {
            requireLength(fields, 5);
            Bootstrap bootstrap = bootstraps.get(fields[2]);
            if (bootstrap == null) {
                throw new IllegalArgumentException("unknown bootstrap id: " + fields[2]);
            }
            return Instruction.invokeDynamic(bootstrap, fields[3], fields[4]);
        }
        if ("return".equals(opcode)) {
            requireLength(fields, 2);
            return Instruction.node(Opcodes.RETURN);
        }
        if ("return-int".equals(opcode)) {
            requireLength(fields, 2);
            return Instruction.node(Opcodes.IRETURN);
        }
        if ("return-long".equals(opcode)) {
            requireLength(fields, 2);
            return Instruction.node(Opcodes.LRETURN);
        }
        if ("return-float".equals(opcode)) {
            requireLength(fields, 2);
            return Instruction.node(Opcodes.FRETURN);
        }
        if ("return-double".equals(opcode)) {
            requireLength(fields, 2);
            return Instruction.node(Opcodes.DRETURN);
        }
        if ("return-object".equals(opcode)) {
            requireLength(fields, 2);
            return Instruction.node(Opcodes.ARETURN);
        }
        if ("pop".equals(opcode)) {
            requireLength(fields, 2);
            return Instruction.node(Opcodes.POP);
        }
        if ("dup".equals(opcode)) {
            requireLength(fields, 2);
            return Instruction.node(Opcodes.DUP);
        }
        throw new IllegalArgumentException("unknown instruction: " + opcode);
    }

    private static Object parseBootstrapArgument(String[] fields) {
        String kind = fields[2];
        if ("string".equals(kind)) {
            requireLength(fields, 4);
            return new String(decodeHex(fields[3]), StandardCharsets.UTF_8);
        }
        if ("int".equals(kind)) {
            requireLength(fields, 4);
            return Integer.valueOf(fields[3]);
        }
        if ("long".equals(kind)) {
            requireLength(fields, 4);
            return Long.valueOf(fields[3]);
        }
        if ("float".equals(kind)) {
            requireLength(fields, 4);
            return Float.valueOf(fields[3]);
        }
        if ("double".equals(kind)) {
            requireLength(fields, 4);
            return Double.valueOf(fields[3]);
        }
        if ("class".equals(kind)) {
            requireLength(fields, 4);
            return Type.getObjectType(fields[3]);
        }
        if ("method-type".equals(kind)) {
            requireLength(fields, 4);
            return Type.getMethodType(fields[3]);
        }
        if ("method-handle".equals(kind)) {
            requireLength(fields, 7);
            return parseHandle(fields, 3);
        }
        throw new IllegalArgumentException("unknown bootstrap argument kind: " + kind);
    }

    private static Handle parseHandle(String[] fields, int offset) {
        return new Handle(
                handleKind(fields[offset]),
                fields[offset + 1],
                fields[offset + 2],
                fields[offset + 3],
                false);
    }

    private static int handleKind(String kind) {
        if ("get-field".equals(kind)) {
            return Opcodes.H_GETFIELD;
        }
        if ("get-static".equals(kind)) {
            return Opcodes.H_GETSTATIC;
        }
        if ("put-field".equals(kind)) {
            return Opcodes.H_PUTFIELD;
        }
        if ("put-static".equals(kind)) {
            return Opcodes.H_PUTSTATIC;
        }
        if ("invoke-virtual".equals(kind)) {
            return Opcodes.H_INVOKEVIRTUAL;
        }
        if ("invoke-static".equals(kind)) {
            return Opcodes.H_INVOKESTATIC;
        }
        if ("invoke-special".equals(kind)) {
            return Opcodes.H_INVOKESPECIAL;
        }
        if ("new-invoke-special".equals(kind)) {
            return Opcodes.H_NEWINVOKESPECIAL;
        }
        if ("invoke-interface".equals(kind)) {
            return Opcodes.H_INVOKEINTERFACE;
        }
        throw new IllegalArgumentException("unknown method handle kind: " + kind);
    }

    private static void requireLength(String[] fields, int expected) {
        if (fields.length != expected) {
            throw new IllegalArgumentException("invalid instruction field count: " + fields.length);
        }
    }

    private static byte[] decodeHex(String value) {
        if ((value.length() & 1) != 0) {
            throw new IllegalArgumentException("odd-length hex string");
        }
        byte[] output = new byte[value.length() / 2];
        for (int index = 0; index < output.length; index++) {
            int high = Character.digit(value.charAt(index * 2), 16);
            int low = Character.digit(value.charAt(index * 2 + 1), 16);
            if (high < 0 || low < 0) {
                throw new IllegalArgumentException("invalid hex string");
            }
            output[index] = (byte) ((high << 4) | low);
        }
        return output;
    }

    private static final class Patch {
        private final String className;
        private final String methodName;
        private final String descriptor;
        private final String point;
        private final String invokeOwner;
        private final String invokeName;
        private final String invokeDescriptor;
        private final int ordinal;
        private final int sliceStart;
        private final int sliceEnd;
        private final int index;
        private final boolean indexAfter;
        private final boolean replace;
        private final List<Instruction> instructions = new ArrayList<Instruction>();
        private final List<Synthetic> synthetics = new ArrayList<Synthetic>();
        private List<Instruction> frozenInstructions;

        private Patch(
                String className,
                String methodName,
                String descriptor,
                String point,
                String invokeOwner,
                String invokeName,
                String invokeDescriptor,
                String ordinal,
                String slice,
                String index,
                String indexAfter,
                String replace) {
            this.className = className;
            this.methodName = methodName;
            this.descriptor = descriptor;
            this.point = point;
            this.invokeOwner = invokeOwner;
            this.invokeName = invokeName;
            this.invokeDescriptor = invokeDescriptor;
            this.ordinal = ordinal.length() == 0 ? -1 : Integer.parseInt(ordinal);
            if (slice.length() == 0) {
                this.sliceStart = -1;
                this.sliceEnd = -1;
            } else {
                String[] range = slice.split(":", -1);
                if (range.length != 2) {
                    throw new IllegalArgumentException("invalid slice: " + slice);
                }
                this.sliceStart = Integer.parseInt(range[0]);
                this.sliceEnd = Integer.parseInt(range[1]);
            }
            this.index = index.length() == 0 ? -1 : Integer.parseInt(index);
            this.indexAfter = "1".equals(indexAfter);
            this.replace = "1".equals(replace);
        }

        private void freeze() {
            frozenInstructions = Collections.unmodifiableList(new ArrayList<Instruction>(instructions));
            instructions.clear();
            for (Synthetic synthetic : synthetics) {
                synthetic.freeze();
            }
        }

        private boolean apply(ClassNode node) {
            boolean changed = false;
            boolean matched = false;

            for (Synthetic synthetic : synthetics) {
                if (!hasMethod(node, synthetic.name, synthetic.descriptor)) {
                    MethodNode method = new MethodNode(
                            Opcodes.ACC_PUBLIC | Opcodes.ACC_STATIC | Opcodes.ACC_SYNTHETIC,
                            synthetic.name,
                            synthetic.descriptor,
                            null,
                            null);
                    method.instructions.add(build(method, synthetic.frozenInstructions));
                    node.methods.add(method);
                }
            }

            for (MethodNode method : node.methods) {
                if (!methodName.equals(method.name)) {
                    continue;
                }
                if (descriptor.length() != 0 && !descriptor.equals(method.desc)) {
                    continue;
                }
                matched = true;
                if (frozenInstructions.isEmpty()) {
                    continue;
                }
                if ((method.access & Opcodes.ACC_ABSTRACT) != 0
                        || (method.access & Opcodes.ACC_NATIVE) != 0) {
                    throw new IllegalArgumentException(
                            "cannot insert into abstract or native method " + className + "." + method.name);
                }

                if (replace) {
                    changed |= replaceSites(method, frozenInstructions);
                } else if ("head".equals(point)) {
                    insertBeforeFirstInstruction(method, frozenInstructions);
                    changed = true;
                } else if ("return".equals(point)) {
                    changed |= insertBeforeReturns(method, frozenInstructions);
                } else if ("invoke".equals(point) || "invoke-after".equals(point)) {
                    changed |= insertAtInvokes(
                            method, frozenInstructions, "invoke-after".equals(point));
                } else if ("index".equals(point)) {
                    changed |= insertAtIndex(method, frozenInstructions);
                } else {
                    throw new IllegalArgumentException("unknown insert point: " + point);
                }
            }

            if (!matched) {
                throw new IllegalArgumentException(
                        "method not found: " + className + "." + methodName + descriptor);
            }
            return changed;
        }

        private static boolean hasMethod(ClassNode node, String name, String descriptor) {
            for (MethodNode method : node.methods) {
                if (name.equals(method.name) && descriptor.equals(method.desc)) {
                    return true;
                }
            }
            return false;
        }

        private void insertBeforeFirstInstruction(MethodNode method, List<Instruction> operations) {
            AbstractInsnNode anchor = method.instructions.getFirst();
            while (anchor != null && anchor.getOpcode() < 0) {
                anchor = anchor.getNext();
            }
            if (anchor == null) {
                throw new IllegalArgumentException("method has no bytecode: " + className + "." + method.name);
            }
            List<AbstractInsnNode> selected = selectSites(
                    Collections.<AbstractInsnNode>singletonList(anchor), method);
            for (AbstractInsnNode node : selected) {
                method.instructions.insertBefore(node, build(method, operations));
            }
        }

        private boolean insertBeforeReturns(MethodNode method, List<Instruction> operations) {
            List<AbstractInsnNode> returns = returnNodes(method);
            if (returns.isEmpty()) {
                throw new IllegalArgumentException(
                        "method has no return instruction: " + className + "." + method.name);
            }
            for (AbstractInsnNode node : selectSites(returns, method)) {
                method.instructions.insertBefore(node, build(method, operations));
            }
            return true;
        }

        private boolean insertAtInvokes(
                MethodNode method, List<Instruction> operations, boolean after) {
            List<AbstractInsnNode> matches = invokeNodes(method);
            if (matches.isEmpty()) {
                throw new IllegalArgumentException(
                        "invocation not found in " + className + "." + method.name + ": "
                                + invokeOwner + "." + invokeName + invokeDescriptor);
            }
            for (AbstractInsnNode node : selectSites(matches, method)) {
                InsnList inserted = build(method, operations);
                if (after) {
                    AbstractInsnNode next = node.getNext();
                    if (next == null) {
                        method.instructions.add(inserted);
                    } else {
                        method.instructions.insertBefore(next, inserted);
                    }
                } else {
                    method.instructions.insertBefore(node, inserted);
                }
            }
            return true;
        }

        private boolean insertAtIndex(MethodNode method, List<Instruction> operations) {
            AbstractInsnNode anchor = instructionAtIndex(method);
            InsnList inserted = build(method, operations);
            if (indexAfter) {
                AbstractInsnNode next = anchor.getNext();
                if (next == null) {
                    method.instructions.add(inserted);
                } else {
                    method.instructions.insertBefore(next, inserted);
                }
            } else {
                method.instructions.insertBefore(anchor, inserted);
            }
            return true;
        }

        private boolean replaceSites(MethodNode method, List<Instruction> operations) {
            List<AbstractInsnNode> candidates;
            if ("return".equals(point)) {
                candidates = returnNodes(method);
            } else if ("invoke".equals(point)) {
                candidates = invokeNodes(method);
            } else if ("index".equals(point)) {
                if (indexAfter) {
                    throw new IllegalArgumentException(
                            "cannot replace after instruction index " + index);
                }
                candidates = Collections.<AbstractInsnNode>singletonList(
                        instructionAtIndex(method));
            } else {
                throw new IllegalArgumentException("cannot replace at insert point: " + point);
            }
            if (candidates.isEmpty()) {
                throw new IllegalArgumentException(
                        "no replaceable instruction in " + className + "." + method.name);
            }
            for (AbstractInsnNode node : selectSites(candidates, method)) {
                method.instructions.insertBefore(node, build(method, operations));
                method.instructions.remove(node);
            }
            return true;
        }

        private AbstractInsnNode instructionAtIndex(MethodNode method) {
            List<AbstractInsnNode> nodes = new ArrayList<AbstractInsnNode>();
            for (AbstractInsnNode node = method.instructions.getFirst();
                    node != null;
                    node = node.getNext()) {
                if (node.getOpcode() >= 0) {
                    nodes.add(node);
                }
            }
            if (index < 0 || index >= nodes.size()) {
                throw new IllegalArgumentException(
                        "instruction index " + index + " is out of range for "
                                + nodes.size() + " instruction(s) in "
                                + className + "." + method.name);
            }
            return nodes.get(index);
        }

        private List<AbstractInsnNode> returnNodes(MethodNode method) {
            List<AbstractInsnNode> returns = new ArrayList<AbstractInsnNode>();
            for (AbstractInsnNode node = method.instructions.getFirst();
                    node != null;
                    node = node.getNext()) {
                if (node.getOpcode() >= Opcodes.IRETURN && node.getOpcode() <= Opcodes.RETURN) {
                    returns.add(node);
                }
            }
            return returns;
        }

        private List<AbstractInsnNode> invokeNodes(MethodNode method) {
            List<AbstractInsnNode> matches = new ArrayList<AbstractInsnNode>();
            for (AbstractInsnNode node = method.instructions.getFirst();
                    node != null;
                    node = node.getNext()) {
                if (node instanceof MethodInsnNode) {
                    MethodInsnNode invoke = (MethodInsnNode) node;
                    if ((invokeOwner.length() == 0 || invokeOwner.equals(invoke.owner))
                            && invokeName.equals(invoke.name)
                            && (invokeDescriptor.length() == 0
                                    || invokeDescriptor.equals(invoke.desc))) {
                        matches.add(node);
                    }
                }
            }
            return matches;
        }

        private List<AbstractInsnNode> selectSites(
                List<AbstractInsnNode> sites, MethodNode method) {
            List<AbstractInsnNode> selected = sites;
            if (sliceStart >= 0) {
                if (sliceStart >= sliceEnd || sliceEnd > sites.size()) {
                    throw new IllegalArgumentException(
                            "invalid insertion slice " + sliceStart + ":" + sliceEnd
                                    + " for " + sites.size() + " site(s) in "
                                    + className + "." + method.name);
                }
                selected = new ArrayList<AbstractInsnNode>(
                        sites.subList(sliceStart, sliceEnd));
            }
            if (ordinal >= 0) {
                if (ordinal >= selected.size()) {
                    throw new IllegalArgumentException(
                            "insertion ordinal " + ordinal + " is out of range for "
                                    + selected.size() + " site(s) in "
                                    + className + "." + method.name);
                }
                selected = Collections.<AbstractInsnNode>singletonList(selected.get(ordinal));
            }
            return selected;
        }

        private static InsnList build(MethodNode method, List<Instruction> operations) {
            InsnList list = new InsnList();
            Map<String, LabelNode> labels = new HashMap<String, LabelNode>();
            Set<String> placed = new HashSet<String>();
            for (Instruction operation : operations) {
                operation.appendTo(list, method, labels, placed);
            }
            for (Instruction operation : operations) {
                if ("branch".equals(operation.kind) && !placed.contains(operation.second)) {
                    throw new IllegalArgumentException(
                            "branch target label was not placed: " + operation.second);
                }
            }
            return list;
        }
    }

    private static final class Instruction {
        private final String kind;
        private final int opcode;
        private final Object value;
        private final String first;
        private final String second;
        private final String third;
        private final int number;

        private Instruction(
                String kind,
                int opcode,
                Object value,
                String first,
                String second,
                String third,
                int number) {
            this.kind = kind;
            this.opcode = opcode;
            this.value = value;
            this.first = first;
            this.second = second;
            this.third = third;
            this.number = number;
        }

        private static Instruction ldc(Object value) {
            return new Instruction("ldc", 0, value, null, null, null, 0);
        }

        private static Instruction label(String name) {
            return new Instruction("label", 0, null, name, null, null, 0);
        }

        private static Instruction branch(String kind, String target) {
            return new Instruction("branch", 0, null, kind, target, null, 0);
        }

        private static Instruction loadArgs() {
            return new Instruction("load-args", 0, null, null, null, null, 0);
        }

        private static Instruction loadArg(int index) {
            return new Instruction("load-arg", 0, null, null, null, null, index);
        }

        private static Instruction loadReceiver() {
            return new Instruction("load-receiver", 0, null, null, null, null, 0);
        }

        private static Instruction local(String kind, String localKind, int slot) {
            return new Instruction(kind, 0, null, localKind, null, null, slot);
        }

        private static Instruction method(int opcode, String owner, String name, String descriptor) {
            return new Instruction("method", opcode, null, owner, name, descriptor, 0);
        }

        private static Instruction field(int opcode, String owner, String name, String descriptor) {
            return new Instruction("field", opcode, null, owner, name, descriptor, 0);
        }

        private static Instruction type(int opcode, String className) {
            return new Instruction("type", opcode, null, className, null, null, 0);
        }

        private static Instruction node(int opcode) {
            return new Instruction("node", opcode, null, null, null, null, 0);
        }

        private static Instruction raw(String name) {
            return new Instruction("raw", 0, name, null, null, null, 0);
        }

        private static Instruction invokeDynamic(
                Bootstrap bootstrap, String name, String descriptor) {
            return new Instruction("invoke-dynamic", 0, bootstrap, name, descriptor, null, 0);
        }

        private void appendTo(
                InsnList list,
                MethodNode method,
                Map<String, LabelNode> labels,
                Set<String> placed) {
            if ("ldc".equals(kind)) {
                list.add(new LdcInsnNode(value));
            } else if ("label".equals(kind)) {
                LabelNode label = labels.get(first);
                if (label == null) {
                    label = new LabelNode();
                    labels.put(first, label);
                }
                if (!placed.add(first)) {
                    throw new IllegalArgumentException("duplicate label: " + first);
                }
                list.add(label);
            } else if ("branch".equals(kind)) {
                LabelNode label = labels.get(second);
                if (label == null) {
                    label = new LabelNode();
                    labels.put(second, label);
                }
                list.add(new JumpInsnNode(branchOpcode(first), label));
            } else if ("load-args".equals(kind)) {
                appendArguments(list, method);
            } else if ("load-arg".equals(kind)) {
                appendArgument(list, method, number);
            } else if ("load-receiver".equals(kind)) {
                if ((method.access & Opcodes.ACC_STATIC) != 0 || "<clinit>".equals(method.name)) {
                    throw new IllegalArgumentException("load-receiver requires an instance method");
                }
                list.add(new VarInsnNode(Opcodes.ALOAD, 0));
            } else if ("load-local".equals(kind) || "store-local".equals(kind)) {
                int opcode = localOpcode(first, "load-local".equals(kind));
                list.add(new VarInsnNode(opcode, number));
            } else if ("method".equals(kind)) {
                list.add(new MethodInsnNode(opcode, first, second, third, opcode == Opcodes.INVOKEINTERFACE));
            } else if ("field".equals(kind)) {
                list.add(new FieldInsnNode(opcode, first, second, third));
            } else if ("type".equals(kind)) {
                list.add(new TypeInsnNode(opcode, first));
            } else if ("node".equals(kind)) {
                list.add(new InsnNode(opcode));
            } else if ("raw".equals(kind)) {
                list.add(new InsnNode(rawOpcode((String) value)));
            } else if ("invoke-dynamic".equals(kind)) {
                Bootstrap bootstrap = (Bootstrap) value;
                list.add(new InvokeDynamicInsnNode(
                        first,
                        second,
                        bootstrap.handle,
                        bootstrap.arguments.toArray()));
            } else {
                throw new IllegalArgumentException("unknown instruction kind: " + kind);
            }
        }

        private static int rawOpcode(String name) {
            if ("iadd".equals(name)) {
                return Opcodes.IADD;
            }
            if ("isub".equals(name)) {
                return Opcodes.ISUB;
            }
            if ("imul".equals(name)) {
                return Opcodes.IMUL;
            }
            if ("idiv".equals(name)) {
                return Opcodes.IDIV;
            }
            if ("irem".equals(name)) {
                return Opcodes.IREM;
            }
            if ("ineg".equals(name)) {
                return Opcodes.INEG;
            }
            if ("iand".equals(name)) {
                return Opcodes.IAND;
            }
            if ("ior".equals(name)) {
                return Opcodes.IOR;
            }
            if ("ixor".equals(name)) {
                return Opcodes.IXOR;
            }
            if ("ishl".equals(name)) {
                return Opcodes.ISHL;
            }
            if ("ishr".equals(name)) {
                return Opcodes.ISHR;
            }
            if ("iushr".equals(name)) {
                return Opcodes.IUSHR;
            }
            if ("ladd".equals(name)) {
                return Opcodes.LADD;
            }
            if ("lsub".equals(name)) {
                return Opcodes.LSUB;
            }
            if ("lmul".equals(name)) {
                return Opcodes.LMUL;
            }
            if ("ldiv".equals(name)) {
                return Opcodes.LDIV;
            }
            if ("lrem".equals(name)) {
                return Opcodes.LREM;
            }
            if ("lneg".equals(name)) {
                return Opcodes.LNEG;
            }
            if ("land".equals(name)) {
                return Opcodes.LAND;
            }
            if ("lor".equals(name)) {
                return Opcodes.LOR;
            }
            if ("lxor".equals(name)) {
                return Opcodes.LXOR;
            }
            if ("lshl".equals(name)) {
                return Opcodes.LSHL;
            }
            if ("lshr".equals(name)) {
                return Opcodes.LSHR;
            }
            if ("lushr".equals(name)) {
                return Opcodes.LUSHR;
            }
            if ("fadd".equals(name)) {
                return Opcodes.FADD;
            }
            if ("fsub".equals(name)) {
                return Opcodes.FSUB;
            }
            if ("fmul".equals(name)) {
                return Opcodes.FMUL;
            }
            if ("fdiv".equals(name)) {
                return Opcodes.FDIV;
            }
            if ("frem".equals(name)) {
                return Opcodes.FREM;
            }
            if ("fneg".equals(name)) {
                return Opcodes.FNEG;
            }
            if ("dadd".equals(name)) {
                return Opcodes.DADD;
            }
            if ("dsub".equals(name)) {
                return Opcodes.DSUB;
            }
            if ("dmul".equals(name)) {
                return Opcodes.DMUL;
            }
            if ("ddiv".equals(name)) {
                return Opcodes.DDIV;
            }
            if ("drem".equals(name)) {
                return Opcodes.DREM;
            }
            if ("dneg".equals(name)) {
                return Opcodes.DNEG;
            }
            if ("i2l".equals(name)) {
                return Opcodes.I2L;
            }
            if ("i2f".equals(name)) {
                return Opcodes.I2F;
            }
            if ("i2d".equals(name)) {
                return Opcodes.I2D;
            }
            if ("l2i".equals(name)) {
                return Opcodes.L2I;
            }
            if ("l2f".equals(name)) {
                return Opcodes.L2F;
            }
            if ("l2d".equals(name)) {
                return Opcodes.L2D;
            }
            if ("f2i".equals(name)) {
                return Opcodes.F2I;
            }
            if ("f2l".equals(name)) {
                return Opcodes.F2L;
            }
            if ("f2d".equals(name)) {
                return Opcodes.F2D;
            }
            if ("d2i".equals(name)) {
                return Opcodes.D2I;
            }
            if ("d2l".equals(name)) {
                return Opcodes.D2L;
            }
            if ("d2f".equals(name)) {
                return Opcodes.D2F;
            }
            if ("i2b".equals(name)) {
                return Opcodes.I2B;
            }
            if ("i2c".equals(name)) {
                return Opcodes.I2C;
            }
            if ("i2s".equals(name)) {
                return Opcodes.I2S;
            }
            if ("lcmp".equals(name)) {
                return Opcodes.LCMP;
            }
            if ("fcmpl".equals(name)) {
                return Opcodes.FCMPL;
            }
            if ("fcmpg".equals(name)) {
                return Opcodes.FCMPG;
            }
            if ("dcmpl".equals(name)) {
                return Opcodes.DCMPL;
            }
            if ("dcmpg".equals(name)) {
                return Opcodes.DCMPG;
            }
            throw new IllegalArgumentException("unknown raw instruction: " + name);
        }

        private static int localOpcode(String kind, boolean load) {
            if ("int".equals(kind)) {
                return load ? Opcodes.ILOAD : Opcodes.ISTORE;
            }
            if ("long".equals(kind)) {
                return load ? Opcodes.LLOAD : Opcodes.LSTORE;
            }
            if ("float".equals(kind)) {
                return load ? Opcodes.FLOAD : Opcodes.FSTORE;
            }
            if ("double".equals(kind)) {
                return load ? Opcodes.DLOAD : Opcodes.DSTORE;
            }
            if ("reference".equals(kind)) {
                return load ? Opcodes.ALOAD : Opcodes.ASTORE;
            }
            throw new IllegalArgumentException("unknown local kind: " + kind);
        }

        private static int branchOpcode(String kind) {
            if ("eq".equals(kind)) {
                return Opcodes.IFEQ;
            }
            if ("ne".equals(kind)) {
                return Opcodes.IFNE;
            }
            if ("lt".equals(kind)) {
                return Opcodes.IFLT;
            }
            if ("ge".equals(kind)) {
                return Opcodes.IFGE;
            }
            if ("gt".equals(kind)) {
                return Opcodes.IFGT;
            }
            if ("le".equals(kind)) {
                return Opcodes.IFLE;
            }
            if ("icmp-eq".equals(kind)) {
                return Opcodes.IF_ICMPEQ;
            }
            if ("icmp-ne".equals(kind)) {
                return Opcodes.IF_ICMPNE;
            }
            if ("icmp-lt".equals(kind)) {
                return Opcodes.IF_ICMPLT;
            }
            if ("icmp-ge".equals(kind)) {
                return Opcodes.IF_ICMPGE;
            }
            if ("icmp-gt".equals(kind)) {
                return Opcodes.IF_ICMPGT;
            }
            if ("icmp-le".equals(kind)) {
                return Opcodes.IF_ICMPLE;
            }
            if ("acmp-eq".equals(kind)) {
                return Opcodes.IF_ACMPEQ;
            }
            if ("acmp-ne".equals(kind)) {
                return Opcodes.IF_ACMPNE;
            }
            if ("null".equals(kind)) {
                return Opcodes.IFNULL;
            }
            if ("non-null".equals(kind)) {
                return Opcodes.IFNONNULL;
            }
            if ("goto".equals(kind)) {
                return Opcodes.GOTO;
            }
            throw new IllegalArgumentException("unknown branch kind: " + kind);
        }

        private static void appendArgument(InsnList list, MethodNode method, int index) {
            Type[] arguments = Type.getArgumentTypes(method.desc);
            if (index < 0 || index >= arguments.length) {
                throw new IllegalArgumentException(
                        "argument index " + index + " is out of range for " + method.desc);
            }
            int slot = (method.access & Opcodes.ACC_STATIC) == 0 ? 1 : 0;
            for (int position = 0; position < index; position++) {
                slot += arguments[position].getSize();
            }
            list.add(new VarInsnNode(arguments[index].getOpcode(Opcodes.ILOAD), slot));
        }

        private static void appendArguments(InsnList list, MethodNode method) {
            int slot = (method.access & Opcodes.ACC_STATIC) == 0 ? 1 : 0;
            Type[] arguments = Type.getArgumentTypes(method.desc);
            for (Type argument : arguments) {
                list.add(new VarInsnNode(argument.getOpcode(Opcodes.ILOAD), slot));
                slot += argument.getSize();
            }
        }
    }

    private static final class Bootstrap {
        private final Handle handle;
        private final List<Object> arguments = new ArrayList<Object>();

        private Bootstrap(Handle handle) {
            this.handle = handle;
        }
    }

    private static final class Synthetic {
        private final String name;
        private final String descriptor;
        private final List<Instruction> instructions = new ArrayList<Instruction>();
        private List<Instruction> frozenInstructions;

        private Synthetic(String name, String descriptor) {
            this.name = name;
            this.descriptor = descriptor;
        }

        private void freeze() {
            frozenInstructions = Collections.unmodifiableList(
                    new ArrayList<Instruction>(instructions));
            instructions.clear();
        }
    }
}
