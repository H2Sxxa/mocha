use mocha_jvm::{JvmObject, JvmStatic, mocha_class, mocha_class_impl};

#[mocha_class("mocha/generated/TypedOpsDemo")]
pub struct TypedOpsDemo {
    pub state: i32,
}

#[mocha_class_impl]
impl TypedOpsDemo {
    pub const STATE_DESC: &str = "I";
    pub const SHARED: JvmStatic<i32> = JvmStatic::new();

    pub fn read(obj: JvmObject) -> i32 {
        let target: TypedOpsDemo = obj.cast::<TypedOpsDemo>();
        mocha_jvm::get_field::<i32>(target, Self::CLASS_NAME, "state", Self::STATE_DESC)
    }

    pub fn write(obj: JvmObject, value: i32) {
        let target: TypedOpsDemo = obj.cast::<TypedOpsDemo>();
        mocha_jvm::put_field::<i32>(
            target,
            Self::CLASS_NAME,
            "state",
            Self::STATE_DESC,
            value,
        );
    }

    pub fn read_static() -> i32 {
        mocha_jvm::get_static::<i32>(Self::CLASS_NAME, "SHARED", "I")
    }

    pub fn write_static(value: i32) {
        mocha_jvm::put_static::<i32>(Self::CLASS_NAME, "SHARED", "I", value);
    }
}

#[test]
fn qualified_typed_field_ops_build_and_verify() {
    let bytes = TypedOpsDemo::build_bytes()
        .expect("qualified typed field operations should verify");
    assert!(!bytes.is_empty());
}
