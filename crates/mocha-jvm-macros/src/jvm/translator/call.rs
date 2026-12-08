use quote::quote;
use syn::{Expr, ExprCall};

use super::Translator;
use crate::jvm::types::{JvmValType, descriptor_type, return_descriptor_type};

impl<'a> Translator<'a> {
    pub(super) fn emit_call(&mut self, call: &ExprCall) -> syn::Result<JvmValType> {
        let args: Vec<&Expr> = call.args.iter().collect();

        // Cross-module #[mocha_java] binding call, e.g. `Math::max(a, b)` or `JString::length(s)`.
        if let Expr::Path(expr_path) = call.func.as_ref()
            && expr_path.path.segments.len() >= 2
        {
            for arg in &args {
                self.emit_expr(arg)?;
            }
            let mut emit_path = expr_path.path.clone();
            let last = emit_path
                .segments
                .last_mut()
                .expect("path has at least two segments");
            last.ident = quote::format_ident!("__mocha_emit_{}", last.ident);
            self.ops.push(quote! {
                let __last_java_kind = #emit_path(&mut __code);
            });
            return Ok(JvmValType::Dynamic);
        }

        let Some(name) = call_name(call) else {
            return Err(syn::Error::new_spanned(
                call,
                "unsupported call in #[mocha_jvm]",
            ));
        };

        // Support direct calls to sibling functions inside `#[mocha_jvm_class] mod ...`.
        if let Some(sibling) = self.siblings.get(&name).cloned() {
            for arg in &args {
                self.emit_expr(arg)?;
            }
            let owner = &sibling.owner;
            let desc = &sibling.descriptor;
            self.ops
                .push(quote! { __code.invoke_static(#owner, #name, #desc); });
            return Ok(sibling.return_type);
        }

        match name.as_str() {
            "get_static" => {
                let [owner, field, desc] = args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "get_static(owner, name, descriptor) expects 3 arguments",
                    ));
                };
                let ty = descriptor_type(desc)?;
                self.ops
                    .push(quote! { __code.get_static(#owner, #field, #desc); });
                Ok(ty)
            }
            "put_static" => {
                let [owner, field, desc, value] = args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "put_static(owner, name, descriptor, value) expects 4 arguments",
                    ));
                };
                self.emit_expr(value)?;
                self.ops
                    .push(quote! { __code.put_static(#owner, #field, #desc); });
                Ok(JvmValType::Void)
            }
            "get_field" => {
                let [obj, owner, field, desc] = args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "get_field(obj, owner, name, descriptor) expects 4 arguments",
                    ));
                };
                self.emit_expr(obj)?;
                let ty = descriptor_type(desc)?;
                self.ops
                    .push(quote! { __code.get_field(#owner, #field, #desc); });
                Ok(ty)
            }
            "put_field" => {
                let [obj, owner, field, desc, value] = args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "put_field(obj, owner, name, descriptor, value) expects 5 arguments",
                    ));
                };
                self.emit_expr(obj)?;
                self.emit_expr(value)?;
                self.ops
                    .push(quote! { __code.put_field(#owner, #field, #desc); });
                Ok(JvmValType::Void)
            }
            "invoke_static" => {
                if args.len() < 3 {
                    return Err(syn::Error::new_spanned(
                        call,
                        "invoke_static(owner, name, descriptor, ...args) expects at least 3 arguments",
                    ));
                }
                let (owner, method, desc) = (args[0], args[1], args[2]);
                for arg in &args[3..] {
                    self.emit_expr(arg)?;
                }
                let ret = return_descriptor_type(desc)?;
                self.ops
                    .push(quote! { __code.invoke_static(#owner, #method, #desc); });
                Ok(ret)
            }
            "invoke_virtual" | "invoke_interface" | "invoke_special" => {
                if args.len() < 4 {
                    return Err(syn::Error::new_spanned(
                        call,
                        format!(
                            "{name}(receiver, owner, name, descriptor, ...args) expects at least 4 arguments"
                        ),
                    ));
                }
                let (recv, owner, method, desc) = (args[0], args[1], args[2], args[3]);
                self.emit_expr(recv)?;
                for arg in &args[4..] {
                    self.emit_expr(arg)?;
                }
                let ret = return_descriptor_type(desc)?;
                let invoke_call = match name.as_str() {
                    "invoke_virtual" => {
                        quote! { __code.invoke_virtual(#owner, #method, #desc); }
                    }
                    "invoke_interface" => {
                        quote! { __code.invoke_interface(#owner, #method, #desc); }
                    }
                    _ => quote! { __code.invoke_special(#owner, #method, #desc); },
                };
                self.ops.push(invoke_call);
                Ok(ret)
            }
            "new_object" => {
                let [class] = args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "new_object(class) expects 1 argument",
                    ));
                };
                self.ops.push(quote! { __code.new_object(#class); });
                Ok(JvmValType::Ref)
            }
            "construct" => {
                if args.len() < 2 {
                    return Err(syn::Error::new_spanned(
                        call,
                        "construct(class, desc, args...) expects at least 2 arguments",
                    ));
                }
                let class = &args[0];
                let desc = &args[1];
                self.ops.push(quote! {
                    __code.new_object(#class);
                    __code.dup();
                });
                for arg in &args[2..] {
                    self.emit_expr(arg)?;
                }
                self.ops.push(quote! {
                    __code.invoke_special(#class, "<init>", #desc);
                });
                Ok(JvmValType::Ref)
            }
            "check_cast" => {
                let [value, class] = args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "check_cast(expr, class) expects 2 arguments",
                    ));
                };
                self.emit_expr(value)?;
                self.ops.push(quote! { __code.check_cast(#class); });
                Ok(JvmValType::Ref)
            }
            "instance_of" => {
                let [value, class] = args.as_slice() else {
                    return Err(syn::Error::new_spanned(
                        call,
                        "instance_of(expr, class) expects 2 arguments",
                    ));
                };
                self.emit_expr(value)?;
                self.ops.push(quote! { __code.instance_of(#class); });
                Ok(JvmValType::Int)
            }
            _ => {
                for arg in &args {
                    self.emit_expr(arg)?;
                }
                let emit_ident = quote::format_ident!("__mocha_emit_{name}");
                self.ops.push(quote! {
                    let __last_java_kind = #emit_ident(&mut __code);
                });
                Ok(JvmValType::Dynamic)
            }
        }
    }
}

fn call_name(call: &ExprCall) -> Option<String> {
    let Expr::Path(path) = call.func.as_ref() else {
        return None;
    };
    path.path.get_ident().map(ToString::to_string)
}
