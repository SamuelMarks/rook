// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! End-to-end and unit tests for Phase 9 (`9.1`, `9.2`, `9.3`):
//! - Extensible `AltRep` protocol (`CompactArithSeq`, `ConstantRep`, `DeferredCoerce`, `ReadOnlySliceView`,
//!   custom Rust `AltRepBacking`, C23 `rook_ext.h` foreign `AltRep`, zero-copy FFI borrowing, and `RDS` v3 round-trip).
//! - Active bindings (`makeActiveBinding`, `bindingIsActive`), environment & binding locks (`lockEnvironment`,
//!   `environmentIsLocked`, `lockBinding`, `unlockBinding`, `bindingIsLocked`), ephemeron `WeakRef`s,
//!   first-class `ExternalPtr`s, and deterministic post-sweep / shutdown `reg.finalizer` callbacks.
//! - `srcref` / `srcfile` / `srcfilecopy` provenance (`options(keep.source = TRUE)`, `parse`, `source`,
//!   `getSrcref`, `getSrcLines`, `getSrcFilename`, `getSrcLocation`, `as.character.srcref`, `print.srcref`).
//! - 64-bit long vectors (`> 2^31 - 1`), `lengths(x, use.names)`, `double`-typed `[` / `[[` indexing,
//!   and `E0906` (`RookError::WasmMemoryLimitExceeded`) enforcement on 32-bit `PointerWidth::Bits32`.
#![allow(clippy::too_many_lines, clippy::similar_names)]

use core::ffi::c_void;
use rook_core::{
    AltRepClassId, AltRepInstanceId, BytePos, FileId, PointerWidth, RComplex, RDouble, RInteger,
    RRaw, Span, WeakRefId,
};
use rook_error::{RookError, RookResult, ensure};
use rook_eval::{
    RSession,
    bundle::{AotBundle, OptLevelTag},
    coerce::{materialize_altrep_to_atomic, rank_of},
    ffi_eval::{EXTPTR_ATTR_KEY, extract_extptr_id, make_extptr_rval},
    hooks_srcref::{
        compute_srcref_lloc, extract_binding_sym_arg, extract_env_arg, parse_nonneg_u64_len,
        split_source_lines_for_srcfile,
    },
    oop::{ClassSignatureId, implicit_unclassed_s3_class},
    value::{AltRepBox, AtomicStorage, ExtPtrBox, RAttrs, RVal, VecBox},
    vm::Vm,
};
use rook_rt::{
    AltRepBacking, AltRepVector, CompactSeqDesc, CompressionKind, ForeignCallable, RdsAttrs,
    RdsDocument, RdsFormatVersion, RdsValue, RdsWireFormat, RookAltRepClassDef, RookContext,
    RookFfiStatus, RookFfiTypeTag, RookHandle, Sortedness, VecData, VecElemKind, encode_rds,
    rook_ffi_altrep_class_id, rook_ffi_clear_error, rook_ffi_clone_value, rook_ffi_cow_refcount,
    rook_ffi_env_get, rook_ffi_handle_type, rook_ffi_is_altrep, rook_ffi_make_altrep,
    rook_ffi_make_extptr, rook_ffi_register_altrep_class, rook_ffi_ro_dbl_ptr, rook_ffi_ro_int_ptr,
    rook_ffi_rw_dbl_ptr, rook_ffi_scope_pop, rook_ffi_scope_push, u64_to_f64_lossless_hi_lo,
};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Tracks deterministic C finalizer invocations on C23 `AltRep` objects in `phase9_1`.
static C_ALTREP_FIN_CALLS: AtomicUsize = AtomicUsize::new(0);

/// Tracks deterministic C finalizer invocations on `ExternalPtr` objects in `phase9_2`.
static C_EXTPTR_FIN_CALLS: AtomicUsize = AtomicUsize::new(0);

/// C finalizer callback incrementing [`C_ALTREP_FIN_CALLS`].
///
/// # Arguments
/// * `_ptr` - Opaque foreign pointer.
///
/// # Safety
/// Atomic counter increment only.
unsafe extern "C" fn bump_altrep_c_finalizer(_ptr: *mut c_void) {
    let _ = C_ALTREP_FIN_CALLS.fetch_add(1, Ordering::Relaxed);
}

/// C finalizer callback incrementing [`C_EXTPTR_FIN_CALLS`].
///
/// # Arguments
/// * `_ptr` - Opaque foreign pointer.
///
/// # Safety
/// Atomic counter increment only.
unsafe extern "C" fn bump_extptr_c_finalizer(_ptr: *mut c_void) {
    let _ = C_EXTPTR_FIN_CALLS.fetch_add(1, Ordering::Relaxed);
}

/// Custom Rust embedder [`AltRepBacking`] testing `RSession::register_altrep_class`,
/// `make_altrep_rval`, `RDS` custom state round-trip, and streamed `extract_region_f64` reductions
/// (`fast_sum_f64` / `fast_min_max_f64` returning `None`).
#[derive(Debug)]
struct QuadraticRustAltRep {
    /// Logical element count.
    count: u64,
    /// Scale factor `a` in `a * (idx_0 + 1)^2`.
    scale: f64,
    /// Whether `serialize_state` emits compact bytes (`true`) or falls back to materialized `None` (`false`).
    serializable: bool,
}

impl AltRepBacking for QuadraticRustAltRep {
    /// Returns `self.count`.
    ///
    /// # Returns
    /// Logical element count.
    fn len(&self) -> u64 {
        self.count
    }

    /// Returns [`VecElemKind::Double`].
    ///
    /// # Returns
    /// [`VecElemKind::Double`].
    fn elem_kind(&self) -> VecElemKind {
        VecElemKind::Double
    }

    /// Returns `true`.
    ///
    /// # Returns
    /// `true`.
    fn is_known_no_na(&self) -> bool {
        true
    }

    /// Returns [`Sortedness::Increasing`] when `self.scale >= 0.0`.
    ///
    /// # Returns
    /// [`Sortedness`].
    fn is_sorted(&self) -> Sortedness {
        if self.scale >= 0.0 {
            Sortedness::Increasing
        } else {
            Sortedness::Decreasing
        }
    }

    /// Computes `scale * (idx_0 + 1)^2`.
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based index.
    ///
    /// # Returns
    /// Computed [`RDouble`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `idx_0 >= self.count`.
    fn get_f64(&self, idx_0: u64) -> RookResult<RDouble> {
        if idx_0 >= self.count {
            return Err(RookError::Runtime {
                message: "oob".to_owned(),
                span: None,
            });
        }
        let x = u64_to_f64_lossless_hi_lo(idx_0.saturating_add(1));
        Ok(RDouble::from_f64(self.scale * x * x))
    }

    /// Computes truncated integer value at `idx_0`.
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based index.
    ///
    /// # Returns
    /// [`RInteger`].
    ///
    /// # Errors
    /// Propagates OOB errors.
    fn get_i32(&self, idx_0: u64) -> RookResult<RInteger> {
        Ok(rook_rt::rdouble_to_rinteger_lossy(self.get_f64(idx_0)?))
    }

    /// Formats element `idx_0` as decimal text.
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based index.
    ///
    /// # Returns
    /// `Some(String)`.
    ///
    /// # Errors
    /// Propagates OOB errors.
    fn get_str(&self, idx_0: u64) -> RookResult<Option<String>> {
        Ok(Some(format!("{}", self.get_f64(idx_0)?.to_f64())))
    }

    /// Intentionally returns `None` so `sum()` exercises the 512-element streamed `extract_region_f64` path!
    ///
    /// # Arguments
    /// * `_na_rm` - Ignored.
    ///
    /// # Returns
    /// `None`.
    fn fast_sum_f64(&self, _na_rm: bool) -> Option<RDouble> {
        None
    }

    /// Intentionally returns `None` so `min()`/`max()` exercise the streamed `extract_region_f64` path!
    ///
    /// # Returns
    /// `None`.
    fn fast_min_max_f64(&self) -> Option<(RDouble, RDouble)> {
        None
    }

    /// Writes a window `[start_0 .. start_0 + take]` into `out`.
    ///
    /// # Arguments
    /// * `start_0` - Zero-based start index.
    /// * `out` - Destination slice.
    ///
    /// # Returns
    /// Written count.
    ///
    /// # Errors
    /// Propagates OOB errors.
    fn extract_region_f64(&self, start_0: u64, out: &mut [RDouble]) -> RookResult<usize> {
        if start_0 >= self.count || out.is_empty() {
            return Ok(0);
        }
        let avail = usize::try_from(self.count.saturating_sub(start_0)).unwrap_or(usize::MAX);
        let take = out.len().min(avail);
        for (i, slot) in out.iter_mut().take(take).enumerate() {
            let idx = start_0.saturating_add(u64::try_from(i).unwrap_or(0));
            *slot = self.get_f64(idx)?;
        }
        Ok(take)
    }

    /// Materializes `VecData::Double` up to `MAX_MATERIALIZE_LEN`.
    ///
    /// # Returns
    /// [`VecData::Double`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `self.count` exceeds `MAX_MATERIALIZE_LEN`.
    fn materialize(&self) -> RookResult<VecData> {
        if self.count > CompactSeqDesc::MAX_MATERIALIZE_LEN {
            return Err(RookError::Runtime {
                message: "too large to materialize".to_owned(),
                span: None,
            });
        }
        let cap = usize::try_from(self.count).unwrap_or(0);
        let mut v = Vec::with_capacity(cap);
        for k in 0..self.count {
            v.push(self.get_f64(k)?);
        }
        Ok(VecData::Double(v))
    }

    /// Encodes `(count, scale)` into 16 little-endian bytes when `self.serializable` is `true`.
    ///
    /// # Returns
    /// `Ok(Some(16 bytes))` or `Ok(None)`.
    ///
    /// # Errors
    /// Infallible.
    fn serialize_state(&self) -> RookResult<Option<Vec<u8>>> {
        if !self.serializable {
            return Ok(None);
        }
        let mut out = Vec::with_capacity(16);
        out.extend_from_slice(&self.count.to_le_bytes());
        out.extend_from_slice(&self.scale.to_bits().to_le_bytes());
        Ok(Some(out))
    }
}

/// Deserializes a [`QuadraticRustAltRep`] from 16 little-endian bytes.
///
/// # Arguments
/// * `bytes` - Raw `RDS` state bytes.
///
/// # Returns
/// Reconstructed [`AltRepBacking`].
///
/// # Errors
/// Returns [`RookError::Runtime`] if `bytes.len() != 16`.
fn deser_quadratic(bytes: &[u8]) -> RookResult<Rc<dyn AltRepBacking>> {
    if bytes.len() != 16 {
        return Err(RookError::Runtime {
            message: "corrupt QuadraticRustAltRep state".to_owned(),
            span: None,
        });
    }
    let mut c_arr = [0_u8; 8];
    c_arr.copy_from_slice(bytes.get(0..8).unwrap_or(&[0; 8]));
    let mut s_arr = [0_u8; 8];
    s_arr.copy_from_slice(bytes.get(8..16).unwrap_or(&[0; 8]));
    Ok(Rc::new(QuadraticRustAltRep {
        count: u64::from_le_bytes(c_arr),
        scale: f64::from_bits(u64::from_le_bytes(s_arr)),
        serializable: true,
    }))
}

/// Mock [`AltRepBacking`] testing `Complex`, `Raw`, and `List` branches of `AltRepBox::materialize_storage`.
#[derive(Debug)]
struct SyntheticVecDataBacking {
    /// Element kind.
    kind: VecElemKind,
    /// Materialized `VecData` payload (or `None` to fail `materialize()`).
    payload: Option<VecData>,
}

impl AltRepBacking for SyntheticVecDataBacking {
    /// Returns length `1`.
    ///
    /// # Returns
    /// `1`.
    fn len(&self) -> u64 {
        1
    }
    /// Returns `self.kind`.
    ///
    /// # Returns
    /// [`VecElemKind`].
    fn elem_kind(&self) -> VecElemKind {
        self.kind
    }
    /// Returns `true`.
    ///
    /// # Returns
    /// `true`.
    fn is_known_no_na(&self) -> bool {
        true
    }
    /// Returns [`Sortedness::Unknown`].
    ///
    /// # Returns
    /// [`Sortedness::Unknown`].
    fn is_sorted(&self) -> Sortedness {
        Sortedness::Unknown
    }
    /// Returns `RDouble::ONE`.
    ///
    /// # Arguments
    /// * `_idx_0` - Index.
    ///
    /// # Returns
    /// `Ok(RDouble::ONE)`.
    ///
    /// # Errors
    /// Infallible.
    fn get_f64(&self, _idx_0: u64) -> RookResult<RDouble> {
        Ok(RDouble::ONE)
    }
    /// Returns `RInteger::ONE`.
    ///
    /// # Arguments
    /// * `_idx_0` - Index.
    ///
    /// # Returns
    /// `Ok(RInteger::ONE)`.
    ///
    /// # Errors
    /// Infallible.
    fn get_i32(&self, _idx_0: u64) -> RookResult<RInteger> {
        Ok(RInteger::ONE)
    }
    /// Returns `Some("1")`.
    ///
    /// # Arguments
    /// * `_idx_0` - Index.
    ///
    /// # Returns
    /// `Ok(Some("1"))`.
    ///
    /// # Errors
    /// Infallible.
    fn get_str(&self, _idx_0: u64) -> RookResult<Option<String>> {
        Ok(Some("1".to_owned()))
    }
    /// Returns `None`.
    ///
    /// # Arguments
    /// * `_na_rm` - Ignored.
    ///
    /// # Returns
    /// `None`.
    fn fast_sum_f64(&self, _na_rm: bool) -> Option<RDouble> {
        None
    }
    /// Returns `None`.
    ///
    /// # Returns
    /// `None`.
    fn fast_min_max_f64(&self) -> Option<(RDouble, RDouble)> {
        None
    }
    /// Returns `Ok(0)`.
    ///
    /// # Arguments
    /// * `_start_0` - Start.
    /// * `_out` - Buffer.
    ///
    /// # Returns
    /// `Ok(0)`.
    ///
    /// # Errors
    /// Infallible.
    fn extract_region_f64(&self, _start_0: u64, _out: &mut [RDouble]) -> RookResult<usize> {
        Ok(0)
    }
    /// Clones `self.payload` or fails when `None`.
    ///
    /// # Returns
    /// [`VecData`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `self.payload` is `None`.
    fn materialize(&self) -> RookResult<VecData> {
        self.payload.clone().ok_or_else(|| RookError::Runtime {
            message: "synthetic materialize error".to_owned(),
            span: None,
        })
    }
    /// Returns `Ok(None)`.
    ///
    /// # Returns
    /// `Ok(None)`.
    ///
    /// # Errors
    /// Infallible.
    fn serialize_state(&self) -> RookResult<Option<Vec<u8>>> {
        Ok(None)
    }
}

/// C23 `AltRep` `get_f64` callback returning `3.0 * (idx_0 + 1)`.
///
/// # Arguments
/// * `_state` - Foreign state pointer.
/// * `idx_0` - Zero-based index.
/// * `out_val` - Output `f64` pointer.
///
/// # Returns
/// [`RookFfiStatus::Ok`].
///
/// # Safety
/// `out_val` must point to a writable `f64`.
unsafe extern "C" fn c_triple_get_f64(
    _state: *const c_void,
    idx_0: u64,
    out_val: *mut f64,
) -> RookFfiStatus {
    // SAFETY: Caller passes valid `&mut f64`.
    unsafe { *out_val = 3.0 * u64_to_f64_lossless_hi_lo(idx_0.saturating_add(1)) };
    RookFfiStatus::Ok
}

/// `.Call` kernel testing zero-copy `ReadOnlySliceViewAltRep` pointer borrowing, COW materialization,
/// `rook_ffi_is_altrep` / `rook_ffi_altrep_class_id` across `CompactSeq` / `AltRep` / `Atomic`,
/// and C23 foreign `AltRep` creation with deterministic `bump_c_finalizer`.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`] pointer.
/// * `argc` - Argument count (`4`: `seq_h`, `sv_dbl_h`, `sv_int_h`, `const_rep_h`).
/// * `argv` - Positional [`RookHandle`] slice pointer.
///
/// # Returns
/// Newly allocated C23 foreign `AltRep` [`RookHandle`].
///
/// # Safety
/// Invoked by `rook-eval` `.Call` bridge with valid `ctx` and `argv[0..argc]`.
unsafe extern "C" fn phase9_ffi_altrep_kernel(
    ctx: *mut RookContext,
    argc: usize,
    argv: *const RookHandle,
) -> RookHandle {
    if argc < 4 || argv.is_null() {
        return RookHandle::NULL;
    }
    // SAFETY: `argc >= 4` and `!argv.is_null()`.
    let args = unsafe { core::slice::from_raw_parts(argv, argc) };
    let seq_h = args.first().copied().unwrap_or(RookHandle::NULL);
    let sv_dbl_h = args.get(1).copied().unwrap_or(RookHandle::NULL);
    let sv_int_h = args.get(2).copied().unwrap_or(RookHandle::NULL);
    let const_rep_h = args.get(3).copied().unwrap_or(RookHandle::NULL);

    // SAFETY: `ctx` is active for this synchronous `.Call` invocation.
    unsafe {
        let sc = rook_ffi_scope_push(ctx);
        // Verify `is_altrep` and `altrep_class_id` on `CompactSeq` (`1`) and `AltRep` (`4`)
        let pre_ok = rook_ffi_is_altrep(ctx.cast_const(), seq_h)
            && rook_ffi_altrep_class_id(ctx.cast_const(), seq_h) == 1
            && rook_ffi_is_altrep(ctx.cast_const(), sv_dbl_h)
            && rook_ffi_altrep_class_id(ctx.cast_const(), sv_dbl_h) == 4;
        if !pre_ok {
            return rook_ffi_scope_pop(ctx, sc, RookHandle::NULL);
        }

        // Zero-copy read-only pointer borrowing on `ReadOnlySliceViewAltRep` (stays `AltRep`!)
        let d_ptr = rook_ffi_ro_dbl_ptr(ctx, sv_dbl_h);
        let i_ptr = rook_ffi_ro_int_ptr(ctx, sv_int_h);
        let cr_ptr = rook_ffi_ro_dbl_ptr(ctx, const_rep_h);
        let ro_ok = !d_ptr.is_null()
            && !i_ptr.is_null()
            && !cr_ptr.is_null()
            && rook_ffi_is_altrep(ctx.cast_const(), sv_dbl_h)
            && rook_ffi_is_altrep(ctx.cast_const(), sv_int_h);
        if !ro_ok {
            return rook_ffi_scope_pop(ctx, sc, RookHandle::NULL);
        }

        // Mutable pointer on `sv_dbl_h` triggers Copy-On-Modify materialization (`is_altrep` -> `false`, `class_id` -> `0`)
        let rw_ptr = rook_ffi_rw_dbl_ptr(ctx, sv_dbl_h);
        if rw_ptr.is_null() {
            return rook_ffi_scope_pop(ctx, sc, RookHandle::NULL);
        }
        *rw_ptr = 99.0;
        if rook_ffi_is_altrep(ctx.cast_const(), sv_dbl_h)
            || rook_ffi_altrep_class_id(ctx.cast_const(), sv_dbl_h) != 0
        {
            return rook_ffi_scope_pop(ctx, sc, RookHandle::NULL);
        }

        let cname = b"c_triples";
        let pname = b"c_ext_pkg";
        let def = RookAltRepClassDef {
            class_name_ptr: cname.as_ptr(),
            class_name_len: cname.len(),
            package_name_ptr: pname.as_ptr(),
            package_name_len: pname.len(),
            elem_type: RookFfiTypeTag::Double,
            known_no_na: true,
            sortedness: Sortedness::Increasing.to_u8(),
            get_f64: Some(c_triple_get_f64),
            get_i32: None,
            get_utf8: None,
            fast_sum_f64: None,
            extract_region_f64: None,
        };
        let mut cid: u32 = 0;
        let st = rook_ffi_register_altrep_class(ctx, &raw const def, &raw mut cid);
        if st != RookFfiStatus::Ok {
            return rook_ffi_scope_pop(ctx, sc, RookHandle::NULL);
        }
        let out_h = rook_ffi_make_altrep(
            ctx,
            cid,
            5,
            core::ptr::with_exposed_provenance_mut(0xCAFE),
            Some(bump_altrep_c_finalizer),
        );
        rook_ffi_scope_pop(ctx, sc, out_h)
    }
}

/// `.Call` kernel allocating a first-class `RVal::ExternalPtr` with deterministic `bump_extptr_c_finalizer`.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`] pointer.
/// * `_argc` - Argument count.
/// * `_argv` - Positional [`RookHandle`] slice pointer.
///
/// # Returns
/// `ExternalPtr` [`RookHandle`].
///
/// # Safety
/// Invoked by `rook-eval` `.Call` bridge with valid `ctx`.
unsafe extern "C" fn make_test_extptr_kernel(
    ctx: *mut RookContext,
    _argc: usize,
    _argv: *const RookHandle,
) -> RookHandle {
    // SAFETY: `ctx` is valid for this `.Call` invocation.
    unsafe {
        rook_rt::rook_ffi_make_extptr(
            ctx,
            core::ptr::with_exposed_provenance_mut(0xBEEF),
            RookHandle::NULL,
            RookHandle::NULL,
            Some(bump_extptr_c_finalizer),
        )
    }
}

/// Exercises Phase 9.1 `AltRep` end-to-end across built-in classes, custom Rust `AltRepBacking`,
/// C23 `.Call` zero-copy slice views & COW materialization, streamed reductions, and `RDS` v3 round-trips.
#[test]
fn phase9_1_altrep_protocol_builtins_ffi_and_rds_roundtrip() -> RookResult<()> {
    C_ALTREP_FIN_CALLS.store(0, Ordering::Relaxed);

    // Direct `AltRepBox` & `ExtPtrBox` unit invariants (`PartialEq` and `materialize_storage` variants)
    let make_syn = |inst: u32, kind: VecElemKind, payload: Option<VecData>| {
        AltRepBox::new(AltRepVector::new(
            AltRepInstanceId::from_raw(inst).unwrap_or(AltRepInstanceId::MIN),
            AltRepClassId::MIN,
            "syn",
            "pkg",
            Rc::new(SyntheticVecDataBacking { kind, payload }),
        ))
    };
    let ab_cplx = make_syn(
        1,
        VecElemKind::Complex,
        Some(VecData::Complex(vec![RComplex::new(
            RDouble::ONE,
            RDouble::ZERO,
        )])),
    );
    let ab_raw = make_syn(1, VecElemKind::Raw, Some(VecData::Raw(vec![RRaw::new(7)])));
    let ab_bad_list = make_syn(2, VecElemKind::List, Some(VecData::List(Vec::new())));
    let ab_fail_1 = make_syn(3, VecElemKind::Double, None);
    let ab_fail_2 = make_syn(4, VecElemKind::Double, None);
    let mut ab_raw_attr = ab_raw.clone();
    ab_raw_attr.attrs.class = Some(vec!["tagged".to_owned()]);
    ensure(
        matches!(ab_cplx.materialize_storage()?, AtomicStorage::Complex(_))
            && matches!(ab_raw.materialize_storage()?, AtomicStorage::Raw(v) if v == vec![7])
            && ab_bad_list.materialize_storage().is_err()
            && ab_raw == ab_raw.clone()
            && ab_raw != ab_raw_attr
            && ab_raw != ab_cplx
            && ab_fail_1 != ab_fail_2,
        "AltRepBox materialize_storage and PartialEq cover all arms",
    )?;
    let ep_d1 = ExtPtrBox::dangling(1);
    let ep_d2 = ExtPtrBox::dangling(2);
    ensure(
        ep_d1.raw_addr() == 0 && ep_d1 == ep_d1.clone() && ep_d1 != ep_d2,
        "ExtPtrBox::dangling, raw_addr, and PartialEq",
    )?;
    // Legacy `EXTPTR_ATTR_KEY` compatibility branch in `extract_extptr_id`
    let mut legacy_attrs = RAttrs::default();
    legacy_attrs.custom.insert(
        EXTPTR_ATTR_KEY.to_owned(),
        RVal::scalar_int(RInteger::from_finite_i32(7).unwrap_or(RInteger::ONE)),
    );
    let legacy_ep = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(Vec::new()),
        legacy_attrs,
    )));
    ensure(
        extract_extptr_id(&make_extptr_rval(9)) == Some(9)
            && extract_extptr_id(&legacy_ep) == Some(7)
            && extract_extptr_id(&RVal::Null).is_none(),
        "extract_extptr_id covers first-class ExternalPtr and legacy attr fallback",
    )?;

    let mut s = RSession::with_in_memory_io(Vec::new());
    s.register_foreign_callable(ForeignCallable::new_handle(
        "phase9_ffi_altrep",
        None,
        phase9_ffi_altrep_kernel,
    ));

    // Register two custom Rust `AltRep` classes: one with `RDS` deserializer (700 elems > 512 chunk!) and one without
    let quad_cid =
        s.vm.register_altrep_class("quad_seq", "embed_pkg", Some(deser_quadratic))?;
    let transient_cid =
        s.vm.register_altrep_class("transient_seq", "embed_pkg", None)?;
    let quad_val = s.vm.make_altrep_rval(
        quad_cid,
        Rc::new(QuadraticRustAltRep {
            count: 700,
            scale: 1.0,
            serializable: true,
        }),
    )?;
    let quad_unserial = s.vm.make_altrep_rval(
        transient_cid,
        Rc::new(QuadraticRustAltRep {
            count: 4,
            scale: -2.0,
            serializable: false,
        }),
    )?;
    s.vm.set_var(Vm::GLOBAL_ENV, "quad_700".to_owned(), quad_val);
    s.vm.set_var(Vm::GLOBAL_ENV, "quad_noser".to_owned(), quad_unserial);

    let _ = s.eval_source(
        FileId::MIN,
        r#"
        # 1. Automatic & explicit built-in AltRep constructors (`ConstantRep`, `DeferredCoerce`, `SliceView`)
        r_dbl <- rep(2.5, 2000L)
        r_int <- rep.int(7L, 1500L)
        r_lgl <- rep_len(TRUE, 1200L)
        r_chr <- rep(" item ", 1050L)
        stopifnot(
            .rook_is_altrep(r_dbl),
            .rook_is_altrep(r_int),
            .rook_is_altrep(r_lgl),
            .rook_is_altrep(r_chr),
            identical(.rook_altrep_class(r_dbl), c("base", "constant_rep")),
            identical(.rook_altrep_class(1L:10L), c("base", "compact_arith_seq")),
            is.null(.rook_altrep_class(c(1.0, 2.0))),
            sum(r_dbl) == 5000.0,
            min(r_dbl) == 2.5,
            max(r_dbl) == 2.5,
            r_chr[1050L] == " item ",
            r_chr[[1L]] == " item "
        )

        # Copy-On-Modify materialization on first mutation leaves original `r_dbl` unmaterialized!
        r_copy <- r_dbl
        r_copy[1L] <- 100.0
        stopifnot(.rook_is_altrep(r_dbl), !.rook_is_altrep(r_copy), r_copy[1L] == 100.0, r_dbl[1L] == 2.5)

        # `DeferredCoerceAltRep` (`as.character(1L:N)` and `as.double(int_vec)`)
        dc_chr <- as.character(1L:2000L)
        raw_iv <- as.integer(seq_len(1200L))
        attr(raw_iv, "k") <- 1L
        attr(raw_iv, "k") <- NULL
        dc_dbl <- .rook_deferred_coerce(1L:1500L, "double")
        dc_iv_chr <- .rook_deferred_coerce(c(10L, NA_integer_, 30L), "character")
        stopifnot(
            .rook_is_altrep(dc_chr),
            identical(.rook_altrep_class(dc_chr), c("base", "deferred_coerce")),
            dc_chr[1999L] == "1999",
            dc_chr[[2000L]] == "2000",
            sum(dc_dbl) == 1500.0 * 1501.0 / 2.0,
            is.na(dc_iv_chr[2L]),
            dc_iv_chr[3L] == "30"
        )

        # `ReadOnlySliceViewAltRep` (double, integer, and little-endian raw bytes) + `.Call` zero-copy & COW
        sv_d <- .rook_slice_view(c(10.5, 20.5, 30.5))
        sv_i <- .rook_slice_view(c(4L, 5L, 6L))
        sv_raw <- .rook_slice_view(as.raw(rep(0L, 16L)))
        cr_d <- .rook_constant_rep(4.0, 3L)
        c_foreign <- .Call("phase9_ffi_altrep", 1L:5L, sv_d, sv_i, cr_d)
        stopifnot(
            .rook_is_altrep(sv_d),
            .rook_is_altrep(sv_i),
            .rook_is_altrep(sv_raw),
            length(sv_raw) == 2L,
            .rook_is_altrep(c_foreign),
            identical(.rook_altrep_class(c_foreign), c("c_ext_pkg", "c_triples")),
            sum(c_foreign) == 45.0,
            min(c_foreign) == 3.0,
            max(c_foreign) == 15.0
        )

        # Custom Rust `QuadraticRustAltRep` streamed 512-chunk sum/min/max & RDS round-trip!
        expected_sq_sum <- 700.0 * 701.0 * 1401.0 / 6.0
        stopifnot(
            abs(sum(quad_700) - expected_sq_sum) < 1e-6,
            min(quad_700) == 1.0,
            max(quad_700) == 490000.0,
            min(quad_noser) == -32.0,
            max(quad_noser) == -2.0
        )

        saveRDS(list(a = r_dbl, b = dc_chr, c = sv_d, d = quad_700, e = quad_noser), "/altrep_test.rds")
        restored <- readRDS("/altrep_test.rds")
        stopifnot(
            .rook_is_altrep(restored$a),
            .rook_is_altrep(restored$b),
            .rook_is_altrep(restored$c),
            .rook_is_altrep(restored$d),
            !.rook_is_altrep(restored$e),
            sum(restored$a) == 5000.0,
            restored$b[1500L] == "1500",
            abs(sum(restored$d) - expected_sq_sum) < 1e-6,
            sum(restored$e) == -60.0
        )
        "#,
    )?;

    // Unregistered class in a fresh session rejects `AltRepState` cleanly
    let rds_bytes = s.vm.io_host.vfs.read_file("/altrep_test.rds")?;
    let mut fresh_s = RSession::with_in_memory_io(Vec::new());
    fresh_s
        .vm
        .io_host
        .vfs
        .write_file("/altrep_test.rds", &rds_bytes, false)?;
    ensure(
        fresh_s
            .eval_source(FileId::MIN, "readRDS('/altrep_test.rds')")
            .is_err(),
        "unregistered custom AltRep class in RDS raises structured error",
    )?;

    // Error paths on `.rook_constant_rep`, `.rook_deferred_coerce`, `.rook_slice_view`
    for bad_alt_expr in [
        ".rook_constant_rep(list(1), 5L)",
        ".rook_constant_rep(c(1L, 2L), 5L)",
        ".rook_constant_rep(as.raw(1L), 5L)",
        ".rook_deferred_coerce(1L:5L, 'bogus')",
        ".rook_deferred_coerce(c(1.0, 2.0), 'character')",
        ".rook_deferred_coerce(list(1L), 'double')",
        ".rook_slice_view(list(1.0))",
        ".rook_slice_view(c('a', 'b'))",
        ".rook_slice_view(as.raw(c(1L, 2L, 3L)))",
    ] {
        ensure(
            s.eval_source(FileId::MIN, bad_alt_expr).is_err(),
            "invalid AltRep builtin argument rejected",
        )?;
    }

    drop(s);
    ensure(
        C_ALTREP_FIN_CALLS.load(Ordering::Relaxed) == 1,
        "C23 foreign AltRep state finalizer ran deterministically on drop",
    )
}

/// Exercises Phase 9.2 active bindings, environment/binding locks, ephemeron weak references,
/// first-class `ExternalPtr`s, and post-sweep / `onexit` `reg.finalizer` callbacks.
#[test]
fn phase9_2_active_locked_bindings_weakrefs_extptrs_and_finalizers() -> RookResult<()> {
    C_EXTPTR_FIN_CALLS.store(0, Ordering::Relaxed);

    // Direct helper edge checks (`extract_binding_sym_arg`, `extract_env_arg`, `parse_nonneg_u64_len`)
    ensure(
        extract_binding_sym_arg(None).is_err()
            && extract_binding_sym_arg(Some(&RVal::Symbol(String::new()))).is_err()
            && extract_binding_sym_arg(Some(&RVal::Symbol("ok_sym".to_owned())))? == "ok_sym"
            && extract_binding_sym_arg(Some(&RVal::scalar_int(RInteger::ONE))).is_err()
            && extract_binding_sym_arg(Some(&RVal::scalar_str(""))).is_err()
            && extract_env_arg(None, None).is_err()
            && extract_env_arg(Some(&RVal::MissingArg), Some(Vm::GLOBAL_ENV))? == Vm::GLOBAL_ENV
            && extract_env_arg(Some(&RVal::Null), None).is_err()
            && parse_nonneg_u64_len(&RVal::dbl_vec(Vec::new())).is_err()
            && parse_nonneg_u64_len(&RVal::scalar_dbl(RDouble::NA)).is_err()
            && parse_nonneg_u64_len(&RVal::scalar_dbl(RDouble::from_f64(-1.0))).is_err(),
        "hooks_srcref argument validation helpers cover all error branches",
    )?;

    let mut s = RSession::with_in_memory_io(Vec::new());
    s.register_foreign_callable(ForeignCallable::new_handle(
        "make_test_extptr",
        None,
        make_test_extptr_kernel,
    ));

    let _ = s.eval_source(
        FileId::MIN,
        r#"
        # 1. Active Bindings (`<-`, `<<-`, `$`, `[[`, complex `[<-`, fast-plan upvalue load/store, rebind)
        backing_store <- c(10L, 20L)
        read_hits <- 0L
        write_hits <- 0L
        makeActiveBinding("act_v", function(v) {
            if (missing(v)) {
                read_hits <<- read_hits + 1L
                backing_store
            } else {
                write_hits <<- write_hits + 1L
                backing_store <<- v
            }
        }, .GlobalEnv)

        stopifnot(bindingIsActive("act_v", .GlobalEnv), identical(act_v, c(10L, 20L)), read_hits == 1L)
        act_v <- c(30L, 40L)
        stopifnot(write_hits == 1L, identical(backing_store, c(30L, 40L)))
        act_v[2L] <- 99L
        stopifnot(identical(act_v, c(30L, 99L)))

        # Lexical fast-plan closure reading and super-assigning (`<<-`) an outer active binding!
        make_outer_active <- function() {
            hidden <- 5L
            makeActiveBinding("up_act", function(v) {
                if (missing(v)) hidden * 2L else hidden <<- v
            }, environment())
            list(
                get_fn = function() up_act + 1L,
                set_fn = function(nv) { up_act <<- nv; up_act }
            )
        }
        pair <- make_outer_active()
        stopifnot(pair$get_fn() == 11L, pair$set_fn(20L) == 40L, pair$get_fn() == 41L)

        # Environment `$` and `[[` reads/writes + rebinding an unlocked active binding
        e_act <- new.env(parent = emptyenv())
        e_state <- 1L
        makeActiveBinding(quote(k), function(v) if (missing(v)) e_state else e_state <<- v, e_act)
        stopifnot(e_act$k == 1L, e_act[["k"]] == 1L)
        e_act$k <- 7L
        stopifnot(e_state == 7L)
        e_act[["k"]] <- 9L
        stopifnot(e_state == 9L)
        makeActiveBinding("k", function(v) 123L, e_act)
        stopifnot(e_act$k == 123L)

        # 2. Environment & Binding Locks
        e_lock <- new.env(parent = emptyenv())
        e_lock$a <- 10L
        e_lock$b <- 20L
        stopifnot(!environmentIsLocked(e_lock), !bindingIsLocked("a", e_lock), !bindingIsActive("a", e_lock))
        lockBinding("a", e_lock)
        stopifnot(bindingIsLocked("a", e_lock))
        unlockBinding("a", e_lock)
        stopifnot(!bindingIsLocked("a", e_lock))
        e_lock$a <- 15L
        lockBinding("a", e_lock)

        # Lock environment without locking `b`, verify `b` can still mutate while new bindings & `rm` fail
        lockEnvironment(e_lock, bindings = FALSE)
        stopifnot(environmentIsLocked(e_lock), bindingIsLocked("a", e_lock), !bindingIsLocked("b", e_lock))
        e_lock$b <- 25L
        stopifnot(e_lock$b == 25L)

        e_lock_all <- new.env(parent = emptyenv())
        e_lock_all$x <- 1L
        makeActiveBinding("ax", function(v) 2L, e_lock_all)
        lockEnvironment(e_lock_all, bindings = TRUE)
        stopifnot(bindingIsLocked("x", e_lock_all), bindingIsLocked("ax", e_lock_all))

        # 3. Ephemeron WeakRefs & Post-Sweep `reg.finalizer` (on `Env` and `ExternalPtr`)
        fin_log <- character(0L)
        {
            ep_live <- .Call("make_test_extptr")
            stopifnot(typeof(ep_live) == "externalptr", class(ep_live) == "externalptr")
            attr(ep_live, "note") <- "tagged_ep"
            stopifnot(attr(ep_live, "note") == "tagged_ep")

            # Ephemeron property: `val_env` holds a reference back to `key_env`!
            # A true ephemeron collector MUST still collect `key_env` once external roots drop!
            key_env <- new.env(parent = emptyenv())
            key_env$tag <- "ephem_key"
            val_env <- new.env(parent = emptyenv())
            val_env$backref <- key_env

            wr <- .rook_make_weakref(
                key_env,
                val_env,
                function(k) { fin_log <<- c(fin_log, paste0("wr:", k$tag)) },
                FALSE
            )
            stopifnot(
                typeof(wr) == "weakref",
                identical(.rook_weakref_key(wr)$tag, "ephem_key"),
                identical(.rook_weakref_value(wr)$backref$tag, "ephem_key")
            )

            reg.finalizer(key_env, function(e) { fin_log <<- c(fin_log, paste0("env:", e$tag)) }, onexit = FALSE)
            reg.finalizer(ep_live, function(p) { fin_log <<- c(fin_log, paste0("ep:", attr(p, "note"))) }, onexit = FALSE)

            rm("key_env", "val_env", "ep_live")
        }
        gc_mat <- gc(verbose = FALSE, reset = FALSE, full = TRUE)
        stopifnot(
            is.matrix(gc_mat),
            is.null(.rook_weakref_key(wr)),
            is.null(.rook_weakref_value(wr)),
            "wr:ephem_key" %in% fin_log,
            "env:ephem_key" %in% fin_log,
            "ep:tagged_ep" %in% fin_log
        )

        # Null weakref key starts cleared immediately
        wr_null <- .rook_make_weakref(NULL, 42L)
        stopifnot(is.null(.rook_weakref_key(wr_null)), is.null(.rook_weakref_value(wr_null)))

        # Register `onexit = TRUE` finalizers (both `reg.finalizer` and `.rook_make_weakref`)
        exit_env <- new.env(parent = emptyenv())
        exit_ep <- .Call("make_test_extptr")
        reg.finalizer(exit_env, function(e) cat("EXIT_ENV\n"), onexit = TRUE)
        reg.finalizer(exit_ep, function(p) cat("EXIT_EP\n"), onexit = TRUE)
        exit_wr <- .rook_make_weakref(exit_env, 1L, function(e) cat("EXIT_WR\n"), TRUE)
        "#,
    )?;

    // Verify `ep_live`'s C finalizer ran deterministically right after its post-sweep R finalizer!
    ensure(
        C_EXTPTR_FIN_CALLS.load(Ordering::Relaxed) == 1,
        "ep_live C finalizer ran post-sweep after R finalizer completed",
    )?;

    // Lock violation & invalid argument error paths
    for bad_hook_expr in [
        "makeActiveBinding('x', 123L, .GlobalEnv)",
        "makeActiveBinding('backing_store', function() 1L, .GlobalEnv)",
        "makeActiveBinding('ax', function() 9L, e_lock_all)",
        "makeActiveBinding('new_k', function() 9L, e_lock)",
        "bindingIsActive('no_such_sym', e_lock)",
        "lockBinding('no_such_sym', e_lock)",
        "bindingIsLocked('no_such_sym', e_lock)",
        "e_lock$a <- 99L",
        "e_lock$brand_new <- 1L",
        "rm('b', envir = e_lock)",
        "rm('a', envir = e_lock_all)",
        "reg.finalizer(new.env(), 123L)",
        "reg.finalizer(.GlobalEnv, function(e) NULL)",
        "reg.finalizer(42L, function(e) NULL)",
        ".rook_make_weakref(.GlobalEnv)",
        ".rook_make_weakref(42L)",
        ".rook_make_weakref(new.env(), NULL, 123L)",
        ".rook_weakref_key(42L)",
        ".rook_weakref_value(42L)",
    ] {
        ensure(
            s.eval_source(FileId::MIN, bad_hook_expr).is_err(),
            "lock violation or invalid hook argument raises runtime error",
        )?;
    }

    // Deterministic `RSession::shutdown()` runs `onexit = TRUE` finalizers and C finalizers!
    s.shutdown();
    let out = s.take_stdout();
    ensure(
        out.contains("EXIT_ENV")
            && out.contains("EXIT_EP")
            && out.contains("EXIT_WR")
            && C_EXTPTR_FIN_CALLS.load(Ordering::Relaxed) == 2,
        "RSession::shutdown runs all onexit=TRUE R and C finalizers deterministically",
    )
}

/// Exercises Phase 9.3 `srcref` / `srcfile` / `srcfilecopy` provenance (`options(keep.source = TRUE)`,
/// multi-byte UTF-8 byte-vs-column coordinates, `parse`, `source`, `getSrcref`, `getSrcLines`,
/// `getSrcFilename`, `getSrcLocation`, `as.character.srcref`, `print.srcref`, `print.srcfile`,
/// and classed environment attributes).
#[test]
fn phase9_3_srcref_srcfile_keep_source_and_env_attributes() -> RookResult<()> {
    // Direct multi-byte UTF-8 `compute_srcref_lloc` verification (`"α <- 1\nβ <- 2"`: `'α'` is 2 UTF-8 bytes, 1 char col!)
    let utf8_src = "α <- 1\n  β <- 20";
    let line2_span = Span::try_new(FileId::MIN, BytePos::new(10), BytePos::new(18))?;
    let [l1, b1, l2, b2, c1, c2, _, _] = compute_srcref_lloc(utf8_src, line2_span);
    ensure(
        l1.to_finite_i32() == Some(2)
            && b1.to_finite_i32() == Some(3)
            && l2.to_finite_i32() == Some(2)
            && b2.to_finite_i32() == Some(10)
            && c1.to_finite_i32() == Some(3)
            && c2.to_finite_i32() == Some(9),
        "compute_srcref_lloc distinguishes UTF-8 byte offsets from character columns",
    )?;

    let mut s = RSession::with_in_memory_io(Vec::new());
    let _ = s.vm.io_host.vfs.create_dir("/pkg", true, 0o755);
    s.vm.io_host.vfs.write_file(
        "/pkg/demo_src.R",
        "add_utf8 <- function(x) {\n  # αβγ comment\n  y <- x + 1L\n  y\n}\n".as_bytes(),
        false,
    )?;

    let _ = s.eval_source(
        FileId::MIN,
        r#"
        # Environment attributes (`attr`, `attr<-`, `attributes`, `class`, `unclass`)
        e_cls <- new.env(parent = emptyenv())
        attr(e_cls, "custom_tag") <- 42L
        class(e_cls) <- c("my_env_cls")
        stopifnot(
            is.object(e_cls),
            inherits(e_cls, "my_env_cls"),
            attr(e_cls, "custom_tag") == 42L,
            !is.null(attributes(e_cls))
        )

        # Enable `options(keep.source = TRUE)` and `source()` + `parse()`
        options(keep.source = TRUE)
        source("/pkg/demo_src.R", keep.source = TRUE)

        fn_sr <- getSrcref(add_utf8)
        stopifnot(
            inherits(fn_sr, "srcref"),
            length(fn_sr) == 8L,
            getSrcFilename(add_utf8, full.names = FALSE) == "demo_src.R",
            getSrcFilename(add_utf8, full.names = TRUE) == "/pkg/demo_src.R",
            getSrcLocation(add_utf8, "line", first = TRUE) == 1L,
            getSrcLocation(add_utf8, "line", first = FALSE) == 5L,
            getSrcLocation(add_utf8, "byte", first = TRUE) == 13L,
            getSrcLocation(add_utf8, "byte", first = FALSE) == 1L,
            getSrcLocation(add_utf8, "column", first = TRUE) == 13L,
            getSrcLocation(add_utf8, "column", first = FALSE) == 1L,
            getSrcLocation(add_utf8, "parse", first = TRUE) == 1L,
            getSrcLocation(add_utf8, "parse", first = FALSE) == 5L
        )

        # Block body `srcref` list (`getSrcLocation` on a `{` block returns integer vector of line numbers!)
        blk_locs <- getSrcLocation(body(add_utf8), "line", first = TRUE)
        stopifnot(identical(blk_locs, c(1L, 3L, 4L)), is.null(body(sum)))
        stopifnot(getSrcFilename(body(add_utf8)) == "demo_src.R")

        # `parse(text = ..., keep.source = TRUE)` attaches expression-level `srcref`, `srcfile`, `wholeSrcref`
        exprs <- parse(text = "f1 <- function(a) {\n  if (a > 0) a else -a\n}\nwhile (FALSE) { break }\nfor (i in 1:2) { next }\nrepeat { break }\n1 -> r_assign", keep.source = TRUE)
        expr_srs <- getSrcref(exprs)
        stopifnot(is.list(expr_srs), length(expr_srs) == 5L, inherits(expr_srs[[1L]], "srcref"))

        # Explicit `srcfile`, `srcfilecopy`, `srcref` (6-elem and 8-elem `lloc`), `getSrcLines`, `as.character.srcref`, `print`
        sf_disk <- srcfile("/pkg/demo_src.R")
        sf_copy <- srcfilecopy("inline.R", c("line_one <- 1", "line_two <- 2\nline_three <- 3", NA_character_))
        sr6 <- srcref(sf_copy, c(1L, 1L, 2L, 8L, 1L, 8L))
        sr8 <- srcref(sf_disk, c(3L, 3L, 3L, 13L, 3L, 13L, 3L, 3L))
        stopifnot(
            identical(getSrcLines(sf_copy, 1L, 2L), c("line_one <- 1", "line_two <- 2")),
            length(getSrcLines(sf_copy, 5L, 2L)) == 0L,
            identical(as.character(sr8), "y <- x + 1L"),
            identical(as.character(sr6), c("line_one <- 1", "line_two")),
            is.null(getSrcref(42L)),
            length(getSrcFilename(42L)) == 0L,
            is.null(getSrcLocation(42L))
        )
        print(sr8)
        print(sf_disk)
        "#,
    )?;
    let out = s.take_stdout();
    ensure(
        out.contains("y <- x + 1L") && out.contains("/pkg/demo_src.R"),
        "print.srcref and print.srcfile emit expected source lines and filename",
    )?;

    for bad_src_expr in [
        "srcfile()",
        "srcfile(NA_character_)",
        "srcfilecopy()",
        "srcfilecopy('a.R')",
        "srcref(new.env(), 1:8)",
        "srcref(sf_copy, 1:4)",
        "srcref(sf_copy, c(1L, NA_integer_, 1L, 1L, 1L, 1L))",
        "getSrcLines(42L, 1L, 1L)",
        "getSrcLines(sf_copy, NA_integer_, 1L)",
        "getSrcLines(sf_copy, 1L, NA_integer_)",
        "getSrcLocation(fn_sr, 'bogus')",
    ] {
        ensure(
            s.eval_source(FileId::MIN, bad_src_expr).is_err(),
            "invalid srcref/srcfile argument rejected",
        )?;
    }
    Ok(())
}

/// Exercises Phase 9.3 64-bit long vectors (`> 2^31 - 1`), `lengths(x, use.names)`,
/// `double`-typed `length(x)` and `[` / `[[` indexing on `PointerWidth::Bits64`, and clean `E0906`
/// (`RookError::WasmMemoryLimitExceeded`) rejection on 32-bit `PointerWidth::Bits32`.
#[test]
fn phase9_3_long_vectors_64bit_indexing_lengths_and_32bit_e0906_guard() -> RookResult<()> {
    let mut s = RSession::with_in_memory_io(Vec::new());
    s.set_pointer_width(PointerWidth::Bits64);

    let _ = s.eval_source(
        FileId::MIN,
        r#"
        # 64-bit long vectors (`3,000,000,000 > 2^31 - 1`) in `O(1)` memory!
        lv_colon <- 1:3000000000
        lv_seq <- seq_len(3000000000)
        lv_along <- seq_along(lv_colon)
        lv_dbl <- double(3000000000)
        lv_int <- integer(3000000000)
        lv_lgl <- logical(3000000000)
        lv_chr <- character(3000000000)
        lv_rep <- rep(42.0, 3000000000)

        stopifnot(
            typeof(length(lv_colon)) == "double",
            length(lv_colon) == 3000000000,
            length(lv_seq) == 3000000000,
            length(lv_along) == 3000000000,
            length(lv_dbl) == 3000000000,
            length(lv_int) == 3000000000,
            length(lv_lgl) == 3000000000,
            length(lv_chr) == 3000000000,
            length(lv_rep) == 3000000000
        )

        # `double`-typed `[` and `[[` indexing past `2^31 - 1` (`2,500,000,000` and `3,000,000,000`)!
        sub_vec <- lv_colon[c(1, 2500000000, 3000000000, 3000000005)]
        stopifnot(
            identical(sub_vec[1:3], c(1, 2500000000, 3000000000)),
            is.na(sub_vec[4L]),
            lv_colon[[2500000000]] == 2500000000,
            lv_rep[2999999999] == 42.0,
            lv_rep[[3000000000]] == 42.0,
            lv_chr[[2500000000]] == "",
            sum(lv_dbl) == 0.0
        )

        # `[[` negative indexing on a 2-element vector (`x[[-1]]` -> `x[[2]]`)
        pair2 <- 10:11
        stopifnot(pair2[[-1]] == 11L, pair2[[-2]] == 10L)

        # `lengths(x, use.names = TRUE / FALSE)` returns `integer` normally and `double` when any element > `i32::MAX`!
        short_lst <- list(a = 1:3, b = c("x", "y"))
        long_lst <- list(short = 1:4, huge = lv_colon)
        stopifnot(
            identical(lengths(NULL), integer(0L)),
            typeof(lengths(short_lst)) == "integer",
            identical(lengths(short_lst), c(a = 3L, b = 2L)),
            identical(lengths(short_lst, use.names = FALSE), c(3L, 2L)),
            typeof(lengths(long_lst)) == "double",
            identical(lengths(long_lst, use.names = FALSE), c(4.0, 3000000000.0)),
            identical(lengths(c(10, 20, 30)), c(1L, 1L, 1L)),
            length(lengths(lv_colon)) == 3000000000
        )
        "#,
    )?;
    ensure(
        s.eval_source(FileId::MIN, "lengths(new.env())").is_err()
            && s.vm
                .check_long_vector_allowed(10_000_000_000_000_000, 8)
                .is_err(),
        "lengths(env) and > 2^53 - 1 element counts rejected",
    )?;

    // Switch session to 32-bit `wasm32` (`PointerWidth::Bits32`) and verify `E0906` (`WasmMemoryLimitExceeded`)!
    s.set_pointer_width(PointerWidth::Bits32);
    for wasm32_long_expr in [
        "1:3000000000",
        "seq_len(3000000000)",
        "double(3000000000)",
        "rep(1.0, 3000000000)",
    ] {
        let err = s.eval_source(FileId::MIN, wasm32_long_expr);
        ensure(
            matches!(err, Err(RookError::WasmMemoryLimitExceeded { .. })),
            "32-bit PointerWidth::Bits32 raises E0906 WasmMemoryLimitExceeded cleanly",
        )?;
    }
    Ok(())
}

/// Configurable [`AltRepBacking`] exercising streamed `extract_region_f64` edge cases (`Ok(0)`, `Err`,
/// `NA` chunks), `fast_sum_f64` returning `Some(NA)`, element getter errors, and `serialize_state` errors.
#[derive(Debug, Clone)]
struct EdgeCaseAltRepBacking {
    /// Element kind.
    kind: VecElemKind,
    /// Logical element length.
    count: u64,
    /// `is_known_no_na()` flag.
    no_na: bool,
    /// Optional `fast_sum_f64` override.
    fast_sum_opt: Option<RDouble>,
    /// Streamed `extract_region_f64` mode (`0` = `[1.0, NA]`, `1` = `Ok(0)`, `2` = `Err`).
    extract_mode: u8,
    /// Whether `get_f64` / `get_i32` / `get_str` fail with `Err`.
    getter_err: bool,
    /// Whether `serialize_state` fails with `Err`.
    serialize_err: bool,
    /// Materialized `VecData` (`None` causes `materialize()` to return `Err`).
    payload: Option<VecData>,
}

impl AltRepBacking for EdgeCaseAltRepBacking {
    /// Returns `self.count`.
    ///
    /// # Returns
    /// Logical element count.
    fn len(&self) -> u64 {
        self.count
    }

    /// Returns `self.kind`.
    ///
    /// # Returns
    /// [`VecElemKind`].
    fn elem_kind(&self) -> VecElemKind {
        self.kind
    }

    /// Returns `self.no_na`.
    ///
    /// # Returns
    /// `bool`.
    fn is_known_no_na(&self) -> bool {
        self.no_na
    }

    /// Returns [`Sortedness::Unknown`].
    ///
    /// # Returns
    /// [`Sortedness::Unknown`].
    fn is_sorted(&self) -> Sortedness {
        Sortedness::Unknown
    }

    /// Returns `RDouble::ONE` or `Err` when `self.getter_err`.
    ///
    /// # Arguments
    /// * `_idx_0` - Zero-based index.
    ///
    /// # Returns
    /// [`RDouble`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `self.getter_err`.
    fn get_f64(&self, _idx_0: u64) -> RookResult<RDouble> {
        if self.getter_err {
            return Err(RookError::Runtime {
                message: "get_f64 err".to_owned(),
                span: None,
            });
        }
        Ok(RDouble::ONE)
    }

    /// Returns `RInteger::ONE` or `Err` when `self.getter_err`.
    ///
    /// # Arguments
    /// * `_idx_0` - Zero-based index.
    ///
    /// # Returns
    /// [`RInteger`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `self.getter_err`.
    fn get_i32(&self, _idx_0: u64) -> RookResult<RInteger> {
        if self.getter_err {
            return Err(RookError::Runtime {
                message: "get_i32 err".to_owned(),
                span: None,
            });
        }
        Ok(RInteger::ONE)
    }

    /// Returns `Some("s")` or `Err` when `self.getter_err`.
    ///
    /// # Arguments
    /// * `_idx_0` - Zero-based index.
    ///
    /// # Returns
    /// `Option<String>`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `self.getter_err`.
    fn get_str(&self, _idx_0: u64) -> RookResult<Option<String>> {
        if self.getter_err {
            return Err(RookError::Runtime {
                message: "get_str err".to_owned(),
                span: None,
            });
        }
        Ok(Some("s".to_owned()))
    }

    /// Returns `self.fast_sum_opt`.
    ///
    /// # Arguments
    /// * `_na_rm` - Ignored.
    ///
    /// # Returns
    /// `Option<RDouble>`.
    fn fast_sum_f64(&self, _na_rm: bool) -> Option<RDouble> {
        self.fast_sum_opt
    }

    /// Returns `None`.
    ///
    /// # Returns
    /// `None`.
    fn fast_min_max_f64(&self) -> Option<(RDouble, RDouble)> {
        None
    }

    /// Exercises `Ok(0)`, `Err`, and `[1.0, NA_real_]` streamed `extract_region_f64` chunks.
    ///
    /// # Arguments
    /// * `start_0` - Zero-based start offset.
    /// * `out` - Destination slice.
    ///
    /// # Returns
    /// Elements written.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `self.extract_mode == 2`.
    fn extract_region_f64(&self, start_0: u64, out: &mut [RDouble]) -> RookResult<usize> {
        if self.extract_mode == 2 {
            return Err(RookError::Runtime {
                message: "extract err".to_owned(),
                span: None,
            });
        }
        if self.extract_mode == 1 || start_0 >= self.count {
            return Ok(0);
        }
        if let Some(s0) = out.first_mut() {
            *s0 = RDouble::ONE;
        }
        if let Some(s1) = out.get_mut(1) {
            *s1 = RDouble::NA;
        }
        Ok(2.min(out.len()))
    }

    /// Returns `self.payload` or `Err`.
    ///
    /// # Returns
    /// [`VecData`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `self.payload` is `None`.
    fn materialize(&self) -> RookResult<VecData> {
        self.payload.clone().ok_or_else(|| RookError::Runtime {
            message: "edge materialize err".to_owned(),
            span: None,
        })
    }

    /// Returns `Err` when `self.serialize_err`, else `Ok(None)`.
    ///
    /// # Returns
    /// `Option<Vec<u8>>`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `self.serialize_err`.
    fn serialize_state(&self) -> RookResult<Option<Vec<u8>>> {
        if self.serialize_err {
            return Err(RookError::Runtime {
                message: "serialize_state err".to_owned(),
                span: None,
            });
        }
        Ok(None)
    }
}

/// `.Call` kernel allocating an `RVal::ExternalPtr` without incrementing `phase9_2`'s shared counter.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`] pointer.
/// * `_argc` - Argument count.
/// * `_argv` - Positional [`RookHandle`] slice pointer.
///
/// # Returns
/// `ExternalPtr` [`RookHandle`].
///
/// # Safety
/// Invoked synchronously via `rook-eval` `.Call` with valid `ctx`.
unsafe extern "C" fn make_plain_extptr_kernel(
    ctx: *mut RookContext,
    _argc: usize,
    _argv: *const RookHandle,
) -> RookHandle {
    // SAFETY: `ctx` is valid for this `.Call` invocation.
    unsafe {
        rook_ffi_make_extptr(
            ctx,
            core::ptr::with_exposed_provenance_mut(0xABCD),
            RookHandle::NULL,
            RookHandle::NULL,
            None,
        )
    }
}

/// `.Call` kernel exercising `handle_type`, `cow_refcount`, `clone_value`, `env_get` on active bindings,
/// `ro_int_ptr` on non-slice integer `AltRep`, stale-handle `is_altrep`/`altrep_class_id`, failing
/// `ro_dbl_ptr` materialization, and `ExternalPtr` tag graph reachability on scope pop.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`] pointer.
/// * `argc` - Argument count (`9`).
/// * `argv` - Handle array (`[alt_lgl, alt_int, alt_dbl, alt_chr, alt_raw, alt_fail, ep, wr, env]`).
///
/// # Returns
/// Escaped parent `ExternalPtr` [`RookHandle`] (`RookHandle::NULL` on any failure).
///
/// # Safety
/// Invoked synchronously via `rook-eval` `.Call` with valid `ctx` and `argv[0..9]`.
unsafe extern "C" fn phase9_ffi_edge_kernel(
    ctx: *mut RookContext,
    argc: usize,
    argv: *const RookHandle,
) -> RookHandle {
    if argc < 9 || argv.is_null() {
        return RookHandle::NULL;
    }
    // SAFETY: `argc >= 9` and `!argv.is_null()`.
    let hs = unsafe { core::slice::from_raw_parts(argv, argc) };
    let h_lgl = hs.first().copied().unwrap_or(RookHandle::NULL);
    let h_int = hs.get(1).copied().unwrap_or(RookHandle::NULL);
    let h_dbl = hs.get(2).copied().unwrap_or(RookHandle::NULL);
    let h_chr = hs.get(3).copied().unwrap_or(RookHandle::NULL);
    let h_raw = hs.get(4).copied().unwrap_or(RookHandle::NULL);
    let h_fail = hs.get(5).copied().unwrap_or(RookHandle::NULL);
    let h_ep = hs.get(6).copied().unwrap_or(RookHandle::NULL);
    let h_wr = hs.get(7).copied().unwrap_or(RookHandle::NULL);
    let h_env = hs.get(8).copied().unwrap_or(RookHandle::NULL);

    // SAFETY: `ctx` and all stack buffers are valid during this `.Call` invocation.
    unsafe {
        let types_ok = rook_ffi_handle_type(ctx.cast_const(), h_lgl) == RookFfiTypeTag::Logical
            && rook_ffi_handle_type(ctx.cast_const(), h_int) == RookFfiTypeTag::Integer
            && rook_ffi_handle_type(ctx.cast_const(), h_dbl) == RookFfiTypeTag::Double
            && rook_ffi_handle_type(ctx.cast_const(), h_chr) == RookFfiTypeTag::Character
            && rook_ffi_handle_type(ctx.cast_const(), h_raw) == RookFfiTypeTag::Other
            && rook_ffi_handle_type(ctx.cast_const(), h_ep) == RookFfiTypeTag::ExternalPtr
            && rook_ffi_handle_type(ctx.cast_const(), h_wr) == RookFfiTypeTag::Other;
        if !types_ok {
            return RookHandle::NULL;
        }

        let rc_ok = rook_ffi_cow_refcount(ctx.cast_const(), h_dbl) >= 1
            && rook_ffi_cow_refcount(ctx.cast_const(), h_ep) >= 1
            && rook_ffi_cow_refcount(ctx.cast_const(), h_wr) == 1;
        if !rc_ok {
            return RookHandle::NULL;
        }

        let sc = rook_ffi_scope_push(ctx);
        let c_alt = rook_ffi_clone_value(ctx, h_dbl);
        let c_ep = rook_ffi_clone_value(ctx, h_ep);
        let c_wr = rook_ffi_clone_value(ctx, h_wr);
        if c_alt.is_null() || c_ep.is_null() || c_wr.is_null() {
            return rook_ffi_scope_pop(ctx, sc, RookHandle::NULL);
        }

        // `ro_int_ptr` on a non-slice `ConstantRep` integer `AltRep` materializes cleanly
        let int_ptr = rook_ffi_ro_int_ptr(ctx, h_int);
        if int_ptr.is_null() || *int_ptr != 7 {
            return rook_ffi_scope_pop(ctx, sc, RookHandle::NULL);
        }

        // `ro_dbl_ptr` on failing `AltRep` exercises `ensure_materialized` error path
        let fail_ptr = rook_ffi_ro_dbl_ptr(ctx, h_fail);
        if !fail_ptr.is_null() {
            return rook_ffi_scope_pop(ctx, sc, RookHandle::NULL);
        }
        rook_ffi_clear_error(ctx);

        // `rook_ffi_env_get` on `ActiveBinding` (both `Ok` and throwing `Err`)
        let ok_key = b"act_ok";
        let err_key = b"act_boom";
        let mut out_ok_h = RookHandle::NULL;
        let mut out_err_h = RookHandle::NULL;
        let st_ok = rook_ffi_env_get(
            ctx,
            h_env,
            ok_key.as_ptr(),
            ok_key.len(),
            false,
            &raw mut out_ok_h,
        );
        let st_err = rook_ffi_env_get(
            ctx,
            h_env,
            err_key.as_ptr(),
            err_key.len(),
            false,
            &raw mut out_err_h,
        );
        if st_ok != RookFfiStatus::Ok || out_ok_h.is_null() || st_err == RookFfiStatus::Ok {
            return rook_ffi_scope_pop(ctx, sc, RookHandle::NULL);
        }
        rook_ffi_clear_error(ctx);

        // Stale non-null handle check on `rook_ffi_is_altrep` and `rook_ffi_altrep_class_id`
        let inner_sc = rook_ffi_scope_push(ctx);
        let ephemeral_h = rook_ffi_clone_value(ctx, h_dbl);
        let _ = rook_ffi_scope_pop(ctx, inner_sc, RookHandle::NULL);
        if rook_ffi_is_altrep(ctx.cast_const(), ephemeral_h)
            || rook_ffi_altrep_class_id(ctx.cast_const(), ephemeral_h) != 0
        {
            return rook_ffi_scope_pop(ctx, sc, RookHandle::NULL);
        }

        // Nested `ExternalPtr` whose `tag` holds a child `ExternalPtr` (`rval_references_extptr(&st.tag)`)
        let child_ep = rook_ffi_make_extptr(
            ctx,
            core::ptr::with_exposed_provenance_mut(0x1111),
            RookHandle::NULL,
            RookHandle::NULL,
            None,
        );
        let parent_ep = rook_ffi_make_extptr(
            ctx,
            core::ptr::with_exposed_provenance_mut(0x2222),
            child_ep,
            RookHandle::NULL,
            None,
        );
        rook_ffi_scope_pop(ctx, sc, parent_ep)
    }
}

/// Exhaustively exercises all remaining Phase 9 branches and edge paths across `rook-eval`.
#[test]
fn phase9_exhaustive_branch_and_edge_coverage() -> RookResult<()> {
    // 1. Direct helper & structural edge checks (`hooks_srcref`, `oop`, `value`, `coerce`, `bundle`)
    ensure(
        extract_binding_sym_arg(Some(&RVal::chr_vec(vec![
            Some("a".to_owned()),
            Some("b".to_owned()),
        ])))
        .is_err()
            && parse_nonneg_u64_len(&RVal::list_with_names(vec![RVal::Null], None)).is_err()
            && parse_nonneg_u64_len(&RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE])).is_err()
            && parse_nonneg_u64_len(&RVal::scalar_dbl(RDouble::from_f64(f64::INFINITY))).is_err()
            && parse_nonneg_u64_len(&RVal::scalar_dbl(RDouble::from_f64(1e20))).is_err()
            && split_source_lines_for_srcfile("").is_empty(),
        "hooks_srcref direct helper error and empty-source branches",
    )?;
    let empty_sp = Span::point(FileId::MIN, BytePos::ZERO);
    let [el1, eb1, _, eb2, _, _, _, _] = compute_srcref_lloc("abc", empty_sp);
    let mid_utf8_sp = Span::try_new(FileId::MIN, BytePos::ZERO, BytePos::new(2))?;
    let [ul1, _, _, _, _, uc2, _, _] = compute_srcref_lloc("€x", mid_utf8_sp);
    ensure(
        el1 == RInteger::ONE
            && eb1 == RInteger::ONE
            && eb2 == RInteger::ONE
            && ul1 == RInteger::ONE
            && uc2 == RInteger::ONE,
        "compute_srcref_lloc empty span and multi-byte interior boundary clamp",
    )?;

    let mut s = RSession::with_in_memory_io(Vec::new());
    s.register_foreign_callable(ForeignCallable::new_handle(
        "make_plain_extptr",
        None,
        make_plain_extptr_kernel,
    ));
    s.register_foreign_callable(ForeignCallable::new_handle(
        "phase9_ffi_edge",
        None,
        phase9_ffi_edge_kernel,
    ));

    // Register custom `AltRep` class via `RSession::register_altrep_class` & `RSession::make_altrep_rval`
    let edge_cid = s.register_altrep_class("edge_cls", "edge_pkg", None)?;
    let mk_edge =
        |sess: &mut RSession, b: EdgeCaseAltRepBacking| sess.make_altrep_rval(edge_cid, Rc::new(b));

    let alt_raw = mk_edge(
        &mut s,
        EdgeCaseAltRepBacking {
            kind: VecElemKind::Raw,
            count: 2,
            no_na: true,
            fast_sum_opt: None,
            extract_mode: 0,
            getter_err: false,
            serialize_err: false,
            payload: Some(VecData::Raw(vec![RRaw::new(3), RRaw::new(4)])),
        },
    )?;
    let alt_cplx = mk_edge(
        &mut s,
        EdgeCaseAltRepBacking {
            kind: VecElemKind::Complex,
            count: 2,
            no_na: true,
            fast_sum_opt: None,
            extract_mode: 0,
            getter_err: false,
            serialize_err: false,
            payload: Some(VecData::Complex(vec![
                RComplex::new(RDouble::ONE, RDouble::ZERO),
                RComplex::new(RDouble::ONE, RDouble::ONE),
            ])),
        },
    )?;
    let alt_list = mk_edge(
        &mut s,
        EdgeCaseAltRepBacking {
            kind: VecElemKind::List,
            count: 1,
            no_na: false,
            fast_sum_opt: None,
            extract_mode: 0,
            getter_err: false,
            serialize_err: false,
            payload: Some(VecData::List(Vec::new())),
        },
    )?;
    let alt_fail_dbl = mk_edge(
        &mut s,
        EdgeCaseAltRepBacking {
            kind: VecElemKind::Double,
            count: 3,
            no_na: false,
            fast_sum_opt: None,
            extract_mode: 0,
            getter_err: false,
            serialize_err: false,
            payload: None,
        },
    )?;
    let alt_fail_raw = mk_edge(
        &mut s,
        EdgeCaseAltRepBacking {
            kind: VecElemKind::Raw,
            count: 1,
            no_na: false,
            fast_sum_opt: None,
            extract_mode: 0,
            getter_err: false,
            serialize_err: false,
            payload: None,
        },
    )?;
    let alt_ser_err = mk_edge(
        &mut s,
        EdgeCaseAltRepBacking {
            kind: VecElemKind::Double,
            count: 2,
            no_na: true,
            fast_sum_opt: None,
            extract_mode: 1,
            getter_err: false,
            serialize_err: true,
            payload: Some(VecData::Double(vec![RDouble::ONE, RDouble::ONE])),
        },
    )?;
    let alt_extract_err = mk_edge(
        &mut s,
        EdgeCaseAltRepBacking {
            kind: VecElemKind::Double,
            count: 4,
            no_na: false,
            fast_sum_opt: None,
            extract_mode: 2,
            getter_err: true,
            serialize_err: false,
            payload: None,
        },
    )?;
    let alt_fast_na = mk_edge(
        &mut s,
        EdgeCaseAltRepBacking {
            kind: VecElemKind::Double,
            count: 2,
            no_na: false,
            fast_sum_opt: Some(RDouble::NA),
            extract_mode: 0,
            getter_err: false,
            serialize_err: false,
            payload: None,
        },
    )?;
    let alt_int_no_fast = mk_edge(
        &mut s,
        EdgeCaseAltRepBacking {
            kind: VecElemKind::Int,
            count: 2,
            no_na: true,
            fast_sum_opt: None,
            extract_mode: 0,
            getter_err: false,
            serialize_err: false,
            payload: Some(VecData::Int(vec![RInteger::ONE, RInteger::ONE])),
        },
    )?;
    let alt_int_get_err = mk_edge(
        &mut s,
        EdgeCaseAltRepBacking {
            kind: VecElemKind::Int,
            count: 2,
            no_na: false,
            fast_sum_opt: None,
            extract_mode: 0,
            getter_err: true,
            serialize_err: false,
            payload: None,
        },
    )?;
    let alt_lgl_get_err = mk_edge(
        &mut s,
        EdgeCaseAltRepBacking {
            kind: VecElemKind::Logical,
            count: 2,
            no_na: false,
            fast_sum_opt: None,
            extract_mode: 0,
            getter_err: true,
            serialize_err: false,
            payload: None,
        },
    )?;
    let alt_chr_get_err = mk_edge(
        &mut s,
        EdgeCaseAltRepBacking {
            kind: VecElemKind::Character,
            count: 2,
            no_na: false,
            fast_sum_opt: None,
            extract_mode: 0,
            getter_err: true,
            serialize_err: false,
            payload: None,
        },
    )?;

    // Test `make_altrep_rval` error paths (unknown class id + 32-bit E0906)
    let unknown_cid = AltRepClassId::from_raw(999).unwrap_or(AltRepClassId::MIN);
    ensure(
        s.make_altrep_rval(
            unknown_cid,
            Rc::new(QuadraticRustAltRep {
                count: 2,
                scale: 1.0,
                serializable: false,
            }),
        )
        .is_err(),
        "unknown AltRepClassId rejected by make_altrep_rval",
    )?;
    s.set_pointer_width(PointerWidth::Bits32);
    ensure(
        s.make_altrep_rval(
            edge_cid,
            Rc::new(QuadraticRustAltRep {
                count: 3_000_000_000,
                scale: 1.0,
                serializable: false,
            }),
        )
        .is_err(),
        "32-bit E0906 enforced by make_altrep_rval",
    )?;
    s.set_pointer_width(PointerWidth::Bits64);

    // `oop.rs` (`ClassSignatureId::classify` and `implicit_unclassed_s3_class`), `coerce.rs` (`rank_of`),
    // `value.rs` (`AltRepBox::eq`, `is_no_na_dbl`, `typeof_str`, `make_atomic_mut`), and `bundle` v1 & v2!
    let alt_lgl_v = s
        .eval_source(FileId::MIN, ".rook_constant_rep(TRUE, 3L)")?
        .value;
    let alt_int_v = s
        .eval_source(FileId::MIN, ".rook_constant_rep(7L, 3L)")?
        .value;
    let alt_int_v2 = s
        .eval_source(FileId::MIN, ".rook_constant_rep(7L, 3L)")?
        .value;
    let alt_int_len4 = s
        .eval_source(FileId::MIN, ".rook_constant_rep(7L, 4L)")?
        .value;
    let alt_dbl_v = s
        .eval_source(FileId::MIN, ".rook_constant_rep(2.5, 3L)")?
        .value;
    let alt_dbl_na = s
        .eval_source(FileId::MIN, ".rook_constant_rep(NA_real_, 3L)")?
        .value;
    let alt_chr_v = s
        .eval_source(FileId::MIN, ".rook_constant_rep('hi', 3L)")?
        .value;
    let ep_v = s
        .eval_source(FileId::MIN, ".Call('make_plain_extptr')")?
        .value;
    let wr_v = s
        .eval_source(FileId::MIN, ".rook_make_weakref(new.env())")?
        .value;

    for sample in [
        &alt_lgl_v, &alt_int_v, &alt_dbl_v, &alt_cplx, &alt_chr_v, &alt_raw, &alt_list, &ep_v,
        &wr_v,
    ] {
        ensure(
            ClassSignatureId::classify(sample).is_some()
                && implicit_unclassed_s3_class(sample).is_some()
                && !s.vm.class_of(sample).is_empty()
                && !sample.typeof_str().is_empty(),
            "ClassSignatureId::classify, implicit_unclassed_s3_class, class_of, typeof_str cover all AltRep/ExtPtr/WeakRef variants",
        )?;
    }
    for ranked in [
        &alt_raw, &alt_lgl_v, &alt_int_v, &alt_dbl_v, &alt_cplx, &alt_chr_v, &alt_list,
    ] {
        ensure(
            rank_of(ranked).is_ok(),
            "rank_of covers all AltRep VecElemKind arms",
        )?;
    }
    ensure(
        alt_int_v == alt_int_v2
            && alt_int_v != alt_int_len4
            && !alt_int_v.is_no_na_dbl()
            && !alt_dbl_na.is_no_na_dbl()
            && alt_dbl_v.is_no_na_dbl(),
        "AltRepBox PartialEq structural equality, length mismatch, and is_no_na_dbl",
    )?;
    if let RVal::AltRep(ref ab_f) = alt_fail_dbl {
        ensure(
            materialize_altrep_to_atomic(ab_f).is_err(),
            "materialize_altrep_to_atomic propagates error",
        )?;
    }
    if let RVal::AltRep(ref ab_ce) = alt_chr_get_err {
        ensure(
            ab_ce.materialize_storage().is_err(),
            "Character AltRep materialize_storage propagates get_str error",
        )?;
    }
    let mut single_owner_alt = s
        .eval_source(FileId::MIN, ".rook_constant_rep(9L, 2L)")?
        .value;
    let mut single_owner_fn = s.eval_source(FileId::MIN, "function(x) x")?.value;
    let mut cow_zero = 0_u64;
    ensure(
        single_owner_alt.attrs_mut(&mut cow_zero).is_ok()
            && single_owner_fn.attrs_mut(&mut cow_zero).is_ok()
            && cow_zero == 0,
        "single-owner AltRep and Closure attrs_mut incur zero COW copies",
    )?;
    let mut fail_clone = alt_fail_dbl.clone();
    let mut cow_cnt = 0_u64;
    ensure(
        fail_clone.make_atomic_mut(&mut cow_cnt).is_err()
            && s.vm.env_attrs_mut(Vm::EMPTY_ENV).is_err()
            && s.vm.env_attrs_mut(999_999).is_err(),
        "make_atomic_mut and env_attrs_mut error paths",
    )?;

    // `AotBundle` v2 (`bundle_plan.rs`) and v1 (`bundle.rs`) with both materializable and failing `AltRep`
    let aot = AotBundle::new(OptLevelTag::O2, vec![alt_int_v, alt_fail_dbl.clone()]);
    let v2_bytes = aot.encode();
    let v1_bytes = aot.encode_v1();
    ensure(
        AotBundle::decode(&v2_bytes).is_ok() && AotBundle::decode(&v1_bytes).is_ok(),
        "AotBundle v1 and v2 encode/decode handle materializable and fallback AltRep values",
    )?;

    // Bind edge values into `.GlobalEnv` for R-level exhaustive testing
    let mut legacy_attrs = RAttrs::default();
    legacy_attrs
        .custom
        .insert(EXTPTR_ATTR_KEY.to_owned(), RVal::scalar_int(RInteger::ONE));
    let legacy_ep = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(Vec::new()),
        legacy_attrs,
    )));
    let bad_env = RVal::Env(999_999);
    let bad_wr = RVal::WeakRef(WeakRefId::from_raw(999_999).unwrap_or(WeakRefId::MIN));

    for (nm, rv) in [
        ("alt_raw", alt_raw),
        ("alt_cplx", alt_cplx),
        ("alt_list", alt_list),
        ("alt_fail_dbl", alt_fail_dbl),
        ("alt_fail_raw", alt_fail_raw),
        ("alt_ser_err", alt_ser_err),
        ("alt_extract_err", alt_extract_err),
        ("alt_fast_na", alt_fast_na),
        ("alt_int_no_fast", alt_int_no_fast),
        ("alt_int_get_err", alt_int_get_err),
        ("alt_lgl_get_err", alt_lgl_get_err),
        ("alt_chr_get_err", alt_chr_get_err),
        ("legacy_ep", legacy_ep),
        ("bad_env", bad_env),
        ("bad_wr", bad_wr),
    ] {
        s.vm.set_var(Vm::GLOBAL_ENV, nm.to_owned(), rv);
    }

    // Corrupt `RdsValue::AltRepState` payload bytes for `unserialize()` (`sys_rds_builtins.rs:2565`)
    let corrupt_altrep_rds = encode_rds(
        &RdsDocument {
            root: RdsValue::AltRepState {
                package_name: "base".to_owned(),
                class_name: "constant_rep".to_owned(),
                state: Vec::new(),
                attrs: RdsAttrs::default(),
            },
            envs: Vec::new(),
        },
        RdsWireFormat::NativeBinary,
        RdsFormatVersion::V3,
        CompressionKind::None,
    );
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "corrupt_altrep_rds".to_owned(),
        RVal::raw_vec(corrupt_altrep_rds),
    );

    let _ = s.eval_source(
        FileId::MIN,
        r#"
        # 2. `arith.rs`: `numeric_rank`, `sum`, `min`, `max` across all `AltRep` types & `NA` / streamed chunks
        cr_lgl_t <- .rook_constant_rep(TRUE, 4L)
        cr_lgl_f <- .rook_constant_rep(FALSE, 4L)
        cr_lgl_na <- .rook_constant_rep(NA, 4L)
        cr_int <- .rook_constant_rep(7L, 4L)
        cr_int_2 <- .rook_constant_rep(2L, 4L)
        cr_int_na <- .rook_constant_rep(NA_integer_, 4L)
        cr_dbl_2 <- .rook_constant_rep(2.0, 4L)
        cr_dbl_5 <- .rook_constant_rep(5.0, 4L)
        cr_dbl_1 <- .rook_constant_rep(1.0, 4L)
        cr_chr <- .rook_constant_rep("ab", 4L)

        stopifnot(
            identical(1L + cr_lgl_t, c(2L, 2L, 2L, 2L)),
            identical(1L + cr_int, c(8L, 8L, 8L, 8L)),
            length(1L + alt_cplx) == 2L,
            sum(cr_int) == 28L,
            is.na(sum(cr_int_na)),
            sum(alt_int_no_fast) == 2L,
            is.na(sum(alt_fast_na, na.rm = FALSE)),
            sum(alt_fast_na, na.rm = TRUE) == 0.0,
            sum(alt_ser_err) == 0.0,
            is.na(sum(alt_fail_dbl, na.rm = FALSE)),
            sum(alt_fail_dbl, na.rm = TRUE) == 2.0,
            min(cr_int, cr_int_2) == 2L,
            max(cr_int_2, cr_int) == 7L,
            min(alt_int_no_fast) == 1L,
            max(cr_dbl_2, cr_dbl_5, cr_dbl_1) == 5.0,
            min(cr_dbl_5, cr_dbl_2, .rook_constant_rep(9.0, 2L)) == 2.0
        )

        # 3. `base_utils.rs` (`rle`), `relational.rs` (`table`, `as.table`), `dataframe.rs` (`print`, `duplicated`)
        rle_res <- rle(cr_int)
        tbl_res <- table(cr_int)
        astbl_res <- as.table(cr_int)
        df_ok <- data.frame(a = 1:3)
        df_ok$b <- .rook_constant_rep(2.5, 3L)
        df_fail <- data.frame(a = 1:3)
        df_fail$b <- alt_fail_dbl
        print(df_ok)
        print(df_fail)
        stopifnot(
            rle_res$lengths == 4L,
            length(tbl_res) == 1L,
            length(astbl_res) == 4L,
            identical(duplicated(df_ok), c(FALSE, FALSE, FALSE)),
            identical(duplicated(df_fail), c(FALSE, FALSE, FALSE))
        )

        # 4. `coerce.rs`, `builtins.rs`, `builtins_ext.rs`, `format.rs`, `value.rs` COW
        stopifnot(
            identical(as.raw(.rook_constant_rep(3L, 2L)), as.raw(c(3L, 3L))),
            identical(as.logical(cr_int), c(TRUE, TRUE, TRUE, TRUE)),
            identical(as.integer(cr_dbl_2), c(2L, 2L, 2L, 2L)),
            identical(as.character(cr_int), c("7", "7", "7", "7")),
            length(as.list(cr_int)) == 4L,
            identical(is.na(cr_int), c(FALSE, FALSE, FALSE, FALSE)),
            identical(is.na(cr_int_na), c(TRUE, TRUE, TRUE, TRUE)),
            identical(is.finite(cr_dbl_2), c(TRUE, TRUE, TRUE, TRUE))
        )

        # `as.double` auto-DeferredCoerce on >= 1024 eager integer vector & attributed fallback
        eager_iv <- c(1:1050, 9L)
        dc_auto <- as.double(eager_iv)
        attr_iv <- eager_iv
        attr(attr_iv, "tag") <- 1L
        dc_non_auto <- as.double(attr_iv)
        as.character.my_s3_c <- function(x, ...) "custom_s3_chr"
        stopifnot(
            .rook_is_altrep(dc_auto),
            !.rook_is_altrep(dc_non_auto),
            as.character(structure(1L, class = "my_s3_c")) == "custom_s3_chr",
            identical(as.character(1:3), c("1", "2", "3")),
            identical(.rook_deferred_coerce(1:5)[2L], "2")
        )

        # `colon`, `seq_len`, `rep`, `integer(c(1.0, 2.0))`, `unclass(env)`, `print.externalptr`
        long_int_colon <- (-2000000000L):(2000000000L)
        long_dbl_colon <- (-2000000000.0):(2000000000.0)
        high_dbl_colon <- (3000000000.0):(3000000002.0)
        high_long_colon <- (3000000000.0):(3010000000.0)
        med_seq_len <- seq_len(10000000.0)
        med_int_seq_len <- seq_len(1000000000L)
        bool_seq_len <- seq_len(TRUE)
        short_seq_len <- seq_len(5.0)
        multi_seq_len <- seq_len(c(2.0, 9.0))
        rep_lo_big <- rep(1L, length.out = 2000L)
        rep_lo_small <- rep(1L, length.out = 5L)
        rep_each_times <- rep(1L, each = 50L, times = 30L)
        rep_each_only <- rep(1L, each = 2000L)
        rep_small_et <- rep(1L, each = 2L, times = 3L)
        vec_multi_len <- integer(c(3.0, 9.0))
        stopifnot(
            length(long_int_colon) == 4000000001.0,
            length(long_dbl_colon) == 4000000001.0,
            length(high_dbl_colon) == 3L,
            length(high_long_colon) == 10000001L,
            typeof(med_seq_len) == "integer",
            length(med_int_seq_len) == 1000000000L,
            identical(bool_seq_len, 1L),
            length(short_seq_len) == 5L,
            length(multi_seq_len) == 2L,
            length(rep_lo_big) == 2000L,
            length(rep_lo_small) == 5L,
            .rook_is_altrep(rep_each_times),
            .rook_is_altrep(rep_each_only),
            length(rep_small_et) == 6L,
            length(vec_multi_len) == 3L
        )

        # `format.rs` (`print` & `deparse` on small/large/failing `AltRep` and `WeakRef`) + `COW` `attrs_mut`
        big_cr <- .rook_constant_rep(1L, 300L)
        print(big_cr)
        print(alt_fail_dbl)
        ep_p <- .Call("make_plain_extptr")
        print.externalptr(ep_p)
        wr_p <- .rook_make_weakref(new.env())
        stopifnot(
            nchar(do.call(deparse, list(cr_int))) > 0L,
            grepl("altrep:integer:300", do.call(deparse, list(big_cr))),
            grepl("altrep:double:3", do.call(deparse, list(alt_fail_dbl))),
            grepl("weakref", do.call(deparse, list(wr_p)))
        )

        # Uniquely-owned vs shared (`Rc::strong_count > 1`) `AltRep` and `Closure` attribute mutation
        uniq_alt <- .rook_constant_rep(1L, 3L)
        attr(uniq_alt, "u") <- 1L
        sh_alt1 <- .rook_constant_rep(2L, 3L)
        sh_alt2 <- sh_alt1
        attr(sh_alt1, "s") <- 2L
        uniq_fn <- function(x) x
        attr(uniq_fn, "u") <- 1L
        sh_fn1 <- function(x) x + 1L
        sh_fn2 <- sh_fn1
        attr(sh_fn1, "s") <- 2L
        stopifnot(is.null(attr(sh_alt2, "s")), is.null(attr(sh_fn2, "s")))

        # Materialize `Character`, `Logical`, `Int` `AltRep` via COW `[<-`
        m_chr <- cr_chr; m_chr[1L] <- "z"
        m_lgl <- cr_lgl_t; m_lgl[1L] <- FALSE
        m_int <- cr_int; m_int[1L] <- 99L
        stopifnot(m_chr[1L] == "z", !m_lgl[1L], m_int[1L] == 99L)

        # 5. `subset.rs`: `double` `AltRep` index, 2D/3D `AltRep`, positive gather & fallbacks, `[[`
        base3 <- c(10L, 20L, 30L)
        stopifnot(
            identical(base3[.rook_constant_rep(2.0, 2L)], c(20L, 20L)),
            identical(base3[.rook_constant_rep(NA_real_, 2L)], c(NA_integer_, NA_integer_)),
            identical(base3[.rook_constant_rep(Inf, 1L)], NA_integer_),
            identical(base3[.rook_constant_rep(2L, 2L)], c(20L, 20L)),
            identical(cr_int[c(0L, NA_integer_, 1L, 99L)], c(NA_integer_, 7L, NA_integer_)),
            identical(cr_dbl_2[c(0L, NA_integer_, 1L, 99L)], c(NA_real_, 2.0, NA_real_)),
            identical(cr_lgl_t[c(0L, NA_integer_, 1L, 99L)], c(NA, TRUE, NA)),
            identical(cr_lgl_f[1L], FALSE),
            is.na(cr_lgl_na[1L]),
            identical(cr_chr[c(0L, NA_integer_, 1L, 99L)], c(NA_character_, "ab", NA_character_)),
            identical(alt_raw[1L], as.raw(3L)),
            identical(cr_int[-1L], c(7L, 7L, 7L)),
            cr_int[[1L]] == 7L,
            cr_lgl_t[[1L]],
            !cr_lgl_f[[1L]],
            is.na(cr_lgl_na[[1L]]),
            identical(alt_raw[[1L]], as.raw(3L)),
            c(99L)[[-5L]] == 99L
        )
        big_base <- .rook_constant_rep(4.0, 70000L)
        stopifnot(length(big_base[1:70000]) == 70000L)
        named_alt <- .rook_constant_rep(5L, 2L)
        names(named_alt) <- c("x", "y")
        stopifnot(named_alt["y"] == 5L, named_alt[1L] == 5L)

        mat_alt <- .rook_constant_rep(3.0, 6L)
        dim(mat_alt) <- c(2L, 3L)
        arr_alt <- .rook_constant_rep(4.0, 8L)
        dim(arr_alt) <- c(2L, 2L, 2L)
        stopifnot(
            mat_alt[1L, 2L] == 3.0,
            mat_alt[cbind(1L, 2L)] == 3.0,
            mat_alt[[1L, 2L]] == 3.0,
            arr_alt[1L, 1L, 1L] == 4.0
        )

        # 6. `ffi_eval.rs`: `.Call("phase9_ffi_edge", ...)`
        env_ffi <- new.env(parent = emptyenv())
        makeActiveBinding("act_ok", function() 123L, env_ffi)
        makeActiveBinding("act_boom", function() stop("ffi_act_err"), env_ffi)
        ep_res <- .Call(
            "phase9_ffi_edge",
            cr_lgl_t,
            cr_int,
            cr_dbl_2,
            cr_chr,
            alt_raw,
            alt_fail_dbl,
            ep_p,
            wr_p,
            env_ffi
        )
        stopifnot(typeof(ep_res) == "externalptr")

        # 7. `hooks_srcref.rs`, `io_builtins.rs`, `sys_rds_builtins.rs`, `vm.rs`
        e_sub <- new.env(parent = baseenv())
        e_sub$present <- 10L
        attr(e_sub, "eat") <- 99L
        class(e_sub) <- "my_e"
        e_sub <- unclass(e_sub)
        let_b <- unclass(emptyenv())
        attr(e_sub, "eat") <- NULL
        stopifnot(is.null(e_sub[["missing_k"]]), !is.object(e_sub), is.environment(let_b))

        # Active binding lock/unlock/replace & callable lookup (`act_fn(5L)` and non-callable skip `c(1L, 2L)`)
        makeActiveBinding("ab_lk", function() 1L, e_sub)
        lockBinding("ab_lk", e_sub)
        unlockBinding("ab_lk", e_sub)
        makeActiveBinding("ab_lk", function() 2L, e_sub)
        makeActiveBinding("act_fn", function() function(z) z + 10L, e_sub)
        makeActiveBinding("c", function() 42L, e_sub)
        makeActiveBinding("act_set_err", function(v) if (missing(v)) 1L else stop("set_boom"), e_sub)
        lock_tmp <- new.env(parent = emptyenv())
        lockEnvironment(lock_tmp)
        stopifnot(
            environmentIsLocked(lock_tmp),
            bindingIsLocked("rnorm", asNamespace("stats")),
            evalq(act_fn(5L), e_sub) == 15L,
            identical(evalq(c(1L, 2L), e_sub), c(1L, 2L)),
            is.function(eval(call("function", pairlist(), 1L, NULL)))
        )

        # Serialize/unserialize environment with active binding & env_attrs, plus `bad_env` fallback
        attr(e_sub, "meta") <- "saved_env_attr"
        raw_env_rds <- serialize(e_sub, NULL)
        restored_e <- unserialize(raw_env_rds)
        raw_bad_env_rds <- serialize(bad_env, NULL)
        stopifnot(restored_e$ab_lk == 2L, attr(restored_e, "meta") == "saved_env_attr", length(raw_bad_env_rds) > 0L)

        # Ephemeron WeakRef when key IS LIVE (`propagated_weakrefs` fixed-point!), `ExternalPtr` key (live & dying),
        # `WeakRef` without finalizer, duplicate `ExternalPtr` references, and `CallFrame` with `srcref` during `gc()`!
        live_k <- new.env(parent = emptyenv())
        ephem_only <- new.env(parent = emptyenv())
        ephem_only$marker <- 777L
        wr_ephem_live <- .rook_make_weakref(live_k, ephem_only)
        wr_live_null <- .rook_make_weakref(live_k, NULL)
        rm("ephem_only")

        ep_wk <- .Call("make_plain_extptr")
        attr(ep_wk, "ep_tag") <- "alive_then_dead"
        ep_dup_list <- list(ep_wk, ep_wk)
        ep_fin_seen <- ""
        wr_ep <- .rook_make_weakref(ep_wk, 123L, function(p) { ep_fin_seen <<- attr(p, "ep_tag") }, FALSE)
        dead_nofin <- new.env(parent = emptyenv())
        wr_nofin <- .rook_make_weakref(dead_nofin, 1L, NULL, FALSE)
        rm("dead_nofin")

        options(keep.source = TRUE)
        live_fin_env <- new.env(parent = emptyenv())
        live_fin_ep <- .Call("make_plain_extptr")
        reg.finalizer(live_fin_env, function(e) NULL)
        reg.finalizer(live_fin_ep, function(p) NULL)
        eval(parse(text = "(function(...) do.call(gc, list()))(1L)", keep.source = TRUE))
        def_alt_fn <- function(first_arg, second_arg) first_arg
        stopifnot(
            length(def_alt_fn(cr_int)) == 4L,
            .rook_weakref_value(wr_ephem_live)$marker == 777L,
            is.null(.rook_weakref_value(wr_live_null)),
            .rook_weakref_value(wr_ep) == 123L,
            is.null(.rook_weakref_key(wr_nofin))
        )
        rm("ep_wk", "ep_dup_list")
        gc()
        gc()
        stopifnot(ep_fin_seen == "alive_then_dead", is.null(.rook_weakref_key(wr_ep)))

        # `srcref` / `parse` / `source` edge paths (`(a <- 1)`, `x[1, ]`, `deparse(function 3-arg)`, `n = 2L`, VFS fallback, UTF-8 clamp)
        p_sub <- parse(text = "(a_par <- 1L)\nm_tmp <- matrix(1:4, 2L, 2L)\nm_tmp[1L, ]\nfn_3 <- function(x = 1L) x", n = 4L, keep.source = TRUE)
        p_trunc <- parse(text = "1L\n2L\n3L", n = 2L, keep.source = TRUE, srcfile = srcfilecopy("ov.R", "1L\n2L\n3L"))
        p_nonenv_sf <- parse(text = "1L", keep.source = TRUE, srcfile = 42L)
        con_src <- textConnection("src_con_v <- 55L")
        source(con_src, keep.source = TRUE)
        close(con_src)
        stopifnot(
            grepl("function", do.call(deparse, list(p_sub[[4L]]))),
            length(p_trunc) == 2L,
            length(p_nonenv_sf) == 1L,
            src_con_v == 55L
        )

        # Closure without outer `srcref` attribute whose body block carries `wholeSrcref` or call `srcref`
        fn_body_only_sr <- eval(parse(text = "function(z) {\n  z + 1L\n}", keep.source = TRUE)[[1L]])
        attr(fn_body_only_sr, "srcref") <- NULL
        fn_call_body_sr <- eval(parse(text = "function(z) z + 1L", keep.source = TRUE)[[1L]])
        attr(fn_call_body_sr, "srcref") <- NULL
        stopifnot(
            !is.null(getSrcref(fn_body_only_sr)),
            !is.null(getSrcref(fn_call_body_sr)),
            is.null(getSrcref(parse(text = "1L", keep.source = FALSE))),
            is.null(getSrcref(list(1L)))
        )

        # `srcfile` empty `lines` re-read from VFS (existing vs missing file), `NA` line printing, and UTF-8 mid-byte `srcref`
        sf_na <- srcfilecopy("na.R", c("ok", NA_character_), NULL, FALSE)
        stopifnot(length(getSrcLines(sf_na, -1L, 0L)) == 0L)
        sr_na <- srcref(sf_na, c(1L, 1L, 2L, 2L, 1L, 2L))
        print(sr_na)
        print.srcfile(42L)

        sf_utf <- srcfilecopy("utf.R", "αβγ")
        sr_mid <- srcref(sf_utf, c(1L, 2L, 1L, 3L, 1L, 2L))
        sr_no_sf <- structure(1:8, class = "srcref")
        sr_bad_ord <- structure(c(5L, 1L, 2L, 1L, 1L, 1L, 5L, 2L), srcfile = sf_utf, class = "srcref")
        sr_zero_ln <- structure(c(0L, 1L, 1L, 1L, 1L, 1L, 0L, 1L), srcfile = sf_utf, class = "srcref")
        stopifnot(
            length(as.character(sr_mid)) == 1L,
            length(as.character.srcref(new.env())) == 0L,
            length(as.character(sr_no_sf)) == 0L,
            length(getSrcFilename(sr_no_sf)) == 0L,
            length(as.character(sr_bad_ord)) == 0L,
            length(as.character(sr_zero_ln)) == 0L
        )
        "#,
    )?;

    // VFS `read_srcfile_lines` fallback when `sf$lines` is cleared (`character(0)`)
    s.vm.io_host
        .vfs
        .write_file("/vfs_fallback.R", b"v1 <- 1\nv2 <- 2\n", false)?;
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        sf_vfs_ok <- srcfilecopy("/vfs_fallback.R", character(0L), NULL, TRUE)
        sf_vfs_miss <- srcfilecopy("/no_such_vfs.R", character(0L), NULL, TRUE)
        stopifnot(
            identical(getSrcLines(sf_vfs_ok, 1L, 2L), c("v1 <- 1", "v2 <- 2")),
            length(getSrcLines(sf_vfs_miss, 1L, 1L)) == 0L
        )
        "#,
    )?;

    // Automatic GC threshold (`maybe_collect_garbage_with_flow`) on `Err` unwind AND `Ok` return with pending finalizers!
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        auto_gc_hits <- 0L
        bump_auto_gc <- function(e) { auto_gc_hits <<- auto_gc_hits + 1L }
        arm_dying_fin <- function() {
            d <- new.env(parent = emptyenv())
            reg.finalizer(d, bump_auto_gc)
            rm("d")
            NULL
        }
        arm_dying_fin()
        "#,
    )?;
    s.vm.next_gc_threshold = 1;
    ensure(
        s.eval_source(FileId::MIN, "(function(...) stop('unwind_at_gc'))()")
            .is_err(),
        "closure error unwind with next_gc_threshold=1 queues pending finalizer without draining on Err",
    )?;
    // Now `self.pending_finalizers` is non-empty! Running `collect_garbage` marks `self.pending_finalizers` roots (`vm.rs:4558-4559`)!
    s.vm.collect_garbage(&[]);
    let _ = s.eval_source(FileId::MIN, "arm_dying_fin()")?;
    s.vm.next_gc_threshold = 1;
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        ret_alt <- (function(...) {
            a <- .rook_constant_rep(1L, 3L)
            attr(a, "ca") <- 1L
            a
        })()
        stopifnot(auto_gc_hits >= 2L)
        "#,
    )?;

    // Throwing finalizer propagated by `gc()` AND by `RSession::eval_source` (`lib.rs:178`)
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        d_throw1 <- new.env(parent = emptyenv())
        reg.finalizer(d_throw1, function(e) stop("gc_fin_boom"))
        rm("d_throw1")
        "#,
    )?;
    ensure(
        s.eval_source(FileId::MIN, "gc()").is_err(),
        "throwing finalizer propagates through gc()",
    )?;
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        d_throw2 <- new.env(parent = emptyenv())
        reg.finalizer(d_throw2, function(e) stop("top_fin_boom"))
        rm("d_throw2")
        "#,
    )?;
    s.vm.collect_garbage(&[]);
    ensure(
        s.eval_source(FileId::MIN, "1L").is_err(),
        "throwing pending finalizer propagates at top of RSession::eval_source",
    )?;

    // Persistent `refhook` attribute failure during `unserialize` of environment `def.attrs` (`sys_rds_builtins.rs:2297`)
    let rds_env_hook_attr = s
        .eval_source(
            FileId::MIN,
            r#"
            eh <- new.env(parent = emptyenv())
            hk_target <- new.env(parent = emptyenv())
            attr(eh, "hk") <- hk_target
            serialize(eh, NULL, refhook = function(e) if (identical(e, hk_target)) "hk_key" else NULL)
            "#,
        )?
        .value;
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "rds_env_hook_attr".to_owned(),
        rds_env_hook_attr,
    );

    // Exhaustive error-branch matrix across all 19 files (`keep.source = TRUE` is active, so `"1 +"` hits `lib.rs:168`!)
    s.vm.io_host.vfs.write_file("/bad_src.R", b"1 +", false)?;
    for err_expr in [
        "1 +",
        "1L + cr_chr",
        "1L + alt_list",
        "sum(alt_extract_err)",
        "rle(alt_fail_dbl)",
        "table(alt_fail_dbl)",
        "as.table(alt_fail_dbl)",
        "e_sub[[1L]]",
        "e_sub[[c('a', 'b')]]",
        "e_sub[['']]",
        "env_ffi[['act_boom']]",
        "e_sub[[1L]] <- 1L",
        "e_sub[[c('a', 'b')]] <- 1L",
        "e_sub[['']] <- 1L",
        "e_sub[[stop('k_err')]] <- 1L",
        "e_sub$act_set_err <- 5L",
        "(function() { makeActiveBinding('ab_throw', function() stop('lk_err'), environment()); ab_throw() })()",
        "is.na(alt_fail_dbl)",
        "is.finite(alt_fail_dbl)",
        "as.raw(alt_fail_dbl)",
        "as.logical(alt_fail_dbl)",
        "as.integer(alt_fail_dbl)",
        "as.double(alt_fail_dbl)",
        "as.character(alt_fail_dbl)",
        "as.list(alt_fail_dbl)",
        "integer(-1.0)",
        "raw(5000000.0)",
        "seq_len(-1.0)",
        "rep(1L, times = c(1L, 2L))",
        "`class<-`(emptyenv(), 'x')",
        "`attr<-`(emptyenv(), 'k', 1L)",
        ".C(ep_p, legacy_ep)",
        "base3[.rook_constant_rep(1.0, 5000000)]",
        "base3[alt_fail_dbl]",
        "cr_int[new.env()]",
        "{ mf <- alt_fail_dbl; dim(mf) <- c(1L, 3L); mf[1L, 1L] }",
        "{ mf2 <- alt_fail_dbl; dim(mf2) <- c(1L, 3L); mf2[cbind(1L, 1L)] }",
        "{ af <- alt_fail_dbl; dim(af) <- c(1L, 1L, 3L); af[1L, 1L, 1L] }",
        "alt_fail_dbl[-1L]",
        "alt_int_get_err[1L]",
        "alt_extract_err[1L]",
        "alt_lgl_get_err[1L]",
        "alt_chr_get_err[1L]",
        "alt_int_get_err[[1L]]",
        "alt_extract_err[[1L]]",
        "alt_chr_get_err[[1L]]",
        "alt_lgl_get_err[[1L]]",
        "alt_fail_raw[[1L]]",
        "c(10L, 20L)[[-5L]]",
        "c(10L, 20L, 30L)[[-1L]]",
        "serialize(alt_ser_err, NULL)",
        "serialize(alt_fail_dbl, NULL)",
        "{ eb <- new.env(); attr(eb, 'bad') <- alt_fail_dbl; serialize(eb, NULL) }",
        "{ eb2 <- new.env(); makeActiveBinding('b', function() stop('s_err'), eb2); serialize(eb2, NULL) }",
        "{ eb3 <- new.env(); makeActiveBinding('b', function() alt_fail_dbl, eb3); serialize(eb3, NULL) }",
        "unserialize(rds_env_hook_attr)",
        "unserialize(corrupt_altrep_rds)",
        "makeActiveBinding(123L, function() 1L)",
        "makeActiveBinding('x', function() 1L, 123L)",
        "makeActiveBinding('pi', function() 1L, asNamespace('stats'))",
        "makeActiveBinding('x', function() 1L, bad_env)",
        "{ e_la <- new.env(); makeActiveBinding('a', function() 1L, e_la); lockBinding('a', e_la); makeActiveBinding('a', function() 2L, e_la) }",
        "bindingIsActive(123L, e_sub)",
        "bindingIsActive('x', 123L)",
        "bindingIsActive('x', bad_env)",
        "lockEnvironment(123L)",
        "lockEnvironment(e_sub, bindings = 'bad')",
        "lockEnvironment(bad_env)",
        "environmentIsLocked(123L)",
        "environmentIsLocked(bad_env)",
        "lockBinding(123L, e_sub)",
        "lockBinding('x', 123L)",
        "lockBinding('x', bad_env)",
        "unlockBinding('rnorm', asNamespace('stats'))",
        "bindingIsLocked(123L, e_sub)",
        "bindingIsLocked('x', 123L)",
        "bindingIsLocked('x', bad_env)",
        "reg.finalizer(e_sub, function(e) NULL, onexit = 'bad')",
        "reg.finalizer(bad_env, function(e) NULL)",
        "gc(verbose = 'bad')",
        "gc(FALSE, 'bad')",
        "gc(FALSE, FALSE, 'bad')",
        ".rook_make_weakref(e_sub, NULL, NULL, 'bad')",
        ".rook_weakref_key(bad_wr)",
        ".rook_constant_rep(1.0, -1L)",
        "srcfile(new.env())",
        "srcfilecopy(new.env(), 'a')",
        "srcfilecopy(NA_character_, 'a')",
        "srcfilecopy('f.R', new.env())",
        "srcfilecopy('f.R', 'a', NULL, 'bad')",
        "srcref(42L, 1:6)",
        "srcref(sf_na, new.env())",
        "getSrcFilename(fn_body_only_sr, full.names = 'bad')",
        "getSrcLocation(fn_body_only_sr, 'line', first = 'bad')",
        "{ bad_sr_obj <- 1L; attr(bad_sr_obj, 'srcref') <- new.env(); getSrcLocation(bad_sr_obj) }",
        "lengths(list(1L), use.names = 'bad')",
        "source('/pkg/no_file.R', keep.source = 'bad')",
        "source(NA_character_)",
        "source('/bad_src.R', keep.source = TRUE)",
        "parse(text = '1', keep.source = 'bad')",
        "parse(text = '1 +', keep.source = TRUE)",
    ] {
        ensure(
            s.eval_source(FileId::MIN, err_expr).is_err(),
            &format!("expected error for edge expression: {err_expr}"),
        )?;
    }

    // 32-bit `PointerWidth::Bits32` `E0906` checks on remaining long-vector constructors & coercions
    s.set_pointer_width(PointerWidth::Bits32);
    for bits32_expr in [
        "(-2000000000L):(2000000000L)",
        "(-2000000000.0):(2000000000.0)",
        "(3000000000.0):(6000000000.0)",
        "as.character(1L:500000000L)",
        ".rook_constant_rep(1.0, 3000000000)",
        ".rook_deferred_coerce(1L:500000000L, 'double')",
    ] {
        ensure(
            matches!(
                s.eval_source(FileId::MIN, bits32_expr),
                Err(RookError::WasmMemoryLimitExceeded { .. })
            ),
            &format!("expected E0906 WasmMemoryLimitExceeded on Bits32 for: {bits32_expr}"),
        )?;
    }
    Ok(())
}
