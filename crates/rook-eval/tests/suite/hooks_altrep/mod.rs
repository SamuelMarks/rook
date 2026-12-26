// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Consolidated Phase 9 (`9.1`, `9.2`, `9.3`) `AltRep` protocol, active/locked bindings, ephemeron
//! `WeakRef`s, `ExternalPtr` finalizers, `srcref`/`srcfile` provenance, and 64-bit long-vector suite.

/// Built-in, custom Rust, and C23 foreign `AltRep` protocol, `.Call` borrowing, and `RDS` v3 tests.
mod altrep_eval_rds;
/// Active bindings, environment/binding locks, ephemeron `WeakRef`s, and `reg.finalizer` tests.
mod bindings_weakref_finalizers;
/// `srcref`/`srcfile` provenance, 64-bit long vectors, 32-bit `E0906` guards, and edge-branch tests.
mod srcref_longvec_edges;

use core::ffi::c_void;
use rook_core::{FileId, RDouble, RInteger};
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_rt::{
    AltRepBacking, CompactSeqDesc, RookAltRepClassDef, RookContext, RookFfiStatus, RookFfiTypeTag,
    RookHandle, Sortedness, VecData, VecElemKind, rook_ffi_altrep_class_id, rook_ffi_clear_error,
    rook_ffi_clone_value, rook_ffi_cow_refcount, rook_ffi_env_get, rook_ffi_handle_type,
    rook_ffi_is_altrep, rook_ffi_make_altrep, rook_ffi_make_extptr, rook_ffi_register_altrep_class,
    rook_ffi_ro_dbl_ptr, rook_ffi_ro_int_ptr, rook_ffi_rw_dbl_ptr, rook_ffi_scope_pop,
    rook_ffi_scope_push, u64_to_f64_lossless_hi_lo,
};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Tracks deterministic C finalizer invocations on C23 `AltRep` objects in `phase9_1`.
pub(super) static C_ALTREP_FIN_CALLS: AtomicUsize = AtomicUsize::new(0);

/// Tracks deterministic C finalizer invocations on `ExternalPtr` objects in `phase9_2`.
pub(super) static C_EXTPTR_FIN_CALLS: AtomicUsize = AtomicUsize::new(0);

/// Asserts that every R expression in `exprs` produces an error in `s`.
///
/// # Arguments
/// * `s` - Active [`RSession`] in which each expression is evaluated.
/// * `exprs` - Slice of R expressions expected to fail.
///
/// # Returns
/// `Ok(())` when every expression returns `Err(_)`.
///
/// # Errors
/// Propagates an error naming the first expression that unexpectedly succeeded.
pub(super) fn assert_session_errs(s: &mut RSession, exprs: &[&str]) -> RookResult<()> {
    for &expr in exprs {
        ensure(
            s.eval_source(FileId::MIN, expr).is_err(),
            &format!("expected error for edge expression: {expr}"),
        )?;
    }
    Ok(())
}

/// C finalizer callback incrementing [`C_ALTREP_FIN_CALLS`].
///
/// # Arguments
/// * `_ptr` - Opaque foreign pointer.
///
/// # Safety
/// Atomic counter increment only.
pub(super) unsafe extern "C" fn bump_altrep_c_finalizer(_ptr: *mut c_void) {
    let _ = C_ALTREP_FIN_CALLS.fetch_add(1, Ordering::Relaxed);
}

/// C finalizer callback incrementing [`C_EXTPTR_FIN_CALLS`].
///
/// # Arguments
/// * `_ptr` - Opaque foreign pointer.
///
/// # Safety
/// Atomic counter increment only.
pub(super) unsafe extern "C" fn bump_extptr_c_finalizer(_ptr: *mut c_void) {
    let _ = C_EXTPTR_FIN_CALLS.fetch_add(1, Ordering::Relaxed);
}

/// Custom Rust embedder [`AltRepBacking`] testing `register_altrep_class`, `RDS` custom state
/// round-trip, and streamed `extract_region_f64` reductions (`fast_sum_f64` returning `None`).
#[derive(Debug)]
pub(super) struct QuadraticRustAltRep {
    /// Logical element count.
    pub(super) count: u64,
    /// Scale factor `a` in `a * (idx_0 + 1)^2`.
    pub(super) scale: f64,
    /// Whether `serialize_state` emits compact bytes (`true`) or falls back to `None` (`false`).
    pub(super) serializable: bool,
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

    /// Returns [`Sortedness::Increasing`] when `self.scale >= 0.0`, else [`Sortedness::Decreasing`].
    ///
    /// # Returns
    /// [`Sortedness`] monotonicity flag.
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
    /// Truncated [`RInteger`].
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
    /// `Some(String)` decimal representation.
    ///
    /// # Errors
    /// Propagates OOB errors.
    fn get_str(&self, idx_0: u64) -> RookResult<Option<String>> {
        Ok(Some(format!("{}", self.get_f64(idx_0)?.to_f64())))
    }

    /// Returns `None` so `sum()` exercises the 512-element streamed `extract_region_f64` path.
    ///
    /// # Arguments
    /// * `_na_rm` - Ignored `na.rm` flag.
    ///
    /// # Returns
    /// `None`.
    fn fast_sum_f64(&self, _na_rm: bool) -> Option<RDouble> {
        None
    }

    /// Returns `None` so `min()`/`max()` exercise the streamed `extract_region_f64` path.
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
    /// Number of written elements.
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
    /// [`VecData::Double`] payload.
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
    /// `Ok(Some(Vec<u8>))` or `Ok(None)`.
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
pub(super) fn deser_quadratic(bytes: &[u8]) -> RookResult<Rc<dyn AltRepBacking>> {
    if bytes.len() != 16 {
        return Err(RookError::Runtime {
            message: "corrupt QuadraticRustAltRep state".to_owned(),
            span: None,
        });
    }
    let mut count_bytes = [0_u8; 8];
    count_bytes.copy_from_slice(bytes.get(0..8).unwrap_or(&[0; 8]));
    let mut scale_bytes = [0_u8; 8];
    scale_bytes.copy_from_slice(bytes.get(8..16).unwrap_or(&[0; 8]));
    Ok(Rc::new(QuadraticRustAltRep {
        count: u64::from_le_bytes(count_bytes),
        scale: f64::from_bits(u64::from_le_bytes(scale_bytes)),
        serializable: true,
    }))
}

/// Mock [`AltRepBacking`] testing `Complex`, `Raw`, and `List` arms of `AltRepBox::materialize_storage`.
#[derive(Debug)]
pub(super) struct SyntheticVecDataBacking {
    /// Element kind.
    pub(super) kind: VecElemKind,
    /// Materialized `VecData` payload (or `None` to fail `materialize()`).
    pub(super) payload: Option<VecData>,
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
    /// Cloned [`VecData`].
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

/// Configurable [`AltRepBacking`] exercising streamed `extract_region_f64` edge cases (`Ok(0)`,
/// `Err`, `NA` chunks), `fast_sum_f64` `Some(NA)`, getter errors, and `serialize_state` errors.
#[derive(Debug, Clone)]
pub(super) struct EdgeCaseAltRepBacking {
    /// Element kind.
    pub(super) kind: VecElemKind,
    /// Logical element length.
    pub(super) count: u64,
    /// `is_known_no_na()` flag.
    pub(super) no_na: bool,
    /// Optional `fast_sum_f64` override.
    pub(super) fast_sum_opt: Option<RDouble>,
    /// Streamed `extract_region_f64` mode (`0` = `[1.0, NA]`, `1` = `Ok(0)`, `2` = `Err`).
    pub(super) extract_mode: u8,
    /// Whether `get_f64` / `get_i32` / `get_str` fail with `Err`.
    pub(super) getter_err: bool,
    /// Whether `serialize_state` fails with `Err`.
    pub(super) serialize_err: bool,
    /// Materialized `VecData` (`None` causes `materialize()` to return `Err`).
    pub(super) payload: Option<VecData>,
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

/// `.Call` kernel testing zero-copy `ReadOnlySliceViewAltRep` borrowing, COW materialization,
/// `rook_ffi_is_altrep` / `rook_ffi_altrep_class_id`, and C23 foreign `AltRep` allocation.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`] pointer.
/// * `arg_count` - Argument count (`4`).
/// * `arg_ptrs` - Positional [`RookHandle`] slice pointer.
///
/// # Returns
/// Newly allocated C23 foreign `AltRep` [`RookHandle`].
///
/// # Safety
/// Invoked by `rook-eval` `.Call` bridge with valid `ctx` and `arg_ptrs[0..arg_count]`.
pub(super) unsafe extern "C" fn phase9_ffi_altrep_kernel(
    ctx: *mut RookContext,
    arg_count: usize,
    arg_ptrs: *const RookHandle,
) -> RookHandle {
    if arg_count < 4 || arg_ptrs.is_null() {
        return RookHandle::NULL;
    }
    // SAFETY: `arg_count >= 4` and `!arg_ptrs.is_null()`.
    let handle_slice = unsafe { core::slice::from_raw_parts(arg_ptrs, arg_count) };
    let seq_h = handle_slice.first().copied().unwrap_or(RookHandle::NULL);
    let sv_dbl_h = handle_slice.get(1).copied().unwrap_or(RookHandle::NULL);
    let sv_int_h = handle_slice.get(2).copied().unwrap_or(RookHandle::NULL);
    let const_rep_h = handle_slice.get(3).copied().unwrap_or(RookHandle::NULL);

    // SAFETY: `ctx` is active for this synchronous `.Call` invocation.
    unsafe {
        let sc = rook_ffi_scope_push(ctx);
        let pre_ok = rook_ffi_is_altrep(ctx.cast_const(), seq_h)
            && rook_ffi_altrep_class_id(ctx.cast_const(), seq_h) == 1
            && rook_ffi_is_altrep(ctx.cast_const(), sv_dbl_h)
            && rook_ffi_altrep_class_id(ctx.cast_const(), sv_dbl_h) == 4;
        if !pre_ok {
            return rook_ffi_scope_pop(ctx, sc, RookHandle::NULL);
        }

        let dbl_ptr = rook_ffi_ro_dbl_ptr(ctx, sv_dbl_h);
        let int_ptr = rook_ffi_ro_int_ptr(ctx, sv_int_h);
        let cr_ptr = rook_ffi_ro_dbl_ptr(ctx, const_rep_h);
        let ro_ok = !dbl_ptr.is_null()
            && !int_ptr.is_null()
            && !cr_ptr.is_null()
            && rook_ffi_is_altrep(ctx.cast_const(), sv_dbl_h)
            && rook_ffi_is_altrep(ctx.cast_const(), sv_int_h);
        if !ro_ok {
            return rook_ffi_scope_pop(ctx, sc, RookHandle::NULL);
        }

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

        let cls_bytes = b"c_triples";
        let pkg_bytes = b"c_ext_pkg";
        let def = RookAltRepClassDef {
            class_name_ptr: cls_bytes.as_ptr(),
            class_name_len: cls_bytes.len(),
            package_name_ptr: pkg_bytes.as_ptr(),
            package_name_len: pkg_bytes.len(),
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
        if rook_ffi_register_altrep_class(ctx, &raw const def, &raw mut cid) != RookFfiStatus::Ok {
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

/// `.Call` kernel allocating an `ExternalPtr` with deterministic [`bump_extptr_c_finalizer`].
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
pub(super) unsafe extern "C" fn make_test_extptr_kernel(
    ctx: *mut RookContext,
    _argc: usize,
    _argv: *const RookHandle,
) -> RookHandle {
    // SAFETY: `ctx` is valid for this `.Call` invocation.
    unsafe {
        rook_ffi_make_extptr(
            ctx,
            core::ptr::with_exposed_provenance_mut(0xBEEF),
            RookHandle::NULL,
            RookHandle::NULL,
            Some(bump_extptr_c_finalizer),
        )
    }
}

/// `.Call` kernel allocating an `ExternalPtr` without a C finalizer callback.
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
pub(super) unsafe extern "C" fn make_plain_extptr_kernel(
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

/// Validates handle type tags, COW refcounts, cloning, and active-binding `env_get` for edge FFI tests.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`] pointer.
/// * `hs` - Slice of 9 positional [`RookHandle`] arguments.
///
/// # Returns
/// `true` when every type tag, COW refcount, clone, pointer, and `env_get` assertion holds.
///
/// # Safety
/// Caller passes an active `ctx` inside a protect scope and 9 valid [`RookHandle`]s.
unsafe fn verify_ffi_edge_handles_and_env_get(ctx: *mut RookContext, hs: &[RookHandle]) -> bool {
    let h_lgl = hs.first().copied().unwrap_or(RookHandle::NULL);
    let h_int = hs.get(1).copied().unwrap_or(RookHandle::NULL);
    let h_dbl = hs.get(2).copied().unwrap_or(RookHandle::NULL);
    let h_chr = hs.get(3).copied().unwrap_or(RookHandle::NULL);
    let h_raw = hs.get(4).copied().unwrap_or(RookHandle::NULL);
    let h_fail = hs.get(5).copied().unwrap_or(RookHandle::NULL);
    let handle_extptr = hs.get(6).copied().unwrap_or(RookHandle::NULL);
    let handle_weakref = hs.get(7).copied().unwrap_or(RookHandle::NULL);
    let h_env = hs.get(8).copied().unwrap_or(RookHandle::NULL);

    // SAFETY: `ctx` is active for this `.Call` invocation.
    unsafe {
        let types_ok = rook_ffi_handle_type(ctx.cast_const(), h_lgl) == RookFfiTypeTag::Logical
            && rook_ffi_handle_type(ctx.cast_const(), h_int) == RookFfiTypeTag::Integer
            && rook_ffi_handle_type(ctx.cast_const(), h_dbl) == RookFfiTypeTag::Double
            && rook_ffi_handle_type(ctx.cast_const(), h_chr) == RookFfiTypeTag::Character
            && rook_ffi_handle_type(ctx.cast_const(), h_raw) == RookFfiTypeTag::Other
            && rook_ffi_handle_type(ctx.cast_const(), handle_extptr) == RookFfiTypeTag::ExternalPtr
            && rook_ffi_handle_type(ctx.cast_const(), handle_weakref) == RookFfiTypeTag::Other;
        let rc_ok = rook_ffi_cow_refcount(ctx.cast_const(), h_dbl) >= 1
            && rook_ffi_cow_refcount(ctx.cast_const(), handle_extptr) >= 1
            && rook_ffi_cow_refcount(ctx.cast_const(), handle_weakref) == 1;
        if !types_ok || !rc_ok {
            return false;
        }

        let cloned_alt = rook_ffi_clone_value(ctx, h_dbl);
        let cloned_extptr = rook_ffi_clone_value(ctx, handle_extptr);
        let cloned_weakref = rook_ffi_clone_value(ctx, handle_weakref);
        if cloned_alt.is_null() || cloned_extptr.is_null() || cloned_weakref.is_null() {
            return false;
        }
        let int_ptr = rook_ffi_ro_int_ptr(ctx, h_int);
        if int_ptr.is_null() || *int_ptr != 7 || !rook_ffi_ro_dbl_ptr(ctx, h_fail).is_null() {
            return false;
        }
        rook_ffi_clear_error(ctx);

        let mut out_ok_h = RookHandle::NULL;
        let mut out_err_h = RookHandle::NULL;
        let st_ok = rook_ffi_env_get(ctx, h_env, b"act_ok".as_ptr(), 6, false, &raw mut out_ok_h);
        let st_err = rook_ffi_env_get(
            ctx,
            h_env,
            b"act_boom".as_ptr(),
            8,
            false,
            &raw mut out_err_h,
        );
        rook_ffi_clear_error(ctx);
        st_ok == RookFfiStatus::Ok && !out_ok_h.is_null() && st_err != RookFfiStatus::Ok
    }
}

/// `.Call` kernel exercising `handle_type`, `cow_refcount`, `clone_value`, `env_get` on active
/// bindings, stale-handle `is_altrep`/`altrep_class_id`, and `ExternalPtr` tag reachability.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`] pointer.
/// * `arg_count` - Argument count (`9`).
/// * `arg_ptrs` - Handle array (`[alt_lgl, alt_int, alt_dbl, alt_chr, alt_raw, alt_fail, ep, wr, env]`).
///
/// # Returns
/// Escaped parent `ExternalPtr` [`RookHandle`] (`RookHandle::NULL` on any failure).
///
/// # Safety
/// Invoked synchronously via `rook-eval` `.Call` with valid `ctx` and `arg_ptrs[0..9]`.
pub(super) unsafe extern "C" fn phase9_ffi_edge_kernel(
    ctx: *mut RookContext,
    arg_count: usize,
    arg_ptrs: *const RookHandle,
) -> RookHandle {
    if arg_count < 9 || arg_ptrs.is_null() {
        return RookHandle::NULL;
    }
    // SAFETY: `arg_count >= 9` and `!arg_ptrs.is_null()`.
    let hs = unsafe { core::slice::from_raw_parts(arg_ptrs, arg_count) };
    let h_dbl = hs.get(2).copied().unwrap_or(RookHandle::NULL);

    // SAFETY: `ctx` and `hs` are valid during this `.Call` invocation.
    unsafe {
        let sc = rook_ffi_scope_push(ctx);
        if !verify_ffi_edge_handles_and_env_get(ctx, hs) {
            return rook_ffi_scope_pop(ctx, sc, RookHandle::NULL);
        }

        let inner_sc = rook_ffi_scope_push(ctx);
        let ephemeral_h = rook_ffi_clone_value(ctx, h_dbl);
        let _ = rook_ffi_scope_pop(ctx, inner_sc, RookHandle::NULL);
        if rook_ffi_is_altrep(ctx.cast_const(), ephemeral_h)
            || rook_ffi_altrep_class_id(ctx.cast_const(), ephemeral_h) != 0
        {
            return rook_ffi_scope_pop(ctx, sc, RookHandle::NULL);
        }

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
