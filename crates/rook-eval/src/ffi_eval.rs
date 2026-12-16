// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Zero-copy `RookHandle` evaluator bridge (`rook-eval::ffi_eval`).
//!
//! Powers `.Call`, `.External`, `.RookCall`, and `ExternalPtr` directly over `&mut Vm` and [`crate::value::RVal`]:
//! - Read-only pointers (`rook_ffi_ro_*_ptr`) borrow `VecBox::storage` directly with **zero allocation
//!   and zero copying**.
//! - Mutable pointers (`rook_ffi_rw_*_ptr`) inspect `Rc::strong_count`: single-owner buffers (`== 1`)
//!   mutate in place (`0` COW copies) and re-verify `all_finite_or_no_na` via SIMD-vectorizable chunk
//!   scans, while shared buffers (`> 1`) perform a single Copy-On-Modify clone automatically.
//! - Supports `list`, `character` UTF-8 views, `names`/`dim`/`class`/`attr`, `environment`, structured
//!   `longjmp`-free R `closure` callbacks, `S4` slots, and deterministic `ExternalPtr` C finalizers.

use crate::coerce::{to_chr_vec, to_int_vec};
use crate::value::{
    AltRepBox, AtomicStorage, CompactSeqMode, EvalFlow, EvalOutput, ExtPtrBox, FlowResult, ListBox,
    RAttrs, RVal, S4Box, VecBox, materialize_compact_storage, rt_err,
};
use crate::vm::{VarSlot, Vm};
use core::cell::RefCell;
use core::ffi::c_void;
use rook_core::{AltRepClassId, InternedStr, RComplex, RDouble, RInteger, RLogical, RRaw};
use rook_error::{RookError, RookResult};
use rook_rt::{
    DecodedSexp, FfiHandleArena, FfiSessionPort, ForeignCallable, ForeignCallableTarget,
    ForeignRoutineAbi, RookAltRepClassVtable, RookExtPtrFinalizerFn, RookFfiComplex,
    RookFfiContext, RookFfiTypeTag, RookFfiUtf8View, RookHandle, RookHandleKernelFn, RookPinScope,
    Sexp, VecData, VecElemKind, invoke_handle_kernel, verify_dbl_slice_no_na,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Internal custom attribute key tagging an S3 `"externalptr"` [`RVal`] with its [`FfiExtPtrTable`] id.
pub const EXTPTR_ATTR_KEY: &str = "__rook_extptr_id";

/// Interior mutable state of a foreign C `ExternalPtr` handle.
#[derive(Clone)]
pub struct FfiExtPtrState {
    /// Raw opaque foreign pointer address (`0` when null or cleared).
    pub addr: usize,
    /// Associated R `tag` object.
    pub tag: RVal,
    /// Associated R `protected` object kept alive alongside this external pointer.
    pub prot: RVal,
    /// Optional deterministic C finalizer callback.
    pub finalizer: Option<RookExtPtrFinalizerFn>,
    /// `true` once `finalizer` has been invoked (preventing double-finalization).
    pub finalized: bool,
}

impl core::fmt::Debug for FfiExtPtrState {
    /// Formats [`FfiExtPtrState`] without raw function addresses.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `core::fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("FfiExtPtrState")
            .field("addr", &self.addr)
            .field("has_finalizer", &self.finalizer.is_some())
            .field("finalized", &self.finalized)
            .finish_non_exhaustive()
    }
}

impl FfiExtPtrState {
    /// Invokes the C finalizer at most once if `self.finalizer` is `Some` and `!self.finalized`.
    pub fn run_finalizer_once(&mut self) {
        if !self.finalized {
            self.finalized = true;
            if let Some(fin) = self.finalizer.take() {
                let raw = core::ptr::with_exposed_provenance_mut::<c_void>(self.addr);
                // SAFETY: `fin` was registered by the foreign extension for `raw` and runs at most once.
                unsafe { fin(raw) };
            }
        }
    }
}

/// Reference-counted external pointer record invoking its C finalizer deterministically on drop.
#[derive(Debug)]
pub struct FfiExtPtrObj {
    /// One-based session external pointer identifier.
    pub id: u32,
    /// Mutable pointer, tag, protected value, and finalizer state.
    pub state: RefCell<FfiExtPtrState>,
}

impl Drop for FfiExtPtrObj {
    /// Runs any pending C finalizer deterministically when the last reference drops.
    fn drop(&mut self) {
        self.state.get_mut().run_finalizer_once();
    }
}

/// Session registry owning live [`FfiExtPtrObj`] instances and executing deterministic C finalizers.
#[derive(Debug, Default, Clone)]
pub struct FfiExtPtrTable {
    /// Live `id -> Rc<FfiExtPtrObj>` entries.
    entries: BTreeMap<u32, Rc<FfiExtPtrObj>>,
    /// Previously allocated 1-based id (`0` before first allocation).
    last_id: u32,
}

impl FfiExtPtrTable {
    /// Constructs an empty [`FfiExtPtrTable`].
    ///
    /// # Returns
    /// Initialized [`FfiExtPtrTable`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            last_id: 0,
        }
    }

    /// Allocates a new `ExternalPtr` entry and returns its S3 `"externalptr"` [`RVal`] and `u32` id.
    ///
    /// # Arguments
    /// * `addr` - Raw opaque pointer address.
    /// * `tag` - R `tag` value.
    /// * `prot` - R `protected` value.
    /// * `finalizer` - Optional C finalizer callback.
    ///
    /// # Returns
    /// `(extptr_id, extptr_rval)`.
    pub fn alloc_extptr(
        &mut self,
        addr: usize,
        tag: RVal,
        prot: RVal,
        finalizer: Option<RookExtPtrFinalizerFn>,
    ) -> (u32, RVal) {
        let id = self.last_id.saturating_add(1);
        self.last_id = id;
        let obj = Rc::new(FfiExtPtrObj {
            id,
            state: RefCell::new(FfiExtPtrState {
                addr,
                tag,
                prot,
                finalizer,
                finalized: false,
            }),
        });
        self.entries.insert(id, obj.clone());
        let rval = RVal::ExternalPtr(Rc::new(ExtPtrBox::new(id, obj)));
        (id, rval)
    }

    /// Looks up an [`FfiExtPtrObj`] by its 1-based `id`.
    ///
    /// # Arguments
    /// * `id` - External pointer id.
    ///
    /// # Returns
    /// Optional shared [`Rc<FfiExtPtrObj>`].
    #[must_use]
    pub fn get(&self, id: u32) -> Option<&Rc<FfiExtPtrObj>> {
        self.entries.get(&id)
    }

    /// Retains only external pointer entries whose 1-based id satisfies `keep`, running C finalizers
    /// deterministically on every swept entry.
    ///
    /// # Arguments
    /// * `keep` - Predicate returning `true` for reachable external pointer ids.
    pub fn sweep_unmarked(&mut self, mut keep: impl FnMut(u32) -> bool) {
        let dead_ids: Vec<u32> = self
            .entries
            .keys()
            .copied()
            .filter(|&id| !keep(id))
            .collect();
        for id in dead_ids {
            self.remove_and_finalize(id);
        }
    }

    /// Removes `id` from the table and runs its C finalizer immediately.
    ///
    /// # Arguments
    /// * `id` - External pointer id to finalize and remove.
    pub fn remove_and_finalize(&mut self, id: u32) {
        if let Some(obj) = self.entries.remove(&id) {
            obj.state.borrow_mut().run_finalizer_once();
        }
    }

    /// Detaches `id` from `self.entries` without immediately running its C finalizer so a queued
    /// post-sweep R `reg.finalizer` callback can inspect `obj` before `Drop` runs the C finalizer.
    ///
    /// # Arguments
    /// * `id` - External pointer id to detach.
    ///
    /// # Returns
    /// Detached [`Rc<FfiExtPtrObj>`] if `id` was registered.
    pub fn detach_without_c_finalize(&mut self, id: u32) -> Option<Rc<FfiExtPtrObj>> {
        self.entries.remove(&id)
    }
}

/// Constructs an [`RVal::ExternalPtr`] referencing `id` in [`FfiExtPtrTable`].
///
/// # Arguments
/// * `id` - One-based external pointer id.
///
/// # Returns
/// [`RVal::ExternalPtr`].
#[must_use]
pub fn make_extptr_rval(id: u32) -> RVal {
    RVal::ExternalPtr(Rc::new(ExtPtrBox::dangling(id)))
}

/// Extracts the 1-based [`FfiExtPtrTable`] identifier from `val` if `val` is an `ExternalPtr`
/// (supporting both first-class [`RVal::ExternalPtr`] and legacy [`EXTPTR_ATTR_KEY`] objects).
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// `Some(id)` when `val` is an external pointer, else `None`.
#[must_use]
pub fn extract_extptr_id(val: &RVal) -> Option<u32> {
    if let RVal::ExternalPtr(ep) = val {
        return Some(ep.id);
    }
    let id_val = val.attrs()?.custom.get(EXTPTR_ATTR_KEY)?;
    let RVal::Atomic(vb) = id_val else {
        return None;
    };
    let AtomicStorage::Integer(is) = &vb.storage else {
        return None;
    };
    let raw = is.first()?.to_finite_i32()?;
    u32::try_from(raw).ok().filter(|&v| v > 0)
}

/// Checks recursively whether `val` contains a reference to external pointer `target_id`.
///
/// # Arguments
/// * `val` - Value graph root to inspect.
/// * `target_id` - Target external pointer id.
///
/// # Returns
/// `true` if `target_id` is reachable inside `val`.
fn rval_references_extptr(val: &RVal, target_id: u32) -> bool {
    if extract_extptr_id(val) == Some(target_id) {
        return true;
    }
    if let Some(attrs) = val.attrs() {
        for v in attrs.custom.values() {
            if rval_references_extptr(v, target_id) {
                return true;
            }
        }
    }
    match val {
        RVal::List(lb) => lb
            .elems
            .iter()
            .any(|e| rval_references_extptr(e, target_id)),
        RVal::S4(sb) => sb
            .slots
            .values()
            .any(|e| rval_references_extptr(e, target_id)),
        RVal::ExternalPtr(ep) => ep.obj.as_ref().is_some_and(|o| {
            let st = o.state.borrow();
            rval_references_extptr(&st.tag, target_id)
                || rval_references_extptr(&st.prot, target_id)
        }),
        RVal::Null
        | RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::WeakRef(_) => false,
    }
}

/// Scoped zero-copy [`FfiSessionPort`] adapter borrowing `&mut Vm` for the duration of a foreign call.
pub struct VmFfiSession<'vm> {
    /// Borrowed active virtual machine.
    pub vm: &'vm mut Vm,
    /// Generational `RookHandle` table and RAII pin-scope stack.
    pub arena: FfiHandleArena<RVal>,
    /// Keepalive pool retaining any shared `Rc<VecBox>` displaced by a COW `rw_*_ptr` clone.
    pinned_vecs: Vec<Rc<VecBox>>,
    /// Keepalive pool retaining any `String` displaced by `set_str_elem` during the active call.
    pinned_strs: Vec<String>,
    /// Handles whose `double` buffers were exposed via `rw_dbl_ptr` and need `no_na` re-verification.
    dirty_dbl_handles: Vec<RookHandle>,
    /// Staged `int32_t` compatibility buffers created by `compat_lgl_i32_ptr` (`LOGICAL(x)`).
    compat_lgl_views: Vec<(RookHandle, Box<[i32]>)>,
    /// External pointer ids created during this FFI session, checked for deterministic scope finalization.
    session_extptrs: Vec<u32>,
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

    /// Synchronizes any staged `compat_lgl_views` buffer for `h` into `self.arena` while keeping the slab live.
    ///
    /// # Arguments
    /// * `h` - Candidate [`RookHandle`].
    fn sync_single_compat_lgl(&mut self, h: RookHandle) {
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
                let _ = self.set_lgl_elem(h, idx, val);
            }
        }
    }

    /// Resolves `h` to a cloned [`RVal`] (`RookHandle::NULL` -> [`RVal::Null`]), flushing any staged logical view first.
    ///
    /// # Arguments
    /// * `h` - Source [`RookHandle`].
    ///
    /// # Returns
    /// Cloned [`RVal`].
    ///
    /// # Errors
    /// Returns [`RookError::FfiStaleOrInvalidHandle`] if non-null `h` is invalid.
    fn resolve_val_or_null(&mut self, h: RookHandle) -> RookResult<RVal> {
        if h.is_null() {
            Ok(RVal::Null)
        } else {
            self.sync_single_compat_lgl(h);
            self.arena.get(h).cloned()
        }
    }

    /// Materializes `h` in-place if it is a [`RVal::CompactSeq`] so read-only pointer calls
    /// return a stable heap slice pointer.
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Shared reference to the slot's [`RVal`].
    ///
    /// # Errors
    /// Returns [`RookError`] on invalid handle or materialization overflow.
    /// Materializes `h` in-place if it is a [`RVal::CompactSeq`] so read-only pointer calls
    /// return a stable heap slice pointer.
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Shared reference to the slot's [`RVal`].
    ///
    /// # Errors
    /// Returns [`RookError`] on invalid handle or materialization overflow.
    fn ensure_materialized(&mut self, h: RookHandle) -> RookResult<&RVal> {
        Ok(&*materialize_slot_in_place(&mut self.arena, h)?)
    }

    /// Acquires uniquely-owned (`Rc::strong_count == 1`) mutable [`VecBox`] access for `h`,
    /// preserving any displaced shared [`Rc<VecBox>`] in `self.pinned_vecs` and updating `vm.cow_copies`.
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Mutable reference to the uniquely-owned [`VecBox`].
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or not an atomic vector.
    fn acquire_unique_vecbox(&mut self, h: RookHandle) -> RookResult<&mut VecBox> {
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

    /// Checks whether `ext_id` is referenced by any live handle in `self.arena`, any `Vm` environment,
    /// or another live external pointer's `tag`/`prot`.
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

    /// Finalizes any session-created external pointers dropped during `scope_pop` or call teardown
    /// that are unreachable from surviving handles and `Vm` environments.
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
}

/// Materializes `h` in `arena` if `h` is a [`RVal::CompactSeq`], returning `&mut RVal`.
///
/// # Arguments
/// * `arena` - Active [`FfiHandleArena`].
/// * `h` - Target [`RookHandle`].
///
/// # Returns
/// Mutable reference to the materialized slot value.
///
/// # Errors
/// Returns [`RookError`] if `h` is invalid or compact sequence materialization overflows.
fn materialize_slot_in_place(
    arena: &mut FfiHandleArena<RVal>,
    h: RookHandle,
) -> RookResult<&mut RVal> {
    let slot = arena.get_mut(h)?;
    if let RVal::CompactSeq(seq, mode, attrs) = slot {
        let storage = materialize_compact_storage(seq, *mode)?;
        let cloned_attrs = (**attrs).clone();
        *slot = RVal::Atomic(Rc::new(VecBox::with_no_na(storage, cloned_attrs, true)));
    } else if let RVal::AltRep(ab) = slot {
        let storage = ab.materialize_storage()?;
        let no_na = ab.vec.backing.is_known_no_na();
        let cloned_attrs = ab.attrs.clone();
        *slot = RVal::Atomic(Rc::new(VecBox::with_no_na(storage, cloned_attrs, no_na)));
    }
    Ok(slot)
}

/// Converts an internal [`EvalFlow`] termination into a [`RookError`] across the C FFI boundary.
///
/// # Arguments
/// * `flow` - Evaluator control-flow termination.
///
/// # Returns
/// [`RookError`] representing either the underlying error or a non-local transfer rejection.
#[must_use]
pub fn eval_flow_to_rook_error(flow: EvalFlow) -> RookError {
    match flow {
        EvalFlow::Error(e) => e,
        EvalFlow::Return(_)
        | EvalFlow::TailCall(_)
        | EvalFlow::Break
        | EvalFlow::Next
        | EvalFlow::ExitingCatch { .. }
        | EvalFlow::RestartJump { .. }
        | EvalFlow::AbortToTopLevel => {
            rt_err("non-local control transfer cannot cross C FFI boundary")
        }
    }
}

impl FfiSessionPort for VmFfiSession<'_> {
    /// Checks whether `h` resolves to a live slot in `self.arena`.
    ///
    /// # Arguments
    /// * `h` - Candidate [`RookHandle`].
    ///
    /// # Returns
    /// `true` when `h` is non-null and live.
    fn handle_is_valid(&self, h: RookHandle) -> bool {
        self.arena.contains(h)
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
    /// Returns [`RookError::FfiStaleOrInvalidHandle`] if `h` is invalid.
    fn handle_type(&self, h: RookHandle) -> RookResult<RookFfiTypeTag> {
        let val = self.arena.get(h)?;
        Ok(match val {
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

    /// Returns the logical element count of `h`.
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Logical element length.
    ///
    /// # Errors
    /// Returns [`RookError::FfiStaleOrInvalidHandle`] if `h` is invalid.
    fn handle_len(&self, h: RookHandle) -> RookResult<u64> {
        let val = self.arena.get(h)?;
        Ok(val.r_len_u64())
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
    /// Returns [`RookError::FfiStaleOrInvalidHandle`] if `h` is invalid.
    fn cow_refcount(&self, h: RookHandle) -> RookResult<u32> {
        let val = self.arena.get(h)?;
        let count = match val {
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

    /// Queries whether `h` is a `double` vector proven free of `NA_real_`.
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// `true` iff `h.is_no_na_dbl()`.
    ///
    /// # Errors
    /// Returns [`RookError::FfiStaleOrInvalidHandle`] if `h` is invalid.
    fn is_no_na_dbl(&self, h: RookHandle) -> RookResult<bool> {
        Ok(self.arena.get(h)?.is_no_na_dbl())
    }

    /// Pushes a nested RAII pin scope.
    ///
    /// # Returns
    /// New [`RookPinScope`].
    fn scope_push(&mut self) -> RookPinScope {
        self.arena.scope_push()
    }

    /// Pops `scope`, escaping `escape` and deterministically finalizing any unescaped ephemeral `ExternalPtr`s.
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
    fn scope_pop(&mut self, scope: RookPinScope, escape: RookHandle) -> RookResult<RookHandle> {
        let (survived, dropped) = self.arena.scope_pop(scope, escape)?;
        let extra = if survived.is_null() {
            None
        } else {
            self.arena.get(survived).ok().cloned()
        };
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
    /// Returns [`RookError`] if `h` is invalid.
    fn clone_value(&mut self, h: RookHandle) -> RookResult<RookHandle> {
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

    /// Borrows a zero-copy `*const f64` directly from `AtomicStorage::Double` or `ReadOnlySliceViewAltRep`.
    ///
    /// # Arguments
    /// * `h` - Target `double` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*const f64` pointer.
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or not `double`.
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

    /// Borrows a zero-copy `*const i32` directly from `AtomicStorage::Integer` or `ReadOnlySliceViewAltRep`.
    ///
    /// # Arguments
    /// * `h` - Target `integer` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*const i32` pointer.
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or not `integer`.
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
    ///
    /// # Arguments
    /// * `h` - Target `logical` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*const u8` pointer.
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or not `logical`.
    fn ro_lgl_ptr(&mut self, h: RookHandle) -> RookResult<*const u8> {
        if let RVal::Atomic(vb) = self.arena.get(h)?
            && let AtomicStorage::Logical(ls) = &vb.storage
        {
            return Ok(ls.as_ptr().cast::<u8>());
        }
        Err(rt_err("expected logical vector in rook_ffi_ro_lgl_ptr"))
    }

    /// Borrows a zero-copy `*const u8` directly from `AtomicStorage::Raw`.
    ///
    /// # Arguments
    /// * `h` - Target `raw` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*const u8` pointer.
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or not `raw`.
    fn ro_raw_ptr(&mut self, h: RookHandle) -> RookResult<*const u8> {
        if let RVal::Atomic(vb) = self.arena.get(h)?
            && let AtomicStorage::Raw(rs) = &vb.storage
        {
            return Ok(rs.as_ptr());
        }
        Err(rt_err("expected raw vector in rook_ffi_ro_raw_ptr"))
    }

    /// Borrows a zero-copy `*const RookFfiComplex` directly from `AtomicStorage::Complex`.
    ///
    /// # Arguments
    /// * `h` - Target `complex` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*const RookFfiComplex` pointer.
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or not `complex`.
    fn ro_cplx_ptr(&mut self, h: RookHandle) -> RookResult<*const RookFfiComplex> {
        if let RVal::Atomic(vb) = self.arena.get(h)?
            && let AtomicStorage::Complex(cs) = &vb.storage
        {
            return Ok(cs.as_ptr().cast::<RookFfiComplex>());
        }
        Err(rt_err("expected complex vector in rook_ffi_ro_cplx_ptr"))
    }

    /// Returns a writable `*mut f64` (`0` COW copies when `Rc::strong_count == 1`), invalidating
    /// `all_finite_or_no_na` and scheduling NaN normalization + `no_na` re-verification on return.
    ///
    /// # Arguments
    /// * `h` - Target `double` [`RookHandle`].
    ///
    /// # Returns
    /// Writable `*mut f64` pointer.
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or not `double`.
    fn rw_dbl_ptr(&mut self, h: RookHandle) -> RookResult<*mut f64> {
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
    /// Returns [`RookError`] if `h` is invalid or not `integer`.
    fn rw_int_ptr(&mut self, h: RookHandle) -> RookResult<*mut i32> {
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

    /// Returns a writable `*mut u8` (`0` COW copies when `Rc::strong_count == 1`).
    ///
    /// # Arguments
    /// * `h` - Target `raw` [`RookHandle`].
    ///
    /// # Returns
    /// Writable `*mut u8` pointer.
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or not `raw`.
    fn rw_raw_ptr(&mut self, h: RookHandle) -> RookResult<*mut u8> {
        let vb = self.acquire_unique_vecbox(h)?;
        if !matches!(vb.storage, AtomicStorage::Raw(_)) {
            return Err(rt_err("expected raw vector in rook_ffi_rw_raw_ptr"));
        }
        Ok(raw_mut_storage_ptr(&mut vb.storage).cast::<u8>())
    }

    /// Returns a writable `*mut RookFfiComplex` (`0` COW copies when `Rc::strong_count == 1`).
    ///
    /// # Arguments
    /// * `h` - Target `complex` [`RookHandle`].
    ///
    /// # Returns
    /// Writable `*mut RookFfiComplex` pointer.
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or not `complex`.
    fn rw_cplx_ptr(&mut self, h: RookHandle) -> RookResult<*mut RookFfiComplex> {
        let vb = self.acquire_unique_vecbox(h)?;
        if !matches!(vb.storage, AtomicStorage::Complex(_)) {
            return Err(rt_err("expected complex vector in rook_ffi_rw_cplx_ptr"));
        }
        Ok(raw_mut_storage_ptr(&mut vb.storage).cast::<RookFfiComplex>())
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
    /// Returns [`RookError`] if `h` is invalid or not `logical`.
    fn compat_lgl_i32_ptr(&mut self, h: RookHandle) -> RookResult<*mut i32> {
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

    /// Allocates a uniquely-owned zero-filled `double` vector directly in `self.arena` with `0` staging copies.
    ///
    /// # Arguments
    /// * `len` - Validated element count.
    ///
    /// # Returns
    /// `(RookHandle, *mut f64)`.
    fn new_dbl(&mut self, len: usize) -> (RookHandle, *mut f64) {
        let mut vec = vec![RDouble::ZERO; len];
        let ptr = vec.as_mut_ptr().cast::<f64>();
        let h = self.arena.insert(RVal::dbl_vec_with_no_na(vec, false));
        self.dirty_dbl_handles.push(h);
        (h, ptr)
    }

    /// Allocates a uniquely-owned zero-filled `integer` vector directly in `self.arena` with `0` staging copies.
    ///
    /// # Arguments
    /// * `len` - Validated element count.
    ///
    /// # Returns
    /// `(RookHandle, *mut i32)`.
    fn new_int(&mut self, len: usize) -> (RookHandle, *mut i32) {
        let mut vec = vec![RInteger::ZERO; len];
        let ptr = vec.as_mut_ptr().cast::<i32>();
        let h = self.arena.insert(RVal::int_vec(vec));
        (h, ptr)
    }

    /// Allocates a uniquely-owned `FALSE`-filled `logical` vector in `self.arena`.
    ///
    /// # Arguments
    /// * `len` - Validated element count.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    fn new_lgl(&mut self, len: usize) -> RookHandle {
        self.arena.insert(RVal::lgl_vec(vec![RLogical::False; len]))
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
    /// Returns [`RookError`] on invalid handle, non-logical type, or out-of-bounds index.
    fn set_lgl_elem(&mut self, h: RookHandle, index: usize, val: RLogical) -> RookResult<()> {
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

    /// Allocates a uniquely-owned zero-filled `raw` vector directly in `self.arena`.
    ///
    /// # Arguments
    /// * `len` - Validated byte count.
    ///
    /// # Returns
    /// `(RookHandle, *mut u8)`.
    fn new_raw(&mut self, len: usize) -> (RookHandle, *mut u8) {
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
    fn new_cplx(&mut self, len: usize) -> (RookHandle, *mut RookFfiComplex) {
        let mut vec = vec![RComplex::new(RDouble::ZERO, RDouble::ZERO); len];
        let ptr = vec.as_mut_ptr().cast::<RookFfiComplex>();
        let h = self.arena.insert(RVal::cplx_vec(vec));
        (h, ptr)
    }

    /// Allocates an empty-string-initialized `character` vector in `self.arena`.
    ///
    /// # Arguments
    /// * `len` - Validated element count.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    fn new_chr(&mut self, len: usize) -> RookHandle {
        self.arena
            .insert(RVal::chr_vec(vec![Some(String::new()); len]))
    }

    /// Allocates a `NULL`-filled generic `list` vector in `self.arena`.
    ///
    /// # Arguments
    /// * `len` - Validated element count.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    fn new_list(&mut self, len: usize) -> RookHandle {
        self.arena
            .insert(RVal::list_with_names(vec![RVal::Null; len], None))
    }

    /// Allocates a 1-element `character` vector (`None` == `NA_character_`).
    ///
    /// # Arguments
    /// * `text` - Optional UTF-8 string slice.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    fn scalar_str(&mut self, text: Option<&str>) -> RookHandle {
        self.arena.insert(RVal::scalar_chr(text.map(str::to_owned)))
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
    /// Returns [`RookError`] on invalid handle, non-character type, or out-of-bounds index.
    fn str_utf8_view(&self, h: RookHandle, index: usize) -> RookResult<RookFfiUtf8View> {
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

    /// Sets `character` vector `h` element `index` (0-based) to `text`, retiring any displaced `String`.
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
    /// Returns [`RookError`] on invalid handle, non-character type, or out-of-bounds index.
    fn set_str_elem(&mut self, h: RookHandle, index: usize, text: Option<&str>) -> RookResult<()> {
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

    /// Reads element `index` (0-based) from `list` `list_h`.
    ///
    /// # Arguments
    /// * `list_h` - Target `list` [`RookHandle`].
    /// * `index` - Zero-based element index.
    ///
    /// # Returns
    /// Element [`RookHandle`] (`RookHandle::NULL` for `RVal::Null`).
    ///
    /// # Errors
    /// Returns [`RookError`] on invalid handle, non-list type, or out-of-bounds index.
    fn list_get(&mut self, list_h: RookHandle, index: usize) -> RookResult<RookHandle> {
        let RVal::List(lb) = self.arena.get(list_h)? else {
            return Err(rt_err("expected list in rook_ffi_list_get"));
        };
        let Some(elem) = lb.elems.get(index).cloned() else {
            return Err(rt_err("list index out of bounds"));
        };
        if matches!(elem, RVal::Null) {
            Ok(RookHandle::NULL)
        } else {
            Ok(self.arena.insert(elem))
        }
    }

    /// Replaces element `index` (0-based) of `list` `list_h` with `elem_h` (COW-safe).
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
    /// Returns [`RookError`] on invalid handle, non-list type, or out-of-bounds index.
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
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    /// * `attr_name` - Attribute key.
    ///
    /// # Returns
    /// Attribute value [`RookHandle`] (`RookHandle::NULL` if absent).
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid.
    fn get_attr(&mut self, h: RookHandle, attr_name: &str) -> RookResult<RookHandle> {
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

    /// Sets or removes (`val_h.is_null()`) attribute `attr_name` on `h` (COW-safe).
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    /// * `attr_name` - Attribute key.
    /// * `val_h` - Attribute value [`RookHandle`] (`RookHandle::NULL` deletes).
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError`] on invalid handle, non-attributable object, or invalid `names`/`dim`/`class`.
    fn set_attr(&mut self, h: RookHandle, attr_name: &str, val_h: RookHandle) -> RookResult<()> {
        let attr_val = self.resolve_val_or_null(val_h)?;
        let slot = self.arena.get_mut(h)?;
        let obj_len = usize::try_from(slot.r_len_u64()).unwrap_or(0);
        let parsed_names = if attr_name == "names" && !matches!(attr_val, RVal::Null) {
            let mut ns = to_chr_vec(&attr_val)?;
            if ns.len() > obj_len {
                return Err(rt_err("'names' attribute must not exceed vector length"));
            }
            ns.resize(obj_len, None);
            Some(ns)
        } else {
            None
        };
        let parsed_dim = if attr_name == "dim" && !matches!(attr_val, RVal::Null) {
            let mut warns = Vec::new();
            let ints = to_int_vec(&attr_val, &mut warns)?;
            if ints.is_empty() {
                return Err(rt_err("'dim' cannot be of length 0"));
            }
            let mut dims = Vec::with_capacity(ints.len());
            let mut prod: usize = 1;
            for iv in ints {
                let raw = iv
                    .to_finite_i32()
                    .filter(|&v| v >= 0)
                    .ok_or_else(|| rt_err("dims cannot contain negative or NA values"))?;
                let d = usize::try_from(raw).unwrap_or(0);
                let Some(next_prod) = prod.checked_mul(d) else {
                    return Err(rt_err("dim product overflow"));
                };
                prod = next_prod;
                dims.push(d);
            }
            if prod != obj_len {
                return Err(rt_err(format!(
                    "dims [product {prod}] do not match the length of object [{obj_len}]"
                )));
            }
            Some(dims)
        } else {
            None
        };
        let parsed_cls = if attr_name == "class" && !matches!(attr_val, RVal::Null) {
            let cs: Vec<String> = to_chr_vec(&attr_val)?.into_iter().flatten().collect();
            if cs.is_empty() { None } else { Some(cs) }
        } else {
            None
        };

        let mut cow_delta: u64 = 0;
        let attrs = slot.attrs_mut(&mut cow_delta)?;
        self.vm.cow_copies = self.vm.cow_copies.saturating_add(cow_delta);
        match attr_name {
            "names" => attrs.names = parsed_names,
            "dim" => {
                attrs.dim = parsed_dim;
                if attrs.dim.is_none() {
                    attrs.dimnames = None;
                }
            }
            "class" => attrs.class = parsed_cls,
            other => {
                if matches!(attr_val, RVal::Null) {
                    let _ = attrs.custom.remove(other);
                } else {
                    attrs.custom.insert(other.to_owned(), attr_val);
                }
            }
        }
        Ok(())
    }

    /// Returns a [`RookHandle`] referencing `.GlobalEnv`.
    ///
    /// # Returns
    /// `.GlobalEnv` [`RookHandle`].
    fn global_env(&mut self) -> RookHandle {
        self.arena.insert(RVal::Env(Vm::GLOBAL_ENV))
    }

    /// Looks up `sym` in environment `env_h` (inheriting when `inherits` is `true`).
    ///
    /// # Arguments
    /// * `env_h` - Environment [`RookHandle`].
    /// * `sym` - Binding symbol name.
    /// * `inherits` - Whether to traverse parent environments.
    ///
    /// # Returns
    /// Bound [`RookHandle`] (`RookHandle::NULL` when bound to `NULL`).
    ///
    /// # Errors
    /// Returns [`RookError`] if `env_h` is not an environment or `sym` is unbound.
    fn env_get(&mut self, env_h: RookHandle, sym: &str, inherits: bool) -> RookResult<RookHandle> {
        let RVal::Env(eid) = *self.arena.get(env_h)? else {
            return Err(rt_err("expected environment handle in rook_ffi_env_get"));
        };
        let val = if inherits {
            self.vm
                .lookup_var(eid, sym, false)
                .map_err(eval_flow_to_rook_error)?
        } else {
            let idx = usize::try_from(eid).unwrap_or(usize::MAX);
            let slot = self
                .vm
                .envs
                .get(idx)
                .and_then(|e| e.bindings.get(sym).cloned())
                .ok_or_else(|| rt_err(format!("object '{sym}' not found in environment")))?;
            match slot {
                VarSlot::Eager(v) => v,
                VarSlot::Promise { pid, .. } => self
                    .vm
                    .force_promise(pid)
                    .map_err(eval_flow_to_rook_error)?,
                VarSlot::ActiveBinding { func, .. } => {
                    self.vm
                        .invoke_evaluated_callable(func, Vec::new(), eid)
                        .map_err(eval_flow_to_rook_error)?
                        .value
                }
                VarSlot::Missing | VarSlot::Dots(_) => {
                    return Err(rt_err(format!("binding '{sym}' is missing or '...'")));
                }
            }
        };
        if matches!(val, RVal::Null) {
            Ok(RookHandle::NULL)
        } else {
            Ok(self.arena.insert(val))
        }
    }

    /// Binds `sym` to `val_h` in environment `env_h`, enforcing sealed namespace protection (`E1404`).
    ///
    /// # Arguments
    /// * `env_h` - Environment [`RookHandle`].
    /// * `sym` - Binding symbol name.
    /// * `val_h` - Value [`RookHandle`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::NamespaceSealedMutation`] (`E1404`) if `env_h` is sealed.
    fn env_set(&mut self, env_h: RookHandle, sym: &str, val_h: RookHandle) -> RookResult<()> {
        let RVal::Env(eid) = *self.arena.get(env_h)? else {
            return Err(rt_err("expected environment handle in rook_ffi_env_set"));
        };
        let val = self.resolve_val_or_null(val_h)?;
        let idx = usize::try_from(eid).unwrap_or(usize::MAX);
        if self.vm.envs.get(idx).is_none() {
            return Err(rt_err("invalid environment slot"));
        }
        self.vm
            .write_var_checked(eid, sym.to_owned(), val)
            .map_err(eval_flow_to_rook_error)
    }

    /// Invokes R `closure` or `builtin` `fun_h` with `args` cleanly without C `longjmp`.
    ///
    /// # Arguments
    /// * `fun_h` - Callable [`RookHandle`].
    /// * `args` - Positional argument [`RookHandle`] slice.
    ///
    /// # Returns
    /// Returned value [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError`] if `fun_h` is non-callable or R evaluation signals an error.
    fn call_closure(&mut self, fun_h: RookHandle, args: &[RookHandle]) -> RookResult<RookHandle> {
        let callee = self.arena.get(fun_h)?.clone();
        let mut eval_args = Vec::with_capacity(args.len());
        for &ah in args {
            eval_args.push((None, self.resolve_val_or_null(ah)?));
        }
        let out = self
            .vm
            .invoke_evaluated_callable(callee, eval_args, Vm::GLOBAL_ENV)
            .map_err(eval_flow_to_rook_error)?;
        if matches!(out.value, RVal::Null) {
            Ok(RookHandle::NULL)
        } else {
            Ok(self.arena.insert(out.value))
        }
    }

    /// Reads slot `slot_name` from an `S4` object `s4_h`.
    ///
    /// # Arguments
    /// * `s4_h` - Target `S4` [`RookHandle`].
    /// * `slot_name` - Slot name.
    ///
    /// # Returns
    /// Slot value [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError`] if `s4_h` is not `S4` or lacks `slot_name`.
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
        if matches!(val, RVal::Null) {
            Ok(RookHandle::NULL)
        } else {
            Ok(self.arena.insert(val))
        }
    }

    /// Replaces slot `slot_name` on `S4` object `s4_h` with `val_h` (COW-safe).
    ///
    /// # Arguments
    /// * `s4_h` - Target `S4` [`RookHandle`].
    /// * `slot_name` - Slot name.
    /// * `val_h` - Replacement slot [`RookHandle`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError`] if `s4_h` is not `S4` or `slot_name` is not defined on the instance.
    fn s4_set_slot(
        &mut self,
        s4_h: RookHandle,
        slot_name: &str,
        val_h: RookHandle,
    ) -> RookResult<()> {
        let new_val = self.resolve_val_or_null(val_h)?;
        let RVal::S4(rc) = self.arena.get_mut(s4_h)? else {
            return Err(rt_err("expected S4 object in rook_ffi_s4_set_slot"));
        };
        if !rc.slots.contains_key(slot_name) {
            return Err(rt_err(format!(
                "no slot of name \"{slot_name}\" for this object of class \"{}\"",
                rc.class_name
            )));
        }
        if Rc::strong_count(rc) > 1 {
            self.vm.cow_copies = self.vm.cow_copies.saturating_add(1);
        }
        let s4_mut: &mut S4Box = Rc::make_mut(rc);
        s4_mut.slots.insert(slot_name.to_owned(), new_val);
        Ok(())
    }

    /// Allocates an `ExternalPtr` with optional deterministic C `finalizer`.
    ///
    /// # Arguments
    /// * `addr` - Opaque C pointer (`*mut c_void`).
    /// * `tag_h` - Optional R tag handle.
    /// * `prot_h` - Optional R protected handle.
    /// * `finalizer` - Optional C finalizer callback.
    ///
    /// # Returns
    /// `ExternalPtr` [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError`] if `tag_h` or `prot_h` is stale.
    fn make_extptr(
        &mut self,
        addr: *mut c_void,
        tag_h: RookHandle,
        prot_h: RookHandle,
        finalizer: Option<RookExtPtrFinalizerFn>,
    ) -> RookResult<RookHandle> {
        let tag = self.resolve_val_or_null(tag_h)?;
        let prot = self.resolve_val_or_null(prot_h)?;
        let (id, rval) = self
            .vm
            .ffi_extptrs
            .alloc_extptr(addr.addr(), tag, prot, finalizer);
        self.session_extptrs.push(id);
        Ok(self.arena.insert(rval))
    }

    /// Returns the raw `*mut c_void` stored inside `ext_h`.
    ///
    /// # Arguments
    /// * `ext_h` - Target `ExternalPtr` [`RookHandle`].
    ///
    /// # Returns
    /// Stored `*mut c_void`.
    ///
    /// # Errors
    /// Returns [`RookError`] if `ext_h` is invalid or not an `ExternalPtr`.
    fn extptr_addr(&self, ext_h: RookHandle) -> RookResult<*mut c_void> {
        let val = self.arena.get(ext_h)?;
        let Some(id) = extract_extptr_id(val) else {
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
    ///
    /// # Arguments
    /// * `ext_h` - Target `ExternalPtr` [`RookHandle`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError`] if `ext_h` is invalid or not an `ExternalPtr`.
    fn extptr_clear(&mut self, ext_h: RookHandle) -> RookResult<()> {
        let val = self.arena.get(ext_h)?;
        let Some(id) = extract_extptr_id(val) else {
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
    ///
    /// # Arguments
    /// * `ext_h` - Target `ExternalPtr` [`RookHandle`].
    ///
    /// # Returns
    /// Tag [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError`] if `ext_h` is invalid or not an `ExternalPtr`.
    fn extptr_tag(&mut self, ext_h: RookHandle) -> RookResult<RookHandle> {
        let val = self.arena.get(ext_h)?;
        let Some(id) = extract_extptr_id(val) else {
            return Err(rt_err("expected externalptr in rook_ffi_extptr_tag"));
        };
        let tag = self
            .vm
            .ffi_extptrs
            .get(id)
            .map_or(RVal::Null, |obj| obj.state.borrow().tag.clone());
        if matches!(tag, RVal::Null) {
            Ok(RookHandle::NULL)
        } else {
            Ok(self.arena.insert(tag))
        }
    }

    /// Returns the `protected` object handle attached to `ext_h`.
    ///
    /// # Arguments
    /// * `ext_h` - Target `ExternalPtr` [`RookHandle`].
    ///
    /// # Returns
    /// Protected [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError`] if `ext_h` is invalid or not an `ExternalPtr`.
    fn extptr_prot(&mut self, ext_h: RookHandle) -> RookResult<RookHandle> {
        let val = self.arena.get(ext_h)?;
        let Some(id) = extract_extptr_id(val) else {
            return Err(rt_err("expected externalptr in rook_ffi_extptr_prot"));
        };
        let prot = self
            .vm
            .ffi_extptrs
            .get(id)
            .map_or(RVal::Null, |obj| obj.state.borrow().prot.clone());
        if matches!(prot, RVal::Null) {
            Ok(RookHandle::NULL)
        } else {
            Ok(self.arena.insert(prot))
        }
    }

    /// Registers a foreign `C23` `AltRep` class descriptor in `self.vm.altrep_registry`.
    ///
    /// # Arguments
    /// * `class_name` - Class name.
    /// * `package_name` - Package name.
    /// * `vtable` - Foreign `C23` callback table.
    ///
    /// # Returns
    /// Assigned [`AltRepClassId`].
    ///
    /// # Errors
    /// Propagates empty-name errors from [`rook_rt::AltRepRegistry::register_foreign_c_class`].
    fn register_altrep_class(
        &mut self,
        class_name: &str,
        package_name: &str,
        vtable: RookAltRepClassVtable,
    ) -> RookResult<AltRepClassId> {
        self.vm
            .altrep_registry
            .register_foreign_c_class(class_name, package_name, vtable)
    }

    /// Instantiates a registered foreign `C23` `AltRep` vector handle.
    ///
    /// # Arguments
    /// * `class_id` - Registered [`AltRepClassId`].
    /// * `len` - Logical 64-bit element length.
    /// * `state_addr` - Opaque `void*` foreign state address.
    /// * `state_finalizer` - Optional deterministic C finalizer freeing `state_addr`.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    ///
    /// # Errors
    /// Propagates unknown or non-foreign `class_id` errors.
    fn make_altrep(
        &mut self,
        class_id: AltRepClassId,
        len: u64,
        state_addr: usize,
        state_finalizer: Option<RookExtPtrFinalizerFn>,
    ) -> RookResult<RookHandle> {
        let vec = self.vm.altrep_registry.instantiate_foreign_c(
            class_id,
            len,
            state_addr,
            state_finalizer,
        )?;
        Ok(self
            .arena
            .insert(RVal::AltRep(Rc::new(AltRepBox::new(vec)))))
    }

    /// Queries whether `h` is backed by an unmaterialized [`RVal::AltRep`] or [`RVal::CompactSeq`].
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// `true` when `h` is an unmaterialized `AltRep` or `CompactSeq`.
    ///
    /// # Errors
    /// Propagates stale handle errors.
    fn is_altrep(&self, h: RookHandle) -> RookResult<bool> {
        let val = self.arena.get(h)?;
        Ok(matches!(val, RVal::AltRep(_) | RVal::CompactSeq(..)))
    }

    /// Returns the raw 1-based [`AltRepClassId`] of `h` (`1` for `CompactSeq`, `0` if eager).
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Raw 1-based class id (`0` when not `AltRep`).
    ///
    /// # Errors
    /// Propagates stale handle errors.
    fn altrep_class_id(&self, h: RookHandle) -> RookResult<u32> {
        let val = self.arena.get(h)?;
        Ok(match val {
            RVal::AltRep(ab) => ab.vec.class_id.raw(),
            RVal::CompactSeq(..) => rook_rt::AltRepRegistry::CLASS_COMPACT_ARITH_SEQ,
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
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates COW synchronization errors.
    fn sync_dirty_buffers(&mut self) -> RookResult<()> {
        let views = core::mem::take(&mut self.compat_lgl_views);
        for (h, slab) in views {
            for (idx, &raw) in slab.iter().enumerate() {
                let _ = self.set_lgl_elem(h, idx, RLogical::from_compat_i32(raw));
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
        Ok(())
    }
}

impl Vm {
    /// Injects a custom hexagonal [`rook_rt::DynLibPort`] (such as [`rook_rt::InMemoryDynLibAdapter`]).
    ///
    /// # Arguments
    /// * `port` - Boxed [`rook_rt::DynLibPort`] implementation.
    pub fn set_dynlib_port(&mut self, port: Box<dyn rook_rt::DynLibPort>) {
        self.dynlib_port = port;
    }

    /// Registers a clean-room [`ForeignCallable`] entrypoint invokable via `.RookCall` or `.Call`.
    ///
    /// # Arguments
    /// * `callable` - Foreign C-ABI callable descriptor.
    pub fn register_foreign_callable(&mut self, callable: ForeignCallable) {
        self.foreign_callables
            .insert(callable.name.clone(), callable);
    }

    /// Executes a zero-copy [`RookHandleKernelFn`] moving `owned_args` directly into [`VmFfiSession`].
    ///
    /// # Arguments
    /// * `kernel` - Zero-copy handle-table kernel entrypoint.
    /// * `owned_args` - Evaluated [`RVal`] arguments moved by value (preserving `Rc::strong_count == 1`).
    ///
    /// # Returns
    /// Returned [`RVal`].
    ///
    /// # Errors
    /// Propagates structured [`RookError`]s raised by `kernel`.
    pub fn exec_zero_copy_handle_kernel(
        &mut self,
        kernel: RookHandleKernelFn,
        owned_args: Vec<RVal>,
    ) -> FlowResult<RVal> {
        let mut session = VmFfiSession::new(self);
        let mut arg_handles = Vec::with_capacity(owned_args.len());
        for aval in owned_args {
            if matches!(aval, RVal::Null) {
                arg_handles.push(RookHandle::NULL);
            } else {
                arg_handles.push(session.arena.insert(aval));
            }
        }
        let ret_handle = invoke_handle_kernel(&mut session, kernel, &arg_handles)?;
        let out_rval = if ret_handle.is_null() {
            RVal::Null
        } else {
            session.arena.get(ret_handle).cloned().unwrap_or(RVal::Null)
        };
        let remaining = session.arena.drain_all();
        session.finalize_dropped_extptrs(&remaining, Some(&out_rval));
        Ok(out_rval)
    }

    /// Evaluates `.RookCall(name, ...)` moving evaluated arguments without `O(N)` copies on `Handle` targets.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` call arguments moved by value.
    ///
    /// # Returns
    /// Visible [`EvalOutput`] wrapping the foreign return value.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on missing/invalid kernel name, unregistered symbol, arity
    /// mismatch, or foreign kernel error.
    pub fn eval_rook_call(&mut self, mut args: Vec<(Option<String>, RVal)>) -> FlowResult {
        if args.is_empty() {
            return Err(rt_err("'.RookCall' requires a character kernel name").into());
        }
        let (_, name_val) = args.remove(0);
        let names = to_chr_vec(&name_val)?;
        let [Some(kname)] = names.as_slice() else {
            return Err(rt_err("'.RookCall' first argument must be a single non-NA string").into());
        };
        let Some(callable) = self.foreign_callables.get(kname).cloned() else {
            return Err(rt_err(format!("foreign callable '{kname}' is not registered")).into());
        };
        if let Some(expected) = callable.arity
            && args.len() != usize::from(expected)
        {
            return Err(rt_err(format!(
                "foreign callable '{kname}' expects {expected} arguments, got {}",
                args.len()
            ))
            .into());
        }
        match callable.target {
            ForeignCallableTarget::Handle(kernel) => {
                let owned: Vec<RVal> = args.into_iter().map(|(_, v)| v).collect();
                let out = self.exec_zero_copy_handle_kernel(kernel, owned)?;
                Ok(EvalOutput::vis(out))
            }
            ForeignCallableTarget::LegacySexp(func) => {
                let mut ctx = RookFfiContext::new();
                let mut sexp_args = Vec::with_capacity(args.len());
                for (_, aval) in &args {
                    sexp_args.push(marshal_rval_to_sexp(aval, &mut ctx)?);
                }
                let ret_sexp = ctx.invoke(func, &sexp_args).map_err(EvalFlow::Error)?;
                let out_rval = marshal_sexp_to_rval(ret_sexp, &ctx)?;
                Ok(EvalOutput::vis(out_rval))
            }
        }
    }

    /// Evaluates `.Call(.NAME, ..., PACKAGE)` or `.External(.NAME, ..., PACKAGE)` via zero-copy [`VmFfiSession`].
    ///
    /// # Arguments
    /// * `is_external` - `true` for `.External`, `false` for `.Call`.
    /// * `args` - Evaluated `(optional_tag, RVal)` call arguments moved by value.
    ///
    /// # Returns
    /// Visible [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on missing routine target, unresolved symbol, arity mismatch, or C error.
    pub fn eval_dot_call_or_external(
        &mut self,
        is_external: bool,
        args: Vec<(Option<String>, RVal)>,
    ) -> FlowResult {
        let prim_label = if is_external { ".External" } else { ".Call" };
        let abi = if is_external {
            ForeignRoutineAbi::DotExternal
        } else {
            ForeignRoutineAbi::DotCall
        };
        let mut pkg_filter: Option<String> = None;
        let mut positional = Vec::with_capacity(args.len());
        for (tag, val) in args {
            if tag.as_deref() == Some("PACKAGE") {
                let ch = to_chr_vec(&val)?;
                let [Some(p)] = ch.as_slice() else {
                    return Err(
                        rt_err(format!("'{prim_label}' PACKAGE must be a single string")).into(),
                    );
                };
                if !p.is_empty() {
                    pkg_filter = Some(p.clone());
                }
            } else {
                positional.push((tag, val));
            }
        }
        if positional.is_empty() {
            return Err(rt_err(format!("'{prim_label}' requires a symbol or routine name")).into());
        }
        let (_, target_val) = positional.remove(0);
        let payload_vals: Vec<RVal> = positional.into_iter().map(|(_, v)| v).collect();

        // Check if `target_val` is a NativeSymbolInfo / CallRoutine / ExternalRoutine list or ExternalPtr!
        if let Some((addr, expected_nargs)) = self.extract_routine_addr_from_symbol_obj(&target_val)
        {
            if let Some(exp) = expected_nargs
                && exp >= 0
                && payload_vals.len() != usize::try_from(exp).unwrap_or(0)
            {
                return Err(rt_err(format!(
                    "Incorrect number of arguments ({}), expecting {exp} for routine",
                    payload_vals.len()
                ))
                .into());
            }
            let raw_fn = core::ptr::with_exposed_provenance::<()>(addr);
            // SAFETY: Routine object address was validated at registration / lookup time for `.Call`/`.External`.
            let kernel: RookHandleKernelFn = unsafe { core::mem::transmute(raw_fn) };
            let out = self.exec_zero_copy_handle_kernel(kernel, payload_vals)?;
            return Ok(EvalOutput::vis(out));
        }

        let names = to_chr_vec(&target_val)?;
        let [Some(sym_name)] = names.as_slice() else {
            return Err(rt_err(format!(
                "'{prim_label}' first argument must be a single non-NA string or NativeSymbolInfo"
            ))
            .into());
        };

        // 1. Check loaded DLLs first (respecting `PACKAGE` and `force_symbols`).
        if let Some((addr, expected_nargs)) =
            self.resolve_dll_routine_address(sym_name, pkg_filter.as_deref(), abi, false)?
        {
            if let Some(exp) = expected_nargs
                && exp >= 0
                && payload_vals.len() != usize::try_from(exp).unwrap_or(0)
            {
                return Err(rt_err(format!(
                    "Incorrect number of arguments ({}), expecting {exp} for '{sym_name}'",
                    payload_vals.len()
                ))
                .into());
            }
            let raw_fn = core::ptr::with_exposed_provenance::<()>(addr);
            // SAFETY: Resolved `.Call`/`.External` symbol matches `RookHandleKernelFn`.
            let kernel: RookHandleKernelFn = unsafe { core::mem::transmute(raw_fn) };
            let out = self.exec_zero_copy_handle_kernel(kernel, payload_vals)?;
            return Ok(EvalOutput::vis(out));
        }

        // 2. Fallback to statically registered `foreign_callables` when `PACKAGE` is unset or `"base"`.
        if matches!(pkg_filter.as_deref(), None | Some("base"))
            && let Some(callable) = self.foreign_callables.get(sym_name).cloned()
        {
            let mut forwarded = Vec::with_capacity(payload_vals.len().saturating_add(1));
            forwarded.push((None, RVal::scalar_str(callable.name)));
            for v in payload_vals {
                forwarded.push((None, v));
            }
            return self.eval_rook_call(forwarded);
        }

        Err(RookError::DynLibLoadFailed {
            library: pkg_filter.unwrap_or_else(|| "<any>".to_owned()),
            detail: format!("symbol \"{sym_name}\" not resolved for {prim_label}()"),
        }
        .into())
    }

    /// Evaluates `print.externalptr(x, ...)` writing `<pointer: 0x...>` to session stdout.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` arguments.
    ///
    /// # Returns
    /// Invisible `x`.
    ///
    /// # Errors
    /// Infallible under normal execution; returns [`FlowResult`] for builtin dispatch uniformity.
    pub fn eval_print_externalptr(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
        let addr = extract_extptr_id(&x)
            .and_then(|id| self.ffi_extptrs.get(id))
            .map_or(0, |obj| obj.state.borrow().addr);
        self.emit_stdout_str(&format!("<pointer: 0x{addr:x}>\n"));
        Ok(EvalOutput::invis(x))
    }
}

/// Returns the raw mutable untyped pointer to the element slice of `storage`.
///
/// # Arguments
/// * `storage` - Uniquely-owned [`AtomicStorage`].
///
/// # Returns
/// Raw `*mut c_void` to the contiguous backing elements.
pub const fn raw_mut_storage_ptr(storage: &mut AtomicStorage) -> *mut c_void {
    match storage {
        AtomicStorage::Raw(v) => v.as_mut_ptr().cast::<c_void>(),
        AtomicStorage::Logical(v) => v.as_mut_ptr().cast::<c_void>(),
        AtomicStorage::Integer(v) => v.as_mut_ptr().cast::<c_void>(),
        AtomicStorage::Double(v) => v.as_mut_ptr().cast::<c_void>(),
        AtomicStorage::Complex(v) => v.as_mut_ptr().cast::<c_void>(),
        AtomicStorage::Character(v) => v.as_mut_ptr().cast::<c_void>(),
    }
}

/// Marshals an [`RVal`] into a legacy [`Sexp`] within `ctx`.
///
/// # Arguments
/// * `val` - Input [`RVal`].
/// * `ctx` - Active [`RookFfiContext`].
///
/// # Returns
/// Marshaled [`Sexp`].
///
/// # Errors
/// Returns [`EvalFlow::Error`] for non-data runtime objects on legacy `Sexp` targets.
fn marshal_rval_to_sexp(val: &RVal, ctx: &mut RookFfiContext) -> FlowResult<Sexp> {
    match val {
        RVal::Null => Ok(Sexp::NULL),
        RVal::Atomic(vb) => {
            let data = match &vb.storage {
                AtomicStorage::Logical(v) => VecData::Logical(v.clone()),
                AtomicStorage::Integer(v) => VecData::Int(v.clone()),
                AtomicStorage::Double(v) => VecData::Double(v.clone()),
                AtomicStorage::Complex(v) => VecData::Complex(v.clone()),
                AtomicStorage::Raw(v) => VecData::Raw(v.iter().copied().map(RRaw::new).collect()),
                AtomicStorage::Character(v) => VecData::Character(
                    v.iter()
                        .map(|opt| match opt {
                            None => InternedStr::Na,
                            Some(s) => ctx
                                .interner
                                .intern(s)
                                .map_or(InternedStr::Na, InternedStr::Present),
                        })
                        .collect(),
                ),
            };
            Ok(ctx.heap.alloc_vec(data).1)
        }
        RVal::CompactSeq(seq, mode, _) => match mode {
            CompactSeqMode::Integer => Ok(ctx.heap.alloc_seq(*seq).1),
            CompactSeqMode::Double => {
                let dbls = seq.materialize_f64().map_err(EvalFlow::Error)?;
                Ok(ctx.heap.alloc_vec(VecData::Double(dbls)).1)
            }
        },
        RVal::List(lb) => {
            let mut elems = Vec::with_capacity(lb.elems.len());
            for elem in &lb.elems {
                elems.push(marshal_rval_to_sexp(elem, ctx)?);
            }
            Ok(ctx.heap.alloc_vec(VecData::List(elems)).1)
        }
        RVal::MissingArg
        | RVal::AltRep(_)
        | RVal::Symbol(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => Err(rt_err("unsupported argument type passed to '.RookCall'").into()),
    }
}

/// Marshals a returned [`Sexp`] from `ctx` back into an owned [`RVal`].
///
/// # Arguments
/// * `sexp` - Returned [`Sexp`].
/// * `ctx` - Completed [`RookFfiContext`].
///
/// # Returns
/// Converted [`RVal`].
///
/// # Errors
/// Returns [`EvalFlow::Error`] if `sexp` references an invalid or unsupported handle.
fn marshal_sexp_to_rval(sexp: Sexp, ctx: &RookFfiContext) -> FlowResult<RVal> {
    match sexp.decode() {
        Some(DecodedSexp::Null) => Ok(RVal::Null),
        Some(DecodedSexp::Logical(l)) => Ok(RVal::scalar_lgl(l)),
        Some(DecodedSexp::Int(i)) => Ok(RVal::scalar_int(i)),
        Some(DecodedSexp::Double(d)) => Ok(RVal::scalar_dbl(d)),
        Some(DecodedSexp::Raw(r)) => Ok(RVal::raw_vec(vec![r.byte()])),
        Some(DecodedSexp::Str(s)) => {
            let text = s
                .symbol()
                .and_then(|sym| ctx.interner.resolve(sym).ok())
                .map(str::to_owned);
            Ok(RVal::chr_vec(vec![text]))
        }
        Some(DecodedSexp::CompactSeq(sid)) => {
            let desc = *ctx.heap.seq_slot(sid).map_err(EvalFlow::Error)?;
            Ok(RVal::CompactSeq(
                desc,
                CompactSeqMode::Integer,
                Rc::new(RAttrs::default()),
            ))
        }
        Some(DecodedSexp::Vector(vid)) => {
            let slot = ctx.heap.vec_slot(vid).map_err(EvalFlow::Error)?;
            match &slot.data {
                VecData::Logical(v) => Ok(RVal::lgl_vec(v.clone())),
                VecData::Int(v) => Ok(RVal::int_vec(v.clone())),
                VecData::Double(v) => Ok(RVal::dbl_vec(v.clone())),
                VecData::Complex(v) => Ok(RVal::cplx_vec(v.clone())),
                VecData::Raw(v) => Ok(RVal::raw_vec(v.iter().map(|b| b.byte()).collect())),
                VecData::Character(v) => Ok(RVal::chr_vec(
                    v.iter()
                        .map(|item| {
                            item.symbol()
                                .and_then(|sym| ctx.interner.resolve(sym).ok())
                                .map(str::to_owned)
                        })
                        .collect(),
                )),
                VecData::List(elems) => {
                    let mut out = Vec::with_capacity(elems.len());
                    for &e in elems {
                        out.push(marshal_sexp_to_rval(e, ctx)?);
                    }
                    Ok(RVal::List(Rc::new(ListBox {
                        elems: out,
                        is_pairlist: false,
                        is_expr_vec: false,
                        attrs: RAttrs::default(),
                    })))
                }
            }
        }
        Some(
            DecodedSexp::Environment(_)
            | DecodedSexp::Promise(_)
            | DecodedSexp::Closure(_)
            | DecodedSexp::S4Object(_),
        )
        | None => Err(rt_err("invalid or unsupported Sexp returned from '.RookCall'").into()),
    }
}
