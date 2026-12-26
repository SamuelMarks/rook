// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `FfiSessionPort` implementation for [`VmFfiSession`].

pub use super::session_ops::VmFfiSession;

use super::sexp_marshal::raw_mut_storage_ptr;
use core::ffi::c_void;
use rook_core::{AltRepClassId, RLogical};
use rook_error::RookResult;
use rook_eval_core::core_types::extract_extptr_id;
use rook_eval_core::value::{AtomicStorage, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_ffi::{
    AltRepRegistry, FfiSessionPort, RookAltRepClassVtable, RookExtPtrFinalizerFn, RookFfiComplex,
    RookFfiTypeTag, RookFfiUtf8View, RookHandle, RookPinScope,
};
use std::rc::Rc;

impl FfiSessionPort for VmFfiSession<'_> {
    /// Checks whether `h` resolves to a live slot in `self.arena`.
    /// # Arguments
    /// * `h` - Candidate [`RookHandle`].
    /// # Returns
    /// `true` when `h` is non-null and live.
    fn handle_is_valid(&self, h: RookHandle) -> bool {
        self.arena.contains(h)
    }

    /// Classifies `h` into its [`RookFfiTypeTag`].
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    /// # Returns
    /// Matching [`RookFfiTypeTag`].
    /// # Errors
    /// Returns [`rook_error::RookError::FfiStaleOrInvalidHandle`] if `h` is invalid.
    fn handle_type(&self, h: RookHandle) -> RookResult<RookFfiTypeTag> {
        self.op_handle_type(h)
    }

    /// Returns the logical element count of `h`.
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    /// # Returns
    /// Logical element length.
    /// # Errors
    /// Returns [`rook_error::RookError::FfiStaleOrInvalidHandle`] if `h` is invalid.
    fn handle_len(&self, h: RookHandle) -> RookResult<u64> {
        Ok(self.arena.get(h)?.r_len_u64())
    }

    /// Returns the active `Rc::strong_count` of `h` (`1` when uniquely owned).
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    /// # Returns
    /// Reference count (`>= 1`).
    /// # Errors
    /// Returns [`rook_error::RookError::FfiStaleOrInvalidHandle`] if `h` is invalid.
    fn cow_refcount(&self, h: RookHandle) -> RookResult<u32> {
        self.op_cow_refcount(h)
    }

    /// Queries whether `h` is a `double` vector proven free of `NA_real_`.
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    /// # Returns
    /// `true` iff `h.is_no_na_dbl()`.
    /// # Errors
    /// Returns [`rook_error::RookError::FfiStaleOrInvalidHandle`] if `h` is invalid.
    fn is_no_na_dbl(&self, h: RookHandle) -> RookResult<bool> {
        Ok(self.arena.get(h)?.is_no_na_dbl())
    }

    /// Pushes a nested RAII pin scope.
    /// # Returns
    /// New [`RookPinScope`].
    fn scope_push(&mut self) -> RookPinScope {
        self.arena.scope_push()
    }

    /// Pops `scope`, escaping `escape` and finalizing unescaped `ExternalPtr`s.
    /// # Arguments
    /// * `scope` - Matching [`RookPinScope`].
    /// * `escape` - Optional [`RookHandle`] to preserve.
    /// # Returns
    /// Surviving [`RookHandle`].
    /// # Errors
    /// Propagates scope mismatch or invalid handle errors.
    fn scope_pop(&mut self, scope: RookPinScope, escape: RookHandle) -> RookResult<RookHandle> {
        self.op_scope_pop(scope, escape)
    }

    /// Deep-clones `h` into a fresh single-owner (`Rc::strong_count == 1`) handle.
    /// # Arguments
    /// * `h` - Source [`RookHandle`].
    /// # Returns
    /// Fresh single-owner [`RookHandle`].
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid.
    fn clone_value(&mut self, h: RookHandle) -> RookResult<RookHandle> {
        self.op_clone_value(h)
    }

    /// Borrows a zero-copy `*const f64` directly from `AtomicStorage::Double` or `AltRep`.
    /// # Arguments
    /// * `h` - Target `double` [`RookHandle`].
    /// # Returns
    /// Direct `*const f64` pointer.
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `double`.
    fn ro_dbl_ptr(&mut self, h: RookHandle) -> RookResult<*const f64> {
        if let RVal::AltRep(ab) = self.arena.get(h)?
            && let Some(slice) = ab.vec.as_direct_f64_slice()
        {
            return Ok(slice.as_ptr().cast::<f64>());
        }
        if let RVal::Atomic(vb) = self.ensure_materialized(h)?
            && let AtomicStorage::Double(ds) = &vb.storage
        {
            return Ok(ds.as_ptr().cast::<f64>());
        }
        Err(rt_err("expected double vector in rook_ffi_ro_dbl_ptr"))
    }

    /// Borrows a zero-copy `*const i32` directly from `AtomicStorage::Integer` or `AltRep`.
    /// # Arguments
    /// * `h` - Target `integer` [`RookHandle`].
    /// # Returns
    /// Direct `*const i32` pointer.
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `integer`.
    fn ro_int_ptr(&mut self, h: RookHandle) -> RookResult<*const i32> {
        if let RVal::AltRep(ab) = self.arena.get(h)?
            && let Some(slice) = ab.vec.as_direct_i32_slice()
        {
            return Ok(slice.as_ptr().cast::<i32>());
        }
        if let RVal::Atomic(vb) = self.ensure_materialized(h)?
            && let AtomicStorage::Integer(is) = &vb.storage
        {
            return Ok(is.as_ptr().cast::<i32>());
        }
        Err(rt_err("expected integer vector in rook_ffi_ro_int_ptr"))
    }

    /// Borrows a zero-copy `*const u8` (`0/1/2`) directly from `AtomicStorage::Logical`.
    /// # Arguments
    /// * `h` - Target `logical` [`RookHandle`].
    /// # Returns
    /// Direct `*const u8` pointer.
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `logical`.
    fn ro_lgl_ptr(&mut self, h: RookHandle) -> RookResult<*const u8> {
        if let RVal::Atomic(vb) = self.arena.get(h)?
            && let AtomicStorage::Logical(ls) = &vb.storage
        {
            return Ok(ls.as_ptr().cast::<u8>());
        }
        Err(rt_err("expected logical vector in rook_ffi_ro_lgl_ptr"))
    }

    /// Borrows a zero-copy `*const u8` directly from `AtomicStorage::Raw`.
    /// # Arguments
    /// * `h` - Target `raw` [`RookHandle`].
    /// # Returns
    /// Direct `*const u8` pointer.
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `raw`.
    fn ro_raw_ptr(&mut self, h: RookHandle) -> RookResult<*const u8> {
        if let RVal::Atomic(vb) = self.arena.get(h)?
            && let AtomicStorage::Raw(rs) = &vb.storage
        {
            return Ok(rs.as_ptr());
        }
        Err(rt_err("expected raw vector in rook_ffi_ro_raw_ptr"))
    }

    /// Borrows a zero-copy `*const RookFfiComplex` directly from `AtomicStorage::Complex`.
    /// # Arguments
    /// * `h` - Target `complex` [`RookHandle`].
    /// # Returns
    /// Direct `*const RookFfiComplex` pointer.
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `complex`.
    fn ro_cplx_ptr(&mut self, h: RookHandle) -> RookResult<*const RookFfiComplex> {
        if let RVal::Atomic(vb) = self.arena.get(h)?
            && let AtomicStorage::Complex(cs) = &vb.storage
        {
            return Ok(cs.as_ptr().cast::<RookFfiComplex>());
        }
        Err(rt_err("expected complex vector in rook_ffi_ro_cplx_ptr"))
    }

    /// Returns a writable `*mut f64` (`0` COW copies when `Rc::strong_count == 1`).
    /// # Arguments
    /// * `h` - Target `double` [`RookHandle`].
    /// # Returns
    /// Writable `*mut f64` pointer.
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `double`.
    fn rw_dbl_ptr(&mut self, h: RookHandle) -> RookResult<*mut f64> {
        self.op_rw_dbl_ptr(h)
    }

    /// Returns a writable `*mut i32` (`0` COW copies when `Rc::strong_count == 1`).
    /// # Arguments
    /// * `h` - Target `integer` [`RookHandle`].
    /// # Returns
    /// Writable `*mut i32` pointer.
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `integer`.
    fn rw_int_ptr(&mut self, h: RookHandle) -> RookResult<*mut i32> {
        self.op_rw_int_ptr(h)
    }

    /// Returns a writable `*mut u8` (`0` COW copies when `Rc::strong_count == 1`).
    /// # Arguments
    /// * `h` - Target `raw` [`RookHandle`].
    /// # Returns
    /// Writable `*mut u8` pointer.
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `raw`.
    fn rw_raw_ptr(&mut self, h: RookHandle) -> RookResult<*mut u8> {
        let vb = self.acquire_unique_vecbox(h)?;
        if !matches!(vb.storage, AtomicStorage::Raw(_)) {
            return Err(rt_err("expected raw vector in rook_ffi_rw_raw_ptr"));
        }
        Ok(raw_mut_storage_ptr(&mut vb.storage).cast::<u8>())
    }

    /// Returns a writable `*mut RookFfiComplex` (`0` COW copies when `Rc::strong_count == 1`).
    /// # Arguments
    /// * `h` - Target `complex` [`RookHandle`].
    /// # Returns
    /// Writable `*mut RookFfiComplex` pointer.
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `complex`.
    fn rw_cplx_ptr(&mut self, h: RookHandle) -> RookResult<*mut RookFfiComplex> {
        let vb = self.acquire_unique_vecbox(h)?;
        if !matches!(vb.storage, AtomicStorage::Complex(_)) {
            return Err(rt_err("expected complex vector in rook_ffi_rw_cplx_ptr"));
        }
        Ok(raw_mut_storage_ptr(&mut vb.storage).cast::<RookFfiComplex>())
    }

    /// Stages or reuses an `int32_t*` (`0 / 1 / INT32_MIN`) compatibility logical buffer for `h`.
    /// # Arguments
    /// * `h` - Target `logical` [`RookHandle`].
    /// # Returns
    /// Writable `*mut i32` pointer.
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `logical`.
    fn compat_lgl_i32_ptr(&mut self, h: RookHandle) -> RookResult<*mut i32> {
        self.op_compat_lgl_i32_ptr(h)
    }

    /// Allocates a uniquely-owned zero-filled `double` vector directly in `self.arena`.
    /// # Arguments
    /// * `len` - Validated element count.
    /// # Returns
    /// `(RookHandle, *mut f64)`.
    fn new_dbl(&mut self, len: usize) -> (RookHandle, *mut f64) {
        self.op_new_dbl(len)
    }

    /// Allocates a uniquely-owned zero-filled `integer` vector directly in `self.arena`.
    /// # Arguments
    /// * `len` - Validated element count.
    /// # Returns
    /// `(RookHandle, *mut i32)`.
    fn new_int(&mut self, len: usize) -> (RookHandle, *mut i32) {
        self.op_new_int(len)
    }

    /// Allocates a uniquely-owned `FALSE`-filled `logical` vector in `self.arena`.
    /// # Arguments
    /// * `len` - Validated element count.
    /// # Returns
    /// Allocated [`RookHandle`].
    fn new_lgl(&mut self, len: usize) -> RookHandle {
        self.arena.insert(RVal::lgl_vec(vec![RLogical::False; len]))
    }

    /// Writes `val` into `index` (0-based) of `logical` vector `h` (COW-safe).
    /// # Arguments
    /// * `h` - Target `logical` [`RookHandle`].
    /// * `index` - Zero-based element index.
    /// * `val` - Validated [`RLogical`] value.
    /// # Returns
    /// `Ok(())` on success.
    /// # Errors
    /// Returns [`rook_error::RookError`] on invalid handle, non-logical type, or bounds error.
    fn set_lgl_elem(&mut self, h: RookHandle, index: usize, val: RLogical) -> RookResult<()> {
        self.op_set_lgl_elem(h, index, val)
    }

    /// Allocates a uniquely-owned zero-filled `raw` vector directly in `self.arena`.
    /// # Arguments
    /// * `len` - Validated byte count.
    /// # Returns
    /// `(RookHandle, *mut u8)`.
    fn new_raw(&mut self, len: usize) -> (RookHandle, *mut u8) {
        self.op_new_raw(len)
    }

    /// Allocates a uniquely-owned zero-filled `complex` vector directly in `self.arena`.
    /// # Arguments
    /// * `len` - Validated element count.
    /// # Returns
    /// `(RookHandle, *mut RookFfiComplex)`.
    fn new_cplx(&mut self, len: usize) -> (RookHandle, *mut RookFfiComplex) {
        self.op_new_cplx(len)
    }

    /// Allocates an empty-string-initialized `character` vector in `self.arena`.
    /// # Arguments
    /// * `len` - Validated element count.
    /// # Returns
    /// Allocated [`RookHandle`].
    fn new_chr(&mut self, len: usize) -> RookHandle {
        self.arena
            .insert(RVal::chr_vec(vec![Some(String::new()); len]))
    }

    /// Allocates a `NULL`-filled generic `list` vector in `self.arena`.
    /// # Arguments
    /// * `len` - Validated element count.
    /// # Returns
    /// Allocated [`RookHandle`].
    fn new_list(&mut self, len: usize) -> RookHandle {
        self.arena
            .insert(RVal::list_with_names(vec![RVal::Null; len], None))
    }

    /// Allocates a 1-element `character` vector (`None` == `NA_character_`).
    /// # Arguments
    /// * `text` - Optional UTF-8 string slice.
    /// # Returns
    /// Allocated [`RookHandle`].
    fn scalar_str(&mut self, text: Option<&str>) -> RookHandle {
        self.arena.insert(RVal::scalar_chr(text.map(str::to_owned)))
    }

    /// Returns a zero-copy [`RookFfiUtf8View`] borrowing `AtomicStorage::Character[index]`.
    /// # Arguments
    /// * `h` - Target `character` [`RookHandle`].
    /// * `index` - Zero-based element index.
    /// # Returns
    /// [`RookFfiUtf8View`].
    /// # Errors
    /// Returns [`rook_error::RookError`] on invalid handle, non-character type, or bounds error.
    fn str_utf8_view(&self, h: RookHandle, index: usize) -> RookResult<RookFfiUtf8View> {
        self.op_str_utf8_view(h, index)
    }

    /// Sets `character` vector `h` element `index` (0-based) to `text`.
    /// # Arguments
    /// * `h` - Target `character` [`RookHandle`].
    /// * `index` - Zero-based element index.
    /// * `text` - Optional replacement string (`None` = `NA_character_`).
    /// # Returns
    /// `Ok(())` on success.
    /// # Errors
    /// Returns [`rook_error::RookError`] on invalid handle, non-character type, or bounds error.
    fn set_str_elem(&mut self, h: RookHandle, index: usize, text: Option<&str>) -> RookResult<()> {
        self.op_set_str_elem(h, index, text)
    }

    /// Reads element `index` (0-based) from `list` `list_h`.
    /// # Arguments
    /// * `list_h` - Target `list` [`RookHandle`].
    /// * `index` - Zero-based element index.
    /// # Returns
    /// Element [`RookHandle`] (`RookHandle::NULL` for `RVal::Null`).
    /// # Errors
    /// Returns [`rook_error::RookError`] on invalid handle, non-list type, or bounds error.
    fn list_get(&mut self, list_h: RookHandle, index: usize) -> RookResult<RookHandle> {
        let RVal::List(lb) = self.arena.get(list_h)? else {
            return Err(rt_err("expected list in rook_ffi_list_get"));
        };
        let Some(elem) = lb.elems.get(index).cloned() else {
            return Err(rt_err("list index out of bounds"));
        };
        Ok(if matches!(elem, RVal::Null) {
            RookHandle::NULL
        } else {
            self.arena.insert(elem)
        })
    }

    /// Replaces element `index` (0-based) of `list` `list_h` with `elem_h` (COW-safe).
    /// # Arguments
    /// * `list_h` - Target `list` [`RookHandle`].
    /// * `index` - Zero-based element index.
    /// * `elem_h` - Replacement [`RookHandle`].
    /// # Returns
    /// `Ok(())` on success.
    /// # Errors
    /// Returns [`rook_error::RookError`] on invalid handle, non-list type, or bounds error.
    fn list_set(&mut self, list_h: RookHandle, index: usize, elem_h: RookHandle) -> RookResult<()> {
        let elem_val = self.resolve_val_or_null(elem_h)?;
        let RVal::List(rc) = self.arena.get_mut(list_h)? else {
            return Err(rt_err("expected list in rook_ffi_list_set"));
        };
        if index >= rc.elems.len() {
            return Err(rt_err("list index out of bounds"));
        }
        if Rc::strong_count(rc) > 1 {
            self.vm.cow_copies = self.vm.cow_copies.saturating_add(1);
        }
        let _ = Rc::make_mut(rc).elems.get_mut(index).map(|t| *t = elem_val);
        Ok(())
    }

    /// Reads attribute `attr_name` (`"names"`, `"dim"`, `"class"`, or custom) from `h`.
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    /// * `attr_name` - Attribute key.
    /// # Returns
    /// Attribute value [`RookHandle`] (`RookHandle::NULL` if absent).
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid.
    fn get_attr(&mut self, h: RookHandle, attr_name: &str) -> RookResult<RookHandle> {
        self.op_get_attr(h, attr_name)
    }

    /// Sets or removes (`val_h.is_null()`) attribute `attr_name` on `h` (COW-safe).
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    /// * `attr_name` - Attribute key.
    /// * `val_h` - Attribute value [`RookHandle`] (`RookHandle::NULL` deletes).
    /// # Returns
    /// `Ok(())` on success.
    /// # Errors
    /// Returns [`rook_error::RookError`] on invalid handle, non-attributable object, or bad shape.
    fn set_attr(&mut self, h: RookHandle, attr_name: &str, val_h: RookHandle) -> RookResult<()> {
        self.op_set_attr(h, attr_name, val_h)
    }

    /// Returns a [`RookHandle`] referencing `.GlobalEnv`.
    /// # Returns
    /// `.GlobalEnv` [`RookHandle`].
    fn global_env(&mut self) -> RookHandle {
        self.arena.insert(RVal::Env(Vm::GLOBAL_ENV))
    }

    /// Looks up `sym` in environment `env_h` (inheriting when `inherits` is `true`).
    /// # Arguments
    /// * `env_h` - Environment [`RookHandle`].
    /// * `sym` - Binding symbol name.
    /// * `inherits` - Whether to traverse parent environments.
    /// # Returns
    /// Bound [`RookHandle`] (`RookHandle::NULL` when bound to `NULL`).
    /// # Errors
    /// Returns [`rook_error::RookError`] if `env_h` is not an environment or `sym` is unbound.
    fn env_get(&mut self, env_h: RookHandle, sym: &str, inherits: bool) -> RookResult<RookHandle> {
        self.op_env_get(env_h, sym, inherits)
    }

    /// Binds `sym` to `val_h` in environment `env_h`, enforcing sealed protection (`E1404`).
    /// # Arguments
    /// * `env_h` - Environment [`RookHandle`].
    /// * `sym` - Binding symbol name.
    /// * `val_h` - Value [`RookHandle`].
    /// # Returns
    /// `Ok(())` on success.
    /// # Errors
    /// Returns [`rook_error::RookError::NamespaceSealedMutation`] (`E1404`) if `env_h` is sealed.
    fn env_set(&mut self, env_h: RookHandle, sym: &str, val_h: RookHandle) -> RookResult<()> {
        self.op_env_set(env_h, sym, val_h)
    }

    /// Invokes R `closure` or `builtin` `fun_h` with `args` cleanly without C `longjmp`.
    /// # Arguments
    /// * `fun_h` - Callable [`RookHandle`].
    /// * `args` - Positional argument [`RookHandle`] slice.
    /// # Returns
    /// Returned value [`RookHandle`].
    /// # Errors
    /// Returns [`rook_error::RookError`] if `fun_h` is non-callable or R evaluation errors.
    fn call_closure(&mut self, fun_h: RookHandle, args: &[RookHandle]) -> RookResult<RookHandle> {
        self.op_call_closure(fun_h, args)
    }

    /// Reads slot `slot_name` from an `S4` object `s4_h`.
    /// # Arguments
    /// * `s4_h` - Target `S4` [`RookHandle`].
    /// * `slot_name` - Slot name.
    /// # Returns
    /// Slot value [`RookHandle`].
    /// # Errors
    /// Returns [`rook_error::RookError`] if `s4_h` is not `S4` or lacks `slot_name`.
    fn s4_get_slot(&mut self, s4_h: RookHandle, slot_name: &str) -> RookResult<RookHandle> {
        let RVal::S4(sb) = self.arena.get(s4_h)? else {
            return Err(rt_err("expected S4 object in rook_ffi_s4_get_slot"));
        };
        let Some(val) = sb.slots.get(slot_name).cloned() else {
            return Err(rt_err(format!(
                "no slot of name \"{slot_name}\" for this object of class \"{}\"",
                sb.class_name
            )));
        };
        Ok(if matches!(val, RVal::Null) {
            RookHandle::NULL
        } else {
            self.arena.insert(val)
        })
    }

    /// Replaces slot `slot_name` on `S4` object `s4_h` with `val_h` (COW-safe).
    /// # Arguments
    /// * `s4_h` - Target `S4` [`RookHandle`].
    /// * `slot_name` - Slot name.
    /// * `val_h` - Replacement slot [`RookHandle`].
    /// # Returns
    /// `Ok(())` on success.
    /// # Errors
    /// Returns [`rook_error::RookError`] if `s4_h` is not `S4` or lacks `slot_name`.
    fn s4_set_slot(
        &mut self,
        s4_h: RookHandle,
        slot_name: &str,
        val_h: RookHandle,
    ) -> RookResult<()> {
        self.op_s4_set_slot(s4_h, slot_name, val_h)
    }

    /// Allocates an `ExternalPtr` with optional deterministic C `finalizer`.
    /// # Arguments
    /// * `addr` - Opaque C pointer (`*mut c_void`).
    /// * `tag_h` - Optional R tag handle.
    /// * `prot_h` - Optional R protected handle.
    /// * `finalizer` - Optional C finalizer callback.
    /// # Returns
    /// `ExternalPtr` [`RookHandle`].
    /// # Errors
    /// Returns [`rook_error::RookError`] if `tag_h` or `prot_h` is stale.
    fn make_extptr(
        &mut self,
        addr: *mut c_void,
        tag_h: RookHandle,
        prot_h: RookHandle,
        finalizer: Option<RookExtPtrFinalizerFn>,
    ) -> RookResult<RookHandle> {
        self.op_make_extptr(addr, tag_h, prot_h, finalizer)
    }

    /// Returns the raw `*mut c_void` stored inside `ext_h`.
    /// # Arguments
    /// * `ext_h` - Target `ExternalPtr` [`RookHandle`].
    /// # Returns
    /// Stored `*mut c_void`.
    /// # Errors
    /// Returns [`rook_error::RookError`] if `ext_h` is invalid or not an `ExternalPtr`.
    fn extptr_addr(&self, ext_h: RookHandle) -> RookResult<*mut c_void> {
        let Some(id) = extract_extptr_id(self.arena.get(ext_h)?) else {
            return Err(rt_err("expected externalptr in rook_ffi_extptr_addr"));
        };
        let addr = self
            .vm
            .ffi_extptrs
            .get(id)
            .map_or(0, |obj| obj.state.borrow().addr);
        Ok(core::ptr::with_exposed_provenance_mut::<c_void>(addr))
    }

    /// Runs `ext_h`'s C finalizer (if not yet invoked) and sets its pointer to `null_mut()`.
    /// # Arguments
    /// * `ext_h` - Target `ExternalPtr` [`RookHandle`].
    /// # Returns
    /// `Ok(())` on success.
    /// # Errors
    /// Returns [`rook_error::RookError`] if `ext_h` is invalid or not an `ExternalPtr`.
    fn extptr_clear(&mut self, ext_h: RookHandle) -> RookResult<()> {
        let Some(id) = extract_extptr_id(self.arena.get(ext_h)?) else {
            return Err(rt_err("expected externalptr in rook_ffi_extptr_clear"));
        };
        if let Some(obj) = self.vm.ffi_extptrs.get(id) {
            let mut st = obj.state.borrow_mut();
            st.run_finalizer_once();
            st.addr = 0;
        }
        Ok(())
    }

    /// Returns the `tag` object handle attached to `ext_h`.
    /// # Arguments
    /// * `ext_h` - Target `ExternalPtr` [`RookHandle`].
    /// # Returns
    /// Tag [`RookHandle`].
    /// # Errors
    /// Returns [`rook_error::RookError`] if `ext_h` is invalid or not an `ExternalPtr`.
    fn extptr_tag(&mut self, ext_h: RookHandle) -> RookResult<RookHandle> {
        let Some(id) = extract_extptr_id(self.arena.get(ext_h)?) else {
            return Err(rt_err("expected externalptr in rook_ffi_extptr_tag"));
        };
        let tag = self
            .vm
            .ffi_extptrs
            .get(id)
            .map_or(RVal::Null, |obj| obj.state.borrow().tag.clone());
        Ok(if matches!(tag, RVal::Null) {
            RookHandle::NULL
        } else {
            self.arena.insert(tag)
        })
    }

    /// Returns the `protected` object handle attached to `ext_h`.
    /// # Arguments
    /// * `ext_h` - Target `ExternalPtr` [`RookHandle`].
    /// # Returns
    /// Protected [`RookHandle`].
    /// # Errors
    /// Returns [`rook_error::RookError`] if `ext_h` is invalid or not an `ExternalPtr`.
    fn extptr_prot(&mut self, ext_h: RookHandle) -> RookResult<RookHandle> {
        let Some(id) = extract_extptr_id(self.arena.get(ext_h)?) else {
            return Err(rt_err("expected externalptr in rook_ffi_extptr_prot"));
        };
        let prot = self
            .vm
            .ffi_extptrs
            .get(id)
            .map_or(RVal::Null, |obj| obj.state.borrow().prot.clone());
        Ok(if matches!(prot, RVal::Null) {
            RookHandle::NULL
        } else {
            self.arena.insert(prot)
        })
    }

    /// Registers a foreign `C23` `AltRep` class descriptor in `self.vm.altrep_registry`.
    /// # Arguments
    /// * `class_name` - Class name.
    /// * `package_name` - Package name.
    /// * `vtable` - Foreign `C23` callback table.
    /// # Returns
    /// Assigned [`AltRepClassId`].
    /// # Errors
    /// Propagates empty-name errors from [`AltRepRegistry::register_foreign_c_class`].
    fn register_altrep_class(
        &mut self,
        class_name: &str,
        package_name: &str,
        vtable: RookAltRepClassVtable,
    ) -> RookResult<AltRepClassId> {
        self.op_register_altrep_class(class_name, package_name, vtable)
    }

    /// Instantiates a registered foreign `C23` `AltRep` vector handle.
    /// # Arguments
    /// * `class_id` - Registered [`AltRepClassId`].
    /// * `len` - Logical 64-bit element length.
    /// * `state_addr` - Opaque `void*` foreign state address.
    /// * `state_finalizer` - Optional deterministic C finalizer freeing `state_addr`.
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
        self.op_make_altrep(class_id, len, state_addr, state_finalizer)
    }

    /// Queries whether `h` is backed by an unmaterialized [`RVal::AltRep`] or [`RVal::CompactSeq`].
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    /// # Returns
    /// `true` when `h` is an unmaterialized `AltRep` or `CompactSeq`.
    /// # Errors
    /// Propagates stale handle errors.
    fn is_altrep(&self, h: RookHandle) -> RookResult<bool> {
        Ok(matches!(
            self.arena.get(h)?,
            RVal::AltRep(_) | RVal::CompactSeq(..)
        ))
    }

    /// Returns the raw 1-based [`AltRepClassId`] of `h` (`1` for `CompactSeq`, `0` if eager).
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    /// # Returns
    /// Raw 1-based class id (`0` when not `AltRep`).
    /// # Errors
    /// Propagates stale handle errors.
    fn altrep_class_id(&self, h: RookHandle) -> RookResult<u32> {
        Ok(match self.arena.get(h)? {
            RVal::AltRep(ab) => ab.vec.class_id.raw(),
            RVal::CompactSeq(..) => AltRepRegistry::CLASS_COMPACT_ARITH_SEQ,
            RVal::Null
            | RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::Atomic(_)
            | RVal::List(_)
            | RVal::Call(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => 0,
        })
    }

    /// Synchronizes `compat_lgl_views` and normalizes/re-verifies `no_na` on `dirty_dbl_handles`.
    /// # Returns
    /// `Ok(())` on success.
    /// # Errors
    /// Propagates COW synchronization errors.
    fn sync_dirty_buffers(&mut self) -> RookResult<()> {
        self.op_sync_dirty_buffers();
        Ok(())
    }
}
