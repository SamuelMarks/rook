// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Safe Rust extension SDK and embedded C23 headers for `rook` R 4.6 native packages (`rook-ext-sdk`).
//!
//! Wraps [`rook_rt::RookContext`], [`rook_rt::RookHandle`], and [`rook_rt::RookPinScope`] in safe,
//! strongly-typed Rust slices, RAII pin scopes, typed Rust `Box<T>` external-pointer finalizers,
//! and unwind-free `extern "C"` entrypoint runners, alongside the canonical embedded
//! `share/include/rook_ext.h` and `share/include/rook_compat_api.h` header sources.

use core::ffi::c_void;
use core::marker::PhantomData;
use rook_core::{AltRepClassId, RLogical};
use rook_error::{RookError, RookResult};
use rook_rt::{
    RookAltRepClassDef, RookCMethodDef, RookCallMethodDef, RookContext, RookDllRegistrar,
    RookExtPtrFinalizerFn, RookFfiComplex, RookFfiStatus, RookFfiTypeTag, RookFfiUtf8View,
    RookHandle, RookHandleKernelFn, Sortedness, rook_ffi_altrep_class_id, rook_ffi_call_closure,
    rook_ffi_clear_error, rook_ffi_clone_value, rook_ffi_cow_refcount, rook_ffi_env_get,
    rook_ffi_env_set, rook_ffi_extptr_addr, rook_ffi_extptr_clear, rook_ffi_extptr_prot,
    rook_ffi_extptr_tag, rook_ffi_force_symbols, rook_ffi_get_attr, rook_ffi_get_class,
    rook_ffi_get_dim, rook_ffi_get_names, rook_ffi_global_env, rook_ffi_handle_is_valid,
    rook_ffi_handle_len, rook_ffi_handle_type, rook_ffi_is_altrep, rook_ffi_is_no_na_dbl,
    rook_ffi_list_get, rook_ffi_list_set, rook_ffi_make_altrep, rook_ffi_make_extptr,
    rook_ffi_new_chr, rook_ffi_new_cplx, rook_ffi_new_dbl, rook_ffi_new_int, rook_ffi_new_lgl,
    rook_ffi_new_list, rook_ffi_new_raw, rook_ffi_raise_error, rook_ffi_register_altrep_class,
    rook_ffi_register_routines, rook_ffi_ro_cplx_ptr, rook_ffi_ro_dbl_ptr, rook_ffi_ro_int_ptr,
    rook_ffi_ro_lgl_ptr, rook_ffi_ro_raw_ptr, rook_ffi_rw_cplx_ptr, rook_ffi_rw_dbl_ptr,
    rook_ffi_rw_int_ptr, rook_ffi_rw_raw_ptr, rook_ffi_s4_get_slot, rook_ffi_s4_set_slot,
    rook_ffi_scalar_dbl, rook_ffi_scalar_int, rook_ffi_scalar_lgl, rook_ffi_scalar_str,
    rook_ffi_scope_pop, rook_ffi_scope_push, rook_ffi_set_attr, rook_ffi_set_class,
    rook_ffi_set_dim, rook_ffi_set_lgl_elem, rook_ffi_set_names, rook_ffi_set_str_elem,
    rook_ffi_str_utf8_view, rook_ffi_use_dynamic_symbols,
};
use std::ffi::CString;

/// Embedded canonical UTF-8 source text of `share/include/rook_ext.h`.
pub const ROOK_EXT_H_SOURCE: &str = include_str!("../../../share/include/rook_ext.h");

/// Embedded canonical UTF-8 source text of `share/include/rook_compat_api.h`.
pub const ROOK_COMPAT_API_H_SOURCE: &str = include_str!("../../../share/include/rook_compat_api.h");

/// Deterministic `extern "C"` finalizer dropping a heap-allocated Rust `Box<T>` external pointer.
///
/// # Arguments
/// * `addr` - Raw `*mut c_void` previously produced by `Box::into_raw(Box::new(value))`.
///
/// # Safety
/// `addr` must be either null or a uniquely owned `Box<T>` pointer created by [`ExtContext::make_boxed_extptr`].
unsafe extern "C" fn drop_boxed_rust_payload<T: 'static>(addr: *mut c_void) {
    // SAFETY: `make_boxed_extptr::<T>` allocated non-null `addr` via `Box::into_raw`, and `FfiExtPtrState` invokes this at most once.
    let _ = unsafe { Box::from_raw(addr.cast::<T>()) };
}

/// Converts a non-`Ok` [`RookFfiStatus`] into a descriptive [`RookError::Runtime`].
///
/// # Arguments
/// * `status` - Status returned by an underlying `rook_ffi_*` function.
/// * `context_op` - Human-readable SDK operation name.
///
/// # Returns
/// `Ok(())` when `status == RookFfiStatus::Ok`.
///
/// # Errors
/// Returns [`RookError::Runtime`] describing `status` and `context_op`.
pub fn check_ffi_status(status: RookFfiStatus, context_op: &'static str) -> RookResult<()> {
    if status == RookFfiStatus::Ok {
        Ok(())
    } else {
        Err(RookError::Runtime {
            message: format!("rook-ext-sdk {context_op} failed with status {status:?}"),
            span: None,
        })
    }
}

/// Safe, lifetime-bound Rust extension wrapper around an active [`RookContext`] pointer.
#[derive(Debug)]
pub struct ExtContext<'ctx> {
    /// Non-null active context pointer.
    raw: *mut RookContext,
    /// Invariant lifetime tying borrowed vector slices to the active FFI invocation.
    _marker: PhantomData<&'ctx mut RookContext>,
}

impl ExtContext<'_> {
    /// Wraps a raw `*mut RookContext` passed to a [`RookHandleKernelFn`] entrypoint.
    ///
    /// # Arguments
    /// * `raw` - Raw mutable [`RookContext`] pointer.
    ///
    /// # Returns
    /// Validated [`ExtContext`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `raw` is null.
    ///
    /// # Safety
    /// When non-null, `raw` must point to an active [`RookContext`] valid for `'ctx`.
    pub unsafe fn from_raw(raw: *mut RookContext) -> RookResult<Self> {
        if raw.is_null() {
            return Err(RookError::Runtime {
                message: "null RookContext pointer passed to ExtContext::from_raw".to_owned(),
                span: None,
            });
        }
        Ok(Self {
            raw,
            _marker: PhantomData,
        })
    }

    /// Returns the underlying raw `*mut RookContext` pointer.
    ///
    /// # Returns
    /// Non-null `*mut RookContext`.
    #[must_use]
    pub const fn as_raw_ptr(&mut self) -> *mut RookContext {
        self.raw
    }

    /// Executes `body` inside a nested RAII pin scope, automatically popping temporary handles on
    /// both `Ok` (escaping the returned [`RookHandle`]) and `Err` (escaping nothing).
    ///
    /// # Arguments
    /// * `body` - Closure allocating temporary handles inside the nested scope.
    ///
    /// # Returns
    /// Escaped [`RookHandle`] promoted into the enclosing scope.
    ///
    /// # Errors
    /// Propagates any [`RookError`] returned by `body` or scope-stack validation.
    pub fn with_scope(
        &mut self,
        body: &mut dyn FnMut(&mut Self) -> RookResult<RookHandle>,
    ) -> RookResult<RookHandle> {
        // SAFETY: `self.raw` is a valid active `RookContext`.
        let scope = unsafe { rook_ffi_scope_push(self.raw) };
        if scope.is_invalid() {
            return Err(RookError::Runtime {
                message: "rook_ffi_scope_push returned invalid scope".to_owned(),
                span: None,
            });
        }
        match body(self) {
            Ok(escape) => {
                // SAFETY: `self.raw` is valid and `scope` is on top of the scope stack.
                let out = unsafe { rook_ffi_scope_pop(self.raw, scope, escape) };
                Ok(out)
            }
            Err(err) => {
                // SAFETY: Always unwind our pushed pin scope cleanly on error.
                let _ = unsafe { rook_ffi_scope_pop(self.raw, scope, RookHandle::NULL) };
                Err(err)
            }
        }
    }

    /// Queries whether `h` resolves to a live value handle in this context.
    ///
    /// # Arguments
    /// * `h` - Candidate [`RookHandle`].
    ///
    /// # Returns
    /// `true` if `h` is live.
    #[must_use]
    pub fn is_valid(&self, h: RookHandle) -> bool {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_handle_is_valid(self.raw.cast_const(), h) }
    }

    /// Returns the [`RookFfiTypeTag`] of `h`.
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// [`RookFfiTypeTag`].
    #[must_use]
    pub fn type_of(&self, h: RookHandle) -> RookFfiTypeTag {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_handle_type(self.raw.cast_const(), h) }
    }

    /// Returns the `usize` element count of `h`.
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Element count.
    #[must_use]
    pub fn len_of(&self, h: RookHandle) -> usize {
        // SAFETY: `self.raw` is valid.
        let n = unsafe { rook_ffi_handle_len(self.raw.cast_const(), h) };
        usize::try_from(n).unwrap_or(0)
    }

    /// Returns the active Copy-On-Modify strong reference count of `h` (`1` = single owner).
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Strong reference count.
    #[must_use]
    pub fn cow_refcount(&self, h: RookHandle) -> u32 {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_cow_refcount(self.raw.cast_const(), h) }
    }

    /// Queries whether `h` is a `double` vector proven free of `NA_real_`.
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// `true` if `no_na` fast-path flag is set.
    #[must_use]
    pub fn is_no_na_dbl(&self, h: RookHandle) -> bool {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_is_no_na_dbl(self.raw.cast_const(), h) }
    }

    /// Deep-clones `h` into a fresh single-owner (`refcount == 1`) handle.
    ///
    /// # Arguments
    /// * `h` - Source [`RookHandle`].
    ///
    /// # Returns
    /// Cloned [`RookHandle`].
    pub fn clone_handle(&mut self, h: RookHandle) -> RookHandle {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_clone_value(self.raw, h) }
    }

    /// Borrows a zero-copy `&[f64]` slice from `double` vector `h`.
    ///
    /// # Arguments
    /// * `h` - Target `double` [`RookHandle`].
    ///
    /// # Returns
    /// Zero-copy `&[f64]` slice.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `h` is invalid or not a `double` vector.
    pub fn ro_dbl_slice(&mut self, h: RookHandle) -> RookResult<&[f64]> {
        let len = self.len_of(h);
        // SAFETY: `self.raw` is valid.
        let ptr = unsafe { rook_ffi_ro_dbl_ptr(self.raw, h) };
        if ptr.is_null() {
            return Err(RookError::Runtime {
                message: "expected double vector in ExtContext::ro_dbl_slice".to_owned(),
                span: None,
            });
        }
        if len == 0 {
            Ok(&[])
        } else {
            // SAFETY: Non-null `ptr` points to `len` contiguous `f64` elements pinned for `'ctx`.
            Ok(unsafe { core::slice::from_raw_parts(ptr, len) })
        }
    }

    /// Borrows a zero-copy `&[i32]` slice from `integer` vector `h`.
    ///
    /// # Arguments
    /// * `h` - Target `integer` [`RookHandle`].
    ///
    /// # Returns
    /// Zero-copy `&[i32]` slice.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `h` is invalid or not an `integer` vector.
    pub fn ro_int_slice(&mut self, h: RookHandle) -> RookResult<&[i32]> {
        let len = self.len_of(h);
        // SAFETY: `self.raw` is valid.
        let ptr = unsafe { rook_ffi_ro_int_ptr(self.raw, h) };
        if ptr.is_null() {
            return Err(RookError::Runtime {
                message: "expected integer vector in ExtContext::ro_int_slice".to_owned(),
                span: None,
            });
        }
        if len == 0 {
            Ok(&[])
        } else {
            // SAFETY: Non-null `ptr` points to `len` contiguous `i32` elements.
            Ok(unsafe { core::slice::from_raw_parts(ptr, len) })
        }
    }

    /// Borrows a zero-copy `&[u8]` (`0 = FALSE, 1 = TRUE, 2 = NA`) slice from `logical` vector `h`.
    ///
    /// # Arguments
    /// * `h` - Target `logical` [`RookHandle`].
    ///
    /// # Returns
    /// Zero-copy `&[u8]` slice.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `h` is invalid or not a `logical` vector.
    pub fn ro_lgl_slice(&mut self, h: RookHandle) -> RookResult<&[u8]> {
        let len = self.len_of(h);
        // SAFETY: `self.raw` is valid.
        let ptr = unsafe { rook_ffi_ro_lgl_ptr(self.raw, h) };
        if ptr.is_null() {
            return Err(RookError::Runtime {
                message: "expected logical vector in ExtContext::ro_lgl_slice".to_owned(),
                span: None,
            });
        }
        if len == 0 {
            Ok(&[])
        } else {
            // SAFETY: Non-null `ptr` points to `len` contiguous `u8` logical bytes.
            Ok(unsafe { core::slice::from_raw_parts(ptr, len) })
        }
    }

    /// Borrows a zero-copy `&[u8]` slice from `raw` byte vector `h`.
    ///
    /// # Arguments
    /// * `h` - Target `raw` [`RookHandle`].
    ///
    /// # Returns
    /// Zero-copy `&[u8]` slice.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `h` is invalid or not a `raw` vector.
    pub fn ro_raw_slice(&mut self, h: RookHandle) -> RookResult<&[u8]> {
        let len = self.len_of(h);
        // SAFETY: `self.raw` is valid.
        let ptr = unsafe { rook_ffi_ro_raw_ptr(self.raw, h) };
        if ptr.is_null() {
            return Err(RookError::Runtime {
                message: "expected raw vector in ExtContext::ro_raw_slice".to_owned(),
                span: None,
            });
        }
        if len == 0 {
            Ok(&[])
        } else {
            // SAFETY: Non-null `ptr` points to `len` contiguous bytes.
            Ok(unsafe { core::slice::from_raw_parts(ptr, len) })
        }
    }

    /// Borrows a zero-copy `&[RookFfiComplex]` slice from `complex` vector `h`.
    ///
    /// # Arguments
    /// * `h` - Target `complex` [`RookHandle`].
    ///
    /// # Returns
    /// Zero-copy `&[RookFfiComplex]` slice.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `h` is invalid or not a `complex` vector.
    pub fn ro_cplx_slice(&mut self, h: RookHandle) -> RookResult<&[RookFfiComplex]> {
        let len = self.len_of(h);
        // SAFETY: `self.raw` is valid.
        let ptr = unsafe { rook_ffi_ro_cplx_ptr(self.raw, h) };
        if ptr.is_null() {
            return Err(RookError::Runtime {
                message: "expected complex vector in ExtContext::ro_cplx_slice".to_owned(),
                span: None,
            });
        }
        if len == 0 {
            Ok(&[])
        } else {
            // SAFETY: Non-null `ptr` points to `len` contiguous `RookFfiComplex` elements.
            Ok(unsafe { core::slice::from_raw_parts(ptr, len) })
        }
    }

    /// Acquires a mutable `&mut [f64]` slice on `h` (`0` COW copies when single-owner).
    ///
    /// # Arguments
    /// * `h` - Target `double` [`RookHandle`].
    ///
    /// # Returns
    /// Mutable `&mut [f64]` slice.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `h` is invalid or not a `double` vector.
    pub fn rw_dbl_slice(&mut self, h: RookHandle) -> RookResult<&mut [f64]> {
        let len = self.len_of(h);
        // SAFETY: `self.raw` is valid.
        let ptr = unsafe { rook_ffi_rw_dbl_ptr(self.raw, h) };
        if ptr.is_null() {
            return Err(RookError::Runtime {
                message: "expected double vector in ExtContext::rw_dbl_slice".to_owned(),
                span: None,
            });
        }
        if len == 0 {
            Ok(&mut [])
        } else {
            // SAFETY: `rook_ffi_rw_dbl_ptr` ensures unique `Rc` ownership of `len` elements.
            Ok(unsafe { core::slice::from_raw_parts_mut(ptr, len) })
        }
    }

    /// Acquires a mutable `&mut [i32]` slice on `h` (`0` COW copies when single-owner).
    ///
    /// # Arguments
    /// * `h` - Target `integer` [`RookHandle`].
    ///
    /// # Returns
    /// Mutable `&mut [i32]` slice.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `h` is invalid or not an `integer` vector.
    pub fn rw_int_slice(&mut self, h: RookHandle) -> RookResult<&mut [i32]> {
        let len = self.len_of(h);
        // SAFETY: `self.raw` is valid.
        let ptr = unsafe { rook_ffi_rw_int_ptr(self.raw, h) };
        if ptr.is_null() {
            return Err(RookError::Runtime {
                message: "expected integer vector in ExtContext::rw_int_slice".to_owned(),
                span: None,
            });
        }
        if len == 0 {
            Ok(&mut [])
        } else {
            // SAFETY: `rook_ffi_rw_int_ptr` ensures unique `Rc` ownership of `len` elements.
            Ok(unsafe { core::slice::from_raw_parts_mut(ptr, len) })
        }
    }

    /// Acquires a mutable `&mut [u8]` slice on `raw` vector `h` (`0` COW copies when single-owner).
    ///
    /// # Arguments
    /// * `h` - Target `raw` [`RookHandle`].
    ///
    /// # Returns
    /// Mutable `&mut [u8]` slice.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `h` is invalid or not a `raw` vector.
    pub fn rw_raw_slice(&mut self, h: RookHandle) -> RookResult<&mut [u8]> {
        let len = self.len_of(h);
        // SAFETY: `self.raw` is valid.
        let ptr = unsafe { rook_ffi_rw_raw_ptr(self.raw, h) };
        if ptr.is_null() {
            return Err(RookError::Runtime {
                message: "expected raw vector in ExtContext::rw_raw_slice".to_owned(),
                span: None,
            });
        }
        if len == 0 {
            Ok(&mut [])
        } else {
            // SAFETY: `rook_ffi_rw_raw_ptr` ensures unique `Rc` ownership of `len` bytes.
            Ok(unsafe { core::slice::from_raw_parts_mut(ptr, len) })
        }
    }

    /// Acquires a mutable `&mut [RookFfiComplex]` slice on `complex` vector `h`.
    ///
    /// # Arguments
    /// * `h` - Target `complex` [`RookHandle`].
    ///
    /// # Returns
    /// Mutable `&mut [RookFfiComplex]` slice.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `h` is invalid or not a `complex` vector.
    pub fn rw_cplx_slice(&mut self, h: RookHandle) -> RookResult<&mut [RookFfiComplex]> {
        let len = self.len_of(h);
        // SAFETY: `self.raw` is valid.
        let ptr = unsafe { rook_ffi_rw_cplx_ptr(self.raw, h) };
        if ptr.is_null() {
            return Err(RookError::Runtime {
                message: "expected complex vector in ExtContext::rw_cplx_slice".to_owned(),
                span: None,
            });
        }
        if len == 0 {
            Ok(&mut [])
        } else {
            // SAFETY: `rook_ffi_rw_cplx_ptr` ensures unique `Rc` ownership of `len` elements.
            Ok(unsafe { core::slice::from_raw_parts_mut(ptr, len) })
        }
    }

    /// Allocates a new `double` vector of length `len`, invokes `init` on its `&mut [f64]`, and returns its handle.
    ///
    /// # Arguments
    /// * `len` - Element count.
    /// * `init` - Initializer closure populating the allocated buffer in place.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `len` exceeds allocation bounds.
    pub fn alloc_dbl_with(
        &mut self,
        len: usize,
        init: &mut dyn FnMut(&mut [f64]),
    ) -> RookResult<RookHandle> {
        let mut ptr: *mut f64 = core::ptr::null_mut();
        let ulen = u64::try_from(len).unwrap_or(u64::MAX);
        // SAFETY: `self.raw` and `&raw mut ptr` are valid.
        let h = unsafe { rook_ffi_new_dbl(self.raw, ulen, &raw mut ptr) };
        if h.is_null() {
            return Err(RookError::Runtime {
                message: format!("alloc_dbl_with({len}) exceeded FFI allocation bounds"),
                span: None,
            });
        }
        let slice = if len == 0 {
            &mut []
        } else {
            // SAFETY: Non-null `h` guarantees `ptr` points to `len` uniquely-owned `f64` elements.
            unsafe { core::slice::from_raw_parts_mut(ptr, len) }
        };
        init(slice);
        Ok(h)
    }

    /// Allocates a new `integer` vector of length `len`, invokes `init` on its `&mut [i32]`, and returns its handle.
    ///
    /// # Arguments
    /// * `len` - Element count.
    /// * `init` - Initializer closure populating the allocated buffer in place.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `len` exceeds allocation bounds.
    pub fn alloc_int_with(
        &mut self,
        len: usize,
        init: &mut dyn FnMut(&mut [i32]),
    ) -> RookResult<RookHandle> {
        let mut ptr: *mut i32 = core::ptr::null_mut();
        let ulen = u64::try_from(len).unwrap_or(u64::MAX);
        // SAFETY: `self.raw` and `&raw mut ptr` are valid.
        let h = unsafe { rook_ffi_new_int(self.raw, ulen, &raw mut ptr) };
        if h.is_null() {
            return Err(RookError::Runtime {
                message: format!("alloc_int_with({len}) exceeded FFI allocation bounds"),
                span: None,
            });
        }
        let slice = if len == 0 {
            &mut []
        } else {
            // SAFETY: Non-null `h` guarantees `ptr` points to `len` uniquely-owned `i32` elements.
            unsafe { core::slice::from_raw_parts_mut(ptr, len) }
        };
        init(slice);
        Ok(h)
    }

    /// Allocates a `logical` vector from a slice of [`RLogical`] values.
    ///
    /// # Arguments
    /// * `values` - Input logical slice.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if allocation fails.
    pub fn alloc_lgl_from_slice(&mut self, values: &[RLogical]) -> RookResult<RookHandle> {
        let ulen = u64::try_from(values.len()).unwrap_or(u64::MAX);
        // SAFETY: `self.raw` is valid.
        let h = unsafe { rook_ffi_new_lgl(self.raw, ulen) };
        if h.is_null() {
            return Err(RookError::Runtime {
                message: "rook_ffi_new_lgl allocation failed".to_owned(),
                span: None,
            });
        }
        for (idx, &v) in values.iter().enumerate() {
            let uidx = u64::try_from(idx).unwrap_or(0);
            // SAFETY: `self.raw` is valid and `uidx < ulen` on freshly allocated `h`.
            let _ = unsafe { rook_ffi_set_lgl_elem(self.raw, h, uidx, v.to_ffi_u8()) };
        }
        Ok(h)
    }

    /// Allocates a `raw` byte vector initialized from `bytes`.
    ///
    /// # Arguments
    /// * `bytes` - Source byte slice.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if allocation fails.
    pub fn alloc_raw_from_slice(&mut self, bytes: &[u8]) -> RookResult<RookHandle> {
        let mut ptr: *mut u8 = core::ptr::null_mut();
        let ulen = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        // SAFETY: `self.raw` and `&raw mut ptr` are valid.
        let h = unsafe { rook_ffi_new_raw(self.raw, ulen, &raw mut ptr) };
        if h.is_null() {
            return Err(RookError::Runtime {
                message: "rook_ffi_new_raw allocation failed".to_owned(),
                span: None,
            });
        }
        if !bytes.is_empty() {
            // SAFETY: Non-null `h` with `!bytes.is_empty()` guarantees `ptr` references `bytes.len()` writable bytes.
            unsafe { core::slice::from_raw_parts_mut(ptr, bytes.len()) }.copy_from_slice(bytes);
        }
        Ok(h)
    }

    /// Allocates a `complex` vector initialized from `items`.
    ///
    /// # Arguments
    /// * `items` - Source complex slice.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if allocation fails.
    pub fn alloc_cplx_from_slice(&mut self, items: &[RookFfiComplex]) -> RookResult<RookHandle> {
        let mut ptr: *mut RookFfiComplex = core::ptr::null_mut();
        let ulen = u64::try_from(items.len()).unwrap_or(u64::MAX);
        // SAFETY: `self.raw` and `&raw mut ptr` are valid.
        let h = unsafe { rook_ffi_new_cplx(self.raw, ulen, &raw mut ptr) };
        if h.is_null() {
            return Err(RookError::Runtime {
                message: "rook_ffi_new_cplx allocation failed".to_owned(),
                span: None,
            });
        }
        if !items.is_empty() {
            // SAFETY: Non-null `h` with `!items.is_empty()` guarantees `ptr` references `items.len()` writable elements.
            unsafe { core::slice::from_raw_parts_mut(ptr, items.len()) }.copy_from_slice(items);
        }
        Ok(h)
    }

    /// Allocates a `character` vector from a slice of `Option<&str>` (`None` == `NA_character_`).
    ///
    /// # Arguments
    /// * `strings` - Slice of optional UTF-8 strings.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if allocation fails.
    pub fn alloc_chr_from_slice(&mut self, strings: &[Option<&str>]) -> RookResult<RookHandle> {
        let ulen = u64::try_from(strings.len()).unwrap_or(u64::MAX);
        // SAFETY: `self.raw` is valid.
        let h = unsafe { rook_ffi_new_chr(self.raw, ulen) };
        if h.is_null() {
            return Err(RookError::Runtime {
                message: "rook_ffi_new_chr allocation failed".to_owned(),
                span: None,
            });
        }
        for (idx, opt_s) in strings.iter().enumerate() {
            let uidx = u64::try_from(idx).unwrap_or(0);
            match opt_s {
                None => {
                    // SAFETY: `self.raw` is valid and `uidx < ulen`.
                    let _ = unsafe {
                        rook_ffi_set_str_elem(self.raw, h, uidx, core::ptr::null(), 0, true)
                    };
                }
                Some(s) => {
                    // SAFETY: `s` is valid UTF-8 for `s.len()` bytes and `uidx < ulen`.
                    let _ = unsafe {
                        rook_ffi_set_str_elem(self.raw, h, uidx, s.as_ptr(), s.len(), false)
                    };
                }
            }
        }
        Ok(h)
    }

    /// Borrows a zero-copy UTF-8 `Option<&str>` view of element `index` (0-based) in `character` vector `h`.
    ///
    /// # Arguments
    /// * `h` - Target `character` [`RookHandle`].
    /// * `index` - Zero-based element index.
    ///
    /// # Returns
    /// `Ok(None)` for `NA_character_`, or `Ok(Some(&str))`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on invalid handle, non-character type, out-of-bounds index, or invalid UTF-8.
    pub fn str_elem(&self, h: RookHandle, index: usize) -> RookResult<Option<&str>> {
        let mut view = RookFfiUtf8View::default();
        let uidx = u64::try_from(index).unwrap_or(u64::MAX);
        // SAFETY: `self.raw` and `&raw mut view` are valid.
        let st = unsafe { rook_ffi_str_utf8_view(self.raw.cast_const(), h, uidx, &raw mut view) };
        check_ffi_status(st, "rook_ffi_str_utf8_view")?;
        if view.is_na {
            return Ok(None);
        }
        if view.len == 0 {
            return Ok(Some(""));
        }
        // SAFETY: `view.ptr` points to `view.len` bytes pinned in the active `FfiSessionPort`.
        let bytes = unsafe { core::slice::from_raw_parts(view.ptr, view.len) };
        match core::str::from_utf8(bytes) {
            Ok(text) => Ok(Some(text)),
            Err(e) => Err(RookError::Runtime {
                message: format!("UTF-8 decode error in str_elem: {e}"),
                span: None,
            }),
        }
    }

    /// Allocates a scalar `double`, `integer`, `logical`, or `character` handle.
    ///
    /// # Arguments
    /// * `val` - Scalar `f64`.
    ///
    /// # Returns
    /// Allocated 1-element `double` [`RookHandle`].
    pub fn scalar_dbl(&mut self, val: f64) -> RookHandle {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_scalar_dbl(self.raw, val) }
    }

    /// Allocates a 1-element `integer` [`RookHandle`].
    ///
    /// # Arguments
    /// * `val` - Scalar `i32`.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    pub fn scalar_int(&mut self, val: i32) -> RookHandle {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_scalar_int(self.raw, val) }
    }

    /// Allocates a 1-element `logical` [`RookHandle`].
    ///
    /// # Arguments
    /// * `val` - [`RLogical`] scalar.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    pub fn scalar_lgl(&mut self, val: RLogical) -> RookHandle {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_scalar_lgl(self.raw, val.to_ffi_u8()) }
    }

    /// Allocates a 1-element `character` [`RookHandle`] (`None` == `NA_character_`).
    ///
    /// # Arguments
    /// * `text` - Optional UTF-8 string.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    pub fn scalar_str(&mut self, text: Option<&str>) -> RookHandle {
        match text {
            None => {
                // SAFETY: `self.raw` is valid.
                unsafe { rook_ffi_scalar_str(self.raw, core::ptr::null(), 0, true) }
            }
            Some(s) => {
                // SAFETY: `self.raw` and `s` bytes are valid.
                unsafe { rook_ffi_scalar_str(self.raw, s.as_ptr(), s.len(), false) }
            }
        }
    }

    /// Allocates a generic `list` initialized from `elems`.
    ///
    /// # Arguments
    /// * `elems` - Slice of element [`RookHandle`]s.
    ///
    /// # Returns
    /// Allocated `list` [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if allocation or element assignment fails.
    pub fn alloc_list_from_slice(&mut self, elems: &[RookHandle]) -> RookResult<RookHandle> {
        let ulen = u64::try_from(elems.len()).unwrap_or(u64::MAX);
        // SAFETY: `self.raw` is valid.
        let list_h = unsafe { rook_ffi_new_list(self.raw, ulen) };
        if list_h.is_null() {
            return Err(RookError::Runtime {
                message: "rook_ffi_new_list allocation failed".to_owned(),
                span: None,
            });
        }
        for (idx, &eh) in elems.iter().enumerate() {
            self.list_set(list_h, idx, eh)?;
        }
        Ok(list_h)
    }

    /// Extracts element `index` (0-based) from `list_h`.
    ///
    /// # Arguments
    /// * `list_h` - Target `list` [`RookHandle`].
    /// * `index` - Zero-based element index.
    ///
    /// # Returns
    /// Element [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `list_h` is not a list or `index` is out of bounds.
    pub fn list_get(&mut self, list_h: RookHandle, index: usize) -> RookResult<RookHandle> {
        if self.type_of(list_h) != RookFfiTypeTag::List || index >= self.len_of(list_h) {
            return Err(RookError::Runtime {
                message: "list_get invalid list handle or index out of bounds".to_owned(),
                span: None,
            });
        }
        let uidx = u64::try_from(index).unwrap_or(u64::MAX);
        // SAFETY: `self.raw` is valid.
        Ok(unsafe { rook_ffi_list_get(self.raw, list_h, uidx) })
    }

    /// Sets element `index` (0-based) of `list_h` to `elem_h`.
    ///
    /// # Arguments
    /// * `list_h` - Target `list` [`RookHandle`].
    /// * `index` - Zero-based element index.
    /// * `elem_h` - Replacement [`RookHandle`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on invalid handle, non-list type, or out-of-bounds index.
    pub fn list_set(
        &mut self,
        list_h: RookHandle,
        index: usize,
        elem_h: RookHandle,
    ) -> RookResult<()> {
        let uidx = u64::try_from(index).unwrap_or(u64::MAX);
        // SAFETY: `self.raw` is valid.
        let st = unsafe { rook_ffi_list_set(self.raw, list_h, uidx, elem_h) };
        check_ffi_status(st, "rook_ffi_list_set")
    }

    /// Reads `names(h)`, `dim(h)`, `class(h)`, or arbitrary attribute `name` from `h`.
    ///
    /// # Arguments
    /// * `h` - Target object [`RookHandle`].
    /// * `name` - Attribute key (`"names"`, `"dim"`, `"class"`, or custom).
    ///
    /// # Returns
    /// Attribute [`RookHandle`] (`RookHandle::NULL` if absent).
    pub fn get_attr(&mut self, h: RookHandle, name: &str) -> RookHandle {
        // SAFETY: `self.raw` and `name` UTF-8 bytes are valid.
        unsafe {
            match name {
                "names" => rook_ffi_get_names(self.raw, h),
                "dim" => rook_ffi_get_dim(self.raw, h),
                "class" => rook_ffi_get_class(self.raw, h),
                other => rook_ffi_get_attr(self.raw, h, other.as_ptr(), other.len()),
            }
        }
    }

    /// Sets or clears (`val_h.is_null()`) `names`, `dim`, `class`, or arbitrary attribute `name` on `h`.
    ///
    /// # Arguments
    /// * `h` - Target object [`RookHandle`].
    /// * `name` - Attribute key.
    /// * `val_h` - Replacement attribute value [`RookHandle`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if setting the attribute fails.
    pub fn set_attr(&mut self, h: RookHandle, name: &str, val_h: RookHandle) -> RookResult<()> {
        // SAFETY: `self.raw` and `name` UTF-8 bytes are valid.
        let st = unsafe {
            match name {
                "names" => rook_ffi_set_names(self.raw, h, val_h),
                "dim" => rook_ffi_set_dim(self.raw, h, val_h),
                "class" => rook_ffi_set_class(self.raw, h, val_h),
                other => rook_ffi_set_attr(self.raw, h, other.as_ptr(), other.len(), val_h),
            }
        };
        check_ffi_status(st, "set_attr")
    }

    /// Returns a [`RookHandle`] referencing `.GlobalEnv`.
    ///
    /// # Returns
    /// `.GlobalEnv` [`RookHandle`].
    pub fn global_env(&mut self) -> RookHandle {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_global_env(self.raw) }
    }

    /// Resolves `sym` inside environment `env_h`.
    ///
    /// # Arguments
    /// * `env_h` - Environment [`RookHandle`].
    /// * `sym` - Symbol name.
    /// * `inherits` - Whether to search enclosing environments.
    ///
    /// # Returns
    /// Resolved [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `sym` is not found or `env_h` is invalid.
    pub fn env_get(
        &mut self,
        env_h: RookHandle,
        sym: &str,
        inherits: bool,
    ) -> RookResult<RookHandle> {
        let mut out = RookHandle::NULL;
        // SAFETY: `self.raw`, `sym`, and `&raw mut out` are valid.
        let st = unsafe {
            rook_ffi_env_get(
                self.raw,
                env_h,
                sym.as_ptr(),
                sym.len(),
                inherits,
                &raw mut out,
            )
        };
        check_ffi_status(st, "rook_ffi_env_get")?;
        Ok(out)
    }

    /// Binds `sym` to `val_h` inside environment `env_h`.
    ///
    /// # Arguments
    /// * `env_h` - Environment [`RookHandle`].
    /// * `sym` - Symbol name.
    /// * `val_h` - Value [`RookHandle`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `env_h` is invalid or sealed.
    pub fn env_set(&mut self, env_h: RookHandle, sym: &str, val_h: RookHandle) -> RookResult<()> {
        // SAFETY: `self.raw` and `sym` bytes are valid.
        let st = unsafe { rook_ffi_env_set(self.raw, env_h, sym.as_ptr(), sym.len(), val_h) };
        check_ffi_status(st, "rook_ffi_env_set")
    }

    /// Invokes R callable `fun_h` with positional `args` without C `longjmp`.
    ///
    /// # Arguments
    /// * `fun_h` - Callable [`RookHandle`].
    /// * `args` - Positional argument [`RookHandle`] slice.
    ///
    /// # Returns
    /// Returned [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if R signals an error during evaluation.
    pub fn call_closure(
        &mut self,
        fun_h: RookHandle,
        args: &[RookHandle],
    ) -> RookResult<RookHandle> {
        let mut out = RookHandle::NULL;
        let ptr = if args.is_empty() {
            core::ptr::null()
        } else {
            args.as_ptr()
        };
        // SAFETY: `self.raw`, `ptr`, and `&raw mut out` are valid.
        let st = unsafe { rook_ffi_call_closure(self.raw, fun_h, args.len(), ptr, &raw mut out) };
        check_ffi_status(st, "rook_ffi_call_closure")?;
        Ok(out)
    }

    /// Reads slot `slot_name` from `S4` object `s4_h`.
    ///
    /// # Arguments
    /// * `s4_h` - Target `S4` [`RookHandle`].
    /// * `slot_name` - Slot identifier.
    ///
    /// # Returns
    /// Slot value [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `s4_h` is not `S4` or lacks `slot_name`.
    pub fn s4_get_slot(&mut self, s4_h: RookHandle, slot_name: &str) -> RookResult<RookHandle> {
        let mut out = RookHandle::NULL;
        // SAFETY: `self.raw`, `slot_name`, and `&raw mut out` are valid.
        let st = unsafe {
            rook_ffi_s4_get_slot(
                self.raw,
                s4_h,
                slot_name.as_ptr(),
                slot_name.len(),
                &raw mut out,
            )
        };
        check_ffi_status(st, "rook_ffi_s4_get_slot")?;
        Ok(out)
    }

    /// Writes `val_h` into slot `slot_name` on `S4` object `s4_h`.
    ///
    /// # Arguments
    /// * `s4_h` - Target `S4` [`RookHandle`].
    /// * `slot_name` - Slot identifier.
    /// * `val_h` - Replacement slot [`RookHandle`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `s4_h` is not `S4` or lacks `slot_name`.
    pub fn s4_set_slot(
        &mut self,
        s4_h: RookHandle,
        slot_name: &str,
        val_h: RookHandle,
    ) -> RookResult<()> {
        // SAFETY: `self.raw` and `slot_name` are valid.
        let st = unsafe {
            rook_ffi_s4_set_slot(self.raw, s4_h, slot_name.as_ptr(), slot_name.len(), val_h)
        };
        check_ffi_status(st, "rook_ffi_s4_set_slot")
    }

    /// Boxes a Rust `value: T` into an `ExternalPtr` whose C finalizer automatically drops `Box<T>`.
    ///
    /// # Arguments
    /// * `value` - Owned Rust payload to wrap.
    /// * `tag_h` - Optional R `tag` handle.
    /// * `prot_h` - Optional R `protected` handle.
    ///
    /// # Returns
    /// Allocated `ExternalPtr` [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if handle creation fails (avoiding leaking `value`).
    pub fn make_boxed_extptr<T: 'static>(
        &mut self,
        value: T,
        tag_h: RookHandle,
        prot_h: RookHandle,
    ) -> RookResult<RookHandle> {
        let raw_t = Box::into_raw(Box::new(value));
        // SAFETY: `self.raw` is valid and `drop_boxed_rust_payload::<T>` matches `Box::into_raw`.
        let h = unsafe {
            rook_ffi_make_extptr(
                self.raw,
                raw_t.cast::<c_void>(),
                tag_h,
                prot_h,
                Some(drop_boxed_rust_payload::<T>),
            )
        };
        if h.is_null() {
            // SAFETY: Reclaim `raw_t` immediately since `rook_ffi_make_extptr` failed before registering.
            let _ = unsafe { Box::from_raw(raw_t) };
            return Err(RookError::Runtime {
                message: "rook_ffi_make_extptr failed".to_owned(),
                span: None,
            });
        }
        Ok(h)
    }

    /// Borrows `&T` from an `ExternalPtr` previously created via [`Self::make_boxed_extptr`] with matching `tag_check`.
    ///
    /// # Arguments
    /// * `ext_h` - `ExternalPtr` [`RookHandle`].
    ///
    /// # Returns
    /// Shared reference `&T` (`Err` if cleared/null or non-`ExternalPtr`).
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `ext_h` is not a live non-null `ExternalPtr`.
    ///
    /// # Safety
    /// Caller must ensure `ext_h` was constructed for type `T` via [`Self::make_boxed_extptr`].
    pub unsafe fn borrow_boxed_extptr<T: 'static>(&self, ext_h: RookHandle) -> RookResult<&T> {
        if self.type_of(ext_h) != RookFfiTypeTag::ExternalPtr {
            return Err(RookError::Runtime {
                message: "expected ExternalPtr handle in borrow_boxed_extptr".to_owned(),
                span: None,
            });
        }
        // SAFETY: `self.raw` is valid.
        let addr = unsafe { rook_ffi_extptr_addr(self.raw.cast_const(), ext_h) };
        if addr.is_null() {
            return Err(RookError::Runtime {
                message: "ExternalPtr has been cleared (null address)".to_owned(),
                span: None,
            });
        }
        // SAFETY: Caller guarantees `ext_h` points to an initialized `T`.
        Ok(unsafe { &*addr.cast::<T>() })
    }

    /// Clears `ext_h`, running its deterministic finalizer immediately, and inspects `tag` / `prot`.
    ///
    /// # Arguments
    /// * `ext_h` - Target `ExternalPtr` [`RookHandle`].
    ///
    /// # Returns
    /// `(tag_handle, prot_handle)` captured prior to clearing.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `ext_h` is not a valid `ExternalPtr`.
    pub fn clear_extptr_and_meta(
        &mut self,
        ext_h: RookHandle,
    ) -> RookResult<(RookHandle, RookHandle)> {
        // SAFETY: `self.raw` is valid.
        let tag = unsafe { rook_ffi_extptr_tag(self.raw, ext_h) };
        // SAFETY: `self.raw` is valid.
        let prot = unsafe { rook_ffi_extptr_prot(self.raw, ext_h) };
        // SAFETY: `self.raw` is valid.
        let st = unsafe { rook_ffi_extptr_clear(self.raw, ext_h) };
        check_ffi_status(st, "rook_ffi_extptr_clear")?;
        Ok((tag, prot))
    }

    /// Registers a custom `C23`-compatible `AltRep` class descriptor and returns its [`AltRepClassId`].
    ///
    /// # Arguments
    /// * `class_name` - Non-empty `AltRep` class name.
    /// * `package_name` - Non-empty owning package name.
    /// * `elem_type` - Element [`RookFfiTypeTag`] (`Integer`, `Double`, `Logical`, or `Character`).
    /// * `known_no_na` - Whether instances never produce `NA`/`NaN`.
    /// * `sortedness` - Static [`Sortedness`] metadata.
    /// * `get_f64` - Optional `double` element reader callback.
    /// * `get_i32` - Optional `int32_t` element reader callback.
    ///
    /// # Returns
    /// Registered [`AltRepClassId`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if registration fails.
    #[allow(clippy::too_many_arguments)]
    pub fn register_altrep_class(
        &mut self,
        class_name: &str,
        package_name: &str,
        elem_type: RookFfiTypeTag,
        known_no_na: bool,
        sortedness: Sortedness,
        get_f64: Option<rook_rt::RookAltRepGetF64Fn>,
        get_i32: Option<rook_rt::RookAltRepGetI32Fn>,
    ) -> RookResult<AltRepClassId> {
        let def = RookAltRepClassDef {
            class_name_ptr: class_name.as_ptr(),
            class_name_len: class_name.len(),
            package_name_ptr: package_name.as_ptr(),
            package_name_len: package_name.len(),
            elem_type,
            known_no_na,
            sortedness: sortedness.to_u8(),
            get_f64,
            get_i32,
            get_utf8: None,
            fast_sum_f64: None,
            extract_region_f64: None,
        };
        let mut raw_id: u32 = 0;
        // SAFETY: `self.raw`, `&def`, and `&mut raw_id` are valid pointers for this synchronous call.
        let st =
            unsafe { rook_ffi_register_altrep_class(self.raw, &raw const def, &raw mut raw_id) };
        check_ffi_status(st, "rook_ffi_register_altrep_class")?;
        Ok(AltRepClassId::from_raw(raw_id).unwrap_or(AltRepClassId::MIN))
    }

    /// Allocates a custom `AltRep` vector wrapping a heap-allocated Rust `Box<T>` state payload
    /// that is freed deterministically when the `AltRep` vector is released.
    ///
    /// # Arguments
    /// * `class_id` - Registered [`AltRepClassId`].
    /// * `len` - Logical 64-bit element count.
    /// * `state` - Rust state payload boxed on the heap.
    ///
    /// # Returns
    /// Allocated `AltRep` [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] (reclaiming `state` without leaking!) if instantiation fails.
    pub fn make_boxed_altrep<T: 'static>(
        &mut self,
        class_id: AltRepClassId,
        len: u64,
        state: T,
    ) -> RookResult<RookHandle> {
        let raw_t = Box::into_raw(Box::new(state));
        let fin: RookExtPtrFinalizerFn = drop_boxed_rust_payload::<T>;
        // SAFETY: `self.raw` is valid and `raw_t` is a uniquely owned `Box<T>` pointer.
        let h = unsafe {
            rook_ffi_make_altrep(
                self.raw,
                class_id.raw(),
                len,
                raw_t.cast::<c_void>(),
                Some(fin),
            )
        };
        if h.is_null() {
            // SAFETY: `rook_ffi_make_altrep` leaves ownership with the caller when returning `NULL`.
            let _ = unsafe { Box::from_raw(raw_t) };
            return Err(RookError::Runtime {
                message: "rook_ffi_make_altrep failed".to_owned(),
                span: None,
            });
        }
        Ok(h)
    }

    /// Queries whether `h` is backed by an unmaterialized `AltRep` vector.
    ///
    /// # Arguments
    /// * `h` - Candidate [`RookHandle`].
    ///
    /// # Returns
    /// `true` if `h` is an `AltRep` vector.
    #[must_use]
    pub fn is_altrep(&self, h: RookHandle) -> bool {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_is_altrep(self.raw.cast_const(), h) }
    }

    /// Returns the raw 1-based `AltRepClassId` of `h` (`0` if `h` is not `AltRep`).
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Raw class id (`0` when not `AltRep`).
    #[must_use]
    pub fn altrep_class_id(&self, h: RookHandle) -> u32 {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_altrep_class_id(self.raw.cast_const(), h) }
    }
}

/// Executes a safe Rust extension closure inside an `extern "C"` [`RookHandleKernelFn`], converting
/// any [`RookError`] into `rook_ffi_raise_error` without unwinding across the C ABI boundary.
///
/// # Arguments
/// * `raw_ctx` - Raw [`RookContext`] pointer passed by `rook`.
/// * `arg_count` - Positional argument count.
/// * `arg_ptrs` - Positional [`RookHandle`] slice pointer.
/// * `kernel` - Safe Rust extension closure.
///
/// # Returns
/// Returned [`RookHandle`] (or [`RookHandle::NULL`] on error).
///
/// # Safety
/// `raw_ctx` and `(arg_ptrs, arg_count)` must obey [`RookHandleKernelFn`] C-ABI preconditions.
pub unsafe fn run_ext_kernel(
    raw_ctx: *mut RookContext,
    arg_count: usize,
    arg_ptrs: *const RookHandle,
    kernel: &mut dyn FnMut(&mut ExtContext<'_>, &[RookHandle]) -> RookResult<RookHandle>,
) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    let Ok(mut ext_ctx) = (unsafe { ExtContext::from_raw(raw_ctx) }) else {
        return RookHandle::NULL;
    };
    if arg_count > 0 && arg_ptrs.is_null() {
        let msg = b"null argv pointer with non-zero argc";
        // SAFETY: `raw_ctx` was verified non-null above.
        unsafe { rook_ffi_raise_error(raw_ctx, msg.as_ptr(), msg.len()) };
        return RookHandle::NULL;
    }
    let args: &[RookHandle] = if arg_count == 0 {
        &[]
    } else {
        // SAFETY: `arg_count > 0 && !arg_ptrs.is_null()` verified above.
        unsafe { core::slice::from_raw_parts(arg_ptrs, arg_count) }
    };
    match kernel(&mut ext_ctx, args) {
        Ok(ret) => {
            // Clear any intermediate C-status error that the Rust kernel intentionally caught and handled.
            // SAFETY: `raw_ctx` was verified non-null above.
            unsafe { rook_ffi_clear_error(raw_ctx) };
            ret
        }
        Err(err) => {
            let text = err.to_string();
            // SAFETY: `raw_ctx` is non-null and `text` is valid UTF-8.
            unsafe { rook_ffi_raise_error(raw_ctx, text.as_ptr(), text.len()) };
            RookHandle::NULL
        }
    }
}

/// Safe builder registering `.Call`, `.C`, `.Fortran`, and `.External` routines inside `Rook_init_<pkg>`.
#[derive(Debug, Default)]
pub struct DllRoutineBuilder {
    /// Pending `(c_name, fn_ptr, num_args)` `.Call` entries.
    calls: Vec<(CString, RookHandleKernelFn, i32)>,
    /// Pending `(c_name, fn_ptr, num_args)` `.C` entries.
    dot_cs: Vec<(CString, *const c_void, i32)>,
    /// Pending `(c_name, fn_ptr, num_args)` `.Fortran` entries.
    fortrans: Vec<(CString, *const c_void, i32)>,
    /// Pending `(c_name, fn_ptr, num_args)` `.External` entries.
    externals: Vec<(CString, RookHandleKernelFn, i32)>,
    /// Desired `R_useDynamicSymbols` flag (`false` by default for R 4.6 best-practice encapsulation).
    allow_dynamic_symbols: bool,
    /// Desired `R_forceSymbols` flag.
    force_symbols: bool,
}

impl DllRoutineBuilder {
    /// Constructs a new [`DllRoutineBuilder`] defaulting to `allow_dynamic_symbols = false`.
    ///
    /// # Returns
    /// Fresh [`DllRoutineBuilder`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            calls: Vec::new(),
            dot_cs: Vec::new(),
            fortrans: Vec::new(),
            externals: Vec::new(),
            allow_dynamic_symbols: false,
            force_symbols: false,
        }
    }

    /// Appends a `.Call` entrypoint to the builder.
    ///
    /// # Arguments
    /// * `name` - Exported `.Call` routine name (NUL bytes stripped).
    /// * `fun` - Zero-copy [`RookHandleKernelFn`] entrypoint.
    /// * `num_args` - Expected positional argument count (`-1` for variadic).
    ///
    /// # Returns
    /// Updated [`DllRoutineBuilder`].
    #[must_use]
    pub fn add_call(mut self, name: &str, fun: RookHandleKernelFn, num_args: i32) -> Self {
        self.calls.push((sanitize_cstr(name), fun, num_args));
        self
    }

    /// Appends a `.C` void pointer routine to the builder.
    ///
    /// # Arguments
    /// * `name` - Exported `.C` routine name.
    /// * `fun` - Raw function pointer.
    /// * `num_args` - Expected pointer argument count.
    ///
    /// # Returns
    /// Updated [`DllRoutineBuilder`].
    #[must_use]
    pub fn add_c(mut self, name: &str, fun: *const c_void, num_args: i32) -> Self {
        self.dot_cs.push((sanitize_cstr(name), fun, num_args));
        self
    }

    /// Appends a `.Fortran` void pointer subroutine to the builder.
    ///
    /// # Arguments
    /// * `name` - Exported `.Fortran` routine name.
    /// * `fun` - Raw subroutine pointer.
    /// * `num_args` - Expected pointer argument count.
    ///
    /// # Returns
    /// Updated [`DllRoutineBuilder`].
    #[must_use]
    pub fn add_fortran(mut self, name: &str, fun: *const c_void, num_args: i32) -> Self {
        self.fortrans.push((sanitize_cstr(name), fun, num_args));
        self
    }

    /// Appends a `.External` variadic entrypoint to the builder.
    ///
    /// # Arguments
    /// * `name` - Exported `.External` routine name.
    /// * `fun` - Zero-copy [`RookHandleKernelFn`] entrypoint.
    /// * `num_args` - Expected argument count (`-1` for variadic).
    ///
    /// # Returns
    /// Updated [`DllRoutineBuilder`].
    #[must_use]
    pub fn add_external(mut self, name: &str, fun: RookHandleKernelFn, num_args: i32) -> Self {
        self.externals.push((sanitize_cstr(name), fun, num_args));
        self
    }

    /// Sets `allow_dynamic_symbols` (`R_useDynamicSymbols`) and `force_symbols` (`R_forceSymbols`).
    ///
    /// # Arguments
    /// * `allow_dynamic` - Whether `dlsym` fallback remains enabled.
    /// * `force` - Whether string names are rejected in favor of `NativeSymbolInfo`.
    ///
    /// # Returns
    /// Updated [`DllRoutineBuilder`].
    #[must_use]
    pub const fn with_symbol_policy(mut self, allow_dynamic: bool, force: bool) -> Self {
        self.allow_dynamic_symbols = allow_dynamic;
        self.force_symbols = force;
        self
    }

    /// Applies all configured routine tables and symbol policies onto `dll`.
    ///
    /// # Arguments
    /// * `dll` - Mutable [`RookDllRegistrar`] pointer passed to `Rook_init_<pkg>`.
    ///
    /// # Returns
    /// `Ok(())` on registration success.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `dll` is null.
    ///
    /// # Safety
    /// If `dll` is non-null, it must point to a valid mutable [`RookDllRegistrar`].
    pub unsafe fn apply(&self, dll: *mut RookDllRegistrar) -> RookResult<()> {
        let c_tbl = build_c_defs(&self.dot_cs);
        let call_tbl = build_call_defs(&self.calls);
        let fort_tbl = build_c_defs(&self.fortrans);
        let ext_tbl = build_call_defs(&self.externals);
        // SAFETY: Tables are sentinel-terminated with `{ null(), None/null(), 0 }`, and `dll` validity is upheld by caller.
        let st = unsafe {
            rook_ffi_register_routines(
                dll,
                c_tbl.as_ptr(),
                call_tbl.as_ptr(),
                fort_tbl.as_ptr(),
                ext_tbl.as_ptr(),
            )
        };
        check_ffi_status(st, "rook_ffi_register_routines")?;
        // SAFETY: `dll` was verified non-null by `rook_ffi_register_routines`.
        unsafe {
            let _ = rook_ffi_use_dynamic_symbols(dll, self.allow_dynamic_symbols);
            let _ = rook_ffi_force_symbols(dll, self.force_symbols);
        }
        Ok(())
    }
}

/// Converts `raw` into a NUL-sanitized [`CString`].
///
/// # Arguments
/// * `raw` - Raw routine name.
///
/// # Returns
/// Sanitized [`CString`].
fn sanitize_cstr(raw: &str) -> CString {
    CString::new(raw.replace('\0', "")).unwrap_or_default()
}

/// Materializes a `{ NULL, NULL, 0 }`-terminated [`RookCallMethodDef`] vector.
///
/// # Arguments
/// * `items` - Slice of `(c_name, fn_ptr, num_args)` tuples.
///
/// # Returns
/// Sentinel-terminated vector.
fn build_call_defs(items: &[(CString, RookHandleKernelFn, i32)]) -> Vec<RookCallMethodDef> {
    let mut out = Vec::with_capacity(items.len().saturating_add(1));
    for &(ref cs, fun, num_args) in items {
        out.push(RookCallMethodDef {
            name: cs.as_ptr(),
            fun: Some(fun),
            num_args,
        });
    }
    out.push(RookCallMethodDef {
        name: core::ptr::null(),
        fun: None,
        num_args: 0,
    });
    out
}

/// Materializes a `{ NULL, NULL, 0 }`-terminated [`RookCMethodDef`] vector.
///
/// # Arguments
/// * `items` - Slice of `(c_name, fn_ptr, num_args)` tuples.
///
/// # Returns
/// Sentinel-terminated vector.
fn build_c_defs(items: &[(CString, *const c_void, i32)]) -> Vec<RookCMethodDef> {
    let mut out = Vec::with_capacity(items.len().saturating_add(1));
    for &(ref cs, fun, num_args) in items {
        out.push(RookCMethodDef {
            name: cs.as_ptr(),
            fun,
            num_args,
        });
    }
    out.push(RookCMethodDef {
        name: core::ptr::null(),
        fun: core::ptr::null(),
        num_args: 0,
    });
    out
}
