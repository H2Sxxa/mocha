use quote::{format_ident, quote};

use crate::jvm::{
    native_block::{NativeBlockInput, parse_return_types, rust_type_for_val},
    translator::ir::{
        BuiltinCall, HirCallee, HirExpr, HirExprKind, TirBuiltin, TirConst, TirExpr, TirExprKind,
    },
    types::{JvmValType, descriptor_type},
};

use super::TypeChecker;

impl<'a> TypeChecker<'a> {
    pub(super) fn check_call(
        &mut self,
        func: &HirCallee,
        args: &[HirExpr],
        expected: Option<JvmValType>,
    ) -> syn::Result<TirExpr> {
        match func {
            HirCallee::Qualified(path) => {
                let checked_args = args
                    .iter()
                    .map(|a| self.check_expr(a, None))
                    .collect::<syn::Result<Vec<_>>>()?;
                let last_ident = path
                    .segments
                    .last()
                    .map(|segment| segment.ident.to_string())
                    .unwrap_or_default();
                if last_ident == "null"
                    && checked_args.is_empty()
                    && path.segments.len() >= 2
                    && path
                        .segments
                        .iter()
                        .rev()
                        .nth(1)
                        .is_some_and(|segment| segment.ident == "JvmObject")
                {
                    return Ok(TirExpr::new(
                        JvmValType::Ref,
                        TirExprKind::Const(TirConst::Null),
                    ));
                }
                if last_ident == "new"
                    && checked_args.len() == 1
                    && path.segments.len() >= 2
                    && let Some(arr_seg) = path.segments.iter().rev().nth(1)
                    && arr_seg.ident == "Array"
                    && let syn::PathArguments::AngleBracketed(ref ab) = arr_seg.arguments
                    && let Some(syn::GenericArgument::Type(elem_ty)) = ab.args.first()
                {
                    let len_expr = self.check_expr(&args[0], Some(JvmValType::Int))?;
                    return Ok(TirExpr::new(
                        JvmValType::Ref,
                        TirExprKind::NewObjectArray {
                            elem_class: quote!(#elem_ty),
                            len: Box::new(len_expr),
                        },
                    ));
                }
                if (last_ident == "new"
                    || last_ident.strip_prefix("new_").is_some_and(|suffix| {
                        !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
                    }))
                    && path.segments.len() >= 2
                {
                    let mut segments: Vec<_> = path.segments.iter().cloned().collect();
                    segments.pop();
                    let class_path = syn::Path {
                        leading_colon: path.leading_colon,
                        segments: segments.into_iter().collect(),
                    };
                    let ctor_desc_ident = match last_ident.strip_prefix("new_") {
                        Some(suffix) => format_ident!("__mocha_ctor_descriptor_{suffix}"),
                        None => format_ident!("__mocha_ctor_descriptor"),
                    };
                    return Ok(TirExpr::new(
                        JvmValType::Ref,
                        TirExprKind::ConstructorCall {
                            class: quote!(#class_path),
                            descriptor: quote!(#class_path::#ctor_desc_ident()),
                            args: checked_args,
                        },
                    ));
                }
                if self.is_self_type_path_prefix(path)
                    && let Some(sibling) = self.siblings.get(&last_ident).cloned()
                {
                    return Ok(TirExpr::new(
                        sibling.return_type,
                        TirExprKind::SiblingCall {
                            owner: sibling.owner,
                            name: last_ident,
                            descriptor: sibling.descriptor,
                            args: checked_args,
                        },
                    ));
                }
                let mut emit_path = path.clone();
                let method_ident = path
                    .segments
                    .last()
                    .expect("qualified path has at least two segments")
                    .ident
                    .clone();
                let last = emit_path
                    .segments
                    .last_mut()
                    .expect("qualified path has at least two segments");
                last.ident = format_ident!("__mocha_emit_{}", last.ident);
                let mut kind_path = path.clone();
                kind_path
                    .segments
                    .last_mut()
                    .expect("qualified path has at least two segments")
                    .ident = format_ident!("__mocha_kind_{method_ident}");
                let mut descriptor_path = path.clone();
                descriptor_path
                    .segments
                    .last_mut()
                    .expect("qualified path has at least two segments")
                    .ident = format_ident!("__mocha_desc_{method_ident}");
                Ok(TirExpr::new(
                    expected.unwrap_or(JvmValType::Dynamic),
                    TirExprKind::DynamicEmitCall {
                        emit_path: quote!(#emit_path),
                        kind_path: quote!(#kind_path()),
                        descriptor_path: quote!(#descriptor_path()),
                        args: checked_args,
                    },
                ))
            }
            HirCallee::Named(name) => {
                let checked_args = args
                    .iter()
                    .map(|a| self.check_expr(a, None))
                    .collect::<syn::Result<Vec<_>>>()?;
                if let Some(sibling) = self.siblings.get(name).cloned() {
                    return Ok(TirExpr::new(
                        sibling.return_type,
                        TirExprKind::SiblingCall {
                            owner: sibling.owner,
                            name: name.clone(),
                            descriptor: sibling.descriptor,
                            args: checked_args,
                        },
                    ));
                }
                let emit_ident = format_ident!("__mocha_emit_{name}");
                let kind_ident = format_ident!("__mocha_kind_{name}");
                let desc_ident = format_ident!("__mocha_desc_{name}");
                Ok(TirExpr::new(
                    expected.unwrap_or(JvmValType::Dynamic),
                    TirExprKind::DynamicEmitCall {
                        emit_path: quote!(#emit_ident),
                        kind_path: quote!(#kind_ident()),
                        descriptor_path: quote!(#desc_ident()),
                        args: checked_args,
                    },
                ))
            }
            HirCallee::Builtin(builtin) => match builtin {
                BuiltinCall::GetStatic { owner, field, desc } => {
                    let ty = descriptor_type(desc, &self.const_strings)?;
                    Ok(TirExpr::new(
                        ty,
                        TirExprKind::Builtin(TirBuiltin::GetStatic {
                            owner: owner.clone(),
                            field: field.clone(),
                            desc: desc.clone(),
                        }),
                    ))
                }
                BuiltinCall::PutStatic {
                    owner,
                    field,
                    desc,
                    value,
                } => {
                    let expected = descriptor_type(desc, &self.const_strings).ok();
                    let value = self.check_expr(value, expected)?;
                    Ok(TirExpr::new(
                        JvmValType::Void,
                        TirExprKind::Builtin(TirBuiltin::PutStatic {
                            owner: owner.clone(),
                            field: field.clone(),
                            desc: desc.clone(),
                            value: Box::new(value),
                        }),
                    ))
                }
                BuiltinCall::GetField {
                    obj,
                    owner,
                    field,
                    desc,
                } => {
                    let obj = self.check_expr(obj, None)?;
                    let ty = descriptor_type(desc, &self.const_strings)?;
                    Ok(TirExpr::new(
                        ty,
                        TirExprKind::Builtin(TirBuiltin::GetField {
                            obj: Box::new(obj),
                            owner: owner.clone(),
                            field: field.clone(),
                            desc: desc.clone(),
                        }),
                    ))
                }
                BuiltinCall::PutField {
                    obj,
                    owner,
                    field,
                    desc,
                    value,
                } => {
                    let obj = self.check_expr(obj, None)?;
                    let expected = descriptor_type(desc, &self.const_strings).ok();
                    let value = self.check_expr(value, expected)?;
                    Ok(TirExpr::new(
                        JvmValType::Void,
                        TirExprKind::Builtin(TirBuiltin::PutField {
                            obj: Box::new(obj),
                            owner: owner.clone(),
                            field: field.clone(),
                            desc: desc.clone(),
                            value: Box::new(value),
                        }),
                    ))
                }
                BuiltinCall::NewObject { class } => Ok(TirExpr::new(
                    JvmValType::Ref,
                    TirExprKind::Builtin(TirBuiltin::NewObject {
                        class: class.clone(),
                    }),
                )),
                BuiltinCall::Construct { class, desc, args } => {
                    let checked_args = args
                        .iter()
                        .map(|a| self.check_expr(a, None))
                        .collect::<syn::Result<Vec<_>>>()?;
                    Ok(TirExpr::new(
                        JvmValType::Ref,
                        TirExprKind::Builtin(TirBuiltin::Construct {
                            class: class.clone(),
                            desc: desc.clone(),
                            args: checked_args,
                        }),
                    ))
                }
                BuiltinCall::CheckCast { value, class } => {
                    let value = self.check_expr(value, None)?;
                    Ok(TirExpr::new(
                        JvmValType::Ref,
                        TirExprKind::Builtin(TirBuiltin::CheckCast {
                            value: Box::new(value),
                            class: class.clone(),
                        }),
                    ))
                }
                BuiltinCall::InstanceOf { value, class } => {
                    let value = self.check_expr(value, None)?;
                    Ok(TirExpr::new(
                        JvmValType::Int,
                        TirExprKind::Builtin(TirBuiltin::InstanceOf {
                            value: Box::new(value),
                            class: class.clone(),
                        }),
                    ))
                }
            },
        }
    }

    pub(super) fn check_native_block(&mut self, mac: &syn::Macro) -> syn::Result<TirExpr> {
        let input: NativeBlockInput = syn::parse2(mac.tokens.clone())?;
        let mut capture_exprs = Vec::with_capacity(input.captures.len());
        let mut capture_tys = Vec::with_capacity(input.captures.len());
        for capture in input.captures {
            let ident = capture.ident;
            let hir = HirExpr::new(ident.span(), HirExprKind::Var(ident.to_string()));
            let checked = self.check_expr(&hir, None)?;
            let rust_ty = match capture.ty {
                Some(explicit) => explicit,
                None => rust_type_for_val(checked.ty)?,
            };
            capture_exprs.push(checked);
            capture_tys.push((ident, rust_ty));
        }
        let (ret_val_ty, ret_rust_ty) = parse_return_types(&input.return_type)?;
        let invoke_op = self.lifted.lift(capture_tys, ret_rust_ty, input.body)?;
        Ok(TirExpr::new(
            ret_val_ty,
            TirExprKind::NativeInvoke {
                captures: capture_exprs,
                invoke_op,
            },
        ))
    }
}
