#[mocha_jvm::mocha_bind("demo/FfmPlayer", backend = "auto", lazy = true)]
pub trait JFfmPlayer {
    #[ffm]
    #[ctor]
    fn new(hp: i32) -> JFfmPlayer;

    #[ffm]
    fn health(&self) -> i32;

    #[ffm]
    #[rename("setHealth")]
    fn set_health(&self, value: i32);

    #[ffm]
    #[field("hp")]
    fn hp_field(&self) -> i32;

    #[ffm]
    #[field("hp", setter)]
    fn set_hp_field(&self, value: i32);

    fn display_name(&self) -> String;
}

#[mocha_jvm::mocha_native(class = "demo/FfmBridge", ffm = "standard")]
fn ffm_standard_with_ctx(ctx: &mut mocha_jvm::NativeContext, x: i32) -> i32 {
    let _ = ctx.has_jni_env();
    x + 1
}

#[test]
fn mocha_bind_ffm_packs_upcall_runtime_and_compiles_all_member_kinds() {
    let jar = mocha_jvm::build_auto_jar(mocha_jvm::JvmJarBuilder::new(), "ffmtest")
        .expect("build_auto_jar should succeed");
    assert!(
        jar.entry("mocha/generated/ffmtest/FfmUpcallRuntime.class")
            .is_some(),
        "FfmUpcallRuntime.class should be packed when #[ffm] bindings exist"
    );
    assert!(
        jar.entry("mocha/generated/ffmtest/NativeLoader.class")
            .is_some(),
        "NativeLoader.class should be packed"
    );
    // Reference generated FFM methods to ensure type-checking across all kinds
    let _ = JFfmPlayer::new;
    let _ = JFfmPlayer::health;
    let _ = JFfmPlayer::set_health;
    let _ = JFfmPlayer::hp_field;
    let _ = JFfmPlayer::set_hp_field;
    let _ = JFfmPlayer::prewarm_ffm;
    let _ = JFfmPlayer::display_name;

    // F1: Verify Multi-Release JAR layout:
    // - META-INF/versions/22/... holds the full Panama FFM classes
    // - Base FfmUpcallRuntime.class and FfmBinder.class have ZERO java/lang/foreign references
    let mr_upcall = jar
        .entry("META-INF/versions/22/mocha/generated/ffmtest/FfmUpcallRuntime.class")
        .expect("versioned FfmUpcallRuntime.class should be packed under META-INF/versions/22");
    assert!(!mr_upcall.is_empty());
    let mr_binder = jar
        .entry("META-INF/versions/22/mocha/generated/ffmtest/FfmBinder.class")
        .expect("versioned FfmBinder.class should be packed under META-INF/versions/22");
    assert!(!mr_binder.is_empty());

    let base_upcall = jar
        .entry("mocha/generated/ffmtest/FfmUpcallRuntime.class")
        .unwrap();
    let base_upcall_str = String::from_utf8_lossy(base_upcall);
    assert!(
        !base_upcall_str.contains("java/lang/foreign"),
        "Java 8 base FfmUpcallRuntime stub must not reference java/lang/foreign"
    );
    let base_binder = jar.entry("mocha/generated/ffmtest/FfmBinder.class").unwrap();
    let base_binder_str = String::from_utf8_lossy(base_binder);
    assert!(
        !base_binder_str.contains("java/lang/foreign"),
        "Java 8 base FfmBinder stub must not reference java/lang/foreign"
    );

    let jar_bytes = jar.build_bytes().expect("MRJAR should serialize");
    let parsed_jar =
        mocha_jvm::JvmJarBuilder::from_bytes(&jar_bytes).expect("MRJAR should round-trip");
    let manifest = std::str::from_utf8(
        parsed_jar
            .entry("META-INF/MANIFEST.MF")
            .expect("MANIFEST.MF should exist"),
    )
    .expect("MANIFEST.MF should be UTF-8");
    assert!(
        manifest.contains("Multi-Release: true"),
        "MANIFEST.MF must declare Multi-Release: true, got:\n{manifest}"
    );
}
