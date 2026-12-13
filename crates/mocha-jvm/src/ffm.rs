//! Synthesizes a Java 22+ `FfmBinder` helper class that binds `extern "C"`
//! native symbols via Panama FFM (`Linker.Option.critical(true)`) and adapts
//! primitive Java array parameters (`byte[]`..`double[]`) into zero-copy
//! `(MemorySegment, int length)` pairs using `MethodHandles` combinators.
//!
//! Because `FfmBinder` is isolated in its own class and only invoked from
//! `NativeLoader.tryBindFfm` inside a `try { ... } catch (Throwable)` block,
//! Java 8–21 JVMs never load or verify it and seamlessly fall back to JNI.

use mocha_bytecode::{
    ArrayType, BranchOp, ClassBuilder, CodeBuilder, FieldAccessFlags, FieldSpec, Instruction,
    MethodAccessFlags, MethodSpec,
};

/// Returns the internal JVM class name of the generated `FfmBinder` for `lib_name`.
pub fn ffm_binder_class_name(lib_name: &str) -> String {
    let loader = crate::loader::native_loader_class_name(lib_name);
    let prefix = loader.strip_suffix("/NativeLoader").unwrap_or(&loader);
    format!("{prefix}/FfmBinder")
}

/// Converts a JVM method descriptor (e.g. `([JII[I)Z`) into `(param_spec, ret_char)`
/// for `NativeLoader.tryBindFfm`, or `None` if the signature is not FFM-eligible.
///
/// Encoding:
/// - Scalar params: `'Z'`, `'B'`, `'S'`, `'C'`, `'I'`, `'J'`, `'F'`, `'D'`
/// - Primitive array params: `'b'` (`[B`), `'s'` (`[S`), `'c'` (`[C`), `'i'` (`[I`),
///   `'j'` (`[J`), `'f'` (`[F`), `'d'` (`[D`)
/// - Return char: `'V'`, `'Z'`, `'B'`, `'S'`, `'C'`, `'I'`, `'J'`, `'F'`, `'D'`
pub fn encode_ffm_descriptor(descriptor: &str) -> Option<(String, i32)> {
    let rest = descriptor.strip_prefix('(')?;
    let (params_str, ret_str) = rest.split_once(')')?;

    let mut param_spec = String::new();
    let bytes = params_str.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'Z' | b'B' | b'S' | b'C' | b'I' | b'J' | b'F' | b'D' => {
                param_spec.push(bytes[i] as char);
                i += 1;
            }
            b'[' => {
                i += 1;
                if i >= bytes.len() {
                    return None;
                }
                let arr_code = match bytes[i] {
                    b'B' => 'b',
                    b'S' => 's',
                    b'C' => 'c',
                    b'I' => 'i',
                    b'J' => 'j',
                    b'F' => 'f',
                    b'D' => 'd',
                    _ => return None,
                };
                param_spec.push(arr_code);
                i += 1;
            }
            _ => return None,
        }
    }

    if ret_str.len() != 1 {
        return None;
    }
    let ret_byte = ret_str.as_bytes()[0];
    match ret_byte {
        b'V' | b'Z' | b'B' | b'S' | b'C' | b'I' | b'J' | b'F' | b'D' => {
            Some((param_spec, i32::from(ret_byte)))
        }
        _ => None,
    }
}

/// Builds the isolated `FfmBinder` class for `lib_name`.
pub fn build_ffm_binder_class(lib_name: &str) -> ClassBuilder {
    let internal_name = ffm_binder_class_name(lib_name);

    ClassBuilder::new(internal_name.clone())
        .field(FieldSpec::new(
            "LOOKUP",
            "Ljava/lang/foreign/SymbolLookup;",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::STATIC,
        ))
        .field(FieldSpec::new(
            "LINKER",
            "Ljava/lang/foreign/Linker;",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::STATIC,
        ))
        .field(FieldSpec::new(
            "NO_OPTS",
            "[Ljava/lang/foreign/Linker$Option;",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::STATIC,
        ))
        .field(FieldSpec::new(
            "CRITICAL_OPTS",
            "[Ljava/lang/foreign/Linker$Option;",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::STATIC,
        ))
        .field(FieldSpec::new(
            "CRITICAL_HEAP_OPTS",
            "[Ljava/lang/foreign/Linker$Option;",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::STATIC,
        ))
        .method(
            MethodSpec::new(
                "layoutFor",
                "(I)Ljava/lang/foreign/MemoryLayout;",
                MethodAccessFlags::PRIVATE | MethodAccessFlags::STATIC,
            )
            .code(build_layout_for()),
        )
        .method(
            MethodSpec::new(
                "classFor",
                "(I)Ljava/lang/Class;",
                MethodAccessFlags::PRIVATE | MethodAccessFlags::STATIC,
            )
            .code(build_class_for()),
        )
        .method(
            MethodSpec::new(
                "ofArrayHandle",
                "(I)Ljava/lang/invoke/MethodHandle;",
                MethodAccessFlags::PRIVATE | MethodAccessFlags::STATIC,
            )
            .code(build_of_array_handle(&internal_name)),
        )
        .method(
            MethodSpec::new(
                "bind",
                "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;II)Ljava/lang/invoke/MethodHandle;",
                MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC,
            )
            .code(build_bind(&internal_name)),
        )
}

fn build_layout_for() -> CodeBuilder {
    let mut c = CodeBuilder::new();
    let cases: &[(i32, &str, &str)] = &[
        (b'Z' as i32, "JAVA_BOOLEAN", "Ljava/lang/foreign/ValueLayout$OfBoolean;"),
        (b'B' as i32, "JAVA_BYTE", "Ljava/lang/foreign/ValueLayout$OfByte;"),
        (b'S' as i32, "JAVA_SHORT", "Ljava/lang/foreign/ValueLayout$OfShort;"),
        (b'C' as i32, "JAVA_CHAR", "Ljava/lang/foreign/ValueLayout$OfChar;"),
        (b'I' as i32, "JAVA_INT", "Ljava/lang/foreign/ValueLayout$OfInt;"),
        (b'J' as i32, "JAVA_LONG", "Ljava/lang/foreign/ValueLayout$OfLong;"),
        (b'F' as i32, "JAVA_FLOAT", "Ljava/lang/foreign/ValueLayout$OfFloat;"),
        (b'D' as i32, "JAVA_DOUBLE", "Ljava/lang/foreign/ValueLayout$OfDouble;"),
    ];
    for &(ch, field, desc) in cases {
        let next = c.new_label();
        c.iload(0)
            .int(ch)
            .branch(BranchOp::ICmpNe, next)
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

fn build_class_for() -> CodeBuilder {
    let mut c = CodeBuilder::new();
    let prim_cases: &[(i32, &str)] = &[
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
    for &(ch, wrapper) in prim_cases {
        let next = c.new_label();
        c.iload(0)
            .int(ch)
            .branch(BranchOp::ICmpNe, next)
            .get_static(wrapper, "TYPE", "Ljava/lang/Class;")
            .return_object()
            .place(next);
    }
    let arr_cases: &[(i32, &str)] = &[
        (b'b' as i32, "[B"),
        (b's' as i32, "[S"),
        (b'c' as i32, "[C"),
        (b'i' as i32, "[I"),
        (b'j' as i32, "[J"),
        (b'f' as i32, "[F"),
        (b'd' as i32, "[D"),
    ];
    for &(ch, arr_name) in arr_cases {
        let next = c.new_label();
        c.iload(0)
            .int(ch)
            .branch(BranchOp::ICmpNe, next)
            .class(arr_name)
            .return_object()
            .place(next);
    }
    c.class("java/lang/Object").return_object();
    c
}

fn build_of_array_handle(owner: &str) -> CodeBuilder {
    let mut c = CodeBuilder::new();
    // MethodHandles.publicLookup().findStatic(
    //     MemorySegment.class, "ofArray",
    //     MethodType.methodType(MemorySegment.class, classFor(ch)))
    c.invoke_static(
        "java/lang/invoke/MethodHandles",
        "publicLookup",
        "()Ljava/lang/invoke/MethodHandles$Lookup;",
    )
    .class("java/lang/foreign/MemorySegment")
    .string("ofArray")
    .class("java/lang/foreign/MemorySegment")
    .iload(0)
    .invoke_static(owner, "classFor", "(I)Ljava/lang/Class;")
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
    .return_object();
    c
}

fn build_bind(owner: &str) -> CodeBuilder {
    let mut c = CodeBuilder::new();

    // Lazy init LOOKUP / LINKER / NO_OPTS / CRITICAL_OPTS / CRITICAL_HEAP_OPTS
    let already_init = c.new_label();
    c.get_static(owner, "LOOKUP", "Ljava/lang/foreign/SymbolLookup;")
        .branch(BranchOp::NonNull, already_init);

    c.invoke_static_interface(
        "java/lang/foreign/Linker",
        "nativeLinker",
        "()Ljava/lang/foreign/Linker;",
    )
    .put_static(owner, "LINKER", "Ljava/lang/foreign/Linker;");

    // NO_OPTS = new Linker$Option[0];
    c.int(0)
        .new_array("java/lang/foreign/Linker$Option")
        .put_static(owner, "NO_OPTS", "[Ljava/lang/foreign/Linker$Option;");

    // CRITICAL_OPTS = new Linker$Option[] { Linker.Option.critical(false) };
    c.int(1)
        .new_array("java/lang/foreign/Linker$Option")
        .dup()
        .int(0)
        .int(0)
        .invoke_static_interface(
            "java/lang/foreign/Linker$Option",
            "critical",
            "(Z)Ljava/lang/foreign/Linker$Option;",
        )
        .raw(Instruction::Aastore)
        .put_static(owner, "CRITICAL_OPTS", "[Ljava/lang/foreign/Linker$Option;");

    // CRITICAL_HEAP_OPTS = new Linker$Option[] { Linker.Option.critical(true) };
    c.int(1)
        .new_array("java/lang/foreign/Linker$Option")
        .dup()
        .int(0)
        .int(1)
        .invoke_static_interface(
            "java/lang/foreign/Linker$Option",
            "critical",
            "(Z)Ljava/lang/foreign/Linker$Option;",
        )
        .raw(Instruction::Aastore)
        .put_static(
            owner,
            "CRITICAL_HEAP_OPTS",
            "[Ljava/lang/foreign/Linker$Option;",
        );

    let use_loader_lookup = c.new_label();
    let after_lookup = c.new_label();
    c.aload(0)
        .branch(BranchOp::Null, use_loader_lookup);

    // LOOKUP = SymbolLookup.libraryLookup(Path.of(loadedPath, new String[0]), Arena.global());
    c.aload(0)
        .int(0)
        .new_array("java/lang/String")
        .invoke_static_interface(
            "java/nio/file/Path",
            "of",
            "(Ljava/lang/String;[Ljava/lang/String;)Ljava/nio/file/Path;",
        )
        .invoke_static_interface(
            "java/lang/foreign/Arena",
            "global",
            "()Ljava/lang/foreign/Arena;",
        )
        .invoke_static_interface(
            "java/lang/foreign/SymbolLookup",
            "libraryLookup",
            "(Ljava/nio/file/Path;Ljava/lang/foreign/Arena;)Ljava/lang/foreign/SymbolLookup;",
        )
        .put_static(owner, "LOOKUP", "Ljava/lang/foreign/SymbolLookup;")
        .goto(after_lookup);

    c.place(use_loader_lookup)
        .invoke_static_interface(
            "java/lang/foreign/SymbolLookup",
            "loaderLookup",
            "()Ljava/lang/foreign/SymbolLookup;",
        )
        .put_static(owner, "LOOKUP", "Ljava/lang/foreign/SymbolLookup;");

    c.place(after_lookup);
    c.place(already_init);

    // slot 5: MemorySegment addr = (MemorySegment) LOOKUP.find(symbol).orElse(null);
    c.get_static(owner, "LOOKUP", "Ljava/lang/foreign/SymbolLookup;")
        .aload(1)
        .invoke_interface(
            "java/lang/foreign/SymbolLookup",
            "find",
            "(Ljava/lang/String;)Ljava/util/Optional;",
        )
        .null()
        .invoke_virtual("java/util/Optional", "orElse", "(Ljava/lang/Object;)Ljava/lang/Object;")
        .check_cast("java/lang/foreign/MemorySegment")
        .astore(5);

    // if (addr == null) return null;
    let found = c.new_label();
    c.aload(5)
        .branch(BranchOp::NonNull, found)
        .null()
        .return_object()
        .place(found);

    // slot 6: int n = paramSpec.length();
    // slot 7: int cCount = n;
    // slot 8: int k = 0;
    c.aload(2)
        .invoke_virtual("java/lang/String", "length", "()I")
        .dup()
        .istore(6)
        .istore(7)
        .int(0)
        .istore(8);

    // Count extra C args for array parameters (lowercase chars >= 'a').
    let count_loop = c.new_label();
    let count_done = c.new_label();
    let count_next = c.new_label();
    c.place(count_loop)
        .iload(8)
        .iload(6)
        .branch(BranchOp::ICmpGe, count_done)
        .aload(2)
        .iload(8)
        .invoke_virtual("java/lang/String", "charAt", "(I)C")
        .int(b'a' as i32)
        .branch(BranchOp::ICmpLt, count_next)
        .iload(7)
        .int(1)
        .iadd()
        .istore(7)
        .place(count_next)
        .iload(8)
        .int(1)
        .iadd()
        .istore(8)
        .goto(count_loop)
        .place(count_done);

    // Allocate arrays:
    // slot 9:  MemoryLayout[] cLayouts = new MemoryLayout[cCount];
    // slot 10: int[] reorder = new int[cCount];
    // slot 11: Class[] javaPtypes = new Class[n];
    // slot 12: MethodHandle[] filters = new MethodHandle[cCount];
    // slot 13: int ci = 0;
    c.iload(7)
        .new_array("java/lang/foreign/MemoryLayout")
        .astore(9)
        .iload(7)
        .raw(Instruction::Newarray(ArrayType::Int))
        .astore(10)
        .iload(6)
        .new_array("java/lang/Class")
        .astore(11)
        .iload(7)
        .new_array("java/lang/invoke/MethodHandle")
        .astore(12)
        .int(0)
        .istore(13)
        .int(0)
        .istore(8);

    // Populate cLayouts, reorder, javaPtypes, filters.
    // slot 14: int ch;
    let fill_loop = c.new_label();
    let fill_done = c.new_label();
    let is_scalar = c.new_label();
    let fill_next = c.new_label();
    c.place(fill_loop)
        .iload(8)
        .iload(6)
        .branch(BranchOp::ICmpGe, fill_done)
        .aload(2)
        .iload(8)
        .invoke_virtual("java/lang/String", "charAt", "(I)C")
        .istore(14);

    // javaPtypes[k] = classFor(ch);
    c.aload(11)
        .iload(8)
        .iload(14)
        .invoke_static(owner, "classFor", "(I)Ljava/lang/Class;")
        .raw(Instruction::Aastore);

    // if (ch < 'a') goto is_scalar;
    c.iload(14).int(b'a' as i32).branch(BranchOp::ICmpLt, is_scalar);

    // Array parameter:
    // cLayouts[ci] = ValueLayout.ADDRESS;
    // cLayouts[ci + 1] = ValueLayout.JAVA_INT;
    // reorder[ci] = k;
    // reorder[ci + 1] = k;
    // filters[ci] = ofArrayHandle(ch);
    // filters[ci + 1] = MethodHandles.arrayLength(javaPtypes[k]);
    // ci += 2;
    c.aload(9)
        .iload(13)
        .get_static(
            "java/lang/foreign/ValueLayout",
            "ADDRESS",
            "Ljava/lang/foreign/AddressLayout;",
        )
        .raw(Instruction::Aastore)
        .aload(9)
        .iload(13)
        .int(1)
        .iadd()
        .get_static(
            "java/lang/foreign/ValueLayout",
            "JAVA_INT",
            "Ljava/lang/foreign/ValueLayout$OfInt;",
        )
        .raw(Instruction::Aastore)
        .aload(10)
        .iload(13)
        .iload(8)
        .raw(Instruction::Iastore)
        .aload(10)
        .iload(13)
        .int(1)
        .iadd()
        .iload(8)
        .raw(Instruction::Iastore)
        .aload(12)
        .iload(13)
        .iload(14)
        .invoke_static(owner, "ofArrayHandle", "(I)Ljava/lang/invoke/MethodHandle;")
        .raw(Instruction::Aastore)
        .aload(12)
        .iload(13)
        .int(1)
        .iadd()
        .aload(11)
        .iload(8)
        .raw(Instruction::Aaload)
        .invoke_static(
            "java/lang/invoke/MethodHandles",
            "arrayLength",
            "(Ljava/lang/Class;)Ljava/lang/invoke/MethodHandle;",
        )
        .raw(Instruction::Aastore)
        .iload(13)
        .int(2)
        .iadd()
        .istore(13)
        .goto(fill_next);

    // Scalar parameter:
    // cLayouts[ci] = layoutFor(ch);
    // reorder[ci] = k;
    // ci += 1;
    c.place(is_scalar)
        .aload(9)
        .iload(13)
        .iload(14)
        .invoke_static(owner, "layoutFor", "(I)Ljava/lang/foreign/MemoryLayout;")
        .raw(Instruction::Aastore)
        .aload(10)
        .iload(13)
        .iload(8)
        .raw(Instruction::Iastore)
        .iload(13)
        .int(1)
        .iadd()
        .istore(13);

    c.place(fill_next)
        .iload(8)
        .int(1)
        .iadd()
        .istore(8)
        .goto(fill_loop)
        .place(fill_done);

    // slot 15: FunctionDescriptor fdesc;
    let non_void_ret = c.new_label();
    let after_fdesc = c.new_label();
    c.iload(3)
        .int(b'V' as i32)
        .branch(BranchOp::ICmpNe, non_void_ret)
        .aload(9)
        .invoke_static_interface(
            "java/lang/foreign/FunctionDescriptor",
            "ofVoid",
            "([Ljava/lang/foreign/MemoryLayout;)Ljava/lang/foreign/FunctionDescriptor;",
        )
        .astore(15)
        .goto(after_fdesc)
        .place(non_void_ret)
        .iload(3)
        .invoke_static(owner, "layoutFor", "(I)Ljava/lang/foreign/MemoryLayout;")
        .aload(9)
        .invoke_static_interface(
            "java/lang/foreign/FunctionDescriptor",
            "of",
            "(Ljava/lang/foreign/MemoryLayout;[Ljava/lang/foreign/MemoryLayout;)Ljava/lang/foreign/FunctionDescriptor;",
        )
        .astore(15)
        .place(after_fdesc);

    // slot 16: MethodHandle mh = LINKER.downcallHandle(addr, fdesc, optsFor(mode));
    let check_critical = c.new_label();
    let use_no_opts = c.new_label();
    let call_downcall = c.new_label();
    c.get_static(owner, "LINKER", "Ljava/lang/foreign/Linker;")
        .aload(5)
        .aload(15)
        .iload(4)
        .int(2)
        .branch(BranchOp::ICmpNe, check_critical)
        .get_static(
            owner,
            "CRITICAL_HEAP_OPTS",
            "[Ljava/lang/foreign/Linker$Option;",
        )
        .goto(call_downcall)
        .place(check_critical)
        .iload(4)
        .int(1)
        .branch(BranchOp::ICmpNe, use_no_opts)
        .get_static(owner, "CRITICAL_OPTS", "[Ljava/lang/foreign/Linker$Option;")
        .goto(call_downcall)
        .place(use_no_opts)
        .get_static(owner, "NO_OPTS", "[Ljava/lang/foreign/Linker$Option;")
        .place(call_downcall)
        .invoke_interface(
            "java/lang/foreign/Linker",
            "downcallHandle",
            "(Ljava/lang/foreign/MemorySegment;Ljava/lang/foreign/FunctionDescriptor;[Ljava/lang/foreign/Linker$Option;)Ljava/lang/invoke/MethodHandle;",
        )
        .astore(16);

    // if (cCount > n) {
    //   mh = MethodHandles.filterArguments(mh, 0, filters);
    //   mh = MethodHandles.permuteArguments(mh, MethodType.methodType(classFor(retChar), javaPtypes), reorder);
    // }
    let no_arrays = c.new_label();
    c.iload(7)
        .iload(6)
        .branch(BranchOp::ICmpLe, no_arrays)
        .aload(16)
        .int(0)
        .aload(12)
        .invoke_static(
            "java/lang/invoke/MethodHandles",
            "filterArguments",
            "(Ljava/lang/invoke/MethodHandle;I[Ljava/lang/invoke/MethodHandle;)Ljava/lang/invoke/MethodHandle;",
        )
        .iload(3)
        .invoke_static(owner, "classFor", "(I)Ljava/lang/Class;")
        .aload(11)
        .invoke_static(
            "java/lang/invoke/MethodType",
            "methodType",
            "(Ljava/lang/Class;[Ljava/lang/Class;)Ljava/lang/invoke/MethodType;",
        )
        .aload(10)
        .invoke_static(
            "java/lang/invoke/MethodHandles",
            "permuteArguments",
            "(Ljava/lang/invoke/MethodHandle;Ljava/lang/invoke/MethodType;[I)Ljava/lang/invoke/MethodHandle;",
        )
        .astore(16)
        .place(no_arrays);

    c.aload(16).return_object();
    c
}

/// Builds the Java 8–21 base Multi-Release stub for `FfmBinder` (classfile 52,
/// zero references to `java.lang.foreign`).
///
/// Always returns `null` so Java 8–21 JVMs fall back to JNI without ever touching
/// Panama FFM classes, while Java 22+ loads the full implementation from
/// `META-INF/versions/22/...`.
pub fn build_ffm_binder_base_stub_class(library_name: &str) -> ClassBuilder {
    let internal_name = ffm_binder_class_name(library_name);
    let mut bind = CodeBuilder::new();
    bind.null().return_object();
    ClassBuilder::new(&internal_name).method(
        MethodSpec::public_static(
            "bind",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;II)Ljava/lang/invoke/MethodHandle;",
        )
        .code(bind),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NativeManifest, NativeRegistrar};

    #[test]
    fn builds_verified_loader_ffm_binder_and_bridge() {
        let loader_bytes = crate::loader::build_native_loader_class("crema")
            .build()
            .expect("NativeLoader should verify");
        assert!(!loader_bytes.is_empty());

        let binder_bytes = build_ffm_binder_class("crema")
            .build()
            .expect("FfmBinder should verify");
        assert!(!binder_bytes.is_empty());

        let manifest = NativeManifest::new();
        unsafe {
            manifest
                .register_native_ffm(
                    "dev/crema/TestBridge",
                    "unpack",
                    "([JII[I)Z",
                    std::ptr::null_mut(),
                    "__mocha_ffm_crema_unpack_12345678",
                )
                .unwrap();
            manifest
                .register_native_ffm_with_mode(
                    "dev/crema/TestBridge",
                    "add",
                    "(DD)D",
                    std::ptr::null_mut(),
                    "__mocha_ffm_crema_add_87654321",
                    crate::FfmMode::Critical,
                )
                .unwrap();
            manifest
                .register_native_ffm_with_mode(
                    "dev/crema/TestBridge",
                    "save",
                    "()Z",
                    std::ptr::null_mut(),
                    "__mocha_ffm_crema_save_11223344",
                    crate::FfmMode::Standard,
                )
                .unwrap();
        }
        let bridges = manifest.build_bridge_classes(Some("crema"));
        assert_eq!(bridges.len(), 1);
        let bridge_bytes = bridges[0].build().expect("FFM bridge class should verify");
        assert!(!bridge_bytes.is_empty());
    }
}
