// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100% function, line, region, and branch coverage unit tests for Phase 9 `rook-rt::altrep`,
//! `RDS` `AltRepState` Format Version 3 streams, and C23 `rook_ffi_*altrep*` entrypoints.
#![allow(clippy::too_many_lines, clippy::similar_names)]

use core::ffi::c_void;
use rook_core::{AltRepClassId, AltRepInstanceId, RDouble, RInteger, RLogical};
use rook_error::{RookError, RookResult, ensure};
use rook_rt::{
    AltRepBacking, AltRepRegistry, AltRepVector, ArithSeqElemMode, CompactArithSeqAltRep,
    CompactSeqDesc, CompressionKind, ConstantRepAltRep, ConstantRepScalar, DeferredCoerceAltRep,
    DeferredCoerceTarget, FfiHandleArena, FfiSessionPort, ForeignCAltRepBacking,
    RDS_WIRE_NA_REAL_BITS, RdsAttrs, RdsDocument, RdsFormatVersion, RdsValue, RdsWireFormat,
    ReadOnlySliceViewAltRep, RefCountWord, RookAltRepClassDef, RookAltRepClassVtable, RookContext,
    RookExtPtrFinalizerFn, RookFfiComplex, RookFfiStatus, RookFfiTypeTag, RookFfiUtf8View,
    RookHandle, RookPinScope, Sortedness, VecData, VecElemKind, decode_rds, encode_rds,
    ffi_tag_to_altrep_elem_kind, invoke_handle_kernel, rdouble_to_rinteger_lossy,
    rook_ffi_altrep_class_id, rook_ffi_is_altrep, rook_ffi_make_altrep,
    rook_ffi_register_altrep_class, u64_to_f64_lossless_hi_lo,
};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Counter tracking deterministic C23 `ForeignCAltRepBacking` state finalizer calls.
static FOREIGN_STATE_DROPS: AtomicUsize = AtomicUsize::new(0);

/// Increments [`FOREIGN_STATE_DROPS`] when a `ForeignCAltRepBacking` drops.
///
/// # Arguments
/// * `_ptr` - Opaque foreign state pointer.
///
/// # Safety
/// Safe atomic increment independent of `_ptr` dereferencing.
unsafe extern "C" fn record_foreign_state_drop(_ptr: *mut c_void) {
    let _ = FOREIGN_STATE_DROPS.fetch_add(1, Ordering::Relaxed);
}

/// Foreign `get_f64` callback returning `10.0 + idx_0` (or `NA_real_` at `idx_0 == 2`).
///
/// # Arguments
/// * `_state` - Opaque foreign state pointer.
/// * `idx_0` - Zero-based element index.
/// * `out_val` - Output `f64` pointer.
///
/// # Returns
/// [`RookFfiStatus::Ok`].
///
/// # Safety
/// `out_val` must point to a writable `f64`.
unsafe extern "C" fn c_get_f64_ok(
    _state: *const c_void,
    idx_0: u64,
    out_val: *mut f64,
) -> RookFfiStatus {
    let val = if idx_0 == 2 {
        f64::from_bits(RDouble::NA.to_bits())
    } else {
        10.0 + u64_to_f64_lossless_hi_lo(idx_0)
    };
    // SAFETY: Caller passes a valid `&mut f64`.
    unsafe { *out_val = val };
    RookFfiStatus::Ok
}

/// Foreign `get_f64` callback simulating an evaluation failure.
///
/// # Arguments
/// * `_state` - Opaque foreign state pointer.
/// * `_idx_0` - Zero-based element index.
/// * `_out_val` - Output `f64` pointer.
///
/// # Returns
/// [`RookFfiStatus::EvalError`].
///
/// # Safety
/// No pointer dereference performed.
const unsafe extern "C" fn c_get_f64_err(
    _state: *const c_void,
    _idx_0: u64,
    _out_val: *mut f64,
) -> RookFfiStatus {
    RookFfiStatus::EvalError
}

/// Foreign `get_i32` callback returning `100 + idx_0` (or `NA_integer_` at `idx_0 == 1`).
///
/// # Arguments
/// * `_state` - Opaque foreign state pointer.
/// * `idx_0` - Zero-based element index.
/// * `out_val` - Output `i32` pointer.
///
/// # Returns
/// [`RookFfiStatus::Ok`].
///
/// # Safety
/// `out_val` must point to a writable `i32`.
unsafe extern "C" fn c_get_i32_ok(
    _state: *const c_void,
    idx_0: u64,
    out_val: *mut i32,
) -> RookFfiStatus {
    let val = if idx_0 == 1 {
        i32::MIN
    } else {
        100_i32.saturating_add(i32::try_from(idx_0).unwrap_or(0))
    };
    // SAFETY: Caller passes a valid `&mut i32`.
    unsafe { *out_val = val };
    RookFfiStatus::Ok
}

/// Foreign `get_i32` callback simulating an evaluation failure.
///
/// # Arguments
/// * `_state` - Opaque foreign state pointer.
/// * `_idx_0` - Zero-based element index.
/// * `_out_val` - Output `i32` pointer.
///
/// # Returns
/// [`RookFfiStatus::EvalError`].
///
/// # Safety
/// No pointer dereference performed.
const unsafe extern "C" fn c_get_i32_err(
    _state: *const c_void,
    _idx_0: u64,
    _out_val: *mut i32,
) -> RookFfiStatus {
    RookFfiStatus::EvalError
}

/// Static UTF-8 literal returned by [`c_get_utf8_modes`].
static SAMPLE_UTF8: &[u8] = b"alpha";

/// Foreign `get_utf8` callback covering valid bytes (`0`), `is_na` (`1`), zero-len (`2`), and null-ptr (`3`).
///
/// # Arguments
/// * `_state` - Opaque foreign state pointer.
/// * `idx_0` - Zero-based element index selecting the test mode.
/// * `out_view` - Output [`RookFfiUtf8View`] pointer.
///
/// # Returns
/// [`RookFfiStatus::Ok`].
///
/// # Safety
/// `out_view` must point to a writable [`RookFfiUtf8View`].
unsafe extern "C" fn c_get_utf8_modes(
    _state: *const c_void,
    idx_0: u64,
    out_view: *mut RookFfiUtf8View,
) -> RookFfiStatus {
    let view = match idx_0 {
        0 => RookFfiUtf8View {
            ptr: SAMPLE_UTF8.as_ptr(),
            len: SAMPLE_UTF8.len(),
            is_na: false,
        },
        1 => RookFfiUtf8View {
            ptr: core::ptr::null(),
            len: 0,
            is_na: true,
        },
        2 => RookFfiUtf8View {
            ptr: SAMPLE_UTF8.as_ptr(),
            len: 0,
            is_na: false,
        },
        _ => RookFfiUtf8View {
            ptr: core::ptr::null(),
            len: 4,
            is_na: false,
        },
    };
    // SAFETY: Caller passes a valid `&mut RookFfiUtf8View`.
    unsafe { *out_view = view };
    RookFfiStatus::Ok
}

/// Foreign `get_utf8` callback simulating an evaluation failure.
///
/// # Arguments
/// * `_state` - Opaque foreign state pointer.
/// * `_idx_0` - Zero-based element index.
/// * `_out_view` - Output [`RookFfiUtf8View`] pointer.
///
/// # Returns
/// [`RookFfiStatus::EvalError`].
///
/// # Safety
/// No pointer dereference performed.
const unsafe extern "C" fn c_get_utf8_err(
    _state: *const c_void,
    _idx_0: u64,
    _out_view: *mut RookFfiUtf8View,
) -> RookFfiStatus {
    RookFfiStatus::EvalError
}

/// Foreign `fast_sum_f64` callback returning `true` when `na_rm` is `true` and `false` otherwise.
///
/// # Arguments
/// * `_state` - Opaque foreign state pointer.
/// * `na_rm` - Missing-value removal flag.
/// * `out_sum` - Output sum pointer.
///
/// # Returns
/// `true` when `na_rm` is set, else `false`.
///
/// # Safety
/// `out_sum` must point to a writable `f64`.
unsafe extern "C" fn c_fast_sum_cond(
    _state: *const c_void,
    na_rm: bool,
    out_sum: *mut f64,
) -> bool {
    if na_rm {
        // SAFETY: Caller passes a valid `&mut f64`.
        unsafe { *out_sum = 77.5 };
        true
    } else {
        false
    }
}

/// Foreign `extract_region_f64` callback writing `count` elements into `out_buf`.
///
/// # Arguments
/// * `_state` - Opaque foreign state pointer.
/// * `start_0` - Zero-based starting offset.
/// * `out_buf` - Destination `f64` buffer.
/// * `count` - Maximum elements requested.
/// * `out_written` - Output written element count.
///
/// # Returns
/// [`RookFfiStatus::Ok`].
///
/// # Safety
/// `out_buf` must have capacity `count`, and `out_written` must be valid.
unsafe extern "C" fn c_extract_region_ok(
    _state: *const c_void,
    start_0: u64,
    out_buf: *mut f64,
    count: usize,
    out_written: *mut usize,
) -> RookFfiStatus {
    // SAFETY: Caller guarantees `out_buf` points to `count` writable `f64` slots.
    let slice = unsafe { core::slice::from_raw_parts_mut(out_buf, count) };
    for (i, slot) in slice.iter_mut().enumerate() {
        let idx = start_0.saturating_add(u64::try_from(i).unwrap_or(0));
        *slot = 50.0 + u64_to_f64_lossless_hi_lo(idx);
    }
    // SAFETY: Caller passes a valid `&mut usize`.
    unsafe { *out_written = count.saturating_add(5) };
    RookFfiStatus::Ok
}

/// Foreign `extract_region_f64` callback returning [`RookFfiStatus::EvalError`].
///
/// # Arguments
/// * `_state` - Opaque foreign state pointer.
/// * `_start_0` - Zero-based starting offset.
/// * `_out_buf` - Destination `f64` buffer.
/// * `_count` - Maximum elements requested.
/// * `_out_written` - Output written element count.
///
/// # Returns
/// [`RookFfiStatus::EvalError`].
///
/// # Safety
/// No pointer dereference performed.
const unsafe extern "C" fn c_extract_region_err(
    _state: *const c_void,
    _start_0: u64,
    _out_buf: *mut f64,
    _count: usize,
    _out_written: *mut usize,
) -> RookFfiStatus {
    RookFfiStatus::EvalError
}

/// Synthetic [`AltRepBacking`] testing arbitrary [`VecElemKind`]s and failing `get_str`.
#[derive(Debug)]
struct CustomKindBacking {
    /// Logical element kind.
    kind: VecElemKind,
    /// Logical length.
    len: u64,
    /// Whether `get_str` should return an error.
    fail_str: bool,
}

impl AltRepBacking for CustomKindBacking {
    /// Returns `self.len`.
    ///
    /// # Returns
    /// Logical element count.
    fn len(&self) -> u64 {
        self.len
    }

    /// Returns `self.kind`.
    ///
    /// # Returns
    /// Configured [`VecElemKind`].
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
    /// * `_idx_0` - Element index.
    ///
    /// # Returns
    /// `Ok(RDouble::ONE)`.
    ///
    /// # Errors
    /// Infallible in mock.
    fn get_f64(&self, _idx_0: u64) -> RookResult<RDouble> {
        Ok(RDouble::ONE)
    }

    /// Returns `RInteger::ONE`.
    ///
    /// # Arguments
    /// * `_idx_0` - Element index.
    ///
    /// # Returns
    /// `Ok(RInteger::ONE)`.
    ///
    /// # Errors
    /// Infallible in mock.
    fn get_i32(&self, _idx_0: u64) -> RookResult<RInteger> {
        Ok(RInteger::ONE)
    }

    /// Returns `"x"` or an injected [`RookError::Runtime`] when `self.fail_str` is set.
    ///
    /// # Arguments
    /// * `_idx_0` - Element index.
    ///
    /// # Returns
    /// `Some("x")` or `Err`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `self.fail_str` is `true`.
    fn get_str(&self, _idx_0: u64) -> RookResult<Option<String>> {
        if self.fail_str {
            Err(RookError::Runtime {
                message: "injected get_str error".to_owned(),
                span: None,
            })
        } else {
            Ok(Some("x".to_owned()))
        }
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
    /// * `_start_0` - Start index.
    /// * `_out` - Output buffer.
    ///
    /// # Returns
    /// `Ok(0)`.
    ///
    /// # Errors
    /// Infallible.
    fn extract_region_f64(&self, _start_0: u64, _out: &mut [RDouble]) -> RookResult<usize> {
        Ok(0)
    }

    /// Returns empty `VecData::Double`.
    ///
    /// # Returns
    /// `Ok(VecData::Double(Vec::new()))`.
    ///
    /// # Errors
    /// Infallible.
    fn materialize(&self) -> RookResult<VecData> {
        Ok(VecData::Double(Vec::new()))
    }

    /// Serializes a 1-byte state `[1]`.
    ///
    /// # Returns
    /// `Ok(Some(vec![1]))`.
    ///
    /// # Errors
    /// Infallible.
    fn serialize_state(&self) -> RookResult<Option<Vec<u8>>> {
        Ok(Some(vec![1]))
    }
}

/// Custom deserializer callback for [`CustomKindBacking`].
///
/// # Arguments
/// * `bytes` - Raw state bytes (`[1]` succeeds, anything else fails).
///
/// # Returns
/// Reconstructed [`AltRepBacking`].
///
/// # Errors
/// Returns [`RookError::Runtime`] when `bytes != [1]`.
fn deser_custom_kind(bytes: &[u8]) -> RookResult<Rc<dyn AltRepBacking>> {
    if bytes == [1] {
        Ok(Rc::new(CustomKindBacking {
            kind: VecElemKind::Double,
            len: 2,
            fail_str: false,
        }))
    } else {
        Err(RookError::Runtime {
            message: "bad custom state".to_owned(),
            span: None,
        })
    }
}

/// Minimal [`FfiSessionPort`] testing `rook_ffi_*altrep*` entrypoints in `rook-rt::ffi_handle`.
struct AltRepFfiMockPort {
    /// Handle arena storing optional `AltRepClassId` (`None` = regular non-AltRep vector).
    arena: FfiHandleArena<Option<AltRepClassId>>,
    /// Session `AltRep` registry.
    registry: AltRepRegistry,
}

impl AltRepFfiMockPort {
    /// Creates a new [`AltRepFfiMockPort`].
    ///
    /// # Returns
    /// Fresh [`AltRepFfiMockPort`].
    fn new() -> Self {
        Self {
            arena: FfiHandleArena::new(),
            registry: AltRepRegistry::new(),
        }
    }
}

impl FfiSessionPort for AltRepFfiMockPort {
    /// Pushes a pin scope.
    ///
    /// # Returns
    /// New [`RookPinScope`].
    fn scope_push(&mut self) -> RookPinScope {
        self.arena.scope_push()
    }

    /// Pops a pin scope.
    ///
    /// # Arguments
    /// * `s` - Scope.
    /// * `e` - Escape handle.
    ///
    /// # Returns
    /// Escaped handle.
    ///
    /// # Errors
    /// Propagates scope mismatch.
    fn scope_pop(&mut self, s: RookPinScope, e: RookHandle) -> RookResult<RookHandle> {
        Ok(self.arena.scope_pop(s, e)?.0)
    }

    /// Checks handle liveness.
    ///
    /// # Arguments
    /// * `h` - Handle.
    ///
    /// # Returns
    /// `true` when valid.
    fn handle_is_valid(&self, h: RookHandle) -> bool {
        self.arena.contains(h)
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// `RookFfiTypeTag::Double`.
    ///
    /// # Errors
    /// Infallible.
    fn handle_type(&self, _h: RookHandle) -> RookResult<RookFfiTypeTag> {
        Ok(RookFfiTypeTag::Double)
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// `0`.
    ///
    /// # Errors
    /// Infallible.
    fn handle_len(&self, _h: RookHandle) -> RookResult<u64> {
        Ok(0)
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// `1`.
    ///
    /// # Errors
    /// Infallible.
    fn cow_refcount(&self, _h: RookHandle) -> RookResult<u32> {
        Ok(1)
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// `true`.
    ///
    /// # Errors
    /// Infallible.
    fn is_no_na_dbl(&self, _h: RookHandle) -> RookResult<bool> {
        Ok(true)
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `h` - Handle.
    ///
    /// # Returns
    /// Same handle.
    ///
    /// # Errors
    /// Infallible.
    fn clone_value(&mut self, h: RookHandle) -> RookResult<RookHandle> {
        Ok(h)
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null pointer.
    ///
    /// # Errors
    /// Infallible.
    fn ro_dbl_ptr(&mut self, _h: RookHandle) -> RookResult<*const f64> {
        Ok(core::ptr::null())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null pointer.
    ///
    /// # Errors
    /// Infallible.
    fn ro_int_ptr(&mut self, _h: RookHandle) -> RookResult<*const i32> {
        Ok(core::ptr::null())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null pointer.
    ///
    /// # Errors
    /// Infallible.
    fn ro_lgl_ptr(&mut self, _h: RookHandle) -> RookResult<*const u8> {
        Ok(core::ptr::null())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null pointer.
    ///
    /// # Errors
    /// Infallible.
    fn ro_raw_ptr(&mut self, _h: RookHandle) -> RookResult<*const u8> {
        Ok(core::ptr::null())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null pointer.
    ///
    /// # Errors
    /// Infallible.
    fn ro_cplx_ptr(&mut self, _h: RookHandle) -> RookResult<*const RookFfiComplex> {
        Ok(core::ptr::null())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null pointer.
    ///
    /// # Errors
    /// Infallible.
    fn compat_lgl_i32_ptr(&mut self, _h: RookHandle) -> RookResult<*mut i32> {
        Ok(core::ptr::null_mut())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null pointer.
    ///
    /// # Errors
    /// Infallible.
    fn rw_dbl_ptr(&mut self, _h: RookHandle) -> RookResult<*mut f64> {
        Ok(core::ptr::null_mut())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null pointer.
    ///
    /// # Errors
    /// Infallible.
    fn rw_int_ptr(&mut self, _h: RookHandle) -> RookResult<*mut i32> {
        Ok(core::ptr::null_mut())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null pointer.
    ///
    /// # Errors
    /// Infallible.
    fn rw_raw_ptr(&mut self, _h: RookHandle) -> RookResult<*mut u8> {
        Ok(core::ptr::null_mut())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null pointer.
    ///
    /// # Errors
    /// Infallible.
    fn rw_cplx_ptr(&mut self, _h: RookHandle) -> RookResult<*mut RookFfiComplex> {
        Ok(core::ptr::null_mut())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_len` - Length.
    ///
    /// # Returns
    /// Null handle and pointer.
    fn new_dbl(&mut self, _len: usize) -> (RookHandle, *mut f64) {
        (RookHandle::NULL, core::ptr::null_mut())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_len` - Length.
    ///
    /// # Returns
    /// Null handle and pointer.
    fn new_int(&mut self, _len: usize) -> (RookHandle, *mut i32) {
        (RookHandle::NULL, core::ptr::null_mut())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_len` - Length.
    ///
    /// # Returns
    /// Null handle.
    fn new_lgl(&mut self, _len: usize) -> RookHandle {
        RookHandle::NULL
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    /// * `_i` - Index.
    /// * `_v` - Value.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Infallible.
    fn set_lgl_elem(&mut self, _h: RookHandle, _i: usize, _v: RLogical) -> RookResult<()> {
        Ok(())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_len` - Length.
    ///
    /// # Returns
    /// Null handle and pointer.
    fn new_raw(&mut self, _len: usize) -> (RookHandle, *mut u8) {
        (RookHandle::NULL, core::ptr::null_mut())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_len` - Length.
    ///
    /// # Returns
    /// Null handle and pointer.
    fn new_cplx(&mut self, _len: usize) -> (RookHandle, *mut RookFfiComplex) {
        (RookHandle::NULL, core::ptr::null_mut())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_len` - Length.
    ///
    /// # Returns
    /// Null handle.
    fn new_chr(&mut self, _len: usize) -> RookHandle {
        RookHandle::NULL
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    /// * `_i` - Index.
    ///
    /// # Returns
    /// Default UTF-8 view.
    ///
    /// # Errors
    /// Infallible.
    fn str_utf8_view(&self, _h: RookHandle, _i: usize) -> RookResult<RookFfiUtf8View> {
        Ok(RookFfiUtf8View::default())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    /// * `_i` - Index.
    /// * `_v` - Value.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Infallible.
    fn set_str_elem(&mut self, _h: RookHandle, _i: usize, _v: Option<&str>) -> RookResult<()> {
        Ok(())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_len` - Length.
    ///
    /// # Returns
    /// Null handle.
    fn new_list(&mut self, _len: usize) -> RookHandle {
        RookHandle::NULL
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    /// * `_i` - Index.
    ///
    /// # Returns
    /// Null handle.
    ///
    /// # Errors
    /// Infallible.
    fn list_get(&mut self, _h: RookHandle, _i: usize) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    /// * `_i` - Index.
    /// * `_v` - Value.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Infallible.
    fn list_set(&mut self, _h: RookHandle, _i: usize, _v: RookHandle) -> RookResult<()> {
        Ok(())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_v` - Value.
    ///
    /// # Returns
    /// Null handle.
    fn scalar_str(&mut self, _v: Option<&str>) -> RookHandle {
        RookHandle::NULL
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    /// * `_n` - Name.
    ///
    /// # Returns
    /// Null handle.
    ///
    /// # Errors
    /// Infallible.
    fn get_attr(&mut self, _h: RookHandle, _n: &str) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    /// * `_n` - Name.
    /// * `_v` - Value.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Infallible.
    fn set_attr(&mut self, _h: RookHandle, _n: &str, _v: RookHandle) -> RookResult<()> {
        Ok(())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_f` - Closure.
    /// * `_a` - Args.
    ///
    /// # Returns
    /// Null handle.
    ///
    /// # Errors
    /// Infallible.
    fn call_closure(&mut self, _f: RookHandle, _a: &[RookHandle]) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }

    /// Unused.
    ///
    /// # Returns
    /// Null handle.
    fn global_env(&mut self) -> RookHandle {
        RookHandle::NULL
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_e` - Env.
    /// * `_s` - Sym.
    /// * `_i` - Inherits.
    ///
    /// # Returns
    /// Null handle.
    ///
    /// # Errors
    /// Infallible.
    fn env_get(&mut self, _e: RookHandle, _s: &str, _i: bool) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_e` - Env.
    /// * `_s` - Sym.
    /// * `_v` - Val.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Infallible.
    fn env_set(&mut self, _e: RookHandle, _s: &str, _v: RookHandle) -> RookResult<()> {
        Ok(())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_s` - S4.
    /// * `_n` - Name.
    ///
    /// # Returns
    /// Null handle.
    ///
    /// # Errors
    /// Infallible.
    fn s4_get_slot(&mut self, _s: RookHandle, _n: &str) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_s` - S4.
    /// * `_n` - Name.
    /// * `_v` - Val.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Infallible.
    fn s4_set_slot(&mut self, _s: RookHandle, _n: &str, _v: RookHandle) -> RookResult<()> {
        Ok(())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_a` - Addr.
    /// * `_t` - Tag.
    /// * `_p` - Prot.
    /// * `_f` - Fin.
    ///
    /// # Returns
    /// Null handle.
    ///
    /// # Errors
    /// Infallible.
    fn make_extptr(
        &mut self,
        _a: *mut c_void,
        _t: RookHandle,
        _p: RookHandle,
        _f: Option<RookExtPtrFinalizerFn>,
    ) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null pointer.
    ///
    /// # Errors
    /// Infallible.
    fn extptr_addr(&self, _h: RookHandle) -> RookResult<*mut c_void> {
        Ok(core::ptr::null_mut())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Infallible.
    fn extptr_clear(&mut self, _h: RookHandle) -> RookResult<()> {
        Ok(())
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null handle.
    ///
    /// # Errors
    /// Infallible.
    fn extptr_tag(&mut self, _h: RookHandle) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }

    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null handle.
    ///
    /// # Errors
    /// Infallible.
    fn extptr_prot(&mut self, _h: RookHandle) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }

    /// Registers a foreign C23 `AltRep` class in `self.registry`.
    ///
    /// # Arguments
    /// * `class_name` - Class name.
    /// * `package_name` - Package name.
    /// * `vtable` - Foreign vtable.
    ///
    /// # Returns
    /// Assigned [`AltRepClassId`].
    ///
    /// # Errors
    /// Propagates empty-name errors.
    fn register_altrep_class(
        &mut self,
        class_name: &str,
        package_name: &str,
        vtable: RookAltRepClassVtable,
    ) -> RookResult<AltRepClassId> {
        self.registry
            .register_foreign_c_class(class_name, package_name, vtable)
    }

    /// Instantiates a foreign C23 `AltRep` vector in `self.registry` and records its handle.
    ///
    /// # Arguments
    /// * `class_id` - Registered class id.
    /// * `len` - Length.
    /// * `state_addr` - State address.
    /// * `state_finalizer` - Finalizer.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    ///
    /// # Errors
    /// Propagates unknown or non-foreign `class_id` errors.
    fn make_altrep(
        &mut self,
        class_id: AltRepClassId,
        len: u64,
        state_addr: usize,
        state_finalizer: Option<RookExtPtrFinalizerFn>,
    ) -> RookResult<RookHandle> {
        let vec =
            self.registry
                .instantiate_foreign_c(class_id, len, state_addr, state_finalizer)?;
        Ok(self.arena.insert(Some(vec.class_id)))
    }

    /// Checks whether `h` stores `Some(AltRepClassId)`.
    ///
    /// # Arguments
    /// * `h` - Target handle.
    ///
    /// # Returns
    /// `true` when `AltRep`.
    ///
    /// # Errors
    /// Propagates stale handle errors.
    fn is_altrep(&self, h: RookHandle) -> RookResult<bool> {
        Ok(self.arena.get(h)?.is_some())
    }

    /// Returns the raw `u32` class id of `h` (`0` when not `AltRep`).
    ///
    /// # Arguments
    /// * `h` - Target handle.
    ///
    /// # Returns
    /// Raw class id.
    ///
    /// # Errors
    /// Propagates stale handle errors.
    fn altrep_class_id(&self, h: RookHandle) -> RookResult<u32> {
        Ok(self.arena.get(h)?.map_or(0, AltRepClassId::raw))
    }

    /// Unused.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Infallible.
    fn sync_dirty_buffers(&mut self) -> RookResult<()> {
        Ok(())
    }
}

/// Exercises `Sortedness`, `u64_to_f64_lossless_hi_lo`, `rdouble_to_rinteger_lossy`,
/// `CompactArithSeqAltRep`, and `ConstantRepAltRep` across 100% of branches.
#[test]
fn sortedness_helpers_compact_arith_and_constant_rep_cover_all_branches() -> RookResult<()> {
    for code in 0_u8..=6 {
        let s = Sortedness::from_u8(code);
        let expected_code = if code <= 5 { code } else { 0 };
        ensure(s.to_u8() == expected_code, "Sortedness round-trip")?;
        let expect_sorted = matches!(code, 1..=4);
        ensure(
            s.is_known_sorted() == expect_sorted,
            "Sortedness::is_known_sorted",
        )?;
    }
    ensure(
        Sortedness::default() == Sortedness::Unknown,
        "Sortedness::default is Unknown",
    )?;
    ensure(
        (u64_to_f64_lossless_hi_lo(3_000_000_000) - 3_000_000_000.0).abs() == 0.0,
        "u64_to_f64_lossless_hi_lo exact > 2^31",
    )?;

    // `rdouble_to_rinteger_lossy` across NA, NaN, +-Inf, overflow, 0.0, positive, and negative
    ensure(
        rdouble_to_rinteger_lossy(RDouble::NA).is_na()
            && rdouble_to_rinteger_lossy(RDouble::NAN).is_na()
            && rdouble_to_rinteger_lossy(RDouble::POS_INF).is_na()
            && rdouble_to_rinteger_lossy(RDouble::NEG_INF).is_na()
            && rdouble_to_rinteger_lossy(RDouble::from_f64(3_000_000_000.0)).is_na()
            && rdouble_to_rinteger_lossy(RDouble::from_f64(-3_000_000_000.0)).is_na()
            && rdouble_to_rinteger_lossy(RDouble::ZERO) == RInteger::ZERO
            && rdouble_to_rinteger_lossy(RDouble::from_f64(0.4)) == RInteger::ZERO
            && rdouble_to_rinteger_lossy(RDouble::from_f64(42.9)).to_finite_i32() == Some(42)
            && rdouble_to_rinteger_lossy(RDouble::from_f64(-42.9)).to_finite_i32() == Some(-42),
        "rdouble_to_rinteger_lossy covers all finite, special, and overflow branches",
    )?;

    // 1. `CompactArithSeqAltRep`
    let seq_inc = CompactSeqDesc::colon(10, 13)?;
    let arith_i = CompactArithSeqAltRep::new(seq_inc, ArithSeqElemMode::Int32);
    ensure(
        arith_i.len() == 4
            && arith_i.elem_kind() == VecElemKind::Int
            && arith_i.is_known_no_na()
            && arith_i.is_sorted() == Sortedness::Increasing
            && arith_i.get_f64(1)? == RDouble::from_f64(11.0)
            && arith_i.get_f64(9).is_err()
            && arith_i.get_i32(2)?.to_finite_i32() == Some(12)
            && arith_i.get_i32(9).is_err()
            && arith_i.get_str(0)? == Some("10".to_owned())
            && arith_i.get_str(9).is_err()
            && arith_i.fast_sum_f64(false).map(RDouble::to_f64) == Some(46.0)
            && arith_i.fast_min_max_f64().is_some(),
        "CompactArithSeqAltRep Int32 methods",
    )?;
    let mut rbuf = [RDouble::ZERO; 2];
    ensure(
        arith_i.extract_region_f64(99, &mut rbuf)? == 0
            && arith_i.extract_region_f64(0, &mut [])? == 0
            && arith_i.extract_region_f64(1, &mut rbuf)? == 2
            && rbuf == [RDouble::from_f64(11.0), RDouble::from_f64(12.0)],
        "CompactArithSeqAltRep extract_region_f64",
    )?;
    ensure(
        matches!(arith_i.materialize()?, VecData::Int(v) if v.len() == 4),
        "CompactArithSeqAltRep Int32 materializes VecData::Int",
    )?;
    let st_i = arith_i.serialize_state()?.unwrap_or_default();
    ensure(
        CompactArithSeqAltRep::deserialize_state(&st_i)? == arith_i,
        "CompactArithSeqAltRep Int32 round-trip",
    )?;

    let seq_dec = CompactSeqDesc::colon(5, 1)?;
    let arith_d = CompactArithSeqAltRep::new(seq_dec, ArithSeqElemMode::Float64);
    let empty_desc = CompactSeqDesc {
        start: 1,
        step: -1,
        len: 0,
        refcount: RefCountWord::UNIQUE,
    };
    let arith_empty = CompactArithSeqAltRep::new(empty_desc, ArithSeqElemMode::Float64);
    let huge_desc = CompactSeqDesc {
        start: 3_000_000_000,
        step: 1,
        len: 2,
        refcount: RefCountWord::UNIQUE,
    };
    let arith_huge_start = CompactArithSeqAltRep::new(huge_desc, ArithSeqElemMode::Int32);
    let unmat_desc = CompactSeqDesc {
        start: 1,
        step: 1,
        len: CompactSeqDesc::MAX_MATERIALIZE_LEN.saturating_add(1),
        refcount: RefCountWord::UNIQUE,
    };
    let arith_unmat = CompactArithSeqAltRep::new(unmat_desc, ArithSeqElemMode::Float64);
    ensure(
        arith_d.elem_kind() == VecElemKind::Double
            && arith_d.is_sorted() == Sortedness::Decreasing
            && matches!(arith_d.materialize()?, VecData::Double(v) if v.len() == 5)
            && arith_empty.is_sorted() == Sortedness::Increasing
            && arith_empty.fast_min_max_f64().is_none()
            && arith_huge_start.get_i32(0)?.is_na()
            && matches!(arith_huge_start.materialize()?, VecData::Double(v) if v.len() == 2)
            && arith_unmat.materialize().is_err(),
        "CompactArithSeqAltRep Float64, empty, >i32 fallback, and oversized error",
    )?;
    let mut st_d = arith_d.serialize_state()?.unwrap_or_default();
    ensure(
        CompactArithSeqAltRep::deserialize_state(&st_d)? == arith_d,
        "CompactArithSeqAltRep Float64 round-trip",
    )?;
    if let Some(first) = st_d.first_mut() {
        *first = 9;
    }
    ensure(
        CompactArithSeqAltRep::deserialize_state(&[0; 5]).is_err()
            && CompactArithSeqAltRep::deserialize_state(&st_d).is_err(),
        "CompactArithSeqAltRep corrupt state errors",
    )?;

    // 2. `ConstantRepAltRep`
    let scalars = [
        ConstantRepScalar::Logical(RLogical::False),
        ConstantRepScalar::Logical(RLogical::True),
        ConstantRepScalar::Logical(RLogical::Na),
        ConstantRepScalar::Int(RInteger::ONE),
        ConstantRepScalar::Int(RInteger::NA),
        ConstantRepScalar::Double(RDouble::from_f64(2.5)),
        ConstantRepScalar::Double(RDouble::NA),
        ConstantRepScalar::Double(RDouble::NAN),
        ConstantRepScalar::Double(RDouble::POS_INF),
        ConstantRepScalar::Double(RDouble::NEG_INF),
        ConstantRepScalar::Character(None),
        ConstantRepScalar::Character(Some("hello".to_owned())),
    ];
    for sc in &scalars {
        let rep = ConstantRepAltRep::new(sc.clone(), 3);
        ensure(
            rep.len() == 3
                && rep.elem_kind() == sc.elem_kind()
                && rep.is_known_no_na() != sc.is_na_or_nan()
                && rep.is_sorted() == Sortedness::Increasing,
            "ConstantRepAltRep metadata",
        )?;
        let _ = rep.get_str(0)?;
        ensure(
            rep.get_str(9).is_err() && rep.get_f64(9).is_err() && rep.get_i32(9).is_err(),
            "ConstantRepAltRep OOB errors",
        )?;
        if matches!(sc, ConstantRepScalar::Character(_)) {
            ensure(
                rep.get_f64(0).is_err()
                    && rep.get_i32(0).is_err()
                    && rep.fast_sum_f64(false).is_none()
                    && rep.fast_min_max_f64().is_none()
                    && rep.extract_region_f64(0, &mut rbuf).is_err(),
                "character ConstantRepAltRep rejects numeric projections",
            )?;
        } else {
            let _ = rep.get_f64(0)?;
            let _ = rep.get_i32(0)?;
            let _ = rep.fast_sum_f64(false);
            let _ = rep.fast_sum_f64(true);
            let _ = rep.fast_min_max_f64();
            ensure(
                rep.extract_region_f64(9, &mut rbuf)? == 0
                    && rep.extract_region_f64(0, &mut [])? == 0
                    && rep.extract_region_f64(1, &mut rbuf)? == 2,
                "numeric ConstantRepAltRep extract_region_f64",
            )?;
        }
        let _ = rep.materialize()?;
        let _ = rep.materialize_strings()?;
        let enc = rep.serialize_state()?.unwrap_or_default();
        ensure(
            ConstantRepAltRep::deserialize_state(&enc)? == rep,
            "ConstantRepAltRep serialize/deserialize round-trip",
        )?;
    }

    let rep_zero_na = ConstantRepAltRep::new(ConstantRepScalar::Double(RDouble::NA), 0);
    let rep_huge = ConstantRepAltRep::new(
        ConstantRepScalar::Int(RInteger::ONE),
        CompactSeqDesc::MAX_MATERIALIZE_LEN.saturating_add(1),
    );
    ensure(
        rep_zero_na.is_known_no_na()
            && rep_zero_na.fast_sum_f64(false) == Some(RDouble::ZERO)
            && rep_zero_na.fast_min_max_f64().is_none()
            && rep_huge.materialize().is_err()
            && rep_huge.materialize_strings().is_err(),
        "ConstantRepAltRep zero-count and oversized materialization branches",
    )?;
    ensure(
        ConstantRepAltRep::deserialize_state(&[0; 3]).is_err()
            && ConstantRepAltRep::deserialize_state(&[0; 9]).is_err()
            && ConstantRepAltRep::deserialize_state(&[1, 0, 0, 0, 0, 0, 0, 0, 0, 7]).is_err()
            && ConstantRepAltRep::deserialize_state(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 7, 8]).is_err()
            && ConstantRepAltRep::deserialize_state(&[4, 1, 0, 0, 0, 0, 0, 0, 0, 0xff]).is_err()
            && ConstantRepAltRep::deserialize_state(&[99, 0, 0, 0, 0, 0, 0, 0, 0]).is_err(),
        "ConstantRepAltRep corrupt state errors",
    )
}

/// Exercises `DeferredCoerceAltRep` and `ReadOnlySliceViewAltRep` across 100% of branches.
#[test]
fn deferred_coerce_and_readonly_slice_view_cover_all_branches() -> RookResult<()> {
    let mut rbuf = [RDouble::ZERO; 2];

    // 1. `DeferredCoerceAltRep` (`ArithSeq` & `IntBuffer` x `ToDouble` & `ToCharacter`)
    let seq_up = CompactSeqDesc::colon(1, 3)?;
    let seq_dn = CompactSeqDesc::colon(3, 1)?;
    let seq_0 = CompactSeqDesc {
        start: 1,
        step: -1,
        len: 0,
        refcount: RefCountWord::UNIQUE,
    };
    let seq_big_start = CompactSeqDesc {
        start: 3_000_000_000,
        step: 1,
        len: 2,
        refcount: RefCountWord::UNIQUE,
    };
    let seq_unmat = CompactSeqDesc {
        start: 1,
        step: 1,
        len: CompactSeqDesc::MAX_MATERIALIZE_LEN.saturating_add(1),
        refcount: RefCountWord::UNIQUE,
    };

    let dc_seq_d = DeferredCoerceAltRep::from_seq(seq_up, DeferredCoerceTarget::ToDouble);
    let dc_seq_dn = DeferredCoerceAltRep::from_seq(seq_dn, DeferredCoerceTarget::ToDouble);
    let dc_seq_0 = DeferredCoerceAltRep::from_seq(seq_0, DeferredCoerceTarget::ToDouble);
    let dc_seq_c = DeferredCoerceAltRep::from_seq(seq_big_start, DeferredCoerceTarget::ToCharacter);
    let dc_unmat = DeferredCoerceAltRep::from_seq(seq_unmat, DeferredCoerceTarget::ToCharacter);

    ensure(
        dc_seq_d.len() == 3
            && dc_seq_d.elem_kind() == VecElemKind::Double
            && dc_seq_d.is_known_no_na()
            && dc_seq_d.is_sorted() == Sortedness::Increasing
            && dc_seq_dn.is_sorted() == Sortedness::Decreasing
            && dc_seq_0.is_sorted() == Sortedness::Increasing
            && dc_seq_0.fast_min_max_f64().is_none()
            && dc_seq_d.get_f64(1)? == RDouble::from_f64(2.0)
            && dc_seq_d.get_f64(9).is_err()
            && dc_seq_d.get_i32(0)?.to_finite_i32() == Some(1)
            && dc_seq_d.get_i32(9).is_err()
            && dc_seq_d.get_str(2)? == Some("3".to_owned())
            && dc_seq_d.get_str(9).is_err()
            && dc_seq_d.fast_sum_f64(false).map(RDouble::to_f64) == Some(6.0)
            && dc_seq_d.fast_min_max_f64().is_some()
            && dc_seq_d.extract_region_f64(9, &mut rbuf)? == 0
            && dc_seq_d.extract_region_f64(0, &mut [])? == 0
            && dc_seq_d.extract_region_f64(1, &mut rbuf)? == 2
            && matches!(dc_seq_d.materialize()?, VecData::Double(v) if v.len() == 3),
        "DeferredCoerceAltRep ArithSeq ToDouble",
    )?;
    ensure(
        dc_seq_c.elem_kind() == VecElemKind::Character
            && dc_seq_c.is_sorted() == Sortedness::Unknown
            && dc_seq_c.get_f64(0).is_err()
            && dc_seq_c.get_i32(0)?.is_na()
            && dc_seq_c.fast_sum_f64(false).is_none()
            && dc_seq_c.fast_min_max_f64().is_none()
            && dc_seq_c.extract_region_f64(0, &mut rbuf).is_err()
            && dc_seq_c.materialize_strings()?.len() == 2
            && dc_unmat.materialize().is_err()
            && dc_unmat.materialize_strings().is_err(),
        "DeferredCoerceAltRep ArithSeq ToCharacter & oversized errors",
    )?;

    let ib_clean: Rc<[RInteger]> = Rc::from(vec![
        RInteger::from_finite_i32(4).unwrap_or(RInteger::ZERO),
        RInteger::from_finite_i32(2).unwrap_or(RInteger::ZERO),
    ]);
    let ib_na: Rc<[RInteger]> = Rc::from(vec![RInteger::ONE, RInteger::NA]);
    let ib_empty: Rc<[RInteger]> = Rc::from(Vec::new());

    let dc_ib_d = DeferredCoerceAltRep::from_int_buffer(ib_clean, DeferredCoerceTarget::ToDouble);
    let dc_ib_na_d =
        DeferredCoerceAltRep::from_int_buffer(ib_na.clone(), DeferredCoerceTarget::ToDouble);
    let dc_ib_na_c =
        DeferredCoerceAltRep::from_int_buffer(ib_na, DeferredCoerceTarget::ToCharacter);
    let dc_ib_empty =
        DeferredCoerceAltRep::from_int_buffer(ib_empty, DeferredCoerceTarget::ToDouble);

    ensure(
        dc_ib_d.len() == 2
            && dc_ib_d.is_known_no_na()
            && dc_ib_d.is_sorted() == Sortedness::Unknown
            && dc_ib_d.get_f64(0)? == RDouble::from_f64(4.0)
            && dc_ib_d.get_i32(1)?.to_finite_i32() == Some(2)
            && dc_ib_d.fast_sum_f64(false).map(RDouble::to_f64) == Some(6.0)
            && dc_ib_d.fast_min_max_f64()
                == Some((RDouble::from_i32_exact(2), RDouble::from_i32_exact(4)))
            && !dc_ib_na_d.is_known_no_na()
            && dc_ib_na_d
                .fast_sum_f64(false)
                .is_some_and(RDouble::is_na_real)
            && dc_ib_na_d.fast_sum_f64(true).map(RDouble::to_f64) == Some(1.0)
            && dc_ib_na_d.fast_min_max_f64().is_none()
            && dc_ib_empty.fast_min_max_f64().is_none()
            && dc_ib_na_c.get_str(0)? == Some("1".to_owned())
            && dc_ib_na_c.get_str(1)?.is_none()
            && matches!(dc_ib_na_c.materialize()?, VecData::Character(v) if v.len() == 2)
            && dc_ib_na_c.materialize_strings()? == vec![Some("1".to_owned()), None],
        "DeferredCoerceAltRep IntBuffer with/without NA",
    )?;

    for item in [&dc_seq_d, &dc_seq_c, &dc_ib_d, &dc_ib_na_c] {
        let enc = item.serialize_state()?.unwrap_or_default();
        ensure(
            &DeferredCoerceAltRep::deserialize_state(&enc)? == item,
            "DeferredCoerceAltRep round-trip",
        )?;
    }
    ensure(
        DeferredCoerceAltRep::deserialize_state(&[0]).is_err()
            && DeferredCoerceAltRep::deserialize_state(&[9, 0]).is_err()
            && DeferredCoerceAltRep::deserialize_state(&[0, 0, 1, 2]).is_err()
            && DeferredCoerceAltRep::deserialize_state(&[0, 1, 1, 2, 3]).is_err()
            && DeferredCoerceAltRep::deserialize_state(&[0, 9]).is_err(),
        "DeferredCoerceAltRep corrupt state errors",
    )?;

    // 2. `ReadOnlySliceViewAltRep` (`F64Slice`, `I32Slice`, `MmapLeF64Bytes`)
    ensure(
        ReadOnlySliceViewAltRep::from_le_f64_bytes(Rc::from(vec![1_u8, 2, 3])).is_err(),
        "non-multiple-of-8 MmapLeF64Bytes rejected",
    )?;
    let sv_f64_clean = ReadOnlySliceViewAltRep::from_f64_slice(Rc::from(vec![
        RDouble::from_f64(3.0),
        RDouble::from_f64(1.5),
    ]));
    let sv_f64_na = ReadOnlySliceViewAltRep::from_f64_slice(Rc::from(vec![
        RDouble::from_f64(2.0),
        RDouble::NA,
    ]));
    let sv_f64_nan = ReadOnlySliceViewAltRep::from_f64_slice(Rc::from(vec![
        RDouble::from_f64(2.0),
        RDouble::NAN,
    ]));
    let sv_f64_empty = ReadOnlySliceViewAltRep::from_f64_slice(Rc::from(Vec::new()));
    let sv_i32 = ReadOnlySliceViewAltRep::from_i32_slice(Rc::from(vec![
        RInteger::from_finite_i32(7).unwrap_or(RInteger::ZERO),
        RInteger::NA,
    ]));
    let mut mmap_raw = Vec::with_capacity(16);
    mmap_raw.extend_from_slice(&4.25_f64.to_bits().to_le_bytes());
    mmap_raw.extend_from_slice(&RDS_WIRE_NA_REAL_BITS.to_le_bytes());
    let sv_mmap = ReadOnlySliceViewAltRep::from_le_f64_bytes(Rc::from(mmap_raw))?;

    ensure(
        sv_f64_clean
            .as_direct_f64_slice()
            .is_some_and(|s| s.len() == 2)
            && sv_f64_clean.as_direct_i32_slice().is_none()
            && sv_i32.as_direct_i32_slice().is_some_and(|s| s.len() == 2)
            && sv_i32.as_direct_f64_slice().is_none()
            && sv_mmap.as_direct_f64_slice().is_none()
            && sv_mmap.as_direct_i32_slice().is_none(),
        "ReadOnlySliceViewAltRep direct zero-copy slice extractors",
    )?;
    ensure(
        sv_f64_clean.len() == 2
            && sv_f64_clean.elem_kind() == VecElemKind::Double
            && sv_f64_clean.is_known_no_na()
            && sv_f64_clean.is_sorted() == Sortedness::Unknown
            && sv_f64_clean.get_f64(0)? == RDouble::from_f64(3.0)
            && sv_f64_clean.get_f64(9).is_err()
            && sv_f64_clean.get_i32(0)?.to_finite_i32() == Some(3)
            && sv_f64_clean.get_i32(9).is_err()
            && sv_f64_clean.get_str(0)? == Some("3".to_owned())
            && sv_f64_clean.get_str(9).is_err()
            && sv_f64_clean.fast_sum_f64(false).map(RDouble::to_f64) == Some(4.5)
            && sv_f64_clean.fast_min_max_f64()
                == Some((RDouble::from_f64(1.5), RDouble::from_f64(3.0)))
            && sv_f64_clean.extract_region_f64(9, &mut rbuf)? == 0
            && sv_f64_clean.extract_region_f64(0, &mut [])? == 0
            && sv_f64_clean.extract_region_f64(0, &mut rbuf)? == 2
            && matches!(sv_f64_clean.materialize()?, VecData::Double(v) if v.len() == 2),
        "ReadOnlySliceViewAltRep F64Slice NO_NA methods",
    )?;
    ensure(
        !sv_f64_na.is_known_no_na()
            && sv_f64_na.get_str(1)?.is_none()
            && sv_f64_na
                .fast_sum_f64(false)
                .is_some_and(RDouble::is_na_real)
            && sv_f64_na.fast_sum_f64(true).map(RDouble::to_f64) == Some(2.0)
            && sv_f64_na.fast_min_max_f64().is_none()
            && sv_f64_nan
                .fast_sum_f64(false)
                .is_some_and(RDouble::is_nan_not_na)
            && sv_f64_nan.fast_sum_f64(true).map(RDouble::to_f64) == Some(2.0)
            && sv_f64_empty.fast_min_max_f64().is_none(),
        "ReadOnlySliceViewAltRep NA/NaN/empty reductions",
    )?;
    ensure(
        sv_i32.len() == 2
            && sv_i32.elem_kind() == VecElemKind::Int
            && !sv_i32.is_known_no_na()
            && sv_i32.get_f64(0)? == RDouble::from_f64(7.0)
            && sv_i32.get_i32(0)?.to_finite_i32() == Some(7)
            && sv_i32.get_str(0)? == Some("7".to_owned())
            && sv_i32.get_str(1)?.is_none()
            && matches!(sv_i32.materialize()?, VecData::Int(v) if v.len() == 2),
        "ReadOnlySliceViewAltRep I32Slice methods",
    )?;
    ensure(
        sv_mmap.len() == 2
            && sv_mmap.elem_kind() == VecElemKind::Double
            && !sv_mmap.is_known_no_na()
            && sv_mmap.get_f64(0)? == RDouble::from_f64(4.25)
            && sv_mmap.get_f64(1)?.is_na_real()
            && sv_mmap.get_i32(0)?.to_finite_i32() == Some(4)
            && sv_mmap.get_i32(1)?.is_na()
            && matches!(sv_mmap.materialize()?, VecData::Double(v) if v.len() == 2),
        "ReadOnlySliceViewAltRep MmapLeF64Bytes methods",
    )?;

    for sv in [&sv_f64_clean, &sv_i32, &sv_mmap] {
        let enc = sv.serialize_state()?.unwrap_or_default();
        ensure(
            &ReadOnlySliceViewAltRep::deserialize_state(&enc)? == sv,
            "ReadOnlySliceViewAltRep round-trip",
        )?;
    }
    ensure(
        ReadOnlySliceViewAltRep::deserialize_state(&[]).is_err()
            && ReadOnlySliceViewAltRep::deserialize_state(&[0, 1, 2, 3]).is_err()
            && ReadOnlySliceViewAltRep::deserialize_state(&[1, 1, 2]).is_err()
            && ReadOnlySliceViewAltRep::deserialize_state(&[2, 1, 2, 3]).is_err()
            && ReadOnlySliceViewAltRep::deserialize_state(&[9]).is_err(),
        "ReadOnlySliceViewAltRep corrupt state errors",
    )
}

/// Exercises `RookAltRepClassVtable`, `ForeignCAltRepBacking`, `AltRepVector`, `AltRepRegistry`,
/// `RdsValue::AltRepState`, and `rook_ffi_*altrep*` C23 entrypoints across 100% of branches.
#[test]
fn foreign_c_altrep_registry_rds_and_ffi_entrypoints_cover_all_branches() -> RookResult<()> {
    FOREIGN_STATE_DROPS.store(0, Ordering::Relaxed);
    let mut rbuf = [RDouble::ZERO; 3];
    let mut rbuf2 = [RDouble::ZERO; 2];
    let mut rbuf1 = [RDouble::ZERO; 1];

    // 1. `ForeignCAltRepBacking` across Double, Int, Logical, Character, fallbacks, errors, and Drop
    let vt_dbl = RookAltRepClassVtable {
        elem_kind: VecElemKind::Double,
        known_no_na: false,
        sortedness: Sortedness::Increasing.to_u8(),
        get_f64: Some(c_get_f64_ok),
        get_i32: None,
        get_utf8: None,
        fast_sum_f64: Some(c_fast_sum_cond),
        extract_region_f64: Some(c_extract_region_ok),
    };
    ensure(
        format!("{vt_dbl:?}").contains("RookAltRepClassVtable"),
        "RookAltRepClassVtable Debug",
    )?;
    {
        let fb_dbl = ForeignCAltRepBacking {
            len: 3,
            state_addr: 0x1234,
            vtable: vt_dbl,
            state_finalizer: Some(record_foreign_state_drop),
        };
        ensure(
            format!("{fb_dbl:?}").contains("ForeignCAltRepBacking")
                && fb_dbl.len() == 3
                && fb_dbl.elem_kind() == VecElemKind::Double
                && !fb_dbl.is_known_no_na()
                && fb_dbl.is_sorted() == Sortedness::Increasing
                && fb_dbl.get_f64(0)? == RDouble::from_f64(10.0)
                && fb_dbl.get_f64(9).is_err()
                && fb_dbl.get_i32(0)?.to_finite_i32() == Some(10)
                && fb_dbl.get_i32(9).is_err()
                && fb_dbl.get_str(0)? == Some("10".to_owned())
                && fb_dbl.get_str(2)?.is_none()
                && fb_dbl.get_str(9).is_err()
                && fb_dbl.fast_sum_f64(false).is_none()
                && fb_dbl.fast_sum_f64(true) == Some(RDouble::from_f64(77.5))
                && fb_dbl.fast_min_max_f64().is_none()
                && fb_dbl.extract_region_f64(9, &mut rbuf)? == 0
                && fb_dbl.extract_region_f64(0, &mut [])? == 0
                && fb_dbl.extract_region_f64(0, &mut rbuf)? == 3
                && rbuf.first().copied().map(RDouble::to_f64) == Some(50.0)
                && matches!(fb_dbl.materialize()?, VecData::Double(v) if v.len() == 3)
                && fb_dbl.serialize_state()?.is_none(),
            "ForeignCAltRepBacking Double callbacks & fallbacks",
        )?;
    }
    ensure(
        FOREIGN_STATE_DROPS.load(Ordering::Relaxed) == 1,
        "ForeignCAltRepBacking state_finalizer ran on drop",
    )?;

    let vt_int = RookAltRepClassVtable {
        elem_kind: VecElemKind::Int,
        known_no_na: false,
        sortedness: 0,
        get_f64: None,
        get_i32: Some(c_get_i32_ok),
        get_utf8: None,
        fast_sum_f64: None,
        extract_region_f64: None,
    };
    let fb_int = ForeignCAltRepBacking {
        len: 2,
        state_addr: 0,
        vtable: vt_int,
        state_finalizer: None,
    };
    ensure(
        fb_int.get_i32(0)?.to_finite_i32() == Some(100)
            && fb_int.get_f64(0)? == RDouble::from_f64(100.0)
            && fb_int.get_str(0)? == Some("100".to_owned())
            && fb_int.get_str(1)?.is_none()
            && fb_int.fast_sum_f64(true).is_none()
            && fb_int.extract_region_f64(0, &mut rbuf2)? == 2
            && matches!(fb_int.materialize()?, VecData::Int(v) if v.len() == 2),
        "ForeignCAltRepBacking Int callbacks & fallbacks",
    )?;

    let fb_lgl = ForeignCAltRepBacking {
        len: 2,
        state_addr: 0,
        vtable: RookAltRepClassVtable {
            elem_kind: VecElemKind::Logical,
            ..vt_int
        },
        state_finalizer: None,
    };
    ensure(
        matches!(fb_lgl.materialize()?, VecData::Logical(v) if v.len() == 2),
        "ForeignCAltRepBacking Logical materialize",
    )?;

    let vt_chr = RookAltRepClassVtable {
        elem_kind: VecElemKind::Character,
        known_no_na: false,
        sortedness: 0,
        get_f64: None,
        get_i32: None,
        get_utf8: Some(c_get_utf8_modes),
        fast_sum_f64: None,
        extract_region_f64: None,
    };
    let fb_chr = ForeignCAltRepBacking {
        len: 4,
        state_addr: 0,
        vtable: vt_chr,
        state_finalizer: None,
    };
    ensure(
        fb_chr.get_i32(0).is_err()
            && fb_chr.get_f64(0).is_err()
            && fb_chr.materialize_strings()?
                == vec![
                    Some("alpha".to_owned()),
                    None,
                    Some(String::new()),
                    Some(String::new()),
                ]
            && matches!(fb_chr.materialize()?, VecData::Character(v) if v.len() == 4),
        "ForeignCAltRepBacking Character get_utf8 modes & neither-getter error",
    )?;

    // Error callback branches in `ForeignCAltRepBacking`
    let fb_err_f64 = ForeignCAltRepBacking {
        len: 2,
        state_addr: 0,
        vtable: RookAltRepClassVtable {
            elem_kind: VecElemKind::Double,
            known_no_na: false,
            sortedness: 0,
            get_f64: Some(c_get_f64_err),
            get_i32: None,
            get_utf8: None,
            fast_sum_f64: None,
            extract_region_f64: Some(c_extract_region_err),
        },
        state_finalizer: None,
    };
    let fb_err_f64_no_reg = ForeignCAltRepBacking {
        len: 2,
        state_addr: 0,
        vtable: RookAltRepClassVtable {
            extract_region_f64: None,
            ..fb_err_f64.vtable
        },
        state_finalizer: None,
    };
    let fb_err_i32 = ForeignCAltRepBacking {
        len: 2,
        state_addr: 0,
        vtable: RookAltRepClassVtable {
            elem_kind: VecElemKind::Int,
            known_no_na: false,
            sortedness: 0,
            get_f64: None,
            get_i32: Some(c_get_i32_err),
            get_utf8: None,
            fast_sum_f64: None,
            extract_region_f64: None,
        },
        state_finalizer: None,
    };
    let fb_err_lgl = ForeignCAltRepBacking {
        len: 2,
        state_addr: 0,
        vtable: RookAltRepClassVtable {
            elem_kind: VecElemKind::Logical,
            ..fb_err_i32.vtable
        },
        state_finalizer: None,
    };
    let fb_err_chr = ForeignCAltRepBacking {
        len: 2,
        state_addr: 0,
        vtable: RookAltRepClassVtable {
            elem_kind: VecElemKind::Character,
            known_no_na: false,
            sortedness: 0,
            get_f64: None,
            get_i32: None,
            get_utf8: Some(c_get_utf8_err),
            fast_sum_f64: None,
            extract_region_f64: None,
        },
        state_finalizer: None,
    };
    let fb_unmat = ForeignCAltRepBacking {
        len: CompactSeqDesc::MAX_MATERIALIZE_LEN.saturating_add(1),
        state_addr: 0,
        vtable: vt_chr,
        state_finalizer: None,
    };
    ensure(
        fb_err_f64.get_f64(0).is_err()
            && fb_err_f64.get_i32(0).is_err()
            && fb_err_f64.get_str(0).is_err()
            && fb_err_f64.extract_region_f64(0, &mut rbuf1).is_err()
            && fb_err_f64.materialize().is_err()
            && fb_err_f64_no_reg.extract_region_f64(0, &mut rbuf1).is_err()
            && fb_err_i32.get_i32(0).is_err()
            && fb_err_i32.get_f64(0).is_err()
            && fb_err_i32.get_str(0).is_err()
            && fb_err_i32.materialize().is_err()
            && fb_err_lgl.materialize().is_err()
            && fb_err_chr.get_str(0).is_err()
            && fb_err_chr.materialize_strings().is_err()
            && fb_err_chr.materialize().is_err()
            && fb_unmat.materialize().is_err()
            && fb_unmat.materialize_strings().is_err(),
        "ForeignCAltRepBacking error propagation branches",
    )?;

    // 2. `AltRepVector` & `AltRepRegistry`
    for (kind, expected_typeof) in [
        (VecElemKind::Logical, "logical"),
        (VecElemKind::Int, "integer"),
        (VecElemKind::Double, "double"),
        (VecElemKind::Complex, "complex"),
        (VecElemKind::Raw, "raw"),
        (VecElemKind::Character, "character"),
        (VecElemKind::List, "list"),
    ] {
        let av = AltRepVector::new(
            AltRepInstanceId::MIN,
            AltRepClassId::MIN,
            "custom",
            "pkg",
            Rc::new(CustomKindBacking {
                kind,
                len: 0,
                fail_str: false,
            }),
        );
        ensure(
            av.is_empty() && av.elem_kind() == kind && av.typeof_str() == expected_typeof,
            "AltRepVector::typeof_str across all 7 VecElemKinds",
        )?;
    }
    let av_ok_str = AltRepVector::new(
        AltRepInstanceId::MIN,
        AltRepClassId::MIN,
        "custom",
        "pkg",
        Rc::new(CustomKindBacking {
            kind: VecElemKind::Character,
            len: 2,
            fail_str: false,
        }),
    );
    let av_fail_str = AltRepVector::new(
        AltRepInstanceId::MIN,
        AltRepClassId::MIN,
        "custom",
        "pkg",
        Rc::new(CustomKindBacking {
            kind: VecElemKind::Character,
            len: 2,
            fail_str: true,
        }),
    );
    let av_huge_str = AltRepVector::new(
        AltRepInstanceId::MIN,
        AltRepClassId::MIN,
        "custom",
        "pkg",
        Rc::new(CustomKindBacking {
            kind: VecElemKind::Character,
            len: CompactSeqDesc::MAX_MATERIALIZE_LEN.saturating_add(1),
            fail_str: false,
        }),
    );
    ensure(
        !av_ok_str.is_empty()
            && av_ok_str.materialize_strings()?.len() == 2
            && av_fail_str.materialize_strings().is_err()
            && av_huge_str.materialize_strings().is_err(),
        "AltRepVector::materialize_strings success, error, and oversized branches",
    )?;

    let mut reg = AltRepRegistry::default();
    ensure(
        reg.register_rust_class("", "pkg", None).is_err()
            && reg.register_rust_class("cls", "", None).is_err(),
        "empty class/package name rejected",
    )?;
    let cid_no_deser = reg.register_rust_class("no_deser", "mypkg", None)?;
    let cid_custom = reg.register_rust_class("with_deser", "mypkg", None)?;
    let cid_custom_dup = reg.register_rust_class("with_deser", "mypkg", Some(deser_custom_kind))?;
    let cid_custom_keep = reg.register_rust_class("with_deser", "mypkg", None)?;
    ensure(
        cid_custom == cid_custom_dup
            && cid_custom == cid_custom_keep
            && reg
                .class_by_id(cid_custom)
                .is_some_and(|d| d.deserializer.is_some())
            && reg.lookup_class_id("mypkg", "with_deser") == Some(cid_custom)
            && reg.lookup_class_id("mypkg", "missing").is_none(),
        "AltRepRegistry duplicate registration updates deserializer",
    )?;
    let cid_for = reg.register_foreign_c_class("c_vec", "cpkg", vt_int)?;
    let cid_for_dup = reg.register_foreign_c_class("c_vec", "cpkg", vt_dbl)?;
    ensure(cid_for == cid_for_dup, "foreign class idempotent")?;

    let bad_cid = AltRepClassId::from_raw(999).unwrap_or(AltRepClassId::MIN);
    ensure(
        reg.class_by_id(bad_cid).is_none()
            && reg
                .instantiate(
                    bad_cid,
                    Rc::new(CustomKindBacking {
                        kind: VecElemKind::Double,
                        len: 1,
                        fail_str: false,
                    }),
                )
                .is_err()
            && reg.instantiate_foreign_c(bad_cid, 2, 0, None).is_err()
            && reg.instantiate_foreign_c(cid_no_deser, 2, 0, None).is_err()
            && reg
                .instantiate(
                    cid_custom,
                    Rc::new(CustomKindBacking {
                        kind: VecElemKind::Double,
                        len: 1,
                        fail_str: false,
                    }),
                )
                .is_ok()
            && reg.instantiate_foreign_c(cid_for, 2, 0, None).is_ok(),
        "AltRepRegistry instantiate & instantiate_foreign_c",
    )?;

    let b1 = reg.make_compact_arith_seq(CompactSeqDesc::colon(1, 4)?, ArithSeqElemMode::Int32);
    let b2 = reg.make_constant_rep(ConstantRepScalar::Int(RInteger::ONE), 5);
    let b3 = reg.make_deferred_coerce(DeferredCoerceAltRep::from_seq(
        CompactSeqDesc::colon(1, 3)?,
        DeferredCoerceTarget::ToCharacter,
    ));
    let b4_f64 =
        reg.make_readonly_slice_view(ReadOnlySliceViewAltRep::from_f64_slice(Rc::from(vec![
            RDouble::ONE,
        ])));
    let b4_i32 =
        reg.make_readonly_slice_view(ReadOnlySliceViewAltRep::from_i32_slice(Rc::from(vec![
            RInteger::ONE,
        ])));
    ensure(
        b4_f64.as_direct_f64_slice().is_some()
            && b4_f64.as_direct_i32_slice().is_none()
            && b4_i32.as_direct_i32_slice().is_some(),
        "make_readonly_slice_view wires fast pointers",
    )?;
    for bv in [&b1, &b2, &b3, &b4_f64, &b4_i32] {
        let st = bv.backing.serialize_state()?.unwrap_or_default();
        let recon = reg.try_deserialize(&bv.package_name, &bv.class_name, &st)?;
        ensure(
            recon.is_some_and(|r| r.len() == bv.len()),
            "AltRepRegistry::try_deserialize built-in classes",
        )?;
    }
    ensure(
        reg.try_deserialize("unknown", "cls", &[1])?.is_none()
            && reg.try_deserialize("mypkg", "no_deser", &[1])?.is_none()
            && reg.try_deserialize("mypkg", "with_deser", &[1])?.is_some()
            && reg.try_deserialize("mypkg", "with_deser", &[2]).is_err()
            && reg
                .try_deserialize("base", "readonly_slice_view", &[])
                .is_err()
            && reg
                .try_deserialize("base", "compact_arith_seq", &[])
                .is_err()
            && reg.try_deserialize("base", "constant_rep", &[]).is_err()
            && reg.try_deserialize("base", "deferred_coerce", &[]).is_err(),
        "AltRepRegistry::try_deserialize custom, none, and corrupt branches",
    )?;

    // 3. `RDS` `RdsValue::AltRepState` across `Xdr`, `NativeBinary`, `Ascii`, and truncated bytes
    let rds_attrs = RdsAttrs {
        class: Some(vec!["my_alt".to_owned()]),
        ..RdsAttrs::default()
    };
    let doc = RdsDocument {
        root: RdsValue::AltRepState {
            package_name: "base".to_owned(),
            class_name: "constant_rep".to_owned(),
            state: b2.backing.serialize_state()?.unwrap_or_default(),
            attrs: rds_attrs,
        },
        envs: Vec::new(),
    };
    for fmt in [
        RdsWireFormat::Xdr,
        RdsWireFormat::NativeBinary,
        RdsWireFormat::Ascii,
    ] {
        let wire = encode_rds(&doc, fmt, RdsFormatVersion::V3, CompressionKind::None);
        let decoded = decode_rds(&wire)?;
        ensure(decoded == doc, "RdsValue::AltRepState wire round-trip")?;
        if fmt == RdsWireFormat::NativeBinary {
            for cut in 1..wire.len() {
                ensure(
                    decode_rds(wire.get(..cut).unwrap_or(&[])).is_err(),
                    "truncated AltRepState RDS rejected",
                )?;
            }
        }
    }

    // 4. `ffi_tag_to_altrep_elem_kind` and `rook_ffi_*altrep*` C23 entrypoints
    for (tag, expected_kind) in [
        (RookFfiTypeTag::Logical, Some(VecElemKind::Logical)),
        (RookFfiTypeTag::Integer, Some(VecElemKind::Int)),
        (RookFfiTypeTag::Double, Some(VecElemKind::Double)),
        (RookFfiTypeTag::Character, Some(VecElemKind::Character)),
        (RookFfiTypeTag::Null, None),
        (RookFfiTypeTag::Complex, None),
        (RookFfiTypeTag::Raw, None),
        (RookFfiTypeTag::List, None),
        (RookFfiTypeTag::Other, None),
        (RookFfiTypeTag::Environment, None),
        (RookFfiTypeTag::Closure, None),
        (RookFfiTypeTag::S4, None),
        (RookFfiTypeTag::ExternalPtr, None),
        (RookFfiTypeTag::Symbol, None),
        (RookFfiTypeTag::Language, None),
    ] {
        ensure(
            ffi_tag_to_altrep_elem_kind(tag) == expected_kind,
            "ffi_tag_to_altrep_elem_kind exhaustive mapping",
        )?;
    }

    let mut port = AltRepFfiMockPort::new();
    let non_alt_h = port.arena.insert(None);
    let out_h = invoke_handle_kernel(&mut port, ffi_altrep_test_kernel, &[non_alt_h])?;
    ensure(!out_h.is_null(), "ffi_altrep_test_kernel succeeded")
}

/// C23 kernel exercising all `rook_ffi_*altrep*` entrypoints against [`AltRepFfiMockPort`].
///
/// # Arguments
/// * `ctx` - Active [`RookContext`] pointer.
/// * `argc` - Argument count (`1`).
/// * `argv` - Handle array (`[non_alt_h]`).
///
/// # Returns
/// Allocated `AltRep` [`RookHandle`] (`RookHandle::NULL` on any failure).
///
/// # Safety
/// Invoked via [`invoke_handle_kernel`] with valid `ctx` and `argv`.
unsafe extern "C" fn ffi_altrep_test_kernel(
    ctx: *mut RookContext,
    argc: usize,
    argv: *const RookHandle,
) -> RookHandle {
    if argc < 1 || argv.is_null() {
        return RookHandle::NULL;
    }
    // SAFETY: `argc >= 1` and `!argv.is_null()`.
    let non_alt_h = unsafe { *argv };
    let cname = b"ffi_seq";
    let pname = b"ffipkg";
    let bad_utf8 = [0xff_u8];
    let valid_def = RookAltRepClassDef {
        class_name_ptr: cname.as_ptr(),
        class_name_len: cname.len(),
        package_name_ptr: pname.as_ptr(),
        package_name_len: pname.len(),
        elem_type: RookFfiTypeTag::Double,
        known_no_na: true,
        sortedness: Sortedness::Increasing.to_u8(),
        get_f64: Some(c_get_f64_ok),
        get_i32: None,
        get_utf8: None,
        fast_sum_f64: None,
        extract_region_f64: None,
    };
    if !format!("{valid_def:?}").contains("RookAltRepClassDef") {
        return RookHandle::NULL;
    }
    let mut out_cid: u32 = 0;

    // SAFETY: All stack pointers and `ctx` are valid for this synchronous kernel.
    unsafe {
        let null_guards_ok = rook_ffi_register_altrep_class(
            core::ptr::null_mut(),
            &raw const valid_def,
            &raw mut out_cid,
        ) == RookFfiStatus::NullContext
            && rook_ffi_register_altrep_class(ctx, core::ptr::null(), &raw mut out_cid)
                == RookFfiStatus::NullContext
            && rook_ffi_register_altrep_class(ctx, &raw const valid_def, core::ptr::null_mut())
                == RookFfiStatus::NullContext;
        if !null_guards_ok {
            return RookHandle::NULL;
        }

        let bad_type_def = RookAltRepClassDef {
            elem_type: RookFfiTypeTag::Complex,
            ..valid_def
        };
        let bad_cname_def = RookAltRepClassDef {
            class_name_ptr: bad_utf8.as_ptr(),
            class_name_len: 1,
            ..valid_def
        };
        let bad_pname_def = RookAltRepClassDef {
            package_name_ptr: bad_utf8.as_ptr(),
            package_name_len: 1,
            ..valid_def
        };
        let empty_name_def = RookAltRepClassDef {
            class_name_len: 0,
            ..valid_def
        };
        let reg_checks_ok =
            rook_ffi_register_altrep_class(ctx, &raw const bad_type_def, &raw mut out_cid)
                == RookFfiStatus::TypeMismatch
                && rook_ffi_register_altrep_class(ctx, &raw const bad_cname_def, &raw mut out_cid)
                    == RookFfiStatus::EvalError
                && rook_ffi_register_altrep_class(ctx, &raw const bad_pname_def, &raw mut out_cid)
                    == RookFfiStatus::EvalError
                && rook_ffi_register_altrep_class(ctx, &raw const empty_name_def, &raw mut out_cid)
                    == RookFfiStatus::EvalError
                && rook_ffi_register_altrep_class(ctx, &raw const valid_def, &raw mut out_cid)
                    == RookFfiStatus::Ok
                && out_cid >= 5;
        if !reg_checks_ok {
            return RookHandle::NULL;
        }

        let make_guards_ok = rook_ffi_make_altrep(
            core::ptr::null_mut(),
            out_cid,
            4,
            core::ptr::null_mut(),
            None,
        )
        .is_null()
            && rook_ffi_make_altrep(ctx, 0, 4, core::ptr::null_mut(), None).is_null()
            && rook_ffi_make_altrep(ctx, 999, 4, core::ptr::null_mut(), None).is_null();
        if !make_guards_ok {
            return RookHandle::NULL;
        }
        rook_rt::rook_ffi_clear_error(ctx);
        let alt_h = rook_ffi_make_altrep(ctx, out_cid, 4, core::ptr::null_mut(), None);
        if alt_h.is_null() {
            return RookHandle::NULL;
        }

        let query_ok = !rook_ffi_is_altrep(core::ptr::null(), alt_h)
            && !rook_ffi_is_altrep(ctx.cast_const(), RookHandle::NULL)
            && !rook_ffi_is_altrep(ctx.cast_const(), non_alt_h)
            && rook_ffi_is_altrep(ctx.cast_const(), alt_h)
            && rook_ffi_altrep_class_id(core::ptr::null(), alt_h) == 0
            && rook_ffi_altrep_class_id(ctx.cast_const(), RookHandle::NULL) == 0
            && rook_ffi_altrep_class_id(ctx.cast_const(), non_alt_h) == 0
            && rook_ffi_altrep_class_id(ctx.cast_const(), alt_h) == out_cid;
        if !query_ok {
            return RookHandle::NULL;
        }
        alt_h
    }
}
