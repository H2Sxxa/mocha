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

// ---------------------------------------------------------------------------
// T1 / T2 / T3 / T4 / T5: #[mocha_txn] + TxnEncoder + TxnContext
// ---------------------------------------------------------------------------

#[mocha_jvm::mocha_txn(class = "demo/DemoGuiTxn", receiver = JGuiGraphics)]
pub trait DemoGuiTxn {
    fn fill(&mut self, x1: i32, y1: i32, x2: i32, y2: i32, color: i32);

    #[rename("drawString")]
    fn text(&mut self, font: JFont, text: JComponent, x: i32, y: i32, color: i32);
}

#[test]
fn mocha_txn_generates_verified_replay_bytecode_and_encodes_records() {
    // 1. Verify generated replay class passes ristretto_classfile verification
    let bytes = DemoGuiTxn::build_bytes().expect("DemoGuiTxn replay class should verify");
    let cf = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("valid classfile");

    assert!(
        cf.attributes
            .iter()
            .any(|a| matches!(a, ristretto_classfile::attributes::Attribute::SourceFile { .. })),
        "generated #[mocha_txn] class should include SourceFile attribute"
    );

    let replay = cf
        .methods
        .iter()
        .find(|m| {
            cf.constant_pool
                .try_get_utf8(m.name_index)
                .ok()
                .map(|s| s.to_str_lossy())
                == Some(std::borrow::Cow::Borrowed("replay"))
        })
        .expect("replay method should exist");
    let desc = cf
        .constant_pool
        .try_get_utf8(replay.descriptor_index)
        .unwrap()
        .to_str_lossy();
    assert_eq!(desc, mocha_jvm::TXN_REPLAY_DESCRIPTOR);

    let code = replay
        .attributes
        .iter()
        .find_map(|a| match a {
            ristretto_classfile::attributes::Attribute::Code { code, .. } => Some(code),
            _ => None,
        })
        .expect("replay Code attribute should exist");

    // Verify IALOAD + AALOAD + CHECKCAST + INVOKEVIRTUAL and zero boxing (no Integer.valueOf)
    assert!(code.contains(&ristretto_classfile::attributes::Instruction::Iaload));
    assert!(code.contains(&ristretto_classfile::attributes::Instruction::Aaload));
    assert!(
        code.iter()
            .any(|i| matches!(i, ristretto_classfile::attributes::Instruction::Checkcast(_)))
    );
    assert!(
        code.iter()
            .any(|i| matches!(i, ristretto_classfile::attributes::Instruction::Invokevirtual(_)))
    );
    let raw_str = String::from_utf8_lossy(&bytes);
    assert!(
        !raw_str.contains("java/lang/Integer"),
        "replay bytecode must not box integers"
    );

    // 2. Verify native recording & stride layout (both stateless and TxnContext-backed)
    assert_eq!(DemoGuiTxn::STRIDE, 6);
    let mut txn = DemoGuiTxn::begin();
    txn.fill(1, 2, 3, 4, -1);
    let null_obj = mocha_jvm::jni::objects::JObject::null();
    txn.text(&null_obj, &null_obj, 10, 20, 0xFF00);
    assert_eq!(txn.op_count(), 2);
    assert_eq!(
        txn.encoder().log_slice(),
        &[
            0, 1, 2, 3, 4, -1, // op 0: fill
            1, 0, 1, 10, 20, 0xFF00, // op 1: text(ref0=0, ref1=1, x=10, y=20, color=0xFF00)
        ]
    );
    assert_eq!(txn.encoder().ref_slice().len(), 2);
    txn.abort();
    assert!(txn.is_empty());

    // 3. Verify TxnContext reusable recording
    let mut ctx = mocha_jvm::TxnContext::<{ DemoGuiTxn::STRIDE }>::with_capacity(8, 4);
    {
        let mut rec = DemoGuiTxn::begin_in(&mut ctx);
        rec.fill(0, 0, 100, 50, 0x112233);
        assert_eq!(rec.op_count(), 1);
    }
    assert_eq!(ctx.encoder().op_count(), 1);
    ctx.abort();
    assert!(ctx.encoder().is_empty());
}

#[mocha_jvm::mocha_txn(class = "demo/DemoNonVoidGuiTxn", receiver = JGuiGraphics)]
pub trait DemoNonVoidGuiTxn {
    fn fill(&mut self, x1: i32, y1: i32, x2: i32, y2: i32, color: i32);

    /// Fabric/Mojmap left-aligned text returns `int` width; replay must discard it with `pop`.
    #[rename("drawString")]
    fn draw_string(
        &mut self,
        font: JFont,
        text: JComponent,
        x: i32,
        y: i32,
        color: i32,
        shadow: bool,
    ) -> i32;

    /// Explicit non-void JVM descriptor on a `()` trait method also discards with `pop`.
    #[java(
        name = "drawString",
        descriptor = "(Ldemo/Font;Ljava/lang/String;IIIZ)I"
    )]
    fn draw_raw_string(
        &mut self,
        font: JFont,
        text: String,
        x: i32,
        y: i32,
        color: i32,
        shadow: bool,
    );

    /// 2-slot return types (`i64` / `f64`) must discard with `pop2`.
    #[rename("measureLong")]
    fn measure_long(&mut self, x: i32) -> i64;

    #[rename("measureDouble")]
    fn measure_double(&mut self, x: i32) -> f64;

    /// Reference return types must discard with `pop`.
    #[rename("label")]
    fn label(&mut self, x: i32) -> JComponent;
}

#[test]
fn mocha_txn_discards_non_void_return_values_in_replay() {
    use ristretto_classfile::attributes::Instruction;

    let bytes = DemoNonVoidGuiTxn::build_bytes()
        .expect("DemoNonVoidGuiTxn replay class with non-void commands should verify");
    let cf = ristretto_classfile::ClassFile::from_bytes(&bytes).expect("valid classfile");

    let replay = cf
        .methods
        .iter()
        .find(|m| {
            cf.constant_pool
                .try_get_utf8(m.name_index)
                .ok()
                .map(|s| s.to_str_lossy())
                == Some(std::borrow::Cow::Borrowed("replay"))
        })
        .expect("replay method should exist");

    let code = replay
        .attributes
        .iter()
        .find_map(|a| match a {
            ristretto_classfile::attributes::Attribute::Code { code, .. } => Some(code),
            _ => None,
        })
        .expect("replay Code attribute should exist");

    let pop_count = code.iter().filter(|i| matches!(i, Instruction::Pop)).count();
    let pop2_count = code
        .iter()
        .filter(|i| matches!(i, Instruction::Pop2))
        .count();
    assert_eq!(
        pop_count, 3,
        "expected 3 POP instructions (draw_string -> i32, draw_raw_string explicit )I, label -> JComponent)"
    );
    assert_eq!(
        pop2_count, 2,
        "expected 2 POP2 instructions (measure_long -> i64, measure_double -> f64)"
    );

    // Verify generated descriptors appear in the constant pool.
    let raw_str = String::from_utf8_lossy(&bytes);
    assert!(raw_str.contains("(Ldemo/Font;Ldemo/Component;IIIZ)I"));
    assert!(raw_str.contains("(Ldemo/Font;Ljava/lang/String;IIIZ)I"));
    assert!(raw_str.contains("(I)J"));
    assert!(raw_str.contains("(I)D"));
    assert!(raw_str.contains("(I)Ldemo/Component;"));

    // Verify recorder methods still return `()` and encode records properly.
    let mut txn = DemoNonVoidGuiTxn::begin();
    let null_obj = mocha_jvm::jni::objects::JObject::null();
    let () = txn.draw_string(&null_obj, &null_obj, 10, 20, -1, true);
    let () = txn.draw_raw_string(&null_obj, &null_obj, 12, 24, -1, false);
    let () = txn.measure_long(7);
    let () = txn.measure_double(8);
    let () = txn.label(9);
    assert_eq!(txn.op_count(), 5);
}
