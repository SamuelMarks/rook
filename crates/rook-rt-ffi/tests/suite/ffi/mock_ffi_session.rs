// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Minimal mock [`FfiSessionPort`] testing every `C23` `rook_ffi_*` and `rook_compat_*` branch.

use core::ffi::c_void;
use rook_core::{AltRepClassId, RLogical};
use rook_error::{RookError, RookResult};
use rook_rt_ffi::{
    FfiHandleArena, FfiSessionPort, ROOK_FFI_LGL_TRUE, RookAltRepClassVtable,
    RookExtPtrFinalizerFn, RookFfiComplex, RookFfiTypeTag, RookFfiUtf8View, RookHandle,
    RookPinScope,
};

/// Minimal mock [`FfiSessionPort`] testing every `C23` `rook_ffi_*` and `rook_compat_*` branch.
pub(super) struct MockSessionPort {
    /// Handle arena mapping handles to `(RookFfiTypeTag, u64)`.
    pub(super) arena: FfiHandleArena<(RookFfiTypeTag, u64)>,
    /// Scratch `f64` cell.
    dbl_cell: f64,
    /// Scratch `i32` cell.
    int_cell: i32,
    /// Scratch `u8` cell.
    byte_cell: u8,
    /// Scratch complex cell.
    cplx_cell: RookFfiComplex,
    /// Whether `sync_dirty_buffers` should fail.
    pub(super) fail_sync: bool,
}

impl MockSessionPort {
    /// Constructs a fresh [`MockSessionPort`].
    ///
    /// # Returns
    /// Initialized [`MockSessionPort`].
    pub(super) const fn new() -> Self {
        Self {
            arena: FfiHandleArena::new(),
            dbl_cell: 1.5,
            int_cell: 7,
            byte_cell: ROOK_FFI_LGL_TRUE,
            cplx_cell: RookFfiComplex { re: 1.0, im: 2.0 },
            fail_sync: false,
        }
    }

    /// Requires `h` to match `expected_tag`, returning [`RookError::Runtime`] on type mismatch.
    ///
    /// # Arguments
    /// * `h` - Handle to validate.
    /// * `expected_tag` - Expected [`RookFfiTypeTag`].
    /// # Returns
    /// Stored element length.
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
    /// Checks whether `h` is live in `self.arena` (`# Arguments`: `h`).
    fn handle_is_valid(&self, h: RookHandle) -> bool {
        self.arena.contains(h)
    }

    /// Queries [`RookFfiTypeTag`] (`# Arguments`: `h`, `# Returns`: tag, `# Errors`: stale).
    fn handle_type(&self, h: RookHandle) -> RookResult<RookFfiTypeTag> {
        Ok(self.arena.get(h)?.0)
    }

    /// Queries element count (`# Arguments`: `h`, `# Returns`: count, `# Errors`: stale).
    fn handle_len(&self, h: RookHandle) -> RookResult<u64> {
        Ok(self.arena.get(h)?.1)
    }

    /// Returns mock COW refcount (`# Arguments`: `h`, `# Returns`: `1`, `# Errors`: stale).
    fn cow_refcount(&self, h: RookHandle) -> RookResult<u32> {
        let _ = self.arena.get(h)?;
        Ok(1)
    }

    /// Checks `no_na` (`# Arguments`: `h`, `# Returns`: `true` for `Double`, `# Errors`: stale).
    fn is_no_na_dbl(&self, h: RookHandle) -> RookResult<bool> {
        Ok(self.arena.get(h)?.0 == RookFfiTypeTag::Double)
    }

    /// Pushes a pin scope onto `self.arena`.
    fn scope_push(&mut self) -> RookPinScope {
        self.arena.scope_push()
    }

    /// Pops `scope` (`# Arguments`: `scope`, `escape`, `# Returns`: handle, `# Errors`: mismatch).
    fn scope_pop(&mut self, scope: RookPinScope, escape: RookHandle) -> RookResult<RookHandle> {
        Ok(self.arena.scope_pop(scope, escape)?.0)
    }

    /// Clones `h` (`# Arguments`: `h`, `# Returns`: cloned handle, `# Errors`: stale).
    fn clone_value(&mut self, h: RookHandle) -> RookResult<RookHandle> {
        let pair = *self.arena.get(h)?;
        Ok(self.arena.insert(pair))
    }

    /// Borrows `dbl_cell` (`# Arguments`: `h`, `# Returns`: `*const f64`, `# Errors`: mismatch).
    fn ro_dbl_ptr(&mut self, h: RookHandle) -> RookResult<*const f64> {
        let _ = self.require_tag(h, RookFfiTypeTag::Double)?;
        Ok(&raw const self.dbl_cell)
    }

    /// Borrows `int_cell` (`# Arguments`: `h`, `# Returns`: `*const i32`, `# Errors`: mismatch).
    fn ro_int_ptr(&mut self, h: RookHandle) -> RookResult<*const i32> {
        let _ = self.require_tag(h, RookFfiTypeTag::Integer)?;
        Ok(&raw const self.int_cell)
    }

    /// Borrows `byte_cell` (`# Arguments`: `h`, `# Returns`: `*const u8`, `# Errors`: mismatch).
    fn ro_lgl_ptr(&mut self, h: RookHandle) -> RookResult<*const u8> {
        let _ = self.require_tag(h, RookFfiTypeTag::Logical)?;
        Ok(&raw const self.byte_cell)
    }

    /// Borrows `byte_cell` (`# Arguments`: `h`, `# Returns`: `*const u8`, `# Errors`: mismatch).
    fn ro_raw_ptr(&mut self, h: RookHandle) -> RookResult<*const u8> {
        let _ = self.require_tag(h, RookFfiTypeTag::Raw)?;
        Ok(&raw const self.byte_cell)
    }

    /// Borrows `cplx_cell` (`# Arguments`: `h`, `# Returns`: complex ptr, `# Errors`: mismatch).
    fn ro_cplx_ptr(&mut self, h: RookHandle) -> RookResult<*const RookFfiComplex> {
        let _ = self.require_tag(h, RookFfiTypeTag::Complex)?;
        Ok(&raw const self.cplx_cell)
    }

    /// Mutably borrows `dbl_cell` (`# Arguments`: `h`, `# Returns`: ptr, `# Errors`: mismatch).
    fn rw_dbl_ptr(&mut self, h: RookHandle) -> RookResult<*mut f64> {
        let _ = self.require_tag(h, RookFfiTypeTag::Double)?;
        Ok(&raw mut self.dbl_cell)
    }

    /// Mutably borrows `int_cell` (`# Arguments`: `h`, `# Returns`: ptr, `# Errors`: mismatch).
    fn rw_int_ptr(&mut self, h: RookHandle) -> RookResult<*mut i32> {
        let _ = self.require_tag(h, RookFfiTypeTag::Integer)?;
        Ok(&raw mut self.int_cell)
    }

    /// Mutably borrows `byte_cell` (`# Arguments`: `h`, `# Returns`: ptr, `# Errors`: mismatch).
    fn rw_raw_ptr(&mut self, h: RookHandle) -> RookResult<*mut u8> {
        let _ = self.require_tag(h, RookFfiTypeTag::Raw)?;
        Ok(&raw mut self.byte_cell)
    }

    /// Mutably borrows `cplx_cell` (`# Arguments`: `h`, `# Returns`: ptr, `# Errors`: mismatch).
    fn rw_cplx_ptr(&mut self, h: RookHandle) -> RookResult<*mut RookFfiComplex> {
        let _ = self.require_tag(h, RookFfiTypeTag::Complex)?;
        Ok(&raw mut self.cplx_cell)
    }

    /// Compat logical ptr (`# Arguments`: `h`, `# Returns`: `*mut i32`, `# Errors`: mismatch).
    fn compat_lgl_i32_ptr(&mut self, h: RookHandle) -> RookResult<*mut i32> {
        let _ = self.require_tag(h, RookFfiTypeTag::Logical)?;
        Ok(&raw mut self.int_cell)
    }

    /// Allocates mock `Double` vector (`# Arguments`: `len`).
    fn new_dbl(&mut self, len: usize) -> (RookHandle, *mut f64) {
        let h = self
            .arena
            .insert((RookFfiTypeTag::Double, u64::try_from(len).unwrap_or(0)));
        (h, &raw mut self.dbl_cell)
    }

    /// Allocates mock `Integer` vector (`# Arguments`: `len`).
    fn new_int(&mut self, len: usize) -> (RookHandle, *mut i32) {
        let h = self
            .arena
            .insert((RookFfiTypeTag::Integer, u64::try_from(len).unwrap_or(0)));
        (h, &raw mut self.int_cell)
    }

    /// Allocates mock `Logical` vector (`# Arguments`: `len`).
    fn new_lgl(&mut self, len: usize) -> RookHandle {
        self.arena
            .insert((RookFfiTypeTag::Logical, u64::try_from(len).unwrap_or(0)))
    }

    /// Sets logical element (`# Arguments`: `h`, `index`, `# Returns`: `Ok`, `# Errors`: OOB).
    fn set_lgl_elem(&mut self, h: RookHandle, index: usize, _: RLogical) -> RookResult<()> {
        let len = self.require_tag(h, RookFfiTypeTag::Logical)?;
        if u64::try_from(index).unwrap_or(u64::MAX) >= len {
            return Err(RookError::WasmMemoryLimitExceeded {
                requested_bytes: 1,
                max_bytes: 0,
            });
        }
        Ok(())
    }

    /// Allocates mock `Raw` vector (`# Arguments`: `len`).
    fn new_raw(&mut self, len: usize) -> (RookHandle, *mut u8) {
        let h = self
            .arena
            .insert((RookFfiTypeTag::Raw, u64::try_from(len).unwrap_or(0)));
        (h, &raw mut self.byte_cell)
    }

    /// Allocates mock `Complex` vector (`# Arguments`: `len`).
    fn new_cplx(&mut self, len: usize) -> (RookHandle, *mut RookFfiComplex) {
        let h = self
            .arena
            .insert((RookFfiTypeTag::Complex, u64::try_from(len).unwrap_or(0)));
        (h, &raw mut self.cplx_cell)
    }

    /// Allocates mock `Character` vector (`# Arguments`: `len`).
    fn new_chr(&mut self, len: usize) -> RookHandle {
        self.arena
            .insert((RookFfiTypeTag::Character, u64::try_from(len).unwrap_or(0)))
    }

    /// Allocates mock `List` vector (`# Arguments`: `len`).
    fn new_list(&mut self, len: usize) -> RookHandle {
        self.arena
            .insert((RookFfiTypeTag::List, u64::try_from(len).unwrap_or(0)))
    }

    /// Allocates 1-element mock `Character` vector.
    fn scalar_str(&mut self, _: Option<&str>) -> RookHandle {
        self.arena.insert((RookFfiTypeTag::Character, 1))
    }

    /// Returns `"ok"` view (`# Arguments`: `h`, `index`, `# Returns`: view, `# Errors`: OOB).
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

    /// Sets character element (`# Arguments`: `h`, `index`, `# Returns`: `Ok`, `# Errors`: OOB).
    fn set_str_elem(&mut self, h: RookHandle, index: usize, _: Option<&str>) -> RookResult<()> {
        let len = self.require_tag(h, RookFfiTypeTag::Character)?;
        if u64::try_from(index).unwrap_or(u64::MAX) >= len {
            return Err(RookError::Runtime {
                message: "oob".to_owned(),
                span: None,
            });
        }
        Ok(())
    }

    /// Gets list element (`# Arguments`: `list_h`, `index`, `# Returns`: handle, `# Errors`: OOB).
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

    /// Sets list element (`# Arguments`: `list_h`, `index`, `# Returns`: `Ok`, `# Errors`: OOB).
    fn list_set(&mut self, list_h: RookHandle, index: usize, _: RookHandle) -> RookResult<()> {
        let len = self.require_tag(list_h, RookFfiTypeTag::List)?;
        if u64::try_from(index).unwrap_or(u64::MAX) >= len {
            return Err(RookError::Runtime {
                message: "oob".to_owned(),
                span: None,
            });
        }
        Ok(())
    }

    /// Reads mock attribute (`# Arguments`: `h`, `# Returns`: handle, `# Errors`: stale).
    fn get_attr(&mut self, h: RookHandle, _: &str) -> RookResult<RookHandle> {
        let _ = self.arena.get(h)?;
        Ok(self.arena.insert((RookFfiTypeTag::Character, 1)))
    }

    /// Writes mock attribute (`# Arguments`: `h`, `# Returns`: `Ok`, `# Errors`: stale).
    fn set_attr(&mut self, h: RookHandle, _: &str, _: RookHandle) -> RookResult<()> {
        let _ = self.arena.get(h)?;
        Ok(())
    }

    /// Allocates mock `.GlobalEnv` handle.
    fn global_env(&mut self) -> RookHandle {
        self.arena.insert((RookFfiTypeTag::Environment, 1))
    }

    /// Looks up binding (`# Arguments`: `env_h`, `# Returns`: handle, `# Errors`: mismatch).
    fn env_get(&mut self, env_h: RookHandle, _: &str, _: bool) -> RookResult<RookHandle> {
        let _ = self.require_tag(env_h, RookFfiTypeTag::Environment)?;
        Ok(self.arena.insert((RookFfiTypeTag::Integer, 1)))
    }

    /// Sets binding (`# Arguments`: `env_h`, `# Returns`: `Ok`, `# Errors`: mismatch).
    fn env_set(&mut self, env_h: RookHandle, _: &str, _: RookHandle) -> RookResult<()> {
        let _ = self.require_tag(env_h, RookFfiTypeTag::Environment)?;
        Ok(())
    }

    /// Calls mock closure (`# Arguments`: `fun_h`, `# Returns`: handle, `# Errors`: mismatch).
    fn call_closure(&mut self, fun_h: RookHandle, _: &[RookHandle]) -> RookResult<RookHandle> {
        let _ = self.require_tag(fun_h, RookFfiTypeTag::Closure)?;
        Ok(self.arena.insert((RookFfiTypeTag::Double, 1)))
    }

    /// Reads S4 slot (`# Arguments`: `s4_h`, `# Returns`: handle, `# Errors`: mismatch).
    fn s4_get_slot(&mut self, s4_h: RookHandle, _: &str) -> RookResult<RookHandle> {
        let _ = self.require_tag(s4_h, RookFfiTypeTag::S4)?;
        Ok(self.arena.insert((RookFfiTypeTag::Double, 1)))
    }

    /// Writes S4 slot (`# Arguments`: `s4_h`, `# Returns`: `Ok`, `# Errors`: mismatch).
    fn s4_set_slot(&mut self, s4_h: RookHandle, _: &str, _: RookHandle) -> RookResult<()> {
        let _ = self.require_tag(s4_h, RookFfiTypeTag::S4)?;
        Ok(())
    }

    /// Allocates `ExternalPtr` (`# Arguments`: `tag_h`, `prot_h`, `# Returns`: handle, `# Errors`: stale).
    fn make_extptr(
        &mut self,
        _: *mut c_void,
        tag_h: RookHandle,
        prot_h: RookHandle,
        _: Option<RookExtPtrFinalizerFn>,
    ) -> RookResult<RookHandle> {
        if !tag_h.is_null() {
            let _ = self.arena.get(tag_h)?;
        }
        if !prot_h.is_null() {
            let _ = self.arena.get(prot_h)?;
        }
        Ok(self.arena.insert((RookFfiTypeTag::ExternalPtr, 1)))
    }

    /// Reads `ExternalPtr` address (`# Arguments`: `ext_h`, `# Returns`: ptr, `# Errors`: mismatch).
    fn extptr_addr(&self, ext_h: RookHandle) -> RookResult<*mut c_void> {
        let _ = self.require_tag(ext_h, RookFfiTypeTag::ExternalPtr)?;
        Ok(core::ptr::with_exposed_provenance_mut(0x1234))
    }

    /// Clears `ExternalPtr` (`# Arguments`: `ext_h`, `# Returns`: `Ok`, `# Errors`: mismatch).
    fn extptr_clear(&mut self, ext_h: RookHandle) -> RookResult<()> {
        let _ = self.require_tag(ext_h, RookFfiTypeTag::ExternalPtr)?;
        Ok(())
    }

    /// Reads `ExternalPtr` tag (`# Arguments`: `ext_h`, `# Returns`: `NULL`, `# Errors`: mismatch).
    fn extptr_tag(&mut self, ext_h: RookHandle) -> RookResult<RookHandle> {
        let _ = self.require_tag(ext_h, RookFfiTypeTag::ExternalPtr)?;
        Ok(RookHandle::NULL)
    }

    /// Reads `ExternalPtr` prot (`# Arguments`: `ext_h`, `# Returns`: `NULL`, `# Errors`: mismatch).
    fn extptr_prot(&mut self, ext_h: RookHandle) -> RookResult<RookHandle> {
        let _ = self.require_tag(ext_h, RookFfiTypeTag::ExternalPtr)?;
        Ok(RookHandle::NULL)
    }

    /// Registers mock `AltRep` class.
    ///
    /// # Arguments
    /// * `class_name` - Class name.
    /// * `package_name` - Package name.
    /// # Returns
    /// Mock [`AltRepClassId`].
    /// # Errors
    /// Returns [`RookError::Runtime`] when either name is empty.
    fn register_altrep_class(
        &mut self,
        class_name: &str,
        package_name: &str,
        _: RookAltRepClassVtable,
    ) -> RookResult<AltRepClassId> {
        if class_name.is_empty() || package_name.is_empty() {
            return Err(RookError::Runtime {
                message: "empty altrep name".to_owned(),
                span: None,
            });
        }
        Ok(AltRepClassId::from_raw(5).unwrap_or(AltRepClassId::MIN))
    }

    /// Allocates mock `AltRep` handle (`# Arguments`: `class_id`, `len`, `# Returns`: handle, `# Errors`: unknown).
    fn make_altrep(
        &mut self,
        class_id: AltRepClassId,
        len: u64,
        _: usize,
        _: Option<RookExtPtrFinalizerFn>,
    ) -> RookResult<RookHandle> {
        if class_id.raw() > 10 {
            return Err(RookError::Runtime {
                message: "unknown mock altrep class".to_owned(),
                span: None,
            });
        }
        Ok(self.arena.insert((RookFfiTypeTag::Double, len)))
    }

    /// Queries mock `AltRep` status (`# Arguments`: `h`, `# Returns`: bool, `# Errors`: stale).
    fn is_altrep(&self, h: RookHandle) -> RookResult<bool> {
        Ok(self.arena.get(h)?.0 == RookFfiTypeTag::Double)
    }

    /// Queries mock `AltRep` class id (`# Arguments`: `h`, `# Returns`: id, `# Errors`: stale).
    fn altrep_class_id(&self, h: RookHandle) -> RookResult<u32> {
        Ok(if self.arena.get(h)?.0 == RookFfiTypeTag::Double {
            5
        } else {
            0
        })
    }

    /// Flushes dirty buffers (`# Returns`: `Ok`, `# Errors`: injected sync failure).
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
