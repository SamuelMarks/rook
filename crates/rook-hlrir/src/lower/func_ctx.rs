// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Per-function SSA context, lexical binding / `!hlrir.env` slot management, promise thunks,
//! closure capture lowering, and canonical replacement lowering (`rook-hlrir::lower::func_ctx`).

use super::{ModuleLowerer, SsaSlot};
use crate::ir::{HlCallee, HlOp, HlScalar, HlSubsetKind, HlType, ValId};
use rook_ast::{AssignOp, ExprKind};
use rook_core::{
    BindingId, BlockId, ExprId, FuncId, InternedStr, RegionId, ScopeId, Span, SymbolId,
};
use rook_sema::{
    CanonicalReplacement, CowState, NaState, ObjectState, RDataType, RTypeLattice,
    ReplacementAccessor, ReplacementTempId, ScopePurity,
};
use std::collections::BTreeMap;

/// Per-function/per-region SSA builder lowering resolved AST expressions into basic blocks.
pub(super) struct FuncLowerCtx<'m, 'a> {
    /// Parent [`ModuleLowerer`].
    pub(super) ml: &'m mut ModuleLowerer<'a>,
    /// Owning function/global [`ScopeId`].
    pub(super) frame_scope: ScopeId,
    /// Current active [`BlockId`].
    pub(super) cur_bb: BlockId,
    /// Ordered blocks accumulated for the current region.
    pub(super) region_blocks: Vec<BlockId>,
    /// Materialized `!hlrir.env` [`ValId`] when `purity == ScopePurity::DynamicNseEscape` (or on demand).
    pub(super) env_val: Option<ValId>,
    /// Active SSA bindings (`BindingId -> (SsaSlot, HlType)`).
    pub(super) ssa_vars: BTreeMap<BindingId, (SsaSlot, HlType)>,
    /// Active `_` pipe placeholder stack `(ValId, HlType)`.
    pub(super) pipe_vals: Vec<(ValId, HlType)>,
}

impl<'m, 'a> FuncLowerCtx<'m, 'a> {
    /// Creates a new [`FuncLowerCtx`] positioned at `entry_bb`.
    ///
    /// # Arguments
    /// * `ml` - Parent [`ModuleLowerer`].
    /// * `frame_scope` - Function or global [`ScopeId`].
    /// * `purity` - [`ScopePurity`] of `frame_scope`.
    /// * `entry_bb` - Entry [`BlockId`].
    ///
    /// # Returns
    /// Initialized [`FuncLowerCtx`].
    pub(super) fn new(
        ml: &'m mut ModuleLowerer<'a>,
        frame_scope: ScopeId,
        purity: ScopePurity,
        entry_bb: BlockId,
    ) -> Self {
        let mut ctx = Self {
            ml,
            frame_scope,
            cur_bb: entry_bb,
            region_blocks: vec![entry_bb],
            env_val: None,
            ssa_vars: BTreeMap::new(),
            pipe_vals: Vec::new(),
        };
        if purity == ScopePurity::DynamicNseEscape {
            let env = ctx.emit_one(HlType::Env, HlOp::EnvAlloc, None);
            ctx.env_val = Some(env);
        }
        ctx
    }

    /// Registers an entry formal parameter or captured upvalue in `self.ssa_vars` (and `env_val` if NSE).
    ///
    /// # Arguments
    /// * `bid` - Parameter/upvalue [`BindingId`].
    /// * `slot` - Initial [`SsaSlot`].
    /// * `ty` - Parameter [`HlType`].
    /// * `inner_lat` - Underlying value [`RTypeLattice`].
    pub(super) fn register_initial_param(
        &mut self,
        bid: BindingId,
        slot: SsaSlot,
        ty: HlType,
        inner_lat: RTypeLattice,
    ) {
        if let Some(env) = self.env_val {
            let sym = self.ml.binding_meta(bid).0;
            let eager_val = match slot {
                SsaSlot::Eager(v) => v,
                SsaSlot::LazyPromise(pv) => self.emit_one(
                    HlType::Tensor(inner_lat),
                    HlOp::PromiseForce { promise: pv },
                    None,
                ),
            };
            self.emit_no_result(
                HlOp::EnvStore {
                    env,
                    sym,
                    value: eager_val,
                    is_super: false,
                },
                None,
            );
        } else {
            self.ssa_vars.insert(bid, (slot, ty));
        }
    }

    /// Finalizes `self.region_blocks` into an [`crate::ir::HlRegion`] in `self.ml.module`.
    ///
    /// # Returns
    /// Allocated [`RegionId`].
    pub(super) fn finish_region(self) -> RegionId {
        self.ml.module.alloc_region(self.region_blocks)
    }

    /// Emits a 1-result instruction into `self.cur_bb`.
    ///
    /// # Arguments
    /// * `ty` - Result [`HlType`].
    /// * `op` - [`HlOp`] payload.
    /// * `span` - Optional source [`Span`].
    ///
    /// # Returns
    /// Freshly defined result [`ValId`].
    pub(super) fn emit_one(&mut self, ty: HlType, op: HlOp, span: Option<Span>) -> ValId {
        let v = self.ml.module.fresh_val();
        let inst_id = self.ml.module.alloc_inst(vec![(v, ty)], op, span);
        self.ml.module.push_inst_to_block(self.cur_bb, inst_id);
        v
    }

    /// Emits a 0-result instruction (e.g., terminator or `EnvStore`) into `self.cur_bb`.
    ///
    /// # Arguments
    /// * `op` - [`HlOp`] payload.
    /// * `span` - Optional source [`Span`].
    pub(super) fn emit_no_result(&mut self, op: HlOp, span: Option<Span>) {
        let inst_id = self.ml.module.alloc_inst(Vec::new(), op, span);
        self.ml.module.push_inst_to_block(self.cur_bb, inst_id);
    }

    /// Emits a `ConstScalar` instruction inferring its exact scalar [`HlType`].
    ///
    /// # Arguments
    /// * `scalar` - [`HlScalar`] constant.
    /// * `span` - Optional source [`Span`].
    ///
    /// # Returns
    /// Defined [`ValId`].
    pub(super) fn emit_const_scalar(&mut self, scalar: HlScalar, span: Option<Span>) -> ValId {
        let (dt, na) = scalar.lattice_type_and_na();
        self.emit_one(
            HlType::scalar_tensor(dt, na),
            HlOp::ConstScalar(scalar),
            span,
        )
    }

    /// Ensures a `!hlrir.env` handle exists in `self.env_val` (allocating one at the region entry header).
    ///
    /// # Returns
    /// Active `!hlrir.env` [`ValId`].
    pub(super) fn ensure_env(&mut self) -> ValId {
        if let Some(e) = self.env_val {
            return e;
        }
        let e = self.ml.module.fresh_val();
        let inst_id = self
            .ml
            .module
            .alloc_inst(vec![(e, HlType::Env)], HlOp::EnvAlloc, None);
        let entry_bb = self.region_blocks.first().copied().unwrap_or(self.cur_bb);
        self.ml.module.prepend_inst_to_block(entry_bb, inst_id);
        self.env_val = Some(e);
        e
    }

    /// Looks up the inferred [`RTypeLattice`] for `expr` from `rook-sema` (defaulting to `top_any`).
    ///
    /// # Arguments
    /// * `expr` - Target [`ExprId`].
    ///
    /// # Returns
    /// Cloned [`RTypeLattice`].
    pub(super) fn expr_lattice(&self, expr: ExprId) -> RTypeLattice {
        self.ml
            .sema
            .expr_type(expr)
            .cloned()
            .unwrap_or_else(|_| RTypeLattice::top_any())
    }

    /// Emits a literal [`HlScalar`] returning `(ValId, HlType)`.
    ///
    /// # Arguments
    /// * `scalar` - Constant payload.
    /// * `sp` - Source [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    pub(super) fn lower_scalar_lit(
        &mut self,
        scalar: HlScalar,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let (dt, na) = scalar.lattice_type_and_na();
        let ty = HlType::scalar_tensor(dt, na);
        let v = self.emit_one(ty.clone(), HlOp::ConstScalar(scalar), sp);
        (v, ty)
    }

    /// Lowers a variable read via SSA slot (forcing lazy promises on demand) or `!hlrir.env`.
    ///
    /// # Arguments
    /// * `expr` - Identifier [`ExprId`].
    /// * `sym` - Variable [`SymbolId`].
    /// * `lat` - Inferred [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    pub(super) fn lower_ident_read(
        &mut self,
        expr: ExprId,
        sym: SymbolId,
        lat: RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let out_ty = HlType::Tensor(lat);
        if let Some(bid) = self
            .ml
            .sema
            .symbol_resolutions
            .get(&expr)
            .and_then(rook_sema::SymbolResolution::primary_binding)
            && let Some((slot, slot_ty)) = self.ssa_vars.get(&bid).cloned()
        {
            return match slot {
                SsaSlot::Eager(v) => (v, slot_ty),
                SsaSlot::LazyPromise(pv) => {
                    let forced =
                        self.emit_one(out_ty.clone(), HlOp::PromiseForce { promise: pv }, sp);
                    self.ssa_vars
                        .insert(bid, (SsaSlot::Eager(forced), out_ty.clone()));
                    (forced, out_ty)
                }
            };
        }
        let env = self.ensure_env();
        let v = self.emit_one(out_ty.clone(), HlOp::EnvLoad { env, sym }, sp);
        (v, out_ty)
    }

    /// Lowers simple assignments (`x <- rhs`, `x <<- rhs`) and complex `CanonicalReplacement` updates.
    ///
    /// # Arguments
    /// * `assign_expr` - Enclosing `Assign` [`ExprId`].
    /// * `op` - [`AssignOp`].
    /// * `lhs` - Syntactic LHS [`ExprId`].
    /// * `rhs` - Syntactic RHS [`ExprId`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(rhs_val, rhs_ty)` (matching R's rule that assignments evaluate to their RHS!).
    pub(super) fn lower_assign(
        &mut self,
        assign_expr: ExprId,
        op: AssignOp,
        lhs: ExprId,
        rhs: ExprId,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let (target, value) = if op.is_rightward() {
            (rhs, lhs)
        } else {
            (lhs, rhs)
        };
        let (rhs_val, rhs_ty) = self.lower_expr(value);

        if let Some(repl) = self.ml.sema.replacements.get(&assign_expr).cloned() {
            self.lower_replacement(&repl, rhs_val, &rhs_ty, sp);
            return (rhs_val, rhs_ty);
        }

        let target_kind = self.ml.expr_node(target).0;
        let sym = if let ExprKind::Ident { sym, .. } | ExprKind::String(sym) = target_kind {
            sym
        } else {
            self.ml.intern("_assign_tmp")
        };
        let bid = self
            .ml
            .sema
            .assign_bindings
            .get(&assign_expr)
            .copied()
            .unwrap_or(BindingId::MIN);
        self.write_binding((bid, sym), rhs_val, rhs_ty.clone(), op.is_super(), sp);
        (rhs_val, rhs_ty)
    }

    /// Executes a [`CanonicalReplacement`] plan (`x[i] <- v` or `f(g(x, i), j) <- v`) in SSA/Env form.
    ///
    /// # Arguments
    /// * `repl` - [`CanonicalReplacement`] plan from `rook-sema`.
    /// * `rhs_val` - Already-evaluated RHS [`ValId`].
    /// * `rhs_ty` - RHS [`HlType`].
    /// * `sp` - Optional [`Span`].
    fn lower_replacement(
        &mut self,
        repl: &CanonicalReplacement,
        rhs_val: ValId,
        rhs_ty: &HlType,
        sp: Option<Span>,
    ) {
        let (base_val, base_ty) =
            self.read_binding_for_update(repl.base_binding, repl.base_symbol, sp);
        let mut temps: BTreeMap<ReplacementTempId, (ValId, HlType)> = BTreeMap::new();
        temps.insert(repl.rhs_temp, (rhs_val, rhs_ty.clone()));

        let mut step_args: Vec<Vec<ValId>> = Vec::with_capacity(repl.steps.len());
        let mut cur_recv = base_val;
        for step in &repl.steps {
            let mut evaluated = Vec::with_capacity(step.extra_args.len());
            for extra in &step.extra_args {
                let v = match extra.evaluated {
                    Some((_tid, e)) => self.lower_expr(e).0,
                    None => self.emit_const_scalar(HlScalar::Null, sp),
                };
                evaluated.push(v);
            }
            if let Some(mid_tmp) = step.extracted_receiver {
                let mid_val =
                    self.emit_replacement_getter(&step.accessor, cur_recv, &evaluated, sp);
                temps.insert(mid_tmp, (mid_val, HlType::any_tensor()));
                cur_recv = mid_val;
            }
            step_args.push(evaluated);
        }

        let mut incoming_val = rhs_val;
        let mut final_ty = HlType::any_tensor();
        for (idx, step) in repl.steps.iter().enumerate().rev() {
            let recv = if idx == 0 {
                base_val
            } else {
                repl.steps
                    .get(idx.saturating_sub(1))
                    .and_then(|prev| prev.extracted_receiver)
                    .and_then(|tid| temps.get(&tid).map(|p| p.0))
                    .unwrap_or(base_val)
            };
            let args = step_args.get(idx).cloned().unwrap_or_default();
            let updated_ty = if idx == 0 {
                Self::promote_subassign_type(&base_ty, rhs_ty, &step.accessor)
            } else {
                HlType::any_tensor()
            };
            let updated = self.emit_replacement_setter(
                &step.accessor,
                (recv, &args),
                incoming_val,
                updated_ty.clone(),
                sp,
            );
            temps.insert(step.updated_result, (updated, updated_ty.clone()));
            incoming_val = updated;
            final_ty = updated_ty;
        }

        self.write_binding(
            (repl.base_binding, repl.base_symbol),
            incoming_val,
            final_ty,
            repl.is_super,
            sp,
        );
    }

    /// Computes the container [`HlType`] produced by a single-level `[<-` / `[[<-` subassignment.
    ///
    /// # Arguments
    /// * `base_ty` - Previous container [`HlType`].
    /// * `rhs_ty` - Assigned element [`HlType`].
    /// * `accessor` - [`ReplacementAccessor`].
    ///
    /// # Returns
    /// Updated container [`HlType`].
    fn promote_subassign_type(
        base_ty: &HlType,
        rhs_ty: &HlType,
        accessor: &ReplacementAccessor,
    ) -> HlType {
        let bl = base_ty
            .as_tensor()
            .cloned()
            .unwrap_or_else(RTypeLattice::top_any);
        let rl = rhs_ty
            .as_tensor()
            .cloned()
            .unwrap_or_else(RTypeLattice::top_any);
        if matches!(
            accessor,
            ReplacementAccessor::SubsetSingle | ReplacementAccessor::SubsetDouble
        ) && bl.object == ObjectState::GuaranteedUnclassed
            && rl.object == ObjectState::GuaranteedUnclassed
        {
            return HlType::Tensor(RTypeLattice {
                data_type: bl.data_type.promote_concat(rl.data_type),
                shape: bl.shape,
                na: bl.na.join(rl.na),
                object: ObjectState::GuaranteedUnclassed,
                cow: CowState::UniqueOwned,
            });
        }
        HlType::any_tensor()
    }

    /// Emits an intermediate getter operation for a nested [`ReplacementAccessor`].
    ///
    /// # Arguments
    /// * `acc` - [`ReplacementAccessor`].
    /// * `recv` - Receiver [`ValId`].
    /// * `extra_args` - Evaluated selector arguments.
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// Extracted intermediate [`ValId`].
    fn emit_replacement_getter(
        &mut self,
        acc: &ReplacementAccessor,
        recv: ValId,
        extra_args: &[ValId],
        sp: Option<Span>,
    ) -> ValId {
        let op = match acc {
            ReplacementAccessor::SubsetSingle => HlOp::Subset {
                kind: HlSubsetKind::Single,
                base: recv,
                indices: extra_args.to_vec(),
            },
            ReplacementAccessor::SubsetDouble => HlOp::Subset {
                kind: HlSubsetKind::Double,
                base: recv,
                indices: extra_args.to_vec(),
            },
            ReplacementAccessor::MemberDollar { field: f }
            | ReplacementAccessor::MemberSlot { slot: f } => {
                let f_val = self.emit_const_scalar(HlScalar::Str(InternedStr::Present(*f)), sp);
                let g_sym =
                    self.ml
                        .intern(if matches!(acc, ReplacementAccessor::MemberDollar { .. }) {
                            "$"
                        } else {
                            "@"
                        });
                HlOp::Call {
                    callee: HlCallee::Builtin(g_sym),
                    args: vec![recv, f_val],
                }
            }
            ReplacementAccessor::NamedCall { getter, .. }
            | ReplacementAccessor::NamespaceCall { getter, .. } => {
                let mut args = Vec::with_capacity(extra_args.len().saturating_add(1));
                args.push(recv);
                args.extend_from_slice(extra_args);
                HlOp::Call {
                    callee: HlCallee::Builtin(*getter),
                    args,
                }
            }
        };
        self.emit_one(HlType::any_tensor(), op, sp)
    }

    /// Emits a setter (`hlrir.subassign` or `<fn><-` call) for a [`ReplacementAccessor`] step.
    ///
    /// # Arguments
    /// * `acc` - [`ReplacementAccessor`].
    /// * `recv_args` - `(recv, extra_args)` container [`ValId`] and evaluated selector arguments.
    /// * `val` - Replacement value [`ValId`].
    /// * `out_ty` - Result [`HlType`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// Updated container [`ValId`].
    fn emit_replacement_setter(
        &mut self,
        acc: &ReplacementAccessor,
        recv_args: (ValId, &[ValId]),
        val: ValId,
        out_ty: HlType,
        sp: Option<Span>,
    ) -> ValId {
        let (recv, extra_args) = recv_args;
        let op = match acc {
            ReplacementAccessor::SubsetSingle => HlOp::Subassign {
                kind: HlSubsetKind::Single,
                base: recv,
                indices: extra_args.to_vec(),
                value: val,
                in_place: false,
            },
            ReplacementAccessor::SubsetDouble => HlOp::Subassign {
                kind: HlSubsetKind::Double,
                base: recv,
                indices: extra_args.to_vec(),
                value: val,
                in_place: false,
            },
            ReplacementAccessor::MemberDollar { field: f }
            | ReplacementAccessor::MemberSlot { slot: f } => {
                let f_val = self.emit_const_scalar(HlScalar::Str(InternedStr::Present(*f)), sp);
                let setter_sym =
                    self.ml
                        .intern(if matches!(acc, ReplacementAccessor::MemberDollar { .. }) {
                            "$<-"
                        } else {
                            "@<-"
                        });
                HlOp::Call {
                    callee: HlCallee::Builtin(setter_sym),
                    args: vec![recv, f_val, val],
                }
            }
            ReplacementAccessor::NamedCall { setter, .. }
            | ReplacementAccessor::NamespaceCall { setter, .. } => {
                let mut args = Vec::with_capacity(extra_args.len().saturating_add(2));
                args.push(recv);
                args.extend_from_slice(extra_args);
                args.push(val);
                HlOp::Call {
                    callee: HlCallee::Builtin(*setter),
                    args,
                }
            }
        };
        self.emit_one(out_ty, op, sp)
    }

    /// Reads the current container value of `bid` prior to a complex subassignment.
    ///
    /// # Arguments
    /// * `bid` - Target [`BindingId`].
    /// * `sym` - Variable [`SymbolId`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    pub(super) fn read_binding_for_update(
        &mut self,
        bid: BindingId,
        sym: SymbolId,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        if let Some((slot, ty)) = self.ssa_vars.get(&bid).cloned() {
            return match slot {
                SsaSlot::Eager(v) => (v, ty),
                SsaSlot::LazyPromise(pv) => {
                    let forced =
                        self.emit_one(HlType::any_tensor(), HlOp::PromiseForce { promise: pv }, sp);
                    (forced, HlType::any_tensor())
                }
            };
        }
        let env = self.ensure_env();
        let v = self.emit_one(HlType::any_tensor(), HlOp::EnvLoad { env, sym }, sp);
        (v, HlType::any_tensor())
    }

    /// Writes `val` to `target.0` either as an SSA binding update or an `hlrir.env.store`.
    ///
    /// # Arguments
    /// * `target` - `(bid, sym)` target [`BindingId`] and variable [`SymbolId`].
    /// * `val` - Stored [`ValId`].
    /// * `ty` - Stored [`HlType`].
    /// * `is_super` - `true` for `<<-` / `->>`.
    /// * `sp` - Optional [`Span`].
    pub(super) fn write_binding(
        &mut self,
        target: (BindingId, SymbolId),
        val: ValId,
        ty: HlType,
        is_super: bool,
        sp: Option<Span>,
    ) {
        let (bid, sym) = target;
        let mutated_by_super = self
            .ml
            .sema
            .scopes
            .binding(bid)
            .is_ok_and(|b| b.is_mutated_by_super_assign);
        if is_super
            || mutated_by_super
            || self.env_val.is_some() && !self.ssa_vars.contains_key(&bid)
        {
            let env = self.ensure_env();
            self.emit_no_result(
                HlOp::EnvStore {
                    env,
                    sym,
                    value: val,
                    is_super,
                },
                sp,
            );
            return;
        }
        self.ssa_vars.insert(bid, (SsaSlot::Eager(val), ty));
    }

    /// Emits `hlrir.promise.create` for a lazy formal parameter slot.
    ///
    /// # Arguments
    /// * `expr_opt` - Optional argument [`ExprId`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `!hlrir.promise<...>` [`ValId`].
    pub(super) fn emit_arg_promise(&mut self, expr_opt: Option<ExprId>, sp: Option<Span>) -> ValId {
        let inner_lat = expr_opt.map_or_else(
            || RTypeLattice::scalar_const(RDataType::Null, NaState::GuaranteedNoNa),
            |e| self.expr_lattice(e),
        );
        let saved_bb = self.cur_bb;
        let p_bb = self.ml.module.alloc_block(Vec::new());
        self.cur_bb = p_bb;
        let yielded = match expr_opt {
            Some(e) => self.lower_expr(e).0,
            None => self.emit_const_scalar(HlScalar::Null, sp),
        };
        self.emit_no_result(
            HlOp::Yield {
                values: vec![yielded],
            },
            sp,
        );
        self.cur_bb = saved_bb;
        let body = self.ml.module.alloc_region(vec![p_bb]);

        self.emit_one(
            HlType::Promise(inner_lat),
            HlOp::PromiseCreate {
                expr_hint: None,
                body,
            },
            sp,
        )
    }

    /// Emits `hlrir.closure.create` for `lambda_expr` capturing enclosing SSA/Env upvalues.
    ///
    /// # Arguments
    /// * `lambda_expr` - `ExprKind::Lambda` [`ExprId`].
    /// * `lat` - Closure [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    pub(super) fn lower_closure_create(
        &mut self,
        lambda_expr: ExprId,
        lat: RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let (func_id, captures) = self
            .ml
            .lambdas_by_expr
            .get(&lambda_expr)
            .map_or((FuncId::MIN, Vec::new()), |p| {
                (p.func_id, p.captures.clone())
            });
        let mut caps = Vec::with_capacity(captures.len());
        for cap_bid in captures {
            let sym = self.ml.binding_meta(cap_bid).0;
            let (cv, _) = self.read_binding_for_update(cap_bid, sym, sp);
            caps.push(cv);
        }
        let out_ty = HlType::Tensor(lat);
        let v = self.emit_one(
            out_ty.clone(),
            HlOp::ClosureCreate {
                func: func_id,
                captures: caps,
            },
            sp,
        );
        (v, out_ty)
    }
}
