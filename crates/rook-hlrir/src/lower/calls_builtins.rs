// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Member, namespace, subset, direct/indirect call, and unshadowed `base` builtin lowering
//! (`rook-hlrir::lower::calls_builtins`).

use super::LambdaPlan;
use super::func_ctx::FuncLowerCtx;
use crate::ir::{HlCallee, HlMathOp, HlOp, HlReduceKind, HlScalar, HlSubsetKind, HlType, ValId};
use rook_ast::{ArgLabel, ExprKind, MemberField, SubsetKind};
use rook_core::{ArgId, ExprId, InternedStr, Span, SymbolId};
use rook_sema::{
    BindingOrigin, ObjectState, RDataType, RTypeLattice, ShapeState, SymbolResolution,
};

impl FuncLowerCtx<'_, '_> {
    /// Lowers `pkg::member` / `pkg:::member` expressions as a `::` builtin lookup call.
    ///
    /// # Arguments
    /// * `pkg` - Package [`MemberField`].
    /// * `member` - Export [`MemberField`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    pub(super) fn lower_namespace_expr(
        &mut self,
        pkg: MemberField,
        member: MemberField,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let pkg_sym = self.member_sym(pkg);
        let mem_sym = self.member_sym(member);
        let pv = self.emit_const_scalar(HlScalar::Str(InternedStr::Present(pkg_sym)), sp);
        let mv = self.emit_const_scalar(HlScalar::Str(InternedStr::Present(mem_sym)), sp);
        let ns_fn = self.ml.intern("::");
        let ty = HlType::any_tensor();
        let v = self.emit_one(
            ty.clone(),
            HlOp::Call {
                callee: HlCallee::Builtin(ns_fn),
                args: vec![pv, mv],
            },
            sp,
        );
        (v, ty)
    }

    /// Lowers `$` / `@` member access into a builtin extraction call.
    ///
    /// # Arguments
    /// * `base` - Receiver [`ExprId`].
    /// * `field` - [`MemberField`].
    /// * `lat` - Result [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    pub(super) fn lower_member_expr(
        &mut self,
        base: ExprId,
        field: MemberField,
        lat: RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let (bv, _) = self.lower_expr(base);
        let fsym = self.member_sym(field);
        let fv = self.emit_const_scalar(HlScalar::Str(InternedStr::Present(fsym)), sp);
        let get_sym = self.ml.intern("$");
        let out_ty = HlType::Tensor(lat);
        let v = self.emit_one(
            out_ty.clone(),
            HlOp::Call {
                callee: HlCallee::Builtin(get_sym),
                args: vec![bv, fv],
            },
            sp,
        );
        (v, out_ty)
    }

    /// Converts a [`MemberField`] into an interned [`SymbolId`].
    ///
    /// # Arguments
    /// * `field` - [`MemberField`].
    ///
    /// # Returns
    /// Interned [`SymbolId`].
    fn member_sym(&mut self, field: MemberField) -> SymbolId {
        match field {
            MemberField::Ident { sym, .. } | MemberField::String(sym) => sym,
            MemberField::Ellipsis => self.ml.intern("..."),
            MemberField::DotDotN(n) => self.ml.intern(&format!("..{n}")),
        }
    }

    /// Lowers `x[...]` and `x[[...]]` into `hlrir.subset`.
    ///
    /// # Arguments
    /// * `base` - Container [`ExprId`].
    /// * `kind` - [`SubsetKind`].
    /// * `args` - Index [`ArgId`]s.
    /// * `lat` - Result [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    pub(super) fn lower_subset_expr(
        &mut self,
        base: ExprId,
        kind: SubsetKind,
        args: &[ArgId],
        lat: RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let (bv, _) = self.lower_expr(base);
        let indices = self.lower_eager_args(args, sp);
        let sk = match kind {
            SubsetKind::Single => HlSubsetKind::Single,
            SubsetKind::Double => HlSubsetKind::Double,
        };
        let out_ty = HlType::Tensor(lat);
        let v = self.emit_one(
            out_ty.clone(),
            HlOp::Subset {
                kind: sk,
                base: bv,
                indices,
            },
            sp,
        );
        (v, out_ty)
    }

    /// Lowers calls (`hlrir.const_vec`, `hlrir.math`, `hlrir.reduce`, `hlrir.transpose`,
    /// `hlrir.dispatch_s3`, direct lambda calls with promises, and indirect/builtin calls).
    ///
    /// # Arguments
    /// * `callee` - Callee [`ExprId`].
    /// * `args` - Argument [`ArgId`]s.
    /// * `lat` - Result [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    pub(super) fn lower_call_expr(
        &mut self,
        callee: ExprId,
        args: &[ArgId],
        lat: &RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        if let Some(res) = self.ml.sema.symbol_resolutions.get(&callee).cloned() {
            match res {
                SymbolResolution::UnboundDynamic(sym) => {
                    if let Some(plan) = self
                        .ml
                        .lambdas_by_scope
                        .get(&self.frame_scope)
                        .filter(|p| p.self_sym == Some(sym) && args.len() == p.params.len())
                        .cloned()
                    {
                        return self.lower_direct_lambda_call(&plan, args, lat.clone(), sp);
                    }
                }
                SymbolResolution::Exact(bid)
                | SymbolResolution::CallableAfterSkipping { callable: bid, .. }
                | SymbolResolution::DynamicCallableWithFallback {
                    dynamic_candidate: bid,
                    ..
                } => {
                    let (bname, borigin, known_lambda_scope) = self.ml.binding_meta(bid);
                    if let Some(plan) = known_lambda_scope
                        .and_then(|fn_scope| self.ml.lambdas_by_scope.get(&fn_scope))
                        .cloned()
                    {
                        return self.lower_direct_lambda_call(&plan, args, lat.clone(), sp);
                    }
                    if matches!(borigin, BindingOrigin::BaseBuiltin) {
                        let name = self.ml.resolve_sym(bname);
                        return self.lower_base_builtin_call(&name, bname, args, lat, sp);
                    }
                }
            }
        }

        let (callee_val, _) = self.lower_expr(callee);
        let eval_args = self.lower_eager_args(args, sp);
        let out_ty = HlType::Tensor(lat.clone());
        let v = self.emit_one(
            out_ty.clone(),
            HlOp::Call {
                callee: HlCallee::Indirect(callee_val),
                args: eval_args,
            },
            sp,
        );
        (v, out_ty)
    }

    /// Lowers a direct call to a known lambda, emitting `hlrir.promise.create` for lazy parameters.
    ///
    /// # Arguments
    /// * `plan` - Target [`LambdaPlan`].
    /// * `args` - Call-site [`ArgId`]s.
    /// * `lat` - Result [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_direct_lambda_call(
        &mut self,
        plan: &LambdaPlan,
        args: &[ArgId],
        lat: RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let mut call_vals =
            Vec::with_capacity(plan.params.len().saturating_add(plan.captures.len()));
        for (idx, &(_pid, _bid, is_lazy, _)) in plan.params.iter().enumerate() {
            let expr_opt = args.get(idx).and_then(|&aid| self.ml.arg_node(aid).value);

            if is_lazy {
                let prom_v = self.emit_arg_promise(expr_opt, sp);
                call_vals.push(prom_v);
            } else {
                let eager_v = match expr_opt {
                    Some(e) => self.lower_expr(e).0,
                    None => self.emit_const_scalar(HlScalar::Null, sp),
                };
                call_vals.push(eager_v);
            }
        }
        for &cap_bid in &plan.captures {
            let cap_sym = self.ml.binding_meta(cap_bid).0;
            let (cv, _) = self.read_binding_for_update(cap_bid, cap_sym, sp);
            call_vals.push(cv);
        }

        let out_ty = HlType::Tensor(lat);
        let v = self.emit_one(
            out_ty.clone(),
            HlOp::Call {
                callee: HlCallee::Direct(plan.func_id),
                args: call_vals,
            },
            sp,
        );
        (v, out_ty)
    }

    /// Resolves `target_eid` to a known [`LambdaPlan`] of matching `arity` for `Tailcall(FUN, ...)`.
    ///
    /// # Arguments
    /// * `target_eid` - First argument [`ExprId`] of `Tailcall`.
    /// * `arity` - Number of forwarded arguments following `target_eid`.
    ///
    /// # Returns
    /// `Some(LambdaPlan)` when `target_eid` names the enclosing self-function or a statically known lambda.
    fn resolve_direct_tailcall_plan(
        &mut self,
        target_eid: ExprId,
        arity: usize,
    ) -> Option<LambdaPlan> {
        let res = self.ml.sema.symbol_resolutions.get(&target_eid)?;
        match res {
            SymbolResolution::UnboundDynamic(sym) => self
                .ml
                .lambdas_by_scope
                .get(&self.frame_scope)
                .filter(|p| p.self_sym == Some(*sym) && p.params.len() == arity)
                .cloned(),
            SymbolResolution::Exact(bid)
            | SymbolResolution::CallableAfterSkipping { callable: bid, .. }
            | SymbolResolution::DynamicCallableWithFallback {
                dynamic_candidate: bid,
                ..
            } => self
                .ml
                .binding_meta(*bid)
                .2
                .and_then(|fn_scope| self.ml.lambdas_by_scope.get(&fn_scope))
                .filter(|p| p.params.len() == arity)
                .cloned(),
        }
    }

    /// Lowers unshadowed `base` builtin calls to dedicated `HLRIR` operations when applicable.
    ///
    /// # Arguments
    /// * `name` - Resolved `base` builtin name.
    /// * `sym` - Builtin [`SymbolId`].
    /// * `args` - Call-site [`ArgId`]s.
    /// * `lat` - Result [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_base_builtin_call(
        &mut self,
        name: &str,
        sym: SymbolId,
        args: &[ArgId],
        lat: &RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let out_ty = HlType::Tensor(lat.clone());

        if name == "declare" {
            return self.lower_scalar_lit(HlScalar::Null, sp);
        }

        if name == "Tailcall"
            && let Some((&first_aid, tail_args)) = args.split_first()
            && let Some(target_eid) = self.ml.arg_node(first_aid).value
            && let Some(plan) = self.resolve_direct_tailcall_plan(target_eid, tail_args.len())
        {
            return self.lower_direct_lambda_call(&plan, tail_args, lat.clone(), sp);
        }

        if name == "c"
            && let Some(const_op) = self.try_build_const_vec(args, lat)
        {
            let v = self.emit_one(out_ty.clone(), const_op, sp);
            return (v, out_ty);
        }

        if let Some(mop) = HlMathOp::from_mnemonic(name)
            && let [only_aid] = args
            && let Some(arg_e) = self.ml.arg_node(*only_aid).value
        {
            let (in_v, in_ty) = self.lower_expr(arg_e);
            if in_ty
                .as_tensor()
                .is_some_and(|t| t.object == ObjectState::GuaranteedUnclassed)
            {
                let in_scalar = in_ty
                    .as_tensor()
                    .is_some_and(|t| matches!(t.shape, ShapeState::Scalar));
                if in_scalar {
                    let scalar_ty = HlType::scalar_tensor(RDataType::Double, lat.na);
                    let v = self.emit_one(
                        scalar_ty.clone(),
                        HlOp::Math {
                            op: mop,
                            input: in_v,
                        },
                        sp,
                    );
                    return (v, scalar_ty);
                }
                return self.emit_unary_elemental(in_v, out_ty, sp, |b_ctx, ev, ety| {
                    b_ctx.emit_one(ety, HlOp::Math { op: mop, input: ev }, sp)
                });
            }
        }

        if let Some(rkind) = HlReduceKind::from_mnemonic(name)
            && let Some((in_v, na_rm, unclassed)) = self.try_lower_reduce_args(args)
            && unclassed
        {
            let v = self.emit_one(
                out_ty.clone(),
                HlOp::Reduce {
                    kind: rkind,
                    input: in_v,
                    na_rm,
                },
                sp,
            );
            return (v, out_ty);
        }

        if name == "t"
            && let [only_aid] = args
            && let Some(arg_e) = self.ml.arg_node(*only_aid).value
        {
            let (in_v, in_ty) = self.lower_expr(arg_e);
            if in_ty
                .as_tensor()
                .is_some_and(|t| t.object == ObjectState::GuaranteedUnclassed)
            {
                let v = self.emit_one(out_ty.clone(), HlOp::Transpose { input: in_v }, sp);
                return (v, out_ty);
            }
        }

        let eval_args = self.lower_eager_args(args, sp);
        let op = if name == "print" {
            HlOp::DispatchS3 {
                generic: sym,
                args: eval_args,
            }
        } else {
            HlOp::Call {
                callee: HlCallee::Builtin(sym),
                args: eval_args,
            }
        };
        let v = self.emit_one(out_ty.clone(), op, sp);
        (v, out_ty)
    }

    /// Attempts to fold `c(lit1, lit2, ...)` of homogeneous scalar literals into `HlOp::ConstVec`.
    ///
    /// # Arguments
    /// * `args` - Call-site [`ArgId`]s.
    /// * `lat` - Inferred result [`RTypeLattice`].
    ///
    /// # Returns
    /// `Some(HlOp::ConstVec)` when all arguments are homogeneous literal scalars, else `None`.
    fn try_build_const_vec(&mut self, args: &[ArgId], lat: &RTypeLattice) -> Option<HlOp> {
        if args.is_empty()
            || !matches!(
                lat.data_type,
                RDataType::Logical | RDataType::Int | RDataType::Double | RDataType::Character
            )
        {
            return None;
        }
        let mut elems = Vec::with_capacity(args.len());
        for &aid in args {
            let anode = self.ml.arg_node(aid);
            let val_id = anode.value.filter(|_| anode.label.is_none())?;
            let scalar = match (self.ml.expr_node(val_id).0, lat.data_type) {
                (ExprKind::Logical(l), RDataType::Logical) => HlScalar::Logical(l),
                (ExprKind::Integer(i), RDataType::Int) => HlScalar::Int(i),
                (ExprKind::Double(d), RDataType::Double) => HlScalar::Double(d),
                (ExprKind::Integer(i), RDataType::Double) => HlScalar::Double(i.to_r_double()),
                (ExprKind::String(s), RDataType::Character) => {
                    HlScalar::Str(InternedStr::Present(s))
                }
                (ExprKind::NaCharacter, RDataType::Character) => HlScalar::Str(InternedStr::Na),
                _ => return None,
            };
            elems.push(scalar);
        }
        Some(HlOp::ConstVec {
            elem_type: lat.data_type,
            elements: elems,
        })
    }

    /// Parses `(x[, na.rm = TRUE/FALSE])` arguments for `hlrir.reduce`.
    ///
    /// # Arguments
    /// * `args` - Call-site [`ArgId`]s.
    ///
    /// # Returns
    /// `Some((input_val, na_rm, is_unclassed))` when compatible with `hlrir.reduce`, else `None`.
    fn try_lower_reduce_args(&mut self, args: &[ArgId]) -> Option<(ValId, bool, bool)> {
        match args {
            [a0] => {
                let anode = self.ml.arg_node(*a0);
                let e0 = anode.value.filter(|_| anode.label.is_none())?;
                let (v, ty) = self.lower_expr(e0);
                let uncl = ty
                    .as_tensor()
                    .is_some_and(|t| t.object == ObjectState::GuaranteedUnclassed);
                Some((v, false, uncl))
            }
            [a0, a1] => {
                let n0 = self.ml.arg_node(*a0);
                let n1 = self.ml.arg_node(*a1);
                let e0 = n0.value?;
                let e1 = n1.value?;
                let is_narm = match n1.label {
                    Some(ArgLabel::Ident { sym, .. } | ArgLabel::String(sym)) => {
                        self.ml.resolve_sym(sym) == "na.rm"
                    }
                    _ => false,
                };
                let na_rm_flag = if let ExprKind::Logical(l) = self.ml.expr_node(e1).0 {
                    l.to_opt_bool()
                } else {
                    None
                };
                let flag = na_rm_flag.filter(|_| is_narm)?;
                let (v, ty) = self.lower_expr(e0);
                let uncl = ty
                    .as_tensor()
                    .is_some_and(|t| t.object == ObjectState::GuaranteedUnclassed);
                Some((v, flag, uncl))
            }
            _ => None,
        }
    }

    /// Evaluates a slice of call-site [`ArgId`]s eagerly in left-to-right order.
    ///
    /// # Arguments
    /// * `args` - Call-site [`ArgId`]s.
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// Evaluated [`ValId`] vector.
    fn lower_eager_args(&mut self, args: &[ArgId], sp: Option<Span>) -> Vec<ValId> {
        let mut out = Vec::with_capacity(args.len());
        for &aid in args {
            let anode = self.ml.arg_node(aid);
            let v = match anode.value {
                Some(e) => self.lower_expr(e).0,
                None => self.emit_const_scalar(HlScalar::Null, sp),
            };
            out.push(v);
        }
        out
    }
}
