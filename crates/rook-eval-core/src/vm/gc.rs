// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Iterative mark-and-sweep garbage collector for cyclic lexical environments and lazy promises.

use super::{HandlerEntry, MIN_GC_THRESHOLD, PromiseStatus, VarSlot, Vm};
use crate::core_types::{RefFieldSpec, extract_extptr_id};
use crate::fast_ir::FastExecStack;
use crate::hooks_srcref::{FinalizerTarget, PendingFinalizerCall};
use crate::oop::S3MethodCache;
use crate::value::{EvalFlow, ExtPtrBox, FlowResult, RAttrs, RVal};
use std::collections::BTreeSet;
use std::rc::Rc;

/// Worklist node processed during iterative mark-sweep tracing.
pub enum GcWorkItem {
    /// Arena index in `Vm::envs`.
    Env(
        /// Validated `Vm::envs` slot index.
        usize,
    ),
    /// Arena index in `Vm::promises`.
    Prom(
        /// Validated `Vm::promises` slot index.
        usize,
    ),
    /// Reachable [`RVal`] value node.
    Val(
        /// Grey [`RVal`] payload.
        RVal,
    ),
}

/// Iterative mark-sweep state used by [`Vm::collect_garbage`].
pub struct GcMarker {
    /// Per-environment mark bit.
    marked_envs: Vec<bool>,
    /// Per-promise mark bit.
    marked_proms: Vec<bool>,
    /// Reachable 1-based `ExternalPtr` table ids.
    marked_extptrs: BTreeSet<u32>,
    /// Reachable 1-based `WeakRefId` raw handles.
    marked_weakrefs: BTreeSet<u32>,
    /// Unified grey worklist.
    work: Vec<GcWorkItem>,
}

impl GcMarker {
    /// Returns `true` when a weak-reference key (`Env` or `ExternalPtr`) is marked reachable.
    ///
    /// # Arguments
    /// * `key` - Weak-reference key [`RVal`].
    ///
    /// # Returns
    /// `true` iff `key` is currently marked.
    fn is_weakref_key_marked(&self, key: &RVal) -> bool {
        if let RVal::Env(eid) = key {
            return usize::try_from(*eid)
                .ok()
                .and_then(|i| self.marked_envs.get(i))
                .copied()
                .unwrap_or(false);
        }
        extract_extptr_id(key).is_some_and(|id| self.marked_extptrs.contains(&id))
    }

    /// Pushes `val` onto the grey worklist.
    ///
    /// # Arguments
    /// * `val` - Reachable [`RVal`].
    fn push_val(&mut self, val: RVal) {
        self.work.push(GcWorkItem::Val(val));
    }

    /// Marks environment `eid` and pushes its index onto `work` if not previously marked.
    ///
    /// # Arguments
    /// * `eid` - Environment id to mark.
    fn mark_env(&mut self, eid: u32) {
        let _ = usize::try_from(eid)
            .ok()
            .and_then(|i| self.marked_envs.get_mut(i).map(|bit| (i, bit)))
            .map(|(i, bit)| {
                if !*bit {
                    *bit = true;
                    self.work.push(GcWorkItem::Env(i));
                }
            });
    }

    /// Marks promise `pid` and pushes its index onto `work` if not previously marked.
    ///
    /// # Arguments
    /// * `pid` - Promise id to mark.
    fn mark_prom(&mut self, pid: u32) {
        let _ = usize::try_from(pid)
            .ok()
            .and_then(|i| self.marked_proms.get_mut(i).map(|bit| (i, bit)))
            .map(|(i, bit)| {
                if !*bit {
                    *bit = true;
                    self.work.push(GcWorkItem::Prom(i));
                }
            });
    }

    /// Expands immediate child environments and [`RVal`]s of `val` into `self.work`.
    ///
    /// # Arguments
    /// * `val` - Grey [`RVal`] popped from `work`.
    fn push_rval_children(&mut self, val: RVal) {
        match val {
            RVal::Env(eid) => self.mark_env(eid),
            RVal::Closure(cl) => {
                self.mark_env(cl.env_id);
                self.push_val(cl.body.clone());
                for p in &cl.params {
                    if let Some(ref def_e) = p.default_expr {
                        self.push_val(def_e.clone());
                    }
                }
                if let Some(ref plan) = cl.fast_plan {
                    for c in &plan.consts {
                        self.push_val(c.clone());
                    }
                }
                for c in cl.attrs.custom.values() {
                    self.push_val(c.clone());
                }
            }
            RVal::List(lb) => {
                for e in &lb.elems {
                    self.push_val(e.clone());
                }
                for c in lb.attrs.custom.values() {
                    self.push_val(c.clone());
                }
            }
            RVal::Call(lc) => {
                self.push_val(lc.head.clone());
                for (_, a) in &lc.args {
                    self.push_val(a.clone());
                }
                for c in lc.attrs.custom.values() {
                    self.push_val(c.clone());
                }
            }
            RVal::Atomic(vb) => {
                for c in vb.attrs.custom.values() {
                    self.push_val(c.clone());
                }
            }
            RVal::CompactSeq(_, _, attrs) => {
                for c in attrs.custom.values() {
                    self.push_val(c.clone());
                }
            }
            RVal::AltRep(ab) => {
                for c in ab.attrs.custom.values() {
                    self.push_val(c.clone());
                }
            }
            RVal::S4(s4) => {
                for s in s4.slots.values() {
                    self.push_val(s.clone());
                }
            }
            RVal::ExternalPtr(ep) => {
                if self.marked_extptrs.insert(ep.id) {
                    let _ = ep.obj.as_ref().map(|obj| {
                        let st = obj.state.borrow();
                        self.push_val(st.tag.clone());
                        self.push_val(st.prot.clone());
                    });
                }
                for c in ep.attrs.custom.values() {
                    self.push_val(c.clone());
                }
            }
            RVal::WeakRef(wid) => {
                let _ = self.marked_weakrefs.insert(wid.raw());
            }
            RVal::Null | RVal::MissingArg | RVal::Symbol(_) | RVal::Builtin(_) => {}
        }
    }
}

impl Vm {
    /// Returns `true` when `res` carries a value or condition transfer that could retain an `EnvSlot`.
    ///
    /// # Arguments
    /// * `res` - Completed closure evaluation [`FlowResult`].
    ///
    /// # Returns
    /// `true` when `frame_env` must wait for mark-sweep tracing rather than immediate recycling.
    #[must_use]
    pub(super) fn flow_may_retain_env(res: &FlowResult) -> bool {
        match res {
            Ok(out) | Err(EvalFlow::Return(out)) => match &out.value {
                RVal::Null
                | RVal::MissingArg
                | RVal::Symbol(_)
                | RVal::Builtin(_)
                | RVal::WeakRef(_) => false,
                RVal::Atomic(vb) => !vb.attrs.custom.is_empty(),
                RVal::CompactSeq(_, _, attrs) => !attrs.custom.is_empty(),
                RVal::AltRep(ab) => !ab.attrs.custom.is_empty(),
                RVal::Env(_)
                | RVal::Closure(_)
                | RVal::List(_)
                | RVal::Call(_)
                | RVal::S4(_)
                | RVal::ExternalPtr(_) => true,
            },
            Err(
                EvalFlow::TailCall(_)
                | EvalFlow::ExitingCatch { .. }
                | EvalFlow::RestartJump { .. },
            ) => true,
            Err(
                EvalFlow::Break | EvalFlow::Next | EvalFlow::AbortToTopLevel | EvalFlow::Error(_),
            ) => false,
        }
    }

    /// Appends any `RVal` references carried inside `res` into `roots`.
    ///
    /// # Arguments
    /// * `res` - In-flight [`FlowResult`].
    /// * `roots` - Destination temporary root vector.
    fn collect_flow_roots<'a>(res: &'a FlowResult, roots: &mut Vec<&'a RVal>) {
        match res {
            Ok(out) | Err(EvalFlow::Return(out)) => roots.push(&out.value),
            Err(EvalFlow::TailCall(tc)) => {
                roots.push(&tc.callee_rval);
                roots.extend(tc.args.iter().map(|(_, v)| v));
            }
            Err(EvalFlow::ExitingCatch {
                handler_fn,
                condition,
                ..
            }) => {
                roots.push(handler_fn);
                roots.push(condition);
            }
            Err(EvalFlow::RestartJump { args, .. }) => {
                roots.extend(args.iter());
            }
            Err(
                EvalFlow::Break | EvalFlow::Next | EvalFlow::AbortToTopLevel | EvalFlow::Error(_),
            ) => {}
        }
    }

    /// Returns `true` when live environments or promises have reached `self.next_gc_threshold`.
    ///
    /// # Returns
    /// `true` when automatic garbage collection should trigger.
    #[must_use]
    pub const fn should_collect_garbage(&self) -> bool {
        let live_envs = self.envs.len().saturating_sub(self.free_env_ids.len());
        let live_proms = self
            .promises
            .len()
            .saturating_sub(self.free_promise_ids.len());
        live_envs >= self.next_gc_threshold || live_proms >= self.next_gc_threshold
    }

    /// Runs [`Self::collect_garbage`] rooted with `res` whenever [`Self::should_collect_garbage`] holds.
    ///
    /// # Arguments
    /// * `res` - In-flight [`FlowResult`] returned from a popped call frame.
    pub fn maybe_collect_garbage_with_flow(&mut self, res: &FlowResult) {
        if self.should_collect_garbage() {
            let mut roots = Vec::with_capacity(2);
            Self::collect_flow_roots(res, &mut roots);
            self.collect_garbage(&roots);
            if res.is_ok() && !self.pending_finalizers.is_empty() {
                let _ = self.drain_pending_finalizers();
            }
        }
    }

    /// Runs [`Self::collect_garbage`] rooted with both `res` and `stack` whenever [`Self::should_collect_garbage`] holds.
    ///
    /// # Arguments
    /// * `res` - In-flight [`FlowResult`] returned from a dynamic call inside `exec_fast_plan`.
    /// * `stack` - Active [`FastExecStack`] whose slots and registers must remain rooted.
    pub fn maybe_collect_garbage_with_fast_stack(
        &mut self,
        res: &FlowResult,
        stack: &FastExecStack,
    ) {
        if self.should_collect_garbage() {
            let mut roots = Vec::with_capacity(
                stack
                    .local_slots
                    .len()
                    .saturating_add(stack.virt_regs.len())
                    .saturating_add(2),
            );
            Self::collect_flow_roots(res, &mut roots);
            roots.extend(stack.local_slots.iter().flatten());
            for reg in &stack.virt_regs {
                if !matches!(reg, RVal::Null) {
                    roots.push(reg);
                }
            }
            self.collect_garbage(&roots);
        }
    }

    /// Performs an iterative worklist mark-sweep garbage collection over `self.envs`, `self.promises`,
    /// `self.ffi_extptrs`, `self.weakrefs` (ephemeron propagation), and `self.finalizers`.
    ///
    /// # Arguments
    /// * `extra_roots` - Additional in-flight [`RVal`] references to treat as GC roots.
    pub fn collect_garbage(&mut self, extra_roots: &[&RVal]) {
        let mut marker = GcMarker {
            marked_envs: vec![false; self.envs.len()],
            marked_proms: vec![false; self.promises.len()],
            marked_extptrs: BTreeSet::new(),
            marked_weakrefs: BTreeSet::new(),
            work: Vec::new(),
        };
        self.seed_gc_roots(&mut marker, extra_roots);
        self.trace_gc_worklists(&mut marker);
        self.propagate_ephemeron_weakrefs(&mut marker);
        self.enqueue_dying_finalizers(&mut marker);
        self.sweep_unmarked_arenas(&marker);
    }

    /// Propagates ephemeron weak-reference values until fixed point (`wr` AND `wr.key` both marked).
    ///
    /// # Arguments
    /// * `marker` - Active [`GcMarker`] state.
    fn propagate_ephemeron_weakrefs(&self, marker: &mut GcMarker) {
        let mut propagated_weakrefs: BTreeSet<u32> = BTreeSet::new();
        loop {
            let mut changed = false;
            for wr in &self.weakrefs {
                if !wr.fired
                    && marker.marked_weakrefs.contains(&wr.id.raw())
                    && marker.is_weakref_key_marked(&wr.key)
                    && !matches!(wr.value, RVal::Null)
                    && propagated_weakrefs.insert(wr.id.raw())
                {
                    marker.push_val(wr.value.clone());
                    changed = true;
                }
            }
            if !changed {
                break;
            }
            self.trace_gc_worklists(marker);
        }
    }

    /// Enqueues dying `reg.finalizer` and weak-reference finalizers into `self.pending_finalizers`,
    /// rescuing their arguments so post-sweep callbacks execute safely outside mark-sweep.
    ///
    /// # Arguments
    /// * `marker` - Active [`GcMarker`] state.
    fn enqueue_dying_finalizers(&mut self, marker: &mut GcMarker) {
        let mut rescued_vals: Vec<RVal> = Vec::new();
        let mut extptrs_to_detach: BTreeSet<u32> = BTreeSet::new();
        let mut queued_calls: Vec<PendingFinalizerCall> = Vec::new();

        for idx in 0..self.finalizers.len() {
            let maybe_target = self
                .finalizers
                .get(idx)
                .filter(|f| !f.fired)
                .map(|f| (f.target, f.callback.clone(), f.saved_attrs.clone()));
            if let Some((target, callback, saved_attrs)) = maybe_target {
                match target {
                    FinalizerTarget::Env(egen) => {
                        let dead_env = self.resolve_env_gen(egen).is_some_and(|_| {
                            !marker
                                .marked_envs
                                .get(egen.index())
                                .copied()
                                .unwrap_or(false)
                        });
                        if dead_env {
                            let _ = self.finalizers.get_mut(idx).map(|f_mut| f_mut.fired = true);
                            let arg = RVal::Env(egen.slot);
                            rescued_vals.push(arg.clone());
                            queued_calls.push(PendingFinalizerCall { callback, arg });
                        }
                    }
                    FinalizerTarget::ExtPtr(ext_id) => {
                        if !marker.marked_extptrs.contains(&ext_id) {
                            let _ = self.finalizers.get_mut(idx).map(|f_mut| f_mut.fired = true);
                            let _ = extptrs_to_detach.insert(ext_id);
                            let arg = RVal::ExternalPtr(Rc::new(ExtPtrBox {
                                id: ext_id,
                                obj: self.ffi_extptrs.get(ext_id).cloned(),
                                attrs: saved_attrs,
                            }));
                            rescued_vals.push(arg.clone());
                            queued_calls.push(PendingFinalizerCall { callback, arg });
                        }
                    }
                }
            }
        }
        self.enqueue_dying_weakref_finalizers(
            marker,
            &mut rescued_vals,
            &mut extptrs_to_detach,
            &mut queued_calls,
        );
        for ext_id in extptrs_to_detach {
            let _ = self.ffi_extptrs.detach_without_c_finalize(ext_id);
        }
        if !rescued_vals.is_empty() {
            for rv in rescued_vals {
                marker.push_val(rv);
            }
            self.trace_gc_worklists(marker);
        }
        self.pending_finalizers.extend(queued_calls);
    }

    /// Clears dead weak-reference entries and queues any attached R finalizers.
    ///
    /// # Arguments
    /// * `marker` - Active [`GcMarker`] state.
    /// * `rescued_vals` - Rescued target values to re-mark before sweep.
    /// * `extptrs_to_detach` - External pointer ids detached for deferred C finalization.
    /// * `queued_calls` - Destination finalizer call buffer.
    fn enqueue_dying_weakref_finalizers(
        &mut self,
        marker: &GcMarker,
        rescued_vals: &mut Vec<RVal>,
        extptrs_to_detach: &mut BTreeSet<u32>,
        queued_calls: &mut Vec<PendingFinalizerCall>,
    ) {
        for wr_idx in 0..self.weakrefs.len() {
            let dead_key = self
                .weakrefs
                .get(wr_idx)
                .is_some_and(|wr| !wr.fired && !marker.is_weakref_key_marked(&wr.key));
            if dead_key {
                let maybe_fin = self.weakrefs.get_mut(wr_idx).and_then(|wr_mut| {
                    wr_mut.fired = true;
                    let dying_key = core::mem::replace(&mut wr_mut.key, RVal::Null);
                    wr_mut.value = RVal::Null;
                    wr_mut.finalizer.take().map(|cb| (cb, dying_key))
                });
                if let Some((cb, dying_key)) = maybe_fin {
                    let final_arg = if let Some(ext_id) = extract_extptr_id(&dying_key) {
                        let _ = extptrs_to_detach.insert(ext_id);
                        RVal::ExternalPtr(Rc::new(ExtPtrBox {
                            id: ext_id,
                            obj: self.ffi_extptrs.get(ext_id).cloned(),
                            attrs: dying_key.attrs().cloned().unwrap_or_default(),
                        }))
                    } else {
                        dying_key
                    };
                    rescued_vals.push(final_arg.clone());
                    queued_calls.push(PendingFinalizerCall {
                        callback: cb,
                        arg: final_arg,
                    });
                }
            }
        }
    }

    /// Seeds `marker` with permanent environments, active stacks, OOP tables, and `extra_roots`.
    ///
    /// # Arguments
    /// * `marker` - Mutable [`GcMarker`] state.
    /// * `extra_roots` - Caller-supplied root [`RVal`] slice.
    fn seed_gc_roots(&self, marker: &mut GcMarker, extra_roots: &[&RVal]) {
        marker.mark_env(Self::EMPTY_ENV);
        marker.mark_env(Self::BASE_ENV);
        marker.mark_env(Self::GLOBAL_ENV);
        self.namespaces.mark_gc_roots(|eid| marker.mark_env(eid));
        self.seed_call_and_handler_roots(marker);
        self.seed_oop_and_finalizer_roots(marker);

        for (idx, prom) in self.promises.iter().enumerate() {
            if self.live_promise_bitmap.get(idx).copied().unwrap_or(false)
                && matches!(prom.state, PromiseStatus::UnderEvaluation)
            {
                marker.mark_prom(u32::try_from(idx).unwrap_or(0));
            }
        }
        for &root in extra_roots {
            marker.push_val(root.clone());
        }
    }

    /// Seeds `marker` from `call_stack`, `handler_stack`, and `restart_stack`.
    ///
    /// # Arguments
    /// * `marker` - Mutable [`GcMarker`] state.
    fn seed_call_and_handler_roots(&self, marker: &mut GcMarker) {
        for frame in &self.call_stack {
            marker.mark_env(frame.env_id);
            marker.push_val(frame.func.clone());
            marker.push_val(frame.call_expr.clone());
            marker
                .work
                .extend(frame.on_exit.iter().cloned().map(GcWorkItem::Val));
            if let Some(ref sr) = frame.srcref {
                marker.push_val(sr.clone());
            }
            if let Some(ref ctx) = frame.s3_ctx {
                marker.mark_env(ctx.search_env);
                marker.work.extend(
                    ctx.forwarded_args
                        .iter()
                        .map(|(_, v)| GcWorkItem::Val(v.clone())),
                );
            }
            if let Some(ref s4c) = frame.s4_ctx {
                marker.mark_env(s4c.search_env);
                marker.work.extend(
                    s4c.forwarded_args
                        .iter()
                        .map(|(_, v)| GcWorkItem::Val(v.clone())),
                );
                marker.work.extend(
                    s4c.remaining_chain
                        .iter()
                        .map(|(_, f)| GcWorkItem::Val(f.clone())),
                );
            }
        }
        for handler in &self.handler_stack {
            match handler {
                HandlerEntry::Exiting { handlers, .. } => {
                    marker
                        .work
                        .extend(handlers.values().cloned().map(GcWorkItem::Val));
                }
                HandlerEntry::Calling { handlers, env_id } => {
                    marker.mark_env(*env_id);
                    marker
                        .work
                        .extend(handlers.values().cloned().map(GcWorkItem::Val));
                }
            }
        }
        for restart in &self.restart_stack {
            let _ = restart
                .handler_fn
                .as_ref()
                .map(|h| marker.push_val(h.clone()));
        }
    }

    /// Seeds `marker` from S3/S4/RefClass registries, options, pinned values, and finalizer callbacks.
    ///
    /// # Arguments
    /// * `marker` - Mutable [`GcMarker`] state.
    fn seed_oop_and_finalizer_roots(&self, marker: &mut GcMarker) {
        marker
            .work
            .extend(self.s3_registry.values().cloned().map(GcWorkItem::Val));
        marker
            .work
            .extend(self.options.values().cloned().map(GcWorkItem::Val));
        for s4_cls in self.s4_classes.values() {
            marker
                .work
                .extend(s4_cls.prototype.values().cloned().map(GcWorkItem::Val));
            if let Some(ref vfn) = s4_cls.validity {
                marker.push_val(vfn.clone());
            }
        }
        for s4_gen in self.s4_generics.values() {
            marker.work.extend(
                s4_gen
                    .methods
                    .iter()
                    .map(|m| GcWorkItem::Val(m.method_fn.clone())),
            );
            if let Some(ref dfn) = s4_gen.default_fn {
                marker.push_val(dfn.clone());
            }
        }
        for cdef in self.s4_coercions.values() {
            marker.push_val(cdef.def_fn.clone());
            if let Some(ref rfn) = cdef.replace_fn {
                marker.push_val(rfn.clone());
            }
        }
        for rdef in self.ref_classes.values() {
            marker.mark_env(rdef.defining_env);
            for fspec in rdef.fields.values() {
                if let RefFieldSpec::ActiveAccessor(acc) = fspec {
                    marker.push_val(acc.clone());
                }
            }
            marker
                .work
                .extend(rdef.direct_methods.values().cloned().map(GcWorkItem::Val));
            marker.work.extend(
                rdef.methods
                    .values()
                    .map(|(_, f)| GcWorkItem::Val(f.clone())),
            );
        }
        marker
            .work
            .extend(self.gc_pinned_rvals.iter().cloned().map(GcWorkItem::Val));
        for fin in &self.finalizers {
            if !fin.fired {
                marker.push_val(fin.callback.clone());
            }
        }
        for wr in &self.weakrefs {
            if !wr.fired
                && let Some(ref cb) = wr.finalizer
            {
                marker.push_val(cb.clone());
            }
        }
        for pending in &self.pending_finalizers {
            marker.push_val(pending.callback.clone());
            marker.push_val(pending.arg.clone());
        }
    }

    /// Drains `marker.work` iteratively until transitive closure over environments, promises,
    /// and [`RVal`] graphs is reached.
    ///
    /// # Arguments
    /// * `marker` - Mutable [`GcMarker`] state.
    fn trace_gc_worklists(&self, marker: &mut GcMarker) {
        while let Some(item) = marker.work.pop() {
            match item {
                GcWorkItem::Env(idx) => {
                    let _ = self.envs.get(idx).map(|env| {
                        let _ = env.parent.map(|p| marker.mark_env(p));
                        for attr_v in env.env_attrs.custom.values() {
                            marker.push_val(attr_v.clone());
                        }
                        for vs in env.bindings.values() {
                            match vs {
                                VarSlot::Eager(v) | VarSlot::ActiveBinding { func: v, .. } => {
                                    marker.push_val(v.clone());
                                }
                                VarSlot::Promise { pid, .. } => marker.mark_prom(*pid),
                                VarSlot::Dots(list) => {
                                    for &(_, pid) in list {
                                        marker.mark_prom(pid);
                                    }
                                }
                                VarSlot::Missing => {}
                            }
                        }
                    });
                }
                GcWorkItem::Prom(idx) => {
                    let _ = self.promises.get(idx).map(|entry| {
                        marker.mark_env(entry.env_id);
                        marker.push_val(entry.expr.clone());
                        if let PromiseStatus::Evaluated(ref v) = entry.state {
                            marker.push_val(v.clone());
                        }
                    });
                }
                GcWorkItem::Val(val) => marker.push_rval_children(val),
            }
        }
    }

    /// Sweeps unmarked entries in `self.envs` (`>= 3`) and `self.promises`, updating free lists
    /// and `self.next_gc_threshold`.
    ///
    /// # Arguments
    /// * `marker` - Completed [`GcMarker`] state.
    fn sweep_unmarked_arenas(&mut self, marker: &GcMarker) {
        self.s3_cache = S3MethodCache::default();
        let mut live_envs: usize = 3;
        for idx in 3..self.envs.len() {
            if self.live_env_bitmap.get(idx).copied().unwrap_or(false) {
                if marker.marked_envs.get(idx).copied().unwrap_or(false) {
                    live_envs = live_envs.saturating_add(1);
                } else {
                    let _ = self.envs.get_mut(idx).map(|slot| {
                        slot.parent = None;
                        slot.bindings.clear();
                        slot.is_sealed = false;
                        slot.is_locked = false;
                        slot.locked_bindings.clear();
                        slot.env_attrs = RAttrs::default();
                        slot.label = None;
                    });
                    let _ = self.live_env_bitmap.get_mut(idx).map(|live| *live = false);
                    let _ = self
                        .env_generations
                        .get_mut(idx)
                        .map(|g| *g = g.saturating_add(1));
                    self.free_env_ids.push(u32::try_from(idx).unwrap_or(0));
                }
            }
        }

        let mut live_proms: usize = 0;
        for idx in 0..self.promises.len() {
            if self.live_promise_bitmap.get(idx).copied().unwrap_or(false) {
                if marker.marked_proms.get(idx).copied().unwrap_or(false) {
                    live_proms = live_proms.saturating_add(1);
                } else {
                    let _ = self.promises.get_mut(idx).map(|slot| {
                        slot.expr = RVal::Null;
                        slot.env_id = Self::EMPTY_ENV;
                        slot.state = PromiseStatus::Evaluated(RVal::Null);
                    });
                    let _ = self
                        .live_promise_bitmap
                        .get_mut(idx)
                        .map(|live| *live = false);
                    let _ = self
                        .promise_generations
                        .get_mut(idx)
                        .map(|g| *g = g.saturating_add(1));
                    self.free_promise_ids.push(u32::try_from(idx).unwrap_or(0));
                }
            }
        }

        self.ffi_extptrs
            .sweep_unmarked(|id| marker.marked_extptrs.contains(&id));
        self.gc_collections = self.gc_collections.saturating_add(1);
        self.next_gc_threshold = live_envs
            .max(live_proms)
            .saturating_mul(2)
            .max(MIN_GC_THRESHOLD);
    }
}
