use mocha_bytecode::{ArrayType, BranchOp, CodeBuilder, Instruction};

use super::RetKind;

pub(super) fn build_copy_utf8() -> CodeBuilder {
    let mut c = CodeBuilder::new();
    // args: 0=String s, 1=MemorySegment buf, 2=int cap
    let done = c.new_label();
    c.iload(2).branch(BranchOp::Le, done);

    // slot 3: MemorySegment view = buf.reinterpret((long) cap);
    c.aload(1)
        .iload(2)
        .raw(Instruction::I2l)
        .invoke_interface(
            "java/lang/foreign/MemorySegment",
            "reinterpret",
            "(J)Ljava/lang/foreign/MemorySegment;",
        )
        .astore(3);

    // if (s == null) { view.set(JAVA_BYTE, 0L, (byte) 0); return; }
    let non_null = c.new_label();
    c.aload(0)
        .branch(BranchOp::NonNull, non_null)
        .aload(3)
        .get_static(
            "java/lang/foreign/ValueLayout",
            "JAVA_BYTE",
            "Ljava/lang/foreign/ValueLayout$OfByte;",
        )
        .long(0)
        .int(0)
        .invoke_interface(
            "java/lang/foreign/MemorySegment",
            "set",
            "(Ljava/lang/foreign/ValueLayout$OfByte;JB)V",
        )
        .return_void()
        .place(non_null);

    // slot 4: byte[] bytes = s.getBytes(StandardCharsets.UTF_8);
    // slot 5: int n = Math.min(bytes.length, cap - 1);
    c.aload(0)
        .get_static(
            "java/nio/charset/StandardCharsets",
            "UTF_8",
            "Ljava/nio/charset/Charset;",
        )
        .invoke_virtual(
            "java/lang/String",
            "getBytes",
            "(Ljava/nio/charset/Charset;)[B",
        )
        .astore(4)
        .aload(4)
        .raw(Instruction::Arraylength)
        .iload(2)
        .int(1)
        .isub()
        .invoke_static("java/lang/Math", "min", "(II)I")
        .istore(5);

    let skip_copy = c.new_label();
    c.iload(5)
        .branch(BranchOp::Le, skip_copy)
        .aload(4)
        .int(0)
        .aload(3)
        .get_static(
            "java/lang/foreign/ValueLayout",
            "JAVA_BYTE",
            "Ljava/lang/foreign/ValueLayout$OfByte;",
        )
        .long(0)
        .iload(5)
        .invoke_static_interface(
            "java/lang/foreign/MemorySegment",
            "copy",
            "(Ljava/lang/Object;ILjava/lang/foreign/MemorySegment;Ljava/lang/foreign/ValueLayout;JI)V",
        )
        .place(skip_copy);

    // view.set(JAVA_BYTE, (long) n, (byte) 0);
    c.aload(3)
        .get_static(
            "java/lang/foreign/ValueLayout",
            "JAVA_BYTE",
            "Ljava/lang/foreign/ValueLayout$OfByte;",
        )
        .iload(5)
        .raw(Instruction::I2l)
        .int(0)
        .invoke_interface(
            "java/lang/foreign/MemorySegment",
            "set",
            "(Ljava/lang/foreign/ValueLayout$OfByte;JB)V",
        )
        .place(done)
        .return_void();
    c
}

pub(super) fn build_take_exception(owner: &str) -> CodeBuilder {
    let mut c = CodeBuilder::new();
    // args: 0=classBuf, 1=classCap, 2=msgBuf, 3=msgCap
    // slot 4: Throwable t = (Throwable) PENDING.get();
    let has_exc = c.new_label();
    c.get_static(owner, "PENDING", "Ljava/lang/ThreadLocal;")
        .invoke_virtual("java/lang/ThreadLocal", "get", "()Ljava/lang/Object;")
        .check_cast("java/lang/Throwable")
        .astore(4)
        .aload(4)
        .branch(BranchOp::NonNull, has_exc)
        .int(0)
        .return_int()
        .place(has_exc);

    // PENDING.remove();
    c.get_static(owner, "PENDING", "Ljava/lang/ThreadLocal;")
        .invoke_virtual("java/lang/ThreadLocal", "remove", "()V");

    // copyUtf8(t.getClass().getName().replace('.', '/'), classBuf, classCap);
    c.aload(4)
        .invoke_virtual("java/lang/Object", "getClass", "()Ljava/lang/Class;")
        .invoke_virtual("java/lang/Class", "getName", "()Ljava/lang/String;")
        .int(b'.' as i32)
        .int(b'/' as i32)
        .invoke_virtual("java/lang/String", "replace", "(CC)Ljava/lang/String;")
        .aload(0)
        .iload(1)
        .invoke_static(
            owner,
            "copyUtf8",
            "(Ljava/lang/String;Ljava/lang/foreign/MemorySegment;I)V",
        );

    // String msg = t.getMessage(); if (msg == null) msg = t.toString();
    let have_msg = c.new_label();
    c.aload(4)
        .invoke_virtual("java/lang/Throwable", "getMessage", "()Ljava/lang/String;")
        .astore(5)
        .aload(5)
        .branch(BranchOp::NonNull, have_msg)
        .aload(4)
        .invoke_virtual("java/lang/Throwable", "toString", "()Ljava/lang/String;")
        .astore(5)
        .place(have_msg)
        .aload(5)
        .aload(2)
        .iload(3)
        .invoke_static(
            owner,
            "copyUtf8",
            "(Ljava/lang/String;Ljava/lang/foreign/MemorySegment;I)V",
        )
        .int(1)
        .return_int();
    c
}

pub(super) fn build_catch_handler(owner: &str, ret_kind: RetKind) -> CodeBuilder {
    let mut c = CodeBuilder::new();
    // args: 0=Throwable t, 1=MemorySegment errFlag
    c.get_static(owner, "PENDING", "Ljava/lang/ThreadLocal;")
        .aload(0)
        .invoke_virtual("java/lang/ThreadLocal", "set", "(Ljava/lang/Object;)V")
        .aload(1)
        .long(1)
        .invoke_interface(
            "java/lang/foreign/MemorySegment",
            "reinterpret",
            "(J)Ljava/lang/foreign/MemorySegment;",
        )
        .get_static(
            "java/lang/foreign/ValueLayout",
            "JAVA_BYTE",
            "Ljava/lang/foreign/ValueLayout$OfByte;",
        )
        .long(0)
        .int(1)
        .invoke_interface(
            "java/lang/foreign/MemorySegment",
            "set",
            "(Ljava/lang/foreign/ValueLayout$OfByte;JB)V",
        );
    match ret_kind {
        RetKind::Void => {
            c.return_void();
        }
        RetKind::Int => {
            c.int(0).return_int();
        }
        RetKind::Long => {
            c.long(0).return_long();
        }
        RetKind::Float => {
            c.float(0.0).return_float();
        }
        RetKind::Double => {
            c.double(0.0).return_double();
        }
    }
    c
}

pub(super) fn build_read_utf8() -> CodeBuilder {
    let mut c = CodeBuilder::new();
    let non_empty = c.new_label();
    c.iload(1)
        .branch(BranchOp::Gt, non_empty)
        .string("")
        .return_object()
        .place(non_empty);

    // byte[] bytes = seg.reinterpret((long) len).toArray(ValueLayout.JAVA_BYTE);
    // return new String(bytes, StandardCharsets.UTF_8);
    c.aload(0)
        .iload(1)
        .raw(Instruction::I2l)
        .invoke_interface(
            "java/lang/foreign/MemorySegment",
            "reinterpret",
            "(J)Ljava/lang/foreign/MemorySegment;",
        )
        .get_static(
            "java/lang/foreign/ValueLayout",
            "JAVA_BYTE",
            "Ljava/lang/foreign/ValueLayout$OfByte;",
        )
        .invoke_interface(
            "java/lang/foreign/MemorySegment",
            "toArray",
            "(Ljava/lang/foreign/ValueLayout$OfByte;)[B",
        )
        .astore(2)
        .new_object("java/lang/String")
        .dup()
        .aload(2)
        .get_static(
            "java/nio/charset/StandardCharsets",
            "UTF_8",
            "Ljava/nio/charset/Charset;",
        )
        .invoke_special(
            "java/lang/String",
            "<init>",
            "([BLjava/nio/charset/Charset;)V",
        )
        .return_object();
    c
}

pub(super) fn build_load_class(owner: &str) -> CodeBuilder {
    let mut c = CodeBuilder::new();
    // slot 1: String dotName = internalName.replace('/', '.');
    c.aload(0)
        .int(b'/' as i32)
        .int(b'.' as i32)
        .invoke_virtual("java/lang/String", "replace", "(CC)Ljava/lang/String;")
        .astore(1);

    // slot 2: ClassLoader loader = Thread.currentThread().getContextClassLoader();
    let try_start = c.new_label();
    let try_end = c.new_label();
    let catch_lbl = c.new_label();
    let fallback = c.new_label();

    c.invoke_static("java/lang/Thread", "currentThread", "()Ljava/lang/Thread;")
        .invoke_virtual(
            "java/lang/Thread",
            "getContextClassLoader",
            "()Ljava/lang/ClassLoader;",
        )
        .astore(2)
        .aload(2)
        .branch(BranchOp::Null, fallback)
        .place(try_start)
        .aload(1)
        .int(0)
        .aload(2)
        .invoke_static(
            "java/lang/Class",
            "forName",
            "(Ljava/lang/String;ZLjava/lang/ClassLoader;)Ljava/lang/Class;",
        )
        .place(try_end)
        .return_object()
        .place(catch_lbl)
        .pop()
        .place(fallback)
        .aload(1)
        .int(0)
        .class(owner)
        .invoke_virtual("java/lang/Class", "getClassLoader", "()Ljava/lang/ClassLoader;")
        .invoke_static(
            "java/lang/Class",
            "forName",
            "(Ljava/lang/String;ZLjava/lang/ClassLoader;)Ljava/lang/Class;",
        )
        .return_object()
        .try_catch(try_start, try_end, catch_lbl, Some("java/lang/Throwable"));
    c
}

pub(super) fn build_parse_type(owner: &str) -> CodeBuilder {
    let mut c = CodeBuilder::new();
    // args: 0=String desc, 1=int[] pos
    // slot 2: int p = pos[0];
    // slot 3: char ch = desc.charAt(p);
    // pos[0] = p + 1;
    c.aload(1)
        .int(0)
        .raw(Instruction::Iaload)
        .istore(2)
        .aload(0)
        .iload(2)
        .invoke_virtual("java/lang/String", "charAt", "(I)C")
        .istore(3)
        .aload(1)
        .int(0)
        .iload(2)
        .int(1)
        .iadd()
        .raw(Instruction::Iastore);

    let prims: &[(i32, &str)] = &[
        (b'V' as i32, "java/lang/Void"),
        (b'Z' as i32, "java/lang/Boolean"),
        (b'B' as i32, "java/lang/Byte"),
        (b'S' as i32, "java/lang/Short"),
        (b'C' as i32, "java/lang/Character"),
        (b'I' as i32, "java/lang/Integer"),
        (b'J' as i32, "java/lang/Long"),
        (b'F' as i32, "java/lang/Float"),
        (b'D' as i32, "java/lang/Double"),
    ];
    for &(ch, wrapper) in prims {
        let next = c.new_label();
        c.iload(3)
            .int(ch)
            .branch(BranchOp::ICmpNe, next)
            .get_static(wrapper, "TYPE", "Ljava/lang/Class;")
            .return_object()
            .place(next);
    }

    // Object: L...;
    let not_obj = c.new_label();
    c.iload(3)
        .int(b'L' as i32)
        .branch(BranchOp::ICmpNe, not_obj)
        .aload(0)
        .int(b';' as i32)
        .iload(2)
        .int(1)
        .iadd()
        .invoke_virtual("java/lang/String", "indexOf", "(II)I")
        .istore(4)
        .aload(1)
        .int(0)
        .iload(4)
        .int(1)
        .iadd()
        .raw(Instruction::Iastore)
        .aload(0)
        .iload(2)
        .int(1)
        .iadd()
        .iload(4)
        .invoke_virtual("java/lang/String", "substring", "(II)Ljava/lang/String;")
        .invoke_static(owner, "loadClass", "(Ljava/lang/String;)Ljava/lang/Class;")
        .return_object()
        .place(not_obj);

    // Array: [... -> Array.newInstance(parseType(desc, pos), 0).getClass()
    c.aload(0)
        .aload(1)
        .invoke_static(owner, "parseType", "(Ljava/lang/String;[I)Ljava/lang/Class;")
        .int(0)
        .invoke_static(
            "java/lang/reflect/Array",
            "newInstance",
            "(Ljava/lang/Class;I)Ljava/lang/Object;",
        )
        .invoke_virtual("java/lang/Object", "getClass", "()Ljava/lang/Class;")
        .return_object();
    c
}

pub(super) fn build_parse_param_types(owner: &str) -> CodeBuilder {
    let mut c = CodeBuilder::new();
    // slot 1: ArrayList list = new ArrayList();
    // slot 2: int[] pos = new int[] { 1 }; // skip '('
    c.new_object("java/util/ArrayList")
        .dup()
        .invoke_special("java/util/ArrayList", "<init>", "()V")
        .astore(1)
        .int(1)
        .raw(Instruction::Newarray(ArrayType::Int))
        .dup()
        .int(0)
        .int(1)
        .raw(Instruction::Iastore)
        .astore(2);

    let loop_head = c.new_label();
    let loop_done = c.new_label();
    c.place(loop_head)
        .aload(0)
        .aload(2)
        .int(0)
        .raw(Instruction::Iaload)
        .invoke_virtual("java/lang/String", "charAt", "(I)C")
        .int(b')' as i32)
        .branch(BranchOp::ICmpEq, loop_done)
        .aload(1)
        .aload(0)
        .aload(2)
        .invoke_static(owner, "parseType", "(Ljava/lang/String;[I)Ljava/lang/Class;")
        .invoke_virtual("java/util/ArrayList", "add", "(Ljava/lang/Object;)Z")
        .pop()
        .goto(loop_head)
        .place(loop_done);

    c.aload(1)
        .aload(1)
        .invoke_virtual("java/util/ArrayList", "size", "()I")
        .new_array("java/lang/Class")
        .invoke_virtual(
            "java/util/ArrayList",
            "toArray",
            "([Ljava/lang/Object;)[Ljava/lang/Object;",
        )
        .check_cast("[Ljava/lang/Class;")
        .return_object();
    c
}

pub(super) fn build_parse_return_type(owner: &str) -> CodeBuilder {
    let mut c = CodeBuilder::new();
    // int idx = desc.indexOf(')') + 1;
    // int[] pos = new int[] { idx };
    // return parseType(desc, pos);
    c.aload(0)
        .int(b')' as i32)
        .invoke_virtual("java/lang/String", "indexOf", "(I)I")
        .int(1)
        .iadd()
        .istore(1)
        .int(1)
        .raw(Instruction::Newarray(ArrayType::Int))
        .dup()
        .int(0)
        .iload(1)
        .raw(Instruction::Iastore)
        .astore(2)
        .aload(0)
        .aload(2)
        .invoke_static(owner, "parseType", "(Ljava/lang/String;[I)Ljava/lang/Class;")
        .return_object();
    c
}

pub(super) fn build_layout_for_class() -> CodeBuilder {
    let mut c = CodeBuilder::new();
    let cases: &[(&str, &str, &str)] = &[
        ("java/lang/Boolean", "JAVA_BOOLEAN", "Ljava/lang/foreign/ValueLayout$OfBoolean;"),
        ("java/lang/Byte", "JAVA_BYTE", "Ljava/lang/foreign/ValueLayout$OfByte;"),
        ("java/lang/Short", "JAVA_SHORT", "Ljava/lang/foreign/ValueLayout$OfShort;"),
        ("java/lang/Character", "JAVA_CHAR", "Ljava/lang/foreign/ValueLayout$OfChar;"),
        ("java/lang/Integer", "JAVA_INT", "Ljava/lang/foreign/ValueLayout$OfInt;"),
        ("java/lang/Long", "JAVA_LONG", "Ljava/lang/foreign/ValueLayout$OfLong;"),
        ("java/lang/Float", "JAVA_FLOAT", "Ljava/lang/foreign/ValueLayout$OfFloat;"),
        ("java/lang/Double", "JAVA_DOUBLE", "Ljava/lang/foreign/ValueLayout$OfDouble;"),
    ];
    for &(wrapper, field, desc) in cases {
        let next = c.new_label();
        c.aload(0)
            .get_static(wrapper, "TYPE", "Ljava/lang/Class;")
            .branch(BranchOp::ACmpNe, next)
            .get_static("java/lang/foreign/ValueLayout", field, desc)
            .return_object()
            .place(next);
    }
    c.get_static(
        "java/lang/foreign/ValueLayout",
        "ADDRESS",
        "Ljava/lang/foreign/AddressLayout;",
    )
    .return_object();
    c
}

pub(super) fn build_catch_handler_for(owner: &str) -> CodeBuilder {
    let mut c = CodeBuilder::new();
    // args: 0 = Class retType
    // slot 1 = Lookup lookup = MethodHandles.lookup();
    c.invoke_static(
        "java/lang/invoke/MethodHandles",
        "lookup",
        "()Ljava/lang/invoke/MethodHandles$Lookup;",
    )
    .astore(1);

    let cases: &[(&str, &str)] = &[
        ("java/lang/Void", "catchV"),
        ("java/lang/Boolean", "catchZ"),
        ("java/lang/Byte", "catchB"),
        ("java/lang/Short", "catchS"),
        ("java/lang/Character", "catchC"),
        ("java/lang/Integer", "catchI"),
        ("java/lang/Long", "catchJ"),
        ("java/lang/Float", "catchF"),
        ("java/lang/Double", "catchD"),
    ];
    for &(wrapper, name) in cases {
        let next = c.new_label();
        c.aload(0)
            .get_static(wrapper, "TYPE", "Ljava/lang/Class;")
            .branch(BranchOp::ACmpNe, next)
            .aload(1)
            .class(owner)
            .string(name)
            .aload(0)
            .class("java/lang/Throwable")
            .int(1)
            .new_array("java/lang/Class")
            .dup()
            .int(0)
            .class("java/lang/foreign/MemorySegment")
            .raw(Instruction::Aastore)
            .invoke_static(
                "java/lang/invoke/MethodType",
                "methodType",
                "(Ljava/lang/Class;Ljava/lang/Class;[Ljava/lang/Class;)Ljava/lang/invoke/MethodType;",
            )
            .invoke_virtual(
                "java/lang/invoke/MethodHandles$Lookup",
                "findStatic",
                "(Ljava/lang/Class;Ljava/lang/String;Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/MethodHandle;",
            )
            .return_object()
            .place(next);
    }
    // Fallback to catchJ
    c.aload(1)
        .class(owner)
        .string("catchJ")
        .get_static("java/lang/Long", "TYPE", "Ljava/lang/Class;")
        .class("java/lang/Throwable")
        .int(1)
        .new_array("java/lang/Class")
        .dup()
        .int(0)
        .class("java/lang/foreign/MemorySegment")
        .raw(Instruction::Aastore)
        .invoke_static(
            "java/lang/invoke/MethodType",
            "methodType",
            "(Ljava/lang/Class;Ljava/lang/Class;[Ljava/lang/Class;)Ljava/lang/invoke/MethodType;",
        )
        .invoke_virtual(
            "java/lang/invoke/MethodHandles$Lookup",
            "findStatic",
            "(Ljava/lang/Class;Ljava/lang/String;Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/MethodHandle;",
        )
        .return_object();
    c
}
