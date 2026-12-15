use proc_macro2::Span;

use crate::jvm::{translator::ir::ArithOp, types::JvmValType};

pub(super) fn validate_arith_op(span: Span, ty: JvmValType, op: ArithOp) -> syn::Result<()> {
    if ty == JvmValType::Dynamic {
        return Ok(());
    }
    let valid = matches!(
        (ty, op),
        (JvmValType::Int | JvmValType::Long, _)
            | (
                JvmValType::Float | JvmValType::Double,
                ArithOp::Add | ArithOp::Sub | ArithOp::Mul | ArithOp::Div,
            )
    );
    if valid {
        Ok(())
    } else {
        Err(syn::Error::new(
            span,
            "unsupported binary operation in Mocha bytecode",
        ))
    }
}

pub(super) fn validate_compound_op(span: Span, ty: JvmValType, op: ArithOp) -> syn::Result<()> {
    if ty == JvmValType::Dynamic {
        return Ok(());
    }
    let valid = matches!(
        (ty, op),
        (
            JvmValType::Int,
            ArithOp::Add | ArithOp::Sub | ArithOp::Mul | ArithOp::Div | ArithOp::Rem,
        ) | (
            JvmValType::Long | JvmValType::Float | JvmValType::Double,
            ArithOp::Add | ArithOp::Sub | ArithOp::Mul | ArithOp::Div,
        )
    );
    if valid {
        Ok(())
    } else {
        Err(syn::Error::new(
            span,
            "unsupported compound assignment in Mocha bytecode",
        ))
    }
}
