// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `C23` `rook_ext.h` scalar, UTF-8 string, list, attribute, environment, closure, `S4`, and `ExternalPtr` ABI.

use super::arena::{borrow_ctx_ref, decode_c_utf8, with_ctx_mut};
use super::{RookContext, RookExtPtrFinalizerFn, RookFfiStatus, RookFfiUtf8View, RookHandle};
use crate::ffi_bridge::RookFfiTypeTag;
use core::ffi::c_void;
use rook_core::{RDouble, RInteger, RLogical};
use rook_error::RookError;

/// Allocates a 1-element `double` vector initialized to `val`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `val` - IEEE-754 `f64` scalar (preserves `NA_real_` payload `1954`).
///
/// # Returns
/// Allocated [`RookHandle`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_scalar_dbl(ctx: *mut RookContext, val: f64) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |_, port| {
            let (h, ptr) = port.new_dbl(1);
            *ptr = f64::from_bits(RDouble::from_raw_bits_normalized(val.to_bits()).to_bits());
            h
        })
    }
}

/// Allocates a 1-element `integer` vector initialized to `val` (`INT32_MIN` == `NA_integer_`).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `val` - Signed 32-bit integer scalar.
///
/// # Returns
/// Allocated [`RookHandle`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_scalar_int(ctx: *mut RookContext, val: i32) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |_, port| {
            let (h, ptr) = port.new_int(1);
            *ptr = RInteger::from_raw_abi(val).raw_abi();
            h
        })
    }
}

/// Allocates a 1-element `logical` vector initialized from `code` (`0 = FALSE, 1 = TRUE, >= 2 = NA`).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `code` - 1-byte logical code.
///
/// # Returns
/// Allocated [`RookHandle`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_scalar_lgl(ctx: *mut RookContext, code: u8) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |_, port| {
            let h = port.new_lgl(1);
            let _ = port.set_lgl_elem(h, 0, RLogical::from_ffi_u8(code));
            h
        })
    }
}

/// Allocates a 1-element `character` vector from `(utf8_ptr, utf8_len)` or `NA_character_`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `utf8_ptr` - UTF-8 string byte pointer (ignored when `is_na` or `utf8_len == 0`).
/// * `utf8_len` - UTF-8 byte length.
/// * `is_na` - `true` to allocate `NA_character_`.
///
/// # Returns
/// Allocated [`RookHandle`] (`RookHandle::NULL` on invalid UTF-8 or null `ctx`).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. When `!is_na`,
/// `!utf8_ptr.is_null()`, and `utf8_len > 0`, `utf8_ptr` must reference `utf8_len` readable bytes.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_scalar_str(
    ctx: *mut RookContext,
    utf8_ptr: *const u8,
    utf8_len: usize,
    is_na: bool,
) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            if is_na {
                return port.scalar_str(None);
            }
            match decode_c_utf8(utf8_ptr, utf8_len) {
                Ok(s) => port.scalar_str(Some(s)),
                Err(e) => {
                    let _ = c.record_err(&e, RookFfiStatus::EvalError);
                    RookHandle::NULL
                }
            }
        })
    }
}

/// Inspects element `index` (0-based) of `character` vector `h` as a [`RookFfiUtf8View`].
///
/// # Arguments
/// * `ctx` - Read-only [`RookContext`] pointer.
/// * `h` - Target `character` [`RookHandle`].
/// * `index` - Zero-based element index.
/// * `out_view` - Writable output pointer receiving [`RookFfiUtf8View`].
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid [`RookContext`]. If `out_view` is non-null,
/// it must point to writable memory for one [`RookFfiUtf8View`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_str_utf8_view(
    ctx: *const RookContext,
    h: RookHandle,
    index: u64,
    out_view: *mut RookFfiUtf8View,
) -> RookFfiStatus {
    if out_view.is_null() {
        return RookFfiStatus::NullContext;
    }
    // SAFETY: Caller guarantees non-null `out_view` is writable.
    unsafe { *out_view = RookFfiUtf8View::default() };
    // SAFETY: Forwarded from caller precondition.
    let Some((_, port)) = (unsafe { borrow_ctx_ref(ctx) }) else {
        return RookFfiStatus::NullContext;
    };
    let idx = usize::try_from(index).unwrap_or(usize::MAX);
    match port.str_utf8_view(h, idx) {
        Ok(view) => {
            // SAFETY: `out_view` was verified non-null above.
            unsafe { *out_view = view };
            RookFfiStatus::Ok
        }
        Err(RookError::FfiStaleOrInvalidHandle { .. }) => RookFfiStatus::InvalidHandle,
        Err(_) => {
            if port.handle_type(h).ok() == Some(RookFfiTypeTag::Character) {
                RookFfiStatus::IndexOutOfBounds
            } else {
                RookFfiStatus::TypeMismatch
            }
        }
    }
}

/// Replaces element `index` (0-based) of `character` vector `h` with UTF-8 bytes or `NA_character_`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `character` [`RookHandle`].
/// * `index` - Zero-based element index.
/// * `utf8_ptr` - UTF-8 string byte pointer.
/// * `utf8_len` - UTF-8 byte length.
/// * `is_na` - `true` to store `NA_character_`.
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. When `!is_na`,
/// `!utf8_ptr.is_null()`, and `utf8_len > 0`, `utf8_ptr` must reference `utf8_len` readable bytes.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_set_str_elem(
    ctx: *mut RookContext,
    h: RookHandle,
    index: u64,
    utf8_ptr: *const u8,
    utf8_len: usize,
    is_na: bool,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            let idx = usize::try_from(index).unwrap_or(usize::MAX);
            let opt_str = if is_na {
                None
            } else {
                match decode_c_utf8(utf8_ptr, utf8_len) {
                    Ok(s) => Some(s),
                    Err(e) => return c.record_err(&e, RookFfiStatus::EvalError),
                }
            };
            match port.set_str_elem(h, idx, opt_str) {
                Ok(()) => RookFfiStatus::Ok,
                Err(e) => c.record_err(&e, RookFfiStatus::IndexOutOfBounds),
            }
        })
    }
}

/// Extracts element `index` (0-based) from generic `list` `list_h` into the active pin scope.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `list_h` - Target `list` [`RookHandle`].
/// * `index` - Zero-based element index.
///
/// # Returns
/// Extracted element [`RookHandle`] (`RookHandle::NULL` for `NULL` elements or on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_list_get(
    ctx: *mut RookContext,
    list_h: RookHandle,
    index: u64,
) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            let idx = usize::try_from(index).unwrap_or(usize::MAX);
            port.list_get(list_h, idx).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::IndexOutOfBounds);
                RookHandle::NULL
            })
        })
    }
}

/// Sets element `index` (0-based) of generic `list` `list_h` to `elem_h` (COW-safe).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `list_h` - Target `list` [`RookHandle`].
/// * `index` - Zero-based element index.
/// * `elem_h` - Element [`RookHandle`] (`RookHandle::NULL` stores `NULL`).
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_list_set(
    ctx: *mut RookContext,
    list_h: RookHandle,
    index: u64,
    elem_h: RookHandle,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            let idx = usize::try_from(index).unwrap_or(usize::MAX);
            match port.list_set(list_h, idx, elem_h) {
                Ok(()) => RookFfiStatus::Ok,
                Err(e) => c.record_err(&e, RookFfiStatus::IndexOutOfBounds),
            }
        })
    }
}

/// Reads `names(h)` into the active pin scope (`RookHandle::NULL` if unnamed).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target object [`RookHandle`].
///
/// # Returns
/// Character vector [`RookHandle`] or [`RookHandle::NULL`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_get_names(ctx: *mut RookContext, h: RookHandle) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe { rook_ffi_get_attr(ctx, h, b"names".as_ptr(), 5) }
}

/// Sets `names(h) <- names_h` (`RookHandle::NULL` removes `names`).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target object [`RookHandle`].
/// * `names_h` - Replacement `character` [`RookHandle`] or [`RookHandle::NULL`].
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_set_names(
    ctx: *mut RookContext,
    h: RookHandle,
    names_h: RookHandle,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe { rook_ffi_set_attr(ctx, h, b"names".as_ptr(), 5, names_h) }
}

/// Reads `dim(h)` into the active pin scope (`RookHandle::NULL` if 1-D vector).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target object [`RookHandle`].
///
/// # Returns
/// Integer vector [`RookHandle`] or [`RookHandle::NULL`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_get_dim(ctx: *mut RookContext, h: RookHandle) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe { rook_ffi_get_attr(ctx, h, b"dim".as_ptr(), 3) }
}

/// Sets `dim(h) <- dim_h` (`RookHandle::NULL` drops dimensions).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target object [`RookHandle`].
/// * `dim_h` - Replacement `integer` [`RookHandle`] or [`RookHandle::NULL`].
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_set_dim(
    ctx: *mut RookContext,
    h: RookHandle,
    dim_h: RookHandle,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe { rook_ffi_set_attr(ctx, h, b"dim".as_ptr(), 3, dim_h) }
}

/// Reads explicit `oldClass(h)` into the active pin scope (`RookHandle::NULL` if unclassed).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target object [`RookHandle`].
///
/// # Returns
/// Character vector [`RookHandle`] or [`RookHandle::NULL`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_get_class(ctx: *mut RookContext, h: RookHandle) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe { rook_ffi_get_attr(ctx, h, b"class".as_ptr(), 5) }
}

/// Sets `class(h) <- class_h` (`RookHandle::NULL` unclasses `h`).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target object [`RookHandle`].
/// * `class_h` - Replacement `character` [`RookHandle`] or [`RookHandle::NULL`].
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_set_class(
    ctx: *mut RookContext,
    h: RookHandle,
    class_h: RookHandle,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe { rook_ffi_set_attr(ctx, h, b"class".as_ptr(), 5, class_h) }
}

/// Reads arbitrary attribute `(name_ptr, name_len)` from `h` (`RookHandle::NULL` if absent).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target object [`RookHandle`].
/// * `name_ptr` - UTF-8 attribute name pointer.
/// * `name_len` - UTF-8 attribute name byte length.
///
/// # Returns
/// Attribute value [`RookHandle`] or [`RookHandle::NULL`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. When `!name_ptr.is_null()`
/// and `name_len > 0`, `name_ptr` must reference `name_len` readable bytes.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_get_attr(
    ctx: *mut RookContext,
    h: RookHandle,
    name_ptr: *const u8,
    name_len: usize,
) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            let attr_name = match decode_c_utf8(name_ptr, name_len) {
                Ok(s) if !s.is_empty() => s,
                Ok(_) => {
                    c.last_status = RookFfiStatus::EvalError;
                    return RookHandle::NULL;
                }
                Err(e) => {
                    let _ = c.record_err(&e, RookFfiStatus::EvalError);
                    return RookHandle::NULL;
                }
            };
            port.get_attr(h, attr_name).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::InvalidHandle);
                RookHandle::NULL
            })
        })
    }
}

/// Sets or removes (`val_h.is_null()`) attribute `(name_ptr, name_len)` on `h` (COW-safe).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target object [`RookHandle`].
/// * `name_ptr` - UTF-8 attribute name pointer.
/// * `name_len` - UTF-8 attribute name byte length.
/// * `val_h` - Replacement attribute value [`RookHandle`] (`RookHandle::NULL` deletes attribute).
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. When `!name_ptr.is_null()`
/// and `name_len > 0`, `name_ptr` must reference `name_len` readable bytes.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_set_attr(
    ctx: *mut RookContext,
    h: RookHandle,
    name_ptr: *const u8,
    name_len: usize,
    val_h: RookHandle,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            let attr_name = match decode_c_utf8(name_ptr, name_len) {
                Ok(s) if !s.is_empty() => s,
                Ok(_) => {
                    c.last_status = RookFfiStatus::EvalError;
                    return RookFfiStatus::EvalError;
                }
                Err(e) => return c.record_err(&e, RookFfiStatus::EvalError),
            };
            match port.set_attr(h, attr_name, val_h) {
                Ok(()) => RookFfiStatus::Ok,
                Err(e) => c.record_err(&e, RookFfiStatus::EvalError),
            }
        })
    }
}

/// Returns a [`RookHandle`] referencing the session's `.GlobalEnv`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
///
/// # Returns
/// `.GlobalEnv` [`RookHandle`] (`RookHandle::NULL` if `ctx` is null/inactive).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_global_env(ctx: *mut RookContext) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe { with_ctx_mut(ctx, RookHandle::NULL, |_, port| port.global_env()) }
}

/// Resolves symbol `(sym_ptr, sym_len)` inside environment `env_h`, writing `*out_val`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `env_h` - Environment [`RookHandle`].
/// * `sym_ptr` - UTF-8 symbol name byte pointer.
/// * `sym_len` - UTF-8 symbol name byte length.
/// * `inherits` - `true` to search enclosing environments.
/// * `out_val` - Writable output pointer receiving the resolved [`RookHandle`].
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. When `!sym_ptr.is_null()`
/// and `sym_len > 0`, `sym_ptr` must reference `sym_len` readable bytes. If `out_val` is non-null,
/// it must be writable for one [`RookHandle`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_env_get(
    ctx: *mut RookContext,
    env_h: RookHandle,
    sym_ptr: *const u8,
    sym_len: usize,
    inherits: bool,
    out_val: *mut RookHandle,
) -> RookFfiStatus {
    if out_val.is_null() {
        return RookFfiStatus::NullContext;
    }
    // SAFETY: Caller guarantees non-null `out_val` is writable.
    unsafe { *out_val = RookHandle::NULL };
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            let sym = match decode_c_utf8(sym_ptr, sym_len) {
                Ok(s) if !s.is_empty() => s,
                Ok(_) => {
                    c.last_status = RookFfiStatus::EvalError;
                    return RookFfiStatus::EvalError;
                }
                Err(e) => return c.record_err(&e, RookFfiStatus::EvalError),
            };
            match port.env_get(env_h, sym, inherits) {
                Ok(val_h) => {
                    *out_val = val_h;
                    RookFfiStatus::Ok
                }
                Err(e) => c.record_err(&e, RookFfiStatus::EvalError),
            }
        })
    }
}

/// Binds symbol `(sym_ptr, sym_len)` to `val_h` inside environment `env_h`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `env_h` - Environment [`RookHandle`].
/// * `sym_ptr` - UTF-8 symbol name byte pointer.
/// * `sym_len` - UTF-8 symbol name byte length.
/// * `val_h` - Value [`RookHandle`] (`RookHandle::NULL` binds `NULL`).
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. When `!sym_ptr.is_null()`
/// and `sym_len > 0`, `sym_ptr` must reference `sym_len` readable bytes.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_env_set(
    ctx: *mut RookContext,
    env_h: RookHandle,
    sym_ptr: *const u8,
    sym_len: usize,
    val_h: RookHandle,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            let sym = match decode_c_utf8(sym_ptr, sym_len) {
                Ok(s) if !s.is_empty() => s,
                Ok(_) => {
                    c.last_status = RookFfiStatus::EvalError;
                    return RookFfiStatus::EvalError;
                }
                Err(e) => return c.record_err(&e, RookFfiStatus::EvalError),
            };
            match port.env_set(env_h, sym, val_h) {
                Ok(()) => RookFfiStatus::Ok,
                Err(e) => c.record_err(&e, RookFfiStatus::EvalError),
            }
        })
    }
}

/// Evaluates R callable `fun_h` with `arg_count` positional arguments without C `longjmp`.
///
/// Writes the returned handle to `*out_ret` and returns a structured [`RookFfiStatus`].
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `fun_h` - R `closure` or `builtin` [`RookHandle`].
/// * `arg_count` - Positional argument count.
/// * `arg_ptrs` - Pointer to `arg_count` [`RookHandle`] arguments (`null` allowed when `arg_count == 0`).
/// * `out_ret` - Writable output pointer receiving the returned [`RookHandle`].
///
/// # Returns
/// [`RookFfiStatus::Ok`] on normal completion, or [`RookFfiStatus::EvalError`] if R raised an error.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. When `arg_count > 0` and
/// `!arg_ptrs.is_null()`, `arg_ptrs` must point to `arg_count` initialized [`RookHandle`]s. If `out_ret`
/// is non-null, it must be writable for one [`RookHandle`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_call_closure(
    ctx: *mut RookContext,
    fun_h: RookHandle,
    arg_count: usize,
    arg_ptrs: *const RookHandle,
    out_ret: *mut RookHandle,
) -> RookFfiStatus {
    if out_ret.is_null() {
        return RookFfiStatus::NullContext;
    }
    // SAFETY: Caller guarantees non-null `out_ret` is writable.
    unsafe { *out_ret = RookHandle::NULL };
    if arg_count > 0 && arg_ptrs.is_null() {
        return RookFfiStatus::NullContext;
    }
    let arg_slice: &[RookHandle] = if arg_count == 0 {
        &[]
    } else {
        // SAFETY: `arg_count > 0 && !arg_ptrs.is_null()` verified above.
        unsafe { core::slice::from_raw_parts(arg_ptrs, arg_count) }
    };
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            match port.call_closure(fun_h, arg_slice) {
                Ok(ret_h) => {
                    *out_ret = ret_h;
                    RookFfiStatus::Ok
                }
                Err(e) => c.record_err(&e, RookFfiStatus::EvalError),
            }
        })
    }
}

/// Reads slot `(slot_ptr, slot_len)` from an `S4` instance `s4_h` into `*out_val`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `s4_h` - Target `S4` [`RookHandle`].
/// * `slot_ptr` - UTF-8 slot name byte pointer.
/// * `slot_len` - UTF-8 slot name byte length.
/// * `out_val` - Writable output pointer receiving the slot [`RookHandle`].
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. When `!slot_ptr.is_null()`
/// and `slot_len > 0`, `slot_ptr` must reference `slot_len` readable bytes. If `out_val` is non-null,
/// it must be writable for one [`RookHandle`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_s4_get_slot(
    ctx: *mut RookContext,
    s4_h: RookHandle,
    slot_ptr: *const u8,
    slot_len: usize,
    out_val: *mut RookHandle,
) -> RookFfiStatus {
    if out_val.is_null() {
        return RookFfiStatus::NullContext;
    }
    // SAFETY: Caller guarantees non-null `out_val` is writable.
    unsafe { *out_val = RookHandle::NULL };
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            let slot_name = match decode_c_utf8(slot_ptr, slot_len) {
                Ok(s) if !s.is_empty() => s,
                Ok(_) => {
                    c.last_status = RookFfiStatus::EvalError;
                    return RookFfiStatus::EvalError;
                }
                Err(e) => return c.record_err(&e, RookFfiStatus::EvalError),
            };
            match port.s4_get_slot(s4_h, slot_name) {
                Ok(val_h) => {
                    *out_val = val_h;
                    RookFfiStatus::Ok
                }
                Err(e) => c.record_err(&e, RookFfiStatus::TypeMismatch),
            }
        })
    }
}

/// Sets slot `(slot_ptr, slot_len)` on `S4` instance `s4_h` to `val_h` (COW-safe).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `s4_h` - Target `S4` [`RookHandle`].
/// * `slot_ptr` - UTF-8 slot name byte pointer.
/// * `slot_len` - UTF-8 slot name byte length.
/// * `val_h` - Replacement slot value [`RookHandle`].
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. When `!slot_ptr.is_null()`
/// and `slot_len > 0`, `slot_ptr` must reference `slot_len` readable bytes.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_s4_set_slot(
    ctx: *mut RookContext,
    s4_h: RookHandle,
    slot_ptr: *const u8,
    slot_len: usize,
    val_h: RookHandle,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            let slot_name = match decode_c_utf8(slot_ptr, slot_len) {
                Ok(s) if !s.is_empty() => s,
                Ok(_) => {
                    c.last_status = RookFfiStatus::EvalError;
                    return RookFfiStatus::EvalError;
                }
                Err(e) => return c.record_err(&e, RookFfiStatus::EvalError),
            };
            match port.s4_set_slot(s4_h, slot_name, val_h) {
                Ok(()) => RookFfiStatus::Ok,
                Err(e) => c.record_err(&e, RookFfiStatus::TypeMismatch),
            }
        })
    }
}

/// Allocates an `ExternalPtr` wrapping `addr`, `tag_h`, `prot_h`, and optional C `finalizer`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `addr` - Opaque C pointer (`*mut c_void`).
/// * `tag_h` - Optional R tag handle (`RookHandle::NULL` for `NULL`).
/// * `prot_h` - Optional R protected handle (`RookHandle::NULL` for `NULL`).
/// * `finalizer` - Optional deterministic C finalizer callback.
///
/// # Returns
/// `ExternalPtr` [`RookHandle`] (`RookHandle::NULL` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. If `finalizer` is `Some`,
/// `addr` must satisfy the callback's ownership contract when finalized.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_make_extptr(
    ctx: *mut RookContext,
    addr: *mut c_void,
    tag_h: RookHandle,
    prot_h: RookHandle,
    finalizer: Option<RookExtPtrFinalizerFn>,
) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            port.make_extptr(addr, tag_h, prot_h, finalizer)
                .unwrap_or_else(|e| {
                    let _ = c.record_err(&e, RookFfiStatus::InvalidHandle);
                    RookHandle::NULL
                })
        })
    }
}

/// Reads the raw `*mut c_void` stored inside `ExternalPtr` `ext_h` (`null_mut()` if cleared).
///
/// # Arguments
/// * `ctx` - Read-only [`RookContext`] pointer.
/// * `ext_h` - Target `ExternalPtr` [`RookHandle`].
///
/// # Returns
/// Stored `*mut c_void`.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_extptr_addr(
    ctx: *const RookContext,
    ext_h: RookHandle,
) -> *mut c_void {
    // SAFETY: Forwarded from caller precondition.
    let Some((_, port)) = (unsafe { borrow_ctx_ref(ctx) }) else {
        return core::ptr::null_mut();
    };
    port.extptr_addr(ext_h).unwrap_or(core::ptr::null_mut())
}

/// Clears `ext_h` to `null_mut()` and runs its registered C finalizer if not yet invoked.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `ext_h` - Target `ExternalPtr` [`RookHandle`].
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_extptr_clear(
    ctx: *mut RookContext,
    ext_h: RookHandle,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            match port.extptr_clear(ext_h) {
                Ok(()) => RookFfiStatus::Ok,
                Err(e) => c.record_err(&e, RookFfiStatus::TypeMismatch),
            }
        })
    }
}

/// Returns the `tag` object handle stored on `ExternalPtr` `ext_h`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `ext_h` - Target `ExternalPtr` [`RookHandle`].
///
/// # Returns
/// Tag [`RookHandle`] (`RookHandle::NULL` if `NULL` or invalid).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_extptr_tag(
    ctx: *mut RookContext,
    ext_h: RookHandle,
) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            port.extptr_tag(ext_h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                RookHandle::NULL
            })
        })
    }
}

/// Returns the `protected` object handle stored on `ExternalPtr` `ext_h`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `ext_h` - Target `ExternalPtr` [`RookHandle`].
///
/// # Returns
/// Protected [`RookHandle`] (`RookHandle::NULL` if `NULL` or invalid).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_extptr_prot(
    ctx: *mut RookContext,
    ext_h: RookHandle,
) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            port.extptr_prot(ext_h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                RookHandle::NULL
            })
        })
    }
}
