// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Zero-copy read-only (`ro_*_slice`) and COW mutable (`rw_*_slice`) vector views and slice allocators (`rook-ext-sdk::slices_views`).

use crate::ctx_handles::{ExtContext, check_ffi_status};
use rook_core::RLogical;
use rook_error::{RookError, RookResult};
use rook_rt_ffi::{
    RookFfiComplex, RookFfiUtf8View, RookHandle, rook_ffi_new_chr, rook_ffi_new_cplx,
    rook_ffi_new_dbl, rook_ffi_new_int, rook_ffi_new_lgl, rook_ffi_new_raw, rook_ffi_ro_cplx_ptr,
    rook_ffi_ro_dbl_ptr, rook_ffi_ro_int_ptr, rook_ffi_ro_lgl_ptr, rook_ffi_ro_raw_ptr,
    rook_ffi_rw_cplx_ptr, rook_ffi_rw_dbl_ptr, rook_ffi_rw_int_ptr, rook_ffi_rw_raw_ptr,
    rook_ffi_set_lgl_elem, rook_ffi_set_str_elem, rook_ffi_str_utf8_view,
};

impl ExtContext<'_> {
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
}
