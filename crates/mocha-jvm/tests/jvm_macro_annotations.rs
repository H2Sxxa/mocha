use mocha_jvm::{mocha_class, mocha_class_impl};

#[mocha_jvm::mocha_annotation("net/minecraftforge/fml/common/Mod")]
struct ForgeMod {
    modid: &'static str,
    version: &'static str,
    #[java(name = "serverSideOnly")]
    server_side_only: bool,
    tags: &'static [&'static str],
    optional_deps: Option<&'static str>,
}

#[mocha_jvm::mocha_annotation("net/minecraftforge/fml/relauncher/IFMLLoadingPlugin$SortingIndex")]
struct SortingIndex(i32);

#[mocha_jvm::mocha_annotation("net/minecraftforge/fml/common/eventhandler/SubscribeEvent")]
struct SubscribeEvent;

#[mocha_class("demo/annotated/MyMod")]
#[jvm(ForgeMod {
    modid: "demo_mod",
    version: "1.0",
    server_side_only: false,
    tags: &["a", "b"],
    optional_deps: None,
})]
#[jvm(SortingIndex(1001))]
pub struct AnnotatedMod;

#[mocha_class_impl]
impl AnnotatedMod {
    #[jvm(SubscribeEvent)]
    pub fn on_tick(x: i32) -> i32 {
        x + 1
    }
}

#[test]
fn jvm_class_emits_runtime_visible_annotations_for_loader_scanning() {
    use ristretto_classfile::{
        ClassFile,
        attributes::{AnnotationElement, Attribute},
    };

    let bytes = AnnotatedMod::build_bytes().expect("annotated class should build");
    let parsed = ClassFile::from_bytes(&bytes).expect("parse generated classfile");

    let class_annos = parsed
        .attributes
        .iter()
        .find_map(|attr| match attr {
            Attribute::RuntimeVisibleAnnotations { annotations, .. } => Some(annotations),
            _ => None,
        })
        .expect("expected class-level RuntimeVisibleAnnotations");
    assert_eq!(class_annos.len(), 2);

    let mod_type = parsed
        .constant_pool
        .try_get_utf8(class_annos[0].type_index)
        .expect("mod annotation type")
        .to_str_lossy();
    assert_eq!(mod_type, "Lnet/minecraftforge/fml/common/Mod;");
    assert_eq!(class_annos[0].elements.len(), 4);

    let sort_type = parsed
        .constant_pool
        .try_get_utf8(class_annos[1].type_index)
        .expect("sorting index type")
        .to_str_lossy();
    assert_eq!(
        sort_type,
        "Lnet/minecraftforge/fml/relauncher/IFMLLoadingPlugin$SortingIndex;"
    );
    assert!(matches!(
        class_annos[1].elements[0].value,
        AnnotationElement::Int { .. }
    ));

    let method = parsed
        .methods
        .iter()
        .find(|m| {
            parsed
                .constant_pool
                .try_get_utf8(m.name_index)
                .map(|s| s.to_str_lossy() == "on_tick")
                .unwrap_or(false)
        })
        .expect("find on_tick method");
    let method_annos = method
        .attributes
        .iter()
        .find_map(|attr| match attr {
            Attribute::RuntimeVisibleAnnotations { annotations, .. } => Some(annotations),
            _ => None,
        })
        .expect("expected method-level RuntimeVisibleAnnotations");
    assert_eq!(method_annos.len(), 1);
    let sub_type = parsed
        .constant_pool
        .try_get_utf8(method_annos[0].type_index)
        .expect("subscribe annotation type")
        .to_str_lossy();
    assert_eq!(
        sub_type,
        "Lnet/minecraftforge/fml/common/eventhandler/SubscribeEvent;"
    );
}
