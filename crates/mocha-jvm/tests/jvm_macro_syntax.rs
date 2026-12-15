use mocha_jvm::{mocha_class, mocha_class_impl};

#[mocha_class("mocha/generated/ShortCircuitAndLongLiterals")]
pub struct ShortCircuitAndLongLiterals;

#[mocha_class_impl]
impl ShortCircuitAndLongLiterals {
    pub fn probe(x: i32) -> i32 {
        x + 1
    }

    pub fn short_circuit_and(a: i32, b: i32) -> i32 {
        if a > 0 && Self::probe(b) > 0 {
            return 1;
        }
        0
    }

    pub fn short_circuit_or(a: i32, b: i32) -> i32 {
        if a > 0 || Self::probe(b) > 0 {
            return 1;
        }
        0
    }

    pub fn nested_bool_expr(a: i32, b: i32, c: i32) -> bool {
        let ok: bool = (a > 0 || b > 0) && !(c == 0 || a == b);
        ok && (a < 100 || b < 100)
    }

    pub fn while_short_circuit(n: i32, limit: i32) -> i32 {
        let mut i = 0;
        while i < n && i < limit {
            i += 1;
        }
        i
    }

    pub fn unsuffixed_long_literals(x: i64) -> i64 {
        let inferred = 3_000_000_000;
        let hex_val: i64 = 0x1_0000_0000;
        let mut acc: i64 = 0;
        acc += 1;
        if x > 3_000_000_000 && x < 9_000_000_000 {
            acc = x + 1 + (1 + 3_000_000_000);
        }
        let shifted = (acc << 1) + inferred + hex_val;
        if shifted == -9223372036854775808 || shifted == -2147483649 {
            return 3_000_000_000;
        }
        shifted
    }

    pub fn i32_min_literal(x: i32) -> bool {
        x == -2147483648
    }
}

#[test]
fn mocha_class_supports_short_circuit_booleans_and_large_unsuffixed_literals() {
    use ristretto_classfile::attributes::{Attribute, Instruction};

    let bytes = ShortCircuitAndLongLiterals::build_bytes()
        .expect("class with short-circuit booleans and >i32 unsuffixed literals should verify");
    let cf = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("valid classfile");

    let method_code = |name: &str| -> Vec<Instruction> {
        let method = cf
            .methods
            .iter()
            .find(|m| {
                cf.constant_pool
                    .try_get_utf8(m.name_index)
                    .ok()
                    .map(|s| s.to_str_lossy())
                    == Some(std::borrow::Cow::Borrowed(name))
            })
            .unwrap_or_else(|| panic!("method `{name}` should exist"));
        method
            .attributes
            .iter()
            .find_map(|a| match a {
                Attribute::Code { code, .. } => Some(code.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("method `{name}` should have Code attribute"))
    };

    // Short-circuit `&&`: conditional branch on `a > 0` must precede `invokestatic probe`.
    let and_code = method_code("short_circuit_and");
    let and_branch_idx = and_code
        .iter()
        .position(|i| matches!(i, Instruction::If_icmple(_) | Instruction::Ifle(_)))
        .expect("short_circuit_and should branch on LHS before calling RHS");
    let and_call_idx = and_code
        .iter()
        .position(|i| matches!(i, Instruction::Invokestatic(_)))
        .expect("short_circuit_and should invoke probe");
    assert!(
        and_branch_idx < and_call_idx,
        "&& must branch before evaluating RHS call"
    );

    // Short-circuit `||`: conditional branch on `a > 0` must precede `invokestatic probe`.
    let or_code = method_code("short_circuit_or");
    let or_branch_idx = or_code
        .iter()
        .position(|i| matches!(i, Instruction::If_icmpgt(_) | Instruction::Ifgt(_)))
        .expect("short_circuit_or should branch on LHS before calling RHS");
    let or_call_idx = or_code
        .iter()
        .position(|i| matches!(i, Instruction::Invokestatic(_)))
        .expect("short_circuit_or should invoke probe");
    assert!(
        or_branch_idx < or_call_idx,
        "|| must branch before evaluating RHS call"
    );

    // Large unsuffixed literals must emit Ldc2_w / Lcmp / Lshl / Lreturn.
    let long_code = method_code("unsuffixed_long_literals");
    assert!(
        long_code.iter().any(|i| matches!(i, Instruction::Ldc2_w(_))),
        "large unsuffixed literals should load long constants via ldc2_w"
    );
    assert!(
        long_code.iter().any(|i| matches!(i, Instruction::Lcmp)),
        "comparisons against large unsuffixed literals should use lcmp"
    );
    assert!(
        long_code.iter().any(|i| matches!(i, Instruction::Lshl)),
        "long shift should use lshl with int shift count"
    );
    assert!(
        long_code.iter().any(|i| matches!(i, Instruction::Lreturn)),
        "method should return long via lreturn"
    );

    // `-2147483648` (`i32::MIN`) should parse as i32 without overflowing or emitting `ineg`.
    let min_code = method_code("i32_min_literal");
    assert!(
        !min_code.iter().any(|i| matches!(i, Instruction::Ineg)),
        "negative i32::MIN literal should fold directly without ineg"
    );
}

#[mocha_class("mocha/generated/ExtensibleSyntaxDemo")]
pub struct ExtensibleSyntaxDemo;

#[mocha_class_impl]
impl ExtensibleSyntaxDemo {
    pub fn sum_range(n: i32) -> i32 {
        let mut acc = 0;
        for i in 0..n {
            if i == 2 {
                continue;
            }
            if i == 10 {
                break;
            }
            acc += i;
        }
        acc
    }

    pub fn sum_inclusive(n: i32) -> i32 {
        let mut acc = 0;
        for i in 1..=n {
            acc += i;
        }
        acc
    }

    pub fn loop_with_break(n: i32) -> i32 {
        let mut i = 0;
        loop {
            if i >= n {
                break;
            }
            i += 1;
        }
        i
    }

    pub fn if_value_expr(a: i32, b: i32) -> i64 {
        let max: i64 = if a > b { 3_000_000_000 } else { 1 };
        if a == b { max + 1 } else { max }
    }

    pub fn inline_jvm_escape_hatch(x: i32) -> i32 {
        mocha_jvm::jvm!(|code| {
            code.raw(mocha_bytecode::Instruction::Nop);
        });
        let extra = mocha_jvm::jvm!(|code| -> i32 {
            code.int(7);
        });
        x + extra
    }
}

#[test]
fn mocha_class_extensible_syntax_rules_build_and_verify() {
    use ristretto_classfile::attributes::{Attribute, Instruction};

    let bytes = ExtensibleSyntaxDemo::build_bytes()
        .expect("extensible syntax rules (for, loop, break/continue, if-expr, jvm!) should verify");
    let cf = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("valid classfile");

    let jvm_method = cf
        .methods
        .iter()
        .find(|m| {
            cf.constant_pool
                .try_get_utf8(m.name_index)
                .ok()
                .map(|s| s.to_str_lossy())
                == Some(std::borrow::Cow::Borrowed("inline_jvm_escape_hatch"))
        })
        .expect("inline_jvm_escape_hatch method should exist");
    let code = jvm_method
        .attributes
        .iter()
        .find_map(|a| match a {
            Attribute::Code { code, .. } => Some(code),
            _ => None,
        })
        .expect("Code attribute should exist");
    assert!(
        code.iter().any(|i| matches!(i, Instruction::Nop)),
        "jvm! escape hatch should emit raw Nop instruction"
    );
}
