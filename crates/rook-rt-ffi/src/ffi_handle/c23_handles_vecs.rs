// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `C23` `rook_ext.h` handle lifecycle, pin-scope, slice-pointer, and vector allocation ABI.

use super::arena::{borrow_ctx_ref, with_ctx_mut};
use super::{RookContext, RookFfiComplex, RookFfiStatus, RookHandle, RookPinScope};
use crate::ffi_bridge::{MAX_FFI_ALLOC_ELEMS, RookFfiTypeTag, check_ffi_alloc_len};
use rook_core::{PointerWidth, RLogical};

/// Returns the canonical null [`RookHandle`] (`{ 0, 0 }`).
///
/// # Returns
/// [`RookHandle::NULL`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub const extern "C" fn rook_ffi_null_handle() -> RookHandle {
    RookHandle::NULL
}

/// Returns `true` when `h` is [`RookHandle::NULL`] (`slot == 0 || generation == 0`).
///
/// # Arguments
/// * `h` - Handle to inspect.
///
/// # Returns
/// `true` if `h` is null.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub const extern "C" fn rook_ffi_handle_is_null(h: RookHandle) -> bool {
    h.is_null()
}

/// Returns `true` when `ctx` is active and `h` resolves to a live, non-stale handle.
///
/// # Arguments
/// * `ctx` - Read-only [`RookContext`] pointer (null-safe).
/// * `h` - Candidate [`RookHandle`].
///
/// # Returns
/// `true` if `h` is currently valid in `ctx`.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_handle_is_valid(ctx: *const RookContext, h: RookHandle) -> bool {
    // SAFETY: Forwarded from caller precondition.
    unsafe { borrow_ctx_ref(ctx) }.is_some_and(|(_, port)| port.handle_is_valid(h))
}

/// Returns the most recent [`RookFfiStatus`] recorded on `ctx` (`NullContext` if `ctx` is null).
///
/// # Arguments
/// * `ctx` - Read-only [`RookContext`] pointer (null-safe).
///
/// # Returns
/// Most recent [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub const unsafe extern "C" fn rook_ffi_last_status(ctx: *const RookContext) -> RookFfiStatus {
    if ctx.is_null() {
        return RookFfiStatus::NullContext;
    }
    // SAFETY: Caller guarantees non-null `ctx` references a valid `RookContext`.
    unsafe { (*ctx).last_status }
}

/// Records a structured UTF-8 runtime error on `ctx` without C `longjmp`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer (null-safe).
/// * `msg_ptr` - Optional UTF-8 error message byte pointer.
/// * `msg_len` - Byte length of `msg_ptr`.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. When `msg_ptr` is
/// non-null and `msg_len > 0`, `msg_ptr` must reference `msg_len` readable bytes.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_raise_error(
    ctx: *mut RookContext,
    msg_ptr: *const u8,
    msg_len: usize,
) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: Caller guarantees non-null `ctx` references a valid mutable `RookContext`.
    let c = unsafe { &mut *ctx };
    let msg = if msg_ptr.is_null() || msg_len == 0 {
        "foreign extension kernel error".to_owned()
    } else {
        // SAFETY: Caller guarantees `msg_ptr` points to `msg_len` readable bytes.
        let bytes = unsafe { core::slice::from_raw_parts(msg_ptr, msg_len) };
        String::from_utf8_lossy(bytes).into_owned()
    };
    c.last_status = RookFfiStatus::EvalError;
    c.pending_error = Some(msg);
}

/// Clears any pending error recorded on `ctx` and resets `last_status` to [`RookFfiStatus::Ok`].
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer (null-safe).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_clear_error(ctx: *mut RookContext) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: Caller guarantees non-null `ctx` references a valid mutable `RookContext`.
    let c = unsafe { &mut *ctx };
    c.pending_error = None;
    c.last_status = RookFfiStatus::Ok;
}

/// Queries whether `ctx` currently holds a pending error.
///
/// # Arguments
/// * `ctx` - Read-only [`RookContext`] pointer (null-safe).
///
/// # Returns
/// `true` if `ctx` is non-null and has a pending error.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub const unsafe extern "C" fn rook_ffi_ctx_has_error(ctx: *const RookContext) -> bool {
    if ctx.is_null() {
        return false;
    }
    // SAFETY: Caller guarantees non-null `ctx` references a valid `RookContext`.
    unsafe { (*ctx).pending_error.is_some() }
}

/// Pushes a new RAII handle protection scope onto `ctx`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
///
/// # Returns
/// Generational [`RookPinScope`] (`RookPinScope::INVALID` if `ctx` is null/inactive).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_scope_push(ctx: *mut RookContext) -> RookPinScope {
    // SAFETY: Forwarded from caller precondition.
    unsafe { with_ctx_mut(ctx, RookPinScope::INVALID, |_, port| port.scope_push()) }
}

/// Pops `scope` from `ctx`, promoting `escape` (`RookHandle::NULL` to keep none) to the parent.
///
/// Deterministically frees all other handles allocated within `scope`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `scope` - [`RookPinScope`] returned by [`rook_ffi_scope_push`].
/// * `escape` - Optional [`RookHandle`] to preserve in the enclosing scope.
///
/// # Returns
/// Escaped [`RookHandle`] (or [`RookHandle::NULL`] on error / null escape).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_scope_pop(
    ctx: *mut RookContext,
    scope: RookPinScope,
    escape: RookHandle,
) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            port.scope_pop(scope, escape).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::ScopeMismatch);
                RookHandle::NULL
            })
        })
    }
}

/// Deep-clones the R object referenced by `h` into a fresh single-owner (`refcount == 1`) handle.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Source [`RookHandle`].
///
/// # Returns
/// Cloned [`RookHandle`] (`RookHandle::NULL` on invalid handle or null `ctx`).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_clone_value(ctx: *mut RookContext, h: RookHandle) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            port.clone_value(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::InvalidHandle);
                RookHandle::NULL
            })
        })
    }
}

/// Returns the [`RookFfiTypeTag`] of `h` (`RookFfiTypeTag::Null` for `RookHandle::NULL`).
///
/// # Arguments
/// * `ctx` - Read-only [`RookContext`] pointer (null-safe).
/// * `h` - Target [`RookHandle`].
///
/// # Returns
/// [`RookFfiTypeTag`] (`RookFfiTypeTag::Other` if `ctx` is null or `h` is stale).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_handle_type(
    ctx: *const RookContext,
    h: RookHandle,
) -> RookFfiTypeTag {
    if h.is_null() {
        return RookFfiTypeTag::Null;
    }
    // SAFETY: Forwarded from caller precondition.
    let Some((_, port)) = (unsafe { borrow_ctx_ref(ctx) }) else {
        return RookFfiTypeTag::Other;
    };
    port.handle_type(h).unwrap_or(RookFfiTypeTag::Other)
}

/// Returns the element length of `h` (`0` for `NULL`, invalid handle, or null `ctx`).
///
/// # Arguments
/// * `ctx` - Read-only [`RookContext`] pointer (null-safe).
/// * `h` - Target [`RookHandle`].
///
/// # Returns
/// Element count as `u64`.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_handle_len(ctx: *const RookContext, h: RookHandle) -> u64 {
    if h.is_null() {
        return 0;
    }
    // SAFETY: Forwarded from caller precondition.
    let Some((_, port)) = (unsafe { borrow_ctx_ref(ctx) }) else {
        return 0;
    };
    port.handle_len(h).unwrap_or(0)
}

/// Returns the Copy-On-Modify strong reference count of `h` (`1` = uniquely mutable, `0` invalid).
///
/// # Arguments
/// * `ctx` - Read-only [`RookContext`] pointer (null-safe).
/// * `h` - Target [`RookHandle`].
///
/// # Returns
/// Strong reference count (`0` on null/invalid).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_cow_refcount(ctx: *const RookContext, h: RookHandle) -> u32 {
    // SAFETY: Forwarded from caller precondition.
    let Some((_, port)) = (unsafe { borrow_ctx_ref(ctx) }) else {
        return 0;
    };
    port.cow_refcount(h).unwrap_or(0)
}

/// Returns `true` when `h` is a `double` vector currently proven free of `NA_real_` (`1954`).
///
/// # Arguments
/// * `ctx` - Read-only [`RookContext`] pointer (null-safe).
/// * `h` - Target [`RookHandle`].
///
/// # Returns
/// `true` iff `no_na` fast-path invariant holds.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_is_no_na_dbl(ctx: *const RookContext, h: RookHandle) -> bool {
    // SAFETY: Forwarded from caller precondition.
    let Some((_, port)) = (unsafe { borrow_ctx_ref(ctx) }) else {
        return false;
    };
    port.is_no_na_dbl(h).unwrap_or(false)
}

/// Returns a direct zero-copy read-only `*const f64` pointer into `double` vector `h`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `double` [`RookHandle`].
///
/// # Returns
/// Direct `*const f64` pointer into backing storage (`null` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_ro_dbl_ptr(ctx: *mut RookContext, h: RookHandle) -> *const f64 {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, core::ptr::null(), |c, port| {
            port.ro_dbl_ptr(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                core::ptr::null()
            })
        })
    }
}

/// Returns a direct zero-copy read-only `*const i32` pointer into `integer` vector `h`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `integer` [`RookHandle`].
///
/// # Returns
/// Direct `*const i32` pointer into backing storage (`null` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_ro_int_ptr(ctx: *mut RookContext, h: RookHandle) -> *const i32 {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, core::ptr::null(), |c, port| {
            port.ro_int_ptr(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                core::ptr::null()
            })
        })
    }
}

/// Returns a direct zero-copy read-only `*const u8` (`0/1/2`) pointer into `logical` vector `h`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `logical` [`RookHandle`].
///
/// # Returns
/// Direct `*const u8` pointer into backing storage (`null` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_ro_lgl_ptr(ctx: *mut RookContext, h: RookHandle) -> *const u8 {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, core::ptr::null(), |c, port| {
            port.ro_lgl_ptr(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                core::ptr::null()
            })
        })
    }
}

/// Returns a direct zero-copy read-only `*const u8` pointer into `raw` byte vector `h`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `raw` [`RookHandle`].
///
/// # Returns
/// Direct `*const u8` pointer into backing storage (`null` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_ro_raw_ptr(ctx: *mut RookContext, h: RookHandle) -> *const u8 {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, core::ptr::null(), |c, port| {
            port.ro_raw_ptr(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                core::ptr::null()
            })
        })
    }
}

/// Returns a direct zero-copy read-only `*const RookFfiComplex` pointer into `complex` vector `h`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `complex` [`RookHandle`].
///
/// # Returns
/// Direct `*const RookFfiComplex` pointer into backing storage (`null` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_ro_cplx_ptr(
    ctx: *mut RookContext,
    h: RookHandle,
) -> *const RookFfiComplex {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, core::ptr::null(), |c, port| {
            port.ro_cplx_ptr(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                core::ptr::null()
            })
        })
    }
}

/// Returns a writable `*mut f64` pointer into `double` vector `h` (`0` COW copies when unique).
///
/// Triggers a single automatic COW clone when shared and re-verifies `no_na` upon return.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `double` [`RookHandle`].
///
/// # Returns
/// Writable `*mut f64` pointer (`null_mut()` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_rw_dbl_ptr(ctx: *mut RookContext, h: RookHandle) -> *mut f64 {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, core::ptr::null_mut(), |c, port| {
            port.rw_dbl_ptr(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                core::ptr::null_mut()
            })
        })
    }
}

/// Returns a writable `*mut i32` pointer into `integer` vector `h` (`0` COW copies when unique).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `integer` [`RookHandle`].
///
/// # Returns
/// Writable `*mut i32` pointer (`null_mut()` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_rw_int_ptr(ctx: *mut RookContext, h: RookHandle) -> *mut i32 {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, core::ptr::null_mut(), |c, port| {
            port.rw_int_ptr(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                core::ptr::null_mut()
            })
        })
    }
}

/// Returns a writable `*mut u8` pointer into `raw` vector `h` (`0` COW copies when unique).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `raw` [`RookHandle`].
///
/// # Returns
/// Writable `*mut u8` pointer (`null_mut()` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_rw_raw_ptr(ctx: *mut RookContext, h: RookHandle) -> *mut u8 {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, core::ptr::null_mut(), |c, port| {
            port.rw_raw_ptr(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                core::ptr::null_mut()
            })
        })
    }
}

/// Returns a writable `*mut RookFfiComplex` pointer into `complex` vector `h` (`0` copies unique).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `complex` [`RookHandle`].
///
/// # Returns
/// Writable `*mut RookFfiComplex` pointer (`null_mut()` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_rw_cplx_ptr(
    ctx: *mut RookContext,
    h: RookHandle,
) -> *mut RookFfiComplex {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, core::ptr::null_mut(), |c, port| {
            port.rw_cplx_ptr(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                core::ptr::null_mut()
            })
        })
    }
}

/// Returns a compatibility `int32_t*` (`0 / 1 / INT32_MIN`) logical pointer for `LOGICAL(x)`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `logical` [`RookHandle`].
///
/// # Returns
/// Writable `*mut i32` pointer synchronized back into validated [`RLogical`] elements.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_compat_lgl_i32_ptr(
    ctx: *mut RookContext,
    h: RookHandle,
) -> *mut i32 {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, core::ptr::null_mut(), |c, port| {
            port.compat_lgl_i32_ptr(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                core::ptr::null_mut()
            })
        })
    }
}

/// Allocates a uniquely-owned zero-initialized `double` vector of length `len` in the active scope.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `len` - Requested element count (`<= MAX_FFI_ALLOC_ELEMS`).
/// * `out_ptr` - Optional output pointer receiving the direct `*mut f64` buffer address.
///
/// # Returns
/// Allocated [`RookHandle`] (`RookHandle::NULL` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. If `out_ptr` is non-null,
/// it must be writable for a single `*mut f64`.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_new_dbl(
    ctx: *mut RookContext,
    len: u64,
    out_ptr: *mut *mut f64,
) -> RookHandle {
    if !out_ptr.is_null() {
        // SAFETY: Caller guarantees non-null `out_ptr` is writable.
        unsafe { *out_ptr = core::ptr::null_mut() };
    }
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            let Ok(n) = check_ffi_alloc_len(len, 8, PointerWidth::host()) else {
                c.last_status = RookFfiStatus::AllocLimitExceeded;
                c.pending_error = Some(format!(
                    "rook_ffi_new_dbl length {len} exceeds maximum {MAX_FFI_ALLOC_ELEMS}"
                ));
                return RookHandle::NULL;
            };
            let (h, ptr) = port.new_dbl(n);
            if !out_ptr.is_null() {
                *out_ptr = ptr;
            }
            h
        })
    }
}

/// Allocates a uniquely-owned zero-initialized `integer` vector of length `len` in the active scope.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `len` - Requested element count (`<= MAX_FFI_ALLOC_ELEMS`).
/// * `out_ptr` - Optional output pointer receiving the direct `*mut i32` buffer address.
///
/// # Returns
/// Allocated [`RookHandle`] (`RookHandle::NULL` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. If `out_ptr` is non-null,
/// it must be writable for a single `*mut i32`.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_new_int(
    ctx: *mut RookContext,
    len: u64,
    out_ptr: *mut *mut i32,
) -> RookHandle {
    if !out_ptr.is_null() {
        // SAFETY: Caller guarantees non-null `out_ptr` is writable.
        unsafe { *out_ptr = core::ptr::null_mut() };
    }
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            let Ok(n) = check_ffi_alloc_len(len, 4, PointerWidth::host()) else {
                c.last_status = RookFfiStatus::AllocLimitExceeded;
                c.pending_error = Some(format!(
                    "rook_ffi_new_int length {len} exceeds maximum {MAX_FFI_ALLOC_ELEMS}"
                ));
                return RookHandle::NULL;
            };
            let (h, ptr) = port.new_int(n);
            if !out_ptr.is_null() {
                *out_ptr = ptr;
            }
            h
        })
    }
}

/// Allocates a uniquely-owned `FALSE`-initialized `logical` vector of length `len`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `len` - Requested element count (`<= MAX_FFI_ALLOC_ELEMS`).
///
/// # Returns
/// Allocated [`RookHandle`] (`RookHandle::NULL` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_new_lgl(ctx: *mut RookContext, len: u64) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            let Ok(n) = check_ffi_alloc_len(len, 1, PointerWidth::host()) else {
                c.last_status = RookFfiStatus::AllocLimitExceeded;
                c.pending_error = Some(format!(
                    "rook_ffi_new_lgl length {len} exceeds maximum {MAX_FFI_ALLOC_ELEMS}"
                ));
                return RookHandle::NULL;
            };
            port.new_lgl(n)
        })
    }
}

/// Writes a validated logical byte code (`0 = FALSE, 1 = TRUE, >= 2 = NA`) at `index` of `h`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `logical` [`RookHandle`].
/// * `index` - Zero-based element index.
/// * `code` - Logical byte code (`0`, `1`, or `2`).
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_set_lgl_elem(
    ctx: *mut RookContext,
    h: RookHandle,
    index: u64,
    code: u8,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            let idx = usize::try_from(index).unwrap_or(usize::MAX);
            match port.set_lgl_elem(h, idx, RLogical::from_ffi_u8(code)) {
                Ok(()) => RookFfiStatus::Ok,
                Err(e) => c.record_err(&e, RookFfiStatus::IndexOutOfBounds),
            }
        })
    }
}

/// Allocates a uniquely-owned zero-initialized `raw` byte vector of length `len`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `len` - Requested byte length (`<= MAX_FFI_ALLOC_ELEMS`).
/// * `out_ptr` - Optional output pointer receiving the direct `*mut u8` buffer address.
///
/// # Returns
/// Allocated [`RookHandle`] (`RookHandle::NULL` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. If `out_ptr` is non-null,
/// it must be writable for a single `*mut u8`.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_new_raw(
    ctx: *mut RookContext,
    len: u64,
    out_ptr: *mut *mut u8,
) -> RookHandle {
    if !out_ptr.is_null() {
        // SAFETY: Caller guarantees non-null `out_ptr` is writable.
        unsafe { *out_ptr = core::ptr::null_mut() };
    }
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            let Ok(n) = check_ffi_alloc_len(len, 1, PointerWidth::host()) else {
                c.last_status = RookFfiStatus::AllocLimitExceeded;
                c.pending_error = Some(format!(
                    "rook_ffi_new_raw length {len} exceeds maximum {MAX_FFI_ALLOC_ELEMS}"
                ));
                return RookHandle::NULL;
            };
            let (h, ptr) = port.new_raw(n);
            if !out_ptr.is_null() {
                *out_ptr = ptr;
            }
            h
        })
    }
}

/// Allocates a uniquely-owned zero-initialized `complex` vector of length `len`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `len` - Requested element count (`<= MAX_FFI_ALLOC_ELEMS`).
/// * `out_ptr` - Optional output pointer receiving the direct `*mut RookFfiComplex` buffer address.
///
/// # Returns
/// Allocated [`RookHandle`] (`RookHandle::NULL` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. If `out_ptr` is non-null,
/// it must be writable for a single `*mut RookFfiComplex`.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_new_cplx(
    ctx: *mut RookContext,
    len: u64,
    out_ptr: *mut *mut RookFfiComplex,
) -> RookHandle {
    if !out_ptr.is_null() {
        // SAFETY: Caller guarantees non-null `out_ptr` is writable.
        unsafe { *out_ptr = core::ptr::null_mut() };
    }
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            let Ok(n) = check_ffi_alloc_len(len, 16, PointerWidth::host()) else {
                c.last_status = RookFfiStatus::AllocLimitExceeded;
                c.pending_error = Some(format!(
                    "rook_ffi_new_cplx length {len} exceeds maximum {MAX_FFI_ALLOC_ELEMS}"
                ));
                return RookHandle::NULL;
            };
            let (h, ptr) = port.new_cplx(n);
            if !out_ptr.is_null() {
                *out_ptr = ptr;
            }
            h
        })
    }
}

/// Allocates an empty-string-initialized `character` vector of length `len` in the active scope.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `len` - Requested element count (`<= MAX_FFI_ALLOC_ELEMS`).
///
/// # Returns
/// Allocated [`RookHandle`] (`RookHandle::NULL` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_new_chr(ctx: *mut RookContext, len: u64) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            let Ok(n) = check_ffi_alloc_len(len, 8, PointerWidth::host()) else {
                c.last_status = RookFfiStatus::AllocLimitExceeded;
                c.pending_error = Some(format!(
                    "rook_ffi_new_chr length {len} exceeds maximum {MAX_FFI_ALLOC_ELEMS}"
                ));
                return RookHandle::NULL;
            };
            port.new_chr(n)
        })
    }
}

/// Allocates a `NULL`-initialized generic `list` vector of length `len` in the active scope.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `len` - Requested element count (`<= MAX_FFI_ALLOC_ELEMS`).
///
/// # Returns
/// Allocated [`RookHandle`] (`RookHandle::NULL` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_new_list(ctx: *mut RookContext, len: u64) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            let Ok(n) = check_ffi_alloc_len(len, 16, PointerWidth::host()) else {
                c.last_status = RookFfiStatus::AllocLimitExceeded;
                c.pending_error = Some(format!(
                    "rook_ffi_new_list length {len} exceeds maximum {MAX_FFI_ALLOC_ELEMS}"
                ));
                return RookHandle::NULL;
            };
            port.new_list(n)
        })
    }
}
