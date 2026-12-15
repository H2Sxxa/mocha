use mocha_jvm::{JvmObject, mocha_class, mocha_class_impl};

#[mocha_jvm::mocha_bind("java/lang/Thread")]
trait JThread {}

#[mocha_jvm::mocha_bind(interface = "java/lang/Runnable")]
trait JRunnable {
    fn run(&self);
}

#[mocha_class(
    "demo/oop/MyTask",
    extends = JThread,
    implements = [JRunnable, "java/io/Serializable"]
)]
pub struct MyTask;

#[mocha_class_impl]
impl MyTask {
    pub fn new() -> Self {
        Self
    }

    pub fn run(&self) {
        mocha_jvm::java_println!("running task");
    }

    pub fn add_bonus(&self, x: i32) -> i32 {
        let bonus: i32 = 10;
        x + bonus
    }
}

#[test]
fn jvm_class_supports_extends_implements_and_instance_methods() {
    use ristretto_classfile::{ClassFile, MethodAccessFlags};

    let bytes = MyTask::build_bytes().expect("oop class should build");
    let parsed = ClassFile::from_bytes(&bytes).expect("parse generated classfile");

    let super_name = parsed
        .constant_pool
        .try_get_class(parsed.super_class)
        .expect("super_class")
        .to_str_lossy();
    assert_eq!(super_name, "java/lang/Thread");

    let ifaces = parsed
        .interfaces
        .iter()
        .map(|&idx| {
            parsed
                .constant_pool
                .try_get_class(idx)
                .expect("interface")
                .to_str_lossy()
                .into_owned()
        })
        .collect::<Vec<_>>();
    assert_eq!(ifaces, vec!["java/lang/Runnable", "java/io/Serializable"]);

    let run_method = parsed
        .methods
        .iter()
        .find(|m| {
            parsed
                .constant_pool
                .try_get_utf8(m.name_index)
                .map(|s| s.to_str_lossy() == "run")
                .unwrap_or(false)
        })
        .expect("find run method");
    assert!(run_method.access_flags.contains(MethodAccessFlags::PUBLIC));
    assert!(!run_method.access_flags.contains(MethodAccessFlags::STATIC));

    let bonus_method = parsed
        .methods
        .iter()
        .find(|m| {
            parsed
                .constant_pool
                .try_get_utf8(m.name_index)
                .map(|s| s.to_str_lossy() == "add_bonus")
                .unwrap_or(false)
        })
        .expect("find add_bonus method");
    let bonus_desc = parsed
        .constant_pool
        .try_get_utf8(bonus_method.descriptor_index)
        .expect("descriptor")
        .to_str_lossy();
    assert_eq!(bonus_desc, "(I)I");
    assert!(!bonus_method.access_flags.contains(MethodAccessFlags::STATIC));
}

// ---------------------------------------------------------------------------
// B0 (array parameter element inference) + B2 (typed local checkcast) + M5 (SourceFile)
// ---------------------------------------------------------------------------

#[mocha_jvm::mocha_bind("demo/GuiGraphics")]
trait JGuiGraphics {
    fn fill(&self, x1: i32, y1: i32, x2: i32, y2: i32, color: i32);
    #[rename("drawString")]
    fn draw_string(&self, font: JFont, text: JComponent, x: i32, y: i32, color: i32);
}

#[mocha_jvm::mocha_bind("demo/Font")]
trait JFont {}

#[mocha_jvm::mocha_bind("demo/Component")]
trait JComponent {}

#[mocha_jvm::mocha_class("demo/ArrayArgAndCastHelper")]
pub struct ArrayArgAndCastHelper;

#[mocha_jvm::mocha_class_impl]
impl ArrayArgAndCastHelper {
    pub fn sum_and_cast(
        receiver: JvmObject,
        refs: mocha_jvm::Array<JvmObject>,
        log: mocha_jvm::Array<i32>,
        idx: i32,
    ) -> i32 {
        let g: JGuiGraphics = receiver.cast::<JGuiGraphics>();
        let f: JFont = refs[0];
        let c: JComponent = refs[1];
        let v: i32 = log[idx];
        log[idx] = v + 1;
        JGuiGraphics::draw_string(g, f, c, v, 0, -1);
        v
    }
}

#[test]
fn array_arg_inference_and_typed_checkcast_verify() {
    let bytes = ArrayArgAndCastHelper::build_bytes()
        .expect("array_arg_and_cast_helper should pass bytecode verification");
    let cf = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("valid classfile");

    // M5: SourceFile attribute is present.
    assert!(
        cf.attributes
            .iter()
            .any(|a| matches!(a, ristretto_classfile::attributes::Attribute::SourceFile { .. })),
        "generated #[mocha_class] should include SourceFile attribute"
    );

    let method = cf
        .methods
        .iter()
        .find(|m| cf.constant_pool.try_get_utf8(m.name_index).ok().map(|s| s.to_str_lossy()) == Some(std::borrow::Cow::Borrowed("sum_and_cast")))
        .expect("sum_and_cast method should exist");
    let code = method
        .attributes
        .iter()
        .find_map(|a| match a {
            ristretto_classfile::attributes::Attribute::Code { code, .. } => Some(code),
            _ => None,
        })
        .expect("Code attribute should exist");

    // B0: Array<i32> param uses Iaload/Iastore and Array<Object> param uses Aaload.
    assert!(code.contains(&ristretto_classfile::attributes::Instruction::Iaload));
    assert!(code.contains(&ristretto_classfile::attributes::Instruction::Iastore));
    assert!(code.contains(&ristretto_classfile::attributes::Instruction::Aaload));
    // B2: Typed locals emit Checkcast automatically.
    let checkcasts = code
        .iter()
        .filter(|i| matches!(i, ristretto_classfile::attributes::Instruction::Checkcast(_)))
        .count();
    assert!(
        checkcasts >= 3,
        "expected >= 3 checkcast instructions for JGuiGraphics/JFont/JComponent, got {checkcasts}"
    );
}
