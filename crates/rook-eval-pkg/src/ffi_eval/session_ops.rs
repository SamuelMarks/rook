// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Scoped `VmFfiSession` storage, zero-copy pin helpers, and COW buffer management.

use super::sexp_marshal::{materialize_slot_in_place, raw_mut_storage_ptr, rval_references_extptr};
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_eval_core::core_types::extract_extptr_id;
use rook_eval_core::value::{AtomicStorage, CompactSeqMode, RVal, VecBox, rt_err};
use rook_eval_core::vm::VarSlot;
use rook_eval_core::vm::Vm;
use rook_rt_core::VecElemKind;
use rook_rt_ffi::{
    FfiHandleArena, RookFfiComplex, RookFfiTypeTag, RookFfiUtf8View, RookHandle, RookPinScope,
    verify_dbl_slice_no_na,
};
use std::rc::Rc;

/// Scoped zero-copy `FfiSessionPort` adapter borrowing `&mut Vm` during a foreign call.
pub struct VmFfiSession<'vm> {
    /// Borrowed active virtual machine.
    pub vm: &'vm mut Vm,
    /// Generational `RookHandle` table and RAII pin-scope stack.
    pub arena: FfiHandleArena<RVal>,
    /// Keepalive pool retaining any shared `Rc<VecBox>` displaced by a COW `rw_*_ptr` clone.
    pub(super) pinned_vecs: Vec<Rc<VecBox>>,
    /// Keepalive pool retaining any `String` displaced by `set_str_elem` during the active call.
    pub(super) pinned_strs: Vec<String>,
    /// Handles whose `double` buffers were exposed via `rw_dbl_ptr` and need `no_na` checks.
    pub(super) dirty_dbl_handles: Vec<RookHandle>,
    /// Staged `int32_t` compatibility buffers created by `compat_lgl_i32_ptr` (`LOGICAL(x)`).
    pub(super) compat_lgl_views: Vec<(RookHandle, Box<[i32]>)>,
    /// External pointer ids created during this session, checked for deterministic finalization.
    pub(super) session_extptrs: Vec<u32>,
}

impl<'vm> VmFfiSession<'vm> {
    /// Constructs a fresh [`VmFfiSession`] borrowing `vm`.
    ///
    /// # Arguments
    /// * `vm` - Active mutable [`Vm`].
    ///
    /// # Returns
    /// Initialized [`VmFfiSession`].
    pub const fn new(vm: &'vm mut Vm) -> Self {
        Self {
            vm,
            arena: FfiHandleArena::new(),
            pinned_vecs: Vec::new(),
            pinned_strs: Vec::new(),
            dirty_dbl_handles: Vec::new(),
            compat_lgl_views: Vec::new(),
            session_extptrs: Vec::new(),
        }
    }

    /// Finalizes session-created external pointers dropped during `scope_pop` or call teardown.
    ///
    /// # Arguments
    /// * `dropped` - Slice of dropped [`RVal`]s.
    /// * `extra_root` - Optional surviving return value root.
    pub fn finalize_dropped_extptrs(&mut self, dropped: &[RVal], extra_root: Option<&RVal>) {
        for dval in dropped {
            if let Some(ext_id) = extract_extptr_id(dval)
                && self.session_extptrs.contains(&ext_id)
                && !self.is_extptr_reachable(ext_id, extra_root)
            {
                self.vm.ffi_extptrs.remove_and_finalize(ext_id);
            }
        }
    }

    /// Checks whether `ext_id` is referenced by `extra_root` or any live `Vm` environment.
    ///
    /// # Arguments
    /// * `ext_id` - Candidate external pointer id.
    /// * `extra_root` - Optional extra surviving root [`RVal`].
    ///
    /// # Returns
    /// `true` if `ext_id` is still reachable.
    fn is_extptr_reachable(&self, ext_id: u32, extra_root: Option<&RVal>) -> bool {
        if extra_root.is_some_and(|r| rval_references_extptr(r, ext_id)) {
            return true;
        }
        for env in &self.vm.envs {
            for slot in env.bindings.values() {
                if let VarSlot::Eager(v) = slot
                    && rval_references_extptr(v, ext_id)
                {
                    return true;
                }
            }
        }
        false
    }

    /// Synchronizes any staged `compat_lgl_views` buffer for `h` into `self.arena`.
    ///
    /// # Arguments
    /// * `h` - Candidate [`RookHandle`].
    pub(super) fn sync_single_compat_lgl(&mut self, h: RookHandle) {
        let maybe_vals: Option<Vec<RLogical>> = self
            .compat_lgl_views
            .iter()
            .find(|(kh, _)| *kh == h)
            .map(|(_, slab)| {
                slab.iter()
                    .map(|&raw| RLogical::from_compat_i32(raw))
                    .collect()
            });
        if let Some(conv) = maybe_vals {
            for (idx, val) in conv.into_iter().enumerate() {
                let _ = self.op_set_lgl_elem(h, idx, val);
            }
        }
    }

    /// Resolves `h` to a cloned [`RVal`] (`RookHandle::NULL` -> [`RVal::Null`]).
    ///
    /// # Arguments
    /// * `h` - Source [`RookHandle`].
    ///
    /// # Returns
    /// Cloned [`RVal`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::FfiStaleOrInvalidHandle`] if non-null `h` is invalid.
    pub(super) fn resolve_val_or_null(&mut self, h: RookHandle) -> RookResult<RVal> {
        if h.is_null() {
            Ok(RVal::Null)
        } else {
            self.sync_single_compat_lgl(h);
            self.arena.get(h).cloned()
        }
    }

    /// Materializes `h` in-place if it is a [`RVal::CompactSeq`] or [`RVal::AltRep`].
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Shared reference to the slot's [`RVal`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] on invalid handle or materialization overflow.
    pub(super) fn ensure_materialized(&mut self, h: RookHandle) -> RookResult<&RVal> {
        Ok(&*materialize_slot_in_place(&mut self.arena, h)?)
    }

    /// Acquires uniquely-owned (`Rc::strong_count == 1`) mutable [`VecBox`] access for `h`.
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Mutable reference to the uniquely-owned [`VecBox`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not an atomic vector.
    pub(super) fn acquire_unique_vecbox(&mut self, h: RookHandle) -> RookResult<&mut VecBox> {
        let RVal::Atomic(rc) = materialize_slot_in_place(&mut self.arena, h)? else {
            return Err(rt_err("FFI handle is not an atomic vector"));
        };
        if Rc::strong_count(rc) > 1 {
            let old_rc = Rc::clone(rc);
            let unique_box = (**rc).clone();
            *rc = Rc::new(unique_box);
            self.vm.cow_copies = self.vm.cow_copies.saturating_add(1);
            self.pinned_vecs.push(old_rc);
        }
        Ok(Rc::make_mut(rc))
    }

    /// Classifies `h` into its [`RookFfiTypeTag`].
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Matching [`RookFfiTypeTag`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::FfiStaleOrInvalidHandle`] if `h` is invalid.
    pub(super) fn op_handle_type(&self, h: RookHandle) -> RookResult<RookFfiTypeTag> {
        Ok(match self.arena.get(h)? {
            RVal::Null => RookFfiTypeTag::Null,
            RVal::ExternalPtr(_) => RookFfiTypeTag::ExternalPtr,
            RVal::Atomic(vb) => match &vb.storage {
                AtomicStorage::Logical(_) => RookFfiTypeTag::Logical,
                AtomicStorage::Integer(_) => RookFfiTypeTag::Integer,
                AtomicStorage::Double(_) => RookFfiTypeTag::Double,
                AtomicStorage::Complex(_) => RookFfiTypeTag::Complex,
                AtomicStorage::Raw(_) => RookFfiTypeTag::Raw,
                AtomicStorage::Character(_) => RookFfiTypeTag::Character,
            },
            RVal::CompactSeq(_, CompactSeqMode::Integer, _) => RookFfiTypeTag::Integer,
            RVal::CompactSeq(_, CompactSeqMode::Double, _) => RookFfiTypeTag::Double,
            RVal::AltRep(ab) => match ab.vec.elem_kind() {
                VecElemKind::Logical => RookFfiTypeTag::Logical,
                VecElemKind::Int => RookFfiTypeTag::Integer,
                VecElemKind::Double => RookFfiTypeTag::Double,
                VecElemKind::Character => RookFfiTypeTag::Character,
                VecElemKind::Complex | VecElemKind::Raw | VecElemKind::List => {
                    RookFfiTypeTag::Other
                }
            },
            RVal::List(_) => RookFfiTypeTag::List,
            RVal::Env(_) => RookFfiTypeTag::Environment,
            RVal::Closure(_) | RVal::Builtin(_) => RookFfiTypeTag::Closure,
            RVal::S4(_) => RookFfiTypeTag::S4,
            RVal::Symbol(_) | RVal::MissingArg => RookFfiTypeTag::Symbol,
            RVal::Call(_) => RookFfiTypeTag::Language,
            RVal::WeakRef(_) => RookFfiTypeTag::Other,
        })
    }

    /// Returns the active `Rc::strong_count` of `h` (`1` when uniquely owned).
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Reference count (`>= 1`).
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::FfiStaleOrInvalidHandle`] if `h` is invalid.
    pub(super) fn op_cow_refcount(&self, h: RookHandle) -> RookResult<u32> {
        let count = match self.arena.get(h)? {
            RVal::Atomic(rc) => Rc::strong_count(rc),
            RVal::AltRep(rc) => Rc::strong_count(rc),
            RVal::List(rc) => Rc::strong_count(rc),
            RVal::Call(rc) => Rc::strong_count(rc),
            RVal::Closure(rc) => Rc::strong_count(rc),
            RVal::S4(rc) => Rc::strong_count(rc),
            RVal::ExternalPtr(rc) => Rc::strong_count(rc),
            RVal::CompactSeq(_, _, rc) => Rc::strong_count(rc),
            RVal::Null
            | RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::Builtin(_)
            | RVal::Env(_)
            | RVal::WeakRef(_) => 1,
        };
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    /// Pops `scope`, escaping `escape` and finalizing unescaped session `ExternalPtr`s.
    ///
    /// # Arguments
    /// * `scope` - Matching [`RookPinScope`].
    /// * `escape` - Optional [`RookHandle`] to preserve.
    ///
    /// # Returns
    /// Surviving [`RookHandle`].
    ///
    /// # Errors
    /// Propagates scope mismatch or invalid handle errors.
    pub(super) fn op_scope_pop(
        &mut self,
        scope: RookPinScope,
        escape: RookHandle,
    ) -> RookResult<RookHandle> {
        let (survived, dropped) = self.arena.scope_pop(scope, escape)?;
        let extra = (!survived.is_null())
            .then(|| self.arena.get(survived).ok().cloned())
            .flatten();
        self.finalize_dropped_extptrs(&dropped, extra.as_ref());
        Ok(survived)
    }

    /// Deep-clones `h` into a fresh single-owner (`Rc::strong_count == 1`) handle.
    ///
    /// # Arguments
    /// * `h` - Source [`RookHandle`].
    ///
    /// # Returns
    /// Fresh single-owner [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid.
    pub(super) fn op_clone_value(&mut self, h: RookHandle) -> RookResult<RookHandle> {
        if h.is_null() {
            return Ok(RookHandle::NULL);
        }
        let cloned = match self.arena.get(h)? {
            RVal::Atomic(vb) => RVal::Atomic(Rc::new((**vb).clone())),
            RVal::AltRep(ab) => RVal::AltRep(Rc::new((**ab).clone())),
            RVal::List(lb) => RVal::List(Rc::new((**lb).clone())),
            RVal::Call(lc) => RVal::Call(Rc::new((**lc).clone())),
            RVal::S4(sb) => RVal::S4(Rc::new((**sb).clone())),
            RVal::ExternalPtr(ep) => RVal::ExternalPtr(Rc::new((**ep).clone())),
            RVal::CompactSeq(seq, mode, attrs) => {
                RVal::CompactSeq(*seq, *mode, Rc::new((**attrs).clone()))
            }
            other @ (RVal::Null
            | RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::Env(_)
            | RVal::WeakRef(_)) => other.clone(),
        };
        Ok(self.arena.insert(cloned))
    }

    /// Returns a writable `*mut f64` (`0` COW copies when `Rc::strong_count == 1`).
    ///
    /// # Arguments
    /// * `h` - Target `double` [`RookHandle`].
    ///
    /// # Returns
    /// Writable `*mut f64` pointer.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `double`.
    pub(super) fn op_rw_dbl_ptr(&mut self, h: RookHandle) -> RookResult<*mut f64> {
        let vb = self.acquire_unique_vecbox(h)?;
        if !matches!(vb.storage, AtomicStorage::Double(_)) {
            return Err(rt_err("expected double vector in rook_ffi_rw_dbl_ptr"));
        }
        vb.all_finite_or_no_na = false;
        let ptr = raw_mut_storage_ptr(&mut vb.storage).cast::<f64>();
        if !self.dirty_dbl_handles.contains(&h) {
            self.dirty_dbl_handles.push(h);
        }
        Ok(ptr)
    }

    /// Returns a writable `*mut i32` (`0` COW copies when `Rc::strong_count == 1`).
    ///
    /// # Arguments
    /// * `h` - Target `integer` [`RookHandle`].
    ///
    /// # Returns
    /// Writable `*mut i32` pointer.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `integer`.
    pub(super) fn op_rw_int_ptr(&mut self, h: RookHandle) -> RookResult<*mut i32> {
        let vb = self.acquire_unique_vecbox(h)?;
        if !matches!(vb.storage, AtomicStorage::Integer(_)) {
            return Err(rt_err("expected integer vector in rook_ffi_rw_int_ptr"));
        }
        let ptr = raw_mut_storage_ptr(&mut vb.storage).cast::<i32>();
        if !self.dirty_dbl_handles.contains(&h) {
            self.dirty_dbl_handles.push(h);
        }
        Ok(ptr)
    }

    /// Stages or reuses an `int32_t*` (`0 / 1 / INT32_MIN`) compatibility logical buffer for `h`.
    ///
    /// # Arguments
    /// * `h` - Target `logical` [`RookHandle`].
    ///
    /// # Returns
    /// Writable `*mut i32` pointer.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid or not `logical`.
    pub(super) fn op_compat_lgl_i32_ptr(&mut self, h: RookHandle) -> RookResult<*mut i32> {
        let val = self.arena.get(h)?;
        let staged_opt: Option<Box<[i32]>> = if let RVal::Atomic(vb) = val
            && let AtomicStorage::Logical(ls) = &vb.storage
        {
            Some(
                ls.iter()
                    .map(|l| l.to_compat_i32())
                    .collect::<Vec<i32>>()
                    .into_boxed_slice(),
            )
        } else {
            None
        };
        let Some(mut staged) = staged_opt else {
            return Err(rt_err(
                "expected logical vector in rook_ffi_compat_lgl_i32_ptr",
            ));
        };
        if let Some((_, existing)) = self.compat_lgl_views.iter_mut().find(|(kh, _)| *kh == h) {
            return Ok(existing.as_mut_ptr());
        }
        let ptr = staged.as_mut_ptr();
        self.compat_lgl_views.push((h, staged));
        Ok(ptr)
    }

    /// Allocates a uniquely-owned zero-filled `double` vector directly in `self.arena`.
    ///
    /// # Arguments
    /// * `len` - Validated element count.
    ///
    /// # Returns
    /// `(RookHandle, *mut f64)`.
    pub(super) fn op_new_dbl(&mut self, len: usize) -> (RookHandle, *mut f64) {
        let mut vec = vec![RDouble::ZERO; len];
        let ptr = vec.as_mut_ptr().cast::<f64>();
        let h = self.arena.insert(RVal::dbl_vec_with_no_na(vec, false));
        self.dirty_dbl_handles.push(h);
        (h, ptr)
    }

    /// Allocates a uniquely-owned zero-filled `integer` vector directly in `self.arena`.
    ///
    /// # Arguments
    /// * `len` - Validated element count.
    ///
    /// # Returns
    /// `(RookHandle, *mut i32)`.
    pub(super) fn op_new_int(&mut self, len: usize) -> (RookHandle, *mut i32) {
        let mut vec = vec![RInteger::ZERO; len];
        let ptr = vec.as_mut_ptr().cast::<i32>();
        let h = self.arena.insert(RVal::int_vec(vec));
        (h, ptr)
    }

    /// Allocates a uniquely-owned zero-filled `raw` vector directly in `self.arena`.
    ///
    /// # Arguments
    /// * `len` - Validated byte count.
    ///
    /// # Returns
    /// `(RookHandle, *mut u8)`.
    pub(super) fn op_new_raw(&mut self, len: usize) -> (RookHandle, *mut u8) {
        let mut vec = vec![0_u8; len];
        let ptr = vec.as_mut_ptr();
        let h = self.arena.insert(RVal::raw_vec(vec));
        (h, ptr)
    }

    /// Allocates a uniquely-owned zero-filled `complex` vector directly in `self.arena`.
    ///
    /// # Arguments
    /// * `len` - Validated element count.
    ///
    /// # Returns
    /// `(RookHandle, *mut RookFfiComplex)`.
    pub(super) fn op_new_cplx(&mut self, len: usize) -> (RookHandle, *mut RookFfiComplex) {
        let mut vec = vec![RComplex::new(RDouble::ZERO, RDouble::ZERO); len];
        let ptr = vec.as_mut_ptr().cast::<RookFfiComplex>();
        let h = self.arena.insert(RVal::cplx_vec(vec));
        (h, ptr)
    }

    /// Writes `val` into `index` (0-based) of `logical` vector `h` (COW-safe).
    ///
    /// # Arguments
    /// * `h` - Target `logical` [`RookHandle`].
    /// * `index` - Zero-based element index.
    /// * `val` - Validated [`RLogical`] value.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] on invalid handle, non-logical type, or bounds error.
    pub(super) fn op_set_lgl_elem(
        &mut self,
        h: RookHandle,
        index: usize,
        val: RLogical,
    ) -> RookResult<()> {
        let vb = self.acquire_unique_vecbox(h)?;
        let AtomicStorage::Logical(ls) = &mut vb.storage else {
            return Err(rt_err("expected logical vector in rook_ffi_set_lgl_elem"));
        };
        let Some(slot) = ls.get_mut(index) else {
            return Err(rt_err("logical element index out of bounds"));
        };
        *slot = val;
        Ok(())
    }

    /// Returns a zero-copy [`RookFfiUtf8View`] borrowing `AtomicStorage::Character[index]`.
    ///
    /// # Arguments
    /// * `h` - Target `character` [`RookHandle`].
    /// * `index` - Zero-based element index.
    ///
    /// # Returns
    /// [`RookFfiUtf8View`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] on invalid handle, non-character type, or bounds error.
    pub(super) fn op_str_utf8_view(
        &self,
        h: RookHandle,
        index: usize,
    ) -> RookResult<RookFfiUtf8View> {
        let RVal::Atomic(vb) = self.arena.get(h)? else {
            return Err(rt_err(
                "expected character vector in rook_ffi_str_utf8_view",
            ));
        };
        let AtomicStorage::Character(cs) = &vb.storage else {
            return Err(rt_err(
                "expected character vector in rook_ffi_str_utf8_view",
            ));
        };
        let Some(elem) = cs.get(index) else {
            return Err(rt_err("character index out of bounds"));
        };
        Ok(elem.as_ref().map_or(
            RookFfiUtf8View {
                ptr: core::ptr::null(),
                len: 0,
                is_na: true,
            },
            |s| RookFfiUtf8View {
                ptr: if s.is_empty() {
                    core::ptr::null()
                } else {
                    s.as_ptr()
                },
                len: s.len(),
                is_na: false,
            },
        ))
    }

    /// Sets `character` vector `h` element `index` (0-based) to `text`, retiring displaced strings.
    ///
    /// # Arguments
    /// * `h` - Target `character` [`RookHandle`].
    /// * `index` - Zero-based element index.
    /// * `text` - Optional replacement string (`None` = `NA_character_`).
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] on invalid handle, non-character type, or bounds error.
    pub(super) fn op_set_str_elem(
        &mut self,
        h: RookHandle,
        index: usize,
        text: Option<&str>,
    ) -> RookResult<()> {
        let owned = text.map(str::to_owned);
        let retired: Option<String> = {
            let vb = self.acquire_unique_vecbox(h)?;
            let AtomicStorage::Character(cs) = &mut vb.storage else {
                return Err(rt_err("expected character vector in rook_ffi_set_str_elem"));
            };
            let Some(slot) = cs.get_mut(index) else {
                return Err(rt_err("character index out of bounds"));
            };
            core::mem::replace(slot, owned)
        };
        if let Some(prev) = retired {
            self.pinned_strs.push(prev);
        }
        Ok(())
    }

    /// Reads attribute `attr_name` (`"names"`, `"dim"`, `"class"`, or custom) from `h`.
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    /// * `attr_name` - Attribute key.
    ///
    /// # Returns
    /// Attribute value [`RookHandle`] (`RookHandle::NULL` if absent).
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `h` is invalid.
    pub(super) fn op_get_attr(&mut self, h: RookHandle, attr_name: &str) -> RookResult<RookHandle> {
        let val = self.arena.get(h)?;
        let Some(attrs) = val.attrs() else {
            return Ok(RookHandle::NULL);
        };
        let found: Option<RVal> = match attr_name {
            "names" => attrs.names.clone().map(RVal::chr_vec),
            "dim" => attrs.dim.as_ref().map(|ds| {
                RVal::int_vec(
                    ds.iter()
                        .map(|&d| {
                            RInteger::from_finite_i32(i32::try_from(d).unwrap_or(i32::MAX))
                                .unwrap_or(RInteger::ZERO)
                        })
                        .collect(),
                )
            }),
            "class" => attrs
                .class
                .as_ref()
                .map(|cs| RVal::chr_vec(cs.iter().cloned().map(Some).collect())),
            other => attrs.custom.get(other).cloned(),
        };
        Ok(match found {
            None | Some(RVal::Null) => RookHandle::NULL,
            Some(v) => self.arena.insert(v),
        })
    }

    /// Synchronizes `compat_lgl_views` and normalizes/re-verifies `no_na` on `dirty_dbl_handles`.
    pub(super) fn op_sync_dirty_buffers(&mut self) {
        let views = core::mem::take(&mut self.compat_lgl_views);
        for (h, slab) in views {
            for (idx, &raw) in slab.iter().enumerate() {
                let _ = self.op_set_lgl_elem(h, idx, RLogical::from_compat_i32(raw));
            }
        }
        let dirty = core::mem::take(&mut self.dirty_dbl_handles);
        for h in dirty {
            if let Ok(RVal::Atomic(rc)) = self.arena.get_mut(h)
                && Rc::strong_count(rc) == 1
                && let AtomicStorage::Double(ds) = &mut Rc::make_mut(rc).storage
            {
                for d in ds.iter_mut() {
                    *d = RDouble::from_raw_bits_normalized(d.to_bits());
                }
                let no_na = verify_dbl_slice_no_na(ds);
                Rc::make_mut(rc).all_finite_or_no_na = no_na;
            }
        }
    }
}
