//! Offline `.jar` packaging ABI used by `mocha pack`.
//!
//! A `cdylib` crate exports `mocha_pack_jar_v1` and `mocha_pack_free_v1` via
//! [`mocha_pack!`](crate::mocha_pack). `mocha pack` compiles the `cdylib`,
//! invokes `mocha_pack_jar_v1` with the resolved native library name, merges
//! `[package.metadata.mocha]` resources (and optionally the compiled native
//! binary), and writes the final `.jar` — with zero `bin` or `build.rs`.

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    slice,
};

use mocha_bytecode::JarError;

use crate::JvmJarBuilder;

/// C-ABI owned byte buffer returned by `mocha_pack_jar_v1` and released by
/// `mocha_pack_free_v1`.
#[repr(C)]
pub struct MochaPackBuffer {
    pub ptr: *mut u8,
    pub len: usize,
    pub cap: usize,
    pub is_error: bool,
    pub has_natives: bool,
}

impl MochaPackBuffer {
    fn from_vec(mut bytes: Vec<u8>, is_error: bool, has_natives: bool) -> Self {
        let ptr = bytes.as_mut_ptr();
        let len = bytes.len();
        let cap = bytes.capacity();
        std::mem::forget(bytes);
        Self {
            ptr,
            len,
            cap,
            is_error,
            has_natives,
        }
    }
}

/// Entry-point helper invoked by [`mocha_pack!`](crate::mocha_pack).
///
/// # Safety
///
/// `lib_name_ptr` must be valid for `lib_name_len` UTF-8 bytes (or null when `lib_name_len == 0`).
pub unsafe fn run_mocha_pack<F>(
    lib_name_ptr: *const u8,
    lib_name_len: usize,
    build: F,
) -> MochaPackBuffer
where
    F: FnOnce(JvmJarBuilder, &str) -> Result<JvmJarBuilder, JarError>,
{
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<Vec<u8>, String> {
        let lib_name = if lib_name_len == 0 {
            ""
        } else if lib_name_ptr.is_null() {
            return Err("mocha_pack_jar_v1 received null library name pointer".to_string());
        } else {
            // SAFETY: Caller guarantees `lib_name_ptr` is readable for `lib_name_len` bytes.
            let slice = unsafe { slice::from_raw_parts(lib_name_ptr, lib_name_len) };
            std::str::from_utf8(slice)
                .map_err(|error| format!("library name is not valid UTF-8: {error}"))?
        };
        let jar = build(JvmJarBuilder::new(), lib_name).map_err(|error| error.to_string())?;
        jar.build_bytes().map_err(|error| error.to_string())
    }));

    let has_natives = crate::registry::has_any_natives();
    match outcome {
        Ok(Ok(bytes)) => MochaPackBuffer::from_vec(bytes, false, has_natives),
        Ok(Err(message)) => MochaPackBuffer::from_vec(message.into_bytes(), true, has_natives),
        Err(payload) => {
            let message = format!(
                "mocha_pack! panicked: {}",
                crate::__private::panic_message(payload)
            );
            MochaPackBuffer::from_vec(message.into_bytes(), true, has_natives)
        }
    }
}

/// Releases a [`MochaPackBuffer`] allocated by [`run_mocha_pack`].
///
/// # Safety
///
/// `buf` must have been returned by `mocha_pack_jar_v1` in this same library
/// and must not be freed more than once.
pub unsafe fn free_mocha_pack_buffer(buf: MochaPackBuffer) {
    if buf.ptr.is_null() || buf.cap == 0 {
        return;
    }
    // SAFETY: Reconstructs the exact `Vec<u8>` forgotten in `MochaPackBuffer::from_vec`.
    unsafe {
        drop(Vec::from_raw_parts(buf.ptr, buf.len, buf.cap));
    }
}

/// Exports `mocha_pack_jar_v1` and `mocha_pack_free_v1` from a `cdylib` so
/// `mocha pack` can package `.class` files directly without a `bin` or `build.rs`.
///
/// # Example
/// ```ignore
/// mocha_jvm::mocha_pack!(|jar, lib| {
///     let manifest = collect_natives();
///     jar.add_native_manifest(&manifest, Some(lib))?
///         .add_class(ModConfig::class_builder_with_library(lib))?
///         .add_class(mod_events::class_builder())?
///         .add_class(mod_entry_class())
/// });
/// ```
#[macro_export]
macro_rules! mocha_pack {
    (|$jar:ident, $lib:ident| $body:block) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn mocha_pack_jar_v1(
            lib_name_ptr: *const u8,
            lib_name_len: usize,
        ) -> $crate::MochaPackBuffer {
            // SAFETY: Forwards the caller-provided slice pointer/length to `run_mocha_pack`.
            unsafe {
                $crate::run_mocha_pack(
                    lib_name_ptr,
                    lib_name_len,
                    |$jar: $crate::JvmJarBuilder, $lib: &str| -> ::core::result::Result<$crate::JvmJarBuilder, $crate::JarError> {
                        $body
                    },
                )
            }
        }

        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn mocha_pack_free_v1(buf: $crate::MochaPackBuffer) {
            // SAFETY: Releases a buffer produced by `mocha_pack_jar_v1` in this library.
            unsafe {
                $crate::free_mocha_pack_buffer(buf);
            }
        }
    };
}
