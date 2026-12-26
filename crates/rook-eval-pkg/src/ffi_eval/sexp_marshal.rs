// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Legacy `Sexp` <-> `RVal` marshaling codecs and `VmFfiSession` helper kernels.

use super::session_ops::VmFfiSession;
use core::ffi::c_void;
use rook_core::{AltRepClassId, InternedStr, RRaw};
use rook_error::{RookError, RookResult};
use rook_eval_core::coerce::{to_chr_vec, to_int_vec};
use rook_eval_core::core_types::extract_extptr_id;
use rook_eval_core::value::{
    AltRepBox, AtomicStorage, CompactSeqMode, EvalFlow, FlowResult, ListBox, RAttrs, RVal, S4Box,
    VecBox, materialize_compact_storage, rt_err,
};
use rook_eval_core::vm::{VarSlot, Vm};
use rook_rt_core::{DecodedSexp, Sexp, VecData};
use rook_rt_ffi::{
    FfiHandleArena, RookAltRepClassVtable, RookExtPtrFinalizerFn, RookFfiContext, RookHandle,
};
use std::rc::Rc;

/// Checks recursively whether `val` contains a reference to external pointer `target_id`.
///
/// # Arguments
/// * `val` - Value graph root to inspect.
/// * `target_id` - Target external pointer id.
///
/// # Returns
/// `true` if `target_id` is reachable inside `val`.
pub(super) fn rval_references_extptr(val: &RVal, target_id: u32) -> bool {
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

/// Materializes `h` in `arena` if `h` is [`RVal::CompactSeq`] or [`RVal::AltRep`].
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
pub(super) fn materialize_slot_in_place(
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

/// Validates and applies `set_attr` (`"names"`, `"dim"`, `"class"`, or custom) onto `slot`.
///
/// # Arguments
/// * `slot` - Mutable target [`RVal`].
/// * `attr_name` - Attribute key.
/// * `attr_val` - Replacement attribute value (`RVal::Null` removes the attribute).
///
/// # Returns
/// Number of COW copies performed (`0` or `1`).
///
/// # Errors
/// Returns [`RookError`] on invalid `names`, `dim`, or non-attributable target.
pub(super) fn apply_ffi_set_attr(
    slot: &mut RVal,
    attr_name: &str,
    attr_val: RVal,
) -> RookResult<u64> {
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
        Some(parse_checked_ffi_dim(&attr_val, obj_len)?)
    } else {
        None
    };
    let parsed_cls = if attr_name == "class" && !matches!(attr_val, RVal::Null) {
        let cs: Vec<String> = to_chr_vec(&attr_val)?.into_iter().flatten().collect();
        (!cs.is_empty()).then_some(cs)
    } else {
        None
    };

    let mut cow_delta: u64 = 0;
    let attrs = slot.attrs_mut(&mut cow_delta)?;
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
    Ok(cow_delta)
}

/// Validates a non-empty `dim` integer vector whose product equals `obj_len`.
///
/// # Arguments
/// * `attr_val` - Candidate `dim` [`RVal`].
/// * `obj_len` - Target object length.
///
/// # Returns
/// Validated dimension vector.
///
/// # Errors
/// Returns [`RookError`] on empty `dim`, negative/`NA` entry, overflow, or length mismatch.
fn parse_checked_ffi_dim(attr_val: &RVal, obj_len: usize) -> RookResult<Vec<usize>> {
    let mut warns = Vec::new();
    let ints = to_int_vec(attr_val, &mut warns)?;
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
    Ok(dims)
}

/// Looks up `sym` inside environment `eid` on `vm` for `rook_ffi_env_get`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `eid` - Environment arena id.
/// * `sym` - Binding symbol name.
/// * `inherits` - Whether to search parent environments.
///
/// # Returns
/// Resolved [`RVal`].
///
/// # Errors
/// Returns [`RookError`] if `sym` is unbound, missing, or forcing fails.
pub(super) fn lookup_ffi_env_binding(
    vm: &mut Vm,
    eid: u32,
    sym: &str,
    inherits: bool,
) -> RookResult<RVal> {
    if inherits {
        return vm
            .lookup_var(eid, sym, false)
            .map_err(eval_flow_to_rook_error);
    }
    let idx = usize::try_from(eid).unwrap_or(usize::MAX);
    let slot = vm
        .envs
        .get(idx)
        .and_then(|e| e.bindings.get(sym).cloned())
        .ok_or_else(|| rt_err(format!("object '{sym}' not found in environment")))?;
    match slot {
        VarSlot::Eager(v) => Ok(v),
        VarSlot::Promise { pid, .. } => vm.force_promise(pid).map_err(eval_flow_to_rook_error),
        VarSlot::ActiveBinding { func, .. } => vm
            .invoke_evaluated_callable(func, Vec::new(), eid)
            .map(|o| o.value)
            .map_err(eval_flow_to_rook_error),
        VarSlot::Missing | VarSlot::Dots(_) => {
            Err(rt_err(format!("binding '{sym}' is missing or '...'")))
        }
    }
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
pub fn marshal_rval_to_sexp(val: &RVal, ctx: &mut RookFfiContext) -> FlowResult<Sexp> {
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
pub fn marshal_sexp_to_rval(sexp: Sexp, ctx: &RookFfiContext) -> FlowResult<RVal> {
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
        Some(DecodedSexp::Vector(vid)) => marshal_vector_sexp_to_rval(vid, ctx),
        Some(
            DecodedSexp::Environment(_)
            | DecodedSexp::Promise(_)
            | DecodedSexp::Closure(_)
            | DecodedSexp::S4Object(_),
        )
        | None => Err(rt_err("invalid or unsupported Sexp returned from '.RookCall'").into()),
    }
}

/// Converts a heap [`rook_rt_core::VecId`] slot in `ctx` into an owned [`RVal`].
///
/// # Arguments
/// * `vid` - Vector slot id.
/// * `ctx` - Completed [`RookFfiContext`].
///
/// # Returns
/// Materialized [`RVal`].
///
/// # Errors
/// Returns [`EvalFlow::Error`] on stale vector id or nested unsupported list element.
fn marshal_vector_sexp_to_rval(vid: rook_rt_core::VecId, ctx: &RookFfiContext) -> FlowResult<RVal> {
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

impl VmFfiSession<'_> {
    /// Sets or removes (`val_h.is_null()`) attribute `attr_name` on `h` (COW-safe).
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    /// * `attr_name` - Attribute key.
    /// * `val_h` - Attribute value [`RookHandle`] (`RookHandle::NULL` deletes).
    /// # Returns
    /// `Ok(())` on success.
    /// # Errors
    /// Returns [`RookError`] on invalid handle, non-attributable object, or bad shape.
    pub(super) fn op_set_attr(
        &mut self,
        h: RookHandle,
        attr_name: &str,
        val_h: RookHandle,
    ) -> RookResult<()> {
        let attr_val = self.resolve_val_or_null(val_h)?;
        let slot = self.arena.get_mut(h)?;
        let cow_delta = apply_ffi_set_attr(slot, attr_name, attr_val)?;
        self.vm.cow_copies = self.vm.cow_copies.saturating_add(cow_delta);
        Ok(())
    }

    /// Looks up `sym` in environment `env_h`.
    /// # Arguments
    /// * `env_h` - Environment [`RookHandle`].
    /// * `sym` - Binding symbol name.
    /// * `inherits` - Whether to traverse parent environments.
    /// # Returns
    /// Bound [`RookHandle`] (`RookHandle::NULL` when bound to `NULL`).
    /// # Errors
    /// Returns [`RookError`] if `env_h` is not an environment or `sym` is unbound.
    pub(super) fn op_env_get(
        &mut self,
        env_h: RookHandle,
        sym: &str,
        inherits: bool,
    ) -> RookResult<RookHandle> {
        let RVal::Env(eid) = *self.arena.get(env_h)? else {
            return Err(rt_err("expected environment handle in rook_ffi_env_get"));
        };
        let val = lookup_ffi_env_binding(self.vm, eid, sym, inherits)?;
        Ok(if matches!(val, RVal::Null) {
            RookHandle::NULL
        } else {
            self.arena.insert(val)
        })
    }

    /// Binds `sym` to `val_h` in environment `env_h`, enforcing sealed protection (`E1404`).
    /// # Arguments
    /// * `env_h` - Environment [`RookHandle`].
    /// * `sym` - Binding symbol name.
    /// * `val_h` - Value [`RookHandle`].
    /// # Returns
    /// `Ok(())` on success.
    /// # Errors
    /// Returns [`RookError::NamespaceSealedMutation`] (`E1404`) if `env_h` is sealed.
    pub(super) fn op_env_set(
        &mut self,
        env_h: RookHandle,
        sym: &str,
        val_h: RookHandle,
    ) -> RookResult<()> {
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
    /// # Arguments
    /// * `fun_h` - Callable [`RookHandle`].
    /// * `args` - Positional argument [`RookHandle`] slice.
    /// # Returns
    /// Returned value [`RookHandle`].
    /// # Errors
    /// Returns [`RookError`] if `fun_h` is non-callable or R evaluation errors.
    pub(super) fn op_call_closure(
        &mut self,
        fun_h: RookHandle,
        args: &[RookHandle],
    ) -> RookResult<RookHandle> {
        let callee = self.arena.get(fun_h)?.clone();
        let mut eval_args = Vec::with_capacity(args.len());
        for &ah in args {
            eval_args.push((None, self.resolve_val_or_null(ah)?));
        }
        let out = self
            .vm
            .invoke_evaluated_callable(callee, eval_args, Vm::GLOBAL_ENV)
            .map_err(eval_flow_to_rook_error)?;
        Ok(if matches!(out.value, RVal::Null) {
            RookHandle::NULL
        } else {
            self.arena.insert(out.value)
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
    /// Returns [`RookError`] if `s4_h` is not `S4` or lacks `slot_name`.
    pub(super) fn op_s4_set_slot(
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
    /// # Arguments
    /// * `addr` - Opaque C pointer (`*mut c_void`).
    /// * `tag_h` - Optional R tag handle.
    /// * `prot_h` - Optional R protected handle.
    /// * `finalizer` - Optional C finalizer callback.
    /// # Returns
    /// `ExternalPtr` [`RookHandle`].
    /// # Errors
    /// Returns [`RookError`] if `tag_h` or `prot_h` is stale.
    pub(super) fn op_make_extptr(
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
    pub(super) fn op_make_altrep(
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

    /// Registers a foreign `C23` `AltRep` class descriptor in `self.vm.altrep_registry`.
    /// # Arguments
    /// * `class_name` - Class name.
    /// * `package_name` - Package name.
    /// * `vtable` - Foreign `C23` callback table.
    /// # Returns
    /// Assigned [`AltRepClassId`].
    /// # Errors
    /// Propagates empty-name errors.
    pub(super) fn op_register_altrep_class(
        &mut self,
        class_name: &str,
        package_name: &str,
        vtable: RookAltRepClassVtable,
    ) -> RookResult<AltRepClassId> {
        self.vm
            .altrep_registry
            .register_foreign_c_class(class_name, package_name, vtable)
    }
}
