use mocha_bytecode::{BranchOp, CodeBuilder, Instruction};

use super::RetKind;

pub(super) fn build_register_method(owner: &str) -> CodeBuilder {
    let mut c = CodeBuilder::new();
    // args: 0=errFlag, 1=clsPtr, 2=clsLen, 3=namePtr, 4=nameLen, 5=descPtr, 6=descLen, 7=kind, 8=mode
    let try_start = c.new_label();
    let try_end = c.new_label();
    let catch_lbl = c.new_label();

    c.place(try_start)
        // slot 9: String clsName = readUtf8(clsPtr, clsLen);
        .aload(1)
        .iload(2)
        .invoke_static(
            owner,
            "readUtf8",
            "(Ljava/lang/foreign/MemorySegment;I)Ljava/lang/String;",
        )
        .astore(9)
        // slot 10: String memberName = readUtf8(namePtr, nameLen);
        .aload(3)
        .iload(4)
        .invoke_static(
            owner,
            "readUtf8",
            "(Ljava/lang/foreign/MemorySegment;I)Ljava/lang/String;",
        )
        .astore(10)
        // slot 11: String desc = readUtf8(descPtr, descLen);
        .aload(5)
        .iload(6)
        .invoke_static(
            owner,
            "readUtf8",
            "(Ljava/lang/foreign/MemorySegment;I)Ljava/lang/String;",
        )
        .astore(11)
        // slot 12: MethodHandle mh = resolveMethodHandle(clsName, memberName, desc, kind);
        .aload(9)
        .aload(10)
        .aload(11)
        .iload(7)
        .invoke_static(
            owner,
            "resolveMethodHandle",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;I)Ljava/lang/invoke/MethodHandle;",
        )
        .astore(12);

    // If mode == 1 (DynamicTrampoline): adapt without errFlag, store in METHODS[], return id.
    let direct_mode = c.new_label();
    c.iload(8)
        .int(1)
        .branch(BranchOp::ICmpNe, direct_mode)
        .aload(12)
        .int(0)
        .invoke_static(
            owner,
            "adaptAndWrap",
            "(Ljava/lang/invoke/MethodHandle;Z)Ljava/lang/invoke/MethodHandle;",
        )
        .invoke_static(owner, "storeDynamicMethod", "(Ljava/lang/invoke/MethodHandle;)I")
        .raw(Instruction::I2l)
        .return_long();

    // mode == 0 (DirectStub): adapt WITH errFlag + catchException, build FunctionDescriptor, LINKER.upcallStub(...).address()
    c.place(direct_mode)
        .aload(12)
        .int(1)
        .invoke_static(
            owner,
            "adaptAndWrap",
            "(Ljava/lang/invoke/MethodHandle;Z)Ljava/lang/invoke/MethodHandle;",
        )
        .astore(12)
        // slot 13: MethodType mt = mh.type();
        // slot 14: int pc = mt.parameterCount();
        // slot 15: MemoryLayout[] layouts = new MemoryLayout[pc];
        .aload(12)
        .invoke_virtual(
            "java/lang/invoke/MethodHandle",
            "type",
            "()Ljava/lang/invoke/MethodType;",
        )
        .astore(13)
        .aload(13)
        .invoke_virtual("java/lang/invoke/MethodType", "parameterCount", "()I")
        .istore(14)
        .iload(14)
        .new_array("java/lang/foreign/MemoryLayout")
        .astore(15)
        .int(0)
        .istore(16);

    let l_loop = c.new_label();
    let l_done = c.new_label();
    c.place(l_loop)
        .iload(16)
        .iload(14)
        .branch(BranchOp::ICmpGe, l_done)
        .aload(15)
        .iload(16)
        .aload(13)
        .iload(16)
        .invoke_virtual("java/lang/invoke/MethodType", "parameterType", "(I)Ljava/lang/Class;")
        .invoke_static(
            owner,
            "layoutForClass",
            "(Ljava/lang/Class;)Ljava/lang/foreign/MemoryLayout;",
        )
        .raw(Instruction::Aastore)
        .iload(16)
        .int(1)
        .iadd()
        .istore(16)
        .goto(l_loop)
        .place(l_done);

    // slot 17: FunctionDescriptor fdesc
    let non_void = c.new_label();
    let after_fdesc = c.new_label();
    c.aload(13)
        .invoke_virtual("java/lang/invoke/MethodType", "returnType", "()Ljava/lang/Class;")
        .get_static("java/lang/Void", "TYPE", "Ljava/lang/Class;")
        .branch(BranchOp::ACmpNe, non_void)
        .aload(15)
        .invoke_static_interface(
            "java/lang/foreign/FunctionDescriptor",
            "ofVoid",
            "([Ljava/lang/foreign/MemoryLayout;)Ljava/lang/foreign/FunctionDescriptor;",
        )
        .astore(17)
        .goto(after_fdesc)
        .place(non_void)
        .aload(13)
        .invoke_virtual("java/lang/invoke/MethodType", "returnType", "()Ljava/lang/Class;")
        .invoke_static(
            owner,
            "layoutForClass",
            "(Ljava/lang/Class;)Ljava/lang/foreign/MemoryLayout;",
        )
        .aload(15)
        .invoke_static_interface(
            "java/lang/foreign/FunctionDescriptor",
            "of",
            "(Ljava/lang/foreign/MemoryLayout;[Ljava/lang/foreign/MemoryLayout;)Ljava/lang/foreign/FunctionDescriptor;",
        )
        .astore(17)
        .place(after_fdesc);

    // return LINKER.upcallStub(mh, fdesc, ARENA).address();
    c.get_static(owner, "LINKER", "Ljava/lang/foreign/Linker;")
        .aload(12)
        .aload(17)
        .get_static(owner, "ARENA", "Ljava/lang/foreign/Arena;")
        .int(0)
        .new_array("java/lang/foreign/Linker$Option")
        .invoke_interface(
            "java/lang/foreign/Linker",
            "upcallStub",
            "(Ljava/lang/invoke/MethodHandle;Ljava/lang/foreign/FunctionDescriptor;Ljava/lang/foreign/Arena;[Ljava/lang/foreign/Linker$Option;)Ljava/lang/foreign/MemorySegment;",
        )
        .invoke_interface("java/lang/foreign/MemorySegment", "address", "()J")
        .place(try_end)
        .return_long();

    // catch (Throwable t) { return catchJ(t, errFlag); }
    c.place(catch_lbl)
        .aload(0)
        .invoke_static(
            owner,
            "catchJ",
            "(Ljava/lang/Throwable;Ljava/lang/foreign/MemorySegment;)J",
        )
        .return_long()
        .try_catch(try_start, try_end, catch_lbl, Some("java/lang/Throwable"));
    c
}

pub(super) fn build_trampoline(owner: &str, invoke_desc: &str, ret_kind: RetKind) -> CodeBuilder {
    let mut c = CodeBuilder::new();
    // args: 0=MemorySegment errFlag, 1=int id, 2..3=long a, (optional 4=int b)
    let try_start = c.new_label();
    let try_end = c.new_label();
    let catch_lbl = c.new_label();

    c.place(try_start)
        .get_static(owner, "METHODS", "[Ljava/lang/invoke/MethodHandle;")
        .iload(1)
        .raw(Instruction::Aaload)
        .lload(2);
    if invoke_desc.starts_with("(JI)") {
        c.iload(4);
    }
    c.invoke_virtual("java/lang/invoke/MethodHandle", "invokeExact", invoke_desc)
        .place(try_end);

    match ret_kind {
        RetKind::Void => {
            c.return_void();
        }
        RetKind::Int => {
            c.return_int();
        }
        RetKind::Long => {
            c.return_long();
        }
        RetKind::Float => {
            c.return_float();
        }
        RetKind::Double => {
            c.return_double();
        }
    }

    c.place(catch_lbl).aload(0);
    match ret_kind {
        RetKind::Void => {
            c.invoke_static(
                owner,
                "catchV",
                "(Ljava/lang/Throwable;Ljava/lang/foreign/MemorySegment;)V",
            )
            .return_void();
        }
        RetKind::Int => {
            c.invoke_static(
                owner,
                "catchI",
                "(Ljava/lang/Throwable;Ljava/lang/foreign/MemorySegment;)I",
            )
            .return_int();
        }
        RetKind::Long => {
            c.invoke_static(
                owner,
                "catchJ",
                "(Ljava/lang/Throwable;Ljava/lang/foreign/MemorySegment;)J",
            )
            .return_long();
        }
        RetKind::Float => {
            c.invoke_static(
                owner,
                "catchF",
                "(Ljava/lang/Throwable;Ljava/lang/foreign/MemorySegment;)F",
            )
            .return_float();
        }
        RetKind::Double => {
            c.invoke_static(
                owner,
                "catchD",
                "(Ljava/lang/Throwable;Ljava/lang/foreign/MemorySegment;)D",
            )
            .return_double();
        }
    }
    c.try_catch(try_start, try_end, catch_lbl, Some("java/lang/Throwable"));
    c
}

fn emit_stub(
    c: &mut CodeBuilder,
    owner: &str,
    lookup_slot: u16,
    method_name: &str,
    ret_layout: Option<(&str, &str)>,
    param_layouts: &[(&str, &str)],
    ret_class: &str,
    param_classes: &[&str],
) {
    // Lookup.findStatic(FfmUpcallRuntime.class, method_name, MethodType.methodType(ret, params))
    c.get_static(owner, "LINKER", "Ljava/lang/foreign/Linker;")
        .aload(lookup_slot)
        .class(owner)
        .string(method_name);
    emit_class_const(c, ret_class);
    c.int(param_classes.len() as i32)
        .new_array("java/lang/Class");
    for (i, pc) in param_classes.iter().enumerate() {
        c.dup().int(i as i32);
        emit_class_const(c, pc);
        c.raw(Instruction::Aastore);
    }
    c.invoke_static(
        "java/lang/invoke/MethodType",
        "methodType",
        "(Ljava/lang/Class;[Ljava/lang/Class;)Ljava/lang/invoke/MethodType;",
    )
    .invoke_virtual(
        "java/lang/invoke/MethodHandles$Lookup",
        "findStatic",
        "(Ljava/lang/Class;Ljava/lang/String;Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/MethodHandle;",
    );

    // FunctionDescriptor
    if let Some((r_field, r_desc)) = ret_layout {
        c.get_static("java/lang/foreign/ValueLayout", r_field, r_desc);
    }
    c.int(param_layouts.len() as i32)
        .new_array("java/lang/foreign/MemoryLayout");
    for (i, &(p_field, p_desc)) in param_layouts.iter().enumerate() {
        c.dup()
            .int(i as i32)
            .get_static("java/lang/foreign/ValueLayout", p_field, p_desc)
            .raw(Instruction::Aastore);
    }
    if ret_layout.is_some() {
        c.invoke_static_interface(
            "java/lang/foreign/FunctionDescriptor",
            "of",
            "(Ljava/lang/foreign/MemoryLayout;[Ljava/lang/foreign/MemoryLayout;)Ljava/lang/foreign/FunctionDescriptor;",
        );
    } else {
        c.invoke_static_interface(
            "java/lang/foreign/FunctionDescriptor",
            "ofVoid",
            "([Ljava/lang/foreign/MemoryLayout;)Ljava/lang/foreign/FunctionDescriptor;",
        );
    }

    c.get_static(owner, "ARENA", "Ljava/lang/foreign/Arena;")
        .int(0)
        .new_array("java/lang/foreign/Linker$Option")
        .invoke_interface(
            "java/lang/foreign/Linker",
            "upcallStub",
            "(Ljava/lang/invoke/MethodHandle;Ljava/lang/foreign/FunctionDescriptor;Ljava/lang/foreign/Arena;[Ljava/lang/foreign/Linker$Option;)Ljava/lang/foreign/MemorySegment;",
        );
}

fn emit_class_const(c: &mut CodeBuilder, name: &str) {
    match name {
        "V" => c.get_static("java/lang/Void", "TYPE", "Ljava/lang/Class;"),
        "I" => c.get_static("java/lang/Integer", "TYPE", "Ljava/lang/Class;"),
        "J" => c.get_static("java/lang/Long", "TYPE", "Ljava/lang/Class;"),
        other => c.class(other),
    };
}

pub(super) fn build_init(owner: &str) -> CodeBuilder {
    let mut c = CodeBuilder::new();
    // args: 0 = String loadedPath
    // Guard: only enable Panama FFM upcalls on Java 22+ (finalized FFM API).
    let version_ok = c.new_label();
    c.invoke_static(
        "java/lang/Runtime",
        "version",
        "()Ljava/lang/Runtime$Version;",
    )
    .invoke_virtual("java/lang/Runtime$Version", "feature", "()I")
    .int(22)
    .branch(BranchOp::ICmpGe, version_ok)
    .return_void()
    .place(version_ok);

    // if (LINKER != null) return;
    let not_init = c.new_label();
    c.get_static(owner, "LINKER", "Ljava/lang/foreign/Linker;")
        .branch(BranchOp::Null, not_init)
        .return_void()
        .place(not_init);

    c.invoke_static_interface(
        "java/lang/foreign/Linker",
        "nativeLinker",
        "()Ljava/lang/foreign/Linker;",
    )
    .put_static(owner, "LINKER", "Ljava/lang/foreign/Linker;")
    .invoke_static_interface(
        "java/lang/foreign/Arena",
        "global",
        "()Ljava/lang/foreign/Arena;",
    )
    .put_static(owner, "ARENA", "Ljava/lang/foreign/Arena;");

    // slot 1: Lookup lookup = MethodHandles.lookup();
    c.invoke_static(
        "java/lang/invoke/MethodHandles",
        "lookup",
        "()Ljava/lang/invoke/MethodHandles$Lookup;",
    )
    .astore(1);

    // HANDLE_GET_MH = lookup.findStatic(owner, "handleGet", (long) -> Object);
    // HANDLE_PUT_MH = lookup.findStatic(owner, "handlePut", (Object) -> long);
    c.aload(1)
        .class(owner)
        .string("handleGet")
        .class("java/lang/Object")
        .get_static("java/lang/Long", "TYPE", "Ljava/lang/Class;")
        .invoke_static(
            "java/lang/invoke/MethodType",
            "methodType",
            "(Ljava/lang/Class;Ljava/lang/Class;)Ljava/lang/invoke/MethodType;",
        )
        .invoke_virtual(
            "java/lang/invoke/MethodHandles$Lookup",
            "findStatic",
            "(Ljava/lang/Class;Ljava/lang/String;Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/MethodHandle;",
        )
        .put_static(owner, "HANDLE_GET_MH", "Ljava/lang/invoke/MethodHandle;")
        .aload(1)
        .class(owner)
        .string("handlePut")
        .get_static("java/lang/Long", "TYPE", "Ljava/lang/Class;")
        .class("java/lang/Object")
        .invoke_static(
            "java/lang/invoke/MethodType",
            "methodType",
            "(Ljava/lang/Class;Ljava/lang/Class;)Ljava/lang/invoke/MethodType;",
        )
        .invoke_virtual(
            "java/lang/invoke/MethodHandles$Lookup",
            "findStatic",
            "(Ljava/lang/Class;Ljava/lang/String;Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/MethodHandle;",
        )
        .put_static(owner, "HANDLE_PUT_MH", "Ljava/lang/invoke/MethodHandle;");

    // slot 2: SymbolLookup symLookup
    let use_loader = c.new_label();
    let after_lookup = c.new_label();
    c.aload(0)
        .branch(BranchOp::Null, use_loader)
        .aload(0)
        .int(0)
        .new_array("java/lang/String")
        .invoke_static_interface(
            "java/nio/file/Path",
            "of",
            "(Ljava/lang/String;[Ljava/lang/String;)Ljava/nio/file/Path;",
        )
        .get_static(owner, "ARENA", "Ljava/lang/foreign/Arena;")
        .invoke_static_interface(
            "java/lang/foreign/SymbolLookup",
            "libraryLookup",
            "(Ljava/nio/file/Path;Ljava/lang/foreign/Arena;)Ljava/lang/foreign/SymbolLookup;",
        )
        .astore(2)
        .goto(after_lookup)
        .place(use_loader)
        .invoke_static_interface(
            "java/lang/foreign/SymbolLookup",
            "loaderLookup",
            "()Ljava/lang/foreign/SymbolLookup;",
        )
        .astore(2)
        .place(after_lookup);

    // slot 3: MemorySegment initAddr = (MemorySegment) symLookup.find("__mocha_ffm_init_upcalls").orElse(null);
    let found = c.new_label();
    c.aload(2)
        .string("__mocha_ffm_init_upcalls")
        .invoke_interface(
            "java/lang/foreign/SymbolLookup",
            "find",
            "(Ljava/lang/String;)Ljava/util/Optional;",
        )
        .null()
        .invoke_virtual("java/util/Optional", "orElse", "(Ljava/lang/Object;)Ljava/lang/Object;")
        .check_cast("java/lang/foreign/MemorySegment")
        .astore(3)
        .aload(3)
        .branch(BranchOp::NonNull, found)
        .return_void()
        .place(found);

    // Build downcall for __mocha_ffm_init_upcalls(ADDRESS x 9) -> void
    c.int(9).new_array("java/lang/foreign/MemoryLayout").astore(4);
    for i in 0..9 {
        c.aload(4)
            .int(i)
            .get_static(
                "java/lang/foreign/ValueLayout",
                "ADDRESS",
                "Ljava/lang/foreign/AddressLayout;",
            )
            .raw(Instruction::Aastore);
    }
    // slot 5: MethodHandle initMh = LINKER.downcallHandle(initAddr, FunctionDescriptor.ofVoid(layouts));
    c.get_static(owner, "LINKER", "Ljava/lang/foreign/Linker;")
        .aload(3)
        .aload(4)
        .invoke_static_interface(
            "java/lang/foreign/FunctionDescriptor",
            "ofVoid",
            "([Ljava/lang/foreign/MemoryLayout;)Ljava/lang/foreign/FunctionDescriptor;",
        )
        .int(0)
        .new_array("java/lang/foreign/Linker$Option")
        .invoke_interface(
            "java/lang/foreign/Linker",
            "downcallHandle",
            "(Ljava/lang/foreign/MemorySegment;Ljava/lang/foreign/FunctionDescriptor;[Ljava/lang/foreign/Linker$Option;)Ljava/lang/invoke/MethodHandle;",
        )
        .astore(5);

    const ADDR: (&str, &str) = ("ADDRESS", "Ljava/lang/foreign/AddressLayout;");
    const INT: (&str, &str) = ("JAVA_INT", "Ljava/lang/foreign/ValueLayout$OfInt;");
    const LONG: (&str, &str) = ("JAVA_LONG", "Ljava/lang/foreign/ValueLayout$OfLong;");
    const SEG: &str = "java/lang/foreign/MemorySegment";

    // Push initMh + 9 upcall stubs and invokeExact!
    c.aload(5);

    // 1. registerMethod
    emit_stub(
        &mut c,
        owner,
        1,
        "registerMethod",
        Some(LONG),
        &[ADDR, ADDR, INT, ADDR, INT, ADDR, INT, INT, INT],
        "J",
        &[SEG, SEG, "I", SEG, "I", SEG, "I", "I", "I"],
    );
    // 2. handleRelease
    emit_stub(
        &mut c,
        owner,
        1,
        "handleRelease",
        None,
        &[LONG],
        "V",
        &["J"],
    );
    // 3. handleReleaseBatch
    emit_stub(
        &mut c,
        owner,
        1,
        "handleReleaseBatch",
        None,
        &[ADDR, INT],
        "V",
        &[SEG, "I"],
    );
    // 4. takeException
    emit_stub(
        &mut c,
        owner,
        1,
        "takeException",
        Some(INT),
        &[ADDR, INT, ADDR, INT],
        "I",
        &[SEG, "I", SEG, "I"],
    );
    // 5. trampVoidI64
    emit_stub(
        &mut c,
        owner,
        1,
        "trampVoidI64",
        None,
        &[ADDR, INT, LONG],
        "V",
        &[SEG, "I", "J"],
    );
    // 6. trampI32I64
    emit_stub(
        &mut c,
        owner,
        1,
        "trampI32I64",
        Some(INT),
        &[ADDR, INT, LONG],
        "I",
        &[SEG, "I", "J"],
    );
    // 7. trampI64I64
    emit_stub(
        &mut c,
        owner,
        1,
        "trampI64I64",
        Some(LONG),
        &[ADDR, INT, LONG],
        "J",
        &[SEG, "I", "J"],
    );
    // 8. trampVoidI64I32
    emit_stub(
        &mut c,
        owner,
        1,
        "trampVoidI64I32",
        None,
        &[ADDR, INT, LONG, INT],
        "V",
        &[SEG, "I", "J", "I"],
    );
    // 9. trampI32I64I32
    emit_stub(
        &mut c,
        owner,
        1,
        "trampI32I64I32",
        Some(INT),
        &[ADDR, INT, LONG, INT],
        "I",
        &[SEG, "I", "J", "I"],
    );

    c.invoke_virtual(
        "java/lang/invoke/MethodHandle",
        "invokeExact",
        "(Ljava/lang/foreign/MemorySegment;Ljava/lang/foreign/MemorySegment;Ljava/lang/foreign/MemorySegment;Ljava/lang/foreign/MemorySegment;Ljava/lang/foreign/MemorySegment;Ljava/lang/foreign/MemorySegment;Ljava/lang/foreign/MemorySegment;Ljava/lang/foreign/MemorySegment;Ljava/lang/foreign/MemorySegment;)V",
    )
    .return_void();
    c
}
