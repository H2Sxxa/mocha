use mocha_jvm::{
    Array, JvmObject, JvmStatic, mocha_bind, mocha_class, mocha_class_impl, mocha_native,
};

#[mocha_bind("java/util/ArrayList")]
pub trait TestList {
    fn size(&self) -> i32;
    fn indices(&self) -> Array<i32>;
}

mod native_probe {
    use super::*;

    #[mocha_native]
    pub fn typed_native_object() -> JvmObject {
        JvmObject::null()
    }
}

#[mocha_class("mocha/generated/TypedNode")]
pub struct TypedNode {
    pub state: i32,
    pub queued: bool,
}

#[mocha_class_impl]
impl TypedNode {
    pub const READY: i32 = 1;
    pub const STATE_DESC: &str = "I";
    pub const GLOBAL_COUNT: JvmStatic<i64> = JvmStatic::new();

    pub fn new(state: i32) -> Self {
        Self {
            state,
            queued: false,
        }
    }

    pub fn set_state(&self, value: i32) {
        self.state = value;
    }

    pub fn is_ready(&self) -> bool {
        self.state == Self::READY
    }

    pub fn static_step(value: i32) -> i32 {
        value + 1
    }

    pub fn increment_global() -> i64 {
        let previous: i64 = Self::GLOBAL_COUNT.get();
        Self::GLOBAL_COUNT.set(previous + 1i64);
        previous
    }
}

#[mocha_class("mocha/generated/TypedCaller")]
pub struct TypedCaller;

#[mocha_class_impl]
impl TypedCaller {
    pub fn create(value: i32) -> TypedNode {
        let node = TypedNode::new(value);
        node.state = node.state + 1;
        node
    }

    pub fn activate_from_ref(obj: JvmObject, value: i32) -> i32 {
        let node: TypedNode = obj.cast::<TypedNode>();
        let current: i32 = node.state;
        node.set_state(current + value);
        node.state
    }

    pub fn is_node(obj: JvmObject) -> bool {
        obj.is_instance::<TypedNode>()
    }

    pub fn activate(node: TypedNode, value: i32) {
        let current: i32 = node.state;
        node.state = current + value;
        node.set_state(node.state + 1);
        node.queued = true;
    }

    pub fn ready(node: TypedNode) -> bool {
        node.is_ready()
    }

    pub fn step(value: i32) -> i32 {
        TypedNode::static_step(value)
    }
}

#[mocha_class("mocha/generated/DynamicOpsNode")]
#[derive(Clone, Copy)]
pub struct DynamicOpsNode {
    pub priority: i32,
    #[rename("sequence")]
    pub sequence_value: i64,
    pub indices: Array<i32>,
    pub ranks: Array<i64>,
}

#[mocha_class_impl]
impl DynamicOpsNode {
    pub fn new(priority: i32, sequence_value: i64, indices: Array<i32>, ranks: Array<i64>) -> Self {
        Self {
            priority,
            sequence_value,
            indices,
            ranks,
        }
    }

    pub fn less(a: DynamicOpsNode, b: DynamicOpsNode) -> bool {
        a.sequence_value < b.sequence_value
    }

    pub fn compare_literal(a: DynamicOpsNode) -> bool {
        a.sequence_value > 0 && 0 <= a.sequence_value && a.sequence_value == 7
    }

    pub fn bump(a: DynamicOpsNode) {
        a.sequence_value = 9;
        a.sequence_value += 1;
        let sum: i64 = a.sequence_value + 2;
        a.sequence_value = sum;
    }

    pub fn dynamic_cast(list: TestList) -> i64 {
        (TestList::size(list) as i64) + 1
    }

    pub fn list_array_elem(list: TestList) -> i32 {
        TestList::indices(list)[0]
    }

    pub fn array_elem(&self) -> i32 {
        self.indices[0] + self.indices[1]
    }

    pub fn long_array_elem(&self) -> i64 {
        self.ranks[0]
    }

    pub fn renamed_field(&self) -> i64 {
        self.sequence_value
    }

    pub fn shift_by_field(x: i64, a: DynamicOpsNode) -> i64 {
        x << a.sequence_value
    }

    pub fn from_native() -> DynamicOpsNode {
        native_probe::typed_native_object()
    }
}

#[test]
fn mocha_class_generates_rust_visible_class_type() {
    assert_eq!(TypedNode::CLASS_NAME, "mocha/generated/TypedNode");
    assert_eq!(TypedNode::descriptor(), "Lmocha/generated/TypedNode;");

    let node = TypedNode {
        state: 3,
        queued: true,
    };
    assert_eq!(node.state, 3);
    assert!(node.queued);

    let _: fn(i32) -> TypedNode = TypedNode::new;
    let _: fn(&TypedNode, i32) = TypedNode::set_state;
    let _: fn(&TypedNode) -> bool = TypedNode::is_ready;
    let _: fn(i32) -> i32 = TypedNode::static_step;
    let _: JvmStatic<i64> = TypedNode::GLOBAL_COUNT;
}

#[test]
fn mocha_class_member_access_builds_verified_bytecode() {
    use ristretto_classfile::ClassFile;

    let node_bytes = TypedNode::build_bytes().expect("typed node class should verify");
    let node_class = ClassFile::from_bytes(&node_bytes).expect("valid node classfile");
    let field_names = node_class
        .fields
        .iter()
        .map(|field| {
            node_class
                .constant_pool
                .try_get_utf8(field.name_index)
                .expect("field name")
                .to_str_lossy()
                .into_owned()
        })
        .collect::<Vec<_>>();
    assert_eq!(field_names, vec!["state", "queued", "GLOBAL_COUNT"]);
    assert!(node_class.methods.iter().any(|method| {
        node_class
            .constant_pool
            .try_get_utf8(method.name_index)
            .ok()
            .is_some_and(|name| name.to_str_lossy() == "<init>")
    }));

    let caller_bytes = TypedCaller::build_bytes().expect("typed caller class should verify");
    let caller_class = ClassFile::from_bytes(&caller_bytes).expect("valid caller classfile");
    let activate = caller_class
        .methods
        .iter()
        .find(|method| {
            caller_class
                .constant_pool
                .try_get_utf8(method.name_index)
                .ok()
                .is_some_and(|name| name.to_str_lossy() == "activate")
        })
        .expect("activate method");
    let activate_desc = caller_class
        .constant_pool
        .try_get_utf8(activate.descriptor_index)
        .expect("activate descriptor")
        .to_str_lossy();
    assert_eq!(activate_desc, "(Lmocha/generated/TypedNode;I)V");

    let create = caller_class
        .methods
        .iter()
        .find(|method| {
            caller_class
                .constant_pool
                .try_get_utf8(method.name_index)
                .ok()
                .is_some_and(|name| name.to_str_lossy() == "create")
        })
        .expect("create method");
    let create_desc = caller_class
        .constant_pool
        .try_get_utf8(create.descriptor_index)
        .expect("create descriptor")
        .to_str_lossy();
    assert_eq!(create_desc, "(I)Lmocha/generated/TypedNode;");
}

#[test]
fn mocha_class_dynamic_field_and_array_ops_build_verified_bytecode() {
    let bytes = DynamicOpsNode::build_bytes()
        .expect("dynamic field, literal, cast, rename and array ops should verify");
    assert!(!bytes.is_empty());
}
