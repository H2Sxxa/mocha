use mocha_jvm::{
    mocha_annotation, mocha_bind, mocha_class, mocha_class_impl, mocha_native, mocha_shared,
};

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
pub struct MochaDemoMod;

#[mocha_class_impl]
impl MochaDemoMod {
    pub fn new() -> Self {
        on_mod_init();
        Self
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
pub struct ModEvents;

#[mocha_class_impl]
impl ModEvents {
    #[annotate(SubscribeEvent)]
    pub fn on_server_tick(_event: ServerTickEventPost) {
        if ModConfig::enabled() {
            let next: i64 = ModConfig::tick_count() + 1i64;
            ModConfig::set_tick_count(next);
            if next % 1000i64 == 0i64 {
                on_milestone_tick(next);
            }
        }
    }
}
