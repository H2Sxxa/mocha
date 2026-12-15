use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::{
    Expr, Fields, ItemStruct, Meta, Token, Type,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
};

pub(crate) struct SharedArgs {
    class: Expr,
}

impl Parse for SharedArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut class = None;
        let items = Punctuated::<Meta, Token![,]>::parse_terminated(input)?;
        for meta in items {
            let Meta::NameValue(nv) = meta else {
                return Err(syn::Error::new_spanned(
                    meta,
                    "expected `class = \"pkg/ClassName\"`",
                ));
            };
            if nv.path.is_ident("class") {
                class = Some(nv.value);
            } else {
                return Err(syn::Error::new_spanned(
                    nv.path,
                    "unsupported #[mocha_shared] argument; expected `class`",
                ));
            }
        }
        let class = class.ok_or_else(|| {
            syn::Error::new(
                input.span(),
                "#[mocha_shared] requires `class = \"pkg/ClassName\"`",
            )
        })?;
        Ok(Self { class })
    }
}

#[derive(Clone, Copy)]
enum FieldKind {
    Bool,
    I32,
    F32,
    I64,
    F64,
}

impl FieldKind {
    fn parse(ty: &Type) -> syn::Result<Self> {
        let Type::Path(path) = ty else {
            return Err(syn::Error::new_spanned(
                ty,
                "#[mocha_shared] fields must be one of: bool, i32, f32, i64, f64",
            ));
        };
        let Some(ident) = path.path.get_ident() else {
            return Err(syn::Error::new_spanned(
                ty,
                "#[mocha_shared] fields must be one of: bool, i32, f32, i64, f64",
            ));
        };
        match ident.to_string().as_str() {
            "bool" => Ok(Self::Bool),
            "i32" => Ok(Self::I32),
            "f32" => Ok(Self::F32),
            "i64" => Ok(Self::I64),
            "f64" => Ok(Self::F64),
            _ => Err(syn::Error::new_spanned(
                ty,
                "#[mocha_shared] fields must be one of: bool, i32, f32, i64, f64",
            )),
        }
    }

    fn size_align(self) -> (usize, usize) {
        match self {
            Self::Bool => (1, 1),
            Self::I32 | Self::F32 => (4, 4),
            Self::I64 | Self::F64 => (8, 8),
        }
    }

    fn rust_type(self) -> TokenStream2 {
        match self {
            Self::Bool => quote!(bool),
            Self::I32 => quote!(i32),
            Self::F32 => quote!(f32),
            Self::I64 => quote!(i64),
            Self::F64 => quote!(f64),
        }
    }

    fn state_getter(self) -> TokenStream2 {
        match self {
            Self::Bool => quote!(get_bool),
            Self::I32 => quote!(get_i32),
            Self::F32 => quote!(get_f32),
            Self::I64 => quote!(get_i64),
            Self::F64 => quote!(get_f64),
        }
    }

    fn state_setter(self) -> TokenStream2 {
        match self {
            Self::Bool => quote!(set_bool),
            Self::I32 => quote!(set_i32),
            Self::F32 => quote!(set_f32),
            Self::I64 => quote!(set_i64),
            Self::F64 => quote!(set_f64),
        }
    }

    fn jvm_getter_descriptor(self) -> &'static str {
        match self {
            Self::Bool => "()Z",
            Self::I32 => "()I",
            Self::F32 => "()F",
            Self::I64 => "()J",
            Self::F64 => "()D",
        }
    }

    fn jvm_setter_descriptor(self) -> &'static str {
        match self {
            Self::Bool => "(Z)V",
            Self::I32 => "(I)V",
            Self::F32 => "(F)V",
            Self::I64 => "(J)V",
            Self::F64 => "(D)V",
        }
    }

    fn java_value_kind(self, rt: &TokenStream2) -> TokenStream2 {
        match self {
            Self::Bool | Self::I32 => quote!(#rt::__private::JavaValueKind::Int),
            Self::F32 => quote!(#rt::__private::JavaValueKind::Float),
            Self::I64 => quote!(#rt::__private::JavaValueKind::Long),
            Self::F64 => quote!(#rt::__private::JavaValueKind::Double),
        }
    }

    fn jvm_value_descriptor(self) -> &'static str {
        match self {
            Self::Bool => "Z",
            Self::I32 => "I",
            Self::F32 => "F",
            Self::I64 => "J",
            Self::F64 => "D",
        }
    }

    fn emit_jvm_getter(self, rt: &TokenStream2, offset: i32) -> TokenStream2 {
        match self {
            Self::Bool => quote! {
                let mut code = #rt::mocha_bytecode::CodeBuilder::new();
                code.get_static(Self::CLASS_NAME, "BUF", "Ljava/nio/ByteBuffer;")
                    .int(#offset)
                    .invoke_virtual("java/nio/ByteBuffer", "get", "(I)B")
                    .if_else(
                        #rt::mocha_bytecode::BranchOp::Eq,
                        |then_branch| { then_branch.int(1); },
                        |else_branch| { else_branch.int(0); },
                    )
                    .return_int();
                code
            },
            Self::I32 => quote! {
                let mut code = #rt::mocha_bytecode::CodeBuilder::new();
                code.get_static(Self::CLASS_NAME, "BUF", "Ljava/nio/ByteBuffer;")
                    .int(#offset)
                    .invoke_virtual("java/nio/ByteBuffer", "getInt", "(I)I")
                    .return_int();
                code
            },
            Self::F32 => quote! {
                let mut code = #rt::mocha_bytecode::CodeBuilder::new();
                code.get_static(Self::CLASS_NAME, "BUF", "Ljava/nio/ByteBuffer;")
                    .int(#offset)
                    .invoke_virtual("java/nio/ByteBuffer", "getFloat", "(I)F")
                    .return_float();
                code
            },
            Self::I64 => quote! {
                let mut code = #rt::mocha_bytecode::CodeBuilder::new();
                code.get_static(Self::CLASS_NAME, "BUF", "Ljava/nio/ByteBuffer;")
                    .int(#offset)
                    .invoke_virtual("java/nio/ByteBuffer", "getLong", "(I)J")
                    .return_long();
                code
            },
            Self::F64 => quote! {
                let mut code = #rt::mocha_bytecode::CodeBuilder::new();
                code.get_static(Self::CLASS_NAME, "BUF", "Ljava/nio/ByteBuffer;")
                    .int(#offset)
                    .invoke_virtual("java/nio/ByteBuffer", "getDouble", "(I)D")
                    .return_double();
                code
            },
        }
    }

    fn emit_jvm_setter(self, rt: &TokenStream2, offset: i32) -> TokenStream2 {
        let (method, descriptor) = match self {
            Self::Bool => ("put", "(IB)Ljava/nio/ByteBuffer;"),
            Self::I32 => ("putInt", "(II)Ljava/nio/ByteBuffer;"),
            Self::F32 => ("putFloat", "(IF)Ljava/nio/ByteBuffer;"),
            Self::I64 => ("putLong", "(IJ)Ljava/nio/ByteBuffer;"),
            Self::F64 => ("putDouble", "(ID)Ljava/nio/ByteBuffer;"),
        };
        quote! {
            let mut code = #rt::mocha_bytecode::CodeBuilder::new();
            code.get_static(Self::CLASS_NAME, "BUF", "Ljava/nio/ByteBuffer;")
                .int(#offset)
                .load_arg(0)
                .invoke_virtual("java/nio/ByteBuffer", #method, #descriptor)
                .pop()
                .return_void();
            code
        }
    }
}

pub(crate) fn expand_shared(args: SharedArgs, item: ItemStruct) -> syn::Result<TokenStream2> {
    let class_name: TokenStream2 = match &args.class {
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(lit),
            ..
        }) => {
            let normalized = lit.value().trim().replace('.', "/");
            if normalized.is_empty() {
                return Err(syn::Error::new_spanned(
                    &args.class,
                    "`class` must not be empty",
                ));
            }
            quote!(#normalized)
        }
        expr => quote!(#expr),
    };
    if !item.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            item.generics,
            "#[mocha_shared] structs cannot have generic parameters",
        ));
    }

    let Fields::Named(fields) = &item.fields else {
        return Err(syn::Error::new_spanned(
            &item.fields,
            "#[mocha_shared] requires a struct with named fields",
        ));
    };

    let vis = &item.vis;
    let rt = crate::parse::runtime_crate();
    let struct_ident = &item.ident;
    let attrs = &item.attrs;

    let mut cursor = 0usize;
    let mut rust_accessors = Vec::new();
    let mut jvm_methods = Vec::new();

    for field in &fields.named {
        let field_ident = field
            .ident
            .as_ref()
            .expect("named struct field must have an ident");
        let kind = FieldKind::parse(&field.ty)?;
        let (size, align) = kind.size_align();
        let offset = (cursor + align - 1) & !(align - 1);
        cursor = offset + size;

        let rust_ty = kind.rust_type();
        let get_fn = kind.state_getter();
        let set_fn = kind.state_setter();
        let setter_ident = format_ident!("set_{}", field_ident);

        let field_name = field_ident.to_string();
        let setter_name = format!("set_{field_name}");
        let getter_desc = kind.jvm_getter_descriptor();
        let setter_desc = kind.jvm_setter_descriptor();
        let emit_get_ident = format_ident!("__mocha_emit_{field_name}");
        let emit_set_ident = format_ident!("__mocha_emit_set_{field_name}");
        let kind_get_ident = format_ident!("__mocha_kind_{field_name}");
        let kind_set_ident = format_ident!("__mocha_kind_set_{field_name}");
        let desc_get_ident = format_ident!("__mocha_desc_{field_name}");
        let desc_set_ident = format_ident!("__mocha_desc_set_{field_name}");
        let get_kind = kind.java_value_kind(&rt);
        let value_descriptor = kind.jvm_value_descriptor();

        rust_accessors.push(quote! {
            pub fn #field_ident() -> #rust_ty {
                Self::state().#get_fn(#offset)
            }

            pub fn #setter_ident(value: #rust_ty) {
                Self::state().#set_fn(#offset, value);
            }

            #rt::__if_pack! {
                #[doc(hidden)]
                #[allow(dead_code, non_snake_case)]
                pub fn #emit_get_ident(
                    code: &mut #rt::mocha_bytecode::CodeBuilder,
                ) -> #rt::__private::JavaValueKind {
                    code.invoke_static(Self::CLASS_NAME, #field_name, #getter_desc);
                    #get_kind
                }

                #[doc(hidden)]
                #[allow(dead_code, non_snake_case)]
                pub fn #emit_set_ident(
                    code: &mut #rt::mocha_bytecode::CodeBuilder,
                ) -> #rt::__private::JavaValueKind {
                    code.invoke_static(Self::CLASS_NAME, #setter_name, #setter_desc);
                    #rt::__private::JavaValueKind::Void
                }

                #[doc(hidden)]
                #[allow(dead_code, non_snake_case)]
                pub fn #kind_get_ident() -> #rt::__private::JavaValueKind {
                    #get_kind
                }

                #[doc(hidden)]
                #[allow(dead_code, non_snake_case)]
                pub fn #kind_set_ident() -> #rt::__private::JavaValueKind {
                    #rt::__private::JavaValueKind::Void
                }

                #[doc(hidden)]
                #[allow(dead_code, non_snake_case)]
                pub fn #desc_get_ident() -> ::std::string::String {
                    ::std::string::String::from(#value_descriptor)
                }

                #[doc(hidden)]
                #[allow(dead_code, non_snake_case)]
                pub fn #desc_set_ident() -> ::std::string::String {
                    ::std::string::String::from("V")
                }
            }
        });

        let offset_i32 = i32::try_from(offset)
            .map_err(|_| syn::Error::new_spanned(field, "shared state offset exceeds i32::MAX"))?;
        let getter_code = kind.emit_jvm_getter(&rt, offset_i32);
        let setter_code = kind.emit_jvm_setter(&rt, offset_i32);

        jvm_methods.push(quote! {
            builder = builder
                .method(
                    #rt::mocha_bytecode::MethodSpec::public_static(#field_name, #getter_desc)
                        .code({ #getter_code }),
                )
                .method(
                    #rt::mocha_bytecode::MethodSpec::public_static(#setter_name, #setter_desc)
                        .code({ #setter_code }),
                );
        });
    }

    let total_bytes = cursor.max(8).div_ceil(8) * 8;
    let bind_thunk_ident = format_ident!("__mocha_shared_bind_{}", struct_ident);
    let bind_reg_ident = format_ident!("__mocha_shared_reg_{}", struct_ident);
    let auto_bind = crate::parse::emit_auto_submit(
        &rt,
        &format!("shared_bind_{struct_ident}"),
        quote!(#rt::__private::AutoItem::Native(#bind_reg_ident)),
    );
    let auto_class = crate::parse::emit_auto_submit(
        &rt,
        &format!("shared_class_{struct_ident}"),
        quote!(#rt::__private::AutoItem::SharedClass(#struct_ident::class_builder_with_library)),
    );

    Ok(quote! {
        #(#attrs)*
        #vis struct #struct_ident;

        #[doc(hidden)]
        #[allow(non_snake_case)]
        fn #bind_reg_ident(
            ctx: &dyn #rt::NativeRegistrar,
        ) -> ::std::result::Result<(), #rt::NativeError> {
            #struct_ident::register(ctx)
        }

        #auto_bind
        #rt::__if_pack! {
            #auto_class
        }

        #[allow(non_snake_case)]
        unsafe extern "system" fn #bind_thunk_ident(
            env: *mut #rt::__private::RawJniEnv,
            _class: #rt::__private::jobject,
        ) -> #rt::__private::jobject {
            // SAFETY: Called by the JVM from `<clinit>` with a live `JNIEnv`.
            unsafe {
                #rt::__private::bind_shared_state_thunk(env, #struct_ident::state())
            }
        }

        impl #struct_ident {
            pub const CLASS_NAME: &'static str = #class_name;
            pub const BYTE_LEN: usize = #total_bytes;
            pub const BIND_METHOD: &'static str = "__mocha_bind";

            /// Returns the process-lifetime `SharedState` backing this struct.
            pub fn state() -> #rt::SharedState {
                static STATE: ::std::sync::OnceLock<#rt::SharedState> =
                    ::std::sync::OnceLock::new();
                *STATE.get_or_init(|| #rt::SharedState::new(Self::BYTE_LEN))
            }

            /// Registers the one-time `<clinit>` native buffer binder with any
            /// [`NativeRegistrar`](mocha_jvm::NativeRegistrar) (`PluginContext`,
            /// `JniRegistrar`, or `NativeManifest`).
            pub fn register(
                ctx: &(impl #rt::NativeRegistrar + ?Sized),
            ) -> ::std::result::Result<(), #rt::NativeError> {
                // SAFETY: `#bind_thunk_ident` has the exact JNI signature
                // `()Ljava/nio/ByteBuffer;` and lives for the process lifetime.
                unsafe {
                    ctx.register_native_raw(
                        Self::CLASS_NAME,
                        Self::BIND_METHOD,
                        "()Ljava/nio/ByteBuffer;",
                        #bind_thunk_ident as *mut ::std::ffi::c_void,
                    )
                }
            }

            #rt::__if_pack! {
                /// Builds the companion JVM class (`BUF` + `<clinit>` + zero-JNI
                /// typed getters and setters) for Mocha Agent provisioning.
                pub fn class_builder() -> #rt::mocha_bytecode::ClassBuilder {
                    Self::build_class_with_optional_lib(::core::option::Option::None)
                }

                /// Builds the companion JVM class for standalone JAR usage, loading
                /// `library_name` via `System.loadLibrary` in `<clinit>` before
                /// binding the shared off-heap buffer.
                pub fn class_builder_with_library(library_name: &str) -> #rt::mocha_bytecode::ClassBuilder {
                    Self::build_class_with_optional_lib(::core::option::Option::Some(library_name))
                }

                fn build_class_with_optional_lib(
                    library_name: ::core::option::Option<&str>,
                ) -> #rt::mocha_bytecode::ClassBuilder {
                    let mut clinit = #rt::mocha_bytecode::CodeBuilder::new();
                    if let ::core::option::Option::Some(lib) = library_name {
                        #rt::emit_native_loader_call(&mut clinit, lib);
                    }
                    clinit
                        .invoke_static(Self::CLASS_NAME, Self::BIND_METHOD, "()Ljava/nio/ByteBuffer;")
                        .put_static(Self::CLASS_NAME, "BUF", "Ljava/nio/ByteBuffer;")
                        .return_void();

                    let mut builder = #rt::mocha_bytecode::ClassBuilder::new(Self::CLASS_NAME)
                        .field(#rt::mocha_bytecode::FieldSpec::new(
                            "BUF",
                            "Ljava/nio/ByteBuffer;",
                            #rt::mocha_bytecode::FieldAccessFlags::PUBLIC
                                | #rt::mocha_bytecode::FieldAccessFlags::STATIC
                                | #rt::mocha_bytecode::FieldAccessFlags::FINAL,
                        ))
                        .method(#rt::mocha_bytecode::MethodSpec::public_static_native(
                            Self::BIND_METHOD,
                            "()Ljava/nio/ByteBuffer;",
                        ))
                        .method(
                            #rt::mocha_bytecode::MethodSpec::new(
                                "<clinit>",
                                "()V",
                                #rt::mocha_bytecode::MethodAccessFlags::STATIC,
                            )
                            .code(clinit),
                        );
                    #(#jvm_methods)*
                    builder
                }

                /// Assembles the companion JVM classfile bytes.
                pub fn class_bytes(
                ) -> ::std::result::Result<::std::vec::Vec<u8>, #rt::mocha_bytecode::BuildError> {
                    Self::class_builder().build()
                }
            }

            #(#rust_accessors)*
        }

        impl #rt::JvmClass for #struct_ident {
            const CLASS_NAME: &'static str = #class_name;
        }
    })
}
