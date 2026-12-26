// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `C23` foreign `AltRep` callback vtable ([`RookAltRepClassVtable`]) and [`ForeignCAltRepBacking`].

use super::{
    AltRepBacking, ReadOnlySliceViewAltRep, Sortedness, check_altrep_bounds, check_materialize_cap,
    rdouble_to_rinteger_lossy,
};
use crate::ffi_handle::{RookExtPtrFinalizerFn, RookFfiStatus, RookFfiUtf8View};
use core::ffi::c_void;
use core::fmt;
use rook_core::{AltRepClassId, AltRepInstanceId, InternedStr, RDouble, RInteger, SymbolId};
use rook_error::{RookError, RookResult};
use rook_rt_core::abi::VecElemKind;
use rook_rt_core::heap::VecData;
use std::rc::Rc;

/// `C23` callback reading one `double` element at `idx_0` from foreign `AltRep` `state`.
pub type RookAltRepGetF64Fn =
    unsafe extern "C" fn(state: *const c_void, idx_0: u64, out_val: *mut f64) -> RookFfiStatus;

/// `C23` callback reading one `int32_t` element at `idx_0` from foreign `AltRep` `state`.
pub type RookAltRepGetI32Fn =
    unsafe extern "C" fn(state: *const c_void, idx_0: u64, out_val: *mut i32) -> RookFfiStatus;

/// `C23` callback reading one UTF-8 string view at `idx_0` from foreign `AltRep` `state`.
pub type RookAltRepGetUtf8Fn = unsafe extern "C" fn(
    state: *const c_void,
    idx_0: u64,
    out_view: *mut RookFfiUtf8View,
) -> RookFfiStatus;

/// `C23` optional fast `sum(x, na.rm)` callback returning `true` when computed in `O(1)`.
pub type RookAltRepFastSumF64Fn =
    unsafe extern "C" fn(state: *const c_void, na_rm: bool, out_sum: *mut f64) -> bool;

/// `C23` optional region extraction callback copying up to `count` `double`s starting at `start_0`.
pub type RookAltRepExtractRegionF64Fn = unsafe extern "C" fn(
    state: *const c_void,
    start_0: u64,
    out_buf: *mut f64,
    count: usize,
    out_written: *mut usize,
) -> RookFfiStatus;

/// `#[repr(C)]` `C23` foreign `AltRep` class method table (`rook_ffi_register_altrep_class`).
#[derive(Clone, Copy)]
#[repr(C)]
pub struct RookAltRepClassVtable {
    /// Logical element kind (`VecElemKind::Int`, `Double`, `Character`, `Logical`).
    pub elem_kind: VecElemKind,
    /// Static `NO_NA` guarantee (`true` when instances never produce `NA`/`NaN`).
    pub known_no_na: bool,
    /// Static [`Sortedness`] discriminant (`0..=5`).
    pub sortedness: u8,
    /// Optional `double` element getter.
    pub get_f64: Option<RookAltRepGetF64Fn>,
    /// Optional `int32_t` element getter.
    pub get_i32: Option<RookAltRepGetI32Fn>,
    /// Optional UTF-8 `character` element getter.
    pub get_utf8: Option<RookAltRepGetUtf8Fn>,
    /// Optional `O(1)` fast sum callback.
    pub fast_sum_f64: Option<RookAltRepFastSumF64Fn>,
    /// Optional contiguous `double` region extractor.
    pub extract_region_f64: Option<RookAltRepExtractRegionF64Fn>,
}

impl fmt::Debug for RookAltRepClassVtable {
    /// Formats [`RookAltRepClassVtable`] metadata without raw function pointers.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RookAltRepClassVtable")
            .field("elem_kind", &self.elem_kind)
            .field("known_no_na", &self.known_no_na)
            .field("sortedness", &self.sortedness)
            .finish_non_exhaustive()
    }
}

/// Foreign `C23` [`AltRepBacking`] invoking registered [`RookAltRepClassVtable`] callbacks.
///
/// Executes its deterministic `state_finalizer` at most once on drop.
pub struct ForeignCAltRepBacking {
    /// Logical 64-bit element length.
    pub len: u64,
    /// Opaque foreign pointer address (`usize` provenance).
    pub state_addr: usize,
    /// Registered C23 callback vtable.
    pub vtable: RookAltRepClassVtable,
    /// Optional deterministic C finalizer freeing `state_addr` once all references drop.
    pub state_finalizer: Option<RookExtPtrFinalizerFn>,
}

impl fmt::Debug for ForeignCAltRepBacking {
    /// Formats [`ForeignCAltRepBacking`] without raw function addresses.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ForeignCAltRepBacking")
            .field("len", &self.len)
            .field("state_addr", &self.state_addr)
            .field("vtable", &self.vtable)
            .finish_non_exhaustive()
    }
}

impl Drop for ForeignCAltRepBacking {
    /// Invokes `state_finalizer` deterministically at most once when the backing drops.
    fn drop(&mut self) {
        if let Some(fin) = self.state_finalizer.take() {
            let ptr = core::ptr::with_exposed_provenance_mut::<c_void>(self.state_addr);
            // SAFETY: `fin` was supplied alongside `state_addr` when constructing this foreign AltRep instance.
            unsafe { fin(ptr) };
        }
    }
}

impl ForeignCAltRepBacking {
    /// Materializes a character foreign `AltRep` into `Vec<Option<String>>`.
    ///
    /// # Returns
    /// Materialized string vector.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `len` exceeds materialization limits or `get_str` fails.
    pub fn materialize_strings(&self) -> RookResult<Vec<Option<String>>> {
        let cap = check_materialize_cap(self.len)?;
        let mut out = Vec::with_capacity(cap);
        for k in 0..self.len {
            out.push(self.get_str(k)?);
        }
        Ok(out)
    }

    /// Reconstructs the `*const c_void` state pointer passed to `C23` callbacks.
    ///
    /// # Returns
    /// Const void state pointer.
    #[must_use]
    const fn raw_state_ptr(&self) -> *const c_void {
        core::ptr::with_exposed_provenance::<c_void>(self.state_addr)
    }
}

impl AltRepBacking for ForeignCAltRepBacking {
    /// Returns the logical 64-bit length supplied to `rook_ffi_make_altrep`.
    ///
    /// # Returns
    /// Element count (`u64`).
    fn len(&self) -> u64 {
        self.len
    }

    /// Returns the [`VecElemKind`] configured in `self.vtable`.
    ///
    /// # Returns
    /// [`VecElemKind`].
    fn elem_kind(&self) -> VecElemKind {
        self.vtable.elem_kind
    }

    /// Returns the static `known_no_na` flag configured in `self.vtable`.
    ///
    /// # Returns
    /// `true` when `NO_NA` is guaranteed by the foreign class.
    fn is_known_no_na(&self) -> bool {
        self.vtable.known_no_na
    }

    /// Decodes the `u8` `sortedness` field from `self.vtable`.
    ///
    /// # Returns
    /// [`Sortedness`].
    fn is_sorted(&self) -> Sortedness {
        Sortedness::from_u8(self.vtable.sortedness)
    }

    /// Invokes `vtable.get_f64` (or falls back to widening `vtable.get_i32`).
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index.
    ///
    /// # Returns
    /// [`RDouble`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on out-of-bounds `idx_0` or non-`Ok` callback status.
    fn get_f64(&self, idx_0: u64) -> RookResult<RDouble> {
        check_altrep_bounds(idx_0, self.len)?;
        if let Some(cb) = self.vtable.get_f64 {
            let mut val = 0.0_f64;
            // SAFETY: `cb` is a registered C23 `RookAltRepGetF64Fn` and `&mut val` is valid.
            let st = unsafe { cb(self.raw_state_ptr(), idx_0, &raw mut val) };
            if st != RookFfiStatus::Ok {
                return Err(RookError::Runtime {
                    message: format!("foreign AltRep get_f64 failed with status {st:?}"),
                    span: None,
                });
            }
            return Ok(RDouble::from_raw_bits_normalized(val.to_bits()));
        }
        Ok(self.get_i32(idx_0)?.to_r_double())
    }

    /// Invokes `vtable.get_i32` (or falls back to truncating `vtable.get_f64`).
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index.
    ///
    /// # Returns
    /// [`RInteger`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on out-of-bounds `idx_0`, missing getters, or status error.
    fn get_i32(&self, idx_0: u64) -> RookResult<RInteger> {
        check_altrep_bounds(idx_0, self.len)?;
        if let Some(cb) = self.vtable.get_i32 {
            let mut val = 0_i32;
            // SAFETY: `cb` is a registered C23 `RookAltRepGetI32Fn` and `&mut val` is valid.
            let st = unsafe { cb(self.raw_state_ptr(), idx_0, &raw mut val) };
            if st != RookFfiStatus::Ok {
                return Err(RookError::Runtime {
                    message: format!("foreign AltRep get_i32 failed with status {st:?}"),
                    span: None,
                });
            }
            return Ok(RInteger::from_raw_abi(val));
        }
        if self.vtable.get_f64.is_some() {
            return Ok(rdouble_to_rinteger_lossy(self.get_f64(idx_0)?));
        }
        Err(RookError::Runtime {
            message: "foreign AltRep class provides neither get_i32 nor get_f64".to_owned(),
            span: None,
        })
    }

    /// Invokes `vtable.get_utf8` (or formats `get_i32`/`get_f64` when `get_utf8` is omitted).
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index.
    ///
    /// # Returns
    /// `Option<String>` (`None` for `NA`).
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on out-of-bounds `idx_0` or foreign status error.
    fn get_str(&self, idx_0: u64) -> RookResult<Option<String>> {
        check_altrep_bounds(idx_0, self.len)?;
        if let Some(cb) = self.vtable.get_utf8 {
            let mut view = RookFfiUtf8View::default();
            // SAFETY: `cb` is a registered C23 `RookAltRepGetUtf8Fn` and `&mut view` is valid.
            let st = unsafe { cb(self.raw_state_ptr(), idx_0, &raw mut view) };
            if st != RookFfiStatus::Ok {
                return Err(RookError::Runtime {
                    message: format!("foreign AltRep get_utf8 failed with status {st:?}"),
                    span: None,
                });
            }
            if view.is_na {
                return Ok(None);
            }
            if view.len == 0 || view.ptr.is_null() {
                return Ok(Some(String::new()));
            }
            // SAFETY: Foreign callback guarantees `view.ptr` points to `view.len` readable bytes during the call.
            let bytes = unsafe { core::slice::from_raw_parts(view.ptr, view.len) };
            return Ok(Some(String::from_utf8_lossy(bytes).into_owned()));
        }
        match self.vtable.elem_kind {
            VecElemKind::Int | VecElemKind::Logical => {
                Ok(self.get_i32(idx_0)?.to_finite_i32().map(|v| v.to_string()))
            }
            VecElemKind::Double
            | VecElemKind::Complex
            | VecElemKind::Raw
            | VecElemKind::Character
            | VecElemKind::List => {
                let d = self.get_f64(idx_0)?;
                Ok((!d.is_na_real()).then(|| format!("{}", d.to_f64())))
            }
        }
    }

    /// Invokes optional `vtable.fast_sum_f64`.
    ///
    /// # Arguments
    /// * `na_rm` - Whether missing values should be skipped.
    ///
    /// # Returns
    /// `Some(RDouble)` if the foreign callback returns `true`, else `None`.
    fn fast_sum_f64(&self, na_rm: bool) -> Option<RDouble> {
        let cb = self.vtable.fast_sum_f64?;
        let mut sum = 0.0_f64;
        // SAFETY: `cb` is a registered C23 `RookAltRepFastSumF64Fn` and `&mut sum` is valid.
        let ok = unsafe { cb(self.raw_state_ptr(), na_rm, &raw mut sum) };
        ok.then(|| RDouble::from_raw_bits_normalized(sum.to_bits()))
    }

    /// Returns `None` so `min`/`max` stream through [`Self::extract_region_f64`].
    ///
    /// # Returns
    /// `None`.
    fn fast_min_max_f64(&self) -> Option<(RDouble, RDouble)> {
        None
    }

    /// Invokes `vtable.extract_region_f64` when provided, or loops over [`Self::get_f64`].
    ///
    /// # Arguments
    /// * `start_0` - Zero-based starting index.
    /// * `out` - Destination slice.
    ///
    /// # Returns
    /// Number of elements written.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on non-`Ok` foreign callback status.
    fn extract_region_f64(&self, start_0: u64, out: &mut [RDouble]) -> RookResult<usize> {
        if start_0 >= self.len || out.is_empty() {
            return Ok(0);
        }
        let avail = usize::try_from(self.len.saturating_sub(start_0)).unwrap_or(usize::MAX);
        let take = out.len().min(avail);
        if let Some(cb) = self.vtable.extract_region_f64 {
            let mut written: usize = 0;
            // SAFETY: `RDouble` is `#[repr(transparent)]` over `u64` (8-byte `f64` layout), and `take <= out.len()`.
            let st = unsafe {
                cb(
                    self.raw_state_ptr(),
                    start_0,
                    out.as_mut_ptr().cast::<f64>(),
                    take,
                    &raw mut written,
                )
            };
            if st != RookFfiStatus::Ok {
                return Err(RookError::Runtime {
                    message: format!("foreign AltRep extract_region_f64 failed: {st:?}"),
                    span: None,
                });
            }
            let clamped = written.min(take);
            for slot in out.iter_mut().take(clamped) {
                *slot = RDouble::from_raw_bits_normalized(slot.to_bits());
            }
            return Ok(clamped);
        }
        for (offset, slot) in out.iter_mut().take(take).enumerate() {
            let idx = start_0.saturating_add(u64::try_from(offset).unwrap_or(0));
            *slot = self.get_f64(idx)?;
        }
        Ok(take)
    }

    /// Materializes the foreign `AltRep` vector into an owned [`VecData`].
    ///
    /// # Returns
    /// Materialized [`VecData`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `self.len` exceeds materialization bounds or getters fail.
    fn materialize(&self) -> RookResult<VecData> {
        let cap = check_materialize_cap(self.len)?;
        match self.vtable.elem_kind {
            VecElemKind::Int => {
                let mut out = Vec::with_capacity(cap);
                for k in 0..self.len {
                    out.push(self.get_i32(k)?);
                }
                Ok(VecData::Int(out))
            }
            VecElemKind::Logical => {
                let mut out = Vec::with_capacity(cap);
                for k in 0..self.len {
                    out.push(self.get_i32(k)?.to_r_logical());
                }
                Ok(VecData::Logical(out))
            }
            VecElemKind::Character => {
                let mut out = Vec::with_capacity(cap);
                for k in 0..self.len {
                    let item = if self.get_str(k)?.is_some() {
                        InternedStr::Present(SymbolId::MIN)
                    } else {
                        InternedStr::Na
                    };
                    out.push(item);
                }
                Ok(VecData::Character(out))
            }
            VecElemKind::Double | VecElemKind::Complex | VecElemKind::Raw | VecElemKind::List => {
                let mut out = Vec::with_capacity(cap);
                for k in 0..self.len {
                    out.push(self.get_f64(k)?);
                }
                Ok(VecData::Double(out))
            }
        }
    }

    /// Returns `Ok(None)` so foreign `C23` `AltRep` instances serialize materialized elements.
    ///
    /// # Returns
    /// `Ok(None)`.
    ///
    /// # Errors
    /// Infallible (`Ok`).
    fn serialize_state(&self) -> RookResult<Option<Vec<u8>>> {
        Ok(None)
    }
}

/// Strongly-typed virtual vector pairing provenance metadata and polymorphic [`AltRepBacking`].
#[derive(Debug, Clone)]
pub struct AltRepVector {
    /// Monotonic 1-based instance identifier.
    pub instance_id: AltRepInstanceId,
    /// Registered 1-based class descriptor identifier.
    pub class_id: AltRepClassId,
    /// Class name (e.g. `"compact_arith_seq"`, `"constant_rep"`, `"deferred_coerce"`).
    pub class_name: String,
    /// Owning package or embedder namespace name (e.g. `"base"`).
    pub package_name: String,
    /// Shared virtual backing implementation.
    pub backing: Rc<dyn AltRepBacking>,
    /// Optional zero-copy `&[RDouble]` extractor when backed by [`ReadOnlySliceViewAltRep`].
    direct_f64_ptr_len: Option<(*const RDouble, usize)>,
    /// Optional zero-copy `&[RInteger]` extractor when backed by [`ReadOnlySliceViewAltRep`].
    direct_i32_ptr_len: Option<(*const RInteger, usize)>,
}

impl AltRepVector {
    /// Constructs an [`AltRepVector`] with explicit instance and class provenance.
    ///
    /// # Arguments
    /// * `instance_id` - Unique [`AltRepInstanceId`].
    /// * `class_id` - Registered [`AltRepClassId`].
    /// * `class_name` - Human-readable `AltRep` class name.
    /// * `package_name` - Defining package name.
    /// * `backing` - Shared [`AltRepBacking`] trait object.
    ///
    /// # Returns
    /// Initialized [`AltRepVector`].
    #[must_use]
    pub fn new(
        instance_id: AltRepInstanceId,
        class_id: AltRepClassId,
        class_name: impl Into<String>,
        package_name: impl Into<String>,
        backing: Rc<dyn AltRepBacking>,
    ) -> Self {
        Self {
            instance_id,
            class_id,
            class_name: class_name.into(),
            package_name: package_name.into(),
            backing,
            direct_f64_ptr_len: None,
            direct_i32_ptr_len: None,
        }
    }

    /// Attaches zero-copy slice pointers extracted from a [`ReadOnlySliceViewAltRep`].
    ///
    /// # Arguments
    /// * `view` - Source [`ReadOnlySliceViewAltRep`].
    ///
    /// # Returns
    /// Updated [`AltRepVector`] supporting zero-copy read-only pointer borrowing.
    #[must_use]
    pub fn with_slice_view_fast_ptrs(mut self, view: &ReadOnlySliceViewAltRep) -> Self {
        if let Some(s) = view.as_direct_f64_slice() {
            self.direct_f64_ptr_len = Some((s.as_ptr(), s.len()));
        }
        if let Some(s) = view.as_direct_i32_slice() {
            self.direct_i32_ptr_len = Some((s.as_ptr(), s.len()));
        }
        self
    }

    /// Returns the logical 64-bit element count (`O(1)`).
    ///
    /// # Returns
    /// Element count.
    #[must_use]
    pub fn len(&self) -> u64 {
        self.backing.len()
    }

    /// Returns `true` when `self.backing.is_empty()` holds (`self.len() == 0`).
    ///
    /// # Returns
    /// `true` if empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.backing.is_empty()
    }

    /// Returns the [`VecElemKind`] of this virtual vector.
    ///
    /// # Returns
    /// [`VecElemKind`].
    #[must_use]
    pub fn elem_kind(&self) -> VecElemKind {
        self.backing.elem_kind()
    }

    /// Returns the R `typeof(x)` string corresponding to [`Self::elem_kind`].
    ///
    /// # Returns
    /// Canonical R `typeof` name.
    #[must_use]
    pub fn typeof_str(&self) -> &'static str {
        match self.backing.elem_kind() {
            VecElemKind::Logical => "logical",
            VecElemKind::Int => "integer",
            VecElemKind::Double => "double",
            VecElemKind::Complex => "complex",
            VecElemKind::Raw => "raw",
            VecElemKind::Character => "character",
            VecElemKind::List => "list",
        }
    }

    /// Borrows a direct zero-copy `&[RDouble]` slice if backed by an aligned in-memory `f64` view.
    ///
    /// # Returns
    /// `Some(&[RDouble])` when contiguous and unmaterialized, else `None`.
    #[must_use]
    pub fn as_direct_f64_slice(&self) -> Option<&[RDouble]> {
        let (ptr, len) = self.direct_f64_ptr_len?;
        // SAFETY: `ptr` and `len` originate from the `Rc<[RDouble]>` kept alive inside `self.backing`.
        Some(unsafe { core::slice::from_raw_parts(ptr, len) })
    }

    /// Borrows a direct zero-copy `&[RInteger]` slice if backed by an aligned in-memory `i32` view.
    ///
    /// # Returns
    /// `Some(&[RInteger])` when contiguous and unmaterialized, else `None`.
    #[must_use]
    pub fn as_direct_i32_slice(&self) -> Option<&[RInteger]> {
        let (ptr, len) = self.direct_i32_ptr_len?;
        // SAFETY: `ptr` and `len` originate from the `Rc<[RInteger]>` kept alive inside `self.backing`.
        Some(unsafe { core::slice::from_raw_parts(ptr, len) })
    }

    /// Materializes character elements into `Vec<Option<String>>`.
    ///
    /// # Returns
    /// Materialized `Option<String>` vector.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `self.len()` exceeds materialization bounds.
    pub fn materialize_strings(&self) -> RookResult<Vec<Option<String>>> {
        default_materialize_strings(self.backing.as_ref(), self.len())
    }
}

/// Default character materializer calling [`AltRepBacking::get_str`] across `0..len`.
///
/// # Arguments
/// * `backing` - Source [`AltRepBacking`].
/// * `len` - Total element count.
///
/// # Returns
/// Materialized `Vec<Option<String>>`.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `len` exceeds materialization limits or `get_str` fails.
fn default_materialize_strings(
    backing: &dyn AltRepBacking,
    len: u64,
) -> RookResult<Vec<Option<String>>> {
    let cap = check_materialize_cap(len)?;
    let mut out = Vec::with_capacity(cap);
    for k in 0..len {
        out.push(backing.get_str(k)?);
    }
    Ok(out)
}
