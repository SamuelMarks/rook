// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `for`/`while`/`repeat`, Mandelbrot recurrence, elemental kernel fusion, and self-call lowering.

use super::compiler_expr::compile_closure_plan_with_kernels;
use super::eligibility::{is_direct_fast_builtin, is_valid_local_slot_name, sym_str};
use super::indices::{BaseGuardEpoch, ClosurePurityTier, LocalSlotIdx, RegIdx};
use super::opcodes::{
    ElementalKernelOp, FastArithKind, FastRegOp, MandelbrotLoopPayload, NativeCallPayload,
    SelfCallPayload,
};
use super::{
    LoopPatchCtx, PlanBuilder, as_assign_pair, as_binary_call, as_unary_call, extract_self_square,
};
use crate::fast_scalar::{SlotStaticRep, literal_finite_i32, literal_scalar_f64, unwrap_parens};
use rook_eval_core::value::{ClosureVal, LangCall, RVal};
use rook_eval_core::vm::Vm;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Matched 4-statement coupled Mandelbrot vector recurrence loop body descriptor.
struct MandelbrotBodyMatch<'a> {
    /// Mutable real component variable name (`zr`).
    real_var: &'a str,
    /// Mutable imaginary component variable name (`zi`).
    imag_var: &'a str,
    /// Loop-local real-squared temporary variable name (`zr2`).
    real_sq_var: &'a str,
    /// Loop-local imaginary-squared temporary variable name (`zi2`).
    imag_sq_var: &'a str,
    /// Read-only real offset vector variable name (`cr`).
    c_real_var: &'a str,
    /// Read-only imaginary offset vector variable name (`ci`).
    c_imag_var: &'a str,
    /// Raw IEEE-754 bits of the scalar multiplier (`2.0`).
    scale_bits: u64,
}

/// Upgrades `cl.fast_plan` in place with `SelfCall` / `TailSelfCall` opcodes when bound in `.GlobalEnv`.
///
/// # Arguments
/// * `cl` - Mutable reference-counted [`ClosureVal`] being bound in `.GlobalEnv`.
/// * `bound_name` - Assigned `.GlobalEnv` symbol name.
/// * `epoch` - Current [`BaseGuardEpoch`].
pub fn try_upgrade_self_plan(cl: &mut Rc<ClosureVal>, bound_name: &str, epoch: BaseGuardEpoch) {
    try_upgrade_self_plan_with_kernels(cl, bound_name, epoch, &BTreeMap::new());
}

/// Upgrades `cl.fast_plan` in place with `SelfCall` / `TailSelfCall` and `CallNativeKernel` opcodes.
///
/// # Arguments
/// * `cl` - Mutable reference-counted [`ClosureVal`] being bound in `.GlobalEnv`.
/// * `bound_name` - Assigned `.GlobalEnv` symbol name.
/// * `epoch` - Current [`BaseGuardEpoch`].
/// * `known_kernels` - Registered `.GlobalEnv` native kernel `(KernelId, arity)` map.
pub fn try_upgrade_self_plan_with_kernels(
    cl: &mut Rc<ClosureVal>,
    bound_name: &str,
    epoch: BaseGuardEpoch,
    known_kernels: &BTreeMap<String, (rook_rt_core::KernelId, u16)>,
) {
    if cl.env_id == Vm::GLOBAL_ENV
        && epoch == BaseGuardEpoch::INITIAL
        && cl.purity_tier == ClosurePurityTier::EligibleFastPlan
        && is_valid_local_slot_name(bound_name)
        && (expr_mentions_symbol(&cl.body, bound_name) || !known_kernels.is_empty())
        && cl
            .fast_plan
            .as_ref()
            .is_none_or(|p| p.self_name.as_deref() != Some(bound_name))
    {
        Rc::make_mut(cl).fast_plan = compile_closure_plan_with_kernels(
            &cl.params,
            &cl.body,
            epoch,
            Some(bound_name),
            known_kernels,
        );
    }
}

/// Counts total occurrences of `Symbol(target_sym)` inside `expr`.
///
/// # Arguments
/// * `expr` - Candidate expression subtree.
/// * `target_sym` - Symbol name to count.
///
/// # Returns
/// Total occurrence count of `Symbol(target_sym)` inside `expr`.
fn count_symbol_mentions(expr: &RVal, target_sym: &str) -> usize {
    match expr {
        RVal::Symbol(s) => usize::from(s == target_sym),
        RVal::Call(lc) => lc.args.iter().fold(
            count_symbol_mentions(&lc.head, target_sym),
            |acc, (_, a)| acc.saturating_add(count_symbol_mentions(a, target_sym)),
        ),
        RVal::Null
        | RVal::MissingArg
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => 0,
    }
}

/// Returns `true` if `expr` references `target_sym` anywhere in its subtree.
///
/// # Arguments
/// * `expr` - Candidate expression.
/// * `target_sym` - Variable name to check.
///
/// # Returns
/// `true` iff `Symbol(target_sym)` appears inside `expr`.
pub(super) fn expr_mentions_symbol(expr: &RVal, target_sym: &str) -> bool {
    match expr {
        RVal::Symbol(s) => s == target_sym,
        RVal::Call(lc) => {
            expr_mentions_symbol(&lc.head, target_sym)
                || lc
                    .args
                    .iter()
                    .any(|(_, a)| expr_mentions_symbol(a, target_sym))
        }
        RVal::Null
        | RVal::MissingArg
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => false,
    }
}

impl PlanBuilder {
    /// Lowers an operand taking `take_slot` by move when `expr` is `Symbol(slot_name)` or `(slot <op> k)`.
    ///
    /// # Arguments
    /// * `expr` - Operand expression.
    /// * `take_slot` - Optional `(slot_name, LocalSlotIdx)` eligible for `TakeLocal`.
    ///
    /// # Returns
    /// Operand [`RegIdx`].
    pub(super) fn lower_operand_with_take(
        &mut self,
        expr: &RVal,
        take_slot: Option<(&str, LocalSlotIdx)>,
    ) -> RegIdx {
        if let (RVal::Symbol(s), Some((target_name, slot))) = (expr, take_slot)
            && s == target_name
        {
            let dst = self.alloc_reg();
            self.ops.push(FastRegOp::TakeLocal { dst, slot });
            return dst;
        }
        if let (RVal::Call(lc), Some((target_name, slot))) = (expr, take_slot)
            && let Some(kind) = FastArithKind::from_op_str(sym_str(&lc.head))
            && let [(_, a0), (_, a1)] = lc.args.as_slice()
            && matches!(a0, RVal::Symbol(s) if s == target_name)
            && !expr_mentions_symbol(a1, target_name)
        {
            let lhs = self.alloc_reg();
            self.ops.push(FastRegOp::TakeLocal { dst: lhs, slot });
            let rhs = self.lower_expr(a1, true, false);
            let dst = self.alloc_reg();
            self.ops.push(FastRegOp::BinArith {
                dst,
                kind,
                lhs,
                rhs,
            });
            return dst;
        }
        self.lower_expr(expr, true, false)
    }

    /// Lowers fused elemental (`Fma`, `Fms`, `SubAdd`, `ScaledMulAdd`, `SumSq2`) or binary arithmetic.
    ///
    /// # Arguments
    /// * `rhs_expr` - Expression to lower.
    /// * `self_slot` - Optional `(lhs_name, LocalSlotIdx)` when lowering `lhs_name <- rhs_expr`.
    ///
    /// # Returns
    /// Computed [`RegIdx`].
    pub(super) fn lower_rhs_with_self_update(
        &mut self,
        rhs_expr: &RVal,
        self_slot: Option<(&str, LocalSlotIdx)>,
    ) -> RegIdx {
        if let RVal::Call(lc) = rhs_expr
            && let [(_, a0), (_, a1)] = lc.args.as_slice()
        {
            let head = sym_str(&lc.head);
            if head == "+"
                && let Some(fused) = self.try_lower_fused_add_elemental(a0, a1, self_slot)
            {
                return fused;
            }
            if head == "-"
                && let Some((ma, mb)) = as_binary_call(a0, "*")
            {
                let take_a = self_slot.filter(|(nm, _)| {
                    !expr_mentions_symbol(mb, nm) && !expr_mentions_symbol(a1, nm)
                });
                let ra = self.lower_operand_with_take(ma, take_a);
                let rb = self.lower_expr(mb, true, false);
                let rc = self.lower_expr(a1, true, false);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::Elemental {
                    dst,
                    kernel: ElementalKernelOp::Fms,
                    a: ra,
                    b: rb,
                    c: rc,
                });
                return dst;
            }
            if let Some(kind) = FastArithKind::from_op_str(head) {
                let take_l = self_slot.filter(|(nm, _)| !expr_mentions_symbol(a1, nm));
                let lhs = self.lower_operand_with_take(a0, take_l);
                let rhs = self.lower_expr(a1, true, false);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::BinArith {
                    dst,
                    kind,
                    lhs,
                    rhs,
                });
                return dst;
            }
        }
        self.lower_expr(rhs_expr, true, false)
    }

    /// Attempts fused `+` elemental lowering (`SumSq2`, `ScaledMulAdd`, `Fma`, `SubAdd`).
    ///
    /// # Arguments
    /// * `a0` - Left addend expression.
    /// * `a1` - Right addend expression.
    /// * `self_slot` - Optional `(lhs_name, LocalSlotIdx)` for `TakeLocal` ownership transfer.
    ///
    /// # Returns
    /// `Some(RegIdx)` when fused into `FastRegOp::Elemental`.
    fn try_lower_fused_add_elemental(
        &mut self,
        a0: &RVal,
        a1: &RVal,
        self_slot: Option<(&str, LocalSlotIdx)>,
    ) -> Option<RegIdx> {
        if let (Some((x0, x1)), Some((y0, y1))) = (as_binary_call(a0, "*"), as_binary_call(a1, "*"))
            && let (RVal::Symbol(sx0), RVal::Symbol(sx1), RVal::Symbol(sy0), RVal::Symbol(sy1)) =
                (x0, x1, y0, y1)
            && sx0 == sx1
            && sy0 == sy1
        {
            let ra = self.lower_expr(x0, true, false);
            let rb = self.lower_expr(y0, true, false);
            let dst = self.alloc_reg();
            self.ops.push(FastRegOp::Elemental {
                dst,
                kernel: ElementalKernelOp::SumSq2,
                a: ra,
                b: rb,
                c: RegIdx::from_raw(0),
            });
            return Some(dst);
        }
        if let RVal::Call(mul_lc) = a0
            && sym_str(&mul_lc.head) == "*"
        {
            let ma = mul_lc.args.first().map_or(&RVal::Null, |(_, v)| v);
            let mb = mul_lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
            if let Some((lit_e, inner_a)) = as_binary_call(ma, "*")
                && let Some(sc_rd) = literal_scalar_f64(lit_e)
            {
                let take_c = self_slot.filter(|(nm, _)| {
                    !expr_mentions_symbol(inner_a, nm) && !expr_mentions_symbol(mb, nm)
                });
                let ra = self.lower_expr(inner_a, true, false);
                let rb = self.lower_expr(mb, true, false);
                let rc = self.lower_operand_with_take(a1, take_c);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::Elemental {
                    dst,
                    kernel: ElementalKernelOp::ScaledMulAdd {
                        scale_bits: sc_rd.to_bits(),
                    },
                    a: ra,
                    b: rb,
                    c: rc,
                });
                return Some(dst);
            }
            let take_c = self_slot
                .filter(|(nm, _)| !expr_mentions_symbol(ma, nm) && !expr_mentions_symbol(mb, nm));
            let ra = self.lower_expr(ma, true, false);
            let rb = self.lower_expr(mb, true, false);
            let rc = self.lower_operand_with_take(a1, take_c);
            let dst = self.alloc_reg();
            self.ops.push(FastRegOp::Elemental {
                dst,
                kernel: ElementalKernelOp::Fma,
                a: ra,
                b: rb,
                c: rc,
            });
            return Some(dst);
        }
        if let RVal::Call(mul_lc) = a1
            && sym_str(&mul_lc.head) == "*"
        {
            let ma = mul_lc.args.first().map_or(&RVal::Null, |(_, v)| v);
            let mb = mul_lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
            let take_c = self_slot
                .filter(|(nm, _)| !expr_mentions_symbol(ma, nm) && !expr_mentions_symbol(mb, nm));
            let rc = self.lower_operand_with_take(a0, take_c);
            let ra = self.lower_expr(ma, true, false);
            let rb = self.lower_expr(mb, true, false);
            let dst = self.alloc_reg();
            self.ops.push(FastRegOp::Elemental {
                dst,
                kernel: ElementalKernelOp::Fma,
                a: ra,
                b: rb,
                c: rc,
            });
            return Some(dst);
        }
        if let Some((sa, sb)) = as_binary_call(a0, "-") {
            let take_c = self_slot
                .filter(|(nm, _)| !expr_mentions_symbol(sa, nm) && !expr_mentions_symbol(sb, nm));
            let ra = self.lower_expr(sa, true, false);
            let rb = self.lower_expr(sb, true, false);
            let rc = self.lower_operand_with_take(a1, take_c);
            let dst = self.alloc_reg();
            self.ops.push(FastRegOp::Elemental {
                dst,
                kernel: ElementalKernelOp::SubAdd,
                a: ra,
                b: rb,
                c: rc,
            });
            return Some(dst);
        }
        None
    }

    /// Lowers user, self-recursive, native `@rook_fn_*`, PIC generic, or guarded `base` calls.
    ///
    /// # Arguments
    /// * `lc` - Call node.
    /// * `head` - Callee symbol name.
    /// * `in_tail` - Whether `lc` sits in tail return position.
    ///
    /// # Returns
    /// Resulting [`RegIdx`].
    pub(super) fn lower_user_or_builtin_call(
        &mut self,
        lc: &LangCall,
        head: &str,
        in_tail: bool,
    ) -> RegIdx {
        if head == "sum"
            && let [(None, sum_arg)] = lc.args.as_slice()
            && let Some((vec_e, lim_e, masked_non_nan)) = match_count_le_sum_arg(sum_arg)
        {
            let vec_reg = self.lower_expr(vec_e, true, false);
            let lim_reg = self.lower_expr(lim_e, true, false);
            let dst = self.alloc_reg();
            self.ops.push(FastRegOp::CountLeF64 {
                dst,
                vec_reg,
                lim_reg,
                masked_non_nan,
            });
            return dst;
        }
        if self.self_name.as_deref() == Some(head)
            && lc.args.len() == self.param_count
            && lc.args.iter().all(|(t, _)| t.is_none())
        {
            let mut arg_regs = Vec::with_capacity(lc.args.len());
            for (_, a_expr) in &lc.args {
                arg_regs.push(self.lower_expr(a_expr, true, false));
            }
            let sym_idx = self.add_symbol(head);
            let payload = Box::new(SelfCallPayload {
                sym_idx,
                arg_regs: arg_regs.into_boxed_slice(),
                raw_args: lc.args.clone().into_boxed_slice(),
            });
            if in_tail {
                self.ops.push(FastRegOp::TailSelfCall { payload });
                return RegIdx::from_raw(0);
            }
            let dst = self.alloc_reg();
            self.ops.push(FastRegOp::SelfCall { dst, payload });
            return dst;
        }
        if self.find_slot(head).is_none()
            && let Some(&(kernel_id, arity)) = self.known_kernels.get(head)
            && lc.args.len() == usize::from(arity)
            && lc.args.iter().all(|(t, _)| t.is_none())
        {
            let mut arg_regs = Vec::with_capacity(lc.args.len());
            for (_, a_expr) in &lc.args {
                arg_regs.push(self.lower_expr(a_expr, true, false));
            }
            let sym_idx = self.add_symbol(head);
            let dst = self.alloc_reg();
            self.ops.push(FastRegOp::CallNativeKernel {
                dst,
                payload: Box::new(NativeCallPayload {
                    kernel_id,
                    sym_idx,
                    arg_regs: arg_regs.into_boxed_slice(),
                    raw_args: lc.args.clone().into_boxed_slice(),
                }),
            });
            return dst;
        }
        if is_direct_fast_builtin(head) {
            let mut compiled_args = Vec::with_capacity(lc.args.len());
            for (tag, a_expr) in &lc.args {
                compiled_args.push((tag.clone(), self.lower_expr(a_expr, true, false)));
            }
            let sym_idx = self.add_symbol(head);
            let dst = self.alloc_reg();
            self.ops.push(FastRegOp::CallBuiltin {
                dst,
                sym_idx,
                args: compiled_args.into_boxed_slice(),
            });
            return dst;
        }
        let local_callee = self.find_slot(head);
        let sym_idx = self.add_symbol(head);
        let dst = self.alloc_reg();
        if local_callee.is_none()
            && lc.args.len() == 1
            && lc.args.first().is_some_and(|(t, _)| t.is_none())
        {
            let pic = self.alloc_pic();
            self.ops.push(FastRegOp::CallGeneric {
                dst,
                pic,
                sym_idx,
                raw_args: lc.args.clone().into_boxed_slice(),
            });
        } else {
            self.ops.push(FastRegOp::CallDynamic {
                dst,
                local_callee,
                sym_idx,
                raw_args: lc.args.clone().into_boxed_slice(),
            });
        }
        dst
    }

    /// Lowers `while (cond) body` returning invisible `NULL` when `need_val` is `true`.
    ///
    /// # Arguments
    /// * `args` - `[cond_expr, body_expr]`.
    /// * `need_val` - Whether loop return value (`invisible(NULL)`) is read.
    ///
    /// # Returns
    /// Output [`RegIdx`].
    pub(super) fn lower_while(
        &mut self,
        args: &[(Option<String>, RVal)],
        need_val: bool,
    ) -> RegIdx {
        let cond_e = args.first().map_or(&RVal::Null, |(_, v)| v);
        let body_e = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        let head_pc = self.current_pc();
        self.loop_stack.push(LoopPatchCtx {
            for_depth_on_entry: self.active_for_depth,
            continue_target: Some(head_pc),
            next_jumps: Vec::new(),
            break_jumps: Vec::new(),
        });
        let j_exit = self.lower_cond_jump_false(cond_e);
        let _ = self.lower_expr(body_e, false, false);
        self.ops.push(FastRegOp::Jump { target_pc: head_pc });
        let exit_pc = self.current_pc();
        self.patch_jump(j_exit, exit_pc);
        let _ = self.loop_stack.pop().map(|ctx| {
            for b_idx in ctx.break_jumps {
                self.patch_jump(b_idx, exit_pc);
            }
        });
        self.emit_loop_null(need_val)
    }

    /// Lowers `repeat body` returning invisible `NULL` when `need_val` is `true`.
    ///
    /// # Arguments
    /// * `args` - `[body_expr]`.
    /// * `need_val` - Whether loop return value (`invisible(NULL)`) is read.
    ///
    /// # Returns
    /// Output [`RegIdx`].
    pub(super) fn lower_repeat(
        &mut self,
        args: &[(Option<String>, RVal)],
        need_val: bool,
    ) -> RegIdx {
        let body_e = args.first().map_or(&RVal::Null, |(_, v)| v);
        let head_pc = self.current_pc();
        self.loop_stack.push(LoopPatchCtx {
            for_depth_on_entry: self.active_for_depth,
            continue_target: Some(head_pc),
            next_jumps: Vec::new(),
            break_jumps: Vec::new(),
        });
        let _ = self.lower_expr(body_e, false, false);
        self.ops.push(FastRegOp::Jump { target_pc: head_pc });
        let exit_pc = self.current_pc();
        let _ = self.loop_stack.pop().map(|ctx| {
            for b_idx in ctx.break_jumps {
                self.patch_jump(b_idx, exit_pc);
            }
        });
        self.emit_loop_null(need_val)
    }

    /// Lowers `for (var in seq) body` using unboxed integer, unrolled, or compact range iterators.
    ///
    /// # Arguments
    /// * `args` - `[Symbol(var), seq_expr, body_expr]`.
    /// * `need_val` - Whether loop return value (`invisible(NULL)`) is read.
    ///
    /// # Returns
    /// Output [`RegIdx`].
    pub(super) fn lower_for(&mut self, args: &[(Option<String>, RVal)], need_val: bool) -> RegIdx {
        let vname = args.first().map_or("", |(_, v)| sym_str(v));
        let var_slot = self.find_slot(vname).unwrap_or(LocalSlotIdx::from_raw(0));
        let seq_e = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        let body_e = args.get(2).map_or(&RVal::Null, |(_, v)| v);
        let mb_done_jump = self.try_emit_mandelbrot_for(vname, var_slot, seq_e, body_e);

        if let Some((a0, a1)) = as_binary_call(seq_e, ":")
            && let SlotStaticRep::UnboxedI32 { reg: iv_reg, .. } = self.slot_rep(var_slot)
        {
            return self.lower_unboxed_i32_for(var_slot, iv_reg, (a0, a1), body_e, need_val);
        }

        let seq_src = self.lower_expr(seq_e, true, false);
        let init_idx = self.ops.len();
        self.ops.push(FastRegOp::ForRangeInit {
            seq_src,
            var_slot,
            exit_pc: 0,
        });
        let step_pc = self.current_pc();
        let step_idx = self.ops.len();
        let body_pc = step_pc.saturating_add(1);
        let write_var = expr_mentions_symbol(body_e, vname) || expr_has_loop_transfer(body_e);
        self.ops.push(FastRegOp::ForRangeStep {
            var_slot,
            write_var,
            body_pc,
            exit_pc: 0,
        });
        self.emit_for_loop_body(body_e, step_pc, step_idx, Some((init_idx, mb_done_jump)));
        self.emit_loop_null(need_val)
    }

    /// Lowers an unboxed `i32` `for (var in a0:a1) body` (unrolling when constant trip count `<= 4`).
    ///
    /// # Arguments
    /// * `var_slot` - Induction variable [`LocalSlotIdx`].
    /// * `iv_reg` - Assigned unboxed [`crate::fast_scalar::I32RegIdx`].
    /// * `bounds` - `(start_expr, end_expr)` range endpoints.
    /// * `body_e` - Loop body expression.
    /// * `need_val` - Whether loop return value is read.
    ///
    /// # Returns
    /// Output [`RegIdx`].
    fn lower_unboxed_i32_for(
        &mut self,
        var_slot: LocalSlotIdx,
        iv_reg: crate::fast_scalar::I32RegIdx,
        bounds: (&RVal, &RVal),
        body_e: &RVal,
        need_val: bool,
    ) -> RegIdx {
        let (a0, a1) = bounds;
        if !expr_has_loop_transfer(body_e)
            && let (Some(lo), Some(hi)) = (
                eval_compile_time_i32_expr(a0, &self.slot_names, &self.const_i32_bindings),
                eval_compile_time_i32_expr(a1, &self.slot_names, &self.const_i32_bindings),
            )
            && lo.abs_diff(hi) < 4
        {
            let step: i64 = if lo <= hi { 1 } else { -1 };
            let trips = i64::from(hi).abs_diff(i64::from(lo)).saturating_add(1);
            let mut cur = i64::from(lo);
            for _ in 0..trips {
                let k = i32::try_from(cur).unwrap_or(0);
                self.ops.push(FastRegOp::LoadConstI32 {
                    dst: iv_reg,
                    raw: k,
                });
                self.const_i32_bindings.insert(var_slot, k);
                let _ = self.lower_expr(body_e, false, false);
                cur = cur.saturating_add(step);
            }
            self.const_i32_bindings.remove(&var_slot);
            return self.emit_loop_null(need_val);
        }
        let start = self.lower_i32_temp(a0);
        let end = self.lower_i32_temp(a1);
        self.ops.push(FastRegOp::ForIntRangeInit {
            iv: iv_reg,
            start,
            end,
        });
        let step_pc = self.current_pc();
        let step_idx = self.ops.len();
        let body_pc = step_pc.saturating_add(1);
        self.ops.push(FastRegOp::ForIntRangeStep {
            body_pc,
            exit_pc: 0,
        });
        self.emit_for_loop_body(body_e, step_pc, step_idx, None);
        self.emit_loop_null(need_val)
    }

    /// Lowers a `for` loop body, tracking `active_for_depth` and patching `next`/`break`/exit jumps.
    ///
    /// # Arguments
    /// * `body_e` - Loop body expression.
    /// * `step_pc` - Loop step instruction PC.
    /// * `step_idx` - Loop step instruction index.
    /// * `extra_exits` - Optional `(init_jump_idx, optional_mandelbrot_done_jump)` indices.
    fn emit_for_loop_body(
        &mut self,
        body_e: &RVal,
        step_pc: u32,
        step_idx: usize,
        extra_exits: Option<(usize, Option<usize>)>,
    ) {
        let entry_depth = self.active_for_depth;
        self.active_for_depth = self.active_for_depth.saturating_add(1);
        self.loop_stack.push(LoopPatchCtx {
            for_depth_on_entry: entry_depth,
            continue_target: None,
            next_jumps: Vec::new(),
            break_jumps: Vec::new(),
        });
        let _ = self.lower_expr(body_e, false, false);
        self.ops.push(FastRegOp::Jump { target_pc: step_pc });
        self.active_for_depth = entry_depth;
        let exit_pc = self.current_pc();
        if let Some((init_idx, mb_done_jump)) = extra_exits {
            self.patch_jump(init_idx, exit_pc);
            if let Some(j_done) = mb_done_jump {
                self.patch_jump(j_done, exit_pc);
            }
        }
        self.patch_jump(step_idx, exit_pc);
        let _ = self.loop_stack.pop().map(|ctx| {
            for n_idx in ctx.next_jumps {
                self.patch_jump(n_idx, step_pc);
            }
            for b_idx in ctx.break_jumps {
                self.patch_jump(b_idx, exit_pc);
            }
        });
    }

    /// Emits [`FastRegOp::MandelbrotRecurrenceLoop`] ahead of the standard `for` loop fallback.
    ///
    /// # Arguments
    /// * `vname` - Loop induction variable name.
    /// * `var_slot` - Loop induction [`LocalSlotIdx`].
    /// * `seq_e` - Header sequence expression (`1L:max_iter`).
    /// * `body_e` - Loop body expression.
    ///
    /// # Returns
    /// `Some(done_jump_idx)` to patch to `exit_pc` when matched, else `None`.
    fn try_emit_mandelbrot_for(
        &mut self,
        vname: &str,
        var_slot: LocalSlotIdx,
        seq_e: &RVal,
        body_e: &RVal,
    ) -> Option<usize> {
        if self.slot_rep(var_slot) != SlotStaticRep::Dynamic {
            return None;
        }
        let (s0, max_e) = as_binary_call(seq_e, ":")?;
        if literal_finite_i32(s0) != Some(1) {
            return None;
        }
        let matched = match_mandelbrot_body(vname, body_e)?;
        if count_symbol_mentions(&self.closure_body, matched.real_sq_var)
            != count_symbol_mentions(body_e, matched.real_sq_var)
            || count_symbol_mentions(&self.closure_body, matched.imag_sq_var)
                != count_symbol_mentions(body_e, matched.imag_sq_var)
        {
            return None;
        }
        let real_slot = self
            .find_slot(matched.real_var)
            .unwrap_or(LocalSlotIdx::from_raw(0));
        let imag_slot = self
            .find_slot(matched.imag_var)
            .unwrap_or(LocalSlotIdx::from_raw(0));
        let const_real_slot = self.find_slot(matched.c_real_var)?;
        let const_imag_slot = self.find_slot(matched.c_imag_var)?;
        if [real_slot, imag_slot, const_real_slot, const_imag_slot]
            .into_iter()
            .any(|s| self.slot_rep(s) != SlotStaticRep::Dynamic)
        {
            return None;
        }
        let max_iter_reg = self.lower_expr(max_e, true, false);
        let mb_idx = self.ops.len();
        self.ops.push(FastRegOp::MandelbrotRecurrenceLoop {
            payload: Box::new(MandelbrotLoopPayload {
                max_iter_reg,
                iv_slot: var_slot,
                zr_slot: real_slot,
                zi_slot: imag_slot,
                cr_slot: const_real_slot,
                ci_slot: const_imag_slot,
                scale_bits: matched.scale_bits,
                fallback_pc: 0,
            }),
        });
        let j_done = self.ops.len();
        self.ops.push(FastRegOp::Jump { target_pc: 0 });
        let fb_pc = self.current_pc();
        self.patch_jump(mb_idx, fb_pc);
        Some(j_done)
    }

    /// Emits invisible `NULL` after a loop when `need_val` is `true` (elided when `!need_val`).
    ///
    /// # Arguments
    /// * `need_val` - Whether caller reads the returned register.
    ///
    /// # Returns
    /// Output [`RegIdx`].
    fn emit_loop_null(&mut self, need_val: bool) -> RegIdx {
        if !need_val {
            return RegIdx::from_raw(0);
        }
        let dst = self.alloc_reg();
        let const_idx = self.add_const(RVal::Null);
        self.ops.push(FastRegOp::LoadConst {
            dst,
            const_idx,
            visible: false,
        });
        dst
    }
}

/// Returns `true` if `expr` contains `break`, `next`, or `return` inside its subtree.
///
/// # Arguments
/// * `expr` - Candidate loop body expression.
///
/// # Returns
/// `true` when unrolling must be skipped to preserve loop control-transfer targets.
fn expr_has_loop_transfer(expr: &RVal) -> bool {
    let RVal::Call(lc) = expr else {
        return false;
    };
    let head = sym_str(&lc.head);
    if matches!(head, "break" | "next" | "return") {
        return true;
    }
    lc.args.iter().any(|(_, a)| expr_has_loop_transfer(a))
}

/// Evaluates a compile-time `i32` bound expression (`lit`, unrolled `iv` slot, or `iv +/- lit`).
///
/// # Arguments
/// * `expr` - Candidate integer bound expression.
/// * `slot_names` - Ordered local slot names.
/// * `const_bindings` - Active unrolled induction-variable constant bindings.
///
/// # Returns
/// `Some(i32)` when statically constant and finite (`!= i32::MIN`).
#[must_use]
pub fn eval_compile_time_i32_expr(
    expr: &RVal,
    slot_names: &[String],
    const_bindings: &BTreeMap<LocalSlotIdx, i32>,
) -> Option<i32> {
    let expr = unwrap_parens(expr);
    if let Some(lit) = literal_finite_i32(expr) {
        return Some(lit);
    }
    if let RVal::Symbol(s) = expr {
        let pos = slot_names.iter().position(|n| n == s)?;
        let slot = u16::try_from(pos).ok().map(LocalSlotIdx::from_raw)?;
        return const_bindings.get(&slot).copied();
    }
    let (is_sub, a0, a1) = if let Some((l, r)) = as_binary_call(expr, "+") {
        (false, l, r)
    } else if let Some((l, r)) = as_binary_call(expr, "-") {
        (true, l, r)
    } else {
        return None;
    };
    let va = eval_compile_time_i32_expr(a0, slot_names, const_bindings)?;
    let vb = eval_compile_time_i32_expr(a1, slot_names, const_bindings)?;
    let out = if is_sub {
        va.checked_sub(vb)?
    } else {
        va.checked_add(vb)?
    };
    (out != i32::MIN).then_some(out)
}

/// Matches `sum(v <= lim)` or `sum(!is.na(v) & !is.nan(v) & v <= lim)`.
///
/// # Arguments
/// * `arg` - Single argument expression passed to `sum(...)`.
///
/// # Returns
/// `Some((v_expr, lim_expr, masked_non_nan))` when matched.
fn match_count_le_sum_arg(arg: &RVal) -> Option<(&RVal, &RVal, bool)> {
    if let Some((v_e, lim_e)) = as_binary_call(arg, "<=") {
        return Some((v_e, lim_e, false));
    }
    let (lhs_and, rhs_le) = as_binary_call(arg, "&")?;
    let (non_missing_expr, non_nan_expr) = as_binary_call(lhs_and, "&")?;
    let missing_call = as_unary_call(non_missing_expr, "!")?;
    let nan_probe_call = as_unary_call(non_nan_expr, "!")?;
    let v0 = as_unary_call(missing_call, "is.na")?;
    let v1 = as_unary_call(nan_probe_call, "is.nan")?;
    let (v2, lim_e) = as_binary_call(rhs_le, "<=")?;
    if let (RVal::Symbol(s0), RVal::Symbol(s1), RVal::Symbol(s2)) = (v0, v1, v2)
        && s0 == s1
        && s1 == s2
    {
        return Some((v2, lim_e, true));
    }
    None
}

/// Matches a 4-statement coupled Mandelbrot loop body.
///
/// # Arguments
/// * `vname` - Enclosing `for` induction variable symbol.
/// * `body_e` - Candidate `{ s1; s2; s3; s4 }` loop body.
///
/// # Returns
/// `Some(MandelbrotBodyMatch)` when all 4 recurrence assignments match.
fn match_mandelbrot_body<'a>(vname: &str, body_e: &'a RVal) -> Option<MandelbrotBodyMatch<'a>> {
    let RVal::Call(blk) = unwrap_parens(body_e) else {
        return None;
    };
    if sym_str(&blk.head) != "{" {
        return None;
    }
    let [(_, s1), (_, s2), (_, s3), (_, s4)] = blk.args.as_slice() else {
        return None;
    };
    let (real_sq_lhs, s1_rhs) = as_assign_pair(s1)?;
    let (imag_sq_lhs, s2_rhs) = as_assign_pair(s2)?;
    let (imag_lhs, s3_rhs) = as_assign_pair(s3)?;
    let (real_lhs, s4_rhs) = as_assign_pair(s4)?;
    let RVal::Symbol(real_sym) = extract_self_square(s1_rhs)? else {
        return None;
    };
    let RVal::Symbol(imag_sym) = extract_self_square(s2_rhs)? else {
        return None;
    };
    let (s3_mul, RVal::Symbol(const_imag_sym)) = as_binary_call(s3_rhs, "+")? else {
        return None;
    };
    let (s3_scaled_real, RVal::Symbol(s3_imag)) = as_binary_call(s3_mul, "*")? else {
        return None;
    };
    let (sc_lit, RVal::Symbol(s3_real)) = as_binary_call(s3_scaled_real, "*")? else {
        return None;
    };
    let sc_rd = literal_scalar_f64(sc_lit)?;
    let (s4_sub, RVal::Symbol(const_real_sym)) = as_binary_call(s4_rhs, "+")? else {
        return None;
    };
    let (RVal::Symbol(s4_real_sq), RVal::Symbol(s4_imag_sq)) = as_binary_call(s4_sub, "-")? else {
        return None;
    };
    if imag_lhs != imag_sym
        || real_lhs != real_sym
        || s3_real != real_sym
        || s3_imag != imag_sym
        || s4_real_sq != real_sq_lhs
        || s4_imag_sq != imag_sq_lhs
    {
        return None;
    }
    let names = [
        vname,
        real_sym.as_str(),
        imag_sym.as_str(),
        real_sq_lhs,
        imag_sq_lhs,
        const_real_sym.as_str(),
        const_imag_sym.as_str(),
    ];
    for (i, a) in names.iter().enumerate() {
        if names.iter().skip(i.saturating_add(1)).any(|b| a == b) {
            return None;
        }
    }
    Some(MandelbrotBodyMatch {
        real_var: real_sym,
        imag_var: imag_sym,
        real_sq_var: real_sq_lhs,
        imag_sq_var: imag_sq_lhs,
        c_real_var: const_real_sym,
        c_imag_var: const_imag_sym,
        scale_bits: sc_rd.to_bits(),
    })
}
