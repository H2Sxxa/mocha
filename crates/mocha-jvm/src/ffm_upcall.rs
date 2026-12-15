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

mod marshal;
mod resolve;
mod runtime;

use marshal::{
    build_catch_handler, build_catch_handler_for, build_copy_utf8, build_layout_for_class,
    build_load_class, build_parse_param_types, build_parse_return_type, build_parse_type,
    build_read_utf8, build_take_exception,
};
use resolve::{build_adapt_and_wrap, build_resolve_method_handle, build_store_dynamic_method};
use runtime::{build_init, build_register_method, build_trampoline};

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
