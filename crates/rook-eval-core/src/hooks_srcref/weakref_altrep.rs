// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Ephemeron weak references, `reg.finalizer`, deterministic `gc()`, and `AltRep` inspection builtins.

use super::parse_nonneg_u64_len;
use crate::coerce::to_chr_vec;
use crate::core_types::extract_extptr_id;
use crate::value::{
    AltRepBox, AtomicStorage, EvalOutput, ExtPtrBox, FlowResult, RAttrs, RVal, VecBox, rt_err,
};
use crate::vm::{EnvGenId, Vm};
use rook_core::{AltRepClassId, FinalizerId, RDouble, RInteger, RLogical, WeakRefId};
use rook_error::RookResult;
use rook_rt_ffi::{
    AltRepBacking, AltRepStateDeserializer, ConstantRepScalar, DeferredCoerceAltRep,
    DeferredCoerceTarget, ReadOnlySliceViewAltRep, u64_to_f64_lossless_hi_lo,
};
use std::rc::Rc;

/// Minimum repetition or lazy coercion element count before base `rep()` / `as.character()` / `as.double()`
/// automatically returns a deferred [`RVal::AltRep`] vector.
pub const ALTREP_AUTO_THRESHOLD: u64 = 1024;

/// Maximum exact integer representable without precision loss in IEEE-754 `f64` (`2^53 - 1`, `R_XLEN_T_MAX`).
pub const MAX_LONG_VEC_LEN_U64: u64 = 9_007_199_254_740_991;

/// Ephemeron weak-reference slot managed by [`Vm`]'s mark-sweep collector.
#[derive(Debug, Clone)]
pub struct WeakRefSlot {
    /// Strongly-typed 1-based weak-reference identifier.
    pub id: WeakRefId,
    /// Weakly held key (`RVal::Env` or `RVal::ExternalPtr`; cleared to `RVal::Null` upon sweep).
    pub key: RVal,
    /// Ephemeron value kept alive iff `self` AND `self.key` are reachable (`RVal::Null` once cleared).
    pub value: RVal,
    /// Optional R closure/builtin invoked post-sweep with the dying `key` when `key` becomes unreachable.
    pub finalizer: Option<RVal>,
    /// Whether `finalizer` should also run during session shutdown if `key` is still live.
    pub onexit: bool,
    /// `true` once cleared or finalized so `finalizer` executes at most once.
    pub fired: bool,
}

/// GC-collectible target monitored by a [`RegisteredFinalizer`] (`reg.finalizer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinalizerTarget {
    /// Generational lexical environment handle (`eid > Vm::GLOBAL_ENV`).
    Env(
        /// Generational environment handle.
        EnvGenId,
    ),
    /// One-based `ExternalPtr` entry identifier in [`crate::core_types::FfiExtPtrTable`].
    ExtPtr(
        /// External pointer table id.
        u32,
    ),
}

/// R finalizer registration created by `reg.finalizer(e, f, onexit = FALSE)`.
#[derive(Debug, Clone)]
pub struct RegisteredFinalizer {
    /// Monotonic 1-based finalizer identifier.
    pub id: FinalizerId,
    /// Monitored environment or external pointer target.
    pub target: FinalizerTarget,
    /// R callable (`Closure` or `Builtin`) invoked with 1 argument (`e`).
    pub callback: RVal,
    /// Attributes captured from `e` at registration time (`ExternalPtr` attributes).
    pub saved_attrs: RAttrs,
    /// When `true`, `callback` also runs deterministically on session shutdown.
    pub onexit: bool,
    /// `true` once queued for post-sweep or shutdown execution.
    pub fired: bool,
}

/// Queued post-sweep R finalizer invocation (`callback(arg)`), executed strictly after arena sweep finishes.
#[derive(Debug, Clone)]
pub struct PendingFinalizerCall {
    /// Finalizer callable (`Closure` or `Builtin`).
    pub callback: RVal,
    /// Single target argument (`RVal::Env` or `RVal::ExternalPtr`) passed to `callback`.
    pub arg: RVal,
}

impl Vm {
    /// Validates that `elem_count * elem_bytes` fits within `self.pointer_width`.
    ///
    /// # Arguments
    /// * `elem_count` - Logical 64-bit element count.
    /// * `elem_bytes` - Element byte width (`1`, `4`, `8`, or `16`).
    ///
    /// # Returns
    /// `Ok(())` when allowed on the active target pointer width.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::WasmMemoryLimitExceeded`] (`E0906`) on `PointerWidth::Bits32` overflow,
    /// or [`rook_error::RookError::Runtime`] if `elem_count > MAX_LONG_VEC_LEN_U64`.
    pub fn check_long_vector_allowed(&self, elem_count: u64, elem_bytes: u64) -> RookResult<()> {
        if elem_count > MAX_LONG_VEC_LEN_U64 {
            return Err(rt_err(
                "long vectors above 2^53 - 1 elements are not supported",
            ));
        }
        let _ = self
            .pointer_width
            .check_alloc_bytes(elem_count, elem_bytes.max(1))?;
        Ok(())
    }

    /// Registers a custom Rust [`AltRepBacking`] class in `self.altrep_registry`.
    ///
    /// # Arguments
    /// * `class_name` - Non-empty class identifier.
    /// * `package_name` - Owning package or embedder name.
    /// * `deserializer` - Optional `RDS` state byte decoder.
    ///
    /// # Returns
    /// Assigned [`AltRepClassId`].
    ///
    /// # Errors
    /// Propagates empty-name validation errors from [`rook_rt_ffi::AltRepRegistry::register_rust_class`].
    pub fn register_altrep_class(
        &mut self,
        class_name: &str,
        package_name: &str,
        deserializer: Option<AltRepStateDeserializer>,
    ) -> RookResult<AltRepClassId> {
        self.altrep_registry
            .register_rust_class(class_name, package_name, deserializer)
    }

    /// Instantiates a registered Rust [`AltRepBacking`] into an [`RVal::AltRep`].
    ///
    /// # Arguments
    /// * `class_id` - Registered [`AltRepClassId`].
    /// * `backing` - Concrete [`AltRepBacking`] implementation.
    ///
    /// # Returns
    /// Wrapped [`RVal::AltRep`].
    ///
    /// # Errors
    /// Propagates unknown `class_id` or 32-bit `E0906` bounds errors.
    pub fn make_altrep_rval(
        &mut self,
        class_id: AltRepClassId,
        backing: Rc<dyn AltRepBacking>,
    ) -> RookResult<RVal> {
        self.check_long_vector_allowed(backing.len(), 8)?;
        let vec = self.altrep_registry.instantiate(class_id, backing)?;
        Ok(RVal::AltRep(Rc::new(AltRepBox::new(vec))))
    }

    /// Wraps a zero-copy read-only `Rc<[RDouble]>` buffer into a [`ReadOnlySliceViewAltRep`] [`RVal::AltRep`].
    ///
    /// # Arguments
    /// * `slice` - Shared read-only [`RDouble`] slice.
    ///
    /// # Returns
    /// Zero-copy [`RVal::AltRep`] that materializes only on first mutation.
    pub fn make_slice_view_f64_rval(&mut self, slice: Rc<[RDouble]>) -> RVal {
        let vec = self
            .altrep_registry
            .make_readonly_slice_view(ReadOnlySliceViewAltRep::from_f64_slice(slice));
        RVal::AltRep(Rc::new(AltRepBox::new(vec)))
    }

    /// Wraps a zero-copy read-only `Rc<[RInteger]>` buffer into a [`ReadOnlySliceViewAltRep`] [`RVal::AltRep`].
    ///
    /// # Arguments
    /// * `slice` - Shared read-only [`RInteger`] slice.
    ///
    /// # Returns
    /// Zero-copy [`RVal::AltRep`] that materializes only on first mutation.
    pub fn make_slice_view_i32_rval(&mut self, slice: Rc<[RInteger]>) -> RVal {
        let vec = self
            .altrep_registry
            .make_readonly_slice_view(ReadOnlySliceViewAltRep::from_i32_slice(slice));
        RVal::AltRep(Rc::new(AltRepBox::new(vec)))
    }

    /// Wraps a little-endian `f64` byte buffer (`mmap`, WASM `Float64Array`, or lazy `RDS` column) into [`RVal::AltRep`].
    ///
    /// # Arguments
    /// * `bytes` - Shared byte buffer whose length is a multiple of `8`.
    ///
    /// # Returns
    /// Zero-copy [`RVal::AltRep`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Runtime`] if `bytes.len()` is not a multiple of `8`.
    pub fn make_mmap_f64_bytes_rval(&mut self, bytes: Rc<[u8]>) -> RookResult<RVal> {
        let view = ReadOnlySliceViewAltRep::from_le_f64_bytes(bytes)?;
        let vec = self.altrep_registry.make_readonly_slice_view(view);
        Ok(RVal::AltRep(Rc::new(AltRepBox::new(vec))))
    }

    /// Drains and executes all post-sweep R finalizers queued in `self.pending_finalizers`
    /// strictly outside the mark-sweep traversal.
    ///
    /// # Returns
    /// `Ok(())` once the queue is empty.
    ///
    /// # Errors
    /// Propagates uncaught errors signaled by a finalizer callback.
    pub fn drain_pending_finalizers(&mut self) -> FlowResult<()> {
        while !self.pending_finalizers.is_empty() {
            let batch = core::mem::take(&mut self.pending_finalizers);
            let mut c_ext_objs = Vec::new();
            for item in batch {
                if let RVal::ExternalPtr(ref ep) = item.arg {
                    c_ext_objs.extend(ep.obj.clone());
                }
                let _ = self.invoke_evaluated_callable(
                    item.callback,
                    vec![(None, item.arg)],
                    Self::GLOBAL_ENV,
                )?;
            }
            for obj in c_ext_objs {
                obj.state.borrow_mut().run_finalizer_once();
            }
        }
        Ok(())
    }

    /// Runs all unfired `onexit = TRUE` R finalizers (`reg.finalizer` and weak references) plus
    /// remaining `ExternalPtr` C finalizers during deterministic session shutdown.
    pub fn run_onexit_finalizers(&mut self) {
        let _ = self.drain_pending_finalizers();
        let mut shutdown_calls: Vec<PendingFinalizerCall> = Vec::new();
        for idx in 0..self.finalizers.len() {
            let maybe_item = self
                .finalizers
                .get(idx)
                .filter(|f| !f.fired && f.onexit)
                .map(|f| (f.target, f.callback.clone(), f.saved_attrs.clone()));
            if let Some((target, callback, saved_attrs)) = maybe_item {
                let _ = self.finalizers.get_mut(idx).map(|fin_mut| {
                    fin_mut.fired = true;
                });
                match target {
                    FinalizerTarget::Env(egen) => {
                        let _ = self.resolve_env_gen(egen).map(|_| {
                            shutdown_calls.push(PendingFinalizerCall {
                                callback,
                                arg: RVal::Env(egen.slot),
                            });
                        });
                    }
                    FinalizerTarget::ExtPtr(ext_id) => {
                        let eb = ExtPtrBox {
                            id: ext_id,
                            obj: self.ffi_extptrs.get(ext_id).cloned(),
                            attrs: saved_attrs,
                        };
                        let arg = RVal::ExternalPtr(Rc::new(eb));
                        shutdown_calls.push(PendingFinalizerCall { callback, arg });
                    }
                }
            }
        }
        for wr in &mut self.weakrefs {
            if !wr.fired && wr.onexit {
                wr.fired = true;
                let dying_key = core::mem::replace(&mut wr.key, RVal::Null);
                wr.value = RVal::Null;
                let _ = wr.finalizer.take().map(|cb| {
                    shutdown_calls.push(PendingFinalizerCall {
                        callback: cb,
                        arg: dying_key,
                    });
                });
            }
        }
        for call in shutdown_calls {
            let _ = self.invoke_evaluated_callable(
                call.callback,
                vec![(None, call.arg)],
                Self::GLOBAL_ENV,
            );
        }
        self.ffi_extptrs.sweep_unmarked(|_| false);
    }

    /// Evaluates `reg.finalizer(e, f, onexit = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// `NULL` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid target or non-function callback errors.
    pub(super) fn eval_reg_finalizer(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let e = Self::arg_by_tag_or_pos(args, "e", 0).unwrap_or(&RVal::Null);
        let f = Self::arg_by_tag_or_pos(args, "f", 1)
            .cloned()
            .unwrap_or(RVal::Null);
        if !matches!(f, RVal::Closure(_) | RVal::Builtin(_)) {
            return Err(rt_err("second argument must be a function").into());
        }
        let onexit = match Self::arg_by_tag_or_pos(args, "onexit", 2) {
            None | Some(RVal::MissingArg) => false,
            Some(v) => self.eval_scalar_cond(v)?,
        };
        let target = if let RVal::Env(eid) = e {
            if *eid <= Self::GLOBAL_ENV {
                return Err(rt_err("cannot set finalizer for persistent environment").into());
            }
            let egen = self
                .env_gen_id(*eid)
                .ok_or_else(|| rt_err("invalid environment for finalizer"))?;
            FinalizerTarget::Env(egen)
        } else if let Some(ext_id) = extract_extptr_id(e) {
            FinalizerTarget::ExtPtr(ext_id)
        } else {
            return Err(rt_err("first argument must be environment or external pointer").into());
        };

        let saved_attrs = e.attrs().cloned().unwrap_or_default();
        let raw_fid = u32::try_from(self.finalizers.len().saturating_add(1)).unwrap_or(1);
        let fid = FinalizerId::from_raw(raw_fid).unwrap_or(FinalizerId::MIN);
        self.finalizers.push(RegisteredFinalizer {
            id: fid,
            target,
            callback: f,
            saved_attrs,
            onexit,
            fired: false,
        });
        Ok(EvalOutput::vis(RVal::Null))
    }

    /// Evaluates `gc(verbose = FALSE, reset = FALSE, full = TRUE)`, running mark-sweep collection
    /// followed deterministically by the post-sweep finalization queue.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// `2 x 2` numeric GC summary matrix [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid flag errors or uncaught finalizer errors.
    pub(super) fn eval_gc_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        if let Some(v) =
            Self::arg_by_tag_or_pos(args, "verbose", 0).filter(|x| !matches!(x, RVal::MissingArg))
        {
            let _ = self.eval_scalar_cond(v)?;
        }
        if let Some(v) =
            Self::arg_by_tag_or_pos(args, "reset", 1).filter(|x| !matches!(x, RVal::MissingArg))
        {
            let _ = self.eval_scalar_cond(v)?;
        }
        if let Some(v) =
            Self::arg_by_tag_or_pos(args, "full", 2).filter(|x| !matches!(x, RVal::MissingArg))
        {
            let _ = self.eval_scalar_cond(v)?;
        }
        self.collect_garbage(&[]);
        self.drain_pending_finalizers()?;

        let live_envs = self.envs.len().saturating_sub(self.free_env_ids.len());
        let live_proms = self
            .promises
            .len()
            .saturating_sub(self.free_promise_ids.len());
        let ncells = RDouble::from_f64(u64_to_f64_lossless_hi_lo(
            u64::try_from(live_envs.saturating_add(live_proms)).unwrap_or(0),
        ));
        let vcells = RDouble::from_f64(u64_to_f64_lossless_hi_lo(self.gc_collections));
        let trig = RDouble::from_f64(u64_to_f64_lossless_hi_lo(
            u64::try_from(self.next_gc_threshold).unwrap_or(0),
        ));
        let attrs = RAttrs {
            dim: Some(vec![2, 2]),
            dimnames: Some(vec![
                Some(vec![Some("Ncells".to_owned()), Some("Vcells".to_owned())]),
                Some(vec![Some("used".to_owned()), Some("gc trigger".to_owned())]),
            ]),
            ..RAttrs::default()
        };
        Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Double(vec![ncells, vcells, trig, trig]),
            attrs,
            true,
        )))))
    }

    /// Evaluates `.rook_make_weakref(key, value = NULL, finalizer = NULL, onexit = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// [`RVal::WeakRef`] [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid key or non-function finalizer errors.
    pub(super) fn eval_make_weakref(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let key = Self::arg_by_tag_or_pos(args, "key", 0)
            .cloned()
            .unwrap_or(RVal::Null);
        let valid_key = match &key {
            RVal::Null => true,
            RVal::Env(eid) => *eid > Self::GLOBAL_ENV,
            other @ (RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::List(_)
            | RVal::Call(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_)) => extract_extptr_id(other).is_some(),
        };
        if !valid_key {
            return Err(rt_err(
                "weak reference key must be a user environment, externalptr, or NULL",
            )
            .into());
        }
        let value = Self::arg_by_tag_or_pos(args, "value", 1)
            .cloned()
            .unwrap_or(RVal::Null);
        let fin_opt = match Self::arg_by_tag_or_pos(args, "finalizer", 2) {
            None | Some(RVal::Null | RVal::MissingArg) => None,
            Some(f @ (RVal::Closure(_) | RVal::Builtin(_))) => Some(f.clone()),
            Some(_) => {
                return Err(rt_err("weak reference finalizer must be a function or NULL").into());
            }
        };
        let onexit = match Self::arg_by_tag_or_pos(args, "onexit", 3) {
            None | Some(RVal::MissingArg) => false,
            Some(v) => self.eval_scalar_cond(v)?,
        };
        let raw_wid = u32::try_from(self.weakrefs.len().saturating_add(1)).unwrap_or(1);
        let wid = WeakRefId::from_raw(raw_wid).unwrap_or(WeakRefId::MIN);
        let already_null = matches!(key, RVal::Null);
        self.weakrefs.push(WeakRefSlot {
            id: wid,
            key,
            value: if already_null { RVal::Null } else { value },
            finalizer: if already_null { None } else { fin_opt },
            onexit,
            fired: already_null,
        });
        Ok(EvalOutput::vis(RVal::WeakRef(wid)))
    }

    /// Evaluates `.rook_weakref_key(w)` (`is_key = true`) and `.rook_weakref_value(w)` (`is_key = false`).
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    /// * `is_key` - `true` to read the weak key, `false` to read the ephemeron value.
    ///
    /// # Returns
    /// Current key or value (`NULL` once cleared) [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-weakref or stale handle errors.
    pub(super) fn eval_weakref_accessor(
        &self,
        args: &[(Option<String>, RVal)],
        is_key: bool,
    ) -> FlowResult {
        let Some(RVal::WeakRef(wid)) = Self::arg_by_tag_or_pos(args, "w", 0) else {
            return Err(rt_err("not a weak reference").into());
        };
        let slot = self
            .weakrefs
            .get(wid.zero_index())
            .ok_or_else(|| rt_err("invalid weak reference handle"))?;
        let out = if is_key {
            slot.key.clone()
        } else {
            slot.value.clone()
        };
        Ok(EvalOutput::vis(out))
    }

    /// Evaluates `.rook_is_altrep(x)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Scalar logical [`EvalOutput`].
    pub(super) fn eval_rook_is_altrep(args: &[(Option<String>, RVal)]) -> EvalOutput {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        EvalOutput::vis(RVal::scalar_bool(matches!(
            x,
            RVal::AltRep(_) | RVal::CompactSeq(..)
        )))
    }

    /// Evaluates `.rook_altrep_class(x)` returning `c(package, class)` or `NULL`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// Length-2 character vector or `NULL` [`EvalOutput`].
    pub(super) fn eval_rook_altrep_class(args: &[(Option<String>, RVal)]) -> EvalOutput {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        match x {
            RVal::CompactSeq(..) => EvalOutput::vis(RVal::chr_vec(vec![
                Some("base".to_owned()),
                Some("compact_arith_seq".to_owned()),
            ])),
            RVal::AltRep(ab) => EvalOutput::vis(RVal::chr_vec(vec![
                Some(ab.vec.package_name.clone()),
                Some(ab.vec.class_name.clone()),
            ])),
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
            | RVal::WeakRef(_) => EvalOutput::vis(RVal::Null),
        }
    }

    /// Evaluates `.rook_constant_rep(val, n)` returning an `O(1)` [`rook_rt_ffi::ConstantRepAltRep`].
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// [`RVal::AltRep`] [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-scalar `val`, invalid `n`, or 32-bit `E0906` errors.
    pub(super) fn eval_rook_constant_rep(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let val = Self::arg_by_tag_or_pos(args, "val", 0).unwrap_or(&RVal::Null);
        let n_arg = Self::arg_by_tag_or_pos(args, "n", 1).unwrap_or(&RVal::Null);
        let count = parse_nonneg_u64_len(n_arg)?;
        let RVal::Atomic(vb) = val else {
            return Err(rt_err(".rook_constant_rep requires a scalar atomic value").into());
        };
        if vb.storage.len() != 1 {
            return Err(rt_err(".rook_constant_rep requires a length-1 scalar value").into());
        }
        let (scalar, elem_bytes) = match &vb.storage {
            AtomicStorage::Logical(v) => (
                ConstantRepScalar::Logical(v.first().copied().unwrap_or(RLogical::Na)),
                4_u64,
            ),
            AtomicStorage::Integer(v) => (
                ConstantRepScalar::Int(v.first().copied().unwrap_or(RInteger::NA)),
                4_u64,
            ),
            AtomicStorage::Double(v) => (
                ConstantRepScalar::Double(v.first().copied().unwrap_or(RDouble::NA)),
                8_u64,
            ),
            AtomicStorage::Character(v) => (
                ConstantRepScalar::Character(v.first().cloned().flatten()),
                8_u64,
            ),
            AtomicStorage::Raw(_) | AtomicStorage::Complex(_) => {
                return Err(rt_err(
                    ".rook_constant_rep supports logical, integer, double, and character scalars",
                )
                .into());
            }
        };
        self.check_long_vector_allowed(count, elem_bytes)?;
        let vec = self.altrep_registry.make_constant_rep(scalar, count);
        Ok(EvalOutput::vis(RVal::AltRep(Rc::new(AltRepBox::new(vec)))))
    }

    /// Evaluates `.rook_deferred_coerce(x, target = "character")` returning a lazy [`DeferredCoerceAltRep`].
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// [`RVal::AltRep`] [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-integer `x`, invalid `target`, or 32-bit `E0906` errors.
    pub(super) fn eval_rook_deferred_coerce(
        &mut self,
        args: &[(Option<String>, RVal)],
    ) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let target_str = Self::arg_by_tag_or_pos(args, "target", 1)
            .and_then(|v| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_else(|| "character".to_owned());
        let target = match target_str.as_str() {
            "double" | "numeric" => DeferredCoerceTarget::ToDouble,
            "character" => DeferredCoerceTarget::ToCharacter,
            _ => {
                return Err(rt_err(
                    "target must be \"character\" or \"double\" in .rook_deferred_coerce",
                )
                .into());
            }
        };
        match x {
            RVal::CompactSeq(seq, ..) => {
                self.check_long_vector_allowed(seq.len, 8)?;
                let vec = self
                    .altrep_registry
                    .make_deferred_coerce(DeferredCoerceAltRep::from_seq(*seq, target));
                Ok(EvalOutput::vis(RVal::AltRep(Rc::new(AltRepBox::new(vec)))))
            }
            RVal::Atomic(vb) => {
                let AtomicStorage::Integer(iv) = &vb.storage else {
                    return Err(rt_err(
                        ".rook_deferred_coerce requires an integer vector or compact sequence",
                    )
                    .into());
                };
                let vec = self.altrep_registry.make_deferred_coerce(
                    DeferredCoerceAltRep::from_int_buffer(Rc::from(iv.as_slice()), target),
                );
                Ok(EvalOutput::vis(RVal::AltRep(Rc::new(AltRepBox::new(vec)))))
            }
            RVal::Null
            | RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::AltRep(_)
            | RVal::List(_)
            | RVal::Call(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => Err(rt_err(
                ".rook_deferred_coerce requires an integer vector or compact sequence",
            )
            .into()),
        }
    }

    /// Evaluates `.rook_slice_view(x)` wrapping a `double`, `integer`, or little-endian `raw` byte vector
    /// into a zero-copy [`ReadOnlySliceViewAltRep`].
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    ///
    /// # Returns
    /// [`RVal::AltRep`] [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates unsupported storage kind or unaligned raw byte length errors.
    pub(super) fn eval_rook_slice_view(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let RVal::Atomic(vb) = x else {
            return Err(
                rt_err(".rook_slice_view requires a double, integer, or raw vector").into(),
            );
        };
        match &vb.storage {
            AtomicStorage::Double(ds) => Ok(EvalOutput::vis(
                self.make_slice_view_f64_rval(Rc::from(ds.as_slice())),
            )),
            AtomicStorage::Integer(is) => Ok(EvalOutput::vis(
                self.make_slice_view_i32_rval(Rc::from(is.as_slice())),
            )),
            AtomicStorage::Raw(bs) => Ok(EvalOutput::vis(
                self.make_mmap_f64_bytes_rval(Rc::from(bs.as_slice()))?,
            )),
            AtomicStorage::Logical(_) | AtomicStorage::Complex(_) | AtomicStorage::Character(_) => {
                Err(rt_err(".rook_slice_view requires a double, integer, or raw vector").into())
            }
        }
    }
}
