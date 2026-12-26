// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unboxed scalar arithmetic kernels, small-vector SROA helpers, and `i32` self-recursion engine.

use super::analysis::sym_text;
use super::{
    canonicalize_fresh_nan_f64, eval_unboxed_f64_neg, set_slice_at, unwrap_parens,
    write_small_f64_vec_in_place,
};
use rook_core::{RDouble, RInteger, fast_contract_fma_f64};
use rook_error::RookError;
use rook_eval_core::fast_ir::indices::LocalSlotIdx;
use rook_eval_core::fast_ir::opcodes::{FastArithKind, FastCmpKind};
use rook_eval_core::fast_ir::scalar_ir::{
    I32ArithKind, I32RegIdx, I32SelfOp, MAX_SMALL_F64_VEC_LEN, SmallF64Slot, SmallVecSlotIdx,
    UnboxedI32SelfProgram, literal_finite_i32,
};
use rook_eval_core::value::{AtomicStorage, EvalOutput, FlowResult, LangCall, RVal};
use rook_rt_core::kernels::{
    NAN_PRODUCED_WARNING, rook_rt_f64_idiv, rook_rt_f64_mod, rook_rt_f64_pow,
};
use std::rc::Rc;

/// Executes `dst_sv <- x_sv +/- alpha * y_sv` directly on inline [`SmallF64Slot`] entries in L1 cache.
///
/// # Arguments
/// * `sv_slice` - Active frame slice of [`SmallF64Slot`]s.
/// * `dst_sv` - Destination [`SmallVecSlotIdx`].
/// * `x_sv` - Base vector [`SmallVecSlotIdx`].
/// * `alpha` - Scalar multiplier (`f64`).
/// * `y_sv` - Scaled vector [`SmallVecSlotIdx`].
/// * `negate_term` - `true` for `x - alpha * y`, `false` for `x + alpha * y`.
///
/// # Returns
/// `true` when both `x_sv` and `y_sv` are active (`len > 0`) and equal-length, else `false`.
pub fn exec_inline_small_axpy(
    sv_slice: &mut [SmallF64Slot],
    dst_sv: SmallVecSlotIdx,
    x_sv: SmallVecSlotIdx,
    alpha: f64,
    y_sv: SmallVecSlotIdx,
    negate_term: bool,
) -> bool {
    let Some(&x) = sv_slice.get(x_sv.index()) else {
        return false;
    };
    let Some(&y) = sv_slice.get(y_sv.index()) else {
        return false;
    };
    if x.len == 0 || x.len != y.len {
        return false;
    }
    let Some(dst) = sv_slice.get_mut(dst_sv.index()) else {
        return false;
    };
    let eff_alpha = if negate_term {
        eval_unboxed_f64_neg(alpha)
    } else {
        alpha
    };
    if x.len == 3 {
        let [x0, x1, x2, ..] = x.lanes;
        let [y0, y1, y2, ..] = y.lanes;
        let [d0, d1, d2, ..] = &mut dst.lanes;
        if [eff_alpha, x0, x1, x2, y0, y1, y2]
            .into_iter()
            .any(f64::is_nan)
        {
            *d0 = eval_unboxed_f64_fma(eff_alpha, y0, x0);
            *d1 = eval_unboxed_f64_fma(eff_alpha, y1, x1);
            *d2 = eval_unboxed_f64_fma(eff_alpha, y2, x2);
        } else {
            *d0 = fast_contract_fma_f64(eff_alpha, y0, x0);
            *d1 = fast_contract_fma_f64(eff_alpha, y1, x1);
            *d2 = fast_contract_fma_f64(eff_alpha, y2, x2);
        }
    } else {
        for i in 0..usize::from(x.len) {
            let xv = x.lanes.get(i).copied().unwrap_or(0.0);
            let yv = y.lanes.get(i).copied().unwrap_or(0.0);
            set_slice_at(&mut dst.lanes, i, eval_unboxed_f64_fma(eff_alpha, yv, xv));
        }
    }
    dst.len = x.len;
    true
}

/// Evaluates unboxed scalar `f64` binary arithmetic preserving `NA_real_` (`1954`) and warnings.
///
/// # Arguments
/// * `kind` - Arithmetic operator kind.
/// * `a` - Left `f64` operand.
/// * `b` - Right `f64` operand.
/// * `warns` - Mutable warning accumulator.
///
/// # Returns
/// Resulting `f64`.
#[must_use]
pub fn eval_unboxed_f64_arith(
    kind: FastArithKind,
    a: f64,
    b: f64,
    warns: &mut Vec<&'static str>,
) -> f64 {
    if !(a.is_nan() | b.is_nan()) {
        match kind {
            FastArithKind::Add => return canonicalize_fresh_nan_f64(a + b),
            FastArithKind::Sub => return canonicalize_fresh_nan_f64(a - b),
            FastArithKind::Mul => return canonicalize_fresh_nan_f64(a * b),
            FastArithKind::Div => return canonicalize_fresh_nan_f64(a / b),
            FastArithKind::Pow => return f64::from_bits(rook_rt_f64_pow(a.to_bits(), b.to_bits())),
            FastArithKind::Mod => {
                let res = RDouble::from_raw_bits(rook_rt_f64_mod(a.to_bits(), b.to_bits()));
                if res.is_nan_not_na() {
                    warns.push(NAN_PRODUCED_WARNING);
                }
                return f64::from_bits(res.to_bits());
            }
            FastArithKind::IntDiv => {
                let res = RDouble::from_raw_bits(rook_rt_f64_idiv(a.to_bits(), b.to_bits()));
                if res.is_nan_not_na() {
                    warns.push(NAN_PRODUCED_WARNING);
                }
                return f64::from_bits(res.to_bits());
            }
        }
    }
    let ra = RDouble::from_raw_bits(a.to_bits());
    let rb = RDouble::from_raw_bits(b.to_bits());
    let out = match kind {
        FastArithKind::Add => ra.r_add(rb),
        FastArithKind::Sub => ra.r_sub(rb),
        FastArithKind::Mul => ra.r_mul(rb),
        FastArithKind::Div => ra.r_div(rb),
        FastArithKind::Pow => RDouble::from_raw_bits(rook_rt_f64_pow(a.to_bits(), b.to_bits())),
        FastArithKind::Mod => RDouble::from_raw_bits(rook_rt_f64_mod(a.to_bits(), b.to_bits())),
        FastArithKind::IntDiv => RDouble::from_raw_bits(rook_rt_f64_idiv(a.to_bits(), b.to_bits())),
    };
    f64::from_bits(out.to_bits())
}

/// Evaluates unboxed scalar fused multiply-add (`a * b + c`) preserving `NA_real_` (`1954`) payload.
///
/// # Arguments
/// * `a` - First multiplicative `f64`.
/// * `b` - Second multiplicative `f64`.
/// * `c` - Additive `f64`.
///
/// # Returns
/// Resulting `f64`.
#[must_use]
pub fn eval_unboxed_f64_fma(a: f64, b: f64, c: f64) -> f64 {
    if !(a.is_nan() | b.is_nan() | c.is_nan()) {
        return canonicalize_fresh_nan_f64(fast_contract_fma_f64(a, b, c));
    }
    let prod = RDouble::from_raw_bits(a.to_bits()).r_mul(RDouble::from_raw_bits(b.to_bits()));
    f64::from_bits(prod.r_add(RDouble::from_raw_bits(c.to_bits())).to_bits())
}

/// Evaluates unboxed scalar subtraction (`a - b`) preserving `NA_real_` (`1954`) precedence.
///
/// # Arguments
/// * `a` - Left `f64` operand.
/// * `b` - Right `f64` operand.
///
/// # Returns
/// Resulting `f64`.
#[must_use]
pub fn eval_unboxed_f64_sub(a: f64, b: f64) -> f64 {
    if !(a.is_nan() | b.is_nan()) {
        return canonicalize_fresh_nan_f64(a - b);
    }
    f64::from_bits(
        RDouble::from_raw_bits(a.to_bits())
            .r_sub(RDouble::from_raw_bits(b.to_bits()))
            .to_bits(),
    )
}

/// Evaluates `a * a + b * b + c * c + eps` preserving `NA_real_` (`1954`) precedence.
///
/// # Arguments
/// * `va` - First coordinate `f64`.
/// * `vb` - Second coordinate `f64`.
/// * `vc` - Third coordinate `f64`.
/// * `eps` - Softening constant `f64`.
///
/// # Returns
/// Squared softened distance `f64`.
#[must_use]
pub fn eval_unboxed_sum_sq3_eps(va: f64, vb: f64, vc: f64, eps: f64) -> f64 {
    if !(va.is_nan() | vb.is_nan() | vc.is_nan() | eps.is_nan()) {
        return canonicalize_fresh_nan_f64(
            fast_contract_fma_f64(vc, vc, fast_contract_fma_f64(vb, vb, va * va)) + eps,
        );
    }
    let s1 = RDouble::from_raw_bits(va.to_bits()).r_mul(RDouble::from_raw_bits(va.to_bits()));
    let s2 = eval_unboxed_f64_fma(vb, vb, f64::from_bits(s1.to_bits()));
    let s3 = eval_unboxed_f64_fma(vc, vc, s2);
    f64::from_bits(
        RDouble::from_raw_bits(s3.to_bits())
            .r_add(RDouble::from_raw_bits(eps.to_bits()))
            .to_bits(),
    )
}

/// Evaluates `cur +/- (m_val * va) * vb` preserving `NA_real_` (`1954`) precedence.
///
/// # Arguments
/// * `cur` - Current element value `f64`.
/// * `m_val` - Multiplier vector lane `f64`.
/// * `va` - First scalar factor `f64`.
/// * `vb` - Second scalar factor `f64`.
/// * `negate` - `true` for `-`, `false` for `+`.
///
/// # Returns
/// Updated element value `f64`.
#[must_use]
pub fn eval_unboxed_scaled_prod_acc(cur: f64, m_val: f64, va: f64, vb: f64, negate: bool) -> f64 {
    if !(cur.is_nan() | m_val.is_nan() | va.is_nan() | vb.is_nan()) {
        let ma = m_val * va;
        return canonicalize_fresh_nan_f64(if negate {
            fast_contract_fma_f64(ma, -vb, cur)
        } else {
            fast_contract_fma_f64(ma, vb, cur)
        });
    }
    let ma = f64::from_bits(
        RDouble::from_raw_bits(m_val.to_bits())
            .r_mul(RDouble::from_raw_bits(va.to_bits()))
            .to_bits(),
    );
    if negate {
        let term = RDouble::from_raw_bits(ma.to_bits()).r_mul(RDouble::from_raw_bits(vb.to_bits()));
        f64::from_bits(RDouble::from_raw_bits(cur.to_bits()).r_sub(term).to_bits())
    } else {
        eval_unboxed_f64_fma(ma, vb, cur)
    }
}

/// Writes `val` at 1-based index `idx_1` of `slot_opt` in place when uniquely owned (or COW clones).
///
/// # Arguments
/// * `slot_opt` - Mutable local slot reference.
/// * `idx_1` - 1-based index.
/// * `val` - Replacement `f64` value.
/// * `cow_copies` - VM COW copy counter.
///
/// # Returns
/// `true` when handled on the unattributed `Double` fast path, `false` if fallback is required.
pub fn write_vec_f64_by_i32_in_place(
    slot_opt: &mut Option<RVal>,
    idx_1: i32,
    val: f64,
    cow_copies: &mut u64,
) -> bool {
    if idx_1 <= 0 {
        return false;
    }
    let z = usize::try_from(idx_1.saturating_sub(1)).unwrap_or(usize::MAX);
    let Some(RVal::Atomic(rc)) = slot_opt else {
        return false;
    };
    if !rc.attrs.is_completely_empty() {
        return false;
    }
    if let Some(vb) = Rc::get_mut(rc) {
        let AtomicStorage::Double(s_mut) = &mut vb.storage else {
            return false;
        };
        if z >= s_mut.len() {
            return false;
        }
        let rd = RDouble::from_raw_bits(val.to_bits());
        vb.all_finite_or_no_na &= !rd.is_na_real();
        set_slice_at(s_mut, z, rd);
        return true;
    }
    let AtomicStorage::Double(s_ref) = &rc.storage else {
        return false;
    };
    if z >= s_ref.len() {
        return false;
    }
    *cow_copies = cow_copies.saturating_add(1);
    let mut cloned = s_ref.clone();
    set_slice_at(&mut cloned, z, RDouble::from_raw_bits(val.to_bits()));
    *slot_opt = Some(RVal::dbl_vec(cloned));
    true
}

/// Executes `dst_slot <- x_slot +/- alpha * y_slot` across spilled `local_slots` buffers.
///
/// # Arguments
/// * `frame_slots` - Mutable slice of the active frame's local slots (`0..slot_len`).
/// * `dst_slot` - Destination [`LocalSlotIdx`].
/// * `x_slot` - Base vector [`LocalSlotIdx`].
/// * `alpha` - Scalar multiplier (`f64`).
/// * `y_slot` - Scaled vector [`LocalSlotIdx`].
/// * `negate_term` - `true` for `x - alpha * y`, `false` for `x + alpha * y`.
///
/// # Returns
/// `true` when executed via the small-vector `Double` path, `false` if dynamic fallback is required.
pub fn exec_small_f64_axpy_slots(
    frame_slots: &mut [Option<RVal>],
    dst_slot: LocalSlotIdx,
    x_slot: LocalSlotIdx,
    alpha: f64,
    y_slot: LocalSlotIdx,
    negate_term: bool,
) -> bool {
    if dst_slot.index() >= frame_slots.len() {
        return false;
    }
    let eff_alpha = if negate_term {
        eval_unboxed_f64_neg(alpha)
    } else {
        alpha
    };
    let mut x_buf = [0.0_f64; MAX_SMALL_F64_VEC_LEN];
    let mut y_buf = [0.0_f64; MAX_SMALL_F64_VEC_LEN];
    let len = {
        let Some(Some(RVal::Atomic(x_vb))) = frame_slots.get(x_slot.index()) else {
            return false;
        };
        let Some(Some(RVal::Atomic(y_vb))) = frame_slots.get(y_slot.index()) else {
            return false;
        };
        if !x_vb.attrs.is_completely_empty() || !y_vb.attrs.is_completely_empty() {
            return false;
        }
        let (AtomicStorage::Double(xs), AtomicStorage::Double(ys)) = (&x_vb.storage, &y_vb.storage)
        else {
            return false;
        };
        if xs.is_empty() || xs.len() > MAX_SMALL_F64_VEC_LEN || xs.len() != ys.len() {
            return false;
        }
        for ((dx, dy), (&sx, &sy)) in x_buf
            .iter_mut()
            .zip(y_buf.iter_mut())
            .zip(xs.iter().zip(ys.iter()))
        {
            *dx = f64::from_bits(sx.to_bits());
            *dy = f64::from_bits(sy.to_bits());
        }
        xs.len()
    };

    let mut out_buf = [0.0_f64; MAX_SMALL_F64_VEC_LEN];
    for i in 0..len {
        let xv = x_buf.get(i).copied().unwrap_or(0.0);
        let yv = y_buf.get(i).copied().unwrap_or(0.0);
        set_slice_at(&mut out_buf, i, eval_unboxed_f64_fma(eff_alpha, yv, xv));
    }
    let lanes = out_buf.get(..len).unwrap_or(&[]);
    let _ = frame_slots
        .get_mut(dst_slot.index())
        .map(|dst_ref| write_small_f64_vec_in_place(dst_ref, lanes));
    true
}

/// Saved caller frame for [`try_exec_unboxed_i32_self_program`].
#[derive(Debug, Clone, Copy)]
struct I32SelfFrame {
    /// Caller resume PC.
    return_pc: usize,
    /// Caller destination register offset (`0..frame_regs`).
    dst: I32RegIdx,
    /// Caller base index in `i32_regs`.
    reg_base: usize,
}

/// Compiles `body` into an [`UnboxedI32SelfProgram`] when `self_name` is `Some` and pure `i32`.
///
/// # Arguments
/// * `self_name` - Enclosing `.GlobalEnv` function name.
/// * `param_count` - Number of formal parameters (`1..=4`).
/// * `slot_names` - Local slot table (`0..param_count` are formals).
/// * `body` - Closure body [`RVal`].
///
/// # Returns
/// `Some(UnboxedI32SelfProgram)` when eligible, else `None`.
#[must_use]
pub fn compile_unboxed_i32_self_program(
    self_name: Option<&str>,
    param_count: usize,
    slot_names: &[String],
    body: &RVal,
) -> Option<UnboxedI32SelfProgram> {
    let fname = self_name?;
    if param_count == 0 || param_count > 4 || slot_names.len() != param_count {
        return None;
    }
    let p_u16 = u16::try_from(param_count).unwrap_or(0);
    let mut builder = I32SelfBuilder {
        self_name: fname,
        param_names: slot_names,
        next_reg: p_u16,
        ops: Vec::new(),
        has_self_call: false,
    };
    let ret = builder.lower_expr(body, true)?;
    if !builder.has_self_call {
        return None;
    }
    builder.ops.push(I32SelfOp::Return { src: ret });
    Some(UnboxedI32SelfProgram {
        param_count: p_u16,
        frame_regs: builder.next_reg,
        ops: builder.ops,
    })
}

/// Compiler state for [`compile_unboxed_i32_self_program`].
struct I32SelfBuilder<'a> {
    /// Function self-name.
    self_name: &'a str,
    /// Formal parameter names (`0..param_count`).
    param_names: &'a [String],
    /// Next fresh `I32RegIdx` raw counter.
    next_reg: u16,
    /// Emitted instructions.
    ops: Vec<I32SelfOp>,
    /// Whether at least one `SelfCall` / `TailSelfCall` was emitted.
    has_self_call: bool,
}

impl I32SelfBuilder<'_> {
    /// Allocates a fresh [`I32RegIdx`].
    ///
    /// # Returns
    /// Fresh [`I32RegIdx`].
    const fn alloc_reg(&mut self) -> I32RegIdx {
        let r = I32RegIdx::from_raw(self.next_reg);
        self.next_reg = self.next_reg.saturating_add(1);
        r
    }

    /// Lowers `expr` into `self.ops`, returning `None` if `expr` is outside the pure `i32` subset.
    ///
    /// # Arguments
    /// * `expr` - Sub-expression to lower.
    /// * `in_tail` - Whether `expr` sits in tail return position.
    ///
    /// # Returns
    /// `Some(I32RegIdx)` on success, `None` if ineligible.
    fn lower_expr(&mut self, expr: &RVal, in_tail: bool) -> Option<I32RegIdx> {
        let expr = unwrap_parens(expr);
        if let Some(lit) = literal_finite_i32(expr) {
            let dst = self.alloc_reg();
            self.ops.push(I32SelfOp::Const { dst, val: lit });
            return Some(dst);
        }
        if let RVal::Symbol(s) = expr {
            let pos = self.param_names.iter().position(|p| p == s)?;
            return Some(I32RegIdx::from_raw(u16::try_from(pos).unwrap_or(0)));
        }
        let RVal::Call(lc) = expr else {
            return None;
        };
        self.lower_call(lc, in_tail)
    }

    /// Lowers a call node inside the pure unboxed `i32` self-recursion subset.
    ///
    /// # Arguments
    /// * `lc` - Call node.
    /// * `in_tail` - Whether `lc` sits in tail return position.
    ///
    /// # Returns
    /// `Some(I32RegIdx)` on success, `None` if ineligible.
    fn lower_call(&mut self, lc: &LangCall, in_tail: bool) -> Option<I32RegIdx> {
        let head = sym_text(&lc.head);
        match head {
            "{" => {
                if lc.args.is_empty() {
                    return None;
                }
                let last_i = lc.args.len().saturating_sub(1);
                let mut out = I32RegIdx::from_raw(0);
                for (i, (t, stmt)) in lc.args.iter().enumerate() {
                    if t.is_some() {
                        return None;
                    }
                    out = self.lower_expr(stmt, i == last_i && in_tail)?;
                }
                Some(out)
            }
            "return" => {
                let [(None, inner)] = lc.args.as_slice() else {
                    return None;
                };
                let src = self.lower_expr(inner, true)?;
                self.ops.push(I32SelfOp::Return { src });
                Some(src)
            }
            "if" => self.lower_if_call(lc, in_tail),
            "+" | "-" | "*" => {
                let [(None, a0), (None, a1)] = lc.args.as_slice() else {
                    return None;
                };
                let kind = match head {
                    "+" => I32ArithKind::Add,
                    "-" => I32ArithKind::Sub,
                    _ => I32ArithKind::Mul,
                };
                let lhs = self.lower_expr(a0, false)?;
                let rhs = self.lower_expr(a1, false)?;
                let dst = self.alloc_reg();
                self.ops.push(I32SelfOp::BinArith {
                    dst,
                    kind,
                    lhs,
                    rhs,
                });
                Some(dst)
            }
            _ if head == self.self_name
                && lc.args.len() == self.param_names.len()
                && lc.args.iter().all(|(t, _)| t.is_none()) =>
            {
                let mut args = Vec::with_capacity(lc.args.len());
                for (_, a_e) in &lc.args {
                    args.push(self.lower_expr(a_e, false)?);
                }
                self.has_self_call = true;
                if in_tail {
                    self.ops.push(I32SelfOp::TailSelfCall { args });
                    return Some(I32RegIdx::from_raw(0));
                }
                let dst = self.alloc_reg();
                self.ops.push(I32SelfOp::SelfCall { dst, args });
                Some(dst)
            }
            _ => None,
        }
    }

    /// Lowers an `if (a <cmp> b) then_e else else_e` node inside `I32SelfBuilder`.
    ///
    /// # Arguments
    /// * `lc` - `if` call node.
    /// * `in_tail` - Whether `lc` sits in tail return position.
    ///
    /// # Returns
    /// `Some(I32RegIdx)` on success, `None` if ineligible.
    fn lower_if_call(&mut self, lc: &LangCall, in_tail: bool) -> Option<I32RegIdx> {
        let [(None, cond_e), (None, then_e), (None, else_e)] = lc.args.as_slice() else {
            return None;
        };
        let RVal::Call(cond_lc) = cond_e else {
            return None;
        };
        let cmp_kind = FastCmpKind::from_op_str(sym_text(&cond_lc.head))?;
        let [(None, ca), (None, cb)] = cond_lc.args.as_slice() else {
            return None;
        };
        let lhs = self.lower_expr(ca, false)?;
        let rhs = self.lower_expr(cb, false)?;
        let j_false = self.ops.len();
        self.ops.push(I32SelfOp::JumpIfNotCmp {
            kind: cmp_kind,
            lhs,
            rhs,
            target_pc: 0,
        });
        let out = self.alloc_reg();
        let then_reg = self.lower_expr(then_e, in_tail)?;
        self.ops.push(I32SelfOp::Move {
            dst: out,
            src: then_reg,
        });
        let j_end = self.ops.len();
        self.ops.push(I32SelfOp::Jump { target_pc: 0 });
        let false_pc = u32::try_from(self.ops.len()).unwrap_or(u32::MAX);
        patch_i32_self_target(&mut self.ops, j_false, false_pc);
        let else_reg = self.lower_expr(else_e, in_tail)?;
        self.ops.push(I32SelfOp::Move {
            dst: out,
            src: else_reg,
        });
        let end_pc = u32::try_from(self.ops.len()).unwrap_or(u32::MAX);
        patch_i32_self_target(&mut self.ops, j_end, end_pc);
        Some(out)
    }
}

/// Patches `target_pc` inside a jump instruction at `idx` in `ops`.
///
/// # Arguments
/// * `ops` - Mutable [`I32SelfOp`] slice.
/// * `idx` - Jump instruction index.
/// * `target` - Destination PC.
fn patch_i32_self_target(ops: &mut [I32SelfOp], idx: usize, target: u32) {
    let _ = ops.get_mut(idx).map(|op| op.patch_target(target));
}

/// Evaluates checked `i32` `+`, `-`, or `*` for [`I32SelfOp::BinArith`], returning `None` on overflow.
///
/// # Arguments
/// * `kind` - Arithmetic operator kind.
/// * `a` - Left `i32` operand.
/// * `b` - Right `i32` operand.
///
/// # Returns
/// `Some(i32)` when finite and non-`NA_integer_`, else `None`.
const fn eval_i32_self_arith(kind: I32ArithKind, a: i32, b: i32) -> Option<i32> {
    let res = match kind {
        I32ArithKind::Add => a.checked_add(b),
        I32ArithKind::Sub => a.checked_sub(b),
        I32ArithKind::Mul => a.checked_mul(b),
    };
    match res {
        Some(v) if v != i32::MIN => Some(v),
        _ => None,
    }
}

/// Evaluates a relational comparison between two finite `i32` registers.
///
/// # Arguments
/// * `kind` - Comparison operator kind.
/// * `a` - Left `i32` operand.
/// * `b` - Right `i32` operand.
///
/// # Returns
/// `true` iff `a <kind> b`.
const fn eval_i32_self_cmp(kind: FastCmpKind, a: i32, b: i32) -> bool {
    match kind {
        FastCmpKind::Eq => a == b,
        FastCmpKind::Ne => a != b,
        FastCmpKind::Lt => a < b,
        FastCmpKind::Le => a <= b,
        FastCmpKind::Gt => a > b,
        FastCmpKind::Ge => a >= b,
    }
}

/// Pushes a new unboxed `i32` recursive activation onto `(i32_regs, frames)`.
///
/// # Arguments
/// * `i32_regs` - Shared unboxed `i32` register slab.
/// * `frames` - Active recursive frame stack.
/// * `reg_base` - Mutable current frame base offset.
/// * `frame_len` - Register count per frame.
/// * `return_pc` - Caller resume PC.
/// * `call` - `(dst_reg, arg_regs)` self-call operands.
fn push_i32_self_frame(
    i32_regs: &mut Vec<i32>,
    frames: &mut Vec<I32SelfFrame>,
    reg_base: &mut usize,
    frame_len: usize,
    return_pc: usize,
    call: (I32RegIdx, &[I32RegIdx]),
) {
    let (dst, args) = call;
    let cur_base = *reg_base;
    let new_base = cur_base.saturating_add(frame_len);
    let new_end = new_base.saturating_add(frame_len);
    if i32_regs.len() < new_end {
        i32_regs.resize(new_end, 0);
    }
    for (p_i, arg_reg) in args.iter().enumerate() {
        let av = i32_regs
            .get(cur_base.saturating_add(arg_reg.index()))
            .copied()
            .unwrap_or(0);
        set_slice_at(i32_regs, new_base.saturating_add(p_i), av);
    }
    frames.push(I32SelfFrame {
        return_pc,
        dst,
        reg_base: cur_base,
    });
    *reg_base = new_base;
}

/// Attempts zero-allocation unboxed `i32` execution of `prog` on finite `Integer` scalar arguments.
///
/// # Arguments
/// * `prog` - Compiled [`UnboxedI32SelfProgram`].
/// * `matched_args` - Borrowed formal parameter [`RVal`]s.
/// * `i32_regs` - Reusable `FastExecStack::i32_regs` scratch buffer.
/// * `base_depth` - Active recursion depth (`call_stack.len() + active_fast_plans`).
/// * `max_depth` - Maximum permitted recursion depth (`Vm::max_recursion_depth`).
///
/// # Returns
/// `Some(FlowResult)` on completion or recursion limit error, or `None` to fall back to boxed plan.
pub fn try_exec_unboxed_i32_self_program(
    prog: &UnboxedI32SelfProgram,
    matched_args: &[RVal],
    i32_regs: &mut Vec<i32>,
    base_depth: usize,
    max_depth: usize,
) -> Option<FlowResult> {
    let frame_len = usize::from(prog.frame_regs);
    i32_regs.clear();
    for arg in matched_args {
        i32_regs.push(literal_finite_i32(arg)?);
    }
    i32_regs.resize(frame_len, 0);

    let mut frames: Vec<I32SelfFrame> = Vec::new();
    let mut reg_base: usize = 0;
    let mut pc: usize = 0;

    while let Some(op) = prog.ops.get(pc) {
        pc = pc.saturating_add(1);
        match op {
            I32SelfOp::Const { dst, val } => {
                set_slice_at(i32_regs, reg_base.saturating_add(dst.index()), *val);
            }
            I32SelfOp::Move { dst, src } => {
                let v = i32_regs
                    .get(reg_base.saturating_add(src.index()))
                    .copied()
                    .unwrap_or(0);
                set_slice_at(i32_regs, reg_base.saturating_add(dst.index()), v);
            }
            I32SelfOp::BinArith {
                dst,
                kind,
                lhs,
                rhs,
            } => {
                let a = i32_regs
                    .get(reg_base.saturating_add(lhs.index()))
                    .copied()
                    .unwrap_or(0);
                let b = i32_regs
                    .get(reg_base.saturating_add(rhs.index()))
                    .copied()
                    .unwrap_or(0);
                let finite = eval_i32_self_arith(*kind, a, b)?;
                set_slice_at(i32_regs, reg_base.saturating_add(dst.index()), finite);
            }
            I32SelfOp::JumpIfNotCmp {
                kind,
                lhs,
                rhs,
                target_pc,
            } => {
                let a = i32_regs
                    .get(reg_base.saturating_add(lhs.index()))
                    .copied()
                    .unwrap_or(0);
                let b = i32_regs
                    .get(reg_base.saturating_add(rhs.index()))
                    .copied()
                    .unwrap_or(0);
                if !eval_i32_self_cmp(*kind, a, b) {
                    pc = usize::try_from(*target_pc).unwrap_or(0);
                }
            }
            I32SelfOp::Jump { target_pc } => {
                pc = usize::try_from(*target_pc).unwrap_or(0);
            }
            I32SelfOp::SelfCall { dst, args } => {
                if base_depth.saturating_add(frames.len()).saturating_add(1) > max_depth {
                    return Some(Err(RookError::RecursionDepthExceeded {
                        limit: u32::try_from(max_depth).unwrap_or(u32::MAX),
                        span: None,
                    }
                    .into()));
                }
                push_i32_self_frame(
                    i32_regs,
                    &mut frames,
                    &mut reg_base,
                    frame_len,
                    pc,
                    (*dst, args),
                );
                pc = 0;
            }
            I32SelfOp::TailSelfCall { args } => {
                let mut buf = [0_i32; 4];
                for (p_i, arg_reg) in args.iter().enumerate() {
                    let av = i32_regs
                        .get(reg_base.saturating_add(arg_reg.index()))
                        .copied()
                        .unwrap_or(0);
                    set_slice_at(&mut buf, p_i, av);
                }
                for (p_i, &av) in buf.iter().take(args.len()).enumerate() {
                    set_slice_at(i32_regs, reg_base.saturating_add(p_i), av);
                }
                pc = 0;
            }
            I32SelfOp::Return { src } => {
                let rv = i32_regs
                    .get(reg_base.saturating_add(src.index()))
                    .copied()
                    .unwrap_or(0);
                if let Some(caller) = frames.pop() {
                    reg_base = caller.reg_base;
                    set_slice_at(i32_regs, reg_base.saturating_add(caller.dst.index()), rv);
                    pc = caller.return_pc;
                } else {
                    let ri = RInteger::from_finite_i32(rv).unwrap_or(RInteger::ZERO);
                    return Some(Ok(EvalOutput::vis(RVal::scalar_int(ri))));
                }
            }
        }
    }
    None
}
