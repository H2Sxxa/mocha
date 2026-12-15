use std::collections::HashSet;

use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::{
    Expr, ExprCall, FnArg, Ident, ItemFn, Signature, Stmt, Type,
    visit_mut::{self, VisitMut},
};

use super::{strip_mocha_attrs, try_catch::TryCatchInput};

pub(in crate::jvm) struct TypecheckShadowVisitor {
    pub(in crate::jvm) self_ty: Option<Type>,
    pub(in crate::jvm) sibling_names: HashSet<String>,
}

impl VisitMut for TypecheckShadowVisitor {
    fn visit_expr_mut(&mut self, expr: &mut Expr) {
        if let Expr::Macro(expr_macro) = expr
            && is_mocha_try_catch_macro(&expr_macro.mac.path)
        {
            *expr = self.try_catch_shadow_expr(&expr_macro.mac);
            return;
        }
        if let Expr::Macro(expr_macro) = expr
            && is_mocha_escape_macro(&expr_macro.mac.path)
        {
            *expr = self.escape_macro_placeholder(&expr_macro.mac);
            return;
        }
        if let Expr::Lit(expr_lit) = expr
            && let syn::Lit::Str(lit) = &expr_lit.lit
        {
            *expr = syn::parse_quote!(::std::string::String::from(#lit));
            return;
        }
        if let Expr::Assign(assign) = expr {
            if matches!(assign.left.as_ref(), Expr::Index(_)) {
                let replacement = self.touch_expr_block(expr);
                *expr = replacement;
                return;
            }
            if matches!(assign.left.as_ref(), Expr::Field(_)) {
                let left = (*assign.left).clone();
                let right = (*assign.right).clone();
                *expr = self.rewrite_field_assign(left, right);
                return;
            }
        }
        if let Expr::Binary(binary) = expr
            && is_assign_binop(&binary.op)
        {
            if matches!(binary.left.as_ref(), Expr::Index(_)) {
                let replacement = self.touch_expr_block(expr);
                *expr = replacement;
                return;
            }
            if matches!(binary.left.as_ref(), Expr::Field(_)) {
                let left = (*binary.left).clone();
                let right = (*binary.right).clone();
                *expr = self.rewrite_field_assign(left, right);
                return;
            }
        }
        if let Expr::Binary(binary) = expr
            && matches!(binary.op, syn::BinOp::Eq(_) | syn::BinOp::Ne(_))
        {
            let left = (*binary.left).clone();
            let right = (*binary.right).clone();
            *expr = self.rewrite_cmp(left, right);
            return;
        }
        if matches!(expr, Expr::Index(_)) {
            let replacement = self.touch_expr_block(expr);
            *expr = replacement;
            return;
        }
        if let Expr::Call(call) = expr {
            if let Some(replacement) = self.rewrite_call(call) {
                *expr = replacement;
            }
            return;
        }
        if let Expr::MethodCall(call) = expr
            && !self.contains_opaque(&call.receiver)
        {
            let replacement = self.real_method_call_block(call);
            *expr = replacement;
            return;
        }
        let value_container = matches!(
            expr,
            Expr::Binary(_) | Expr::Unary(_) | Expr::MethodCall(_) | Expr::Cast(_) | Expr::Field(_)
        );
        if value_container && self.contains_opaque(expr) {
            let replacement = self.touch_expr_block(expr);
            *expr = replacement;
            return;
        }
        if let Expr::Struct(struct_expr) = expr
            && struct_expr.path.is_ident("Self")
            && let Some(Type::Path(type_path)) = &self.self_ty
        {
            struct_expr.path = type_path.path.clone();
        }
        visit_mut::visit_expr_mut(self, expr);
    }

    fn visit_stmt_mut(&mut self, stmt: &mut Stmt) {
        if let Stmt::Macro(stmt_macro) = stmt
            && is_mocha_try_catch_macro(&stmt_macro.mac.path)
        {
            let semi = stmt_macro.semi_token;
            let expr = self.try_catch_shadow_expr(&stmt_macro.mac);
            *stmt = Stmt::Expr(expr, semi);
            return;
        }
        if let Stmt::Macro(stmt_macro) = stmt
            && is_mocha_escape_macro(&stmt_macro.mac.path)
        {
            let semi = stmt_macro.semi_token;
            let placeholder = self.escape_macro_placeholder(&stmt_macro.mac);
            *stmt = Stmt::Expr(placeholder, semi);
            return;
        }
        visit_mut::visit_stmt_mut(self, stmt);
    }
}

impl TypecheckShadowVisitor {
    fn try_catch_shadow_expr(&mut self, mac: &syn::Macro) -> Expr {
        let mut input: TryCatchInput = match syn::parse2(mac.tokens.clone()) {
            Ok(input) => input,
            Err(error) => {
                let error = error.to_compile_error();
                return syn::parse_quote!({ #error loop {} });
            }
        };
        self.visit_block_mut(&mut input.body);
        for clause in &mut input.catches {
            self.visit_block_mut(&mut clause.body);
        }
        if let Some(finally) = &mut input.finally {
            self.visit_block_mut(finally);
        }
        let try_body = &input.body;
        let catch_blocks = input.catches.iter().map(|clause| {
            let name = &clause.name;
            let ty = &clause.ty;
            let body = &clause.body;
            quote! {
                let _ = {
                    let #name: #ty = loop {};
                    #body
                };
            }
        });
        let finally_block = input
            .finally
            .as_ref()
            .map(|block| quote! { let _ = #block; })
            .unwrap_or_default();
        syn::parse_quote!({
            let _ = #try_body;
            #(#catch_blocks)*
            #finally_block
        })
    }

    fn rewrite_field_assign(&mut self, mut left: Expr, mut right: Expr) -> Expr {
        self.visit_expr_mut(&mut left);
        self.visit_expr_mut(&mut right);
        syn::parse_quote!({
            let _ = &(#left);
            let _ = &(#right);
        })
    }

    fn rewrite_cmp(&mut self, mut left: Expr, mut right: Expr) -> Expr {
        self.visit_expr_mut(&mut left);
        self.visit_expr_mut(&mut right);
        if is_unsuffixed_numeric_literal(&left) || is_unsuffixed_numeric_literal(&right) {
            syn::parse_quote!({
                __mocha_same_type(&(#left), &(#right));
                true
            })
        } else {
            syn::parse_quote!({
                let _ = &(#left);
                let _ = &(#right);
                true
            })
        }
    }

    fn contains_opaque(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Macro(expr_macro) => is_mocha_escape_macro(&expr_macro.mac.path),
            Expr::Index(_) => true,
            Expr::Assign(assign) => {
                matches!(assign.left.as_ref(), Expr::Index(_))
                    || self.contains_opaque(&assign.left)
                    || self.contains_opaque(&assign.right)
            }
            Expr::Binary(binary) => {
                (is_assign_binop(&binary.op) && matches!(binary.left.as_ref(), Expr::Index(_)))
                    || self.contains_opaque(&binary.left)
                    || self.contains_opaque(&binary.right)
            }
            Expr::Call(call) => {
                if call_is_constructor(call) {
                    false
                } else {
                    self.is_opaque_call(call)
                }
            }
            Expr::MethodCall(call) => self.contains_opaque(&call.receiver),
            Expr::Field(field) => self.contains_opaque(&field.base),
            Expr::Unary(unary) => self.contains_opaque(&unary.expr),
            Expr::Cast(cast) => self.contains_opaque(&cast.expr),
            Expr::Paren(paren) => self.contains_opaque(&paren.expr),
            Expr::Reference(reference) => self.contains_opaque(&reference.expr),
            _ => false,
        }
    }

    fn rewrite_call(&mut self, call: &mut ExprCall) -> Option<Expr> {
        if call_is_constructor(call) {
            return Some(self.constructor_shadow_block(call));
        }
        if self.is_opaque_call(call) {
            return Some(self.opaque_call_block(call));
        }
        if let Expr::Path(path) = call.func.as_mut()
            && path.path.segments.len() == 1
        {
            let ident = path
                .path
                .segments
                .first()
                .expect("single-segment path has an ident")
                .ident
                .clone();
            let name = ident_text(&ident);
            if self.sibling_names.contains(&name) {
                path.path = syn::parse_quote!(Self::#ident);
            }
        }
        Some(self.real_call_shadow_block(call))
    }

    fn is_opaque_call(&self, call: &ExprCall) -> bool {
        let Expr::Path(path) = call.func.as_ref() else {
            return true;
        };
        if is_bytecode_only_builtin(&path.path) {
            return true;
        }
        let segments = &path.path.segments;
        if segments.len() <= 1 {
            return false;
        }
        let prefix = segments
            .iter()
            .nth(segments.len() - 2)
            .expect("qualified path has a prefix")
            .ident
            .to_string();
        !matches!(prefix.as_str(), "Self" | "JvmObject" | "JvmStatic")
    }

    fn constructor_shadow_block(&mut self, call: &mut ExprCall) -> Expr {
        let (callee, type_path) = match call.func.as_ref() {
            Expr::Path(path) => {
                let mut segments: Vec<_> = path.path.segments.iter().cloned().collect();
                segments.pop();
                let type_path = syn::Path {
                    leading_colon: path.path.leading_colon,
                    segments: segments.into_iter().collect(),
                };
                let callee = call.func.clone();
                (callee, type_path)
            }
            _ => unreachable!("constructor calls use a path"),
        };
        for arg in &mut call.args {
            self.visit_expr_mut(arg);
        }
        let arg_stmts = call
            .args
            .iter()
            .map(|arg| quote!(let _ = &(#arg);))
            .collect::<Vec<_>>();
        syn::parse_quote!({
            let _ = #callee;
            #(#arg_stmts)*
            let __mocha_value: #type_path = loop {};
            __mocha_value
        })
    }

    fn opaque_call_block(&mut self, call: &mut ExprCall) -> Expr {
        let skip_callee = matches!(
            call.func.as_ref(),
            Expr::Path(path) if is_bytecode_only_builtin(&path.path)
        );
        let callee = call.func.clone();
        for arg in &mut call.args {
            self.visit_expr_mut(arg);
        }
        let arg_stmts = call
            .args
            .iter()
            .map(|arg| quote!(let _ = &(#arg);))
            .collect::<Vec<_>>();
        let callee_stmt = if skip_callee {
            quote!()
        } else {
            quote!(let _ = #callee;)
        };
        syn::parse_quote!({
            #callee_stmt
            #(#arg_stmts)*
            loop {}
        })
    }

    fn real_call_shadow_block(&mut self, call: &mut ExprCall) -> Expr {
        for arg in &mut call.args {
            self.visit_expr_mut(arg);
        }
        self.real_call_shadow_block_from_visited(call)
    }

    fn real_call_shadow_block_from_visited(&self, call: &ExprCall) -> Expr {
        let arg_stmts = call
            .args
            .iter()
            .map(|arg| quote!(let _ = &(#arg);))
            .collect::<Vec<_>>();
        let placeholder_args = call
            .args
            .iter()
            .map(|_| quote!(loop {}))
            .collect::<Vec<_>>();
        let callee = &call.func;
        let call_expr = quote!(#callee(#(#placeholder_args),*));
        syn::parse_quote!({
            #(#arg_stmts)*
            #call_expr
        })
    }

    fn real_method_call_block(&mut self, call: &mut syn::ExprMethodCall) -> Expr {
        self.visit_expr_mut(&mut call.receiver);
        for arg in &mut call.args {
            self.visit_expr_mut(arg);
        }
        let arg_stmts = call
            .args
            .iter()
            .map(|arg| quote!(let _ = &(#arg);))
            .collect::<Vec<_>>();
        let placeholder_args = call
            .args
            .iter()
            .map(|_| quote!(loop {}))
            .collect::<Vec<_>>();
        let receiver = &call.receiver;
        let method = &call.method;
        let call_expr = if let Some(turbofish) = &call.turbofish {
            quote!((#receiver).#method #turbofish (#(#placeholder_args),*))
        } else {
            quote!((#receiver).#method(#(#placeholder_args),*))
        };
        syn::parse_quote!({
            #(#arg_stmts)*
            #call_expr
        })
    }

    fn touch_expr_block(&mut self, expr: &mut Expr) -> Expr {
        let mut stmts = Vec::new();
        self.touch_expr(expr, &mut stmts);
        syn::parse_quote!({
            #(#stmts)*
            loop {}
        })
    }

    fn touch_expr(&mut self, expr: &mut Expr, out: &mut Vec<TokenStream2>) {
        if !self.contains_opaque(expr) {
            self.visit_expr_mut(expr);
            out.push(quote!(let _ = &(#expr);));
            return;
        }
        match expr {
            Expr::Call(_) => {
                self.visit_expr_mut(expr);
                out.push(quote!(let _ = &(#expr);));
            }
            Expr::Binary(binary) => {
                self.touch_expr(&mut binary.left, out);
                self.touch_expr(&mut binary.right, out);
            }
            Expr::Unary(unary) => self.touch_expr(&mut unary.expr, out),
            Expr::Cast(cast) => self.touch_expr(&mut cast.expr, out),
            Expr::Field(field) => {
                if self.contains_opaque(&field.base) {
                    self.touch_expr(&mut field.base, out);
                } else {
                    self.visit_expr_mut(&mut field.base);
                    out.push(quote!(let _ = &(#expr);));
                }
            }
            Expr::MethodCall(call) => {
                if self.contains_opaque(&call.receiver) {
                    self.touch_expr(&mut call.receiver, out);
                    for arg in &mut call.args {
                        self.touch_expr(arg, out);
                    }
                } else {
                    self.visit_expr_mut(&mut call.receiver);
                    for arg in &mut call.args {
                        self.visit_expr_mut(arg);
                    }
                    out.push(quote!(let _ = &(#expr);));
                }
            }
            Expr::Index(index) => {
                self.touch_expr(&mut index.expr, out);
                self.touch_expr(&mut index.index, out);
            }
            Expr::Paren(paren) => self.touch_expr(&mut paren.expr, out),
            Expr::Reference(reference) => self.touch_expr(&mut reference.expr, out),
            Expr::Assign(assign) => {
                self.touch_expr(&mut assign.left, out);
                self.touch_expr(&mut assign.right, out);
            }
            Expr::Macro(_) => {
                self.visit_expr_mut(expr);
                out.push(quote!(let _ = &(#expr);));
            }
            _ => {
                visit_mut::visit_expr_mut(self, expr);
                out.push(quote!(let _ = &(#expr);));
            }
        }
    }

    fn escape_macro_placeholder(&mut self, mac: &syn::Macro) -> Expr {
        let is_println = mac
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "java_println");
        if is_println {
            if mac.tokens.is_empty() {
                return syn::parse_quote!(());
            }
            if let Ok(mut expr) = syn::parse2::<Expr>(mac.tokens.clone()) {
                self.visit_expr_mut(&mut expr);
                return syn::parse_quote!({
                    let _ = #expr;
                    ()
                });
            }
            return syn::parse_quote!(());
        }
        if let Some(ret_ty) = macro_return_type(mac.tokens.clone()) {
            return syn::parse_quote!({
                let __mocha_escape: #ret_ty = loop {};
                __mocha_escape
            });
        }
        syn::parse_quote!(::core::unreachable!())
    }
}

pub(in crate::jvm) fn expand_standalone_shadow(function: &ItemFn) -> TokenStream2 {
    let name = ident_text(&function.sig.ident);
    let mod_ident = format_ident!("__mocha_typecheck_fn_{name}");
    let mut sig = function.sig.clone();
    sig.ident = format_ident!("__mocha_typecheck_{name}");
    for input in &mut sig.inputs {
        if let FnArg::Typed(pat_type) = input {
            pat_type.attrs = strip_mocha_attrs(&pat_type.attrs);
        }
    }
    let mut block = function.block.clone();
    TypecheckShadowVisitor {
        self_ty: None,
        sibling_names: HashSet::new(),
    }
    .visit_block_mut(&mut block);

    quote! {
        #[doc(hidden)]
        #[allow(
            dead_code,
            non_snake_case,
            non_camel_case_types,
            unused_variables,
            unused_mut,
            unused_assignments,
            unused_imports,
            unused_unsafe,
            unreachable_code
        )]
        mod #mod_ident {
            use super::*;
            fn __mocha_same_type<T>(_: &T, _: &T) {}
            #sig #block
        }
    }
}

fn is_unsuffixed_numeric_literal(expr: &Expr) -> bool {
    match expr {
        Expr::Lit(expr_lit) => match &expr_lit.lit {
            syn::Lit::Int(lit) => lit.suffix().is_empty(),
            syn::Lit::Float(lit) => lit.suffix().is_empty(),
            _ => false,
        },
        Expr::Unary(unary) => {
            matches!(unary.op, syn::UnOp::Neg(_)) && is_unsuffixed_numeric_literal(&unary.expr)
        }
        Expr::Paren(paren) => is_unsuffixed_numeric_literal(&paren.expr),
        _ => false,
    }
}

fn is_bytecode_only_builtin(path: &syn::Path) -> bool {
    let Some(first) = path.segments.first() else {
        return false;
    };
    if !matches!(
        first.ident.to_string().as_str(),
        "mocha_jvm" | "mocha_plugin_sdk"
    ) {
        return false;
    }
    path.segments.last().is_some_and(|segment| {
        matches!(
            segment.ident.to_string().as_str(),
            "get_field" | "put_field" | "get_static" | "put_static" | "new_object" | "construct"
        )
    })
}

fn call_is_constructor(call: &ExprCall) -> bool {
    let Expr::Path(path) = call.func.as_ref() else {
        return false;
    };
    let segments = &path.path.segments;
    segments.len() >= 2
        && segments
            .last()
            .is_some_and(|segment| segment.ident == "new")
        && !is_bytecode_only_builtin(&path.path)
}

pub(in crate::jvm) fn ident_text(ident: &Ident) -> String {
    let name = ident.to_string();
    name.strip_prefix("r#").unwrap_or(&name).to_string()
}

pub(in crate::jvm) fn strip_param_mutability(sig: &mut Signature) {
    for input in &mut sig.inputs {
        let FnArg::Typed(pat_type) = input else {
            continue;
        };
        if let syn::Pat::Ident(pat_ident) = pat_type.pat.as_mut() {
            pat_ident.mutability = None;
            pat_ident.by_ref = None;
        }
    }
}

fn is_mocha_escape_macro(path: &syn::Path) -> bool {
    path.segments.len() >= 2
        && path.segments.first().is_some_and(|segment| {
            matches!(
                segment.ident.to_string().as_str(),
                "mocha_jvm" | "mocha_plugin_sdk"
            )
        })
        && path.segments.last().is_some_and(|segment| {
            matches!(
                segment.ident.to_string().as_str(),
                "jvm" | "native" | "java_println"
            )
        })
}

fn is_mocha_try_catch_macro(path: &syn::Path) -> bool {
    path.segments.len() >= 2
        && path.segments.first().is_some_and(|segment| {
            matches!(
                segment.ident.to_string().as_str(),
                "mocha_jvm" | "mocha_plugin_sdk"
            )
        })
        && path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "try_catch")
}

fn is_assign_binop(op: &syn::BinOp) -> bool {
    matches!(
        op,
        syn::BinOp::AddAssign(_)
            | syn::BinOp::SubAssign(_)
            | syn::BinOp::MulAssign(_)
            | syn::BinOp::DivAssign(_)
            | syn::BinOp::RemAssign(_)
            | syn::BinOp::BitXorAssign(_)
            | syn::BinOp::BitAndAssign(_)
            | syn::BinOp::BitOrAssign(_)
            | syn::BinOp::ShlAssign(_)
            | syn::BinOp::ShrAssign(_)
    )
}

fn macro_return_type(tokens: TokenStream2) -> Option<Type> {
    let mut iter = tokens.into_iter().peekable();
    while let Some(token) = iter.next() {
        let proc_macro2::TokenTree::Punct(punct) = token else {
            continue;
        };
        if punct.as_char() != '-' {
            continue;
        }
        let Some(proc_macro2::TokenTree::Punct(arrow)) = iter.peek() else {
            continue;
        };
        if arrow.as_char() != '>' {
            continue;
        }
        iter.next();
        let mut type_tokens = TokenStream2::new();
        for next in iter.by_ref() {
            if let proc_macro2::TokenTree::Group(group) = &next
                && group.delimiter() == proc_macro2::Delimiter::Brace
            {
                break;
            }
            type_tokens.extend(::core::iter::once(next));
        }
        if !type_tokens.is_empty()
            && let Ok(ty) = syn::parse2::<Type>(type_tokens)
        {
            return Some(ty);
        }
        break;
    }
    None
}
