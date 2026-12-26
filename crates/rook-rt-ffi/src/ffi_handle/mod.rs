// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Zero-copy generational `RookHandle` table, RAII pin scopes, and C23 `extern "C"` ABI.
//!
//! Implements the R 4.5-4.6 encapsulated foreign C23/C++/Rust interface (`rook_ext.h`) with:
//! - Opaque generational [`RookHandle`] and [`RookPinScope`] values (zero raw `SEXPREC` exposure).
//! - Direct zero-copy `*const T` borrows (`rook_ffi_ro_*_ptr`) and single-owner in-place `*mut T`
//!   Copy-On-Modify pointers (`rook_ffi_rw_*_ptr`).
//! - Structured `longjmp`-free [`RookFfiStatus`] error propagation across closures, lists,
//!   attributes, environments, `S4` slots, and `ExternalPtr` C finalizers.

/// Generational [`FfiHandleArena`], [`RookHandle`], [`RookPinScope`], and [`RookContext`].
///
mod arena;
/// `C23` scalar, UTF-8 string, list, attribute, environment, closure, `S4`, and `ExternalPtr` ABI.
///
mod c23_attrs_objects;
/// `C23` handle lifecycle, RAII scope, zero-copy slice pointer, and vector allocation ABI.
///
mod c23_handles_vecs;
/// DLL routine registrar (`RookDllRegistrar`), `rook_compat_*` shim, and `C23` `AltRep` ABI.
///
mod registrar_compat;

pub use arena::{
    FfiHandleArena, RookContext, RookHandle, RookPinScope, invoke_handle_kernel,
    verify_dbl_slice_no_na,
};
pub use c23_attrs_objects::{
    rook_ffi_call_closure, rook_ffi_env_get, rook_ffi_env_set, rook_ffi_extptr_addr,
    rook_ffi_extptr_clear, rook_ffi_extptr_prot, rook_ffi_extptr_tag, rook_ffi_get_attr,
    rook_ffi_get_class, rook_ffi_get_dim, rook_ffi_get_names, rook_ffi_global_env,
    rook_ffi_list_get, rook_ffi_list_set, rook_ffi_make_extptr, rook_ffi_s4_get_slot,
    rook_ffi_s4_set_slot, rook_ffi_scalar_dbl, rook_ffi_scalar_int, rook_ffi_scalar_lgl,
    rook_ffi_scalar_str, rook_ffi_set_attr, rook_ffi_set_class, rook_ffi_set_dim,
    rook_ffi_set_names, rook_ffi_set_str_elem, rook_ffi_str_utf8_view,
};
pub use c23_handles_vecs::{
    rook_ffi_clear_error, rook_ffi_clone_value, rook_ffi_compat_lgl_i32_ptr, rook_ffi_cow_refcount,
    rook_ffi_ctx_has_error, rook_ffi_handle_is_null, rook_ffi_handle_is_valid, rook_ffi_handle_len,
    rook_ffi_handle_type, rook_ffi_is_no_na_dbl, rook_ffi_last_status, rook_ffi_new_chr,
    rook_ffi_new_cplx, rook_ffi_new_dbl, rook_ffi_new_int, rook_ffi_new_lgl, rook_ffi_new_list,
    rook_ffi_new_raw, rook_ffi_null_handle, rook_ffi_raise_error, rook_ffi_ro_cplx_ptr,
    rook_ffi_ro_dbl_ptr, rook_ffi_ro_int_ptr, rook_ffi_ro_lgl_ptr, rook_ffi_ro_raw_ptr,
    rook_ffi_rw_cplx_ptr, rook_ffi_rw_dbl_ptr, rook_ffi_rw_int_ptr, rook_ffi_rw_raw_ptr,
    rook_ffi_scope_pop, rook_ffi_scope_push, rook_ffi_set_lgl_elem,
};
pub use registrar_compat::{
    COMPAT_CPLXSXP, COMPAT_INTSXP, COMPAT_LGLSXP, COMPAT_RAWSXP, COMPAT_REALSXP, COMPAT_STRSXP,
    COMPAT_VECSXP, RegisteredFfiSymbol, RookAltRepClassDef, RookCMethodDef, RookCallMethodDef,
    RookDllRegistrar, ffi_tag_to_altrep_elem_kind, rook_compat_alloc_vector,
    rook_compat_current_ctx, rook_compat_enter_ctx, rook_compat_error, rook_compat_get_attrib_cstr,
    rook_compat_leave_ctx, rook_compat_length, rook_compat_mk_string, rook_compat_set_attrib_cstr,
    rook_compat_set_vector_elt, rook_compat_xlength, rook_ffi_altrep_class_id,
    rook_ffi_force_symbols, rook_ffi_is_altrep, rook_ffi_make_altrep,
    rook_ffi_register_altrep_class, rook_ffi_register_routines, rook_ffi_use_dynamic_symbols,
};

use crate::altrep::RookAltRepClassVtable;
use crate::ffi_bridge::RookFfiTypeTag;
use core::ffi::c_void;
use rook_core::{AltRepClassId, RLogical};
use rook_error::RookResult;

/// Byte code representing `FALSE` (`0`) in [`rook_ffi_ro_lgl_ptr`] / [`rook_ffi_scalar_lgl`].
pub const ROOK_FFI_LGL_FALSE: u8 = 0;

/// Byte code representing `TRUE` (`1`) in [`rook_ffi_ro_lgl_ptr`] / [`rook_ffi_scalar_lgl`].
pub const ROOK_FFI_LGL_TRUE: u8 = 1;

/// Byte code representing `NA` (`2`) in [`rook_ffi_ro_lgl_ptr`] / [`rook_ffi_scalar_lgl`].
pub const ROOK_FFI_LGL_NA: u8 = 2;

/// Structured `#[repr(u8)]` status code returned by fallible `rook_ffi_*` operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum RookFfiStatus {
    /// Operation completed without error.
    #[default]
    Ok = 0,
    /// Passed `RookContext*` or required output pointer was null or inactive.
    NullContext = 1,
    /// Supplied [`RookHandle`] was zero, out-of-range, stale, or belonged to a popped scope (`E1405`).
    InvalidHandle = 2,
    /// Operation was invoked on a value of incompatible [`RookFfiTypeTag`].
    TypeMismatch = 3,
    /// Vector, list, or character element index exceeded bounds.
    IndexOutOfBounds = 4,
    /// Requested vector allocation exceeded [`crate::ffi_bridge::MAX_FFI_ALLOC_ELEMS`] or address-space limits (`E0906`).
    AllocLimitExceeded = 5,
    /// [`rook_ffi_scope_pop`] received an out-of-order or invalid [`RookPinScope`].
    ScopeMismatch = 6,
    /// R closure evaluation, environment mutation, or S4/UTF-8 operation raised a runtime error.
    EvalError = 7,
}

/// C23 `#[repr(C)]` complex number layout matching [`rook_core::RComplex`] (`16` bytes).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[repr(C)]
pub struct RookFfiComplex {
    /// Real IEEE-754 `f64` component.
    pub re: f64,
    /// Imaginary IEEE-754 `f64` component.
    pub im: f64,
}

/// Zero-copy UTF-8 string slice view returned by [`rook_ffi_str_utf8_view`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct RookFfiUtf8View {
    /// Pointer to `len` UTF-8 bytes (null when `is_na` is `true` or `len == 0`).
    pub ptr: *const u8,
    /// Byte length of the UTF-8 string element (`0` for `NA_character_`).
    pub len: usize,
    /// `true` iff this element is `NA_character_`.
    pub is_na: bool,
}

impl Default for RookFfiUtf8View {
    /// Returns an empty `NA` [`RookFfiUtf8View`].
    ///
    /// # Returns
    /// Default `NA` string view.
    fn default() -> Self {
        Self {
            ptr: core::ptr::null(),
            len: 0,
            is_na: true,
        }
    }
}

/// Deterministic C external-pointer finalizer callback invoked when an `ExternalPtr` is released.
pub type RookExtPtrFinalizerFn = unsafe extern "C" fn(addr: *mut c_void);

/// C23 foreign `.Call` / `.External` / `.RookCall` zero-copy handle kernel entrypoint signature.
pub type RookHandleKernelFn =
    unsafe extern "C" fn(ctx: *mut RookContext, argc: usize, argv: *const RookHandle) -> RookHandle;

/// Hexagonal runtime session port backing all zero-copy [`RookContext`] C23 FFI operations.
pub trait FfiSessionPort {
    /// Checks whether `h` currently resolves to a live handle.
    ///
    /// # Arguments
    /// * `h` - Candidate [`RookHandle`].
    ///
    /// # Returns
    /// `true` if `h` is live.
    fn handle_is_valid(&self, h: RookHandle) -> bool;

    /// Returns the [`RookFfiTypeTag`] of `h`.
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Resolved [`RookFfiTypeTag`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::FfiStaleOrInvalidHandle`] if `h` is invalid.
    fn handle_type(&self, h: RookHandle) -> RookResult<RookFfiTypeTag>;

    /// Returns the logical element length of `h` (`0` for `NULL`).
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Element count as `u64`.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::FfiStaleOrInvalidHandle`] if `h` is invalid.
    fn handle_len(&self, h: RookHandle) -> RookResult<u64>;

    /// Returns the active Copy-On-Modify strong reference count (`1` when uniquely owned).
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Reference count (`>= 1`).
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::FfiStaleOrInvalidHandle`] if `h` is invalid.
    fn cow_refcount(&self, h: RookHandle) -> RookResult<u32>;

    /// Returns `true` when `h` is a `double` vector currently proven free of `NA_real_`.
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// `true` when `no_na` holds.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::FfiStaleOrInvalidHandle`] if `h` is invalid.
    fn is_no_na_dbl(&self, h: RookHandle) -> RookResult<bool>;

    /// Pushes a nested RAII handle scope.
    ///
    /// # Returns
    /// Newly created [`RookPinScope`].
    fn scope_push(&mut self) -> RookPinScope;

    /// Pops `scope`, preserving `escape` in the enclosing scope and freeing temporary handles.
    ///
    /// # Arguments
    /// * `scope` - Matching [`RookPinScope`].
    /// * `escape` - Optional [`RookHandle`] to promote.
    ///
    /// # Returns
    /// Escaped [`RookHandle`] (or [`RookHandle::NULL`]).
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] on mismatched scope or invalid `escape`.
    fn scope_pop(&mut self, scope: RookPinScope, escape: RookHandle) -> RookResult<RookHandle>;

    /// Deep-clones the R value behind `h` into a uniquely-owned (`refcount == 1`) handle.
    ///
    /// # Arguments
    /// * `h` - Source [`RookHandle`].
    ///
    /// # Returns
    /// Fresh [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid.
    fn clone_value(&mut self, h: RookHandle) -> RookResult<RookHandle>;

    /// Returns a zero-copy read-only `*const f64` pointer into a `double` vector `h`.
    ///
    /// # Arguments
    /// * `h` - Target `double` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*const f64` pointer.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `double`.
    fn ro_dbl_ptr(&mut self, h: RookHandle) -> RookResult<*const f64>;

    /// Returns a zero-copy read-only `*const i32` pointer into an `integer` vector `h`.
    ///
    /// # Arguments
    /// * `h` - Target `integer` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*const i32` pointer.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `integer`.
    fn ro_int_ptr(&mut self, h: RookHandle) -> RookResult<*const i32>;

    /// Returns a zero-copy read-only `*const u8` pointer into a `logical` vector `h` (`0/1/2`).
    ///
    /// # Arguments
    /// * `h` - Target `logical` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*const u8` pointer.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `logical`.
    fn ro_lgl_ptr(&mut self, h: RookHandle) -> RookResult<*const u8>;

    /// Returns a zero-copy read-only `*const u8` pointer into a `raw` byte vector `h`.
    ///
    /// # Arguments
    /// * `h` - Target `raw` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*const u8` pointer.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `raw`.
    fn ro_raw_ptr(&mut self, h: RookHandle) -> RookResult<*const u8>;

    /// Returns a zero-copy read-only `*const RookFfiComplex` pointer into a `complex` vector `h`.
    ///
    /// # Arguments
    /// * `h` - Target `complex` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*const RookFfiComplex` pointer.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `complex`.
    fn ro_cplx_ptr(&mut self, h: RookHandle) -> RookResult<*const RookFfiComplex>;

    /// Returns a writable `*mut f64` pointer into `h` (COW-cloning only if shared).
    ///
    /// # Arguments
    /// * `h` - Target `double` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*mut f64` pointer.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `double`.
    fn rw_dbl_ptr(&mut self, h: RookHandle) -> RookResult<*mut f64>;

    /// Returns a writable `*mut i32` pointer into `h` (COW-cloning only if shared).
    ///
    /// # Arguments
    /// * `h` - Target `integer` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*mut i32` pointer.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `integer`.
    fn rw_int_ptr(&mut self, h: RookHandle) -> RookResult<*mut i32>;

    /// Returns a writable `*mut u8` pointer into `h` (`0` COW copies when `strong_count == 1`).
    ///
    /// # Arguments
    /// * `h` - Target `raw` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*mut u8` pointer.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `raw`.
    fn rw_raw_ptr(&mut self, h: RookHandle) -> RookResult<*mut u8>;

    /// Returns a writable `*mut RookFfiComplex` pointer into `h` (`0` COW copies when unique).
    ///
    /// # Arguments
    /// * `h` - Target `complex` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*mut RookFfiComplex` pointer.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `complex`.
    fn rw_cplx_ptr(&mut self, h: RookHandle) -> RookResult<*mut RookFfiComplex>;

    /// Returns a staged `int32_t*` (`0 / 1 / INT32_MIN`) compatibility buffer for `LOGICAL(x)`.
    ///
    /// # Arguments
    /// * `h` - Target `logical` [`RookHandle`].
    ///
    /// # Returns
    /// Writable `*mut i32` buffer pointer.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `logical`.
    fn compat_lgl_i32_ptr(&mut self, h: RookHandle) -> RookResult<*mut i32>;

    /// Allocates a zero-initialized uniquely-owned `double` vector of length `len`.
    ///
    /// # Arguments
    /// * `len` - Validated element count.
    ///
    /// # Returns
    /// `(RookHandle, *mut f64)`.
    fn new_dbl(&mut self, len: usize) -> (RookHandle, *mut f64);

    /// Allocates a zero-initialized uniquely-owned `integer` vector of length `len`.
    ///
    /// # Arguments
    /// * `len` - Validated element count.
    ///
    /// # Returns
    /// `(RookHandle, *mut i32)`.
    fn new_int(&mut self, len: usize) -> (RookHandle, *mut i32);

    /// Allocates a `FALSE`-initialized uniquely-owned `logical` vector of length `len`.
    ///
    /// # Arguments
    /// * `len` - Validated element count.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    fn new_lgl(&mut self, len: usize) -> RookHandle;

    /// Sets `index` (0-based) of logical vector `h` to `val` (triggering COW if shared).
    ///
    /// # Arguments
    /// * `h` - Target `logical` [`RookHandle`].
    /// * `index` - Zero-based element index.
    /// * `val` - Validated [`RLogical`] scalar.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] on invalid handle, type mismatch, or out-of-bounds index.
    fn set_lgl_elem(&mut self, h: RookHandle, index: usize, val: RLogical) -> RookResult<()>;

    /// Allocates a zero-initialized uniquely-owned `raw` byte vector of length `len`.
    ///
    /// # Arguments
    /// * `len` - Validated byte count.
    ///
    /// # Returns
    /// `(RookHandle, *mut u8)`.
    fn new_raw(&mut self, len: usize) -> (RookHandle, *mut u8);

    /// Allocates a zero-initialized uniquely-owned `complex` vector of length `len`.
    ///
    /// # Arguments
    /// * `len` - Validated element count.
    ///
    /// # Returns
    /// `(RookHandle, *mut RookFfiComplex)`.
    fn new_cplx(&mut self, len: usize) -> (RookHandle, *mut RookFfiComplex);

    /// Allocates an empty-string-initialized `character` vector of length `len`.
    ///
    /// # Arguments
    /// * `len` - Validated element count.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    fn new_chr(&mut self, len: usize) -> RookHandle;

    /// Allocates a `NULL`-initialized generic `list` vector of length `len`.
    ///
    /// # Arguments
    /// * `len` - Validated element count.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    fn new_list(&mut self, len: usize) -> RookHandle;

    /// Allocates a 1-element `character` vector (`None` produces `NA_character_`).
    ///
    /// # Arguments
    /// * `text` - Optional UTF-8 string slice.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    fn scalar_str(&mut self, text: Option<&str>) -> RookHandle;

    /// Returns a zero-copy UTF-8 slice view into element `index` (0-based) of `h`.
    ///
    /// # Arguments
    /// * `h` - Target `character` [`RookHandle`].
    /// * `index` - Zero-based element index.
    ///
    /// # Returns
    /// [`RookFfiUtf8View`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] on invalid handle, non-character type, or out-of-bounds index.
    fn str_utf8_view(&self, h: RookHandle, index: usize) -> RookResult<RookFfiUtf8View>;

    /// Sets element `index` (0-based) of `character` vector `h` to `text` (`None` = `NA`).
    ///
    /// # Arguments
    /// * `h` - Target `character` [`RookHandle`].
    /// * `index` - Zero-based element index.
    /// * `text` - Optional UTF-8 string value.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] on invalid handle, non-character type, or out-of-bounds index.
    fn set_str_elem(&mut self, h: RookHandle, index: usize, text: Option<&str>) -> RookResult<()>;

    /// Extracts element `index` (0-based) from generic `list` `list_h`.
    ///
    /// # Arguments
    /// * `list_h` - Target `list` [`RookHandle`].
    /// * `index` - Zero-based element index.
    ///
    /// # Returns
    /// [`RookHandle`] for the extracted element.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] on invalid handle, non-list type, or out-of-bounds index.
    fn list_get(&mut self, list_h: RookHandle, index: usize) -> RookResult<RookHandle>;

    /// Replaces element `index` (0-based) of generic `list` `list_h` with `elem_h` (COW-safe).
    ///
    /// # Arguments
    /// * `list_h` - Target `list` [`RookHandle`].
    /// * `index` - Zero-based element index.
    /// * `elem_h` - Replacement element [`RookHandle`] (`RookHandle::NULL` stores `RVal::Null`).
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] on invalid handle, non-list type, or out-of-bounds index.
    fn list_set(&mut self, list_h: RookHandle, index: usize, elem_h: RookHandle) -> RookResult<()>;

    /// Reads attribute `attr_name` (`"names"`, `"dim"`, `"class"`, or custom) from `h`.
    ///
    /// # Arguments
    /// * `h` - Target object [`RookHandle`].
    /// * `attr_name` - Attribute key name.
    ///
    /// # Returns
    /// Attribute [`RookHandle`] (`RookHandle::NULL` when absent).
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid.
    fn get_attr(&mut self, h: RookHandle, attr_name: &str) -> RookResult<RookHandle>;

    /// Sets or removes (`val_h.is_null()`) attribute `attr_name` on `h` (COW-safe).
    ///
    /// # Arguments
    /// * `h` - Target object [`RookHandle`].
    /// * `attr_name` - Attribute key name.
    /// * `val_h` - Attribute value [`RookHandle`] (`RookHandle::NULL` removes the attribute).
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] on invalid handle or invalid attribute domain (`dim` product mismatch).
    fn set_attr(&mut self, h: RookHandle, attr_name: &str, val_h: RookHandle) -> RookResult<()>;

    /// Returns a [`RookHandle`] referencing `.GlobalEnv`.
    ///
    /// # Returns
    /// `.GlobalEnv` [`RookHandle`].
    fn global_env(&mut self) -> RookHandle;

    /// Looks up `sym` inside environment `env_h` (walking parents when `inherits` is `true`).
    ///
    /// # Arguments
    /// * `env_h` - Environment [`RookHandle`].
    /// * `sym` - Variable name to resolve.
    /// * `inherits` - Whether to search enclosing environments.
    ///
    /// # Returns
    /// Bound value [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `env_h` is not an environment, `sym` is unbound, or forcing fails.
    fn env_get(&mut self, env_h: RookHandle, sym: &str, inherits: bool) -> RookResult<RookHandle>;

    /// Binds `sym` to `val_h` inside environment `env_h` (respecting sealed/locked environments).
    ///
    /// # Arguments
    /// * `env_h` - Environment [`RookHandle`].
    /// * `sym` - Binding symbol name.
    /// * `val_h` - Value [`RookHandle`] (`RookHandle::NULL` binds `RVal::Null`).
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `env_h` is invalid, not an environment, or sealed (`E1404`).
    fn env_set(&mut self, env_h: RookHandle, sym: &str, val_h: RookHandle) -> RookResult<()>;

    /// Invokes an R `closure` or `builtin` `fun_h` with positional `args` without `longjmp`.
    ///
    /// # Arguments
    /// * `fun_h` - Callable [`RookHandle`].
    /// * `args` - Positional argument [`RookHandle`] slice.
    ///
    /// # Returns
    /// Returned value [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `fun_h` is not callable or the R call raises an uncaught error.
    fn call_closure(&mut self, fun_h: RookHandle, args: &[RookHandle]) -> RookResult<RookHandle>;

    /// Reads slot `slot_name` from an `S4` object `s4_h`.
    ///
    /// # Arguments
    /// * `s4_h` - Target `S4` [`RookHandle`].
    /// * `slot_name` - Slot identifier.
    ///
    /// # Returns
    /// Slot value [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `s4_h` is not `S4` or `slot_name` does not exist.
    fn s4_get_slot(&mut self, s4_h: RookHandle, slot_name: &str) -> RookResult<RookHandle>;

    /// Writes `val_h` into slot `slot_name` on `S4` object `s4_h` (COW-safe).
    ///
    /// # Arguments
    /// * `s4_h` - Target `S4` [`RookHandle`].
    /// * `slot_name` - Slot identifier.
    /// * `val_h` - Replacement slot value [`RookHandle`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `s4_h` is not `S4` or `slot_name` is invalid.
    fn s4_set_slot(
        &mut self,
        s4_h: RookHandle,
        slot_name: &str,
        val_h: RookHandle,
    ) -> RookResult<()>;

    /// Creates an `ExternalPtr` wrapping `addr`, `tag_h`, `prot_h`, and optional C `finalizer`.
    ///
    /// # Arguments
    /// * `addr` - Opaque C pointer (`*mut c_void`).
    /// * `tag_h` - Optional R tag object handle (`RookHandle::NULL` for `NULL`).
    /// * `prot_h` - Optional R protected object handle (`RookHandle::NULL` for `NULL`).
    /// * `finalizer` - Optional deterministic C finalizer callback.
    ///
    /// # Returns
    /// `ExternalPtr` [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `tag_h` or `prot_h` is stale.
    fn make_extptr(
        &mut self,
        addr: *mut c_void,
        tag_h: RookHandle,
        prot_h: RookHandle,
        finalizer: Option<RookExtPtrFinalizerFn>,
    ) -> RookResult<RookHandle>;

    /// Returns the raw `*mut c_void` stored inside `ext_h`.
    ///
    /// # Arguments
    /// * `ext_h` - `ExternalPtr` [`RookHandle`].
    ///
    /// # Returns
    /// Stored C pointer (`null_mut()` if cleared).
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `ext_h` is invalid or not an `ExternalPtr`.
    fn extptr_addr(&self, ext_h: RookHandle) -> RookResult<*mut c_void>;

    /// Clears `ext_h`'s pointer to `null_mut()` and runs its C finalizer if not yet run.
    ///
    /// # Arguments
    /// * `ext_h` - `ExternalPtr` [`RookHandle`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `ext_h` is invalid or not an `ExternalPtr`.
    fn extptr_clear(&mut self, ext_h: RookHandle) -> RookResult<()>;

    /// Returns the `tag` object handle attached to `ext_h`.
    ///
    /// # Arguments
    /// * `ext_h` - `ExternalPtr` [`RookHandle`].
    ///
    /// # Returns
    /// Tag [`RookHandle`] (`RookHandle::NULL` when `NULL`).
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `ext_h` is invalid or not an `ExternalPtr`.
    fn extptr_tag(&mut self, ext_h: RookHandle) -> RookResult<RookHandle>;

    /// Returns the `protected` object handle attached to `ext_h`.
    ///
    /// # Arguments
    /// * `ext_h` - `ExternalPtr` [`RookHandle`].
    ///
    /// # Returns
    /// Protected [`RookHandle`] (`RookHandle::NULL` when `NULL`).
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `ext_h` is invalid or not an `ExternalPtr`.
    fn extptr_prot(&mut self, ext_h: RookHandle) -> RookResult<RookHandle>;

    /// Registers a custom `C23` foreign `AltRep` class descriptor.
    ///
    /// # Arguments
    /// * `class_name` - Non-empty `AltRep` class name.
    /// * `package_name` - Non-empty owning package name.
    /// * `vtable` - Foreign `C23` callback method table.
    ///
    /// # Returns
    /// Assigned [`AltRepClassId`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `class_name` or `package_name` is empty.
    fn register_altrep_class(
        &mut self,
        class_name: &str,
        package_name: &str,
        vtable: RookAltRepClassVtable,
    ) -> RookResult<AltRepClassId>;

    /// Instantiates a registered `C23` foreign `AltRep` vector handle.
    ///
    /// # Arguments
    /// * `class_id` - Registered [`AltRepClassId`].
    /// * `len` - Logical 64-bit element count.
    /// * `state_addr` - Opaque `void*` foreign state address.
    /// * `state_finalizer` - Optional deterministic C finalizer freeing `state_addr`.
    ///
    /// # Returns
    /// New `AltRep` vector [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `class_id` is unknown or not a foreign C23 class.
    fn make_altrep(
        &mut self,
        class_id: AltRepClassId,
        len: u64,
        state_addr: usize,
        state_finalizer: Option<RookExtPtrFinalizerFn>,
    ) -> RookResult<RookHandle>;

    /// Queries whether `h` references an unmaterialized [`crate::altrep::AltRepVector`].
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// `true` when `h` is backed by an unmaterialized `AltRep` representation.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or stale.
    fn is_altrep(&self, h: RookHandle) -> RookResult<bool>;

    /// Returns the raw 1-based [`AltRepClassId`] of `h` (`0` if `h` is not an `AltRep` vector).
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Raw 1-based class id (`0` when eager/non-`AltRep`).
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or stale.
    fn altrep_class_id(&self, h: RookHandle) -> RookResult<u32>;

    /// Synchronizes staged compatibility buffers and re-verifies `no_na` on dirty `double` vectors.
    ///
    /// # Returns
    /// `Ok(())` on clean synchronization.
    ///
    /// # Errors
    /// Propagates synchronization errors.
    fn sync_dirty_buffers(&mut self) -> RookResult<()>;
}
