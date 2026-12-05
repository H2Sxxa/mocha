//! Standalone Rust + JVM hybrid NeoForge 1.21+ mod example.
//!
//! Build with one command:
//! ```sh
//! mocha pack examples/neoforge-mod --release
//! ```
//! Zero `javac`, zero `.java`, zero `build.rs`, zero `bin`, zero manual
//! registration lists, and zero `mocha-agent`.

pub mod neoforge;

use mocha_jvm::{mocha_jvm_class, mocha_native, mocha_shared};

use crate::neoforge::{EventBusSubscriber, Mod, ServerTickEventPost, SubscribeEvent};

pub const MOD_ID: &str = "mocha_demo";

// Auto-exports `JNI_OnLoad` and `mocha_pack_jar_v1` for every item in this crate.
mocha_jvm::export!();

// 1. @Mod entry class (`pub fn new()` compiles to `public MochaDemoMod()`)
#[mocha_jvm_class("dev/mocha/demo/MochaDemoMod")]
#[jvm(Mod(MOD_ID))]
pub mod mocha_demo_mod {
    pub fn new() {
        super::on_mod_init();
    }
}

// 2. Zero-JNI off-heap shared config (Rust background threads <-> JVM hot ticks)
#[mocha_shared(class = "dev/mocha/demo/ModConfig")]
pub struct ModConfig {
    pub enabled: bool,
    pub tick_count: i64,
    pub damage_scale: f32,
}

// 3. Safe Rust native handlers (cold paths / initialization / OS APIs)
#[mocha_native(class = "dev/mocha/demo/NativeBridge")]
pub fn on_mod_init() {
    ModConfig::set_enabled(true);
    ModConfig::set_damage_scale(1.5);
    eprintln!("[mocha_demo] Rust native mod initialized (damage_scale=1.5)");
}

#[mocha_native(class = "dev/mocha/demo/NativeBridge")]
pub fn on_milestone_tick(tick: i64) {
    eprintln!("[mocha_demo] reached server tick milestone: {tick}");
}

// 4. Zero-JNI JVM event handler class scanned by NeoForge via @EventBusSubscriber
#[mocha_jvm_class("dev/mocha/demo/ModEvents")]
#[jvm(EventBusSubscriber { modid: MOD_ID })]
pub mod mod_events {
    /// Runs on every server tick inside the JVM (0 JNI on hot ticks; only dips
    /// into Rust every 1000 ticks).
    #[jvm(SubscribeEvent)]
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
