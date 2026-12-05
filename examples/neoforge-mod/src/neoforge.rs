//! Reusable typed NeoForge annotation bindings declared once with
//! `#[mocha_annotation]` and reused with full IDE completion and type checking.

use mocha_jvm::mocha_annotation;

/// `@net.neoforged.fml.common.Mod("mod_id")`
#[mocha_annotation("net/neoforged/fml/common/Mod")]
pub struct Mod(pub &'static str);

/// `@net.neoforged.fml.common.EventBusSubscriber(modid = "...")`
#[mocha_annotation("net/neoforged/fml/common/EventBusSubscriber")]
pub struct EventBusSubscriber {
    pub modid: &'static str,
}

/// `@net.neoforged.bus.api.SubscribeEvent`
#[mocha_annotation("net/neoforged/bus/api/SubscribeEvent")]
pub struct SubscribeEvent;
