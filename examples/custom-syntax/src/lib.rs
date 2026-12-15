//! Consumer crate showing how a downstream proc macro plugs custom syntax into
//! Mocha's JVM class compiler.

/// JVM class whose `classify` method uses the custom `match` syntax.
#[mocha_jvm::mocha_class("demo/CustomMatch")]
pub struct CustomMatch;

// The downstream macro installs its custom `match` rule and then delegates to
// mocha-jvm-translator's standard pipeline.
#[mocha_custom_syntax_macros::mocha_class_impl]
impl CustomMatch {
    pub fn classify(code: i32) -> i32 {
        match code {
            0 => 100,
            1 => 200,
            _ => -1,
        }
    }
}
