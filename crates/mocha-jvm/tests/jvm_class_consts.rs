use mocha_jvm::{JvmObject, mocha_class, mocha_class_impl};

#[mocha_class("mocha/generated/ConstDemo")]
pub struct ConstDemo {
    pub state: i32,
}

#[mocha_class_impl]
impl ConstDemo {
    pub const IDLE: i32 = 0;
    pub const STATE_DESC: &str = "I";
    pub const STATE_DESC_ALIAS: &str = Self::STATE_DESC;

    pub fn advance(state: i32) -> i32 {
        let mut next: i32 = state;
        if next == Self::IDLE {
            next = Self::IDLE + 1;
        }
        next
    }

    pub fn read_state(obj: JvmObject) -> i32 {
        let target: ConstDemo = obj.cast::<ConstDemo>();
        mocha_jvm::get_field::<i32>(target, Self::CLASS_NAME, "state", Self::STATE_DESC_ALIAS)
    }

    pub fn write_state(obj: JvmObject, value: i32) {
        let target: ConstDemo = obj.cast::<ConstDemo>();
        mocha_jvm::put_field::<i32>(
            target,
            Self::CLASS_NAME,
            "state",
            Self::STATE_DESC_ALIAS,
            value,
        );
    }
}

#[test]
fn mocha_class_const_items_are_inlined_and_descriptors_fold() {
    use ristretto_classfile::attributes::{Attribute, Instruction};

    let bytes = ConstDemo::build_bytes().expect("const-backed class should verify");
    let cf = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("valid classfile");

    let field_names = cf
        .fields
        .iter()
        .map(|field| {
            cf.constant_pool
                .try_get_utf8(field.name_index)
                .expect("field name")
                .to_str_lossy()
                .into_owned()
        })
        .collect::<Vec<_>>();
    assert_eq!(field_names, vec!["state"]);

    let field_descriptor = |index: u16| {
        let (_, name_and_type) = cf
            .constant_pool
            .try_get_field_ref(index)
            .expect("field ref");
        let (_, descriptor) = cf
            .constant_pool
            .try_get_name_and_type(*name_and_type)
            .expect("name and type");
        cf.constant_pool
            .try_get_utf8(*descriptor)
            .expect("field descriptor")
            .to_str_lossy()
            .into_owned()
    };

    let read_code = cf
        .methods
        .iter()
        .find(|method| {
            cf.constant_pool
                .try_get_utf8(method.name_index)
                .ok()
                .is_some_and(|name| name.to_str_lossy() == "read_state")
        })
        .and_then(|method| {
            method.attributes.iter().find_map(|attr| match attr {
                Attribute::Code { code, .. } => Some(code),
                _ => None,
            })
        })
        .expect("read_state code");
    let getfield = read_code
        .iter()
        .find_map(|instruction| match instruction {
            Instruction::Getfield(index) => Some(*index),
            _ => None,
        })
        .expect("read_state should emit getfield");
    assert_eq!(field_descriptor(getfield), "I");

    let write_code = cf
        .methods
        .iter()
        .find(|method| {
            cf.constant_pool
                .try_get_utf8(method.name_index)
                .ok()
                .is_some_and(|name| name.to_str_lossy() == "write_state")
        })
        .and_then(|method| {
            method.attributes.iter().find_map(|attr| match attr {
                Attribute::Code { code, .. } => Some(code),
                _ => None,
            })
        })
        .expect("write_state code");
    let putfield = write_code
        .iter()
        .find_map(|instruction| match instruction {
            Instruction::Putfield(index) => Some(*index),
            _ => None,
        })
        .expect("write_state should emit putfield");
    assert_eq!(field_descriptor(putfield), "I");
}
