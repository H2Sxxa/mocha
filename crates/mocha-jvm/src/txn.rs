//! Controlled call-transaction runtime (`TxnEncoder`, `TxnContext`, and replay dispatch).
//!
//! Collapses many adjacent JVM calls on a single receiver into **one**
//! JNI boundary crossing (discarding any non-`void` JVM return values during replay):
//!
//! ```text
//! begin() -> record* -> commit(env, receiver)
//!                    -> abort()
//! ```
//!
//! # Guarantees
//! - A single `commit` crosses the JNI boundary once (`replay(Object, Object[], int[], int)`).
//! - Commands execute strictly in recorded order.
//! - Any Java exception thrown during replay propagates back to native as [`NativeError`].
//!
//! # Non-guarantees
//! - No rollback: if command `k` throws, commands `0..k` have already taken effect.
//! - No nesting, isolation levels, or savepoints.
//!
//! # Reference lifetime rule
//! Temporary JNI local references pushed into a transaction are **never** retained
//! across native calls. When [`TxnContext`] reuses a cached `GlobalRef` to `Object[]`,
//! it clears the active ref slots to `null` immediately after `replay` returns (even
//! on error) so temporary Java objects are eligible for GC.

use jni::{
    JNIEnv,
    objects::{GlobalRef, JClass, JIntArray, JObject, JObjectArray, JValue},
    signature::{Primitive, ReturnType},
};

use crate::{CachedClass, CachedMethodId, NativeError};

/// Standard JVM method descriptor for generated and hand-written transaction replay methods:
/// `public static void replay(Object receiver, Object[] refs, int[] log, int count)`.
pub const TXN_REPLAY_DESCRIPTOR: &str =
    "(Ljava/lang/Object;[Ljava/lang/Object;[II)V";

/// Diagnostic counters tracked by [`TxnContext`] for allocation and high-water-mark auditing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TxnStats {
    /// Total number of committed non-empty transactions (equals JNI replay crossings).
    pub commits: u64,
    /// Total number of recorded operations replayed across all commits.
    pub total_ops: u64,
    /// Peak operation count in a single committed transaction.
    pub high_water_ops: usize,
    /// Peak object-reference count in a single committed transaction.
    pub high_water_refs: usize,
    /// Number of times the Java `int[]` log buffer had to be allocated/grown.
    pub log_array_allocs: u64,
    /// Number of times the Java `Object[]` ref buffer had to be allocated/grown.
    pub ref_array_allocs: u64,
}

/// Fixed-stride native command log encoder (`STRIDE` `i32` slots per recorded operation).
///
/// Layout of each record in `log`:
/// `[opcode, slot1, slot2, ..., slot_{STRIDE-1}]`.
///
/// Object arguments are stored in `refs` (as raw `jobject` pointers valid for the
/// current native call frame) and referenced from the integer log by index.
#[derive(Debug)]
pub struct TxnEncoder<const STRIDE: usize = 8> {
    log: Vec<i32>,
    refs: Vec<jni::sys::jobject>,
    op_count: usize,
}

impl<const STRIDE: usize> Default for TxnEncoder<STRIDE> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const STRIDE: usize> TxnEncoder<STRIDE> {
    /// Creates an empty transaction encoder.
    pub const fn new() -> Self {
        assert!(STRIDE >= 1, "TxnEncoder STRIDE must be at least 1");
        Self {
            log: Vec::new(),
            refs: Vec::new(),
            op_count: 0,
        }
    }

    /// Creates an empty transaction encoder with pre-reserved native capacity.
    pub fn with_capacity(ops: usize, refs: usize) -> Self {
        assert!(STRIDE >= 1, "TxnEncoder STRIDE must be at least 1");
        Self {
            log: Vec::with_capacity(ops.saturating_mul(STRIDE)),
            refs: Vec::with_capacity(refs),
            op_count: 0,
        }
    }

    /// Number of operations recorded in the current transaction.
    #[inline]
    pub fn op_count(&self) -> usize {
        self.op_count
    }

    /// Number of object references recorded in the current transaction.
    #[inline]
    pub fn ref_count(&self) -> usize {
        self.refs.len()
    }

    /// Returns `true` if no operations have been recorded yet.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.op_count == 0
    }

    /// Raw integer log slice (`op_count() * STRIDE` elements).
    #[inline]
    pub fn log_slice(&self) -> &[i32] {
        &self.log
    }

    /// Raw object reference table recorded for the current transaction.
    #[inline]
    pub fn ref_slice(&self) -> &[jni::sys::jobject] {
        &self.refs
    }

    /// Records a Java object reference (local or global) and returns its index in `refs`.
    #[inline]
    pub fn push_ref(&mut self, obj: &JObject<'_>) -> i32 {
        let idx = self.refs.len();
        self.refs.push(obj.as_raw());
        idx as i32
    }

    /// Records a cached `GlobalRef` (e.g. static text/font/icon) and returns its index in `refs`.
    #[inline]
    pub fn push_global_ref(&mut self, obj: &GlobalRef) -> i32 {
        self.push_ref(obj.as_obj())
    }

    /// Appends one fixed-stride record `[opcode, args[0], ..., 0..]` to the log.
    ///
    /// Panics in debug builds if `1 + args.len() > STRIDE`.
    #[inline]
    pub fn push_op(&mut self, opcode: i32, args: &[i32]) {
        debug_assert!(
            1 + args.len() <= STRIDE,
            "TxnEncoder<{STRIDE}> record overflow: 1 opcode + {} args > {STRIDE}",
            args.len()
        );
        let base = self.log.len();
        self.log.resize(base + STRIDE, 0);
        self.log[base] = opcode;
        let copy_len = args.len().min(STRIDE - 1);
        self.log[base + 1..base + 1 + copy_len].copy_from_slice(&args[..copy_len]);
        self.op_count += 1;
    }

    /// Appends one exact fixed-stride record without bounds-checking overhead.
    #[inline]
    pub fn push_record(&mut self, record: [i32; STRIDE]) {
        self.log.extend_from_slice(&record);
        self.op_count += 1;
    }

    /// Discards all recorded operations and references while keeping native capacity.
    #[inline]
    pub fn abort(&mut self) {
        self.log.clear();
        self.refs.clear();
        self.op_count = 0;
    }

    /// Commits the recorded operations by invoking `replay_class.replay(receiver, refs, log, count)`
    /// across a single JNI boundary, allocating temporary Java arrays (at most 2 arrays).
    ///
    /// For steady-state zero Java heap allocations across frames, use [`TxnContext`].
    pub fn commit_to(
        &mut self,
        env: &mut JNIEnv<'_>,
        replay_class: &JClass<'_>,
        replay_mid: &CachedMethodId,
        receiver: &JObject<'_>,
    ) -> Result<(), NativeError> {
        if self.op_count == 0 {
            self.abort();
            return Ok(());
        }
        let op_count = self.op_count;
        let log_len = self.log.len();
        let ref_len = self.refs.len();

        let j_log = env.new_int_array(log_len as i32)?;
        env.set_int_array_region(&j_log, 0, &self.log)?;

        let j_refs = if ref_len > 0 {
            let obj_cls = object_class(env)?;
            let arr = env.new_object_array(
                ref_len as i32,
                <&JClass<'_>>::from(obj_cls.as_obj()),
                JObject::null(),
            )?;
            for (i, &raw) in self.refs.iter().enumerate() {
                if !raw.is_null() {
                    let elem = unsafe { JObject::from_raw(raw) };
                    env.set_object_array_element(&arr, i as i32, &elem)?;
                    std::mem::forget(elem);
                }
            }
            arr
        } else {
            JObjectArray::from(JObject::null())
        };

        let result = invoke_replay(
            env,
            replay_class,
            replay_mid,
            receiver,
            &j_refs,
            &j_log,
            op_count as i32,
        );
        self.abort();
        result
    }
}

/// Reusable transaction execution context achieving **zero Java heap allocations**
/// in steady state (T3).
///
/// Owns:
/// - Reusable native [`TxnEncoder`] buffers (capacity grows monotonically).
/// - Cached `GlobalRef` handles to the Java `int[]` log array and `Object[]` ref array
///   (grown geometrically on demand; never shrunk).
/// - Diagnostic counters ([`TxnStats`]).
///
/// After every `commit`, active slots in the cached `Object[]` are cleared back to
/// `null` so temporary local references from the current frame are never retained.
pub struct TxnContext<const STRIDE: usize = 8> {
    encoder: TxnEncoder<STRIDE>,
    cached_log_arr: Option<(GlobalRef, usize)>,
    cached_ref_arr: Option<(GlobalRef, usize)>,
    stats: TxnStats,
}

impl<const STRIDE: usize> Default for TxnContext<STRIDE> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const STRIDE: usize> TxnContext<STRIDE> {
    /// Creates a new reusable transaction context.
    pub const fn new() -> Self {
        Self {
            encoder: TxnEncoder::new(),
            cached_log_arr: None,
            cached_ref_arr: None,
            stats: TxnStats {
                commits: 0,
                total_ops: 0,
                high_water_ops: 0,
                high_water_refs: 0,
                log_array_allocs: 0,
                ref_array_allocs: 0,
            },
        }
    }

    /// Creates a new reusable transaction context with pre-reserved native capacity.
    pub fn with_capacity(ops: usize, refs: usize) -> Self {
        Self {
            encoder: TxnEncoder::with_capacity(ops, refs),
            cached_log_arr: None,
            cached_ref_arr: None,
            stats: TxnStats::default(),
        }
    }

    /// Clears any in-progress recording and returns a mutable reference to the encoder.
    #[inline]
    pub fn begin(&mut self) -> &mut TxnEncoder<STRIDE> {
        self.encoder.abort();
        &mut self.encoder
    }

    /// Borrows the underlying encoder.
    #[inline]
    pub fn encoder(&self) -> &TxnEncoder<STRIDE> {
        &self.encoder
    }

    /// Mutably borrows the underlying encoder.
    #[inline]
    pub fn encoder_mut(&mut self) -> &mut TxnEncoder<STRIDE> {
        &mut self.encoder
    }

    /// Discards the currently recorded transaction without crossing JNI.
    #[inline]
    pub fn abort(&mut self) {
        self.encoder.abort();
    }

    /// Returns cumulative diagnostic statistics for this context.
    #[inline]
    pub fn stats(&self) -> TxnStats {
        self.stats
    }

    /// Commits the recorded transaction to `replay_class.replay(receiver, refs, log, count)`
    /// using cached `GlobalRef` Java arrays (zero Java heap allocations in steady state).
    pub fn commit_to(
        &mut self,
        env: &mut JNIEnv<'_>,
        replay_class: &JClass<'_>,
        replay_mid: &CachedMethodId,
        receiver: &JObject<'_>,
    ) -> Result<(), NativeError> {
        let op_count = self.encoder.op_count;
        if op_count == 0 {
            self.encoder.abort();
            return Ok(());
        }

        let log_len = self.encoder.log.len();
        let ref_len = self.encoder.refs.len();

        // Ensure cached Java `int[]` is large enough (grow geometrically).
        let need_new_log = self
            .cached_log_arr
            .as_ref()
            .is_none_or(|(_, cap)| *cap < log_len);
        if need_new_log {
            let new_cap = next_capacity(log_len, 64 * STRIDE);
            let arr = env.new_int_array(new_cap as i32)?;
            let global = env.new_global_ref(&arr)?;
            self.cached_log_arr = Some((global, new_cap));
            self.stats.log_array_allocs += 1;
        }
        let log_global = &self.cached_log_arr.as_ref().unwrap().0;
        let j_log = <&JIntArray<'_>>::from(log_global.as_obj());
        env.set_int_array_region(j_log, 0, &self.encoder.log)?;

        // Ensure cached Java `Object[]` is large enough if any refs were recorded.
        let ref_global_opt = if ref_len > 0 {
            let need_new_refs = self
                .cached_ref_arr
                .as_ref()
                .is_none_or(|(_, cap)| *cap < ref_len);
            if need_new_refs {
                let new_cap = next_capacity(ref_len, 32);
                let obj_cls = object_class(env)?;
                let arr = env.new_object_array(
                    new_cap as i32,
                    <&JClass<'_>>::from(obj_cls.as_obj()),
                    JObject::null(),
                )?;
                let global = env.new_global_ref(&arr)?;
                self.cached_ref_arr = Some((global, new_cap));
                self.stats.ref_array_allocs += 1;
            }
            let ref_global = &self.cached_ref_arr.as_ref().unwrap().0;
            let j_refs = <&JObjectArray<'_>>::from(ref_global.as_obj());
            for (i, &raw) in self.encoder.refs.iter().enumerate() {
                if !raw.is_null() {
                    let elem = unsafe { JObject::from_raw(raw) };
                    env.set_object_array_element(j_refs, i as i32, &elem)?;
                    std::mem::forget(elem);
                } else {
                    env.set_object_array_element(j_refs, i as i32, JObject::null())?;
                }
            }
            Some(ref_global)
        } else {
            None
        };

        let null_refs = JObjectArray::from(JObject::null());
        let j_refs: &JObjectArray<'_> = match ref_global_opt {
            Some(g) => g.as_obj().into(),
            None => &null_refs,
        };

        let result = invoke_replay(
            env,
            replay_class,
            replay_mid,
            receiver,
            j_refs,
            j_log,
            op_count as i32,
        );

        // Always scrub active slots in the cached `Object[]` so frame-local Java
        // objects are not retained across frames.
        if let Some(ref_global) = ref_global_opt {
            let j_refs = <&JObjectArray<'_>>::from(ref_global.as_obj());
            for i in 0..ref_len {
                let _ = env.set_object_array_element(j_refs, i as i32, JObject::null());
            }
        }

        self.stats.commits += 1;
        self.stats.total_ops += op_count as u64;
        if op_count > self.stats.high_water_ops {
            self.stats.high_water_ops = op_count;
        }
        if ref_len > self.stats.high_water_refs {
            self.stats.high_water_refs = ref_len;
        }

        self.encoder.abort();
        result
    }
}

fn next_capacity(needed: usize, min_cap: usize) -> usize {
    needed.max(min_cap).next_power_of_two()
}

fn object_class(env: &mut JNIEnv<'_>) -> Result<&'static GlobalRef, NativeError> {
    static OBJ_CLASS: CachedClass = CachedClass::new();
    OBJ_CLASS.get(env, "java/lang/Object")
}

#[inline]
fn invoke_replay(
    env: &mut JNIEnv<'_>,
    replay_class: &JClass<'_>,
    replay_mid: &CachedMethodId,
    receiver: &JObject<'_>,
    refs: &JObjectArray<'_>,
    log: &JIntArray<'_>,
    count: i32,
) -> Result<(), NativeError> {
    let mid = replay_mid.get_static_with(env, replay_class, "replay", || TXN_REPLAY_DESCRIPTOR)?;
    let args = [
        JValue::Object(receiver).as_jni(),
        JValue::Object(refs).as_jni(),
        JValue::Object(log).as_jni(),
        JValue::Int(count).as_jni(),
    ];
    // SAFETY: `mid` is `replay(Object, Object[], int[], int)V` on `replay_class`.
    unsafe {
        env.call_static_method_unchecked(
            replay_class,
            mid,
            ReturnType::Primitive(Primitive::Void),
            &args,
        )
    }
    .map_err(|e| crate::__private::take_jni_exception(env, e))?;
    Ok(())
}
