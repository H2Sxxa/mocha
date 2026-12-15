use mocha_jvm::{JvmObject, JvmStatic, mocha_bind, mocha_class, mocha_class_impl};

#[mocha_bind("demo/BaseTask")]
pub trait JBaseTask {
    #[ctor]
    fn new(seed: i32);
}

#[mocha_class("demo/DerivedTask", extends = JBaseTask)]
pub struct DerivedTask {
    pub seed: i32,
    pub data: JvmObject,
}

#[mocha_class_impl]
impl DerivedTask {
    pub const COUNTER: JvmStatic<i64> = JvmStatic::new();
    pub const DATA: JvmStatic<JvmObject> = JvmStatic::new();

    #[super_args(1)]
    pub fn new(seed: i32) -> Self {
        Self {
            seed,
            data: JvmObject::null(),
        }
    }

    pub fn bump() -> i64 {
        let current: i64 = Self::COUNTER.get();
        Self::COUNTER.set(current + 1i64);
        current
    }

    pub fn clear_data() {
        Self::DATA.set(JvmObject::null());
    }
}

#[mocha_class("demo/StaticCaller")]
pub struct StaticCaller;

#[mocha_class_impl]
impl StaticCaller {
    pub fn read_counter() -> i64 {
        DerivedTask::COUNTER.get()
    }

    pub fn write_counter(value: i64) {
        DerivedTask::COUNTER.set(value);
    }
}

fn field_descriptor(
    cf: &ristretto_classfile::ClassFile<'_>,
    field_ref_index: u16,
) -> (String, String, String) {
    let (class_index, name_and_type_index) = cf
        .constant_pool
        .try_get_field_ref(field_ref_index)
        .expect("field ref");
    let class_name = cf
        .constant_pool
        .try_get_class(*class_index)
        .expect("field owner")
        .to_str_lossy()
        .into_owned();
    let (name_index, descriptor_index) = cf
        .constant_pool
        .try_get_name_and_type(*name_and_type_index)
        .expect("name and type");
    let name = cf
        .constant_pool
        .try_get_utf8(*name_index)
        .expect("field name")
        .to_str_lossy()
        .into_owned();
    let descriptor = cf
        .constant_pool
        .try_get_utf8(*descriptor_index)
        .expect("field descriptor")
        .to_str_lossy()
        .into_owned();
    (class_name, name, descriptor)
}

fn method_ref(
    cf: &ristretto_classfile::ClassFile<'_>,
    method_ref_index: u16,
) -> (String, String, String) {
    let (class_index, name_and_type_index) = cf
        .constant_pool
        .try_get_method_ref(method_ref_index)
        .expect("method ref");
    let class_name = cf
        .constant_pool
        .try_get_class(*class_index)
        .expect("method owner")
        .to_str_lossy()
        .into_owned();
    let (name_index, descriptor_index) = cf
        .constant_pool
        .try_get_name_and_type(*name_and_type_index)
        .expect("name and type");
    let name = cf
        .constant_pool
        .try_get_utf8(*name_index)
        .expect("method name")
        .to_str_lossy()
        .into_owned();
    let descriptor = cf
        .constant_pool
        .try_get_utf8(*descriptor_index)
        .expect("method descriptor")
        .to_str_lossy()
        .into_owned();
    (class_name, name, descriptor)
}

fn method_code<'a>(
    cf: &'a ristretto_classfile::ClassFile<'_>,
    name: &str,
) -> &'a [ristretto_classfile::attributes::Instruction] {
    use ristretto_classfile::attributes::Attribute;

    cf.methods
        .iter()
        .find(|method| {
            cf.constant_pool
                .try_get_utf8(method.name_index)
                .ok()
                .is_some_and(|method_name| method_name.to_str_lossy() == name)
        })
        .and_then(|method| {
            method.attributes.iter().find_map(|attr| match attr {
                Attribute::Code { code, .. } => Some(code.as_slice()),
                _ => None,
            })
        })
        .unwrap_or_else(|| panic!("method `{name}` code"))
}

#[test]
fn jvm_static_fields_emit_getstatic_putstatic_and_super_ctor_args() {
    use ristretto_classfile::{
        ClassFile, FieldAccessFlags,
        attributes::Instruction,
    };

    let bytes = DerivedTask::build_bytes().expect("static fields class should verify");
    let cf = ClassFile::from_bytes(&bytes).expect("valid classfile");

    let static_fields = cf
        .fields
        .iter()
        .filter(|field| field.access_flags.contains(FieldAccessFlags::STATIC))
        .map(|field| {
            let name = cf
                .constant_pool
                .try_get_utf8(field.name_index)
                .expect("field name")
                .to_str_lossy()
                .into_owned();
            let desc = cf
                .constant_pool
                .try_get_utf8(field.descriptor_index)
                .expect("field descriptor")
                .to_str_lossy()
                .into_owned();
            (name, desc)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        static_fields,
        vec![
            ("COUNTER".to_string(), "J".to_string()),
            ("DATA".to_string(), "Ljava/lang/Object;".to_string()),
        ]
    );

    let bump = method_code(&cf, "bump");
    let getstatic = bump
        .iter()
        .find_map(|insn| match insn {
            Instruction::Getstatic(index) => Some(*index),
            _ => None,
        })
        .expect("bump should getstatic COUNTER");
    assert_eq!(
        field_descriptor(&cf, getstatic),
        (
            "demo/DerivedTask".to_string(),
            "COUNTER".to_string(),
            "J".to_string()
        )
    );
    let putstatic = bump
        .iter()
        .find_map(|insn| match insn {
            Instruction::Putstatic(index) => Some(*index),
            _ => None,
        })
        .expect("bump should putstatic COUNTER");
    assert_eq!(
        field_descriptor(&cf, putstatic).2,
        "J",
        "bump should putstatic a long"
    );

    let init = method_code(&cf, "<init>");
    let super_call = init
        .iter()
        .find_map(|insn| match insn {
            Instruction::Invokespecial(index) => Some(*index),
            _ => None,
        })
        .expect("constructor should invoke super");
    assert_eq!(
        method_ref(&cf, super_call),
        (
            "demo/BaseTask".to_string(),
            "<init>".to_string(),
            "(I)V".to_string()
        )
    );
}

#[test]
fn cross_class_jvm_static_access_builds_verified_bytecode() {
    use ristretto_classfile::{ClassFile, attributes::Instruction};

    let bytes = StaticCaller::build_bytes().expect("cross-class static access should verify");
    let cf = ClassFile::from_bytes(&bytes).expect("valid classfile");

    let read = method_code(&cf, "read_counter");
    let getstatic = read
        .iter()
        .find_map(|insn| match insn {
            Instruction::Getstatic(index) => Some(*index),
            _ => None,
        })
        .expect("read_counter should getstatic");
    assert_eq!(
        field_descriptor(&cf, getstatic),
        (
            "demo/DerivedTask".to_string(),
            "COUNTER".to_string(),
            "J".to_string()
        )
    );

    let write = method_code(&cf, "write_counter");
    let putstatic = write
        .iter()
        .find_map(|insn| match insn {
            Instruction::Putstatic(index) => Some(*index),
            _ => None,
        })
        .expect("write_counter should putstatic");
    assert_eq!(
        field_descriptor(&cf, putstatic),
        (
            "demo/DerivedTask".to_string(),
            "COUNTER".to_string(),
            "J".to_string()
        )
    );
}
