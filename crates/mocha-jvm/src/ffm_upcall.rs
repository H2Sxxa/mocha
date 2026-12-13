//! Synthesizes the Java 22+ `FfmUpcallRuntime` helper class that powers zero-JNI
//! native → Java callbacks via Panama FFM `Linker.upcallStub`.
//!
//! Features packed into a single isolated class (classfile 52, never loaded on
//! Java 8–21):
//! - Generation-tagged `HandleTable` (`(generation << 32) | index`) with lock-free
//!   reads (`handleGet`) and batch release (`handleReleaseBatch`).
//! - Zero-cost happy-path exception channel: every upcall accepts a leading
//!   `MemorySegment errFlag` (`*mut u8` on Rust side) and wraps the target
//!   `MethodHandle` with `MethodHandles.catchException` + `ThreadLocal<Throwable>`.
//! - Direct `Linker.upcallStub` registration for static/instance methods, fields,
//!   and constructors (with `publicLookup()` + reflection `setAccessible(true)`
//!   fallback for non-public members).
//! - Fixed-signature dynamic trampolines backed by `METHODS[]` so runtime/optional
//!   classes do not allocate unbounded upcall stubs.

use mocha_bytecode::{
    ArrayType, BranchOp, ClassBuilder, CodeBuilder, FieldAccessFlags, FieldSpec, Instruction,
    MethodAccessFlags, MethodSpec,
};

/// Returns the internal JVM class name of the generated `FfmUpcallRuntime` for `lib_name`.
pub fn ffm_upcall_runtime_class_name(lib_name: &str) -> String {
    let loader = crate::loader::native_loader_class_name(lib_name);
    let prefix = loader.strip_suffix("/NativeLoader").unwrap_or(&loader);
    format!("{prefix}/FfmUpcallRuntime")
}

/// Builds the isolated `FfmUpcallRuntime` class for `lib_name`.
pub fn build_ffm_upcall_runtime_class(lib_name: &str) -> ClassBuilder {
    let owner = ffm_upcall_runtime_class_name(lib_name);

    let mut builder = ClassBuilder::new(owner.clone())
        .field(FieldSpec::new(
            "LINKER",
            "Ljava/lang/foreign/Linker;",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::STATIC,
        ))
        .field(FieldSpec::new(
            "ARENA",
            "Ljava/lang/foreign/Arena;",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::STATIC,
        ))
        .field(FieldSpec::new(
            "PENDING",
            "Ljava/lang/ThreadLocal;",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::STATIC | FieldAccessFlags::FINAL,
        ))
        .field(FieldSpec::new(
            "HANDLE_OBJS",
            "[Ljava/lang/Object;",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::STATIC | FieldAccessFlags::VOLATILE,
        ))
        .field(FieldSpec::new(
            "HANDLE_GENS",
            "[I",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::STATIC | FieldAccessFlags::VOLATILE,
        ))
        .field(FieldSpec::new(
            "FREE_STACK",
            "[I",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::STATIC,
        ))
        .field(FieldSpec::new(
            "FREE_TOP",
            "I",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::STATIC,
        ))
        .field(FieldSpec::new(
            "NEXT_IDX",
            "I",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::STATIC,
        ))
        .field(FieldSpec::new(
            "HANDLE_GET_MH",
            "Ljava/lang/invoke/MethodHandle;",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::STATIC,
        ))
        .field(FieldSpec::new(
            "HANDLE_PUT_MH",
            "Ljava/lang/invoke/MethodHandle;",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::STATIC,
        ))
        .field(FieldSpec::new(
            "METHODS",
            "[Ljava/lang/invoke/MethodHandle;",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::STATIC | FieldAccessFlags::VOLATILE,
        ))
        .field(FieldSpec::new(
            "METHOD_COUNT",
            "I",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::STATIC,
        ))
        .method(
            MethodSpec::new("<clinit>", "()V", MethodAccessFlags::STATIC)
                .code(build_clinit(&owner)),
        )
        .method(
            MethodSpec::new(
                "handlePut",
                "(Ljava/lang/Object;)J",
                MethodAccessFlags::PUBLIC
                    | MethodAccessFlags::STATIC
                    | MethodAccessFlags::SYNCHRONIZED,
            )
            .code(build_handle_put(&owner)),
        )
        .method(
            MethodSpec::new(
                "handleGet",
                "(J)Ljava/lang/Object;",
                MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC,
            )
            .code(build_handle_get(&owner)),
        )
        .method(
            MethodSpec::new(
                "handleRelease",
                "(J)V",
                MethodAccessFlags::PUBLIC
                    | MethodAccessFlags::STATIC
                    | MethodAccessFlags::SYNCHRONIZED,
            )
            .code(build_handle_release(&owner)),
        )
        .method(
            MethodSpec::new(
                "handleReleaseBatch",
                "(Ljava/lang/foreign/MemorySegment;I)V",
                MethodAccessFlags::PUBLIC
                    | MethodAccessFlags::STATIC
                    | MethodAccessFlags::SYNCHRONIZED,
            )
            .code(build_handle_release_batch(&owner)),
        )
        .method(
            MethodSpec::new(
                "copyUtf8",
                "(Ljava/lang/String;Ljava/lang/foreign/MemorySegment;I)V",
                MethodAccessFlags::PRIVATE | MethodAccessFlags::STATIC,
            )
            .code(build_copy_utf8()),
        )
        .method(
            MethodSpec::new(
                "takeException",
                "(Ljava/lang/foreign/MemorySegment;ILjava/lang/foreign/MemorySegment;I)I",
                MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC,
            )
            .code(build_take_exception(&owner)),
        )
        .method(
            MethodSpec::new(
                "readUtf8",
                "(Ljava/lang/foreign/MemorySegment;I)Ljava/lang/String;",
                MethodAccessFlags::PRIVATE | MethodAccessFlags::STATIC,
            )
            .code(build_read_utf8()),
        )
        .method(
            MethodSpec::new(
                "loadClass",
                "(Ljava/lang/String;)Ljava/lang/Class;",
                MethodAccessFlags::PRIVATE | MethodAccessFlags::STATIC,
            )
            .code(build_load_class(&owner)),
        )
        .method(
            MethodSpec::new(
                "parseType",
                "(Ljava/lang/String;[I)Ljava/lang/Class;",
                MethodAccessFlags::PRIVATE | MethodAccessFlags::STATIC,
            )
            .code(build_parse_type(&owner)),
        )
        .method(
            MethodSpec::new(
                "parseParamTypes",
                "(Ljava/lang/String;)[Ljava/lang/Class;",
                MethodAccessFlags::PRIVATE | MethodAccessFlags::STATIC,
            )
            .code(build_parse_param_types(&owner)),
        )
        .method(
            MethodSpec::new(
                "parseReturnType",
                "(Ljava/lang/String;)Ljava/lang/Class;",
                MethodAccessFlags::PRIVATE | MethodAccessFlags::STATIC,
            )
            .code(build_parse_return_type(&owner)),
        )
        .method(
            MethodSpec::new(
                "resolveMethodHandle",
                "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;I)Ljava/lang/invoke/MethodHandle;",
                MethodAccessFlags::PRIVATE | MethodAccessFlags::STATIC,
            )
            .code(build_resolve_method_handle(&owner)),
        )
        .method(
            MethodSpec::new(
                "layoutForClass",
                "(Ljava/lang/Class;)Ljava/lang/foreign/MemoryLayout;",
                MethodAccessFlags::PRIVATE | MethodAccessFlags::STATIC,
            )
            .code(build_layout_for_class()),
        )
        .method(
            MethodSpec::new(
                "catchHandlerFor",
                "(Ljava/lang/Class;)Ljava/lang/invoke/MethodHandle;",
                MethodAccessFlags::PRIVATE | MethodAccessFlags::STATIC,
            )
            .code(build_catch_handler_for(&owner)),
        )
        .method(
            MethodSpec::new(
                "adaptAndWrap",
                "(Ljava/lang/invoke/MethodHandle;Z)Ljava/lang/invoke/MethodHandle;",
                MethodAccessFlags::PRIVATE | MethodAccessFlags::STATIC,
            )
            .code(build_adapt_and_wrap(&owner)),
        )
        .method(
            MethodSpec::new(
                "storeDynamicMethod",
                "(Ljava/lang/invoke/MethodHandle;)I",
                MethodAccessFlags::PRIVATE
                    | MethodAccessFlags::STATIC
                    | MethodAccessFlags::SYNCHRONIZED,
            )
            .code(build_store_dynamic_method(&owner)),
        )
        .method(
            MethodSpec::new(
                "registerMethod",
                "(Ljava/lang/foreign/MemorySegment;Ljava/lang/foreign/MemorySegment;ILjava/lang/foreign/MemorySegment;ILjava/lang/foreign/MemorySegment;III)J",
                MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC,
            )
            .code(build_register_method(&owner)),
        )
        .method(
            MethodSpec::new(
                "init",
                "(Ljava/lang/String;)V",
                MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC,
            )
            .code(build_init(&owner)),
        );

    // Emit the 9 catch handlers: catchV, catchZ, catchB, catchS, catchC, catchI, catchJ, catchF, catchD
    for &(suffix, ret_desc, ret_kind) in CATCH_KINDS {
        let name = format!("catch{suffix}");
        let desc = format!("(Ljava/lang/Throwable;Ljava/lang/foreign/MemorySegment;){ret_desc}");
        builder = builder.method(
            MethodSpec::new(
                name.as_str(),
                desc.as_str(),
                MethodAccessFlags::PRIVATE | MethodAccessFlags::STATIC,
            )
            .code(build_catch_handler(&owner, ret_kind)),
        );
    }

    // Emit the 5 fixed-signature dynamic trampolines
    for &(name, desc, invoke_desc, ret_kind) in TRAMPOLINES {
        builder = builder.method(
            MethodSpec::new(
                name,
                desc,
                MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC,
            )
            .code(build_trampoline(&owner, invoke_desc, ret_kind)),
        );
    }

    builder
}

#[derive(Clone, Copy)]
enum RetKind {
    Void,
    Int,
    Long,
    Float,
    Double,
}

const CATCH_KINDS: &[(&str, &str, RetKind)] = &[
    ("V", "V", RetKind::Void),
    ("Z", "Z", RetKind::Int),
    ("B", "B", RetKind::Int),
    ("S", "S", RetKind::Int),
    ("C", "C", RetKind::Int),
    ("I", "I", RetKind::Int),
    ("J", "J", RetKind::Long),
    ("F", "F", RetKind::Float),
    ("D", "D", RetKind::Double),
];

const TRAMPOLINES: &[(&str, &str, &str, RetKind)] = &[
    (
        "trampVoidI64",
        "(Ljava/lang/foreign/MemorySegment;IJ)V",
        "(J)V",
        RetKind::Void,
    ),
    (
        "trampI32I64",
        "(Ljava/lang/foreign/MemorySegment;IJ)I",
        "(J)I",
        RetKind::Int,
    ),
    (
        "trampI64I64",
        "(Ljava/lang/foreign/MemorySegment;IJ)J",
        "(J)J",
        RetKind::Long,
    ),
    (
        "trampVoidI64I32",
        "(Ljava/lang/foreign/MemorySegment;IJI)V",
        "(JI)V",
        RetKind::Void,
    ),
    (
        "trampI32I64I32",
        "(Ljava/lang/foreign/MemorySegment;IJI)I",
        "(JI)I",
        RetKind::Int,
    ),
];

fn build_clinit(owner: &str) -> CodeBuilder {
    let mut c = CodeBuilder::new();
    c.new_object("java/lang/ThreadLocal")
        .dup()
        .invoke_special("java/lang/ThreadLocal", "<init>", "()V")
        .put_static(owner, "PENDING", "Ljava/lang/ThreadLocal;")
        .int(1024)
        .new_array("java/lang/Object")
        .put_static(owner, "HANDLE_OBJS", "[Ljava/lang/Object;")
        .int(1024)
        .raw(Instruction::Newarray(ArrayType::Int))
        .put_static(owner, "HANDLE_GENS", "[I")
        .int(1024)
        .raw(Instruction::Newarray(ArrayType::Int))
        .put_static(owner, "FREE_STACK", "[I")
        .int(0)
        .put_static(owner, "FREE_TOP", "I")
        .int(1)
        .put_static(owner, "NEXT_IDX", "I")
        .int(256)
        .new_array("java/lang/invoke/MethodHandle")
        .put_static(owner, "METHODS", "[Ljava/lang/invoke/MethodHandle;")
        .int(0)
        .put_static(owner, "METHOD_COUNT", "I")
        .return_void();
    c
}

fn build_handle_put(owner: &str) -> CodeBuilder {
    let mut c = CodeBuilder::new();
    // if (obj == null) return 0L;
    let non_null = c.new_label();
    c.aload(0)
        .branch(BranchOp::NonNull, non_null)
        .long(0)
        .return_long()
        .place(non_null);

    // slot 1: int idx
    let alloc_new = c.new_label();
    let have_idx = c.new_label();
    c.get_static(owner, "FREE_TOP", "I")
        .branch(BranchOp::Le, alloc_new)
        .get_static(owner, "FREE_TOP", "I")
        .int(1)
        .isub()
        .dup()
        .put_static(owner, "FREE_TOP", "I")
        .istore(1)
        .get_static(owner, "FREE_STACK", "[I")
        .iload(1)
        .raw(Instruction::Iaload)
        .istore(1)
        .goto(have_idx);

    c.place(alloc_new)
        .get_static(owner, "NEXT_IDX", "I")
        .dup()
        .istore(1)
        .int(1)
        .iadd()
        .put_static(owner, "NEXT_IDX", "I");

    // if (idx >= HANDLE_OBJS.length) grow 2x
    let no_grow = c.new_label();
    c.iload(1)
        .get_static(owner, "HANDLE_OBJS", "[Ljava/lang/Object;")
        .raw(Instruction::Arraylength)
        .branch(BranchOp::ICmpLt, no_grow);

    // slot 2: int newLen = HANDLE_OBJS.length * 2;
    c.get_static(owner, "HANDLE_OBJS", "[Ljava/lang/Object;")
        .raw(Instruction::Arraylength)
        .int(2)
        .imul()
        .istore(2)
        .get_static(owner, "HANDLE_GENS", "[I")
        .iload(2)
        .invoke_static("java/util/Arrays", "copyOf", "([II)[I")
        .put_static(owner, "HANDLE_GENS", "[I")
        .get_static(owner, "HANDLE_OBJS", "[Ljava/lang/Object;")
        .iload(2)
        .invoke_static(
            "java/util/Arrays",
            "copyOf",
            "([Ljava/lang/Object;I)[Ljava/lang/Object;",
        )
        .put_static(owner, "HANDLE_OBJS", "[Ljava/lang/Object;")
        .get_static(owner, "FREE_STACK", "[I")
        .iload(2)
        .invoke_static("java/util/Arrays", "copyOf", "([II)[I")
        .put_static(owner, "FREE_STACK", "[I")
        .place(no_grow);

    c.place(have_idx);
    // slot 2: int gen = HANDLE_GENS[idx]; if (gen == 0) { gen = 1; HANDLE_GENS[idx] = 1; }
    let gen_ok = c.new_label();
    c.get_static(owner, "HANDLE_GENS", "[I")
        .iload(1)
        .raw(Instruction::Iaload)
        .dup()
        .istore(2)
        .branch(BranchOp::Ne, gen_ok)
        .int(1)
        .istore(2)
        .get_static(owner, "HANDLE_GENS", "[I")
        .iload(1)
        .int(1)
        .raw(Instruction::Iastore)
        .place(gen_ok);

    // HANDLE_OBJS[idx] = obj;
    c.get_static(owner, "HANDLE_OBJS", "[Ljava/lang/Object;")
        .iload(1)
        .aload(0)
        .raw(Instruction::Aastore);

    // return (((long) gen) << 32) | (((long) idx) & 0xFFFF_FFFFL);
    c.iload(2)
        .raw(Instruction::I2l)
        .int(32)
        .raw(Instruction::Lshl)
        .iload(1)
        .raw(Instruction::I2l)
        .long(0xFFFF_FFFF)
        .raw(Instruction::Land)
        .raw(Instruction::Lor)
        .return_long();
    c
}

fn build_handle_get(owner: &str) -> CodeBuilder {
    let mut c = CodeBuilder::new();
    // if (handle == 0L) return null;
    let non_zero = c.new_label();
    c.lload(0)
        .long(0)
        .raw(Instruction::Lcmp)
        .branch(BranchOp::Ne, non_zero)
        .null()
        .return_object()
        .place(non_zero);

    // slot 2: int idx = (int) handle;
    // slot 3: int gen = (int) (handle >>> 32);
    // slot 4: Object[] objs = HANDLE_OBJS;
    // slot 5: int[] gens = HANDLE_GENS;
    c.lload(0)
        .raw(Instruction::L2i)
        .istore(2)
        .lload(0)
        .int(32)
        .raw(Instruction::Lushr)
        .raw(Instruction::L2i)
        .istore(3)
        .get_static(owner, "HANDLE_OBJS", "[Ljava/lang/Object;")
        .astore(4)
        .get_static(owner, "HANDLE_GENS", "[I")
        .astore(5);

    let stale = c.new_label();
    c.iload(2)
        .branch(BranchOp::Le, stale)
        .iload(2)
        .aload(4)
        .raw(Instruction::Arraylength)
        .branch(BranchOp::ICmpGe, stale)
        .iload(2)
        .aload(5)
        .raw(Instruction::Arraylength)
        .branch(BranchOp::ICmpGe, stale)
        .aload(5)
        .iload(2)
        .raw(Instruction::Iaload)
        .iload(3)
        .branch(BranchOp::ICmpNe, stale)
        .aload(4)
        .iload(2)
        .raw(Instruction::Aaload)
        .return_object();

    c.place(stale)
        .new_object("java/lang/IllegalStateException")
        .dup()
        .string("stale JVM object handle")
        .invoke_special(
            "java/lang/IllegalStateException",
            "<init>",
            "(Ljava/lang/String;)V",
        )
        .raw(Instruction::Athrow);
    c
}

fn build_handle_release(owner: &str) -> CodeBuilder {
    let mut c = CodeBuilder::new();
    let done = c.new_label();
    c.lload(0)
        .long(0)
        .raw(Instruction::Lcmp)
        .branch(BranchOp::Eq, done);

    // slot 2: int idx, slot 3: int gen
    c.lload(0)
        .raw(Instruction::L2i)
        .istore(2)
        .lload(0)
        .int(32)
        .raw(Instruction::Lushr)
        .raw(Instruction::L2i)
        .istore(3);

    c.iload(2)
        .branch(BranchOp::Le, done)
        .iload(2)
        .get_static(owner, "NEXT_IDX", "I")
        .branch(BranchOp::ICmpGe, done)
        .get_static(owner, "HANDLE_GENS", "[I")
        .iload(2)
        .raw(Instruction::Iaload)
        .iload(3)
        .branch(BranchOp::ICmpNe, done)
        .get_static(owner, "HANDLE_OBJS", "[Ljava/lang/Object;")
        .iload(2)
        .raw(Instruction::Aaload)
        .branch(BranchOp::Null, done);

    // HANDLE_OBJS[idx] = null;
    c.get_static(owner, "HANDLE_OBJS", "[Ljava/lang/Object;")
        .iload(2)
        .null()
        .raw(Instruction::Aastore);

    // int ng = gen + 1; if (ng == 0) ng = 1; HANDLE_GENS[idx] = ng;
    let ng_ok = c.new_label();
    c.iload(3)
        .int(1)
        .iadd()
        .dup()
        .istore(4)
        .branch(BranchOp::Ne, ng_ok)
        .int(1)
        .istore(4)
        .place(ng_ok)
        .get_static(owner, "HANDLE_GENS", "[I")
        .iload(2)
        .iload(4)
        .raw(Instruction::Iastore);

    // FREE_STACK[FREE_TOP++] = idx;
    c.get_static(owner, "FREE_STACK", "[I")
        .get_static(owner, "FREE_TOP", "I")
        .dup()
        .int(1)
        .iadd()
        .put_static(owner, "FREE_TOP", "I")
        .iload(2)
        .raw(Instruction::Iastore);

    c.place(done).return_void();
    c
}

fn build_handle_release_batch(owner: &str) -> CodeBuilder {
    let mut c = CodeBuilder::new();
    let done = c.new_label();
    c.iload(1).branch(BranchOp::Le, done);

    // slot 2: MemorySegment view = ptr.reinterpret((long) count * 8L);
    c.aload(0)
        .iload(1)
        .raw(Instruction::I2l)
        .long(8)
        .raw(Instruction::Lmul)
        .invoke_interface(
            "java/lang/foreign/MemorySegment",
            "reinterpret",
            "(J)Ljava/lang/foreign/MemorySegment;",
        )
        .astore(2)
        .int(0)
        .istore(3);

    let loop_head = c.new_label();
    c.place(loop_head)
        .iload(3)
        .iload(1)
        .branch(BranchOp::ICmpGe, done)
        .aload(2)
        .get_static(
            "java/lang/foreign/ValueLayout",
            "JAVA_LONG",
            "Ljava/lang/foreign/ValueLayout$OfLong;",
        )
        .iload(3)
        .raw(Instruction::I2l)
        .invoke_interface(
            "java/lang/foreign/MemorySegment",
            "getAtIndex",
            "(Ljava/lang/foreign/ValueLayout$OfLong;J)J",
        )
        .invoke_static(owner, "handleRelease", "(J)V")
        .iload(3)
        .int(1)
        .iadd()
        .istore(3)
        .goto(loop_head)
        .place(done)
        .return_void();
    c
}

fn build_copy_utf8() -> CodeBuilder {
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

fn build_take_exception(owner: &str) -> CodeBuilder {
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

fn build_catch_handler(owner: &str, ret_kind: RetKind) -> CodeBuilder {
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

fn build_read_utf8() -> CodeBuilder {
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

fn build_load_class(owner: &str) -> CodeBuilder {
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

fn build_parse_type(owner: &str) -> CodeBuilder {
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

fn build_parse_param_types(owner: &str) -> CodeBuilder {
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

fn build_parse_return_type(owner: &str) -> CodeBuilder {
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

fn build_resolve_method_handle(owner: &str) -> CodeBuilder {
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

fn build_layout_for_class() -> CodeBuilder {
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

fn build_catch_handler_for(owner: &str) -> CodeBuilder {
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

fn build_adapt_and_wrap(owner: &str) -> CodeBuilder {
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

fn build_store_dynamic_method(owner: &str) -> CodeBuilder {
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

fn build_register_method(owner: &str) -> CodeBuilder {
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

fn build_trampoline(owner: &str, invoke_desc: &str, ret_kind: RetKind) -> CodeBuilder {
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

fn build_init(owner: &str) -> CodeBuilder {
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

/// Builds the Java 8–21 base Multi-Release stub for `FfmUpcallRuntime`
/// (classfile 52, zero references to `java.lang.foreign`).
///
/// `init(String)` is a no-op on Java 8–21 so native code transparently uses the
/// JNI fallback, while Java 22+ loads the full FFM upcall runtime from
/// `META-INF/versions/22/...`.
pub fn build_ffm_upcall_runtime_base_stub_class(library_name: &str) -> ClassBuilder {
    let internal_name = ffm_upcall_runtime_class_name(library_name);
    let mut init = CodeBuilder::new();
    init.return_void();
    ClassBuilder::new(&internal_name).method(
        MethodSpec::public_static("init", "(Ljava/lang/String;)V").code(init),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_verified_ffm_upcall_runtime_class() {
        let bytes = build_ffm_upcall_runtime_class("crema")
            .build()
            .expect("FfmUpcallRuntime should pass bytecode verification");
        assert!(!bytes.is_empty());
    }
}
