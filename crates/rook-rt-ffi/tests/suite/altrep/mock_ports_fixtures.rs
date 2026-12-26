// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Mock `C23` foreign `AltRep` callbacks, [`CustomKindBacking`], and [`AltRepFfiMockPort`] fixtures.

use core::ffi::c_void;
use rook_core::{AltRepClassId, RDouble, RInteger, RLogical};
use rook_error::{RookError, RookResult};
use rook_rt_core::abi::VecElemKind;
use rook_rt_core::heap::VecData;
use rook_rt_ffi::{
    AltRepBacking, AltRepRegistry, FfiHandleArena, FfiSessionPort, RookAltRepClassVtable,
    RookExtPtrFinalizerFn, RookFfiComplex, RookFfiStatus, RookFfiTypeTag, RookFfiUtf8View,
    RookHandle, RookPinScope, Sortedness, u64_to_f64_lossless_hi_lo,
};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Counter tracking deterministic C23 `ForeignCAltRepBacking` state finalizer calls.
pub(super) static FOREIGN_STATE_DROPS: AtomicUsize = AtomicUsize::new(0);

/// Increments [`FOREIGN_STATE_DROPS`] when a `ForeignCAltRepBacking` drops.
///
/// # Safety
/// Safe atomic increment independent of pointer dereferencing.
pub(super) unsafe extern "C" fn record_foreign_state_drop(_: *mut c_void) {
    let _ = FOREIGN_STATE_DROPS.fetch_add(1, Ordering::Relaxed);
}

/// Foreign `get_f64` callback returning `10.0 + idx_0` (or `NA_real_` at `idx_0 == 2`).
///
/// # Arguments
/// * `idx_0` - Zero-based element index.
/// * `out_val` - Output `f64` pointer.
/// # Returns
/// [`RookFfiStatus::Ok`].
/// # Safety
/// `out_val` must point to a writable `f64`.
pub(super) unsafe extern "C" fn c_get_f64_ok(
    _: *const c_void,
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
/// # Returns
/// [`RookFfiStatus::EvalError`].
/// # Safety
/// No pointer dereference performed.
pub(super) const unsafe extern "C" fn c_get_f64_err(
    _: *const c_void,
    _: u64,
    _: *mut f64,
) -> RookFfiStatus {
    RookFfiStatus::EvalError
}

/// Foreign `get_i32` callback returning `100 + idx_0` (or `NA_integer_` at `idx_0 == 1`).
///
/// # Arguments
/// * `idx_0` - Zero-based element index.
/// * `out_val` - Output `i32` pointer.
/// # Returns
/// [`RookFfiStatus::Ok`].
/// # Safety
/// `out_val` must point to a writable `i32`.
pub(super) unsafe extern "C" fn c_get_i32_ok(
    _: *const c_void,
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
/// # Returns
/// [`RookFfiStatus::EvalError`].
/// # Safety
/// No pointer dereference performed.
pub(super) const unsafe extern "C" fn c_get_i32_err(
    _: *const c_void,
    _: u64,
    _: *mut i32,
) -> RookFfiStatus {
    RookFfiStatus::EvalError
}

/// Static UTF-8 literal returned by [`c_get_utf8_modes`].
static SAMPLE_UTF8: &[u8] = b"alpha";

/// Foreign `get_utf8` callback covering valid bytes (`0`), `is_na` (`1`), zero-len (`2`), and null (`3`).
///
/// # Arguments
/// * `idx_0` - Zero-based element index selecting the test mode.
/// * `out_view` - Output [`RookFfiUtf8View`] pointer.
/// # Returns
/// [`RookFfiStatus::Ok`].
/// # Safety
/// `out_view` must point to a writable [`RookFfiUtf8View`].
pub(super) unsafe extern "C" fn c_get_utf8_modes(
    _: *const c_void,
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
/// # Returns
/// [`RookFfiStatus::EvalError`].
/// # Safety
/// No pointer dereference performed.
pub(super) const unsafe extern "C" fn c_get_utf8_err(
    _: *const c_void,
    _: u64,
    _: *mut RookFfiUtf8View,
) -> RookFfiStatus {
    RookFfiStatus::EvalError
}

/// Foreign `fast_sum_f64` callback returning `true` when `na_rm` is `true`.
///
/// # Arguments
/// * `na_rm` - Missing-value removal flag.
/// * `out_sum` - Output sum pointer.
/// # Returns
/// `true` when `na_rm` is set, else `false`.
/// # Safety
/// `out_sum` must point to a writable `f64`.
pub(super) unsafe extern "C" fn c_fast_sum_cond(
    _: *const c_void,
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
/// * `start_0` - Zero-based starting offset.
/// * `out_buf` - Destination `f64` buffer.
/// * `count` - Maximum elements requested.
/// * `out_written` - Output written element count.
/// # Returns
/// [`RookFfiStatus::Ok`].
/// # Safety
/// `out_buf` must have capacity `count`, and `out_written` must be valid.
pub(super) unsafe extern "C" fn c_extract_region_ok(
    _: *const c_void,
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
/// # Returns
/// [`RookFfiStatus::EvalError`].
/// # Safety
/// No pointer dereference performed.
pub(super) const unsafe extern "C" fn c_extract_region_err(
    _: *const c_void,
    _: u64,
    _: *mut f64,
    _: usize,
    _: *mut usize,
) -> RookFfiStatus {
    RookFfiStatus::EvalError
}

/// Synthetic [`AltRepBacking`] testing arbitrary [`VecElemKind`]s and failing `get_str`.
#[derive(Debug)]
pub(super) struct CustomKindBacking {
    /// Logical element kind.
    pub(super) kind: VecElemKind,
    /// Logical length.
    pub(super) len: u64,
    /// Whether `get_str` should return an error.
    pub(super) fail_str: bool,
}

impl AltRepBacking for CustomKindBacking {
    /// Returns `self.len`.
    fn len(&self) -> u64 {
        self.len
    }

    /// Returns `self.kind`.
    fn elem_kind(&self) -> VecElemKind {
        self.kind
    }

    /// Returns `true`.
    fn is_known_no_na(&self) -> bool {
        true
    }

    /// Returns [`Sortedness::Unknown`].
    fn is_sorted(&self) -> Sortedness {
        Sortedness::Unknown
    }

    /// Returns `RDouble::ONE`.
    ///
    /// # Returns
    /// `Ok(RDouble::ONE)`.
    /// # Errors
    /// Infallible in mock.
    fn get_f64(&self, _: u64) -> RookResult<RDouble> {
        Ok(RDouble::ONE)
    }

    /// Returns `RInteger::ONE`.
    ///
    /// # Returns
    /// `Ok(RInteger::ONE)`.
    /// # Errors
    /// Infallible in mock.
    fn get_i32(&self, _: u64) -> RookResult<RInteger> {
        Ok(RInteger::ONE)
    }

    /// Returns `"x"` or an injected [`RookError::Runtime`] when `self.fail_str` is set.
    ///
    /// # Returns
    /// `Some("x")` or `Err`.
    /// # Errors
    /// Returns [`RookError::Runtime`] when `self.fail_str` is `true`.
    fn get_str(&self, _: u64) -> RookResult<Option<String>> {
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
    fn fast_sum_f64(&self, _: bool) -> Option<RDouble> {
        None
    }

    /// Returns `None`.
    fn fast_min_max_f64(&self) -> Option<(RDouble, RDouble)> {
        None
    }

    /// Returns `Ok(0)`.
    ///
    /// # Returns
    /// `Ok(0)`.
    /// # Errors
    /// Infallible.
    fn extract_region_f64(&self, _: u64, _: &mut [RDouble]) -> RookResult<usize> {
        Ok(0)
    }

    /// Returns empty `VecData::Double`.
    ///
    /// # Returns
    /// `Ok(VecData::Double(Vec::new()))`.
    /// # Errors
    /// Infallible.
    fn materialize(&self) -> RookResult<VecData> {
        Ok(VecData::Double(Vec::new()))
    }

    /// Serializes a 1-byte state `[1]`.
    ///
    /// # Returns
    /// `Ok(Some(vec![1]))`.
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
/// # Returns
/// Reconstructed [`AltRepBacking`].
/// # Errors
/// Returns [`RookError::Runtime`] when `bytes != [1]`.
pub(super) fn deser_custom_kind(bytes: &[u8]) -> RookResult<Rc<dyn AltRepBacking>> {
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

/// Minimal [`FfiSessionPort`] testing `rook_ffi_*altrep*` entrypoints in `rook-rt-ffi::ffi_handle`.
pub(super) struct AltRepFfiMockPort {
    /// Handle arena storing optional `AltRepClassId` (`None` = regular non-AltRep vector).
    pub(super) arena: FfiHandleArena<Option<AltRepClassId>>,
    /// Session `AltRep` registry.
    registry: AltRepRegistry,
}

impl AltRepFfiMockPort {
    /// Creates a new [`AltRepFfiMockPort`].
    ///
    /// # Returns
    /// Fresh [`AltRepFfiMockPort`].
    pub(super) fn new() -> Self {
        Self {
            arena: FfiHandleArena::new(),
            registry: AltRepRegistry::new(),
        }
    }
}

impl FfiSessionPort for AltRepFfiMockPort {
    /// Pushes a pin scope.
    fn scope_push(&mut self) -> RookPinScope {
        self.arena.scope_push()
    }
    /// Pops a pin scope.
    ///
    /// # Arguments
    /// * `s` - Scope.
    /// * `e` - Escape handle.
    /// # Returns
    /// Escaped handle.
    /// # Errors
    /// Propagates scope mismatch.
    fn scope_pop(&mut self, s: RookPinScope, e: RookHandle) -> RookResult<RookHandle> {
        Ok(self.arena.scope_pop(s, e)?.0)
    }
    /// Checks handle liveness (`# Arguments`: `h`).
    fn handle_is_valid(&self, h: RookHandle) -> bool {
        self.arena.contains(h)
    }
    /// Stub (`# Returns`: `Double`, `# Errors`: infallible).
    fn handle_type(&self, _: RookHandle) -> RookResult<RookFfiTypeTag> {
        Ok(RookFfiTypeTag::Double)
    }
    /// Stub (`# Returns`: `0`, `# Errors`: infallible).
    fn handle_len(&self, _: RookHandle) -> RookResult<u64> {
        Ok(0)
    }
    /// Stub (`# Returns`: `1`, `# Errors`: infallible).
    fn cow_refcount(&self, _: RookHandle) -> RookResult<u32> {
        Ok(1)
    }
    /// Stub (`# Returns`: `true`, `# Errors`: infallible).
    fn is_no_na_dbl(&self, _: RookHandle) -> RookResult<bool> {
        Ok(true)
    }
    /// Stub (`# Arguments`: `h`, `# Returns`: `h`, `# Errors`: infallible).
    fn clone_value(&mut self, h: RookHandle) -> RookResult<RookHandle> {
        Ok(h)
    }
    /// Stub (`# Returns`: null, `# Errors`: infallible).
    fn ro_dbl_ptr(&mut self, _: RookHandle) -> RookResult<*const f64> {
        Ok(core::ptr::null())
    }
    /// Stub (`# Returns`: null, `# Errors`: infallible).
    fn ro_int_ptr(&mut self, _: RookHandle) -> RookResult<*const i32> {
        Ok(core::ptr::null())
    }
    /// Stub (`# Returns`: null, `# Errors`: infallible).
    fn ro_lgl_ptr(&mut self, _: RookHandle) -> RookResult<*const u8> {
        Ok(core::ptr::null())
    }
    /// Stub (`# Returns`: null, `# Errors`: infallible).
    fn ro_raw_ptr(&mut self, _: RookHandle) -> RookResult<*const u8> {
        Ok(core::ptr::null())
    }
    /// Stub (`# Returns`: null, `# Errors`: infallible).
    fn ro_cplx_ptr(&mut self, _: RookHandle) -> RookResult<*const RookFfiComplex> {
        Ok(core::ptr::null())
    }
    /// Stub (`# Returns`: null, `# Errors`: infallible).
    fn compat_lgl_i32_ptr(&mut self, _: RookHandle) -> RookResult<*mut i32> {
        Ok(core::ptr::null_mut())
    }
    /// Stub (`# Returns`: null, `# Errors`: infallible).
    fn rw_dbl_ptr(&mut self, _: RookHandle) -> RookResult<*mut f64> {
        Ok(core::ptr::null_mut())
    }
    /// Stub (`# Returns`: null, `# Errors`: infallible).
    fn rw_int_ptr(&mut self, _: RookHandle) -> RookResult<*mut i32> {
        Ok(core::ptr::null_mut())
    }
    /// Stub (`# Returns`: null, `# Errors`: infallible).
    fn rw_raw_ptr(&mut self, _: RookHandle) -> RookResult<*mut u8> {
        Ok(core::ptr::null_mut())
    }
    /// Stub (`# Returns`: null, `# Errors`: infallible).
    fn rw_cplx_ptr(&mut self, _: RookHandle) -> RookResult<*mut RookFfiComplex> {
        Ok(core::ptr::null_mut())
    }
    /// Stub returning null double allocation.
    fn new_dbl(&mut self, _: usize) -> (RookHandle, *mut f64) {
        (RookHandle::NULL, core::ptr::null_mut())
    }
    /// Stub returning null integer allocation.
    fn new_int(&mut self, _: usize) -> (RookHandle, *mut i32) {
        (RookHandle::NULL, core::ptr::null_mut())
    }
    /// Stub returning null logical allocation.
    fn new_lgl(&mut self, _: usize) -> RookHandle {
        RookHandle::NULL
    }
    /// Stub (`# Returns`: `Ok(())`, `# Errors`: infallible).
    fn set_lgl_elem(&mut self, _: RookHandle, _: usize, _: RLogical) -> RookResult<()> {
        Ok(())
    }
    /// Stub returning null raw allocation.
    fn new_raw(&mut self, _: usize) -> (RookHandle, *mut u8) {
        (RookHandle::NULL, core::ptr::null_mut())
    }
    /// Stub returning null complex allocation.
    fn new_cplx(&mut self, _: usize) -> (RookHandle, *mut RookFfiComplex) {
        (RookHandle::NULL, core::ptr::null_mut())
    }
    /// Stub returning null character allocation.
    fn new_chr(&mut self, _: usize) -> RookHandle {
        RookHandle::NULL
    }
    /// Stub (`# Returns`: default UTF-8 view, `# Errors`: infallible).
    fn str_utf8_view(&self, _: RookHandle, _: usize) -> RookResult<RookFfiUtf8View> {
        Ok(RookFfiUtf8View::default())
    }
    /// Stub (`# Returns`: `Ok(())`, `# Errors`: infallible).
    fn set_str_elem(&mut self, _: RookHandle, _: usize, _: Option<&str>) -> RookResult<()> {
        Ok(())
    }
    /// Stub returning null list allocation.
    fn new_list(&mut self, _: usize) -> RookHandle {
        RookHandle::NULL
    }
    /// Stub (`# Returns`: null handle, `# Errors`: infallible).
    fn list_get(&mut self, _: RookHandle, _: usize) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }
    /// Stub (`# Returns`: `Ok(())`, `# Errors`: infallible).
    fn list_set(&mut self, _: RookHandle, _: usize, _: RookHandle) -> RookResult<()> {
        Ok(())
    }
    /// Stub returning null scalar string.
    fn scalar_str(&mut self, _: Option<&str>) -> RookHandle {
        RookHandle::NULL
    }
    /// Stub (`# Returns`: null handle, `# Errors`: infallible).
    fn get_attr(&mut self, _: RookHandle, _: &str) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }
    /// Stub (`# Returns`: `Ok(())`, `# Errors`: infallible).
    fn set_attr(&mut self, _: RookHandle, _: &str, _: RookHandle) -> RookResult<()> {
        Ok(())
    }
    /// Stub (`# Returns`: null handle, `# Errors`: infallible).
    fn call_closure(&mut self, _: RookHandle, _: &[RookHandle]) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }
    /// Stub returning null `.GlobalEnv`.
    fn global_env(&mut self) -> RookHandle {
        RookHandle::NULL
    }
    /// Stub (`# Returns`: null handle, `# Errors`: infallible).
    fn env_get(&mut self, _: RookHandle, _: &str, _: bool) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }
    /// Stub (`# Returns`: `Ok(())`, `# Errors`: infallible).
    fn env_set(&mut self, _: RookHandle, _: &str, _: RookHandle) -> RookResult<()> {
        Ok(())
    }
    /// Stub (`# Returns`: null handle, `# Errors`: infallible).
    fn s4_get_slot(&mut self, _: RookHandle, _: &str) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }
    /// Stub (`# Returns`: `Ok(())`, `# Errors`: infallible).
    fn s4_set_slot(&mut self, _: RookHandle, _: &str, _: RookHandle) -> RookResult<()> {
        Ok(())
    }
    /// Stub (`# Returns`: null handle, `# Errors`: infallible).
    fn make_extptr(
        &mut self,
        _: *mut c_void,
        _: RookHandle,
        _: RookHandle,
        _: Option<RookExtPtrFinalizerFn>,
    ) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }
    /// Stub (`# Returns`: null pointer, `# Errors`: infallible).
    fn extptr_addr(&self, _: RookHandle) -> RookResult<*mut c_void> {
        Ok(core::ptr::null_mut())
    }
    /// Stub (`# Returns`: `Ok(())`, `# Errors`: infallible).
    fn extptr_clear(&mut self, _: RookHandle) -> RookResult<()> {
        Ok(())
    }
    /// Stub (`# Returns`: null handle, `# Errors`: infallible).
    fn extptr_tag(&mut self, _: RookHandle) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }
    /// Stub (`# Returns`: null handle, `# Errors`: infallible).
    fn extptr_prot(&mut self, _: RookHandle) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }
    /// Registers a foreign C23 `AltRep` class in `self.registry`.
    ///
    /// # Arguments
    /// * `class_name` - Class name.
    /// * `package_name` - Package name.
    /// * `vtable` - Foreign vtable.
    /// # Returns
    /// Assigned [`AltRepClassId`].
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
    /// # Returns
    /// Allocated [`RookHandle`].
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
    /// # Returns
    /// `true` when `AltRep`.
    /// # Errors
    /// Propagates stale handle errors.
    fn is_altrep(&self, h: RookHandle) -> RookResult<bool> {
        Ok(self.arena.get(h)?.is_some())
    }
    /// Returns the raw `u32` class id of `h` (`0` when not `AltRep`).
    ///
    /// # Arguments
    /// * `h` - Target handle.
    /// # Returns
    /// Raw class id.
    /// # Errors
    /// Propagates stale handle errors.
    fn altrep_class_id(&self, h: RookHandle) -> RookResult<u32> {
        Ok(self.arena.get(h)?.map_or(0, AltRepClassId::raw))
    }
    /// Stub (`# Returns`: `Ok(())`, `# Errors`: infallible).
    fn sync_dirty_buffers(&mut self) -> RookResult<()> {
        Ok(())
    }
}
