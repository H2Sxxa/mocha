use syn::LitInt;

use crate::jvm::{
    translator::ir::{IntSign, TirConst, TirExpr, TirExprKind},
    types::JvmValType,
};

pub(super) fn check_int_lit(
    lit: &LitInt,
    sign: IntSign,
    expected: Option<JvmValType>,
) -> syn::Result<TirExpr> {
    match lit.suffix() {
        "i64" => {
            let value = parse_signed_i64(lit, sign)?;
            Ok(TirExpr::new(
                JvmValType::Long,
                TirExprKind::Const(TirConst::Long(value)),
            ))
        }
        "i8" | "i16" | "u16" | "i32" => {
            let value = parse_signed_i32(lit, sign)?;
            Ok(TirExpr::new(
                JvmValType::Int,
                TirExprKind::Const(TirConst::Int(value)),
            ))
        }
        "" => match expected {
            Some(JvmValType::Long) => {
                let value = parse_signed_i64(lit, sign)?;
                Ok(TirExpr::new(
                    JvmValType::Long,
                    TirExprKind::Const(TirConst::Long(value)),
                ))
            }
            Some(JvmValType::Int) => {
                let value = parse_signed_i32(lit, sign)?;
                Ok(TirExpr::new(
                    JvmValType::Int,
                    TirExprKind::Const(TirConst::Int(value)),
                ))
            }
            _ => {
                if let Ok(value) = parse_signed_i32(lit, sign) {
                    Ok(TirExpr::new(
                        JvmValType::Int,
                        TirExprKind::Const(TirConst::AutoInt(i64::from(value))),
                    ))
                } else if let Ok(value) = parse_signed_i64(lit, sign) {
                    Ok(TirExpr::new(
                        JvmValType::Long,
                        TirExprKind::Const(TirConst::Long(value)),
                    ))
                } else {
                    Err(syn::Error::new_spanned(
                        lit,
                        "integer literal out of range for JVM i32/i64",
                    ))
                }
            }
        },
        suffix => Err(syn::Error::new_spanned(
            lit,
            format!("unsupported integer literal suffix `{suffix}` in Mocha bytecode"),
        )),
    }
}

pub(super) fn peek_int_lit_type(lit: &LitInt, sign: IntSign) -> Option<JvmValType> {
    match lit.suffix() {
        "i64" => Some(JvmValType::Long),
        "i8" | "i16" | "u16" | "i32" => Some(JvmValType::Int),
        "" => {
            if parse_signed_i32(lit, sign).is_ok() {
                None
            } else {
                Some(JvmValType::Long)
            }
        }
        _ => None,
    }
}

fn parse_signed_i32(lit: &LitInt, sign: IntSign) -> syn::Result<i32> {
    match sign {
        IntSign::Positive => lit.base10_parse::<i32>(),
        IntSign::Negative => format!("-{}", lit.base10_digits())
            .parse::<i32>()
            .map_err(|err| syn::Error::new_spanned(lit, err)),
    }
}

fn parse_signed_i64(lit: &LitInt, sign: IntSign) -> syn::Result<i64> {
    match sign {
        IntSign::Positive => lit.base10_parse::<i64>(),
        IntSign::Negative => format!("-{}", lit.base10_digits())
            .parse::<i64>()
            .map_err(|err| syn::Error::new_spanned(lit, err)),
    }
}
