// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Expression dispatch, elemental unary/binary operators, short-circuit `&&`/`||`, and R 4.4-4.6
//! null-coalescing `%|%` lowering (`rook-hlrir::lower::stmts_exprs`).

use super::func_ctx::FuncLowerCtx;
use crate::ir::{HlArithOp, HlBlockParam, HlCallee, HlOp, HlScalar, HlType, HlUnaryOp, ValId};
use rook_ast::{BinaryOp, ExprKind, UnaryOp};
use rook_core::{ExprId, InternedStr, RComplex, RDouble, RLogical, Span};
use rook_sema::{NaState, ObjectState, PrimitiveGuardStatus, RDataType, RTypeLattice, ShapeState};

impl FuncLowerCtx<'_, '_> {
    /// Lowers `expr` into `self.cur_bb` and returns `(ValId, HlType)`.
    ///
    /// # Arguments
    /// * `expr` - AST [`ExprId`] to lower.
    ///
    /// # Returns
    /// `(result_val, result_type)`.
    pub(super) fn lower_expr(&mut self, expr: ExprId) -> (ValId, HlType) {
        let (kind, node_span) = self.ml.expr_node(expr);
        let lat = self.expr_lattice(expr);
        let sp = Some(node_span);

        match kind {
            ExprKind::Null | ExprKind::Break | ExprKind::Next => {
                self.lower_scalar_lit(HlScalar::Null, sp)
            }
            ExprKind::Logical(v) => self.lower_scalar_lit(HlScalar::Logical(v), sp),
            ExprKind::Integer(v) => self.lower_scalar_lit(HlScalar::Int(v), sp),
            ExprKind::Double(v) => self.lower_scalar_lit(HlScalar::Double(v), sp),
            ExprKind::ComplexImag(im) => {
                self.lower_scalar_lit(HlScalar::Complex(RComplex::new(RDouble::ZERO, im)), sp)
            }
            ExprKind::NaComplex => self.lower_scalar_lit(HlScalar::Complex(RComplex::NA), sp),
            ExprKind::NaCharacter => self.lower_scalar_lit(HlScalar::Str(InternedStr::Na), sp),
            ExprKind::String(sym) => {
                self.lower_scalar_lit(HlScalar::Str(InternedStr::Present(sym)), sp)
            }
            ExprKind::Ident { sym, .. } => self.lower_ident_read(expr, sym, lat, sp),
            ExprKind::Ellipsis => {
                let sym = self.ml.intern("...");
                self.lower_ident_read(expr, sym, lat, sp)
            }
            ExprKind::DotDotN(n) => {
                let sym = self.ml.intern(&format!("..{n}"));
                self.lower_ident_read(expr, sym, lat, sp)
            }
            ExprKind::Placeholder => self
                .pipe_vals
                .last()
                .cloned()
                .unwrap_or_else(|| self.lower_scalar_lit(HlScalar::Null, sp)),
            ExprKind::Unary { op, operand } => self.lower_unary(op, operand, &lat, sp),
            ExprKind::Binary { op, lhs, rhs } => self.lower_binary(op, lhs, rhs, lat, sp),
            ExprKind::Pipe { lhs, rhs } => {
                let lhs_pair = self.lower_expr(lhs);
                self.pipe_vals.push(lhs_pair);
                let out = self.lower_expr(rhs);
                let _ = self.pipe_vals.pop();
                out
            }
            ExprKind::Assign { op, lhs, rhs } => self.lower_assign(expr, op, lhs, rhs, sp),
            ExprKind::Namespace { pkg, member, .. } => self.lower_namespace_expr(pkg, member, sp),
            ExprKind::Member { base, field, .. } => self.lower_member_expr(base, field, lat, sp),
            ExprKind::Subset { base, kind, args } => {
                self.lower_subset_expr(base, kind, &args, lat, sp)
            }
            ExprKind::Call { callee, args } => self.lower_call_expr(callee, &args, &lat, sp),
            ExprKind::Lambda { .. } => self.lower_closure_create(expr, lat, sp),
            ExprKind::Block { stmts } => self.lower_block_stmts(&stmts, sp),
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => self.lower_scf_if(cond, then_branch, else_branch, lat, sp),
            ExprKind::For { var, iter, body } => self.lower_scf_for(expr, var, iter, body, sp),
            ExprKind::While { cond, body } => self.lower_scf_while(cond, body, sp),
            ExprKind::Repeat { body } => self.lower_scf_repeat(body, sp),
        }
    }

    /// Lowers unary operators (`+`, `-`, `!`, `~`, `?`) into scalar, `hlrir.elemental`, or builtin calls.
    ///
    /// # Arguments
    /// * `op` - [`UnaryOp`].
    /// * `operand` - Operand [`ExprId`].
    /// * `lat` - Result [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_unary(
        &mut self,
        op: UnaryOp,
        operand: ExprId,
        lat: &RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let (in_val, in_ty) = self.lower_expr(operand);
        let out_ty = HlType::Tensor(lat.clone());
        let mapped = match op {
            UnaryOp::Plus => Some(HlUnaryOp::Plus),
            UnaryOp::Minus => Some(HlUnaryOp::Neg),
            UnaryOp::Not => Some(HlUnaryOp::Not),
            UnaryOp::Formula | UnaryOp::Help => None,
        };
        let in_unclassed = in_ty
            .as_tensor()
            .is_some_and(|t| t.object == ObjectState::GuaranteedUnclassed);
        if let Some(uop) = mapped
            && in_unclassed
        {
            if matches!(lat.shape, ShapeState::Scalar) {
                let v = self.emit_one(
                    out_ty.clone(),
                    HlOp::Unary {
                        op: uop,
                        input: in_val,
                    },
                    sp,
                );
                return (v, out_ty);
            }
            return self.emit_unary_elemental(in_val, out_ty, sp, |b_ctx, elem_v, elem_ty| {
                b_ctx.emit_one(
                    elem_ty,
                    HlOp::Unary {
                        op: uop,
                        input: elem_v,
                    },
                    sp,
                )
            });
        }
        let sym = self.ml.intern(op.as_str());
        if in_ty
            .as_tensor()
            .is_some_and(|t| matches!(t.object, ObjectState::KnownClass(_)))
        {
            let v = self.emit_one(
                out_ty.clone(),
                HlOp::DispatchS3 {
                    generic: sym,
                    args: vec![in_val],
                },
                sp,
            );
            return (v, out_ty);
        }
        let v = self.emit_one(
            out_ty.clone(),
            HlOp::Call {
                callee: HlCallee::Builtin(sym),
                args: vec![in_val],
            },
            sp,
        );
        (v, out_ty)
    }

    /// Emits a 1-input `hlrir.elemental` kernel wrapping `build_scalar`.
    ///
    /// # Arguments
    /// * `in_val` - Vector input [`ValId`].
    /// * `out_ty` - Elemental output [`HlType`].
    /// * `sp` - Optional [`Span`].
    /// * `build_scalar` - Callback building the scalar operation inside the elemental body.
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    pub(super) fn emit_unary_elemental<F>(
        &mut self,
        in_val: ValId,
        out_ty: HlType,
        sp: Option<Span>,
        build_scalar: F,
    ) -> (ValId, HlType)
    where
        F: FnOnce(&mut Self, ValId, HlType) -> ValId,
    {
        let elem_dt = out_ty
            .as_tensor()
            .map_or(RDataType::AnySexp, |l| l.data_type);
        let elem_na = out_ty.as_tensor().map_or(NaState::MayContainNa, |l| l.na);
        let elem_ty = HlType::scalar_tensor(elem_dt, elem_na);

        let idx_val = self.ml.module.fresh_val();
        let body_bb = self.ml.module.alloc_block(vec![HlBlockParam {
            val: idx_val,
            ty: HlType::Index,
        }]);
        let saved_bb = self.cur_bb;
        self.cur_bb = body_bb;
        let elem_in = self.emit_one(
            elem_ty.clone(),
            HlOp::ElemAt {
                base: in_val,
                index: idx_val,
            },
            sp,
        );
        let res = build_scalar(self, elem_in, elem_ty);
        self.emit_no_result(HlOp::Yield { values: vec![res] }, sp);
        self.cur_bb = saved_bb;
        let body_reg = self.ml.module.alloc_region(vec![body_bb]);

        let out_v = self.emit_one(
            out_ty.clone(),
            HlOp::Elemental {
                inputs: vec![in_val],
                in_place_input: None,
                body: body_reg,
            },
            sp,
        );
        (out_v, out_ty)
    }

    /// Lowers binary operators (`:`, `%*%`, vectorized `hlrir.elemental`, short-circuit `&&`/`||`, S3 `Ops`).
    ///
    /// # Arguments
    /// * `op` - [`BinaryOp`].
    /// * `lhs` - LHS [`ExprId`].
    /// * `rhs` - RHS [`ExprId`].
    /// * `lat` - Inferred result [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_binary(
        &mut self,
        op: BinaryOp,
        lhs: ExprId,
        rhs: ExprId,
        lat: RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        if matches!(op, BinaryOp::LogicAnd | BinaryOp::LogicOr) {
            return self.lower_short_circuit_logic(op, lhs, rhs, lat, sp);
        }
        if let BinaryOp::Special(sym) = op
            && matches!(self.ml.resolve_sym(sym).as_str(), "%||%" | "%|%")
            && self.is_unshadowed(rook_sema::GuardedPrimitive::NullCoalesce)
        {
            return self.lower_null_coalesce(lhs, rhs, lat, sp);
        }
        let (lv, lty) = self.lower_expr(lhs);
        let (rv, rty) = self.lower_expr(rhs);
        let out_ty = HlType::Tensor(lat.clone());
        let both_unclassed = lty
            .as_tensor()
            .is_some_and(|t| t.object == ObjectState::GuaranteedUnclassed)
            && rty
                .as_tensor()
                .is_some_and(|t| t.object == ObjectState::GuaranteedUnclassed);

        if op == BinaryOp::Seq
            && both_unclassed
            && self.is_unshadowed(rook_sema::GuardedPrimitive::Seq)
        {
            let v = self.emit_one(out_ty.clone(), HlOp::CompactSeq { start: lv, end: rv }, sp);
            return (v, out_ty);
        }
        if let BinaryOp::Special(sym) = op
            && both_unclassed
            && self.ml.resolve_sym(sym) == "%*%"
        {
            let v = self.emit_one(out_ty.clone(), HlOp::MatMul { lhs: lv, rhs: rv }, sp);
            return (v, out_ty);
        }
        if let Some(aop) = self.resolve_binary_arith_op(op)
            && both_unclassed
            && self.binary_op_unshadowed(op)
        {
            let both_scalar = lty
                .as_tensor()
                .is_some_and(|t| matches!(t.shape, ShapeState::Scalar))
                && rty
                    .as_tensor()
                    .is_some_and(|t| matches!(t.shape, ShapeState::Scalar));
            if both_scalar {
                let mut scalar_lat = lat;
                scalar_lat.shape = ShapeState::Scalar;
                let scalar_ty = HlType::Tensor(scalar_lat);
                let v = self.emit_one(
                    scalar_ty.clone(),
                    HlOp::Arith {
                        op: aop,
                        lhs: lv,
                        rhs: rv,
                    },
                    sp,
                );
                return (v, scalar_ty);
            }
            return self.emit_binary_elemental(aop, lv, rv, out_ty, sp);
        }

        let op_sym = if let BinaryOp::Special(sym) = op {
            sym
        } else {
            let txt = op.as_str(self.ml.interner).to_owned();
            self.ml.intern(&txt)
        };
        let any_classed = lty
            .as_tensor()
            .is_some_and(|t| matches!(t.object, ObjectState::KnownClass(_)))
            || rty
                .as_tensor()
                .is_some_and(|t| matches!(t.object, ObjectState::KnownClass(_)));
        let call_op = if any_classed {
            HlOp::DispatchS3 {
                generic: op_sym,
                args: vec![lv, rv],
            }
        } else {
            HlOp::Call {
                callee: HlCallee::Builtin(op_sym),
                args: vec![lv, rv],
            }
        };
        let v = self.emit_one(out_ty.clone(), call_op, sp);
        (v, out_ty)
    }

    /// Emits a 2-input `hlrir.elemental` kernel computing `aop` per element.
    ///
    /// # Arguments
    /// * `aop` - [`HlArithOp`].
    /// * `lv` - LHS vector/scalar [`ValId`].
    /// * `rv` - RHS vector/scalar [`ValId`].
    /// * `out_ty` - Elemental output [`HlType`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn emit_binary_elemental(
        &mut self,
        aop: HlArithOp,
        lv: ValId,
        rv: ValId,
        out_ty: HlType,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let elem_dt = out_ty
            .as_tensor()
            .map_or(RDataType::AnySexp, |l| l.data_type);
        let elem_na = out_ty.as_tensor().map_or(NaState::MayContainNa, |l| l.na);
        let elem_ty = HlType::scalar_tensor(elem_dt, elem_na);

        let idx_val = self.ml.module.fresh_val();
        let body_bb = self.ml.module.alloc_block(vec![HlBlockParam {
            val: idx_val,
            ty: HlType::Index,
        }]);
        let saved_bb = self.cur_bb;
        self.cur_bb = body_bb;
        let el = self.emit_one(
            elem_ty.clone(),
            HlOp::ElemAt {
                base: lv,
                index: idx_val,
            },
            sp,
        );
        let er = self.emit_one(
            elem_ty.clone(),
            HlOp::ElemAt {
                base: rv,
                index: idx_val,
            },
            sp,
        );
        let sum = self.emit_one(
            elem_ty,
            HlOp::Arith {
                op: aop,
                lhs: el,
                rhs: er,
            },
            sp,
        );
        self.emit_no_result(HlOp::Yield { values: vec![sum] }, sp);
        self.cur_bb = saved_bb;
        let body_reg = self.ml.module.alloc_region(vec![body_bb]);

        let out_v = self.emit_one(
            out_ty.clone(),
            HlOp::Elemental {
                inputs: vec![lv, rv],
                in_place_input: None,
                body: body_reg,
            },
            sp,
        );
        (out_v, out_ty)
    }

    /// Lowers short-circuit `&&` and `||` using `hlrir.scf.if`.
    ///
    /// # Arguments
    /// * `op` - `LogicAnd` or `LogicOr`.
    /// * `lhs` - LHS [`ExprId`].
    /// * `rhs` - Conditionally evaluated RHS [`ExprId`].
    /// * `lat` - Result [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_short_circuit_logic(
        &mut self,
        op: BinaryOp,
        lhs: ExprId,
        rhs: ExprId,
        lat: RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let (lv, _) = self.lower_expr(lhs);
        let out_ty = HlType::Tensor(lat);
        let saved_bb = self.cur_bb;

        let then_bb = self.ml.module.alloc_block(Vec::new());
        self.cur_bb = then_bb;
        let then_v = if op == BinaryOp::LogicAnd {
            self.lower_expr(rhs).0
        } else {
            self.emit_const_scalar(HlScalar::Logical(RLogical::True), sp)
        };
        self.emit_no_result(
            HlOp::Yield {
                values: vec![then_v],
            },
            sp,
        );
        let then_region = self.ml.module.alloc_region(vec![then_bb]);

        let else_bb = self.ml.module.alloc_block(Vec::new());
        self.cur_bb = else_bb;
        let else_v = if op == BinaryOp::LogicAnd {
            self.emit_const_scalar(HlScalar::Logical(RLogical::False), sp)
        } else {
            self.lower_expr(rhs).0
        };
        self.emit_no_result(
            HlOp::Yield {
                values: vec![else_v],
            },
            sp,
        );
        let else_region = self.ml.module.alloc_region(vec![else_bb]);

        self.cur_bb = saved_bb;
        let res = self.emit_one(
            out_ty.clone(),
            HlOp::ScfIf {
                cond: lv,
                then_region,
                else_region,
            },
            sp,
        );
        (res, out_ty)
    }

    /// Lowers R 4.4-4.6 null-coalescing `lhs %|% rhs` to `is.null(lhs)` + `hlrir.scf.if`,
    /// evaluating `lhs` once and lazily evaluating `rhs` only when `is.null(lhs)` is `TRUE`.
    ///
    /// # Arguments
    /// * `lhs` - Left-hand [`ExprId`].
    /// * `rhs` - Lazily evaluated fallback [`ExprId`].
    /// * `lat` - Result [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_null_coalesce(
        &mut self,
        lhs: ExprId,
        rhs: ExprId,
        lat: RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let (lv, _) = self.lower_expr(lhs);
        let is_null_sym = self.ml.intern("is.null");
        let cond_ty = HlType::scalar_tensor(RDataType::Logical, NaState::GuaranteedNoNa);
        let cond_v = self.emit_one(
            cond_ty,
            HlOp::Call {
                callee: HlCallee::Builtin(is_null_sym),
                args: vec![lv],
            },
            sp,
        );

        let out_ty = HlType::Tensor(lat);
        let saved_bb = self.cur_bb;

        let then_bb = self.ml.module.alloc_block(Vec::new());
        self.cur_bb = then_bb;
        let rhs_v = self.lower_expr(rhs).0;
        self.emit_no_result(
            HlOp::Yield {
                values: vec![rhs_v],
            },
            sp,
        );
        let then_region = self.ml.module.alloc_region(vec![then_bb]);

        let else_bb = self.ml.module.alloc_block(Vec::new());
        self.cur_bb = else_bb;
        self.emit_no_result(HlOp::Yield { values: vec![lv] }, sp);
        let else_region = self.ml.module.alloc_region(vec![else_bb]);

        self.cur_bb = saved_bb;
        let res = self.emit_one(
            out_ty.clone(),
            HlOp::ScfIf {
                cond: cond_v,
                then_region,
                else_region,
            },
            sp,
        );
        (res, out_ty)
    }

    /// Maps `op` (including `%/%` and `%%`) to [`HlArithOp`] when representable.
    ///
    /// # Arguments
    /// * `op` - AST [`BinaryOp`].
    ///
    /// # Returns
    /// `Some(HlArithOp)` or `None`.
    fn resolve_binary_arith_op(&mut self, op: BinaryOp) -> Option<HlArithOp> {
        if let BinaryOp::Special(sym) = op {
            return match self.ml.resolve_sym(sym).as_str() {
                "%/%" => Some(HlArithOp::IntDiv),
                "%%" => Some(HlArithOp::Modulo),
                _ => None,
            };
        }
        Self::map_arith_op(op)
    }

    /// Maps an AST [`BinaryOp`] to [`HlArithOp`] when directly representable.
    ///
    /// # Arguments
    /// * `op` - AST [`BinaryOp`].
    ///
    /// # Returns
    /// `Some(HlArithOp)` or `None`.
    const fn map_arith_op(op: BinaryOp) -> Option<HlArithOp> {
        match op {
            BinaryOp::Add => Some(HlArithOp::Add),
            BinaryOp::Sub => Some(HlArithOp::Sub),
            BinaryOp::Mul => Some(HlArithOp::Mul),
            BinaryOp::Div => Some(HlArithOp::Div),
            BinaryOp::Pow => Some(HlArithOp::Pow),
            BinaryOp::EqEq => Some(HlArithOp::Eq),
            BinaryOp::Ne => Some(HlArithOp::Ne),
            BinaryOp::Lt => Some(HlArithOp::Lt),
            BinaryOp::Le => Some(HlArithOp::Le),
            BinaryOp::Gt => Some(HlArithOp::Gt),
            BinaryOp::Ge => Some(HlArithOp::Ge),
            BinaryOp::BitAnd | BinaryOp::LogicAnd => Some(HlArithOp::And),
            BinaryOp::BitOr | BinaryOp::LogicOr => Some(HlArithOp::Or),
            BinaryOp::Seq | BinaryOp::Special(_) | BinaryOp::Formula | BinaryOp::Help => None,
        }
    }

    /// Checks whether a tracked primitive is proven unshadowed in `self.frame_scope`.
    ///
    /// # Arguments
    /// * `prim` - [`rook_sema::GuardedPrimitive`].
    ///
    /// # Returns
    /// `true` when proven unshadowed.
    pub(super) fn is_unshadowed(&self, prim: rook_sema::GuardedPrimitive) -> bool {
        self.ml
            .sema
            .primitive_guard(self.frame_scope, prim, self.ml.interner)
            .is_ok_and(|s| s == PrimitiveGuardStatus::ProvenUnshadowed)
    }

    /// Checks whether `op`'s underlying `base` primitive is unshadowed in `self.frame_scope`.
    ///
    /// # Arguments
    /// * `op` - [`BinaryOp`].
    ///
    /// # Returns
    /// `true` when unshadowed.
    fn binary_op_unshadowed(&self, op: BinaryOp) -> bool {
        match op {
            BinaryOp::Add => self.is_unshadowed(rook_sema::GuardedPrimitive::Add),
            BinaryOp::Sub => self.is_unshadowed(rook_sema::GuardedPrimitive::Sub),
            BinaryOp::Mul => self.is_unshadowed(rook_sema::GuardedPrimitive::Mul),
            BinaryOp::Div => self.is_unshadowed(rook_sema::GuardedPrimitive::Div),
            BinaryOp::Pow
            | BinaryOp::Seq
            | BinaryOp::Special(_)
            | BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge
            | BinaryOp::EqEq
            | BinaryOp::Ne
            | BinaryOp::BitAnd
            | BinaryOp::LogicAnd
            | BinaryOp::BitOr
            | BinaryOp::LogicOr
            | BinaryOp::Formula
            | BinaryOp::Help => true,
        }
    }
}
