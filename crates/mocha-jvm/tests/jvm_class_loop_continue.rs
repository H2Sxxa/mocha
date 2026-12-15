use mocha_jvm::{mocha_class, mocha_class_impl};

#[mocha_class("mocha/generated/LoopContinueDemo")]
pub struct LoopContinueDemo;

#[mocha_class_impl]
impl LoopContinueDemo {
    pub fn pick(value: i32) -> i32 {
        loop {
            if value < 0 {
                continue;
            }
            return value;
        }
    }
}

#[test]
fn mocha_class_loop_with_continue_builds_and_verifies() {
    let bytes = LoopContinueDemo::build_bytes()
        .expect("loop + continue should produce verifier-valid bytecode");
    assert!(!bytes.is_empty());
}
