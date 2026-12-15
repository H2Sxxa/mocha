use mocha_custom_syntax_example::CustomMatch;
use ristretto_classfile::ClassFile;

#[test]
fn custom_match_macro_builds_jvm_class() {
    let bytes = CustomMatch::build_bytes().expect("custom match macro should build a JVM class");
    let class = ClassFile::from_bytes(&bytes).expect("generated classfile should parse");

    let classify = class
        .methods
        .iter()
        .find(|method| {
            class
                .constant_pool
                .try_get_utf8(method.name_index)
                .is_ok_and(|name| name.to_str_lossy() == "classify")
        })
        .expect("generated class should contain classify");
    let descriptor = class
        .constant_pool
        .try_get_utf8(classify.descriptor_index)
        .expect("classify descriptor")
        .to_str_lossy();
    assert_eq!(descriptor, "(I)I");
}
