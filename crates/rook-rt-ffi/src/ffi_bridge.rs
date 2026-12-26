// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room `#[repr(C)]` foreign C-ABI extension interface (`rook-rt-ffi::ffi_bridge`).
//!
//! Designed strictly from first principles atop [`rook_rt_core::Sexp`] and [`rook_rt_core::RtHeap`] (zero inspection of GPL
//! GNU R headers or source files). Provides re-entrant context-scoped inspection (`rook_ffi_len`,
//! `rook_ffi_type_tag`), read-only contiguous data pointers (`rook_ffi_dbl_ptr`, `rook_ffi_int_ptr`),
//! COW-safe unique output allocation (`rook_ffi_alloc_dbl`, `rook_ffi_alloc_int`), and structured
//! `longjmp`-free error reporting (`rook_ffi_set_error`).

use crate::ffi_handle::RookHandleKernelFn;
use core::fmt;
use rook_core::{PointerWidth, RDouble, RInteger};
use rook_error::{RookError, RookResult};
use rook_rt_core::abi::{DecodedSexp, Sexp, VecElemKind, VecId};
use rook_rt_core::heap::{RtHeap, VecData};
use rook_rt_core::seq::CompactSeqDesc;
use rook_source::SymbolInterner;
use std::collections::BTreeMap;

/// Maximum element count allocatable in a single `rook_ffi_alloc_*` call (`134,217,728` elements).
pub const MAX_FFI_ALLOC_ELEMS: u64 = 134_217_728;

/// Validates a foreign allocation element count `len` against [`MAX_FFI_ALLOC_ELEMS`] and `width`.
///
/// # Arguments
/// * `len` - Requested element count.
/// * `elem_bytes` - Byte size per element (`8` for `f64`, `4` for `i32`).
/// * `width` - Target [`PointerWidth`] (`Bits32` vs `Bits64`).
///
/// # Returns
/// Validated `usize` element count.
///
/// # Errors
/// Returns [`RookError::WasmMemoryLimitExceeded`] (`E0906`) when `len > MAX_FFI_ALLOC_ELEMS` or
/// `len * elem_bytes` exceeds `width.max_alloc_bytes()`.
pub fn check_ffi_alloc_len(len: u64, elem_bytes: u64, width: PointerWidth) -> RookResult<usize> {
    if len > MAX_FFI_ALLOC_ELEMS {
        return Err(RookError::WasmMemoryLimitExceeded {
            requested_bytes: len.saturating_mul(elem_bytes),
            max_bytes: MAX_FFI_ALLOC_ELEMS.saturating_mul(elem_bytes),
        });
    }
    width.try_len_to_usize(len, elem_bytes)
}

/// Clean-room `#[repr(u8)]` runtime value type tag exposed across the foreign C-ABI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum RookFfiTypeTag {
    /// `NULL` (`Sexp::NULL`).
    Null = 0,
    /// Three-valued `logical` scalar or vector.
    Logical = 1,
    /// Signed 32-bit `integer` scalar, compact sequence, or vector (`i32::MIN == NA_integer_`).
    Integer = 2,
    /// IEEE-754 64-bit `double` scalar or vector (`0x7ff8_0000_0000_07a2 == NA_real_`).
    Double = 3,
    /// `complex` pair-of-`f64` vector.
    Complex = 4,
    /// Unsigned 8-bit `raw` scalar or vector.
    Raw = 5,
    /// Interned UTF-8 `character` scalar or vector.
    Character = 6,
    /// Generic `list` vector of [`Sexp`] / [`crate::ffi_handle::RookHandle`] elements.
    List = 7,
    /// Unclassified or stale runtime handle.
    Other = 8,
    /// Lexical R `environment` handle.
    Environment = 9,
    /// R `closure` or built-in primitive callable handle.
    Closure = 10,
    /// Formal `S4` class instance handle.
    S4 = 11,
    /// Foreign `externalptr` handle with optional deterministic C finalizer.
    ExternalPtr = 12,
    /// Interned language `symbol` handle.
    Symbol = 13,
    /// Homoiconic `language` call expression handle.
    Language = 14,
}

/// Foreign C-ABI entrypoint variant backing a [`ForeignCallable`].
#[derive(Clone, Copy)]
pub enum ForeignCallableTarget {
    /// Zero-copy generational [`crate::ffi_handle::RookHandle`] entrypoint (`rook_ext.h`).
    Handle(
        /// Zero-copy handle-table kernel pointer.
        RookHandleKernelFn,
    ),
    /// Standalone [`RookFfiContext`] [`Sexp`] entrypoint.
    LegacySexp(
        /// `Sexp`-marshaled kernel pointer.
        ForeignCFn,
    ),
}

/// C-ABI foreign kernel entrypoint signature invoked by `.RookCall("name", ...)`.
///
/// Receives a mutable [`RookFfiContext`] pointer, positional argument count `argc`, and contiguous
/// `argv` slice pointer, returning a [`Sexp`] handle (or calling [`rook_ffi_set_error`] and
/// returning [`Sexp::NULL`] without unwinding across Rust frames).
pub type ForeignCFn =
    unsafe extern "C" fn(ctx: *mut RookFfiContext, argc: usize, argv: *const Sexp) -> Sexp;

/// Registered foreign C-ABI callable descriptor stored in an evaluation session.
#[derive(Clone)]
pub struct ForeignCallable {
    /// Registered `.RookCall` / `.Call` symbol name.
    pub name: String,
    /// Expected argument count (`None` permits variadic argument lists).
    pub arity: Option<u16>,
    /// Underlying `extern "C"` kernel target (`Handle` or `LegacySexp`).
    pub target: ForeignCallableTarget,
}

impl fmt::Debug for ForeignCallable {
    /// Formats a debug summary of [`ForeignCallable`] without printing raw function addresses.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// [`fmt::Result`].
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mode = match self.target {
            ForeignCallableTarget::Handle(_) => "handle",
            ForeignCallableTarget::LegacySexp(_) => "sexp",
        };
        f.debug_struct("ForeignCallable")
            .field("name", &self.name)
            .field("arity", &self.arity)
            .field("abi", &mode)
            .finish()
    }
}

impl ForeignCallable {
    /// Constructs a [`ForeignCallable`] backed by a [`ForeignCFn`] (`Sexp`) entrypoint.
    ///
    /// # Arguments
    /// * `name` - Lookup name passed as the first argument to `.RookCall` / `.Call`.
    /// * `arity` - Optional fixed parameter count (`None` for variadic).
    /// * `func` - `extern "C"` [`Sexp`] kernel entrypoint.
    ///
    /// # Returns
    /// [`ForeignCallable`].
    #[must_use]
    pub fn new(name: impl Into<String>, arity: Option<u16>, func: ForeignCFn) -> Self {
        Self {
            name: name.into(),
            arity,
            target: ForeignCallableTarget::LegacySexp(func),
        }
    }

    /// Constructs a zero-copy [`ForeignCallable`] backed by a C23 [`RookHandleKernelFn`] entrypoint.
    ///
    /// # Arguments
    /// * `name` - Lookup name passed as the first argument to `.Call` or `.RookCall`.
    /// * `arity` - Optional fixed parameter count (`None` for variadic).
    /// * `func` - `extern "C"` zero-copy [`RookHandleKernelFn`] entrypoint.
    ///
    /// # Returns
    /// Zero-copy [`ForeignCallable`].
    #[must_use]
    pub fn new_handle(
        name: impl Into<String>,
        arity: Option<u16>,
        func: RookHandleKernelFn,
    ) -> Self {
        Self {
            name: name.into(),
            arity,
            target: ForeignCallableTarget::Handle(func),
        }
    }
}

/// Re-entrant, thread-isolated clean-room FFI execution context.
///
/// Owns [`RtHeap`] handles, pinned slice views, COW-unique output slabs, and structured error
/// state without C `longjmp`.
#[derive(Debug, Default)]
pub struct RookFfiContext {
    /// Backing runtime heap holding marshaled input and output [`Sexp`] containers.
    pub heap: RtHeap,
    /// String/symbol interner used when marshaling `character` vectors.
    pub interner: SymbolInterner,
    /// Structured error message recorded by [`rook_ffi_set_error`].
    pending_error: Option<String>,
    /// Pinned read-only `f64` contiguous buffers keyed by `(is_vec, lo)`.
    dbl_views: BTreeMap<(bool, u64), Box<[f64]>>,
    /// Pinned read-only `i32` contiguous buffers keyed by `(kind_tag, lo)`.
    int_views: BTreeMap<(u8, u64), Box<[i32]>>,
    /// Newly allocated mutable `f64` output slabs synchronized back into `heap` after C return.
    mut_dbl_allocs: Vec<(VecId, Box<[f64]>)>,
    /// Newly allocated mutable `i32` output slabs synchronized back into `heap` after C return.
    mut_int_allocs: Vec<(VecId, Box<[i32]>)>,
}

impl RookFfiContext {
    /// Constructs a fresh empty [`RookFfiContext`].
    ///
    /// # Returns
    /// Initialized [`RookFfiContext`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns any pending error message recorded via [`rook_ffi_set_error`].
    ///
    /// # Returns
    /// Optional error string reference.
    #[must_use]
    pub fn pending_error(&self) -> Option<&str> {
        self.pending_error.as_deref()
    }

    /// Invokes a [`ForeignCFn`] safely against `args` and synchronizes COW output buffers.
    ///
    /// Converts any [`rook_ffi_set_error`] state into [`RookError::Runtime`] upon return.
    ///
    /// # Arguments
    /// * `func` - Target `extern "C"` foreign kernel entrypoint.
    /// * `args` - Positional [`Sexp`] arguments.
    ///
    /// # Returns
    /// Returned [`Sexp`] handle when no error was signaled.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if the C kernel invoked [`rook_ffi_set_error`].
    pub fn invoke(&mut self, func: ForeignCFn, args: &[Sexp]) -> RookResult<Sexp> {
        self.pending_error = None;
        let argv_ptr = if args.is_empty() {
            core::ptr::null()
        } else {
            args.as_ptr()
        };
        // SAFETY: `self` is a valid mutable `RookFfiContext` for the duration of `func`, and
        // `argv_ptr` points to `args.len()` initialized `Sexp` values (or null when `argc == 0`).
        let ret = unsafe { func(core::ptr::from_mut(self), args.len(), argv_ptr) };
        for (vid, slab) in self.mut_dbl_allocs.drain(..) {
            let _ = self.heap.vec_slot_mut(vid).map(|slot| {
                slot.data = VecData::Double(
                    slab.iter()
                        .map(|&v| RDouble::from_raw_bits(v.to_bits()))
                        .collect(),
                );
                slot.sync_header();
            });
        }
        for (vid, slab) in self.mut_int_allocs.drain(..) {
            let _ = self.heap.vec_slot_mut(vid).map(|slot| {
                slot.data = VecData::Int(slab.iter().map(|&v| RInteger::from_raw_abi(v)).collect());
                slot.sync_header();
            });
        }
        if let Some(msg) = self.pending_error.take() {
            return Err(RookError::Runtime {
                message: msg,
                span: None,
            });
        }
        Ok(ret)
    }
}

/// Returns the clean-room [`RookFfiTypeTag`] of `val` within `ctx`.
///
/// # Arguments
/// * `ctx` - Read-only pointer to an active [`RookFfiContext`] (null-safe).
/// * `val` - [`Sexp`] value handle to inspect.
///
/// # Returns
/// Corresponding [`RookFfiTypeTag`] (`RookFfiTypeTag::Other` if `ctx` is null or handle is invalid).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid initialized [`RookFfiContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_type_tag(
    ctx: *const RookFfiContext,
    val: Sexp,
) -> RookFfiTypeTag {
    if ctx.is_null() {
        return RookFfiTypeTag::Other;
    }
    // SAFETY: Caller guarantees non-null `ctx` references a valid `RookFfiContext`.
    let ctx_ref = unsafe { &*ctx };
    match val.decode() {
        Some(DecodedSexp::Null) => RookFfiTypeTag::Null,
        Some(DecodedSexp::Logical(_)) => RookFfiTypeTag::Logical,
        Some(DecodedSexp::Int(_) | DecodedSexp::CompactSeq(_)) => RookFfiTypeTag::Integer,
        Some(DecodedSexp::Double(_)) => RookFfiTypeTag::Double,
        Some(DecodedSexp::Raw(_)) => RookFfiTypeTag::Raw,
        Some(DecodedSexp::Str(_)) => RookFfiTypeTag::Character,
        Some(DecodedSexp::Vector(vid)) => {
            match ctx_ref.heap.vec_slot(vid).ok().map(|s| s.header.elem_kind) {
                Some(VecElemKind::Logical) => RookFfiTypeTag::Logical,
                Some(VecElemKind::Int) => RookFfiTypeTag::Integer,
                Some(VecElemKind::Double) => RookFfiTypeTag::Double,
                Some(VecElemKind::Complex) => RookFfiTypeTag::Complex,
                Some(VecElemKind::Raw) => RookFfiTypeTag::Raw,
                Some(VecElemKind::Character) => RookFfiTypeTag::Character,
                Some(VecElemKind::List) => RookFfiTypeTag::List,
                None => RookFfiTypeTag::Other,
            }
        }
        Some(
            DecodedSexp::Environment(_)
            | DecodedSexp::Closure(_)
            | DecodedSexp::Promise(_)
            | DecodedSexp::S4Object(_),
        )
        | None => RookFfiTypeTag::Other,
    }
}

/// Returns the element length of `val` within `ctx` (`0` for `NULL` or null `ctx`).
///
/// # Arguments
/// * `ctx` - Read-only pointer to an active [`RookFfiContext`] (null-safe).
/// * `val` - [`Sexp`] value handle to inspect.
///
/// # Returns
/// Element count as `u64`.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid initialized [`RookFfiContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_len(ctx: *const RookFfiContext, val: Sexp) -> u64 {
    if ctx.is_null() {
        return 0;
    }
    // SAFETY: Caller guarantees non-null `ctx` references a valid `RookFfiContext`.
    let ctx_ref = unsafe { &*ctx };
    match val.decode() {
        Some(DecodedSexp::Null) | None => 0,
        Some(
            DecodedSexp::Logical(_)
            | DecodedSexp::Int(_)
            | DecodedSexp::Double(_)
            | DecodedSexp::Raw(_)
            | DecodedSexp::Str(_)
            | DecodedSexp::Environment(_)
            | DecodedSexp::Closure(_)
            | DecodedSexp::Promise(_)
            | DecodedSexp::S4Object(_),
        ) => 1,
        Some(DecodedSexp::CompactSeq(sid)) => ctx_ref.heap.seq_slot(sid).map_or(0, |d| d.len),
        Some(DecodedSexp::Vector(vid)) => ctx_ref.heap.vec_slot(vid).map_or(0, |s| s.header.len),
    }
}

/// Returns a read-only contiguous `*const f64` pointer for a `Double` scalar or vector `val`.
///
/// Returns `null` when `ctx` is null or `val` is not of type `Double`.
///
/// # Arguments
/// * `ctx` - Mutable pointer to an active [`RookFfiContext`] caching pinned slice views.
/// * `val` - [`Sexp`] handle referencing a `Double` scalar or vector.
///
/// # Returns
/// Read-only `*const f64` valid until `ctx` completes its current [`RookFfiContext::invoke`] call,
/// or `core::ptr::null()` if `val` is not `Double`.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookFfiContext`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_dbl_ptr(ctx: *mut RookFfiContext, val: Sexp) -> *const f64 {
    if ctx.is_null() {
        return core::ptr::null();
    }
    // SAFETY: Caller guarantees non-null `ctx` references a valid mutable `RookFfiContext`.
    let ctx_ref = unsafe { &mut *ctx };
    let key = (matches!(val.decode(), Some(DecodedSexp::Vector(_))), val.lo);
    if let Some(existing) = ctx_ref.dbl_views.get(&key) {
        return existing.as_ptr();
    }
    let staged: Option<Box<[f64]>> = match val.decode() {
        Some(DecodedSexp::Double(d)) => Some(Box::new([f64::from_bits(d.to_bits())])),
        Some(DecodedSexp::Vector(vid)) => match ctx_ref.heap.vec_slot(vid).ok().map(|s| &s.data) {
            Some(VecData::Double(ds)) => Some(
                ds.iter()
                    .map(|d| f64::from_bits(d.to_bits()))
                    .collect::<Vec<f64>>()
                    .into_boxed_slice(),
            ),
            _ => None,
        },
        _ => None,
    };
    let Some(buf) = staged else {
        return core::ptr::null();
    };
    let ptr = buf.as_ptr();
    ctx_ref.dbl_views.insert(key, buf);
    ptr
}

/// Returns a read-only contiguous `*const i32` pointer for an `Integer` scalar, sequence, or vector.
///
/// Returns `null` when `ctx` is null or `val` is not of type `Integer`.
///
/// # Arguments
/// * `ctx` - Mutable pointer to an active [`RookFfiContext`] caching pinned slice views.
/// * `val` - [`Sexp`] handle referencing an `Integer` scalar, sequence, or vector.
///
/// # Returns
/// Read-only `*const i32` valid until `ctx` completes its current [`RookFfiContext::invoke`] call,
/// or `core::ptr::null()` if `val` is not `Integer`.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookFfiContext`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_int_ptr(ctx: *mut RookFfiContext, val: Sexp) -> *const i32 {
    if ctx.is_null() {
        return core::ptr::null();
    }
    // SAFETY: Caller guarantees non-null `ctx` references a valid mutable `RookFfiContext`.
    let ctx_ref = unsafe { &mut *ctx };
    let (key, staged) = match val.decode() {
        Some(DecodedSexp::Int(i)) => {
            let k = (0_u8, val.lo);
            if let Some(existing) = ctx_ref.int_views.get(&k) {
                return existing.as_ptr();
            }
            (k, Some(vec![i.raw_abi()].into_boxed_slice()))
        }
        Some(DecodedSexp::CompactSeq(sid)) => {
            let k = (1_u8, val.lo);
            if let Some(existing) = ctx_ref.int_views.get(&k) {
                return existing.as_ptr();
            }
            let b = ctx_ref
                .heap
                .seq_slot(sid)
                .ok()
                .and_then(rook_rt_seq_to_i32_boxed);
            (k, b)
        }
        Some(DecodedSexp::Vector(vid)) => {
            let k = (2_u8, val.lo);
            if let Some(existing) = ctx_ref.int_views.get(&k) {
                return existing.as_ptr();
            }
            let b = match ctx_ref.heap.vec_slot(vid).ok().map(|s| &s.data) {
                Some(VecData::Int(is)) => Some(
                    is.iter()
                        .map(|i| i.raw_abi())
                        .collect::<Vec<i32>>()
                        .into_boxed_slice(),
                ),
                _ => None,
            };
            (k, b)
        }
        _ => return core::ptr::null(),
    };
    let Some(buf) = staged else {
        return core::ptr::null();
    };
    let ptr = buf.as_ptr();
    ctx_ref.int_views.insert(key, buf);
    ptr
}

/// Materializes a bounded [`CompactSeqDesc`] into a `Box<[i32]>` for [`rook_ffi_int_ptr`].
///
/// # Arguments
/// * `desc` - Compact sequence descriptor.
///
/// # Returns
/// `Some(Box<[i32]>)` when `desc` fits `i32` bounds, else `None`.
fn rook_rt_seq_to_i32_boxed(desc: &CompactSeqDesc) -> Option<Box<[i32]>> {
    let vec_ri = desc.materialize_i32()?;
    Some(
        vec_ri
            .into_iter()
            .map(RInteger::raw_abi)
            .collect::<Vec<i32>>()
            .into_boxed_slice(),
    )
}

/// Allocates a uniquely-owned (`COW`-safe, `refcount == 1`) zero-initialized `Double` output vector.
///
/// Writes its mutable `*mut f64` backing pointer to `*out_ptr`.
///
/// # Arguments
/// * `ctx` - Mutable pointer to an active [`RookFfiContext`].
/// * `len` - Requested element count (`<= MAX_FFI_ALLOC_ELEMS`).
/// * `out_ptr` - Optional output pointer receiving the mutable `*mut f64` buffer address.
///
/// # Returns
/// Newly allocated [`Sexp`] vector handle, or [`Sexp::NULL`] if `ctx` is null or `len` exceeds bounds.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookFfiContext`]. If `out_ptr` is
/// non-null, it must be writable for a single `*mut f64`.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_alloc_dbl(
    ctx: *mut RookFfiContext,
    len: u64,
    out_ptr: *mut *mut f64,
) -> Sexp {
    if ctx.is_null() {
        if !out_ptr.is_null() {
            // SAFETY: Caller guarantees non-null `out_ptr` is writable.
            unsafe { *out_ptr = core::ptr::null_mut() };
        }
        return Sexp::NULL;
    }
    // SAFETY: Caller guarantees non-null `ctx` references a valid mutable `RookFfiContext`.
    let ctx_ref = unsafe { &mut *ctx };
    let Ok(n) = check_ffi_alloc_len(len, 8, PointerWidth::host()) else {
        ctx_ref.pending_error = Some(format!("rook_ffi_alloc_dbl length {len} exceeds limit"));
        if !out_ptr.is_null() {
            // SAFETY: Caller guarantees non-null `out_ptr` is writable.
            unsafe { *out_ptr = core::ptr::null_mut() };
        }
        return Sexp::NULL;
    };
    let (vid, sexp) = ctx_ref
        .heap
        .alloc_vec(VecData::Double(vec![RDouble::ZERO; n]));
    let mut slab = vec![0.0_f64; n].into_boxed_slice();
    let ptr = slab.as_mut_ptr();
    if !out_ptr.is_null() {
        // SAFETY: Caller guarantees non-null `out_ptr` is writable.
        unsafe { *out_ptr = ptr };
    }
    ctx_ref.mut_dbl_allocs.push((vid, slab));
    sexp
}

/// Allocates a uniquely-owned (`COW`-safe, `refcount == 1`) zero-initialized `Integer` output vector.
///
/// Writes its mutable `*mut i32` backing pointer to `*out_ptr`.
///
/// # Arguments
/// * `ctx` - Mutable pointer to an active [`RookFfiContext`].
/// * `len` - Requested element count (`<= MAX_FFI_ALLOC_ELEMS`).
/// * `out_ptr` - Optional output pointer receiving the mutable `*mut i32` buffer address.
///
/// # Returns
/// Newly allocated [`Sexp`] vector handle, or [`Sexp::NULL`] if `ctx` is null or `len` exceeds bounds.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookFfiContext`]. If `out_ptr` is
/// non-null, it must be writable for a single `*mut i32`.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_alloc_int(
    ctx: *mut RookFfiContext,
    len: u64,
    out_ptr: *mut *mut i32,
) -> Sexp {
    if ctx.is_null() {
        if !out_ptr.is_null() {
            // SAFETY: Caller guarantees non-null `out_ptr` is writable.
            unsafe { *out_ptr = core::ptr::null_mut() };
        }
        return Sexp::NULL;
    }
    // SAFETY: Caller guarantees non-null `ctx` references a valid mutable `RookFfiContext`.
    let ctx_ref = unsafe { &mut *ctx };
    let Ok(n) = check_ffi_alloc_len(len, 4, PointerWidth::host()) else {
        ctx_ref.pending_error = Some(format!("rook_ffi_alloc_int length {len} exceeds limit"));
        if !out_ptr.is_null() {
            // SAFETY: Caller guarantees non-null `out_ptr` is writable.
            unsafe { *out_ptr = core::ptr::null_mut() };
        }
        return Sexp::NULL;
    };
    let (vid, sexp) = ctx_ref
        .heap
        .alloc_vec(VecData::Int(vec![RInteger::ZERO; n]));
    let mut slab = vec![0_i32; n].into_boxed_slice();
    let ptr = slab.as_mut_ptr();
    if !out_ptr.is_null() {
        // SAFETY: Caller guarantees non-null `out_ptr` is writable.
        unsafe { *out_ptr = ptr };
    }
    ctx_ref.mut_int_allocs.push((vid, slab));
    sexp
}

/// Records a structured UTF-8 error message inside `ctx` without C `longjmp`.
///
/// # Arguments
/// * `ctx` - Mutable pointer to an active [`RookFfiContext`] (null-safe).
/// * `msg_ptr` - Optional UTF-8 message byte pointer.
/// * `msg_len` - Byte length of `msg_ptr`.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookFfiContext`]. When `msg_ptr` is
/// non-null and `msg_len > 0`, `msg_ptr` must point to `msg_len` readable bytes.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_set_error(
    ctx: *mut RookFfiContext,
    msg_ptr: *const u8,
    msg_len: usize,
) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: Caller guarantees non-null `ctx` references a valid mutable `RookFfiContext`.
    let ctx_ref = unsafe { &mut *ctx };
    let msg = if msg_ptr.is_null() || msg_len == 0 {
        "foreign C kernel error".to_owned()
    } else {
        // SAFETY: Caller guarantees `msg_ptr` points to `msg_len` readable bytes.
        let bytes = unsafe { core::slice::from_raw_parts(msg_ptr, msg_len) };
        String::from_utf8_lossy(bytes).into_owned()
    };
    ctx_ref.pending_error = Some(msg);
}

/// Queries whether `ctx` currently holds a pending error recorded via [`rook_ffi_set_error`].
///
/// # Arguments
/// * `ctx` - Read-only pointer to [`RookFfiContext`] (null-safe).
///
/// # Returns
/// `true` if `ctx` is non-null and has a pending error, `false` otherwise.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid [`RookFfiContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub const unsafe extern "C" fn rook_ffi_has_error(ctx: *const RookFfiContext) -> bool {
    if ctx.is_null() {
        return false;
    }
    // SAFETY: Caller guarantees non-null `ctx` references a valid `RookFfiContext`.
    let ctx_ref = unsafe { &*ctx };
    ctx_ref.pending_error.is_some()
}
