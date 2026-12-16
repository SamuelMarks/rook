// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100% function, line, region, and branch coverage unit tests for `rook-rt::ffi_handle` and `rook-rt::dynlib`.
#![allow(clippy::too_many_lines, clippy::transmutes_expressible_as_ptr_casts)]

use core::ffi::{c_char, c_int, c_void};
use rook_core::{FfiHandleId, FfiPinScopeId, RDouble, RLogical};
use rook_error::{RookError, RookResult, ensure};
use rook_rt::{
    COMPAT_CPLXSXP, COMPAT_INTSXP, COMPAT_LGLSXP, COMPAT_RAWSXP, COMPAT_REALSXP, COMPAT_STRSXP,
    COMPAT_VECSXP, DynLibOpenFlags, DynLibPort, FfiHandleArena, FfiSessionPort, ForeignCallable,
    ForeignRoutineAbi, InMemoryDynLibAdapter, LoadedDllRecord, MAX_FFI_ALLOC_ELEMS, PosixDlLoader,
    PosixRtldDialect, ROOK_FFI_LGL_FALSE, ROOK_FFI_LGL_NA, ROOK_FFI_LGL_TRUE, RegisteredFfiSymbol,
    RookCMethodDef, RookCallMethodDef, RookContext, RookDllRegistrar, RookExtPtrFinalizerFn,
    RookFfiComplex, RookFfiStatus, RookFfiTypeTag, RookFfiUtf8View, RookHandle, RookPinScope,
    VirtualDynLibImage, WasmUnsupportedDynLibAdapter, Win32DllLoader, default_host_dynlib_port,
    extract_dll_stem, invoke_dot_c_pointers, invoke_handle_kernel, normalize_fortran_symbol,
    rook_compat_alloc_vector, rook_compat_current_ctx, rook_compat_enter_ctx, rook_compat_error,
    rook_compat_get_attrib_cstr, rook_compat_leave_ctx, rook_compat_length, rook_compat_mk_string,
    rook_compat_set_attrib_cstr, rook_compat_set_vector_elt, rook_compat_xlength,
    rook_ffi_call_closure, rook_ffi_clear_error, rook_ffi_clone_value, rook_ffi_compat_lgl_i32_ptr,
    rook_ffi_cow_refcount, rook_ffi_ctx_has_error, rook_ffi_env_get, rook_ffi_env_set,
    rook_ffi_extptr_addr, rook_ffi_extptr_clear, rook_ffi_extptr_prot, rook_ffi_extptr_tag,
    rook_ffi_force_symbols, rook_ffi_get_attr, rook_ffi_get_class, rook_ffi_get_dim,
    rook_ffi_get_names, rook_ffi_global_env, rook_ffi_handle_is_null, rook_ffi_handle_is_valid,
    rook_ffi_handle_len, rook_ffi_handle_type, rook_ffi_is_no_na_dbl, rook_ffi_last_status,
    rook_ffi_list_get, rook_ffi_list_set, rook_ffi_make_extptr, rook_ffi_new_chr,
    rook_ffi_new_cplx, rook_ffi_new_dbl, rook_ffi_new_int, rook_ffi_new_lgl, rook_ffi_new_list,
    rook_ffi_new_raw, rook_ffi_null_handle, rook_ffi_raise_error, rook_ffi_register_routines,
    rook_ffi_ro_cplx_ptr, rook_ffi_ro_dbl_ptr, rook_ffi_ro_int_ptr, rook_ffi_ro_lgl_ptr,
    rook_ffi_ro_raw_ptr, rook_ffi_rw_cplx_ptr, rook_ffi_rw_dbl_ptr, rook_ffi_rw_int_ptr,
    rook_ffi_rw_raw_ptr, rook_ffi_s4_get_slot, rook_ffi_s4_set_slot, rook_ffi_scalar_dbl,
    rook_ffi_scalar_int, rook_ffi_scalar_lgl, rook_ffi_scalar_str, rook_ffi_scope_pop,
    rook_ffi_scope_push, rook_ffi_set_attr, rook_ffi_set_class, rook_ffi_set_dim,
    rook_ffi_set_lgl_elem, rook_ffi_set_names, rook_ffi_set_str_elem, rook_ffi_str_utf8_view,
    rook_ffi_use_dynamic_symbols, verify_dbl_slice_no_na,
};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Minimal mock [`FfiSessionPort`] testing every C23 `rook_ffi_*` and `rook_compat_*` branch in isolation.
struct MockSessionPort {
    /// Handle arena mapping handles to `(RookFfiTypeTag, u64)`.
    arena: FfiHandleArena<(RookFfiTypeTag, u64)>,
    /// Scratch `f64` cell.
    dbl_cell: f64,
    /// Scratch `i32` cell.
    int_cell: i32,
    /// Scratch `u8` cell.
    byte_cell: u8,
    /// Scratch complex cell.
    cplx_cell: RookFfiComplex,
    /// Whether `sync_dirty_buffers` should fail.
    fail_sync: bool,
}

impl MockSessionPort {
    /// Constructs a fresh [`MockSessionPort`].
    ///
    /// # Returns
    /// Initialized [`MockSessionPort`].
    const fn new() -> Self {
        Self {
            arena: FfiHandleArena::new(),
            dbl_cell: 1.5,
            int_cell: 7,
            byte_cell: ROOK_FFI_LGL_TRUE,
            cplx_cell: RookFfiComplex { re: 1.0, im: 2.0 },
            fail_sync: false,
        }
    }

    /// Requires `h` to match `expected_tag`, returning `RookError::Runtime` on type mismatch.
    ///
    /// # Arguments
    /// * `h` - Handle to validate.
    /// * `expected_tag` - Expected [`RookFfiTypeTag`].
    ///
    /// # Returns
    /// Stored element length.
    ///
    /// # Errors
    /// Propagates stale handle or type mismatch errors.
    fn require_tag(&self, h: RookHandle, expected_tag: RookFfiTypeTag) -> RookResult<u64> {
        let &(tag, len) = self.arena.get(h)?;
        if tag == expected_tag {
            Ok(len)
        } else {
            Err(RookError::Runtime {
                message: "mock type mismatch".to_owned(),
                span: None,
            })
        }
    }
}

impl FfiSessionPort for MockSessionPort {
    /// Checks whether `h` is live in `self.arena`.
    ///
    /// # Arguments
    /// * `h` - Candidate handle.
    ///
    /// # Returns
    /// `true` if `h` is live.
    fn handle_is_valid(&self, h: RookHandle) -> bool {
        self.arena.contains(h)
    }

    /// Queries the [`RookFfiTypeTag`] stored for `h`.
    ///
    /// # Arguments
    /// * `h` - Target handle.
    ///
    /// # Returns
    /// Stored [`RookFfiTypeTag`].
    ///
    /// # Errors
    /// Propagates stale/invalid handle errors.
    fn handle_type(&self, h: RookHandle) -> RookResult<RookFfiTypeTag> {
        Ok(self.arena.get(h)?.0)
    }

    /// Queries the element count stored for `h`.
    ///
    /// # Arguments
    /// * `h` - Target handle.
    ///
    /// # Returns
    /// Element count.
    ///
    /// # Errors
    /// Propagates stale/invalid handle errors.
    fn handle_len(&self, h: RookHandle) -> RookResult<u64> {
        Ok(self.arena.get(h)?.1)
    }

    /// Returns mock COW reference count (`1`) for `h`.
    ///
    /// # Arguments
    /// * `h` - Target handle.
    ///
    /// # Returns
    /// Always `1` for valid handles.
    ///
    /// # Errors
    /// Propagates stale/invalid handle errors.
    fn cow_refcount(&self, h: RookHandle) -> RookResult<u32> {
        let _ = self.arena.get(h)?;
        Ok(1)
    }

    /// Returns `true` when `h` has tag [`RookFfiTypeTag::Double`].
    ///
    /// # Arguments
    /// * `h` - Target handle.
    ///
    /// # Returns
    /// `true` for `Double` handles.
    ///
    /// # Errors
    /// Propagates stale/invalid handle errors.
    fn is_no_na_dbl(&self, h: RookHandle) -> RookResult<bool> {
        Ok(self.arena.get(h)?.0 == RookFfiTypeTag::Double)
    }

    /// Pushes a pin scope onto `self.arena`.
    ///
    /// # Returns
    /// Opened [`RookPinScope`].
    fn scope_push(&mut self) -> RookPinScope {
        self.arena.scope_push()
    }

    /// Pops `scope` from `self.arena`, promoting `escape`.
    ///
    /// # Arguments
    /// * `scope` - Active [`RookPinScope`].
    /// * `escape` - Optional surviving handle.
    ///
    /// # Returns
    /// Surviving [`RookHandle`].
    ///
    /// # Errors
    /// Propagates scope mismatch or invalid escape handle errors.
    fn scope_pop(&mut self, scope: RookPinScope, escape: RookHandle) -> RookResult<RookHandle> {
        Ok(self.arena.scope_pop(scope, escape)?.0)
    }

    /// Duplicates `h` into a fresh slot in `self.arena`.
    ///
    /// # Arguments
    /// * `h` - Source handle.
    ///
    /// # Returns
    /// Cloned [`RookHandle`].
    ///
    /// # Errors
    /// Propagates stale/invalid handle errors.
    fn clone_value(&mut self, h: RookHandle) -> RookResult<RookHandle> {
        let pair = *self.arena.get(h)?;
        Ok(self.arena.insert(pair))
    }

    /// Borrows `self.dbl_cell` read-only for `Double` handle `h`.
    ///
    /// # Arguments
    /// * `h` - `Double` handle.
    ///
    /// # Returns
    /// Pointer to `self.dbl_cell`.
    ///
    /// # Errors
    /// Propagates stale handle or type mismatch errors.
    fn ro_dbl_ptr(&mut self, h: RookHandle) -> RookResult<*const f64> {
        let _ = self.require_tag(h, RookFfiTypeTag::Double)?;
        Ok(&raw const self.dbl_cell)
    }

    /// Borrows `self.int_cell` read-only for `Integer` handle `h`.
    ///
    /// # Arguments
    /// * `h` - `Integer` handle.
    ///
    /// # Returns
    /// Pointer to `self.int_cell`.
    ///
    /// # Errors
    /// Propagates stale handle or type mismatch errors.
    fn ro_int_ptr(&mut self, h: RookHandle) -> RookResult<*const i32> {
        let _ = self.require_tag(h, RookFfiTypeTag::Integer)?;
        Ok(&raw const self.int_cell)
    }

    /// Borrows `self.byte_cell` read-only for `Logical` handle `h`.
    ///
    /// # Arguments
    /// * `h` - `Logical` handle.
    ///
    /// # Returns
    /// Pointer to `self.byte_cell`.
    ///
    /// # Errors
    /// Propagates stale handle or type mismatch errors.
    fn ro_lgl_ptr(&mut self, h: RookHandle) -> RookResult<*const u8> {
        let _ = self.require_tag(h, RookFfiTypeTag::Logical)?;
        Ok(&raw const self.byte_cell)
    }

    /// Borrows `self.byte_cell` read-only for `Raw` handle `h`.
    ///
    /// # Arguments
    /// * `h` - `Raw` handle.
    ///
    /// # Returns
    /// Pointer to `self.byte_cell`.
    ///
    /// # Errors
    /// Propagates stale handle or type mismatch errors.
    fn ro_raw_ptr(&mut self, h: RookHandle) -> RookResult<*const u8> {
        let _ = self.require_tag(h, RookFfiTypeTag::Raw)?;
        Ok(&raw const self.byte_cell)
    }

    /// Borrows `self.cplx_cell` read-only for `Complex` handle `h`.
    ///
    /// # Arguments
    /// * `h` - `Complex` handle.
    ///
    /// # Returns
    /// Pointer to `self.cplx_cell`.
    ///
    /// # Errors
    /// Propagates stale handle or type mismatch errors.
    fn ro_cplx_ptr(&mut self, h: RookHandle) -> RookResult<*const RookFfiComplex> {
        let _ = self.require_tag(h, RookFfiTypeTag::Complex)?;
        Ok(&raw const self.cplx_cell)
    }

    /// Borrows `self.dbl_cell` mutably for `Double` handle `h`.
    ///
    /// # Arguments
    /// * `h` - `Double` handle.
    ///
    /// # Returns
    /// Mutable pointer to `self.dbl_cell`.
    ///
    /// # Errors
    /// Propagates stale handle or type mismatch errors.
    fn rw_dbl_ptr(&mut self, h: RookHandle) -> RookResult<*mut f64> {
        let _ = self.require_tag(h, RookFfiTypeTag::Double)?;
        Ok(&raw mut self.dbl_cell)
    }

    /// Borrows `self.int_cell` mutably for `Integer` handle `h`.
    ///
    /// # Arguments
    /// * `h` - `Integer` handle.
    ///
    /// # Returns
    /// Mutable pointer to `self.int_cell`.
    ///
    /// # Errors
    /// Propagates stale handle or type mismatch errors.
    fn rw_int_ptr(&mut self, h: RookHandle) -> RookResult<*mut i32> {
        let _ = self.require_tag(h, RookFfiTypeTag::Integer)?;
        Ok(&raw mut self.int_cell)
    }

    /// Borrows `self.byte_cell` mutably for `Raw` handle `h`.
    ///
    /// # Arguments
    /// * `h` - `Raw` handle.
    ///
    /// # Returns
    /// Mutable pointer to `self.byte_cell`.
    ///
    /// # Errors
    /// Propagates stale handle or type mismatch errors.
    fn rw_raw_ptr(&mut self, h: RookHandle) -> RookResult<*mut u8> {
        let _ = self.require_tag(h, RookFfiTypeTag::Raw)?;
        Ok(&raw mut self.byte_cell)
    }

    /// Borrows `self.cplx_cell` mutably for `Complex` handle `h`.
    ///
    /// # Arguments
    /// * `h` - `Complex` handle.
    ///
    /// # Returns
    /// Mutable pointer to `self.cplx_cell`.
    ///
    /// # Errors
    /// Propagates stale handle or type mismatch errors.
    fn rw_cplx_ptr(&mut self, h: RookHandle) -> RookResult<*mut RookFfiComplex> {
        let _ = self.require_tag(h, RookFfiTypeTag::Complex)?;
        Ok(&raw mut self.cplx_cell)
    }

    /// Borrows `self.int_cell` mutably for legacy `LOGICAL(x)` compatibility on `h`.
    ///
    /// # Arguments
    /// * `h` - `Logical` handle.
    ///
    /// # Returns
    /// Mutable `i32` pointer.
    ///
    /// # Errors
    /// Propagates stale handle or type mismatch errors.
    fn compat_lgl_i32_ptr(&mut self, h: RookHandle) -> RookResult<*mut i32> {
        let _ = self.require_tag(h, RookFfiTypeTag::Logical)?;
        Ok(&raw mut self.int_cell)
    }

    /// Allocates a mock `Double` handle of `len`.
    ///
    /// # Arguments
    /// * `len` - Logical length.
    ///
    /// # Returns
    /// `(handle, &mut self.dbl_cell)`.
    fn new_dbl(&mut self, len: usize) -> (RookHandle, *mut f64) {
        let h = self
            .arena
            .insert((RookFfiTypeTag::Double, u64::try_from(len).unwrap_or(0)));
        (h, &raw mut self.dbl_cell)
    }

    /// Allocates a mock `Integer` handle of `len`.
    ///
    /// # Arguments
    /// * `len` - Logical length.
    ///
    /// # Returns
    /// `(handle, &mut self.int_cell)`.
    fn new_int(&mut self, len: usize) -> (RookHandle, *mut i32) {
        let h = self
            .arena
            .insert((RookFfiTypeTag::Integer, u64::try_from(len).unwrap_or(0)));
        (h, &raw mut self.int_cell)
    }

    /// Allocates a mock `Logical` handle of `len`.
    ///
    /// # Arguments
    /// * `len` - Logical length.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    fn new_lgl(&mut self, len: usize) -> RookHandle {
        self.arena
            .insert((RookFfiTypeTag::Logical, u64::try_from(len).unwrap_or(0)))
    }

    /// Validates `Logical` handle `h` and bounds for `index`.
    ///
    /// # Arguments
    /// * `h` - `Logical` handle.
    /// * `index` - Element index.
    /// * `_val` - Unused logical value.
    ///
    /// # Returns
    /// `Ok(())` when in bounds.
    ///
    /// # Errors
    /// Returns [`RookError::WasmMemoryLimitExceeded`] when `index >= len` (testing `AllocFailed` status mapping!).
    fn set_lgl_elem(&mut self, h: RookHandle, index: usize, _val: RLogical) -> RookResult<()> {
        let len = self.require_tag(h, RookFfiTypeTag::Logical)?;
        if u64::try_from(index).unwrap_or(u64::MAX) >= len {
            return Err(RookError::WasmMemoryLimitExceeded {
                requested_bytes: 1,
                max_bytes: 0,
            });
        }
        Ok(())
    }

    /// Allocates a mock `Raw` handle of `len`.
    ///
    /// # Arguments
    /// * `len` - Logical length.
    ///
    /// # Returns
    /// `(handle, &mut self.byte_cell)`.
    fn new_raw(&mut self, len: usize) -> (RookHandle, *mut u8) {
        let h = self
            .arena
            .insert((RookFfiTypeTag::Raw, u64::try_from(len).unwrap_or(0)));
        (h, &raw mut self.byte_cell)
    }

    /// Allocates a mock `Complex` handle of `len`.
    ///
    /// # Arguments
    /// * `len` - Logical length.
    ///
    /// # Returns
    /// `(handle, &mut self.cplx_cell)`.
    fn new_cplx(&mut self, len: usize) -> (RookHandle, *mut RookFfiComplex) {
        let h = self
            .arena
            .insert((RookFfiTypeTag::Complex, u64::try_from(len).unwrap_or(0)));
        (h, &raw mut self.cplx_cell)
    }

    /// Allocates a mock `Character` handle of `len`.
    ///
    /// # Arguments
    /// * `len` - Logical length.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    fn new_chr(&mut self, len: usize) -> RookHandle {
        self.arena
            .insert((RookFfiTypeTag::Character, u64::try_from(len).unwrap_or(0)))
    }

    /// Allocates a mock `List` handle of `len`.
    ///
    /// # Arguments
    /// * `len` - Logical length.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    fn new_list(&mut self, len: usize) -> RookHandle {
        self.arena
            .insert((RookFfiTypeTag::List, u64::try_from(len).unwrap_or(0)))
    }

    /// Allocates a 1-element mock `Character` handle.
    ///
    /// # Arguments
    /// * `_text` - Optional string value.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    fn scalar_str(&mut self, _text: Option<&str>) -> RookHandle {
        self.arena.insert((RookFfiTypeTag::Character, 1))
    }

    /// Returns a static `"ok"` UTF-8 view for `Character` handle `h` at `index`.
    ///
    /// # Arguments
    /// * `h` - `Character` handle.
    /// * `index` - Element index.
    ///
    /// # Returns
    /// [`RookFfiUtf8View`] pointing to `"ok"`.
    ///
    /// # Errors
    /// Propagates type mismatch or out-of-bounds errors.
    fn str_utf8_view(&self, h: RookHandle, index: usize) -> RookResult<RookFfiUtf8View> {
        let len = self.require_tag(h, RookFfiTypeTag::Character)?;
        if u64::try_from(index).unwrap_or(u64::MAX) >= len {
            return Err(RookError::Runtime {
                message: "oob".to_owned(),
                span: None,
            });
        }
        Ok(RookFfiUtf8View {
            ptr: b"ok".as_ptr(),
            len: 2,
            is_na: false,
        })
    }

    /// Validates `Character` handle `h` and `index` bounds.
    ///
    /// # Arguments
    /// * `h` - `Character` handle.
    /// * `index` - Element index.
    /// * `_text` - Optional replacement string.
    ///
    /// # Returns
    /// `Ok(())` when in bounds.
    ///
    /// # Errors
    /// Propagates type mismatch or out-of-bounds errors.
    fn set_str_elem(&mut self, h: RookHandle, index: usize, _text: Option<&str>) -> RookResult<()> {
        let len = self.require_tag(h, RookFfiTypeTag::Character)?;
        if u64::try_from(index).unwrap_or(u64::MAX) >= len {
            return Err(RookError::Runtime {
                message: "oob".to_owned(),
                span: None,
            });
        }
        Ok(())
    }

    /// Returns a mock element handle from `List` handle `list_h` at `index`.
    ///
    /// # Arguments
    /// * `list_h` - `List` handle.
    /// * `index` - Element index.
    ///
    /// # Returns
    /// Mock `Integer` element handle.
    ///
    /// # Errors
    /// Propagates type mismatch or out-of-bounds errors.
    fn list_get(&mut self, list_h: RookHandle, index: usize) -> RookResult<RookHandle> {
        let len = self.require_tag(list_h, RookFfiTypeTag::List)?;
        if u64::try_from(index).unwrap_or(u64::MAX) >= len {
            return Err(RookError::Runtime {
                message: "oob".to_owned(),
                span: None,
            });
        }
        Ok(self.arena.insert((RookFfiTypeTag::Integer, 1)))
    }

    /// Validates `List` handle `list_h` and `index` bounds.
    ///
    /// # Arguments
    /// * `list_h` - `List` handle.
    /// * `index` - Element index.
    /// * `_elem_h` - Replacement element handle.
    ///
    /// # Returns
    /// `Ok(())` when in bounds.
    ///
    /// # Errors
    /// Propagates type mismatch or out-of-bounds errors.
    fn list_set(
        &mut self,
        list_h: RookHandle,
        index: usize,
        _elem_h: RookHandle,
    ) -> RookResult<()> {
        let len = self.require_tag(list_h, RookFfiTypeTag::List)?;
        if u64::try_from(index).unwrap_or(u64::MAX) >= len {
            return Err(RookError::Runtime {
                message: "oob".to_owned(),
                span: None,
            });
        }
        Ok(())
    }

    /// Returns a mock attribute handle on `h`.
    ///
    /// # Arguments
    /// * `h` - Target handle.
    /// * `_attr_name` - Attribute name.
    ///
    /// # Returns
    /// Mock `Character` attribute handle.
    ///
    /// # Errors
    /// Propagates stale/invalid handle errors.
    fn get_attr(&mut self, h: RookHandle, _attr_name: &str) -> RookResult<RookHandle> {
        let _ = self.arena.get(h)?;
        Ok(self.arena.insert((RookFfiTypeTag::Character, 1)))
    }

    /// Validates `h` on attribute mutation.
    ///
    /// # Arguments
    /// * `h` - Target handle.
    /// * `_attr_name` - Attribute name.
    /// * `_val_h` - Attribute value handle.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Propagates stale/invalid handle errors.
    fn set_attr(&mut self, h: RookHandle, _attr_name: &str, _val_h: RookHandle) -> RookResult<()> {
        let _ = self.arena.get(h)?;
        Ok(())
    }

    /// Allocates a mock `Environment` handle representing `.GlobalEnv`.
    ///
    /// # Returns
    /// Mock `Environment` handle.
    fn global_env(&mut self) -> RookHandle {
        self.arena.insert((RookFfiTypeTag::Environment, 1))
    }

    /// Looks up a mock binding in `Environment` handle `env_h`.
    ///
    /// # Arguments
    /// * `env_h` - `Environment` handle.
    /// * `_sym` - Symbol name.
    /// * `_inherits` - Whether enclosing frames are searched.
    ///
    /// # Returns
    /// Mock `Integer` binding handle.
    ///
    /// # Errors
    /// Propagates type mismatch or stale handle errors.
    fn env_get(
        &mut self,
        env_h: RookHandle,
        _sym: &str,
        _inherits: bool,
    ) -> RookResult<RookHandle> {
        let _ = self.require_tag(env_h, RookFfiTypeTag::Environment)?;
        Ok(self.arena.insert((RookFfiTypeTag::Integer, 1)))
    }

    /// Sets a mock binding in `Environment` handle `env_h`.
    ///
    /// # Arguments
    /// * `env_h` - `Environment` handle.
    /// * `_sym` - Symbol name.
    /// * `_val_h` - Bound value handle.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Propagates type mismatch or stale handle errors.
    fn env_set(&mut self, env_h: RookHandle, _sym: &str, _val_h: RookHandle) -> RookResult<()> {
        let _ = self.require_tag(env_h, RookFfiTypeTag::Environment)?;
        Ok(())
    }

    /// Invokes a mock `Closure` handle `fun_h`.
    ///
    /// # Arguments
    /// * `fun_h` - `Closure` handle.
    /// * `_args` - Positional argument handles.
    ///
    /// # Returns
    /// Mock `Double` return handle.
    ///
    /// # Errors
    /// Propagates type mismatch or stale handle errors.
    fn call_closure(&mut self, fun_h: RookHandle, _args: &[RookHandle]) -> RookResult<RookHandle> {
        let _ = self.require_tag(fun_h, RookFfiTypeTag::Closure)?;
        Ok(self.arena.insert((RookFfiTypeTag::Double, 1)))
    }

    /// Reads a mock slot on `S4` handle `s4_h`.
    ///
    /// # Arguments
    /// * `s4_h` - `S4` handle.
    /// * `_slot_name` - Slot name.
    ///
    /// # Returns
    /// Mock `Double` slot handle.
    ///
    /// # Errors
    /// Propagates type mismatch or stale handle errors.
    fn s4_get_slot(&mut self, s4_h: RookHandle, _slot_name: &str) -> RookResult<RookHandle> {
        let _ = self.require_tag(s4_h, RookFfiTypeTag::S4)?;
        Ok(self.arena.insert((RookFfiTypeTag::Double, 1)))
    }

    /// Writes a mock slot on `S4` handle `s4_h`.
    ///
    /// # Arguments
    /// * `s4_h` - `S4` handle.
    /// * `_slot_name` - Slot name.
    /// * `_val_h` - Replacement slot handle.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Propagates type mismatch or stale handle errors.
    fn s4_set_slot(
        &mut self,
        s4_h: RookHandle,
        _slot_name: &str,
        _val_h: RookHandle,
    ) -> RookResult<()> {
        let _ = self.require_tag(s4_h, RookFfiTypeTag::S4)?;
        Ok(())
    }

    /// Allocates a mock `ExternalPtr` handle after validating optional `tag_h` and `prot_h`.
    ///
    /// # Arguments
    /// * `_addr` - Opaque pointer.
    /// * `tag_h` - Optional tag handle.
    /// * `prot_h` - Optional protected handle.
    /// * `_finalizer` - Optional C finalizer.
    ///
    /// # Returns
    /// Mock `ExternalPtr` handle.
    ///
    /// # Errors
    /// Propagates stale handle errors on `tag_h` or `prot_h`.
    fn make_extptr(
        &mut self,
        _addr: *mut c_void,
        tag_h: RookHandle,
        prot_h: RookHandle,
        _finalizer: Option<RookExtPtrFinalizerFn>,
    ) -> RookResult<RookHandle> {
        if !tag_h.is_null() {
            let _ = self.arena.get(tag_h)?;
        }
        if !prot_h.is_null() {
            let _ = self.arena.get(prot_h)?;
        }
        Ok(self.arena.insert((RookFfiTypeTag::ExternalPtr, 1)))
    }

    /// Returns mock `0x1234` address for `ExternalPtr` handle `ext_h`.
    ///
    /// # Arguments
    /// * `ext_h` - `ExternalPtr` handle.
    ///
    /// # Returns
    /// Mock non-null pointer.
    ///
    /// # Errors
    /// Propagates type mismatch or stale handle errors.
    fn extptr_addr(&self, ext_h: RookHandle) -> RookResult<*mut c_void> {
        let _ = self.require_tag(ext_h, RookFfiTypeTag::ExternalPtr)?;
        Ok(core::ptr::with_exposed_provenance_mut(0x1234))
    }

    /// Clears mock `ExternalPtr` handle `ext_h`.
    ///
    /// # Arguments
    /// * `ext_h` - `ExternalPtr` handle.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Propagates type mismatch or stale handle errors.
    fn extptr_clear(&mut self, ext_h: RookHandle) -> RookResult<()> {
        let _ = self.require_tag(ext_h, RookFfiTypeTag::ExternalPtr)?;
        Ok(())
    }

    /// Returns [`RookHandle::NULL`] tag for `ExternalPtr` handle `ext_h`.
    ///
    /// # Arguments
    /// * `ext_h` - `ExternalPtr` handle.
    ///
    /// # Returns
    /// [`RookHandle::NULL`].
    ///
    /// # Errors
    /// Propagates type mismatch or stale handle errors.
    fn extptr_tag(&mut self, ext_h: RookHandle) -> RookResult<RookHandle> {
        let _ = self.require_tag(ext_h, RookFfiTypeTag::ExternalPtr)?;
        Ok(RookHandle::NULL)
    }

    /// Returns [`RookHandle::NULL`] protected payload for `ExternalPtr` handle `ext_h`.
    ///
    /// # Arguments
    /// * `ext_h` - `ExternalPtr` handle.
    ///
    /// # Returns
    /// [`RookHandle::NULL`].
    ///
    /// # Errors
    /// Propagates type mismatch or stale handle errors.
    fn extptr_prot(&mut self, ext_h: RookHandle) -> RookResult<RookHandle> {
        let _ = self.require_tag(ext_h, RookFfiTypeTag::ExternalPtr)?;
        Ok(RookHandle::NULL)
    }

    /// Registers a mock custom `AltRep` class, failing on empty names.
    ///
    /// # Arguments
    /// * `class_name` - Class name.
    /// * `package_name` - Package name.
    /// * `_vtable` - Foreign vtable.
    ///
    /// # Returns
    /// Mock [`rook_core::AltRepClassId`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when either name is empty.
    fn register_altrep_class(
        &mut self,
        class_name: &str,
        package_name: &str,
        _vtable: rook_rt::RookAltRepClassVtable,
    ) -> RookResult<rook_core::AltRepClassId> {
        if class_name.is_empty() || package_name.is_empty() {
            return Err(RookError::Runtime {
                message: "empty altrep name".to_owned(),
                span: None,
            });
        }
        Ok(rook_core::AltRepClassId::from_raw(5).unwrap_or(rook_core::AltRepClassId::MIN))
    }

    /// Allocates a mock `AltRep` handle, failing when `class_id.raw() > 10`.
    ///
    /// # Arguments
    /// * `class_id` - Registered [`rook_core::AltRepClassId`].
    /// * `len` - Element count.
    /// * `_state_addr` - Foreign state address.
    /// * `_state_finalizer` - Optional state finalizer.
    ///
    /// # Returns
    /// Mock `Double` handle.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `class_id.raw() > 10`.
    fn make_altrep(
        &mut self,
        class_id: rook_core::AltRepClassId,
        len: u64,
        _state_addr: usize,
        _state_finalizer: Option<rook_rt::RookExtPtrFinalizerFn>,
    ) -> RookResult<RookHandle> {
        if class_id.raw() > 10 {
            return Err(RookError::Runtime {
                message: "unknown mock altrep class".to_owned(),
                span: None,
            });
        }
        Ok(self.arena.insert((RookFfiTypeTag::Double, len)))
    }

    /// Queries mock `AltRep` status (`true` for `Double` handles in mock).
    ///
    /// # Arguments
    /// * `h` - Target handle.
    ///
    /// # Returns
    /// Boolean status.
    ///
    /// # Errors
    /// Propagates stale handle errors.
    fn is_altrep(&self, h: RookHandle) -> RookResult<bool> {
        let &(tag, _) = self.arena.get(h)?;
        Ok(tag == RookFfiTypeTag::Double)
    }

    /// Returns mock `AltRep` class id (`5` for `Double`, `0` otherwise).
    ///
    /// # Arguments
    /// * `h` - Target handle.
    ///
    /// # Returns
    /// Mock class id.
    ///
    /// # Errors
    /// Propagates stale handle errors.
    fn altrep_class_id(&self, h: RookHandle) -> RookResult<u32> {
        let &(tag, _) = self.arena.get(h)?;
        Ok(if tag == RookFfiTypeTag::Double { 5 } else { 0 })
    }

    /// Flushes dirty buffers, failing deterministically when `self.fail_sync` is `true`.
    ///
    /// # Returns
    /// `Ok(())` when `!self.fail_sync`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `self.fail_sync` is `true`.
    fn sync_dirty_buffers(&mut self) -> RookResult<()> {
        if self.fail_sync {
            Err(RookError::Runtime {
                message: "sync failed".to_owned(),
                span: None,
            })
        } else {
            Ok(())
        }
    }
}

/// Verifies `RookHandle`, `RookPinScope`, `FfiHandleArena`, and `verify_dbl_slice_no_na`.
#[test]
fn handle_arena_scopes_and_simd_no_na_scan_cover_all_branches() -> RookResult<()> {
    ensure(
        rook_ffi_null_handle().is_null()
            && rook_ffi_handle_is_null(RookHandle::NULL)
            && RookHandle::NULL.to_id().is_none()
            && RookPinScope::INVALID.is_invalid()
            && RookPinScope::INVALID.to_id().is_none()
            && RookHandle {
                slot: 1,
                generation: 0,
            }
            .is_null(),
        "null handle & scope predicates",
    )?;
    let hid = FfiHandleId::MIN;
    let rh = RookHandle::from_id(hid);
    ensure(
        !rh.is_null()
            && RookHandle::unpack_u64(rh.pack_u64()) == rh
            && !RookPinScope::from_id(FfiPinScopeId::MIN).is_invalid(),
        "handle & scope roundtrip",
    )?;

    let mut arena: FfiHandleArena<i32> = FfiHandleArena::default();
    ensure(arena.scope_depth() == 0, "root depth 0")?;
    let root_h = arena.insert(10);
    ensure(
        arena.contains(root_h) && *arena.get(root_h)? == 10,
        "root insert",
    )?;
    *arena.get_mut(root_h)? = 11;
    ensure(*arena.get(root_h)? == 11, "get_mut")?;

    // Error reasons: zero, unregistered, stale generation, scope popped
    let unreg = RookHandle {
        slot: 99,
        generation: 1,
    };
    let stale_gen = RookHandle {
        slot: root_h.slot,
        generation: 99,
    };
    ensure(
        arena.get(RookHandle::NULL).is_err()
            && arena.get(unreg).is_err()
            && arena.get(stale_gen).is_err()
            && arena.get_mut(RookHandle::NULL).is_err()
            && arena.get_mut(unreg).is_err()
            && arena.get_mut(stale_gen).is_err(),
        "get & get_mut error reasons",
    )?;

    // Scope push/pop, slot reuse, invalid & mismatched pop
    ensure(
        arena
            .scope_pop(RookPinScope::INVALID, RookHandle::NULL)
            .is_err()
            && arena
                .scope_pop(RookPinScope::from_id(FfiPinScopeId::MIN), RookHandle::NULL)
                .is_err(),
        "cannot pop root or invalid scope",
    )?;
    let sc1 = arena.scope_push();
    let temp1 = arena.insert(20);
    let keep1 = arena.insert(30);
    let sc2 = arena.scope_push();
    let inner_keep = arena.insert(25);
    ensure(
        arena.scope_pop(sc1, RookHandle::NULL).is_err(),
        "out-of-order scope pop rejected",
    )?;
    ensure(
        arena.scope_pop(sc2, unreg).is_err(),
        "invalid escape handle rejected",
    )?;
    let (esc_inner, _) = arena.scope_pop(sc2, inner_keep)?;
    ensure(
        esc_inner == inner_keep,
        "inner handle promoted to parent scope",
    )?;
    let sc3 = arena.scope_push();
    let (esc_root, _) = arena.scope_pop(sc3, root_h)?;
    ensure(esc_root == root_h, "outer handle survives inner pop")?;

    let (survived, dropped) = arena.scope_pop(sc1, keep1)?;
    ensure(
        survived == keep1
            && dropped == vec![25, 20]
            && !arena.contains(temp1)
            && arena.get(temp1).is_err()
            && arena.get_mut(temp1).is_err(),
        "popped handle marked vacant with bumped generation",
    )?;
    // Reuse freed slot from `free_slots`
    let reused = arena.insert(40);
    ensure(
        reused.slot == temp1.slot && reused.generation != temp1.generation,
        "freed slot reused with incremented generation",
    )?;
    let drained = arena.drain_all();
    ensure(
        drained.len() == 3 && arena.get(reused).is_err() && arena.get_mut(reused).is_err(),
        "drain_all collects live slots and marks slots vacant",
    )?;

    // `verify_dbl_slice_no_na`: empty, 4-chunk clean, 4-chunk with NA, remainder clean, remainder with NA
    let clean5 = [RDouble::ONE; 5];
    let chunk_na = [
        RDouble::ONE,
        RDouble::ONE,
        RDouble::NA,
        RDouble::ONE,
        RDouble::ONE,
    ];
    let rem_na = [
        RDouble::ONE,
        RDouble::ONE,
        RDouble::ONE,
        RDouble::ONE,
        RDouble::NA,
    ];
    ensure(
        verify_dbl_slice_no_na(&[])
            && verify_dbl_slice_no_na(&clean5)
            && !verify_dbl_slice_no_na(&chunk_na)
            && !verify_dbl_slice_no_na(&rem_na),
        "verify_dbl_slice_no_na chunk and remainder branches",
    )
}

/// Kernel exercising every `rook_ffi_*` and `rook_compat_*` entrypoint against [`MockSessionPort`].
///
/// # Arguments
/// * `ctx` - Active [`RookContext`].
/// * `arg_count` - Argument count.
/// * `arg_ptrs` - Argument handle pointer.
///
/// # Returns
/// Escaped [`RookHandle`].
///
/// # Safety
/// Test harness passes valid `ctx` and `arg_ptrs`.
unsafe extern "C" fn exhaustive_c23_kernel(
    ctx: *mut RookContext,
    arg_count: usize,
    arg_ptrs: *const RookHandle,
) -> RookHandle {
    // SAFETY: Test kernel exercises every valid, mismatch, and error branch deterministically.
    unsafe {
        let first = if arg_count > 0 && !arg_ptrs.is_null() {
            *arg_ptrs
        } else {
            RookHandle::NULL
        };
        let _ = rook_ffi_handle_is_valid(ctx.cast_const(), first);
        let _ = rook_ffi_handle_type(ctx.cast_const(), RookHandle::NULL);
        let _ = rook_ffi_handle_type(ctx.cast_const(), first);
        let _ = rook_ffi_handle_type(
            ctx.cast_const(),
            RookHandle {
                slot: 999,
                generation: 1,
            },
        );
        let _ = rook_ffi_handle_len(ctx.cast_const(), RookHandle::NULL);
        let _ = rook_ffi_handle_len(ctx.cast_const(), first);
        let _ = rook_ffi_cow_refcount(ctx.cast_const(), first);
        let _ = rook_ffi_is_no_na_dbl(ctx.cast_const(), first);

        // Allocate each type + test oversized limit
        let over = MAX_FFI_ALLOC_ELEMS.saturating_add(1);
        let mut d_out: *mut f64 = core::ptr::dangling_mut();
        let mut i_out: *mut i32 = core::ptr::dangling_mut();
        let mut r_out: *mut u8 = core::ptr::dangling_mut();
        let mut z_out: *mut RookFfiComplex = core::ptr::dangling_mut();

        let _ = rook_ffi_new_dbl(ctx, over, &raw mut d_out);
        let _ = rook_ffi_new_int(ctx, over, &raw mut i_out);
        let _ = rook_ffi_new_lgl(ctx, over);
        let _ = rook_ffi_new_raw(ctx, over, &raw mut r_out);
        let _ = rook_ffi_new_cplx(ctx, over, &raw mut z_out);
        let _ = rook_ffi_new_chr(ctx, over);
        let _ = rook_ffi_new_list(ctx, over);
        rook_ffi_clear_error(ctx);

        let hd = rook_ffi_new_dbl(ctx, 2, &raw mut d_out);
        let _ = rook_ffi_new_dbl(ctx, 1, core::ptr::null_mut());
        let hi = rook_ffi_new_int(ctx, 2, &raw mut i_out);
        let _ = rook_ffi_new_int(ctx, 1, core::ptr::null_mut());
        let hl = rook_ffi_new_lgl(ctx, 2);
        let hr = rook_ffi_new_raw(ctx, 2, &raw mut r_out);
        let _ = rook_ffi_new_raw(ctx, 1, core::ptr::null_mut());
        let hz = rook_ffi_new_cplx(ctx, 2, &raw mut z_out);
        let _ = rook_ffi_new_cplx(ctx, 1, core::ptr::null_mut());
        let hc = rook_ffi_new_chr(ctx, 2);
        let hlst = rook_ffi_new_list(ctx, 2);

        // Scalars
        let _ = rook_ffi_scalar_dbl(ctx, 3.25);
        let _ = rook_ffi_scalar_int(ctx, -9);
        let _ = rook_ffi_scalar_lgl(ctx, ROOK_FFI_LGL_NA);
        let _ = rook_ffi_scalar_lgl(ctx, ROOK_FFI_LGL_FALSE);
        let _ = rook_ffi_scalar_str(ctx, b"abc".as_ptr(), 3, false);
        let _ = rook_ffi_scalar_str(ctx, core::ptr::null(), 0, false);
        let _ = rook_ffi_scalar_str(ctx, core::ptr::null(), 0, true);
        let _ = rook_ffi_scalar_str(ctx, core::ptr::null(), 2, false);
        let _ = rook_ffi_scalar_str(ctx, [0xff_u8].as_ptr(), 1, false);
        rook_ffi_clear_error(ctx);

        // Read-only & read-write pointers (matching + mismatching types)
        let _ = rook_ffi_ro_dbl_ptr(ctx, hd);
        let _ = rook_ffi_ro_dbl_ptr(ctx, hi);
        let _ = rook_ffi_ro_int_ptr(ctx, hi);
        let _ = rook_ffi_ro_int_ptr(ctx, hd);
        let _ = rook_ffi_ro_lgl_ptr(ctx, hl);
        let _ = rook_ffi_ro_lgl_ptr(ctx, hd);
        let _ = rook_ffi_ro_raw_ptr(ctx, hr);
        let _ = rook_ffi_ro_raw_ptr(ctx, hd);
        let _ = rook_ffi_ro_cplx_ptr(ctx, hz);
        let _ = rook_ffi_ro_cplx_ptr(ctx, hd);

        let _ = rook_ffi_rw_dbl_ptr(ctx, hd);
        let _ = rook_ffi_rw_dbl_ptr(ctx, hi);
        let _ = rook_ffi_rw_int_ptr(ctx, hi);
        let _ = rook_ffi_rw_int_ptr(ctx, hd);
        let _ = rook_ffi_rw_raw_ptr(ctx, hr);
        let _ = rook_ffi_rw_raw_ptr(ctx, hd);
        let _ = rook_ffi_rw_cplx_ptr(ctx, hz);
        let _ = rook_ffi_rw_cplx_ptr(ctx, hd);
        let _ = rook_ffi_compat_lgl_i32_ptr(ctx, hl);
        let _ = rook_ffi_compat_lgl_i32_ptr(ctx, hd);
        rook_ffi_clear_error(ctx);

        // Logical & character element ops
        let _ = rook_ffi_set_lgl_elem(ctx, hl, 0, ROOK_FFI_LGL_TRUE);
        let _ = rook_ffi_set_lgl_elem(ctx, hl, 99, ROOK_FFI_LGL_TRUE);
        let mut view = RookFfiUtf8View::default();
        let _ = rook_ffi_str_utf8_view(ctx.cast_const(), hc, 0, core::ptr::null_mut());
        let _ = rook_ffi_str_utf8_view(ctx.cast_const(), hc, 0, &raw mut view);
        let _ = rook_ffi_str_utf8_view(ctx.cast_const(), hc, 99, &raw mut view);
        let _ = rook_ffi_str_utf8_view(ctx.cast_const(), hd, 0, &raw mut view);
        let _ = rook_ffi_str_utf8_view(ctx.cast_const(), RookHandle::NULL, 0, &raw mut view);
        let _ = rook_ffi_set_str_elem(ctx, hc, 0, b"hi".as_ptr(), 2, false);
        let _ = rook_ffi_set_str_elem(ctx, hc, 1, core::ptr::null(), 0, true);
        let _ = rook_ffi_set_str_elem(ctx, hc, 0, [0xff_u8].as_ptr(), 1, false);
        let _ = rook_ffi_set_str_elem(ctx, hc, 99, b"x".as_ptr(), 1, false);

        // List & attributes
        let _ = rook_ffi_list_set(ctx, hlst, 0, hi);
        let _ = rook_ffi_list_set(ctx, hlst, 99, hi);
        let _ = rook_ffi_list_get(ctx, hlst, 0);
        let _ = rook_ffi_list_get(ctx, hlst, 99);
        let _ = rook_ffi_set_names(ctx, hd, hc);
        let _ = rook_ffi_get_names(ctx, hd);
        let _ = rook_ffi_set_dim(ctx, hd, hi);
        let _ = rook_ffi_get_dim(ctx, hd);
        let _ = rook_ffi_set_class(ctx, hd, hc);
        let _ = rook_ffi_get_class(ctx, hd);
        let _ = rook_ffi_get_attr(ctx, hd, core::ptr::null(), 0);
        let _ = rook_ffi_get_attr(ctx, hd, [0xff_u8].as_ptr(), 1);
        let _ = rook_ffi_get_attr(ctx, RookHandle::NULL, b"k".as_ptr(), 1);
        let _ = rook_ffi_set_attr(ctx, hd, core::ptr::null(), 0, hi);
        let _ = rook_ffi_set_attr(ctx, hd, [0xff_u8].as_ptr(), 1, hi);
        let _ = rook_ffi_set_attr(ctx, RookHandle::NULL, b"k".as_ptr(), 1, hi);

        // Env, closure, S4, clone, scopes, extptr
        let genv = rook_ffi_global_env(ctx);
        let mut env_out = RookHandle::NULL;
        let _ = rook_ffi_env_set(ctx, genv, b"v".as_ptr(), 1, hi);
        let _ = rook_ffi_env_set(ctx, genv, core::ptr::null(), 0, hi);
        let _ = rook_ffi_env_set(ctx, genv, [0xff_u8].as_ptr(), 1, hi);
        let _ = rook_ffi_env_set(ctx, hd, b"v".as_ptr(), 1, hi);
        let _ = rook_ffi_env_get(ctx, genv, b"v".as_ptr(), 1, true, &raw mut env_out);
        let _ = rook_ffi_env_get(ctx, genv, b"v".as_ptr(), 1, true, core::ptr::null_mut());
        let _ = rook_ffi_env_get(ctx, genv, core::ptr::null(), 0, true, &raw mut env_out);
        let _ = rook_ffi_env_get(ctx, genv, [0xff_u8].as_ptr(), 1, true, &raw mut env_out);
        let _ = rook_ffi_env_get(ctx, hd, b"v".as_ptr(), 1, true, &raw mut env_out);

        let mut call_out = RookHandle::NULL;
        let _ = rook_ffi_call_closure(ctx, hd, 0, core::ptr::null(), &raw mut call_out);
        let _ = rook_ffi_call_closure(ctx, hd, 0, core::ptr::null(), core::ptr::null_mut());
        let _ = rook_ffi_call_closure(ctx, hd, 1, core::ptr::null(), &raw mut call_out);
        if arg_count >= 3 && !arg_ptrs.is_null() {
            let clos_h = *arg_ptrs.add(1);
            let s4_h = *arg_ptrs.add(2);
            let _ = rook_ffi_call_closure(ctx, clos_h, 1, &raw const hi, &raw mut call_out);
            let _ = rook_ffi_s4_get_slot(ctx, s4_h, b"x".as_ptr(), 1, &raw mut call_out);
            let _ = rook_ffi_s4_get_slot(ctx, s4_h, b"x".as_ptr(), 1, core::ptr::null_mut());
            let _ = rook_ffi_s4_get_slot(ctx, s4_h, core::ptr::null(), 0, &raw mut call_out);
            let _ = rook_ffi_s4_get_slot(ctx, s4_h, [0xff_u8].as_ptr(), 1, &raw mut call_out);
            let _ = rook_ffi_s4_get_slot(ctx, hd, b"x".as_ptr(), 1, &raw mut call_out);
            let _ = rook_ffi_s4_set_slot(ctx, s4_h, b"x".as_ptr(), 1, hd);
            let _ = rook_ffi_s4_set_slot(ctx, s4_h, core::ptr::null(), 0, hd);
            let _ = rook_ffi_s4_set_slot(ctx, s4_h, [0xff_u8].as_ptr(), 1, hd);
            let _ = rook_ffi_s4_set_slot(ctx, hd, b"x".as_ptr(), 1, hd);
        }

        let ext = rook_ffi_make_extptr(ctx, core::ptr::null_mut(), hi, hl, None);
        let _ = rook_ffi_make_extptr(
            ctx,
            core::ptr::null_mut(),
            RookHandle {
                slot: 777,
                generation: 1,
            },
            RookHandle::NULL,
            None,
        );
        let _ = rook_ffi_extptr_addr(ctx.cast_const(), ext);
        let _ = rook_ffi_extptr_tag(ctx, ext);
        let _ = rook_ffi_extptr_tag(ctx, hd);
        let _ = rook_ffi_extptr_prot(ctx, ext);
        let _ = rook_ffi_extptr_prot(ctx, hd);
        let _ = rook_ffi_extptr_clear(ctx, ext);
        let _ = rook_ffi_extptr_clear(ctx, hd);

        let _ = rook_ffi_clone_value(ctx, hd);
        let _ = rook_ffi_clone_value(
            ctx,
            RookHandle {
                slot: 888,
                generation: 1,
            },
        );

        let sc = rook_ffi_scope_push(ctx);
        let tmp = rook_ffi_scalar_int(ctx, 123);
        let survived = rook_ffi_scope_pop(ctx, sc, tmp);
        let _ = rook_ffi_scope_pop(ctx, RookPinScope::INVALID, RookHandle::NULL);

        // `rook_compat_*` entrypoints
        let prev_tls = rook_compat_enter_ctx(ctx);
        let _ = rook_compat_current_ctx();
        for ty in [
            COMPAT_REALSXP,
            COMPAT_INTSXP,
            COMPAT_LGLSXP,
            COMPAT_RAWSXP,
            COMPAT_CPLXSXP,
            COMPAT_STRSXP,
            COMPAT_VECSXP,
            999,
        ] {
            let _ = rook_compat_alloc_vector(ty, 2);
        }
        rook_ffi_clear_error(ctx);
        let _ = rook_compat_length(survived);
        let _ = rook_compat_xlength(survived);
        let _ = rook_compat_get_attrib_cstr(hd, core::ptr::null());
        let _ = rook_compat_get_attrib_cstr(hd, c"names".as_ptr());
        let _ = rook_compat_set_attrib_cstr(hd, core::ptr::null(), hc);
        let _ = rook_compat_set_attrib_cstr(hd, c"names".as_ptr(), hc);
        let _ = rook_compat_set_vector_elt(hlst, -1, hi);
        let _ = rook_compat_set_vector_elt(hlst, 0, hi);
        let _ = rook_compat_mk_string(core::ptr::null());
        let _ = rook_compat_mk_string(c"hello".as_ptr());
        rook_compat_error(core::ptr::null());
        rook_compat_error(c"custom".as_ptr());
        let _ = rook_ffi_ctx_has_error(ctx.cast_const());
        let _ = rook_ffi_last_status(ctx.cast_const());
        rook_ffi_clear_error(ctx);
        rook_compat_leave_ctx(prev_tls);

        survived
    }
}

/// Kernel returning a popped stale handle to test `invoke_handle_kernel`'s stale-return guard.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`].
/// * `_argc` - Unused.
/// * `_argv` - Unused.
///
/// # Returns
/// Stale popped [`RookHandle`].
///
/// # Safety
/// Valid `ctx` passed by harness.
unsafe extern "C" fn stale_return_kernel(
    ctx: *mut RookContext,
    _argc: usize,
    _argv: *const RookHandle,
) -> RookHandle {
    // SAFETY: `ctx` is valid.
    unsafe {
        let sc = rook_ffi_scope_push(ctx);
        let dead = rook_ffi_scalar_int(ctx, 1);
        let _ = rook_ffi_scope_pop(ctx, sc, RookHandle::NULL);
        dead
    }
}

/// Kernel calling `rook_ffi_raise_error` with both empty and non-empty messages.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`].
/// * `argc` - Mode selector (`0` -> empty msg, `> 0` -> UTF-8 msg).
/// * `_argv` - Unused.
///
/// # Returns
/// [`RookHandle::NULL`].
///
/// # Safety
/// Valid `ctx` passed by harness.
unsafe extern "C" fn error_raising_kernel(
    ctx: *mut RookContext,
    argc: usize,
    _argv: *const RookHandle,
) -> RookHandle {
    // SAFETY: `ctx` is valid.
    unsafe {
        if argc == 0 {
            rook_ffi_raise_error(ctx, core::ptr::null(), 0);
        } else {
            rook_ffi_raise_error(ctx, b"boom".as_ptr(), 4);
        }
        RookHandle::NULL
    }
}

/// Kernel returning `RookHandle::NULL` cleanly.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`].
/// * `_argc` - Unused count.
/// * `_argv` - Unused handles.
///
/// # Returns
/// [`RookHandle::NULL`].
///
/// # Safety
/// Valid `ctx` passed by harness.
unsafe extern "C" fn null_return_kernel(
    ctx: *mut RookContext,
    _argc: usize,
    _argv: *const RookHandle,
) -> RookHandle {
    // SAFETY: Tests out-of-order scope_pop, zero-len non-null raise_error, and nested compat enter/leave.
    unsafe {
        let s1 = rook_ffi_scope_push(ctx);
        let s2 = rook_ffi_scope_push(ctx);
        let _ = rook_ffi_scope_pop(ctx, s1, RookHandle::NULL);
        rook_ffi_raise_error(ctx, b"empty".as_ptr(), 0);
        rook_ffi_clear_error(ctx);
        let _ = rook_ffi_scope_pop(ctx, s2, RookHandle::NULL);
        let _ = rook_ffi_scope_pop(ctx, s1, RookHandle::NULL);
        let p1 = rook_compat_enter_ctx(ctx);
        let p2 = rook_compat_enter_ctx(ctx);
        let _ = std::thread::spawn(|| {
            let pt = rook_compat_enter_ctx(core::ptr::null_mut());
            let _ = rook_compat_current_ctx();
            rook_compat_leave_ctx(pt);
        })
        .join();
        rook_compat_leave_ctx(p2);
        rook_compat_leave_ctx(p1);
        RookHandle::NULL
    }
}

/// Exercises every null/inactive context guard, active kernel path, and `RookDllRegistrar` registration function.
#[test]
fn c23_entrypoints_null_inactive_active_and_registrar_cover_all_branches() -> RookResult<()> {
    let mut inactive = RookContext::inactive();
    ensure(format!("{inactive:?}").contains("RookContext"), "Debug")?;
    let inact_ptr = &raw mut inactive;

    // SAFETY: Null and inactive pointers are tested deterministically across every exported function.
    unsafe {
        for ptr in [core::ptr::null_mut::<RookContext>(), inact_ptr] {
            let cptr = ptr.cast_const();
            let _ = rook_ffi_handle_is_valid(cptr, RookHandle::NULL);
            let _ = rook_ffi_last_status(cptr);
            rook_ffi_raise_error(ptr, core::ptr::null(), 0);
            rook_ffi_clear_error(ptr);
            let _ = rook_ffi_ctx_has_error(cptr);
            let _ = rook_ffi_scope_push(ptr);
            let _ = rook_ffi_scope_pop(ptr, RookPinScope::INVALID, RookHandle::NULL);
            let _ = rook_ffi_clone_value(ptr, RookHandle::NULL);
            let _ = rook_ffi_handle_type(
                cptr,
                RookHandle {
                    slot: 1,
                    generation: 1,
                },
            );
            let _ = rook_ffi_handle_len(
                cptr,
                RookHandle {
                    slot: 1,
                    generation: 1,
                },
            );
            let _ = rook_ffi_cow_refcount(cptr, RookHandle::NULL);
            let _ = rook_ffi_is_no_na_dbl(cptr, RookHandle::NULL);
            let _ = rook_ffi_ro_dbl_ptr(ptr, RookHandle::NULL);
            let _ = rook_ffi_ro_int_ptr(ptr, RookHandle::NULL);
            let _ = rook_ffi_ro_lgl_ptr(ptr, RookHandle::NULL);
            let _ = rook_ffi_ro_raw_ptr(ptr, RookHandle::NULL);
            let _ = rook_ffi_ro_cplx_ptr(ptr, RookHandle::NULL);
            let _ = rook_ffi_rw_dbl_ptr(ptr, RookHandle::NULL);
            let _ = rook_ffi_rw_int_ptr(ptr, RookHandle::NULL);
            let _ = rook_ffi_rw_raw_ptr(ptr, RookHandle::NULL);
            let _ = rook_ffi_rw_cplx_ptr(ptr, RookHandle::NULL);
            let _ = rook_ffi_compat_lgl_i32_ptr(ptr, RookHandle::NULL);
            let _ = rook_ffi_new_dbl(ptr, 1, core::ptr::null_mut());
            let _ = rook_ffi_new_int(ptr, 1, core::ptr::null_mut());
            let _ = rook_ffi_new_lgl(ptr, 1);
            let _ = rook_ffi_set_lgl_elem(ptr, RookHandle::NULL, 0, 0);
            let _ = rook_ffi_new_raw(ptr, 1, core::ptr::null_mut());
            let _ = rook_ffi_new_cplx(ptr, 1, core::ptr::null_mut());
            let _ = rook_ffi_new_chr(ptr, 1);
            let _ = rook_ffi_new_list(ptr, 1);
            let _ = rook_ffi_scalar_dbl(ptr, 1.0);
            let _ = rook_ffi_scalar_int(ptr, 1);
            let _ = rook_ffi_scalar_lgl(ptr, 0);
            let _ = rook_ffi_scalar_str(ptr, core::ptr::null(), 0, true);
            let mut v = RookFfiUtf8View::default();
            let _ = rook_ffi_str_utf8_view(cptr, RookHandle::NULL, 0, &raw mut v);
            let _ = rook_ffi_set_str_elem(ptr, RookHandle::NULL, 0, core::ptr::null(), 0, true);
            let _ = rook_ffi_list_get(ptr, RookHandle::NULL, 0);
            let _ = rook_ffi_list_set(ptr, RookHandle::NULL, 0, RookHandle::NULL);
            let _ = rook_ffi_get_names(ptr, RookHandle::NULL);
            let _ = rook_ffi_set_names(ptr, RookHandle::NULL, RookHandle::NULL);
            let _ = rook_ffi_get_dim(ptr, RookHandle::NULL);
            let _ = rook_ffi_set_dim(ptr, RookHandle::NULL, RookHandle::NULL);
            let _ = rook_ffi_get_class(ptr, RookHandle::NULL);
            let _ = rook_ffi_set_class(ptr, RookHandle::NULL, RookHandle::NULL);
            let _ = rook_ffi_global_env(ptr);
            let mut out = RookHandle::NULL;
            let _ = rook_ffi_env_get(ptr, RookHandle::NULL, b"a".as_ptr(), 1, true, &raw mut out);
            let _ = rook_ffi_env_set(ptr, RookHandle::NULL, b"a".as_ptr(), 1, RookHandle::NULL);
            let _ =
                rook_ffi_call_closure(ptr, RookHandle::NULL, 0, core::ptr::null(), &raw mut out);
            let _ = rook_ffi_s4_get_slot(ptr, RookHandle::NULL, b"a".as_ptr(), 1, &raw mut out);
            let _ = rook_ffi_s4_set_slot(ptr, RookHandle::NULL, b"a".as_ptr(), 1, RookHandle::NULL);
            let _ = rook_ffi_make_extptr(
                ptr,
                core::ptr::null_mut(),
                RookHandle::NULL,
                RookHandle::NULL,
                None,
            );
            let _ = rook_ffi_extptr_addr(cptr, RookHandle::NULL);
            let _ = rook_ffi_extptr_clear(ptr, RookHandle::NULL);
            let _ = rook_ffi_extptr_tag(ptr, RookHandle::NULL);
            let _ = rook_ffi_extptr_prot(ptr, RookHandle::NULL);
        }
    }

    let mut mock = MockSessionPort::new();
    let a0 = mock.arena.insert((RookFfiTypeTag::Double, 3_000_000_000));
    let a1 = mock.arena.insert((RookFfiTypeTag::Closure, 1));
    let a2 = mock.arena.insert((RookFfiTypeTag::S4, 1));
    // Test `rook_compat_length` clamping `> i32::MAX` and `null_return_kernel`
    let ret = invoke_handle_kernel(&mut mock, exhaustive_c23_kernel, &[a0, a1, a2])?;
    ensure(!ret.is_null(), "exhaustive C23 kernel succeeded")?;
    let null_ret = invoke_handle_kernel(&mut mock, null_return_kernel, &[])?;
    ensure(null_ret.is_null(), "null return kernel succeeded")?;
    let _ = invoke_handle_kernel(&mut mock, exhaustive_c23_kernel, &[])?;
    ensure(
        invoke_handle_kernel(&mut mock, stale_return_kernel, &[]).is_err()
            && invoke_handle_kernel(&mut mock, error_raising_kernel, &[]).is_err()
            && invoke_handle_kernel(&mut mock, error_raising_kernel, &[a0]).is_err(),
        "stale return and raised errors surface as RookError",
    )?;
    mock.fail_sync = true;
    ensure(
        invoke_handle_kernel(&mut mock, exhaustive_c23_kernel, &[]).is_err(),
        "sync_dirty_buffers failure propagated",
    )?;

    // ForeignCallable Debug for Handle target
    let fc_h = ForeignCallable::new_handle("kern_h", Some(2), exhaustive_c23_kernel);
    ensure(
        format!("{fc_h:?}").contains("handle"),
        "ForeignCallable handle Debug",
    )?;

    // Registrar & routine tables (including null dll, null tables, empty names, null function entries)
    let c_defs = [
        RookCMethodDef {
            name: c"c_one".as_ptr(),
            fun: core::ptr::with_exposed_provenance(0x10),
            num_args: 1,
        },
        RookCMethodDef {
            name: c"null_c_fn".as_ptr(),
            fun: core::ptr::null(),
            num_args: 0,
        },
        RookCMethodDef {
            name: c"".as_ptr(),
            fun: core::ptr::with_exposed_provenance(0x20),
            num_args: 0,
        },
        RookCMethodDef {
            name: core::ptr::null(),
            fun: core::ptr::null(),
            num_args: 0,
        },
    ];
    let call_defs = [
        RookCallMethodDef {
            name: c"call_one".as_ptr(),
            fun: Some(exhaustive_c23_kernel),
            num_args: 2,
        },
        RookCallMethodDef {
            name: c"null_fn".as_ptr(),
            fun: None,
            num_args: 0,
        },
        RookCallMethodDef {
            name: c"".as_ptr(),
            fun: Some(exhaustive_c23_kernel),
            num_args: 0,
        },
        RookCallMethodDef {
            name: core::ptr::null(),
            fun: None,
            num_args: 0,
        },
    ];
    ensure(
        format!("{:?} {:?}", c_defs.first(), call_defs.first()).contains("RookCallMethodDef"),
        "method def Debug",
    )?;
    let mut reg = RookDllRegistrar::new("demo");
    // SAFETY: Null and valid stack pointers with sentinel-terminated arrays.
    unsafe {
        ensure(
            rook_ffi_register_routines(
                core::ptr::null_mut(),
                core::ptr::null(),
                core::ptr::null(),
                core::ptr::null(),
                core::ptr::null(),
            ) == RookFfiStatus::NullContext
                && !rook_ffi_use_dynamic_symbols(core::ptr::null_mut(), false)
                && !rook_ffi_force_symbols(core::ptr::null_mut(), true),
            "null registrar guards",
        )?;
        let st1 = rook_ffi_register_routines(
            &raw mut reg,
            core::ptr::null(),
            core::ptr::null(),
            core::ptr::null(),
            core::ptr::null(),
        );
        let st2 = rook_ffi_register_routines(
            &raw mut reg,
            c_defs.as_ptr(),
            call_defs.as_ptr(),
            c_defs.as_ptr(),
            call_defs.as_ptr(),
        );
        let prev_dyn = rook_ffi_use_dynamic_symbols(&raw mut reg, false);
        let prev_force = rook_ffi_force_symbols(&raw mut reg, true);
        ensure(
            st1 == RookFfiStatus::Ok
                && st2 == RookFfiStatus::Ok
                && prev_dyn
                && !prev_force
                && !reg.dynamic_symbols
                && reg.force_symbols
                && reg.c_routines.len() == 1
                && reg.call_routines.len() == 1,
            "registrar populated",
        )
    }
}

/// Controls whether [`mock_dlerror`] returns null (`0`) or a detail message (`1`).
static MOCK_DL_ERR_MODE: AtomicUsize = AtomicUsize::new(0);
/// Accumulates argument counts across [`c_arity0`]..=[`c_arity8`].
static DOT_C_ARITY_SUM: AtomicUsize = AtomicUsize::new(0);

/// Mock POSIX `dlopen`.
///
/// # Arguments
/// * `path` - NUL-terminated library path.
/// * `_flags` - Ignored `RTLD_*` mode flags.
///
/// # Returns
/// Non-null mock handle or null on simulated failure.
unsafe extern "C" fn mock_dlopen(path: *const c_char, _flags: c_int) -> *mut c_void {
    // SAFETY: Valid C string passed by `PosixDlLoader`.
    let s = unsafe { core::ffi::CStr::from_ptr(path) }.to_string_lossy();
    if s.contains("fail_null_err") {
        MOCK_DL_ERR_MODE.store(0, Ordering::Relaxed);
        core::ptr::null_mut()
    } else if s.contains("fail_msg") {
        MOCK_DL_ERR_MODE.store(1, Ordering::Relaxed);
        core::ptr::null_mut()
    } else {
        core::ptr::with_exposed_provenance_mut(0x5500)
    }
}

/// Mock POSIX `dlsym`.
///
/// # Arguments
/// * `_handle` - Open handle.
/// * `sym` - NUL-terminated symbol name.
///
/// # Returns
/// Non-null address for `"found_sym"`, otherwise null.
unsafe extern "C" fn mock_dlsym(_handle: *mut c_void, sym: *const c_char) -> *mut c_void {
    // SAFETY: Valid C string passed by `PosixDlLoader`.
    let s = unsafe { core::ffi::CStr::from_ptr(sym) }.to_string_lossy();
    if s == "found_sym" {
        core::ptr::with_exposed_provenance_mut(0x7700)
    } else {
        core::ptr::null_mut()
    }
}

/// Mock POSIX `dlclose`.
///
/// # Arguments
/// * `handle` - Open library handle (`0x9999` simulates failure).
///
/// # Returns
/// `0` on success, `-1` on failure.
unsafe extern "C" fn mock_dlclose(handle: *mut c_void) -> c_int {
    if handle.addr() == 0x9999 {
        MOCK_DL_ERR_MODE.store(1, Ordering::Relaxed);
        -1
    } else {
        0
    }
}

/// Mock POSIX `dlerror`.
///
/// # Returns
/// Detail C string when [`MOCK_DL_ERR_MODE`] is `1`, otherwise null.
unsafe extern "C" fn mock_dlerror() -> *const c_char {
    if MOCK_DL_ERR_MODE.load(Ordering::Relaxed) == 1 {
        c"mock dlerror detail".as_ptr()
    } else {
        core::ptr::null()
    }
}

/// Mock Win32 `LoadLibraryExW`.
///
/// # Arguments
/// * `path_utf16` - NUL-terminated UTF-16 path (`!` prefix simulates failure).
/// * `_file` - Reserved file handle.
/// * `_flags` - Win32 load flags.
///
/// # Returns
/// Non-null `HMODULE` or null on failure.
unsafe extern "system" fn mock_win_load(
    path_utf16: *const u16,
    _file: *mut c_void,
    _flags: u32,
) -> *mut c_void {
    // SAFETY: First code unit exists (`NUL` at minimum).
    let first = unsafe { *path_utf16 };
    if first == u16::from(b'!') {
        core::ptr::null_mut()
    } else {
        core::ptr::with_exposed_provenance_mut(0x6600)
    }
}

/// Mock Win32 `GetProcAddress`.
///
/// # Arguments
/// * `_mod` - Open `HMODULE`.
/// * `sym` - NUL-terminated symbol name.
///
/// # Returns
/// Non-null address for `"win_sym"`, otherwise null.
unsafe extern "system" fn mock_win_proc(_mod: *mut c_void, sym: *const c_char) -> *mut c_void {
    // SAFETY: Valid C string.
    let s = unsafe { core::ffi::CStr::from_ptr(sym) }.to_string_lossy();
    if s == "win_sym" {
        core::ptr::with_exposed_provenance_mut(0x8800)
    } else {
        core::ptr::null_mut()
    }
}

/// Mock Win32 `FreeLibrary`.
///
/// # Arguments
/// * `module` - Open `HMODULE` (`0x9999` simulates failure).
///
/// # Returns
/// `1` on success, `0` on failure.
unsafe extern "system" fn mock_win_free(module: *mut c_void) -> i32 {
    i32::from(module.addr() != 0x9999)
}

/// Mock Win32 `GetLastError`.
///
/// # Returns
/// Mock error code `0x7e`.
const unsafe extern "system" fn mock_win_err() -> u32 {
    0x7e
}

/// 0-arg `.C` mock.
unsafe extern "C" fn c_arity0() {
    let _ = DOT_C_ARITY_SUM.fetch_add(1, Ordering::Relaxed);
}
/// 1-arg `.C` mock.
unsafe extern "C" fn c_arity1(_: *mut c_void) {
    let _ = DOT_C_ARITY_SUM.fetch_add(1, Ordering::Relaxed);
}
/// 2-arg `.C` mock.
unsafe extern "C" fn c_arity2(_: *mut c_void, _: *mut c_void) {
    let _ = DOT_C_ARITY_SUM.fetch_add(2, Ordering::Relaxed);
}
/// 3-arg `.C` mock.
unsafe extern "C" fn c_arity3(_: *mut c_void, _: *mut c_void, _: *mut c_void) {
    let _ = DOT_C_ARITY_SUM.fetch_add(3, Ordering::Relaxed);
}
/// 4-arg `.C` mock.
unsafe extern "C" fn c_arity4(_: *mut c_void, _: *mut c_void, _: *mut c_void, _: *mut c_void) {
    let _ = DOT_C_ARITY_SUM.fetch_add(4, Ordering::Relaxed);
}
/// 5-arg `.C` mock.
unsafe extern "C" fn c_arity5(
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
) {
    let _ = DOT_C_ARITY_SUM.fetch_add(5, Ordering::Relaxed);
}
/// 6-arg `.C` mock.
unsafe extern "C" fn c_arity6(
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
) {
    let _ = DOT_C_ARITY_SUM.fetch_add(6, Ordering::Relaxed);
}
/// 7-arg `.C` mock.
unsafe extern "C" fn c_arity7(
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
) {
    let _ = DOT_C_ARITY_SUM.fetch_add(7, Ordering::Relaxed);
}
/// 8-arg `.C` mock.
unsafe extern "C" fn c_arity8(
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
    _: *mut c_void,
) {
    let _ = DOT_C_ARITY_SUM.fetch_add(8, Ordering::Relaxed);
}

/// Exercises 100% of `dynlib.rs` across POSIX, Win32, WASM, `InMemory`, metadata helpers, and `.C` arity dispatch.
#[test]
fn dynlib_adapters_metadata_and_dot_c_dispatch_cover_all_branches() -> RookResult<()> {
    // Metadata helpers
    let def_flags = DynLibOpenFlags::default();
    ensure(def_flags.local && def_flags.now, "default flags")?;
    for (abi, lbl, cls) in [
        (ForeignRoutineAbi::DotC, "C", "CRoutine"),
        (ForeignRoutineAbi::DotCall, "Call", "CallRoutine"),
        (ForeignRoutineAbi::DotFortran, "Fortran", "FortranRoutine"),
        (
            ForeignRoutineAbi::DotExternal,
            "External",
            "ExternalRoutine",
        ),
    ] {
        ensure(
            abi.r_type_label() == lbl && abi.s3_routine_class() == cls,
            "ForeignRoutineAbi labels",
        )?;
    }

    let mut reg = RookDllRegistrar::new("pkg");
    reg.c_routines.push(RegisteredFfiSymbol {
        name: "c_fn".to_owned(),
        address: 1,
        num_args: 1,
    });
    reg.call_routines.push(RegisteredFfiSymbol {
        name: "call_fn".to_owned(),
        address: 2,
        num_args: 1,
    });
    reg.fortran_routines.push(RegisteredFfiSymbol {
        name: "daxpy_".to_owned(),
        address: 3,
        num_args: 2,
    });
    reg.external_routines.push(RegisteredFfiSymbol {
        name: "ext_fn".to_owned(),
        address: 4,
        num_args: -1,
    });
    let rec = LoadedDllRecord::from_registrar("pkg".to_owned(), "/p/pkg.so".to_owned(), 1, reg);
    ensure(
        rec.find_registered(ForeignRoutineAbi::DotC, "c_fn")
            .is_some()
            && rec
                .find_registered(ForeignRoutineAbi::DotCall, "call_fn")
                .is_some()
            && rec
                .find_registered(ForeignRoutineAbi::DotFortran, "DAXPY")
                .is_some()
            && rec
                .find_registered(ForeignRoutineAbi::DotFortran, "daxpy_")
                .is_some()
            && rec
                .find_registered(ForeignRoutineAbi::DotExternal, "ext_fn")
                .is_some(),
        "LoadedDllRecord::find_registered all ABIs",
    )?;
    ensure(
        extract_dll_stem("/a/foo.dylib") == "foo"
            && extract_dll_stem("/a/foo.dll") == "foo"
            && extract_dll_stem("/a/foo.DLL") == "foo"
            && extract_dll_stem("/a/foo.so") == "foo"
            && extract_dll_stem("/a/foo.custom") == "foo"
            && extract_dll_stem(".so") == "dll"
            && normalize_fortran_symbol("DGEMV") == "dgemv_"
            && normalize_fortran_symbol("dgemv_") == "dgemv_",
        "stem & fortran symbol helpers",
    )?;

    // PosixRtldDialect & PosixDlLoader
    let d_mac = PosixRtldDialect::for_os_name("macos");
    let d_ios = PosixRtldDialect::for_os_name("ios");
    let d_lin = PosixRtldDialect::for_os_name("linux");
    ensure(
        d_mac == PosixRtldDialect::DarwinMachO
            && d_ios == PosixRtldDialect::DarwinMachO
            && d_lin == PosixRtldDialect::LinuxOrBsdElf,
        "dialect classification",
    )?;
    for dialect in [d_mac, d_lin] {
        for local in [true, false] {
            for now in [true, false] {
                ensure(
                    dialect.encode_mode(DynLibOpenFlags { local, now }) > 0,
                    "encode_mode non-zero",
                )?;
            }
        }
    }

    let mut posix = PosixDlLoader {
        dialect: d_lin,
        dlopen_fn: mock_dlopen,
        dlsym_fn: mock_dlsym,
        dlclose_fn: mock_dlclose,
        dlerror_fn: mock_dlerror,
    };
    ensure(
        format!("{posix:?}").contains("PosixDlLoader"),
        "Posix Debug",
    )?;
    ensure(
        posix.open_library("bad\0path", def_flags).is_err()
            && posix.open_library("fail_null_err", def_flags).is_err()
            && posix.open_library("fail_msg", def_flags).is_err()
            && posix.lookup_symbol(0, "x").is_err()
            && posix.close_library(0, "x").is_err()
            && posix.close_library(0x9999, "x").is_err(),
        "PosixDlLoader error branches",
    )?;
    let ph = posix.open_library("ok.so", def_flags)?;
    ensure(
        posix.lookup_symbol(ph, "bad\0sym").is_err()
            && posix.lookup_symbol(ph, "found_sym")? == Some(0x7700)
            && posix.lookup_symbol(ph, "missing")?.is_none(),
        "PosixDlLoader dlsym",
    )?;
    posix.close_library(ph, "ok.so")?;

    // Win32DllLoader
    let mut win = Win32DllLoader {
        load_library_ex_w: mock_win_load,
        get_proc_address: mock_win_proc,
        free_library: mock_win_free,
        get_last_error: mock_win_err,
    };
    ensure(format!("{win:?}").contains("Win32DllLoader"), "Win32 Debug")?;
    ensure(
        win.open_library("bad\0dll", def_flags).is_err()
            && win.open_library("!fail.dll", def_flags).is_err()
            && win.lookup_symbol(0, "x").is_err()
            && win.close_library(0, "x").is_err()
            && win.close_library(0x9999, "x").is_err(),
        "Win32DllLoader error branches",
    )?;
    let wh = win.open_library("ok.dll", def_flags)?;
    ensure(
        win.lookup_symbol(wh, "bad\0sym").is_err()
            && win.lookup_symbol(wh, "win_sym")? == Some(0x8800)
            && win.lookup_symbol(wh, "missing")?.is_none(),
        "Win32DllLoader GetProcAddress",
    )?;
    win.close_library(wh, "ok.dll")?;

    // WasmUnsupportedDynLibAdapter + default_host_dynlib_port
    let mut wasm = WasmUnsupportedDynLibAdapter;
    ensure(
        wasm.open_library("a.so", def_flags).is_err()
            && wasm.close_library(1, "a.so").is_err()
            && wasm.lookup_symbol(1, "f").is_err(),
        "WasmUnsupportedDynLibAdapter E0908",
    )?;
    let mut host_port = default_host_dynlib_port();
    let _ = host_port.open_library("/definitely_nonexistent_rook_test_lib_12345.so", def_flags);

    // InMemoryDynLibAdapter
    let mut mem = InMemoryDynLibAdapter::default(); // next_handle == 0 branch!
    mem.register_image(
        "good.so",
        VirtualDynLibImage::new().with_symbol("sym1", 0x42),
    );
    mem.register_image(
        "fail_open.so",
        VirtualDynLibImage {
            symbols: std::collections::BTreeMap::new(),
            fail_on_open: Some("open denied".to_owned()),
            fail_on_close: None,
        },
    );
    mem.register_image(
        "fail_close.so",
        VirtualDynLibImage {
            symbols: std::collections::BTreeMap::new(),
            fail_on_open: None,
            fail_on_close: Some("close denied".to_owned()),
        },
    );
    ensure(
        mem.open_library("unregistered.so", def_flags).is_err()
            && mem.open_library("fail_open.so", def_flags).is_err()
            && mem.close_library(0xdead, "x").is_err()
            && mem.lookup_symbol(0xdead, "x").is_err(),
        "InMemoryDynLibAdapter errors",
    )?;
    let mh1 = mem.open_library("good.so", def_flags)?;
    let mh2 = mem.open_library("fail_close.so", def_flags)?;
    ensure(
        mem.open_info(mh1).is_some()
            && mem.lookup_symbol(mh1, "sym1")? == Some(0x42)
            && mem.lookup_symbol(mh1, "absent")?.is_none(),
        "InMemoryDynLibAdapter lookup",
    )?;
    mem.close_library(mh1, "good.so")?;
    ensure(
        mem.close_library(mh2, "fail_close.so").is_err(),
        "fail_on_close",
    )?;

    // `invoke_dot_c_pointers` across null, 0..=8, and 9
    let p = core::ptr::null_mut::<c_void>();
    // SAFETY: Mock `extern "C"` functions accept `0..=8` `c_void` pointers safely.
    unsafe {
        let a0 = core::mem::transmute::<unsafe extern "C" fn(), *const c_void>(c_arity0).addr();
        let a1 = core::mem::transmute::<unsafe extern "C" fn(*mut c_void), *const c_void>(c_arity1)
            .addr();
        let a2 = core::mem::transmute::<
            unsafe extern "C" fn(*mut c_void, *mut c_void),
            *const c_void,
        >(c_arity2)
        .addr();
        let a3 = core::mem::transmute::<
            unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void),
            *const c_void,
        >(c_arity3)
        .addr();
        let a4 = core::mem::transmute::<
            unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void),
            *const c_void,
        >(c_arity4)
        .addr();
        let a5 = core::mem::transmute::<
            unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void, *mut c_void),
            *const c_void,
        >(c_arity5)
        .addr();
        let a6 = core::mem::transmute::<
            unsafe extern "C" fn(
                *mut c_void,
                *mut c_void,
                *mut c_void,
                *mut c_void,
                *mut c_void,
                *mut c_void,
            ),
            *const c_void,
        >(c_arity6)
        .addr();
        let a7 = core::mem::transmute::<
            unsafe extern "C" fn(
                *mut c_void,
                *mut c_void,
                *mut c_void,
                *mut c_void,
                *mut c_void,
                *mut c_void,
                *mut c_void,
            ),
            *const c_void,
        >(c_arity7)
        .addr();
        let a8 = core::mem::transmute::<
            unsafe extern "C" fn(
                *mut c_void,
                *mut c_void,
                *mut c_void,
                *mut c_void,
                *mut c_void,
                *mut c_void,
                *mut c_void,
                *mut c_void,
            ),
            *const c_void,
        >(c_arity8)
        .addr();
        ensure(
            invoke_dot_c_pointers(0, &[]).is_err(),
            "null fn_addr rejected",
        )?;
        invoke_dot_c_pointers(a0, &[])?;
        invoke_dot_c_pointers(a1, &[p])?;
        invoke_dot_c_pointers(a2, &[p; 2])?;
        invoke_dot_c_pointers(a3, &[p; 3])?;
        invoke_dot_c_pointers(a4, &[p; 4])?;
        invoke_dot_c_pointers(a5, &[p; 5])?;
        invoke_dot_c_pointers(a6, &[p; 6])?;
        invoke_dot_c_pointers(a7, &[p; 7])?;
        invoke_dot_c_pointers(a8, &[p; 8])?;
        ensure(
            invoke_dot_c_pointers(a0, &[p; 9]).is_err(),
            "> 8 args rejected",
        )?;
    }
    ensure(
        DOT_C_ARITY_SUM.load(Ordering::Relaxed) == 37,
        "all 0..=8 arities executed",
    )
}
