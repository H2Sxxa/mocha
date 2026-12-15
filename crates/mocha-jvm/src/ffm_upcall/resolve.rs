use mocha_bytecode::{ArrayType, BranchOp, CodeBuilder, Instruction};

pub(super) fn build_resolve_method_handle(owner: &str) -> CodeBuilder {
    let mut c = CodeBuilder::new();
    // args: 0=clsName, 1=name, 2=desc, 3=kind
    // slot 4: Class cls = loadClass(clsName);
    // slot 5: Lookup pub = MethodHandles.publicLookup();
    c.aload(0)
        .invoke_static(owner, "loadClass", "(Ljava/lang/String;)Ljava/lang/Class;")
        .astore(4)
        .invoke_static(
            "java/lang/invoke/MethodHandles",
            "publicLookup",
            "()Ljava/lang/invoke/MethodHandles$Lookup;",
        )
        .astore(5);

    // kind 0 (StaticMethod) or 1 (InstanceMethod)
    let check_field = c.new_label();
    c.iload(3).int(1).branch(BranchOp::ICmpGt, check_field);

    // slot 6: Class[] ptypes = parseParamTypes(desc);
    // slot 7: Class rtype = parseReturnType(desc);
    // slot 8: MethodType mt = MethodType.methodType(rtype, ptypes);
    c.aload(2)
        .invoke_static(owner, "parseParamTypes", "(Ljava/lang/String;)[Ljava/lang/Class;")
        .astore(6)
        .aload(2)
        .invoke_static(owner, "parseReturnType", "(Ljava/lang/String;)Ljava/lang/Class;")
        .astore(7)
        .aload(7)
        .aload(6)
        .invoke_static(
            "java/lang/invoke/MethodType",
            "methodType",
            "(Ljava/lang/Class;[Ljava/lang/Class;)Ljava/lang/invoke/MethodType;",
        )
        .astore(8);

    let m_try_start = c.new_label();
    let m_try_end = c.new_label();
    let m_catch = c.new_label();
    let is_virtual = c.new_label();
    c.place(m_try_start)
        .iload(3)
        .branch(BranchOp::Ne, is_virtual)
        .aload(5)
        .aload(4)
        .aload(1)
        .aload(8)
        .invoke_virtual(
            "java/lang/invoke/MethodHandles$Lookup",
            "findStatic",
            "(Ljava/lang/Class;Ljava/lang/String;Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/MethodHandle;",
        )
        .return_object()
        .place(is_virtual)
        .aload(5)
        .aload(4)
        .aload(1)
        .aload(8)
        .invoke_virtual(
            "java/lang/invoke/MethodHandles$Lookup",
            "findVirtual",
            "(Ljava/lang/Class;Ljava/lang/String;Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/MethodHandle;",
        )
        .place(m_try_end)
        .return_object()
        .place(m_catch)
        .pop();

    // Reflection fallback for non-public methods: Method m = cls.getDeclaredMethod(name, ptypes); m.setAccessible(true); return MethodHandles.lookup().unreflect(m);
    c.aload(4)
        .aload(1)
        .aload(6)
        .invoke_virtual(
            "java/lang/Class",
            "getDeclaredMethod",
            "(Ljava/lang/String;[Ljava/lang/Class;)Ljava/lang/reflect/Method;",
        )
        .astore(9)
        .aload(9)
        .int(1)
        .invoke_virtual("java/lang/reflect/Method", "setAccessible", "(Z)V")
        .invoke_static(
            "java/lang/invoke/MethodHandles",
            "lookup",
            "()Ljava/lang/invoke/MethodHandles$Lookup;",
        )
        .aload(9)
        .invoke_virtual(
            "java/lang/invoke/MethodHandles$Lookup",
            "unreflect",
            "(Ljava/lang/reflect/Method;)Ljava/lang/invoke/MethodHandle;",
        )
        .return_object()
        .try_catch(m_try_start, m_try_end, m_catch, Some("java/lang/Throwable"));

    // kind 2..=5: fields (2=StaticGet, 3=StaticSet, 4=InstanceGet, 5=InstanceSet)
    let check_ctor = c.new_label();
    c.place(check_field)
        .iload(3)
        .int(5)
        .branch(BranchOp::ICmpGt, check_ctor);

    // slot 6: Class ft = parseType(desc, new int[]{0});
    c.aload(2)
        .int(1)
        .raw(Instruction::Newarray(ArrayType::Int))
        .invoke_static(owner, "parseType", "(Ljava/lang/String;[I)Ljava/lang/Class;")
        .astore(6);

    let f_try_start = c.new_label();
    let f_try_end = c.new_label();
    let f_catch = c.new_label();
    let k3 = c.new_label();
    let k4 = c.new_label();
    let k5 = c.new_label();
    c.place(f_try_start)
        .iload(3)
        .int(2)
        .branch(BranchOp::ICmpNe, k3)
        .aload(5)
        .aload(4)
        .aload(1)
        .aload(6)
        .invoke_virtual(
            "java/lang/invoke/MethodHandles$Lookup",
            "findStaticGetter",
            "(Ljava/lang/Class;Ljava/lang/String;Ljava/lang/Class;)Ljava/lang/invoke/MethodHandle;",
        )
        .return_object()
        .place(k3)
        .iload(3)
        .int(3)
        .branch(BranchOp::ICmpNe, k4)
        .aload(5)
        .aload(4)
        .aload(1)
        .aload(6)
        .invoke_virtual(
            "java/lang/invoke/MethodHandles$Lookup",
            "findStaticSetter",
            "(Ljava/lang/Class;Ljava/lang/String;Ljava/lang/Class;)Ljava/lang/invoke/MethodHandle;",
        )
        .return_object()
        .place(k4)
        .iload(3)
        .int(4)
        .branch(BranchOp::ICmpNe, k5)
        .aload(5)
        .aload(4)
        .aload(1)
        .aload(6)
        .invoke_virtual(
            "java/lang/invoke/MethodHandles$Lookup",
            "findGetter",
            "(Ljava/lang/Class;Ljava/lang/String;Ljava/lang/Class;)Ljava/lang/invoke/MethodHandle;",
        )
        .return_object()
        .place(k5)
        .aload(5)
        .aload(4)
        .aload(1)
        .aload(6)
        .invoke_virtual(
            "java/lang/invoke/MethodHandles$Lookup",
            "findSetter",
            "(Ljava/lang/Class;Ljava/lang/String;Ljava/lang/Class;)Ljava/lang/invoke/MethodHandle;",
        )
        .place(f_try_end)
        .return_object()
        .place(f_catch)
        .pop();

    // Reflection fallback for non-public fields
    let is_setter = c.new_label();
    c.aload(4)
        .aload(1)
        .invoke_virtual(
            "java/lang/Class",
            "getDeclaredField",
            "(Ljava/lang/String;)Ljava/lang/reflect/Field;",
        )
        .astore(9)
        .aload(9)
        .int(1)
        .invoke_virtual("java/lang/reflect/Field", "setAccessible", "(Z)V")
        .iload(3)
        .int(3)
        .branch(BranchOp::ICmpEq, is_setter)
        .iload(3)
        .int(5)
        .branch(BranchOp::ICmpEq, is_setter)
        .invoke_static(
            "java/lang/invoke/MethodHandles",
            "lookup",
            "()Ljava/lang/invoke/MethodHandles$Lookup;",
        )
        .aload(9)
        .invoke_virtual(
            "java/lang/invoke/MethodHandles$Lookup",
            "unreflectGetter",
            "(Ljava/lang/reflect/Field;)Ljava/lang/invoke/MethodHandle;",
        )
        .return_object()
        .place(is_setter)
        .invoke_static(
            "java/lang/invoke/MethodHandles",
            "lookup",
            "()Ljava/lang/invoke/MethodHandles$Lookup;",
        )
        .aload(9)
        .invoke_virtual(
            "java/lang/invoke/MethodHandles$Lookup",
            "unreflectSetter",
            "(Ljava/lang/reflect/Field;)Ljava/lang/invoke/MethodHandle;",
        )
        .return_object()
        .try_catch(f_try_start, f_try_end, f_catch, Some("java/lang/Throwable"));

    // kind 6: Constructor
    c.place(check_ctor)
        .aload(2)
        .invoke_static(owner, "parseParamTypes", "(Ljava/lang/String;)[Ljava/lang/Class;")
        .astore(6)
        .get_static("java/lang/Void", "TYPE", "Ljava/lang/Class;")
        .aload(6)
        .invoke_static(
            "java/lang/invoke/MethodType",
            "methodType",
            "(Ljava/lang/Class;[Ljava/lang/Class;)Ljava/lang/invoke/MethodType;",
        )
        .astore(8);

    let c_try_start = c.new_label();
    let c_try_end = c.new_label();
    let c_catch = c.new_label();
    c.place(c_try_start)
        .aload(5)
        .aload(4)
        .aload(8)
        .invoke_virtual(
            "java/lang/invoke/MethodHandles$Lookup",
            "findConstructor",
            "(Ljava/lang/Class;Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/MethodHandle;",
        )
        .place(c_try_end)
        .return_object()
        .place(c_catch)
        .pop()
        .aload(4)
        .aload(6)
        .invoke_virtual(
            "java/lang/Class",
            "getDeclaredConstructor",
            "([Ljava/lang/Class;)Ljava/lang/reflect/Constructor;",
        )
        .astore(9)
        .aload(9)
        .int(1)
        .invoke_virtual("java/lang/reflect/Constructor", "setAccessible", "(Z)V")
        .invoke_static(
            "java/lang/invoke/MethodHandles",
            "lookup",
            "()Ljava/lang/invoke/MethodHandles$Lookup;",
        )
        .aload(9)
        .invoke_virtual(
            "java/lang/invoke/MethodHandles$Lookup",
            "unreflectConstructor",
            "(Ljava/lang/reflect/Constructor;)Ljava/lang/invoke/MethodHandle;",
        )
        .return_object()
        .try_catch(c_try_start, c_try_end, c_catch, Some("java/lang/Throwable"));
    c
}

pub(super) fn build_adapt_and_wrap(owner: &str) -> CodeBuilder {
    let mut c = CodeBuilder::new();
    // args: 0 = MethodHandle mh, 1 = boolean addErrFlag
    // slot 2: MethodType mt = mh.type();
    // slot 3: int pc = mt.parameterCount();
    // slot 4: int i = 0;
    c.aload(0)
        .invoke_virtual(
            "java/lang/invoke/MethodHandle",
            "type",
            "()Ljava/lang/invoke/MethodType;",
        )
        .astore(2)
        .aload(2)
        .invoke_virtual("java/lang/invoke/MethodType", "parameterCount", "()I")
        .istore(3)
        .int(0)
        .istore(4);

    let loop_head = c.new_label();
    let loop_done = c.new_label();
    let next_param = c.new_label();
    c.place(loop_head)
        .iload(4)
        .iload(3)
        .branch(BranchOp::ICmpGe, loop_done)
        .aload(2)
        .iload(4)
        .invoke_virtual("java/lang/invoke/MethodType", "parameterType", "(I)Ljava/lang/Class;")
        .astore(5)
        .aload(5)
        .invoke_virtual("java/lang/Class", "isPrimitive", "()Z")
        .branch(BranchOp::Ne, next_param);

    // Non-primitive param: filter with HANDLE_GET_MH.asType(MethodType.methodType(ptype, long.class))
    c.aload(0)
        .iload(4)
        .int(1)
        .new_array("java/lang/invoke/MethodHandle")
        .dup()
        .int(0)
        .get_static(owner, "HANDLE_GET_MH", "Ljava/lang/invoke/MethodHandle;")
        .aload(5)
        .get_static("java/lang/Long", "TYPE", "Ljava/lang/Class;")
        .invoke_static(
            "java/lang/invoke/MethodType",
            "methodType",
            "(Ljava/lang/Class;Ljava/lang/Class;)Ljava/lang/invoke/MethodType;",
        )
        .invoke_virtual(
            "java/lang/invoke/MethodHandle",
            "asType",
            "(Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/MethodHandle;",
        )
        .raw(Instruction::Aastore)
        .invoke_static(
            "java/lang/invoke/MethodHandles",
            "filterArguments",
            "(Ljava/lang/invoke/MethodHandle;I[Ljava/lang/invoke/MethodHandle;)Ljava/lang/invoke/MethodHandle;",
        )
        .astore(0);

    c.place(next_param)
        .iload(4)
        .int(1)
        .iadd()
        .istore(4)
        .goto(loop_head)
        .place(loop_done);

    // Return type: if (!rtype.isPrimitive()) mh = filterReturnValue(mh, HANDLE_PUT_MH.asType(methodType(long.class, rtype)));
    let ret_prim = c.new_label();
    c.aload(0)
        .invoke_virtual(
            "java/lang/invoke/MethodHandle",
            "type",
            "()Ljava/lang/invoke/MethodType;",
        )
        .invoke_virtual("java/lang/invoke/MethodType", "returnType", "()Ljava/lang/Class;")
        .astore(6)
        .aload(6)
        .invoke_virtual("java/lang/Class", "isPrimitive", "()Z")
        .branch(BranchOp::Ne, ret_prim)
        .aload(0)
        .get_static(owner, "HANDLE_PUT_MH", "Ljava/lang/invoke/MethodHandle;")
        .get_static("java/lang/Long", "TYPE", "Ljava/lang/Class;")
        .aload(6)
        .invoke_static(
            "java/lang/invoke/MethodType",
            "methodType",
            "(Ljava/lang/Class;Ljava/lang/Class;)Ljava/lang/invoke/MethodType;",
        )
        .invoke_virtual(
            "java/lang/invoke/MethodHandle",
            "asType",
            "(Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/MethodHandle;",
        )
        .invoke_static(
            "java/lang/invoke/MethodHandles",
            "filterReturnValue",
            "(Ljava/lang/invoke/MethodHandle;Ljava/lang/invoke/MethodHandle;)Ljava/lang/invoke/MethodHandle;",
        )
        .astore(0)
        .get_static("java/lang/Long", "TYPE", "Ljava/lang/Class;")
        .astore(6)
        .place(ret_prim);

    // if (addErrFlag) {
    //   mh = MethodHandles.dropArguments(mh, 0, new Class[] { MemorySegment.class });
    //   mh = MethodHandles.catchException(mh, Throwable.class, catchHandlerFor(rtype));
    // }
    let skip_wrap = c.new_label();
    c.iload(1)
        .branch(BranchOp::Eq, skip_wrap)
        .aload(0)
        .int(0)
        .int(1)
        .new_array("java/lang/Class")
        .dup()
        .int(0)
        .class("java/lang/foreign/MemorySegment")
        .raw(Instruction::Aastore)
        .invoke_static(
            "java/lang/invoke/MethodHandles",
            "dropArguments",
            "(Ljava/lang/invoke/MethodHandle;I[Ljava/lang/Class;)Ljava/lang/invoke/MethodHandle;",
        )
        .class("java/lang/Throwable")
        .aload(6)
        .invoke_static(
            owner,
            "catchHandlerFor",
            "(Ljava/lang/Class;)Ljava/lang/invoke/MethodHandle;",
        )
        .invoke_static(
            "java/lang/invoke/MethodHandles",
            "catchException",
            "(Ljava/lang/invoke/MethodHandle;Ljava/lang/Class;Ljava/lang/invoke/MethodHandle;)Ljava/lang/invoke/MethodHandle;",
        )
        .astore(0)
        .place(skip_wrap);

    c.aload(0).return_object();
    c
}

pub(super) fn build_store_dynamic_method(owner: &str) -> CodeBuilder {
    let mut c = CodeBuilder::new();
    // slot 1: int id = METHOD_COUNT;
    c.get_static(owner, "METHOD_COUNT", "I").istore(1);

    // if (id >= METHODS.length) grow 2x
    let no_grow = c.new_label();
    c.iload(1)
        .get_static(owner, "METHODS", "[Ljava/lang/invoke/MethodHandle;")
        .raw(Instruction::Arraylength)
        .branch(BranchOp::ICmpLt, no_grow)
        .get_static(owner, "METHODS", "[Ljava/lang/invoke/MethodHandle;")
        .get_static(owner, "METHODS", "[Ljava/lang/invoke/MethodHandle;")
        .raw(Instruction::Arraylength)
        .int(2)
        .imul()
        .invoke_static(
            "java/util/Arrays",
            "copyOf",
            "([Ljava/lang/Object;I)[Ljava/lang/Object;",
        )
        .check_cast("[Ljava/lang/invoke/MethodHandle;")
        .put_static(owner, "METHODS", "[Ljava/lang/invoke/MethodHandle;")
        .place(no_grow);

    c.get_static(owner, "METHODS", "[Ljava/lang/invoke/MethodHandle;")
        .iload(1)
        .aload(0)
        .raw(Instruction::Aastore)
        .iload(1)
        .int(1)
        .iadd()
        .put_static(owner, "METHOD_COUNT", "I")
        .iload(1)
        .return_int();
    c
}
