// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unboxed scalar (`f64`/`i32`) and inline `SmallF64Slot` SROA lowering methods on `PlanBuilder`.

use super::eligibility::sym_str;
use super::indices::{LocalSlotIdx, RegIdx};
use super::opcodes::{FastArithKind, FastRegOp};
use super::{
    DeferredAxpyStub, PlanBuilder, as_binary_call, as_unary_call, call_args_slice,
    extract_self_square, rewrite_f64_dst,
};
use crate::fast_scalar::{
    F64RegIdx, FastMath1Op, I32RegIdx, SlotStaticRep, SmallVecSlotIdx, literal_finite_i32,
    literal_scalar_f64, match_small_axpy_reps, unwrap_parens,
};
use rook_core::RDouble;
use rook_eval_core::value::RVal;

impl PlanBuilder {
    /// Lowers `var <- rhs` when `slot` has [`SlotStaticRep::FixedF64Vec`].
    ///
    /// # Arguments
    /// * `var_name` - Assigned local variable name.
    /// * `slot` - Target [`LocalSlotIdx`].
    /// * `vec_spec` - `(len, SmallVecSlotIdx)` fixed-vector metadata.
    /// * `rhs` - Right-hand side expression.
    /// * `need_val` - Whether assignment value is consumed.
    ///
    /// # Returns
    /// Output [`RegIdx`].
    pub(super) fn lower_fixed_vec_assign(
        &mut self,
        var_name: &str,
        slot: LocalSlotIdx,
        vec_spec: (u16, SmallVecSlotIdx),
        rhs: &RVal,
        need_val: bool,
    ) -> RegIdx {
        let (len, sv) = vec_spec;
        if let Some(axpy) = match_small_axpy_reps(rhs, len, &self.slot_names, &self.slot_reps) {
            let x_slot = axpy.x_slot;
            let y_slot = axpy.y_slot;
            let negate_term = axpy.negate_term;
            let alpha_expr = axpy.alpha_expr.clone();
            return self.lower_small_axpy_assign(
                (var_name, slot, sv),
                (x_slot, y_slot, negate_term),
                &alpha_expr,
                (rhs, need_val),
            );
        }
        let c_args = call_args_slice(rhs);
        if !need_val
            && c_args
                .iter()
                .all(|(_, a_e)| literal_scalar_f64(a_e).is_some_and(|d| d.to_bits() == 0))
        {
            self.ops.push(FastRegOp::ResetZeroSmallF64Vec {
                sv,
                len: u8::try_from(len).unwrap_or(1),
            });
            return RegIdx::from_raw(0);
        }
        let mut elems = Vec::with_capacity(c_args.len());
        for (_, a_e) in c_args {
            elems.push(self.lower_f64_temp(a_e));
        }
        let dst = need_val.then(|| self.alloc_reg());
        self.ops.push(FastRegOp::ConstructSmallF64Vec {
            slot,
            sv,
            elems: elems.into_boxed_slice(),
            dst,
        });
        dst.unwrap_or(RegIdx::from_raw(0))
    }

    /// Lowers a small-vector `AXPY` assignment (`slot <- x_slot +/- alpha * y_slot`).
    ///
    /// # Arguments
    /// * `dst_target` - `(var_name, slot, sv)` assigned local name, [`LocalSlotIdx`], and [`SmallVecSlotIdx`].
    /// * `xy_spec` - `(x_slot, y_slot, negate_term)` vector terms.
    /// * `alpha_expr` - Scalar multiplier expression.
    /// * `rhs_and_need` - `(full_rhs, need_val)` fallback context.
    ///
    /// # Returns
    /// Output [`RegIdx`].
    fn lower_small_axpy_assign(
        &mut self,
        dst_target: (&str, LocalSlotIdx, SmallVecSlotIdx),
        xy_spec: (LocalSlotIdx, LocalSlotIdx, bool),
        alpha_expr: &RVal,
        rhs_and_need: (&RVal, bool),
    ) -> RegIdx {
        let (var_name, slot, sv) = dst_target;
        let (x_slot, y_slot, negate_term) = xy_spec;
        let (rhs, need_val) = rhs_and_need;
        let x_sv = self.slot_rep(x_slot).small_vec_or_zero();
        let y_sv = self.slot_rep(y_slot).small_vec_or_zero();
        let dst = need_val.then(|| self.alloc_reg());
        if let Some(alpha) = self.try_lower_f64_temp(alpha_expr) {
            self.ops.push(FastRegOp::SmallF64AxpyLocal {
                dst_slot: slot,
                dst_sv: sv,
                x_slot,
                x_sv,
                alpha,
                y_slot,
                y_sv,
                negate_term,
                guard_bool: None,
                dst,
            });
            return dst.unwrap_or(RegIdx::from_raw(0));
        }
        if let Some((freg, breg)) = self.get_or_alloc_entry_formal_f64(alpha_expr) {
            let axpy_inst_idx = self.ops.len();
            self.ops.push(FastRegOp::SmallF64AxpyLocal {
                dst_slot: slot,
                dst_sv: sv,
                x_slot,
                x_sv,
                alpha: freg,
                y_slot,
                y_sv,
                negate_term,
                guard_bool: Some((breg, 0)),
                dst,
            });
            let resume_pc = self.current_pc();
            self.deferred_axpy_stubs.push(DeferredAxpyStub {
                axpy_inst_idx,
                slot,
                var_name: var_name.to_owned(),
                rhs: rhs.clone(),
                dst,
                resume_pc,
            });
            return dst.unwrap_or(RegIdx::from_raw(0));
        }
        let alpha_boxed = self.lower_expr(alpha_expr, true, false);
        let alpha_f64 = self.alloc_f64_reg();
        let guard_idx = self.ops.len();
        self.ops.push(FastRegOp::UnboxF64Guard {
            dst: alpha_f64,
            src: alpha_boxed,
            deopt_pc: 0,
        });
        self.ops.push(FastRegOp::SmallF64AxpyLocal {
            dst_slot: slot,
            dst_sv: sv,
            x_slot,
            x_sv,
            alpha: alpha_f64,
            y_slot,
            y_sv,
            negate_term,
            guard_bool: None,
            dst,
        });
        let j_done = self.ops.len();
        self.ops.push(FastRegOp::Jump { target_pc: 0 });
        let deopt_pc = self.current_pc();
        self.patch_jump(guard_idx, deopt_pc);
        let fb_src = self.lower_rhs_with_self_update(rhs, Some((var_name, slot)));
        self.ops.push(FastRegOp::StoreLocal {
            slot,
            src: fb_src,
            dst,
        });
        let done_pc = self.current_pc();
        self.patch_jump(j_done, done_pc);
        dst.unwrap_or(RegIdx::from_raw(0))
    }

    /// Attempts to lower `expr` as a pure unboxed `f64` scalar expression.
    ///
    /// # Arguments
    /// * `expr` - Candidate scalar `double` expression.
    ///
    /// # Returns
    /// `Some(F64RegIdx)` on success, else `None`.
    fn try_lower_f64_temp(&mut self, expr: &RVal) -> Option<F64RegIdx> {
        let expr = unwrap_parens(expr);
        if let Some(rd) = literal_scalar_f64(expr) {
            let dst = self.alloc_f64_reg();
            self.ops.push(FastRegOp::LoadConstF64 {
                dst,
                bits: rd.to_bits(),
            });
            return Some(dst);
        }
        if let RVal::Symbol(s) = expr {
            let slot = self.find_slot(s)?;
            if let SlotStaticRep::UnboxedF64(freg) = self.slot_rep(slot) {
                return Some(freg);
            }
            return None;
        }
        if let Some(inner) = as_unary_call(expr, "+") {
            return self.try_lower_f64_temp(inner);
        }
        if let Some(inner) = as_unary_call(expr, "-") {
            let src = self.try_lower_f64_temp(inner)?;
            let dst = self.alloc_f64_reg();
            self.ops.push(FastRegOp::F64UnaryNeg { dst, src });
            return Some(dst);
        }
        if let Some(fused) = self.try_lower_f64_superinst(expr) {
            return Some(fused);
        }
        let RVal::Call(lc) = expr else {
            return None;
        };
        let head = sym_str(&lc.head);
        if let Some(kind) = FastArithKind::from_op_str(head)
            && let [(None, a0), (None, a1)] = lc.args.as_slice()
        {
            let lhs = self.try_lower_f64_temp(a0)?;
            let rhs = self.try_lower_f64_temp(a1)?;
            let dst = self.alloc_f64_reg();
            self.ops.push(FastRegOp::F64Arith {
                dst,
                kind,
                lhs,
                rhs,
            });
            return Some(dst);
        }
        if let Some(op) = FastMath1Op::from_name(head)
            && let [(None, a0)] = lc.args.as_slice()
        {
            let src = self.try_lower_f64_temp(a0)?;
            let dst = self.alloc_f64_reg();
            self.ops.push(FastRegOp::F64Math1 { dst, op, src });
            return Some(dst);
        }
        if let Some((RVal::Symbol(vname), idx_e)) = as_binary_call(expr, "[")
            && let Some(base_slot) = self.find_slot(vname)
            && let SlotStaticRep::FixedF64Vec { sv, .. } = self.slot_rep(base_slot)
        {
            let idx = self.try_lower_i32_temp(idx_e)?;
            let dst = self.alloc_f64_reg();
            self.ops.push(FastRegOp::VecGetF64ByI32 {
                dst,
                base_slot,
                sv,
                idx,
            });
            return Some(dst);
        }
        None
    }

    /// Recognizes `F64SumSq3Eps`, `F64Fma`, `VecSubPairF64`, and `F64InvR3` superinstructions.
    ///
    /// # Arguments
    /// * `expr` - Unwrapped candidate `f64` expression.
    ///
    /// # Returns
    /// `Some(F64RegIdx)` if lowered as a fused superinstruction.
    fn try_lower_f64_superinst(&mut self, expr: &RVal) -> Option<F64RegIdx> {
        if let Some((a0, a1)) = as_binary_call(expr, "+") {
            if let Some(eps_rd) = literal_scalar_f64(a1)
                && let Some((ea, eb, ec)) = extract_sum_sq3_exprs(a0)
            {
                let a = self.try_lower_f64_temp(ea)?;
                let b = self.try_lower_f64_temp(eb)?;
                let c = self.try_lower_f64_temp(ec)?;
                let dst = self.alloc_f64_reg();
                self.ops.push(FastRegOp::F64SumSq3Eps {
                    dst,
                    a,
                    b,
                    c,
                    eps_bits: eps_rd.to_bits(),
                });
                return Some(dst);
            }
            if let Some((ma, mb)) = as_binary_call(a1, "*") {
                let c = self.try_lower_f64_temp(a0)?;
                let a = self.try_lower_f64_temp(ma)?;
                let b = self.try_lower_f64_temp(mb)?;
                let dst = self.alloc_f64_reg();
                self.ops.push(FastRegOp::F64Fma { dst, a, b, c });
                return Some(dst);
            }
            if let Some((ma, mb)) = as_binary_call(a0, "*") {
                let a = self.try_lower_f64_temp(ma)?;
                let b = self.try_lower_f64_temp(mb)?;
                let c = self.try_lower_f64_temp(a1)?;
                let dst = self.alloc_f64_reg();
                self.ops.push(FastRegOp::F64Fma { dst, a, b, c });
                return Some(dst);
            }
        }
        if let Some((l_sub, r_sub)) = as_binary_call(expr, "-")
            && let (Some((RVal::Symbol(lv_nm), li_e)), Some((RVal::Symbol(rv_nm), ri_e))) =
                (as_binary_call(l_sub, "["), as_binary_call(r_sub, "["))
            && lv_nm == rv_nm
            && let Some(base_slot) = self.find_slot(lv_nm)
            && let SlotStaticRep::FixedF64Vec { sv, .. } = self.slot_rep(base_slot)
        {
            let idx_a = self.try_lower_i32_temp(li_e)?;
            let idx_b = self.try_lower_i32_temp(ri_e)?;
            let dst = self.alloc_f64_reg();
            self.ops.push(FastRegOp::VecSubPairF64 {
                dst,
                base_slot,
                sv,
                idx_a,
                idx_b,
            });
            return Some(dst);
        }
        if let Some((num_e, den_e)) = as_binary_call(expr, "/")
            && literal_scalar_f64(num_e).is_some_and(|d| d == RDouble::ONE)
            && let Some(r_expr) = extract_r_times_sqrt_r(den_e)
        {
            let src = self.try_lower_f64_temp(r_expr)?;
            let dst = self.alloc_f64_reg();
            self.ops.push(FastRegOp::F64InvR3 { dst, src });
            return Some(dst);
        }
        None
    }

    /// Lowers a pre-validated `F64Scalar` expression into an [`F64RegIdx`].
    ///
    /// # Arguments
    /// * `expr` - Validated `F64Scalar` expression.
    ///
    /// # Returns
    /// Resulting [`F64RegIdx`].
    pub(super) fn lower_f64_temp(&mut self, expr: &RVal) -> F64RegIdx {
        self.try_lower_f64_temp(expr)
            .unwrap_or(F64RegIdx::from_raw(0))
    }

    /// Lowers a pre-validated `F64Scalar` expression and writes its value into `target`.
    ///
    /// # Arguments
    /// * `expr` - Validated `F64Scalar` expression.
    /// * `target` - Destination [`F64RegIdx`].
    pub(super) fn lower_f64_into(&mut self, expr: &RVal, target: F64RegIdx) {
        let src = self.lower_f64_temp(expr);
        if src == target {
            return;
        }
        if src.raw() >= self.reserved_f64_regs {
            let _ = self
                .ops
                .last_mut()
                .map(|last| rewrite_f64_dst(last, src, target));
            return;
        }
        self.ops.push(FastRegOp::MoveF64 { dst: target, src });
    }

    /// Attempts to lower `expr` as a pure unboxed `i32` scalar expression.
    ///
    /// # Arguments
    /// * `expr` - Candidate integer expression.
    ///
    /// # Returns
    /// `Some(I32RegIdx)` on success, else `None`.
    fn try_lower_i32_temp(&mut self, expr: &RVal) -> Option<I32RegIdx> {
        let expr = unwrap_parens(expr);
        if let Some(raw) = literal_finite_i32(expr) {
            let dst = self.alloc_i32_reg();
            self.ops.push(FastRegOp::LoadConstI32 { dst, raw });
            return Some(dst);
        }
        if let RVal::Symbol(s) = expr {
            let slot = self.find_slot(s)?;
            if let SlotStaticRep::UnboxedI32 { reg, .. } = self.slot_rep(slot) {
                return Some(reg);
            }
            return None;
        }
        let (negate, a0, a1) = if let Some((l, r)) = as_binary_call(expr, "+") {
            (false, l, r)
        } else if let Some((l, r)) = as_binary_call(expr, "-") {
            (true, l, r)
        } else {
            return None;
        };
        if let Some(imm) = literal_finite_i32(a1) {
            let src = self.try_lower_i32_temp(a0)?;
            let eff_imm = if negate { imm.saturating_neg() } else { imm };
            let dst = self.alloc_i32_reg();
            self.ops.push(FastRegOp::I32AddImm {
                dst,
                src,
                imm: eff_imm,
            });
            return Some(dst);
        }
        if !negate && let Some(imm) = literal_finite_i32(a0) {
            let src = self.try_lower_i32_temp(a1)?;
            let dst = self.alloc_i32_reg();
            self.ops.push(FastRegOp::I32AddImm { dst, src, imm });
            return Some(dst);
        }
        None
    }

    /// Lowers a pre-validated `I32Scalar` expression into an [`I32RegIdx`].
    ///
    /// # Arguments
    /// * `expr` - Validated `I32Scalar` expression.
    ///
    /// # Returns
    /// Resulting [`I32RegIdx`].
    pub(super) fn lower_i32_temp(&mut self, expr: &RVal) -> I32RegIdx {
        self.try_lower_i32_temp(expr)
            .unwrap_or(I32RegIdx::from_raw(0))
    }

    /// Lowers a pre-validated `I32Scalar` expression and writes its value into `target`.
    ///
    /// # Arguments
    /// * `expr` - Validated `I32Scalar` expression.
    /// * `target` - Destination [`I32RegIdx`].
    pub(super) fn lower_i32_into(&mut self, expr: &RVal, target: I32RegIdx) {
        let src = self.lower_i32_temp(expr);
        if src != target {
            self.ops.push(FastRegOp::MoveI32 { dst: target, src });
        }
    }

    /// Recognizes `v[idx_e] <- v[idx_e] +/- (m[m_idx_e] * a_e) * b_e` and emits `VecAddScaledProdInPlace`.
    ///
    /// # Arguments
    /// * `slot` - Target vector [`LocalSlotIdx`].
    /// * `sv` - Target [`SmallVecSlotIdx`].
    /// * `idx_e` - Target 1-based index expression.
    /// * `rhs` - Right-hand side expression.
    ///
    /// # Returns
    /// `true` when matched and emitted.
    pub(super) fn try_emit_vec_add_scaled_prod(
        &mut self,
        slot: LocalSlotIdx,
        sv: SmallVecSlotIdx,
        idx_e: &RVal,
        rhs: &RVal,
    ) -> bool {
        let (negate, l_sub, outer_mul) = if let Some((l, r)) = as_binary_call(rhs, "+") {
            (false, l, r)
        } else if let Some((l, r)) = as_binary_call(rhs, "-") {
            (true, l, r)
        } else {
            return false;
        };
        let Some((RVal::Symbol(lv_nm), li_e)) = as_binary_call(l_sub, "[") else {
            return false;
        };
        if self.find_slot(lv_nm) != Some(slot) || li_e != idx_e {
            return false;
        }
        let Some((inner_mul, b_e)) = as_binary_call(outer_mul, "*") else {
            return false;
        };
        let Some((m_sub, a_e)) = as_binary_call(inner_mul, "*") else {
            return false;
        };
        let Some((RVal::Symbol(mv_nm), mi_e)) = as_binary_call(m_sub, "[") else {
            return false;
        };
        let m_slot = self.find_slot(mv_nm).unwrap_or(LocalSlotIdx::from_raw(0));
        let m_sv = self.slot_rep(m_slot).small_vec_or_zero();
        let idx = self.lower_i32_temp(idx_e);
        let m_idx = self.lower_i32_temp(mi_e);
        let a = self.lower_f64_temp(a_e);
        let b = self.lower_f64_temp(b_e);
        self.ops.push(FastRegOp::VecAddScaledProdInPlace {
            slot,
            sv,
            idx,
            m_slot,
            m_sv,
            m_idx,
            a,
            b,
            negate,
        });
        true
    }
}

/// Matches `(a * a + b * b) + c * c` returning `Some((a, b, c))`.
///
/// # Arguments
/// * `expr` - Candidate sum-of-3-squares expression.
///
/// # Returns
/// `Some((a, b, c))` when matched.
fn extract_sum_sq3_exprs(expr: &RVal) -> Option<(&RVal, &RVal, &RVal)> {
    let (ab_sum, c_sq) = as_binary_call(expr, "+")?;
    let (a_sq, b_sq) = as_binary_call(ab_sum, "+")?;
    Some((
        extract_self_square(a_sq)?,
        extract_self_square(b_sq)?,
        extract_self_square(c_sq)?,
    ))
}

/// Matches `(r * sqrt(r))` or `r * sqrt(r)` returning `Some(r)`.
///
/// # Arguments
/// * `expr` - Candidate denominator expression.
///
/// # Returns
/// `Some(r)` when matched.
fn extract_r_times_sqrt_r(expr: &RVal) -> Option<&RVal> {
    let (r_e, sq_call) = as_binary_call(expr, "*")?;
    let sq_arg = as_unary_call(sq_call, "sqrt")?;
    (r_e == sq_arg).then_some(r_e)
}
