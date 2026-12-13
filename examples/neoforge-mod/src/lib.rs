use mocha_jvm::{mocha_annotation, mocha_bind, mocha_class, mocha_native, mocha_shared};

mocha_jvm::export!(); // Auto-exports JNI_OnLoad + mocha pack metadata

#[mocha_annotation("net/neoforged/fml/common/Mod")]
pub struct Mod(pub &'static str);

#[mocha_annotation("net/neoforged/fml/common/EventBusSubscriber")]
pub struct EventBusSubscriber {
    pub modid: &'static str,
}

#[mocha_annotation("net/neoforged/bus/api/SubscribeEvent")]
pub struct SubscribeEvent;

#[mocha_bind("net/neoforged/neoforge/event/tick/ServerTickEvent$Post")]
pub trait ServerTickEventPost {}

#[mocha_class("dev/mocha/demo/MochaDemoMod")]
#[annotate(Mod("mocha_demo"))]
pub mod mocha_demo_mod {
    pub fn new() {
        super::on_mod_init();
    }
}

#[mocha_shared(class = "dev/mocha/demo/ModConfig")]
pub struct ModConfig {
    pub enabled: bool,
    pub tick_count: i64,
}

#[mocha_native(class = "dev/mocha/demo/NativeBridge")]
pub fn on_mod_init() {
    ModConfig::set_enabled(true);
}

#[mocha_native(class = "dev/mocha/demo/NativeBridge")]
pub fn on_milestone_tick(tick: i64) {
    eprintln!("milestone tick: {tick}");
}

#[mocha_class("dev/mocha/demo/ModEvents")]
#[annotate(EventBusSubscriber { modid: "mocha_demo" })]
pub mod mod_events {
    #[annotate(SubscribeEvent)]
    pub fn on_server_tick(_event: ServerTickEventPost) {
        if super::ModConfig::enabled() {
            let next: i64 = super::ModConfig::tick_count() + 1i64;
            super::ModConfig::set_tick_count(next);
            if next % 1000i64 == 0i64 {
                super::on_milestone_tick(next);
            }
        }
    }
}
