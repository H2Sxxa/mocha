use mocha_jvm::{JvmObject, mocha_bind, mocha_class, mocha_class_impl, mocha_fn};

#[mocha_bind("java/lang/RuntimeException")]
pub trait TestRuntimeException {
    #[java(name = "getMessage")]
    fn message(&self) -> String;
}

#[mocha_bind("java/lang/Integer")]
pub trait JInteger {
    #[java(name = "parseInt")]
    fn parse_int(value: String) -> i32;
}

#[mocha_class("mocha/generated/TryCatchDemo")]
pub struct TryCatchDemo {
    pub total: i32,
}

#[mocha_class_impl]
impl TryCatchDemo {
    pub fn new() -> Self {
        Self { total: 0 }
    }

    pub fn catch_only(x: i32) -> i32 {
        let mut result: i32 = x;
        mocha_jvm::try_catch! {
            try {
                result = result + 1;
            } catch (err: TestRuntimeException) {
                let message: String = TestRuntimeException::message(err);
                mocha_jvm::java_println!(message);
                result = 0;
            }
        }
        result
    }

    pub fn multiple_catches(&self, obj: JvmObject) -> i32 {
        mocha_jvm::try_catch! {
            try {
                self.total = self.total + 1;
            } catch (first: TestRuntimeException) {
                self.total = self.total + 2;
            } catch (second: JvmObject) {
                mocha_jvm::java_println!(second);
            } finally {
                self.total = self.total + 3;
            }
        }
        self.total
    }

    pub fn return_through_finally(&self, value: i32) -> i32 {
        mocha_jvm::try_catch! {
            try {
                return value + 1;
            } finally {
                self.total = self.total + 1;
            }
        }
        0
    }

    pub fn return_long_through_finally(&self, value: i64) -> i64 {
        mocha_jvm::try_catch! {
            try {
                return value + 1;
            } finally {
                self.total = self.total + 1;
            }
        }
        0
    }

    pub fn return_object_through_finally(&self, input: String) -> JvmObject {
        mocha_jvm::try_catch! {
            try {
                let _parsed: i32 = JInteger::parse_int(input);
                return JvmObject::null();
            } finally {
                self.total = self.total + 1;
            }
        }
        JvmObject::null()
    }

    pub fn nested_return(&self, value: i32) -> i32 {
        mocha_jvm::try_catch! {
            try {
                mocha_jvm::try_catch! {
                    try {
                        return value + 1;
                    } finally {
                        self.total = self.total + 1;
                    }
                }
            } finally {
                self.total = self.total + 2;
            }
        }
        0
    }

    pub fn loop_control(n: i32) -> i32 {
        let mut sum: i32 = 0;
        let mut index: i32 = 0;
        while index < n {
            mocha_jvm::try_catch! {
                try {
                    index = index + 1;
                    if index == 2 {
                        continue;
                    }
                    if index > 3 {
                        break;
                    }
                    sum = sum + index;
                } finally {
                    sum = sum + 10;
                }
            }
        }
        sum
    }

    pub fn catch_without_typed_class(x: i32) -> i32 {
        let mut result: i32 = x;
        mocha_jvm::try_catch! {
            try {
                result = result + 1;
            } catch (err: JvmObject) {
                mocha_jvm::java_println!(err);
                result = 0;
            }
        }
        result
    }

    pub fn finally_return_override(&self, value: i32) -> i32 {
        mocha_jvm::try_catch! {
            try {
                return value + 1;
            } finally {
                return value + 2;
            }
        }
    }

    pub fn finally_continue_overrides_break(limit: i32) -> i32 {
        let mut index: i32 = 0;
        while index < limit {
            index = index + 1;
            mocha_jvm::try_catch! {
                try {
                    break;
                } finally {
                    if index < 2 {
                        continue;
                    }
                }
            }
        }
        index
    }

    pub fn for_loop_finally(limit: i32) -> i32 {
        let mut sum: i32 = 0;
        for index in 0..limit {
            mocha_jvm::try_catch! {
                try {
                    if index == 1 {
                        continue;
                    }
                    sum = sum + index;
                } finally {
                    sum = sum + 10;
                }
            }
        }
        sum
    }

    pub fn parse_int_guarded(&self, input: String) -> i32 {
        let mut result: i32 = 0;
        mocha_jvm::try_catch! {
            try {
                result = JInteger::parse_int(input);
            } catch (err: TestRuntimeException) {
                mocha_jvm::java_println!(TestRuntimeException::message(err));
                result = -1;
            } finally {
                self.total = self.total + 1;
            }
        }
        result
    }

    pub fn rethrow_guarded(&self, input: String) {
        mocha_jvm::try_catch! {
            try {
                let _parsed: i32 = JInteger::parse_int(input);
            } finally {
                self.total = self.total + 1;
            }
        }
    }

    pub fn void_return_through_finally(&self, input: String) {
        mocha_jvm::try_catch! {
            try {
                let _parsed: i32 = JInteger::parse_int(input);
                return;
            } finally {
                self.total = self.total + 1;
            }
        }
    }

    pub fn catch_return_through_finally(&self, input: String) -> i32 {
        let mut result: i32 = 0;
        mocha_jvm::try_catch! {
            try {
                result = JInteger::parse_int(input);
            } catch (err: TestRuntimeException) {
                mocha_jvm::java_println!(TestRuntimeException::message(err));
                return -1;
            } finally {
                self.total = self.total + 1;
            }
        }
        result
    }

    pub fn nested_catch_finally(&self, input: String) -> i32 {
        let mut result: i32 = 0;
        mocha_jvm::try_catch! {
            try {
                mocha_jvm::try_catch! {
                    try {
                        result = JInteger::parse_int(input);
                    } catch (err: TestRuntimeException) {
                        mocha_jvm::java_println!(TestRuntimeException::message(err));
                        result = -1;
                    }
                }
            } finally {
                self.total = self.total + 1;
            }
        }
        result
    }

    pub fn terminate_without_finally(&self, input: String) -> i32 {
        mocha_jvm::try_catch! {
            try {
                let _parsed: i32 = JInteger::parse_int(input);
                return 1;
            } catch (err: TestRuntimeException) {
                mocha_jvm::java_println!(TestRuntimeException::message(err));
                return -1;
            }
        }
    }
}

#[mocha_fn]
fn try_catch_standalone(flag: i32) -> i32 {
    let mut result: i32 = flag;
    mocha_jvm::try_catch! {
        try {
            result = result + 1;
        } finally {
            result = result + 2;
        }
    }
    result
}

fn method_attributes(
    class: &ristretto_classfile::ClassFile<'_>,
    name: &str,
) -> ristretto_classfile::attributes::Attribute {
    class
        .methods
        .iter()
        .find(|method| {
            class
                .constant_pool
                .try_get_utf8(method.name_index)
                .ok()
                .is_some_and(|method_name| method_name.to_str_lossy() == name)
        })
        .and_then(|method| {
            method
                .attributes
                .iter()
                .find(|attribute| {
                    matches!(
                        attribute,
                        ristretto_classfile::attributes::Attribute::Code { .. }
                    )
                })
                .cloned()
        })
        .unwrap_or_else(|| panic!("method `{name}` should have a Code attribute"))
}

#[test]
fn try_catch_finally_builds_verifier_valid_bytecode() {
    let bytes = TryCatchDemo::build_bytes()
        .expect("try_catch! methods should produce verifier-valid bytecode");
    assert!(!bytes.is_empty());
}

#[test]
fn try_catch_supports_standalone_mocha_functions() {
    let bytes = mocha_bytecode::ClassBuilder::new("mocha/generated/TryCatchFn")
        .method(
            mocha_bytecode::MethodSpec::public_static(
                "run",
                mocha_bytecode::MethodSig::new(
                    [mocha_bytecode::Type::Int],
                    mocha_bytecode::Type::Int,
                ),
            )
            .code(try_catch_standalone()),
        )
        .build()
        .expect("try_catch! in #[mocha_fn] should verify");
    assert!(!bytes.is_empty());
}

#[test]
fn try_catch_finally_emits_exception_table_and_rethrow() {
    use ristretto_classfile::attributes::{Attribute, Instruction};

    let bytes = TryCatchDemo::build_bytes().expect("class should build");
    let class = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("valid classfile");

    let Attribute::Code {
        code,
        exception_table,
        ..
    } = method_attributes(&class, "loop_control")
    else {
        unreachable!("checked Code attribute");
    };
    assert!(
        !exception_table.is_empty(),
        "try_catch! must emit exception table entries"
    );
    assert!(
        code.iter()
            .any(|instruction| matches!(instruction, Instruction::Athrow)),
        "finally exception path must rethrow with athrow"
    );

    let Attribute::Code {
        exception_table: catch_only_table,
        ..
    } = method_attributes(&class, "catch_only")
    else {
        unreachable!("checked Code attribute");
    };
    assert!(
        catch_only_table.iter().any(|entry| entry.catch_type != 0),
        "typed catch clauses must emit a typed exception handler"
    );

    let Attribute::Code {
        exception_table: multiple_table,
        ..
    } = method_attributes(&class, "multiple_catches")
    else {
        unreachable!("checked Code attribute");
    };
    assert!(
        multiple_table.len() >= 4,
        "two catches, a finally handler, and a catch-body finally guard should be present"
    );
}
