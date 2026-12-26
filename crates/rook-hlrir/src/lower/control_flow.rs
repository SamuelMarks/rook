// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Block statement and structured control-flow (`hlrir.scf.if`, `hlrir.scf.for`,
//! `hlrir.scf.while`) lowering (`rook-hlrir::lower::control_flow`).

use super::SsaSlot;
use super::func_ctx::FuncLowerCtx;
use crate::ir::{HlArithOp, HlBlockParam, HlCallee, HlOp, HlScalar, HlType, ValId};
use rook_ast::{BinaryOp, ExprKind, ParamName};
use rook_core::{BindingId, ExprId, RInteger, RLogical, Span, StmtId};
use rook_sema::{NaState, RDataType, RTypeLattice};
use std::collections::BTreeSet;

impl FuncLowerCtx<'_, '_> {
    /// Lowers `{ stmt1; stmt2; ... }` returning the last statement value (or `NULL` when empty).
    ///
    /// # Arguments
    /// * `stmts` - Block [`StmtId`]s.
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    pub(super) fn lower_block_stmts(
        &mut self,
        stmts: &[StmtId],
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let mut last = None;
        for &sid in stmts {
            let e = self.ml.stmt_expr(sid);
            last = Some(self.lower_expr(e));
        }
        last.unwrap_or_else(|| self.lower_scalar_lit(HlScalar::Null, sp))
    }

    /// Collects existing eager SSA [`BindingId`]s mutated within `roots`.
    ///
    /// # Arguments
    /// * `roots` - Root [`ExprId`]s of the conditional or loop construct.
    ///
    /// # Returns
    /// Deterministic sorted `Vec<BindingId>` of mutated SSA bindings.
    fn collect_mutated_ssa_bindings(&mut self, roots: &[ExprId]) -> Vec<BindingId> {
        let mut mutated = BTreeSet::new();
        let mut stack: Vec<ExprId> = roots.to_vec();
        while let Some(cur) = stack.pop() {
            if let Some(&bid) = self.ml.sema.assign_bindings.get(&cur)
                && matches!(self.ssa_vars.get(&bid), Some((SsaSlot::Eager(_), _)))
            {
                mutated.insert(bid);
            }
            match self.ml.expr_node(cur).0 {
                ExprKind::Null
                | ExprKind::Logical(_)
                | ExprKind::Integer(_)
                | ExprKind::Double(_)
                | ExprKind::ComplexImag(_)
                | ExprKind::NaComplex
                | ExprKind::NaCharacter
                | ExprKind::String(_)
                | ExprKind::Ident { .. }
                | ExprKind::Ellipsis
                | ExprKind::DotDotN(_)
                | ExprKind::Placeholder
                | ExprKind::Namespace { .. }
                | ExprKind::Lambda { .. }
                | ExprKind::Break
                | ExprKind::Next => {}
                ExprKind::Unary { operand, .. }
                | ExprKind::Member { base: operand, .. }
                | ExprKind::Repeat { body: operand } => stack.push(operand),
                ExprKind::Binary { lhs, rhs, .. }
                | ExprKind::Pipe { lhs, rhs }
                | ExprKind::Assign { lhs, rhs, .. }
                | ExprKind::While {
                    cond: lhs,
                    body: rhs,
                }
                | ExprKind::For {
                    iter: lhs,
                    body: rhs,
                    ..
                } => {
                    stack.push(lhs);
                    stack.push(rhs);
                }
                ExprKind::Call { callee: h, args } | ExprKind::Subset { base: h, args, .. } => {
                    stack.push(h);
                    for aid in args {
                        if let Some(v) = self.ml.arg_node(aid).value {
                            stack.push(v);
                        }
                    }
                }
                ExprKind::Block { stmts } => {
                    for sid in stmts {
                        stack.push(self.ml.stmt_expr(sid));
                    }
                }
                ExprKind::If {
                    cond,
                    then_branch,
                    else_branch,
                } => {
                    stack.push(cond);
                    stack.push(then_branch);
                    if let Some(eb) = else_branch {
                        stack.push(eb);
                    }
                }
            }
        }
        mutated.into_iter().collect()
    }

    /// Reads the eager `(ValId, HlType)` pair of a known carried SSA binding.
    ///
    /// # Arguments
    /// * `bid` - Carried [`BindingId`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn read_eager_slot(&self, bid: BindingId) -> (ValId, HlType) {
        self.ssa_vars
            .get(&bid)
            .map_or((ValId::MIN, HlType::any_tensor()), |(s, t)| {
                (s.val(), t.clone())
            })
    }

    /// Lowers `if (cond) then_branch [else else_branch]` into `hlrir.scf.if` threading mutated SSA vars.
    ///
    /// # Arguments
    /// * `cond` - Condition [`ExprId`].
    /// * `then_branch` - `then` [`ExprId`].
    /// * `else_branch` - Optional `else` [`ExprId`].
    /// * `lat` - Joined result [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    pub(super) fn lower_scf_if(
        &mut self,
        cond: ExprId,
        then_branch: ExprId,
        else_branch: Option<ExprId>,
        lat: RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let (cond_v, _) = self.lower_expr(cond);
        let mut roots = vec![then_branch];
        if let Some(eb) = else_branch {
            roots.push(eb);
        }
        let carried = self.collect_mutated_ssa_bindings(&roots);
        let snapshot = self.ssa_vars.clone();
        let saved_bb = self.cur_bb;

        let then_bb = self.ml.module.alloc_block(Vec::new());
        self.cur_bb = then_bb;
        let (tv, _) = self.lower_expr(then_branch);
        let mut then_yield = Vec::with_capacity(carried.len().saturating_add(1));
        then_yield.push(tv);
        let mut then_tys = Vec::with_capacity(carried.len());
        for &bid in &carried {
            let (v, ty) = self.read_eager_slot(bid);
            then_yield.push(v);
            then_tys.push(ty);
        }
        self.emit_no_result(HlOp::Yield { values: then_yield }, sp);
        let then_region = self.ml.module.alloc_region(vec![then_bb]);

        self.ssa_vars.clone_from(&snapshot);
        let else_bb = self.ml.module.alloc_block(Vec::new());
        self.cur_bb = else_bb;
        let ev = match else_branch {
            Some(eb) => self.lower_expr(eb).0,
            None => self.emit_const_scalar(HlScalar::Null, sp),
        };
        let mut else_yield = Vec::with_capacity(carried.len().saturating_add(1));
        else_yield.push(ev);
        let mut merged_tys = Vec::with_capacity(carried.len());
        for (idx, &bid) in carried.iter().enumerate() {
            let (v, ety) = self.read_eager_slot(bid);
            else_yield.push(v);
            let joined = then_tys
                .get(idx)
                .and_then(HlType::as_tensor)
                .zip(ety.as_tensor())
                .map(|(a, b)| HlType::Tensor(a.join(b)))
                .unwrap_or(ety);
            merged_tys.push(joined);
        }
        self.emit_no_result(HlOp::Yield { values: else_yield }, sp);
        let else_region = self.ml.module.alloc_region(vec![else_bb]);

        self.cur_bb = saved_bb;
        self.ssa_vars = snapshot;
        let out_ty = HlType::Tensor(lat);
        let mut results = Vec::with_capacity(carried.len().saturating_add(1));
        let main_res = self.ml.module.fresh_val();
        results.push((main_res, out_ty.clone()));
        for mty in &merged_tys {
            results.push((self.ml.module.fresh_val(), mty.clone()));
        }
        let inst_id = self.ml.module.alloc_inst(
            results.clone(),
            HlOp::ScfIf {
                cond: cond_v,
                then_region,
                else_region,
            },
            sp,
        );
        self.ml.module.push_inst_to_block(self.cur_bb, inst_id);
        for (idx, &bid) in carried.iter().enumerate() {
            let _ = results.get(idx.saturating_add(1)).map(|(rv, rty)| {
                self.ssa_vars
                    .insert(bid, (SsaSlot::Eager(*rv), rty.clone()));
            });
        }
        (main_res, out_ty)
    }

    /// Lowers `for (var in iter) body` into `hlrir.scf.for` carrying mutated SSA locals as `iter_args`.
    ///
    /// # Arguments
    /// * `for_expr` - Enclosing `For` [`ExprId`].
    /// * `var` - Loop induction [`ParamName`].
    /// * `iter` - Sequence [`ExprId`].
    /// * `body` - Loop body [`ExprId`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(null_val, null_ty)` (matching R's `invisible(NULL)` return value for `for`).
    pub(super) fn lower_scf_for(
        &mut self,
        for_expr: ExprId,
        var: ParamName,
        iter: ExprId,
        body: ExprId,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let (lo_val, hi_val, seq_opt) = self.lower_for_bounds(iter, sp);
        let loop_var_bid = self.ml.sema.assign_bindings.get(&for_expr).copied();
        let carried: Vec<BindingId> = self
            .collect_mutated_ssa_bindings(&[body])
            .into_iter()
            .filter(|b| Some(*b) != loop_var_bid)
            .collect();

        let mut init_vals = Vec::with_capacity(carried.len());
        let mut iter_tys = Vec::with_capacity(carried.len());
        for &bid in &carried {
            let (v, ty) = self.read_eager_slot(bid);
            init_vals.push(v);
            iter_tys.push(ty);
        }

        let iv = self.ml.module.fresh_val();
        let mut body_params = Vec::with_capacity(carried.len().saturating_add(1));
        body_params.push(HlBlockParam {
            val: iv,
            ty: HlType::Index,
        });
        let snapshot = self.ssa_vars.clone();
        for (idx, &bid) in carried.iter().enumerate() {
            let pv = self.ml.module.fresh_val();
            let pty = iter_tys
                .get(idx)
                .cloned()
                .unwrap_or_else(HlType::any_tensor);
            body_params.push(HlBlockParam {
                val: pv,
                ty: pty.clone(),
            });
            self.ssa_vars.insert(bid, (SsaSlot::Eager(pv), pty));
        }

        let saved_bb = self.cur_bb;
        let body_bb = self.ml.module.alloc_block(body_params);
        self.cur_bb = body_bb;
        self.bind_for_induction_var(var, loop_var_bid, iv, seq_opt, sp);
        let _ = self.lower_expr(body);

        let mut yielded = Vec::with_capacity(carried.len());
        for &bid in &carried {
            yielded.push(self.read_eager_slot(bid).0);
        }
        self.emit_no_result(HlOp::Yield { values: yielded }, sp);
        let body_reg = self.ml.module.alloc_region(vec![body_bb]);

        self.cur_bb = saved_bb;
        self.ssa_vars = snapshot;
        let mut results = Vec::with_capacity(carried.len());
        for ty in &iter_tys {
            results.push((self.ml.module.fresh_val(), ty.clone()));
        }
        let inst_id = self.ml.module.alloc_inst(
            results.clone(),
            HlOp::ScfFor {
                lower: lo_val,
                upper: hi_val,
                iter_args: init_vals,
                body: body_reg,
            },
            sp,
        );
        self.ml.module.push_inst_to_block(self.cur_bb, inst_id);
        for (idx, &bid) in carried.iter().enumerate() {
            let _ = results.get(idx).map(|(rv, rty)| {
                self.ssa_vars
                    .insert(bid, (SsaSlot::Eager(*rv), rty.clone()));
            });
        }
        self.lower_scalar_lit(HlScalar::Null, sp)
    }

    /// Computes `(lower, upper, optional_container)` bounds for `for (v in iter)`.
    ///
    /// # Arguments
    /// * `iter` - Sequence [`ExprId`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(lower_val, upper_val, Option<seq_container_val>)`.
    fn lower_for_bounds(
        &mut self,
        iter: ExprId,
        sp: Option<Span>,
    ) -> (ValId, ValId, Option<ValId>) {
        if let ExprKind::Binary {
            op: BinaryOp::Seq,
            lhs,
            rhs,
        } = self.ml.expr_node(iter).0
            && self.is_unshadowed(rook_sema::GuardedPrimitive::Seq)
        {
            let (lo, _) = self.lower_expr(lhs);
            let (hi, _) = self.lower_expr(rhs);
            return (lo, hi, None);
        }
        let (seq_v, _) = self.lower_expr(iter);
        let one = self.emit_const_scalar(HlScalar::Int(RInteger::ONE), sp);
        let len_sym = self.ml.intern("length");
        let hi = self.emit_one(
            HlType::scalar_tensor(RDataType::Int, NaState::GuaranteedNoNa),
            HlOp::Call {
                callee: HlCallee::Builtin(len_sym),
                args: vec![seq_v],
            },
            sp,
        );
        (one, hi, Some(seq_v))
    }

    /// Binds the loop induction variable inside `for` body (`elem_at` when iterating a general vector).
    ///
    /// # Arguments
    /// * `var` - [`ParamName`] of loop variable.
    /// * `bid_opt` - Optional resolved [`BindingId`].
    /// * `iv` - `!hlrir.index` induction [`ValId`].
    /// * `seq_opt` - `None` when iterating `lo:hi` directly, or `Some(seq_val)` when indexing `seq_val[iv]`.
    /// * `sp` - Optional [`Span`].
    fn bind_for_induction_var(
        &mut self,
        var: ParamName,
        bid_opt: Option<BindingId>,
        iv: ValId,
        seq_opt: Option<ValId>,
        sp: Option<Span>,
    ) {
        let sym = match var {
            ParamName::Named { sym, .. } => sym,
            ParamName::Ellipsis => self.ml.intern("..."),
            ParamName::DotDotN(n) => self.ml.intern(&format!("..{n}")),
        };
        let (elem_v, elem_ty) = if let Some(seq_v) = seq_opt {
            let ty = HlType::any_tensor();
            let v = self.emit_one(
                ty.clone(),
                HlOp::ElemAt {
                    base: seq_v,
                    index: iv,
                },
                sp,
            );
            (v, ty)
        } else {
            let ty = HlType::scalar_tensor(RDataType::Int, NaState::GuaranteedNoNa);
            let zero = self.emit_const_scalar(HlScalar::Int(RInteger::ZERO), sp);
            let v = self.emit_one(
                ty.clone(),
                HlOp::Arith {
                    op: HlArithOp::Add,
                    lhs: iv,
                    rhs: zero,
                },
                sp,
            );
            (v, ty)
        };
        let bid = bid_opt.unwrap_or(BindingId::MIN);
        self.write_binding((bid, sym), elem_v, elem_ty, false, sp);
    }

    /// Lowers `while (cond) body` into `hlrir.scf.while` threading mutated SSA locals.
    ///
    /// # Arguments
    /// * `cond` - Condition [`ExprId`].
    /// * `body` - Loop body [`ExprId`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(null_val, null_ty)`.
    pub(super) fn lower_scf_while(
        &mut self,
        cond: ExprId,
        body: ExprId,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let carried = self.collect_mutated_ssa_bindings(&[cond, body]);
        self.emit_while_skeleton(&carried, sp, |ctx| ctx.lower_expr(cond).0, body)
    }

    /// Lowers `repeat body` as `hlrir.scf.while` with constant `TRUE` header condition.
    ///
    /// # Arguments
    /// * `body` - Loop body [`ExprId`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(null_val, null_ty)`.
    pub(super) fn lower_scf_repeat(&mut self, body: ExprId, sp: Option<Span>) -> (ValId, HlType) {
        let carried = self.collect_mutated_ssa_bindings(&[body]);
        self.emit_while_skeleton(
            &carried,
            sp,
            |ctx| ctx.emit_const_scalar(HlScalar::Logical(RLogical::True), sp),
            body,
        )
    }

    /// Shared `hlrir.scf.while` region builder for `while` and `repeat`.
    ///
    /// # Arguments
    /// * `carried` - Loop-carried [`BindingId`]s.
    /// * `sp` - Optional [`Span`].
    /// * `build_cond` - Header condition builder.
    /// * `body` - Loop body [`ExprId`].
    ///
    /// # Returns
    /// `(null_val, null_ty)`.
    fn emit_while_skeleton<F>(
        &mut self,
        carried: &[BindingId],
        sp: Option<Span>,
        build_cond: F,
        body: ExprId,
    ) -> (ValId, HlType)
    where
        F: FnOnce(&mut Self) -> ValId,
    {
        let mut init_vals = Vec::with_capacity(carried.len());
        let mut iter_tys = Vec::with_capacity(carried.len());
        for &bid in carried {
            let (v, ty) = self.read_eager_slot(bid);
            init_vals.push(v);
            iter_tys.push(ty);
        }
        let snapshot = self.ssa_vars.clone();
        let saved_bb = self.cur_bb;

        let mut cond_params = Vec::with_capacity(carried.len());
        let mut cond_pass = Vec::with_capacity(carried.len());
        for (idx, &bid) in carried.iter().enumerate() {
            let pv = self.ml.module.fresh_val();
            let pty = iter_tys
                .get(idx)
                .cloned()
                .unwrap_or_else(HlType::any_tensor);
            cond_params.push(HlBlockParam {
                val: pv,
                ty: pty.clone(),
            });
            cond_pass.push(pv);
            self.ssa_vars.insert(bid, (SsaSlot::Eager(pv), pty));
        }
        let cond_bb = self.ml.module.alloc_block(cond_params);
        self.cur_bb = cond_bb;
        let cv = build_cond(self);
        self.emit_no_result(
            HlOp::Condition {
                cond: cv,
                args: cond_pass,
            },
            sp,
        );
        let cond_region = self.ml.module.alloc_region(vec![cond_bb]);

        self.ssa_vars.clone_from(&snapshot);
        let mut body_params = Vec::with_capacity(carried.len());
        for (idx, &bid) in carried.iter().enumerate() {
            let pv = self.ml.module.fresh_val();
            let pty = iter_tys
                .get(idx)
                .cloned()
                .unwrap_or_else(HlType::any_tensor);
            body_params.push(HlBlockParam {
                val: pv,
                ty: pty.clone(),
            });
            self.ssa_vars.insert(bid, (SsaSlot::Eager(pv), pty));
        }
        let body_bb = self.ml.module.alloc_block(body_params);
        self.cur_bb = body_bb;
        let _ = self.lower_expr(body);
        let mut yielded = Vec::with_capacity(carried.len());
        for &bid in carried {
            yielded.push(self.read_eager_slot(bid).0);
        }
        self.emit_no_result(HlOp::Yield { values: yielded }, sp);
        let body_region = self.ml.module.alloc_region(vec![body_bb]);

        self.cur_bb = saved_bb;
        self.ssa_vars = snapshot;
        let mut results = Vec::with_capacity(carried.len());
        for ty in &iter_tys {
            results.push((self.ml.module.fresh_val(), ty.clone()));
        }
        let inst_id = self.ml.module.alloc_inst(
            results.clone(),
            HlOp::ScfWhile {
                init_args: init_vals,
                cond_region,
                body_region,
            },
            sp,
        );
        self.ml.module.push_inst_to_block(self.cur_bb, inst_id);
        for (idx, &bid) in carried.iter().enumerate() {
            let _ = results.get(idx).map(|(rv, rty)| {
                self.ssa_vars
                    .insert(bid, (SsaSlot::Eager(*rv), rty.clone()));
            });
        }
        self.lower_scalar_lit(HlScalar::Null, sp)
    }
}
