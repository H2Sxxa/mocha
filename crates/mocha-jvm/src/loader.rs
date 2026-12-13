//! Synthesizes a self-extracting JVM `NativeLoader` class so a bundled native
//! library at `/META-INF/natives/<os>-<arch>/<lib>` inside a `.jar` is
//! extracted and loaded via `System.load(...)` automatically (falling back to
//! `System.loadLibrary(...)` when not bundled).

use mocha_bytecode::{
    BranchOp, ClassBuilder, CodeBuilder, FieldAccessFlags, FieldSpec, Instruction,
    MethodAccessFlags, MethodSpec,
};

/// Returns the internal JVM class name of the generated native loader for `lib_name`.
///
/// Each library gets its own subpackage (`mocha/generated/<lib>/NativeLoader`)
/// so multiple Mocha JARs loaded in the same JPMS `ModuleLayer` (such as
/// NeoForge / Forge) never collide on a split package.
pub fn native_loader_class_name(lib_name: &str) -> String {
    let mut sanitized: String = lib_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() || sanitized.starts_with(|c: char| c.is_ascii_digit()) {
        sanitized.insert(0, '_');
    }
    format!("mocha/generated/{sanitized}/NativeLoader")
}

/// Emits a call to the generated `NativeLoader.load()` inside `<clinit>`.
pub fn emit_native_loader_call(code: &mut CodeBuilder, lib_name: &str) {
    let loader_class = native_loader_class_name(lib_name);
    code.invoke_static(&loader_class, "load", "()V");
}

/// Builds a JDK 8–25 compatible `NativeLoader` class with `public static synchronized void load()`.
pub fn build_native_loader_class(lib_name: &str) -> ClassBuilder {
    let internal_name = native_loader_class_name(lib_name);
    let dot_name = internal_name.replace('/', ".");

    let mut code = CodeBuilder::new();

    // if (LOADED) return;
    let not_loaded = code.new_label();
    code.get_static(&internal_name, "LOADED", "Z")
        .branch(BranchOp::Eq, not_loaded)
        .return_void()
        .place(not_loaded);

    // slot 0: osName = System.getProperty("os.name", "").toLowerCase(Locale.ROOT)
    code.string("os.name")
        .string("")
        .invoke_static(
            "java/lang/System",
            "getProperty",
            "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
        )
        .get_static("java/util/Locale", "ROOT", "Ljava/util/Locale;")
        .invoke_virtual(
            "java/lang/String",
            "toLowerCase",
            "(Ljava/util/Locale;)Ljava/lang/String;",
        )
        .astore(0);

    // Default: linux, "lib", ".so" (slots 1, 2, 3)
    code.string("linux")
        .astore(1)
        .string("lib")
        .astore(2)
        .string(".so")
        .astore(3);

    // if (osName.contains("win")) { os="windows"; prefix=""; ext=".dll"; }
    let not_win = code.new_label();
    code.aload(0)
        .string("win")
        .invoke_virtual("java/lang/String", "contains", "(Ljava/lang/CharSequence;)Z")
        .branch(BranchOp::Eq, not_win)
        .string("windows")
        .astore(1)
        .string("")
        .astore(2)
        .string(".dll")
        .astore(3)
        .place(not_win);

    // if (osName.contains("mac")) { os="macos"; prefix="lib"; ext=".dylib"; }
    let not_mac = code.new_label();
    code.aload(0)
        .string("mac")
        .invoke_virtual("java/lang/String", "contains", "(Ljava/lang/CharSequence;)Z")
        .branch(BranchOp::Eq, not_mac)
        .string("macos")
        .astore(1)
        .string("lib")
        .astore(2)
        .string(".dylib")
        .astore(3)
        .place(not_mac);

    // if (osName.contains("darwin")) { os="macos"; prefix="lib"; ext=".dylib"; }
    let not_darwin = code.new_label();
    code.aload(0)
        .string("darwin")
        .invoke_virtual("java/lang/String", "contains", "(Ljava/lang/CharSequence;)Z")
        .branch(BranchOp::Eq, not_darwin)
        .string("macos")
        .astore(1)
        .string("lib")
        .astore(2)
        .string(".dylib")
        .astore(3)
        .place(not_darwin);

    // slot 4: osArch = System.getProperty("os.arch", "").toLowerCase(Locale.ROOT)
    code.string("os.arch")
        .string("")
        .invoke_static(
            "java/lang/System",
            "getProperty",
            "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
        )
        .get_static("java/util/Locale", "ROOT", "Ljava/util/Locale;")
        .invoke_virtual(
            "java/lang/String",
            "toLowerCase",
            "(Ljava/util/Locale;)Ljava/lang/String;",
        )
        .astore(4);

    // slot 5: arch = "x86_64"
    code.string("x86_64").astore(5);

    let not_aarch64 = code.new_label();
    code.aload(4)
        .string("aarch64")
        .invoke_virtual("java/lang/String", "contains", "(Ljava/lang/CharSequence;)Z")
        .branch(BranchOp::Eq, not_aarch64)
        .string("aarch64")
        .astore(5)
        .place(not_aarch64);

    let not_arm64 = code.new_label();
    code.aload(4)
        .string("arm64")
        .invoke_virtual("java/lang/String", "contains", "(Ljava/lang/CharSequence;)Z")
        .branch(BranchOp::Eq, not_arm64)
        .string("aarch64")
        .astore(5)
        .place(not_arm64);

    // slot 6: resPath = "/META-INF/natives/" + os + "-" + arch + "/" + prefix + libName + ext
    code.string("/META-INF/natives/")
        .aload(1)
        .invoke_virtual(
            "java/lang/String",
            "concat",
            "(Ljava/lang/String;)Ljava/lang/String;",
        )
        .string("-")
        .invoke_virtual(
            "java/lang/String",
            "concat",
            "(Ljava/lang/String;)Ljava/lang/String;",
        )
        .aload(5)
        .invoke_virtual(
            "java/lang/String",
            "concat",
            "(Ljava/lang/String;)Ljava/lang/String;",
        )
        .string("/")
        .invoke_virtual(
            "java/lang/String",
            "concat",
            "(Ljava/lang/String;)Ljava/lang/String;",
        )
        .aload(2)
        .invoke_virtual(
            "java/lang/String",
            "concat",
            "(Ljava/lang/String;)Ljava/lang/String;",
        )
        .string(lib_name)
        .invoke_virtual(
            "java/lang/String",
            "concat",
            "(Ljava/lang/String;)Ljava/lang/String;",
        )
        .aload(3)
        .invoke_virtual(
            "java/lang/String",
            "concat",
            "(Ljava/lang/String;)Ljava/lang/String;",
        )
        .astore(6);

    // slot 7: in = Class.forName(dot_name).getResourceAsStream(resPath)
    code.string(&dot_name)
        .invoke_static(
            "java/lang/Class",
            "forName",
            "(Ljava/lang/String;)Ljava/lang/Class;",
        )
        .aload(6)
        .invoke_virtual(
            "java/lang/Class",
            "getResourceAsStream",
            "(Ljava/lang/String;)Ljava/io/InputStream;",
        )
        .astore(7);

    // if (in == null) { LOADED = true; System.loadLibrary(lib_name); tryInitUpcalls(); return; }
    let has_resource = code.new_label();
    code.aload(7)
        .branch(BranchOp::NonNull, has_resource)
        .int(1)
        .put_static(&internal_name, "LOADED", "Z")
        .string(lib_name)
        .invoke_static("java/lang/System", "loadLibrary", "(Ljava/lang/String;)V")
        .invoke_static(&internal_name, "tryInitUpcalls", "()V")
        .return_void()
        .place(has_resource);

    // slot 8: tmp = Files.createTempFile("mocha-<lib>-", ext, new FileAttribute[0])
    code.string(format!("mocha-{lib_name}-"))
        .aload(3)
        .int(0)
        .new_array("java/nio/file/attribute/FileAttribute")
        .invoke_static(
            "java/nio/file/Files",
            "createTempFile",
            "(Ljava/lang/String;Ljava/lang/String;[Ljava/nio/file/attribute/FileAttribute;)Ljava/nio/file/Path;",
        )
        .astore(8);

    // tmp.toFile().deleteOnExit();
    code.aload(8)
        .invoke_interface("java/nio/file/Path", "toFile", "()Ljava/io/File;")
        .invoke_virtual("java/io/File", "deleteOnExit", "()V");

    // Files.copy(in, tmp, new CopyOption[] { StandardCopyOption.REPLACE_EXISTING });
    code.aload(7)
        .aload(8)
        .int(1)
        .new_array("java/nio/file/CopyOption")
        .dup()
        .int(0)
        .get_static(
            "java/nio/file/StandardCopyOption",
            "REPLACE_EXISTING",
            "Ljava/nio/file/StandardCopyOption;",
        )
        .raw(Instruction::Aastore)
        .invoke_static(
            "java/nio/file/Files",
            "copy",
            "(Ljava/io/InputStream;Ljava/nio/file/Path;[Ljava/nio/file/CopyOption;)J",
        )
        .raw(Instruction::Pop2);

    // in.close();
    code.aload(7)
        .invoke_virtual("java/io/InputStream", "close", "()V");

    // Mark LOADED before System.load so re-entrant <clinit> triggered by
    // FindClass inside JNI_OnLoad does not extract and load a second copy.
    code.int(1)
        .put_static(&internal_name, "LOADED", "Z")
        .aload(8)
        .invoke_interface(
            "java/nio/file/Path",
            "toAbsolutePath",
            "()Ljava/nio/file/Path;",
        )
        .invoke_interface("java/nio/file/Path", "toString", "()Ljava/lang/String;")
        .dup()
        .put_static(&internal_name, "LOADED_PATH", "Ljava/lang/String;")
        .invoke_static("java/lang/System", "load", "(Ljava/lang/String;)V")
        .invoke_static(&internal_name, "tryInitUpcalls", "()V")
        .return_void();

    let upcall_runtime = crate::ffm_upcall::ffm_upcall_runtime_class_name(lib_name);
    let mut try_init_upcalls = CodeBuilder::new();
    let up_try_start = try_init_upcalls.new_label();
    let up_try_end = try_init_upcalls.new_label();
    let up_catch = try_init_upcalls.new_label();
    try_init_upcalls
        .place(up_try_start)
        .get_static(&internal_name, "LOADED_PATH", "Ljava/lang/String;")
        .invoke_static(&upcall_runtime, "init", "(Ljava/lang/String;)V")
        .place(up_try_end)
        .return_void()
        .place(up_catch)
        .pop()
        .return_void()
        .try_catch(
            up_try_start,
            up_try_end,
            up_catch,
            Some("java/lang/Throwable"),
        );

    let ffm_binder = crate::ffm::ffm_binder_class_name(lib_name);
    let mut try_bind = CodeBuilder::new();
    let not_disabled = try_bind.new_label();
    let try_start = try_bind.new_label();
    let try_end = try_bind.new_label();
    let catch_handler = try_bind.new_label();

    // if (FFM_DISABLED) return null;
    try_bind
        .get_static(&internal_name, "FFM_DISABLED", "Z")
        .branch(BranchOp::Eq, not_disabled)
        .null()
        .return_object()
        .place(not_disabled)
        // try { return FfmBinder.bind(LOADED_PATH, symbol, paramSpec, retChar, mode); }
        .place(try_start)
        .get_static(&internal_name, "LOADED_PATH", "Ljava/lang/String;")
        .aload(0)
        .aload(1)
        .iload(2)
        .iload(3)
        .invoke_static(
            &ffm_binder,
            "bind",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;II)Ljava/lang/invoke/MethodHandle;",
        )
        .place(try_end)
        .return_object()
        // catch (Throwable t) { FFM_DISABLED = true; return null; }
        .place(catch_handler)
        .pop()
        .int(1)
        .put_static(&internal_name, "FFM_DISABLED", "Z")
        .null()
        .return_object()
        .try_catch(
            try_start,
            try_end,
            catch_handler,
            Some("java/lang/Throwable"),
        );

    ClassBuilder::new(internal_name)
        .field(FieldSpec::new(
            "LOADED",
            "Z",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::STATIC,
        ))
        .field(FieldSpec::new(
            "LOADED_PATH",
            "Ljava/lang/String;",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::STATIC,
        ))
        .field(FieldSpec::new(
            "FFM_DISABLED",
            "Z",
            FieldAccessFlags::PRIVATE | FieldAccessFlags::STATIC,
        ))
        .method(
            MethodSpec::new(
                "load",
                "()V",
                MethodAccessFlags::PUBLIC
                    | MethodAccessFlags::STATIC
                    | MethodAccessFlags::SYNCHRONIZED,
            )
            .code(code),
        )
        .method(
            MethodSpec::new(
                "tryInitUpcalls",
                "()V",
                MethodAccessFlags::PRIVATE | MethodAccessFlags::STATIC,
            )
            .code(try_init_upcalls),
        )
        .method(
            MethodSpec::new(
                "tryBindFfm",
                "(Ljava/lang/String;Ljava/lang/String;II)Ljava/lang/invoke/MethodHandle;",
                MethodAccessFlags::PUBLIC | MethodAccessFlags::STATIC,
            )
            .code(try_bind),
        )
}
