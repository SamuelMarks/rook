// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unboxed scalar (`f64` / `i32`) registers, small-vector SROA, and scalar self-recursion.

/// Intraprocedural definite-initialization and small-vector SROA slot analysis.
///
pub mod analysis;

/// Unboxed scalar arithmetic kernels, small-vector slot helpers, and `i32` self-recursion engine.
///
pub mod lowering_exec;

pub use analysis::{classify_closure_slots, match_small_axpy_reps};
pub use lowering_exec::{
    compile_unboxed_i32_self_program, eval_unboxed_f64_arith, eval_unboxed_f64_fma,
    eval_unboxed_f64_sub, eval_unboxed_scaled_prod_acc, eval_unboxed_sum_sq3_eps,
    exec_inline_small_axpy, exec_small_f64_axpy_slots, try_exec_unboxed_i32_self_program,
    write_vec_f64_by_i32_in_place,
};
pub use rook_eval_core::fast_ir::scalar_ir::{
    BoolRegIdx, F64RegIdx, FastMath1Op, I32ArithKind, I32RegIdx, I32SelfOp, MAX_SMALL_F64_VEC_LEN,
    SlotStaticRep, SlotStoragePlan, SmallF64Slot, SmallVecSlotIdx, UnboxedI32SelfProgram,
    UnboxedSlotSync, literal_finite_i32, literal_scalar_f64,
};

use rook_core::{CANONICAL_NAN_BITS, RDouble};
use rook_eval_core::fast_ir::indices::LocalSlotIdx;
use rook_eval_core::value::{AtomicStorage, RVal};
use rook_rt_core::kernels::rook_rt_f64_neg;
use std::rc::Rc;

/// Matched small-vector `AXPY` structure `x_slot +/- alpha_expr * y_slot`.
#[derive(Debug, Clone)]
pub struct SmallAxpyMatch<'a> {
    /// Base vector slot `x` (`x + ...` or `x - ...`).
    pub x_slot: LocalSlotIdx,
    /// Scalar multiplier expression `alpha`.
    pub alpha_expr: &'a RVal,
    /// Scaled vector slot `y`.
    pub y_slot: LocalSlotIdx,
    /// `true` for `x - alpha * y`, `false` for `x + alpha * y`.
    pub negate_term: bool,
}

/// Writes `val` at `idx` inside `slice` when `idx < slice.len()`.
///
/// # Arguments
/// * `slice` - Mutable destination slice.
/// * `idx` - Zero-based element index.
/// * `val` - Value to store.
pub fn set_slice_at<T>(slice: &mut [T], idx: usize, val: T) {
    let _ = slice.get_mut(idx).map(|cell| *cell = val);
}

/// Strips balanced single-argument `(` call wrappers around `expr`.
///
/// # Arguments
/// * `expr` - Input AST expression.
///
/// # Returns
/// Innermost unwrapped [`RVal`].
#[must_use]
pub fn unwrap_parens(mut expr: &RVal) -> &RVal {
    while let RVal::Call(lc) = expr
        && matches!(&lc.head, RVal::Symbol(s) if s == "(")
        && let [(None, inner)] = lc.args.as_slice()
    {
        expr = inner;
    }
    expr
}

/// Reads 1-based element `idx_1` directly from an inline [`SmallF64Slot`].
///
/// # Arguments
/// * `sv_slot` - Inline [`SmallF64Slot`].
/// * `idx_1` - 1-based R integer index (`i32::MIN` == `NA_integer_`, or `>= 1`).
///
/// # Returns
/// `Some(f64)` (`NA_real_` if `NA` or `idx_1 > len`), or `None` if spilled or `idx_1 <= 0`.
#[must_use]
pub fn read_inline_small_vec_f64(sv_slot: &SmallF64Slot, idx_1: i32) -> Option<f64> {
    if sv_slot.len == 0 {
        return None;
    }
    if idx_1 == i32::MIN {
        return Some(f64::from_bits(RDouble::NA.to_bits()));
    }
    if idx_1 <= 0 {
        return None;
    }
    let z = usize::try_from(idx_1.saturating_sub(1)).unwrap_or(usize::MAX);
    let active = usize::from(sv_slot.len);
    if z < active {
        sv_slot.lanes.get(z).copied()
    } else {
        Some(f64::from_bits(RDouble::NA.to_bits()))
    }
}

/// Writes `val` at 1-based `idx_1` (`1..=len`) of an inline [`SmallF64Slot`].
///
/// # Arguments
/// * `sv_slot` - Mutable inline [`SmallF64Slot`].
/// * `idx_1` - 1-based R integer index.
/// * `val` - Replacement `f64` value.
///
/// # Returns
/// `true` when updated inline, `false` when spilled or out of bounds.
pub fn write_inline_small_vec_f64(sv_slot: &mut SmallF64Slot, idx_1: i32, val: f64) -> bool {
    if sv_slot.len == 0 || idx_1 <= 0 {
        return false;
    }
    let z = usize::try_from(idx_1.saturating_sub(1)).unwrap_or(usize::MAX);
    if z >= usize::from(sv_slot.len) {
        return false;
    }
    set_slice_at(&mut sv_slot.lanes, z, val);
    true
}

/// Normalizes any fresh IEEE-754 `NaN` produced from non-`NaN` operands to [`CANONICAL_NAN_BITS`].
///
/// # Arguments
/// * `raw` - Raw IEEE-754 `f64` result from non-`NaN` inputs.
///
/// # Returns
/// `raw` unchanged when non-`NaN`, or canonical quiet `NaN` when `raw.is_nan()`.
#[inline]
#[must_use]
pub const fn canonicalize_fresh_nan_f64(raw: f64) -> f64 {
    if raw.is_nan() {
        f64::from_bits(CANONICAL_NAN_BITS)
    } else {
        raw
    }
}

/// Evaluates unary `-x` on an unboxed `f64`, preserving `NA_real_` (`1954`) payload.
///
/// # Arguments
/// * `val` - Input `f64`.
///
/// # Returns
/// Negated `f64`.
#[must_use]
pub fn eval_unboxed_f64_neg(val: f64) -> f64 {
    if val.is_nan() {
        f64::from_bits(rook_rt_f64_neg(val.to_bits()))
    } else {
        -val
    }
}

/// Evaluates checked R `i32` immediate addition (`NA_integer_` on `NA` input or signed overflow).
///
/// # Arguments
/// * `val` - Input raw R integer (`i32::MIN` == `NA_integer_`).
/// * `imm` - Finite immediate addend.
///
/// # Returns
/// `(raw_result, overflowed)` tuple.
#[must_use]
pub const fn eval_unboxed_i32_add_imm(val: i32, imm: i32) -> (i32, bool) {
    if val == i32::MIN {
        return (i32::MIN, false);
    }
    match val.checked_add(imm) {
        Some(sum) if sum != i32::MIN => (sum, false),
        _ => (i32::MIN, true),
    }
}

/// Writes `lanes` into `slot_opt` in place when uniquely owned, or allocates a fresh `dbl_vec`.
///
/// # Arguments
/// * `slot_opt` - Target local slot reference.
/// * `lanes` - Unboxed `f64` lane values (`len` in `1..=8`).
pub fn write_small_f64_vec_in_place(slot_opt: &mut Option<RVal>, lanes: &[f64]) {
    if let Some(RVal::Atomic(rc)) = slot_opt
        && let Some(vb) = Rc::get_mut(rc)
        && vb.attrs.is_completely_empty()
        && let AtomicStorage::Double(vec_d) = &mut vb.storage
        && vec_d.len() == lanes.len()
    {
        for (dst, &src) in vec_d.iter_mut().zip(lanes.iter()) {
            *dst = RDouble::from_raw_bits(src.to_bits());
        }
        return;
    }
    let fresh: Vec<RDouble> = lanes
        .iter()
        .map(|&x| RDouble::from_raw_bits(x.to_bits()))
        .collect();
    *slot_opt = Some(RVal::dbl_vec(fresh));
}

/// Reads 1-based element `idx_1` (`>= 1`) from an unattributed `Double` vector in `slot_opt`.
///
/// # Arguments
/// * `slot_opt` - Source local slot reference.
/// * `idx_1` - 1-based R integer index (`i32::MIN` == `NA_integer_`, or `>= 1`).
///
/// # Returns
/// `Some(f64)` (`NA_real_` when `idx_1 == NA` or `idx_1 > len`), or `None` on type mismatch.
#[must_use]
pub fn read_vec_f64_by_i32(slot_opt: Option<&RVal>, idx_1: i32) -> Option<f64> {
    let Some(RVal::Atomic(vb)) = slot_opt else {
        return None;
    };
    if !vb.attrs.is_completely_empty() {
        return None;
    }
    let AtomicStorage::Double(slice) = &vb.storage else {
        return None;
    };
    if idx_1 == i32::MIN {
        return Some(f64::from_bits(RDouble::NA.to_bits()));
    }
    if idx_1 <= 0 {
        return None;
    }
    let z = usize::try_from(idx_1.saturating_sub(1)).unwrap_or(usize::MAX);
    Some(slice.get(z).map_or_else(
        || f64::from_bits(RDouble::NA.to_bits()),
        |d| f64::from_bits(d.to_bits()),
    ))
}
