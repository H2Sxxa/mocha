use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::{
    Attribute, Expr, FnArg, ItemTrait, LitStr, Meta, ReturnType, Token, TraitItem, Type,
    parse::{Parse, ParseStream},
};

use crate::jvm::{JvmValType, parse_val_type, static_type_descriptor_lit, type_descriptor_tokens};

enum ReceiverRef {
    Literal(LitStr),
    TypePath(syn::Path),
}

impl ReceiverRef {
    fn parse_expr(expr: &Expr) -> syn::Result<Self> {
        match expr {
            Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(s),
                ..
            }) => Ok(Self::Literal(s.clone())),
            Expr::Path(syn::ExprPath { path, .. }) => Ok(Self::TypePath(path.clone())),
            _ => Err(syn::Error::new_spanned(
                expr,
                "`receiver` must be a #[mocha_bind] type path or a JVM internal class name string literal",
            )),
        }
    }

    fn class_name_tokens(&self) -> TokenStream2 {
        match self {
            Self::Literal(lit) => {
                let normalized = lit.value().trim().replace('.', "/");
                quote!(#normalized)
            }
            Self::TypePath(path) => quote!(#path::CLASS_NAME),
        }
    }

    fn is_java_lang_object(&self) -> bool {
        match self {
            Self::Literal(lit) => {
                let normalized = lit.value().trim().replace('.', "/");
                normalized == "java/lang/Object"
            }
            Self::TypePath(path) => path
                .get_ident()
                .is_some_and(|id| id == "Object" || id == "Ref"),
        }
    }
}

pub(crate) struct TxnArgs {
    class_expr: Expr,
    receiver: ReceiverRef,
    is_interface: bool,
}

impl Parse for TxnArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut class_expr: Option<Expr> = None;
        let mut receiver: Option<ReceiverRef> = None;
        let mut is_interface = false;

        while !input.is_empty() {
            let meta: Meta = input.parse()?;
            match meta {
                Meta::NameValue(nv) if nv.path.is_ident("class") => {
                    class_expr = Some(nv.value);
                }
                Meta::NameValue(nv) if nv.path.is_ident("receiver") => {
                    receiver = Some(ReceiverRef::parse_expr(&nv.value)?);
                }
                Meta::Path(path) if path.is_ident("interface") => {
                    is_interface = true;
                }
                other => {
                    return Err(syn::Error::new_spanned(
                        other,
                        "unsupported #[mocha_txn] option; expected `class = ...`, `receiver = ...`, or `interface`",
                    ));
                }
            }
            if input.peek(Token![,]) {
                let _comma: Token![,] = input.parse()?;
            } else {
                break;
            }
        }

        let class_expr = class_expr.ok_or_else(|| {
            syn::Error::new(
                input.span(),
                "#[mocha_txn] requires `class = \"pkg/ClassName\"`",
            )
        })?;
        let receiver = receiver.ok_or_else(|| {
            syn::Error::new(
                input.span(),
                "#[mocha_txn] requires `receiver = ReceiverType`",
            )
        })?;

        Ok(Self {
            class_expr,
            receiver,
            is_interface,
        })
    }
}

#[derive(Default)]
struct TxnMethodOverrides {
    java_name: Option<String>,
    descriptor: Option<LitStr>,
    is_interface: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReturnDiscard {
    None,
    Pop,
    Pop2,
}

impl ReturnDiscard {
    fn from_rust_type(ty: &Type) -> syn::Result<Self> {
        let val_ty = parse_val_type(ty)?;
        Ok(match val_ty {
            JvmValType::Void => Self::None,
            JvmValType::Long | JvmValType::Double => Self::Pop2,
            JvmValType::Int
            | JvmValType::Float
            | JvmValType::Ref
            | JvmValType::StringRef
            | JvmValType::Dynamic => Self::Pop,
        })
    }

    fn from_descriptor(desc: &LitStr) -> syn::Result<Self> {
        let value = desc.value();
        let Some((_, ret)) = value.split_once(')') else {
            return Err(syn::Error::new_spanned(
                desc,
                format!("invalid JVM method descriptor `{value}`: missing `)`"),
            ));
        };
        match ret {
            "V" => Ok(Self::None),
            "J" | "D" => Ok(Self::Pop2),
            "Z" | "B" | "C" | "S" | "I" | "F" => Ok(Self::Pop),
            s if (s.starts_with('L') && s.ends_with(';') && s.len() > 2)
                || (s.starts_with('[') && s.len() > 1) =>
            {
                Ok(Self::Pop)
            }
            _ => Err(syn::Error::new_spanned(
                desc,
                format!("invalid JVM return type `{ret}` in descriptor `{value}`"),
            )),
        }
    }
}

fn parse_method_overrides(attrs: &[Attribute]) -> syn::Result<TxnMethodOverrides> {
    let mut out = TxnMethodOverrides::default();
    for attr in attrs {
        if attr.path().is_ident("rename") {
            let lit: LitStr = attr.parse_args()?;
            out.java_name = Some(lit.value());
            continue;
        }
        if !attr.path().is_ident("java") {
            continue;
        }
        let metas =
            attr.parse_args_with(syn::punctuated::Punctuated::<Meta, Token![,]>::parse_terminated)?;
        for meta in metas {
            match meta {
                Meta::NameValue(nv) if nv.path.is_ident("name") => {
                    let Expr::Lit(syn::ExprLit {
                        lit: syn::Lit::Str(s),
                        ..
                    }) = nv.value
                    else {
                        return Err(syn::Error::new_spanned(
                            nv.value,
                            "`name` must be a string literal",
                        ));
                    };
                    out.java_name = Some(s.value());
                }
                Meta::NameValue(nv) if nv.path.is_ident("descriptor") => {
                    let Expr::Lit(syn::ExprLit {
                        lit: syn::Lit::Str(s),
                        ..
                    }) = nv.value
                    else {
                        return Err(syn::Error::new_spanned(
                            nv.value,
                            "`descriptor` must be a string literal",
                        ));
                    };
                    out.descriptor = Some(s);
                }
                Meta::Path(p) if p.is_ident("interface") => {
                    out.is_interface = true;
                }
                other => {
                    return Err(syn::Error::new_spanned(
                        other,
                        "unsupported #[java(...)] option on #[mocha_txn] method; expected `name`, `descriptor`, or `interface`",
                    ));
                }
            }
        }
    }
    Ok(out)
}

#[derive(Clone)]
enum TxnParamKind {
    Bool,
    Byte,
    Short,
    Char,
    Int,
    Float,
    Long,
    Double,
    Ref {
        /// `Some(expr)` emitting the JVM internal name or array descriptor for `checkcast`,
        /// or `None` for untyped `java/lang/Object`.
        checkcast_target: Option<TokenStream2>,
    },
}

impl TxnParamKind {
    fn from_type(ty: &Type) -> syn::Result<Self> {
        if let Type::Reference(r) = ty
            && let Type::Path(p) = r.elem.as_ref()
            && p.path.is_ident("str")
        {
            return Ok(Self::Ref {
                checkcast_target: Some(quote!("java/lang/String")),
            });
        }
        let Type::Path(tp) = ty else {
            return Err(syn::Error::new_spanned(
                ty,
                "unsupported #[mocha_txn] parameter type; expected primitive, String, Array<T>, Object, or #[mocha_bind] type",
            ));
        };
        if let Some(ident) = tp.path.get_ident() {
            match ident.to_string().as_str() {
                "bool" => return Ok(Self::Bool),
                "i8" => return Ok(Self::Byte),
                "i16" => return Ok(Self::Short),
                "u16" => return Ok(Self::Char),
                "i32" => return Ok(Self::Int),
                "i64" => return Ok(Self::Long),
                "f32" => return Ok(Self::Float),
                "f64" => return Ok(Self::Double),
                "String" => {
                    return Ok(Self::Ref {
                        checkcast_target: Some(quote!("java/lang/String")),
                    });
                }
                "Object" | "Ref" => {
                    return Ok(Self::Ref {
                        checkcast_target: None,
                    });
                }
                _ => {}
            }
        }
        if let Some(last) = tp.path.segments.last()
            && last.ident == "Array"
        {
            let desc = if let Some(lit) = static_type_descriptor_lit(ty) {
                quote!(#lit)
            } else {
                let d = type_descriptor_tokens(ty)?;
                quote!(&(#d))
            };
            return Ok(Self::Ref {
                checkcast_target: Some(desc),
            });
        }
        Ok(Self::Ref {
            checkcast_target: Some(quote!(#tp::CLASS_NAME)),
        })
    }

    fn log_slots(&self) -> usize {
        match self {
            Self::Long | Self::Double => 2,
            _ => 1,
        }
    }

    fn rust_param_ty(&self, rt: &TokenStream2) -> TokenStream2 {
        match self {
            Self::Bool => quote!(bool),
            Self::Byte => quote!(i8),
            Self::Short => quote!(i16),
            Self::Char => quote!(u16),
            Self::Int => quote!(i32),
            Self::Float => quote!(f32),
            Self::Long => quote!(i64),
            Self::Double => quote!(f64),
            Self::Ref { .. } => quote!(&#rt::jni::objects::JObject<'_>),
        }
    }
}

pub(crate) fn expand_txn(args: TxnArgs, item: ItemTrait) -> syn::Result<TokenStream2> {
    let vis = &item.vis;
    let ident = &item.ident;
    let recorder_ident = format_ident!("{ident}Recorder");
    let rt = crate::parse::runtime_crate();

    let class_name_tokens: TokenStream2 = match &args.class_expr {
        Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(lit),
            ..
        }) => {
            let normalized = lit.value().trim().replace('.', "/");
            if normalized.is_empty() {
                return Err(syn::Error::new_spanned(
                    lit,
                    "#[mocha_txn] `class` must not be empty",
                ));
            }
            quote!(#normalized)
        }
        other => quote!(#other),
    };

    let receiver_class_tokens = args.receiver.class_name_tokens();
    let receiver_needs_cast = !args.receiver.is_java_lang_object();

    struct ParsedOp {
        opcode: i32,
        fn_ident: syn::Ident,
        java_name: String,
        is_interface: bool,
        params: Vec<(syn::Ident, TxnParamKind, Type)>,
        descriptor_expr: TokenStream2,
        return_discard: ReturnDiscard,
        total_slots: usize,
    }

    let mut ops = Vec::new();
    let mut max_arg_slots: usize = 0;

    for (idx, member) in item.items.iter().enumerate() {
        let TraitItem::Fn(method) = member else {
            return Err(syn::Error::new_spanned(
                member,
                "#[mocha_txn] trait may only contain command methods",
            ));
        };

        let overrides = parse_method_overrides(&method.attrs)?;

        let rust_return = match &method.sig.output {
            ReturnType::Default => None,
            ReturnType::Type(_, ty) => Some((ReturnDiscard::from_rust_type(ty)?, ty.as_ref())),
        };

        let return_discard = match (&overrides.descriptor, rust_return) {
            (Some(desc_lit), Some((rust_discard, _))) => {
                let desc_discard = ReturnDiscard::from_descriptor(desc_lit)?;
                if rust_discard != ReturnDiscard::None && rust_discard != desc_discard {
                    return Err(syn::Error::new_spanned(
                        &method.sig.output,
                        format!(
                            "#[mocha_txn] method return type conflicts with explicit #[java(descriptor = \"{}\")]",
                            desc_lit.value()
                        ),
                    ));
                }
                desc_discard
            }
            (Some(desc_lit), None) => ReturnDiscard::from_descriptor(desc_lit)?,
            (None, Some((rust_discard, _))) => rust_discard,
            (None, None) => ReturnDiscard::None,
        };

        let fn_ident = method.sig.ident.clone();
        let raw_name = fn_ident.to_string();
        let rust_name = raw_name.strip_prefix("r#").unwrap_or(&raw_name).to_string();
        let java_name = overrides.java_name.unwrap_or(rust_name);

        let mut has_receiver = false;
        let mut params = Vec::new();
        let mut total_slots = 0usize;

        for (p_idx, input) in method.sig.inputs.iter().enumerate() {
            match input {
                FnArg::Receiver(_) => {
                    if p_idx != 0 {
                        return Err(syn::Error::new_spanned(
                            input,
                            "`&mut self` must be the first parameter",
                        ));
                    }
                    has_receiver = true;
                }
                FnArg::Typed(pat_type) => {
                    let param_ident = match pat_type.pat.as_ref() {
                        syn::Pat::Ident(pi) => pi.ident.clone(),
                        _ => format_ident!("arg_{p_idx}"),
                    };
                    let kind = TxnParamKind::from_type(&pat_type.ty)?;
                    total_slots += kind.log_slots();
                    params.push((param_ident, kind, (*pat_type.ty).clone()));
                }
            }
        }

        if !has_receiver {
            return Err(syn::Error::new_spanned(
                &method.sig,
                "#[mocha_txn] command methods must take `&mut self`",
            ));
        }

        let param_descs: Vec<TokenStream2> = params
            .iter()
            .map(|(_, _, ty)| type_descriptor_tokens(ty))
            .collect::<syn::Result<Vec<_>>>()?;

        let descriptor_expr = match overrides.descriptor {
            Some(d) => {
                let d_str = d.value();
                quote!(::std::string::String::from(#d_str))
            }
            None => {
                let ret_desc = match rust_return {
                    Some((_, ty)) => type_descriptor_tokens(ty)?,
                    None => quote!(::std::string::String::from("V")),
                };
                quote!({
                    let mut __d = ::std::string::String::from("(");
                    #(
                        let __pd: ::std::string::String = #param_descs;
                        __d.push_str(&__pd);
                    )*
                    __d.push(')');
                    let __rd: ::std::string::String = #ret_desc;
                    __d.push_str(&__rd);
                    __d
                })
            }
        };

        if total_slots > max_arg_slots {
            max_arg_slots = total_slots;
        }

        ops.push(ParsedOp {
            opcode: idx as i32,
            fn_ident,
            java_name,
            is_interface: args.is_interface || overrides.is_interface,
            params,
            descriptor_expr,
            return_discard,
            total_slots,
        });
    }

    let stride = 1 + max_arg_slots;

    // Generate native recording methods (shared between `Txn` and `TxnRecorder<'_>`).
    let mut record_methods_owned = Vec::new();
    let mut record_methods_borrowed = Vec::new();

    for op in &ops {
        let fn_ident = &op.fn_ident;
        let opcode = op.opcode;
        let mut sig_params = Vec::new();
        let mut slot_writes = Vec::new();
        let mut slot_offset = 1usize;

        for (p_ident, kind, _) in &op.params {
            let p_ty = kind.rust_param_ty(&rt);
            sig_params.push(quote!(#p_ident: #p_ty));
            match kind {
                TxnParamKind::Bool => {
                    slot_writes.push(quote!(__rec[#slot_offset] = i32::from(#p_ident);));
                    slot_offset += 1;
                }
                TxnParamKind::Byte | TxnParamKind::Short | TxnParamKind::Char | TxnParamKind::Int => {
                    slot_writes.push(quote!(__rec[#slot_offset] = #p_ident as i32;));
                    slot_offset += 1;
                }
                TxnParamKind::Float => {
                    slot_writes.push(quote!(__rec[#slot_offset] = #p_ident.to_bits() as i32;));
                    slot_offset += 1;
                }
                TxnParamKind::Long => {
                    let hi_slot = slot_offset + 1;
                    slot_writes.push(quote! {
                        __rec[#slot_offset] = (#p_ident as u64 & 0xFFFF_FFFF) as i32;
                        __rec[#hi_slot] = ((#p_ident as u64) >> 32) as i32;
                    });
                    slot_offset += 2;
                }
                TxnParamKind::Double => {
                    let hi_slot = slot_offset + 1;
                    slot_writes.push(quote! {
                        let __bits = #p_ident.to_bits();
                        __rec[#slot_offset] = (__bits & 0xFFFF_FFFF) as i32;
                        __rec[#hi_slot] = (__bits >> 32) as i32;
                    });
                    slot_offset += 2;
                }
                TxnParamKind::Ref { .. } => {
                    slot_writes.push(quote!(__rec[#slot_offset] = __enc.push_ref(#p_ident);));
                    slot_offset += 1;
                }
            }
        }
        let _ = (slot_offset, op.total_slots);

        let body = quote! {
            let mut __rec = [0i32; Self::STRIDE];
            __rec[0] = #opcode;
            #(#slot_writes)*
            __enc.push_record(__rec);
        };

        record_methods_owned.push(quote! {
            #[inline]
            #[allow(dead_code, non_snake_case, clippy::too_many_arguments)]
            pub fn #fn_ident(&mut self, #(#sig_params),*) {
                let __enc = &mut self.encoder;
                #body
            }
        });
        record_methods_borrowed.push(quote! {
            #[inline]
            #[allow(dead_code, non_snake_case, clippy::too_many_arguments)]
            pub fn #fn_ident(&mut self, #(#sig_params),*) {
                let __enc = self.ctx.encoder_mut();
                #body
            }
        });
    }

    // Generate JVM replay bytecode arms.
    // Local slots in `public static void replay(Object receiver, Object[] refs, int[] log, int count)`:
    //   0: receiver (Object)
    //   1: refs (Object[])
    //   2: log (int[])
    //   3: count (int)
    //   4: typed_receiver (<Receiver>)
    //   5: i (int)
    //   6: base (int = i * STRIDE)
    //   7: op (int = log[base])
    let mut replay_arms = Vec::new();
    let stride_i32 = stride as i32;

    for op in &ops {
        let opcode = op.opcode;
        let java_name = &op.java_name;
        let desc_expr = &op.descriptor_expr;
        let mut load_args_ops = Vec::new();
        let mut slot_offset = 1i32;

        for (_, kind, _) in &op.params {
            let load_int_at = |offset: i32| -> TokenStream2 {
                quote! {
                    __code.aload(2);
                    __code.iload(6);
                    __code.int(#offset);
                    __code.raw(#rt::mocha_bytecode::Instruction::Iadd);
                    __code.raw(#rt::mocha_bytecode::Instruction::Iaload);
                }
            };
            match kind {
                TxnParamKind::Bool
                | TxnParamKind::Byte
                | TxnParamKind::Short
                | TxnParamKind::Char
                | TxnParamKind::Int => {
                    load_args_ops.push(load_int_at(slot_offset));
                    slot_offset += 1;
                }
                TxnParamKind::Float => {
                    let load = load_int_at(slot_offset);
                    load_args_ops.push(quote! {
                        #load
                        __code.invoke_static("java/lang/Float", "intBitsToFloat", "(I)F");
                    });
                    slot_offset += 1;
                }
                TxnParamKind::Long => {
                    let load_lo = load_int_at(slot_offset);
                    let load_hi = load_int_at(slot_offset + 1);
                    load_args_ops.push(quote! {
                        #load_hi
                        __code.raw(#rt::mocha_bytecode::Instruction::I2l);
                        __code.int(32);
                        __code.raw(#rt::mocha_bytecode::Instruction::Lshl);
                        #load_lo
                        __code.raw(#rt::mocha_bytecode::Instruction::I2l);
                        __code.long(0xFFFF_FFFFi64);
                        __code.raw(#rt::mocha_bytecode::Instruction::Land);
                        __code.raw(#rt::mocha_bytecode::Instruction::Lor);
                    });
                    slot_offset += 2;
                }
                TxnParamKind::Double => {
                    let load_lo = load_int_at(slot_offset);
                    let load_hi = load_int_at(slot_offset + 1);
                    load_args_ops.push(quote! {
                        #load_hi
                        __code.raw(#rt::mocha_bytecode::Instruction::I2l);
                        __code.int(32);
                        __code.raw(#rt::mocha_bytecode::Instruction::Lshl);
                        #load_lo
                        __code.raw(#rt::mocha_bytecode::Instruction::I2l);
                        __code.long(0xFFFF_FFFFi64);
                        __code.raw(#rt::mocha_bytecode::Instruction::Land);
                        __code.raw(#rt::mocha_bytecode::Instruction::Lor);
                        __code.invoke_static("java/lang/Double", "longBitsToDouble", "(J)D");
                    });
                    slot_offset += 2;
                }
                TxnParamKind::Ref { checkcast_target } => {
                    let load_idx = load_int_at(slot_offset);
                    let cast_op = match checkcast_target {
                        Some(target) => quote! { __code.check_cast(#target); },
                        None => quote! {},
                    };
                    load_args_ops.push(quote! {
                        __code.aload(1);
                        #load_idx
                        __code.raw(#rt::mocha_bytecode::Instruction::Aaload);
                        #cast_op
                    });
                    slot_offset += 1;
                }
            }
        }

        let invoke_op = if op.is_interface {
            quote! {
                let __desc: ::std::string::String = #desc_expr;
                __code.invoke_interface(#receiver_class_tokens, #java_name, &__desc);
            }
        } else {
            quote! {
                let __desc: ::std::string::String = #desc_expr;
                __code.invoke_virtual(#receiver_class_tokens, #java_name, &__desc);
            }
        };

        let discard_op = match op.return_discard {
            ReturnDiscard::None => quote! {},
            ReturnDiscard::Pop => quote! { __code.pop(); },
            ReturnDiscard::Pop2 => quote! { __code.raw(#rt::mocha_bytecode::Instruction::Pop2); },
        };

        replay_arms.push(quote! {
            {
                let __next_arm = __code.new_label();
                __code.iload(7);
                __code.int(#opcode);
                __code.branch(#rt::mocha_bytecode::BranchOp::ICmpNe, __next_arm);
                __code.aload(4);
                #(#load_args_ops)*
                #invoke_op
                #discard_op
                __code.goto(__loop_next);
                __code.place(__next_arm);
            }
        });
    }

    let receiver_cast_init = if receiver_needs_cast {
        quote! {
            __code.aload(0);
            __code.check_cast(#receiver_class_tokens);
            __code.astore(4);
        }
    } else {
        quote! {
            __code.aload(0);
            __code.astore(4);
        }
    };

    let auto_submit = crate::parse::emit_auto_submit(
        &rt,
        &format!("txn_{ident}"),
        quote!(#rt::__private::AutoItem::JvmClass(#ident::class_builder)),
    );

    Ok(quote! {
        #rt::__if_pack! {
            #auto_submit
        }

        /// Typed call-transaction recorder generated by `#[mocha_txn]`.
        ///
        /// Records adjacent JVM calls on a single JVM receiver into a fixed-stride
        /// command buffer and replays them across **one** JNI boundary on [`commit`]
        /// (discarding any non-`void` JVM return values during replay).
        #[derive(Debug)]
        #vis struct #ident {
            encoder: #rt::TxnEncoder<{ #stride }>,
        }

        impl #ident {
            /// Internal JVM name of the generated replay class.
            pub const CLASS_NAME: &'static str = #class_name_tokens;
            /// Number of `i32` log slots per recorded command.
            pub const STRIDE: usize = #stride;

            /// Begins a new stateless transaction.
            #[inline]
            pub const fn begin() -> Self {
                Self {
                    encoder: #rt::TxnEncoder::new(),
                }
            }

            /// Begins a new stateless transaction with pre-reserved native capacity.
            #[inline]
            pub fn with_capacity(ops: usize, refs: usize) -> Self {
                Self {
                    encoder: #rt::TxnEncoder::with_capacity(ops, refs),
                }
            }

            /// Begins a transaction backed by a reusable [`TxnContext`] for steady-state
            /// zero Java heap allocations (T3).
            #[inline]
            pub fn begin_in<'a>(
                ctx: &'a mut #rt::TxnContext<{ #stride }>,
            ) -> #recorder_ident<'a> {
                ctx.begin();
                #recorder_ident { ctx }
            }

            /// Discards all recorded commands without crossing JNI.
            #[inline]
            pub fn abort(&mut self) {
                self.encoder.abort();
            }

            /// Number of commands currently recorded.
            #[inline]
            pub fn op_count(&self) -> usize {
                self.encoder.op_count()
            }

            /// Returns `true` if no commands have been recorded.
            #[inline]
            pub fn is_empty(&self) -> bool {
                self.encoder.is_empty()
            }

            /// Returns the underlying fixed-stride [`TxnEncoder`].
            #[inline]
            pub fn encoder(&self) -> &#rt::TxnEncoder<{ #stride }> {
                &self.encoder
            }

            #(#record_methods_owned)*

            /// Commits all recorded commands in order across a single JNI boundary.
            pub fn commit(
                &mut self,
                env: &mut #rt::jni::JNIEnv<'_>,
                receiver: &#rt::jni::objects::JObject<'_>,
            ) -> ::core::result::Result<(), #rt::NativeError> {
                static CLASS: #rt::CachedClass = #rt::CachedClass::new();
                static REPLAY_MID: #rt::CachedMethodId = #rt::CachedMethodId::new();
                self.commit_with_class(env, Self::CLASS_NAME, &CLASS, &REPLAY_MID, receiver)
            }

            /// Commits using an explicit replay class cache (for mapping variants).
            pub fn commit_with_class(
                &mut self,
                env: &mut #rt::jni::JNIEnv<'_>,
                replay_class_name: &str,
                replay_class: &#rt::CachedClass,
                replay_mid: &#rt::CachedMethodId,
                receiver: &#rt::jni::objects::JObject<'_>,
            ) -> ::core::result::Result<(), #rt::NativeError> {
                let __cls_ref = replay_class.get(env, replay_class_name)?;
                let __cls: &#rt::jni::objects::JClass<'_> = __cls_ref.as_obj().into();
                self.encoder.commit_to(env, __cls, replay_mid, receiver)
            }

            #rt::__if_pack! {
                /// Builds the JVM replay class (`public static void replay(Object, Object[], int[], int)`).
                pub fn class_builder() -> #rt::mocha_bytecode::ClassBuilder {
                    let mut __code = #rt::mocha_bytecode::CodeBuilder::new();
                    let __loop_start = __code.new_label();
                    let __loop_next = __code.new_label();
                    let __loop_end = __code.new_label();

                    // Hoist receiver checkcast outside the replay loop.
                    #receiver_cast_init

                    // int i = 0;
                    __code.int(0);
                    __code.istore(5);

                    __code.place(__loop_start);
                    // if (i >= count) break;
                    __code.iload(5);
                    __code.iload(3);
                    __code.branch(#rt::mocha_bytecode::BranchOp::ICmpGe, __loop_end);

                    // int base = i * STRIDE;
                    __code.iload(5);
                    __code.int(#stride_i32);
                    __code.raw(#rt::mocha_bytecode::Instruction::Imul);
                    __code.istore(6);

                    // int op = log[base];
                    __code.aload(2);
                    __code.iload(6);
                    __code.raw(#rt::mocha_bytecode::Instruction::Iaload);
                    __code.istore(7);

                    #(#replay_arms)*

                    __code.place(__loop_next);
                    // i = i + 1;
                    __code.iload(5);
                    __code.int(1);
                    __code.raw(#rt::mocha_bytecode::Instruction::Iadd);
                    __code.istore(5);
                    __code.goto(__loop_start);

                    __code.place(__loop_end);
                    __code.return_void();

                    #rt::mocha_bytecode::ClassBuilder::new(Self::CLASS_NAME)
                        .source_file(::core::file!())
                        .method(
                            #rt::mocha_bytecode::MethodSpec::public_static(
                                "replay",
                                #rt::TXN_REPLAY_DESCRIPTOR,
                            )
                            .code(__code),
                        )
                }

                /// Compiles the JVM replay class into verified `.class` bytes.
                pub fn build_bytes(
                ) -> ::core::result::Result<::std::vec::Vec<u8>, #rt::mocha_bytecode::BuildError> {
                    Self::class_builder().build()
                }
            }
        }

        /// Stateful zero-allocation transaction recorder borrowing a [`TxnContext`].
        #vis struct #recorder_ident<'a> {
            ctx: &'a mut #rt::TxnContext<{ #stride }>,
        }

        impl<'a> #recorder_ident<'a> {
            pub const STRIDE: usize = #stride;

            #[inline]
            pub fn abort(&mut self) {
                self.ctx.abort();
            }

            #[inline]
            pub fn op_count(&self) -> usize {
                self.ctx.encoder().op_count()
            }

            #[inline]
            pub fn is_empty(&self) -> bool {
                self.ctx.encoder().is_empty()
            }

            #(#record_methods_borrowed)*

            /// Commits all recorded commands using the context's cached Java arrays
            /// (zero Java heap allocations in steady state).
            pub fn commit(
                self,
                env: &mut #rt::jni::JNIEnv<'_>,
                receiver: &#rt::jni::objects::JObject<'_>,
            ) -> ::core::result::Result<(), #rt::NativeError> {
                static CLASS: #rt::CachedClass = #rt::CachedClass::new();
                static REPLAY_MID: #rt::CachedMethodId = #rt::CachedMethodId::new();
                self.commit_with_class(env, #ident::CLASS_NAME, &CLASS, &REPLAY_MID, receiver)
            }

            /// Commits using an explicit replay class cache (for mapping variants).
            pub fn commit_with_class(
                self,
                env: &mut #rt::jni::JNIEnv<'_>,
                replay_class_name: &str,
                replay_class: &#rt::CachedClass,
                replay_mid: &#rt::CachedMethodId,
                receiver: &#rt::jni::objects::JObject<'_>,
            ) -> ::core::result::Result<(), #rt::NativeError> {
                let __cls_ref = replay_class.get(env, replay_class_name)?;
                let __cls: &#rt::jni::objects::JClass<'_> = __cls_ref.as_obj().into();
                self.ctx.commit_to(env, __cls, replay_mid, receiver)
            }
        }
    })
}
