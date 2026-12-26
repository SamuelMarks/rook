// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! COW binary arithmetic, FMA fusion, relational, and Kleene logic (`rook-eval-core::arith::binary_ops`).

use super::{
    binary_op_attrs, eval_complex_op, f64_to_rdouble_no_na_real, numeric_rank, recycle_binary_len,
    recycled_copy, unattributed_dbl_slice, unattributed_int_slice, unique_unattributed_dbl_mut,
    unique_unattributed_dbl_mut_set_no_na, unique_unattributed_int_mut,
};
use crate::coerce::{
    CoerceRank, rank_of, to_chr_vec, to_cplx_vec, to_dbl_vec, to_int_vec, to_lgl_vec,
};
use crate::value::{AtomicStorage, RAttrs, RVal, VecBox, rt_err};
use rook_core::{IntegerOverflow, RComplex, RDouble, RInteger, RLogical, fast_contract_fma_f64};
use rook_error::RookResult;
use rook_rt_core::CompactSeqDesc;
use rook_rt_core::kernels::{
    INT_OVERFLOW_WARNING, NAN_PRODUCED_WARNING, rook_rt_f64_add, rook_rt_f64_div, rook_rt_f64_idiv,
    rook_rt_f64_mod, rook_rt_f64_mul, rook_rt_f64_pow, rook_rt_f64_sub,
};
use rook_rt_core::seq::i64_to_f64_approx;
use std::rc::Rc;

/// Evaluates one `RDouble` `+`, `-`, `*`, or `/` lane (`both_no_na` uses direct hardware `f64`).
///
/// # Arguments
/// * `op` - One of `"+"`, `"-"`, `"*"`, or `"/"`.
/// * `lhs_d` - Left [`RDouble`].
/// * `rhs_d` - Right [`RDouble`].
/// * `both_no_na` - `true` when neither operand can be `NA_real_` (`1954`).
///
/// # Returns
/// Resulting [`RDouble`].
#[inline]
fn apply_fast_f64_lane(op: &str, lhs_d: RDouble, rhs_d: RDouble, both_no_na: bool) -> RDouble {
    if both_no_na {
        let (lhs_f, rhs_f) = (lhs_d.to_f64(), rhs_d.to_f64());
        let y = match op {
            "+" => lhs_f + rhs_f,
            "-" => lhs_f - rhs_f,
            "*" => lhs_f * rhs_f,
            _ => lhs_f / rhs_f,
        };
        f64_to_rdouble_no_na_real(y)
    } else {
        match op {
            "+" => lhs_d.r_add(rhs_d),
            "-" => lhs_d.r_sub(rhs_d),
            "*" => lhs_d.r_mul(rhs_d),
            _ => lhs_d.r_div(rhs_d),
        }
    }
}

/// Evaluates a single-lane checked `RInteger` `+`, `-`, or `*` operation.
///
/// # Arguments
/// * `op` - One of `"+"`, `"-"`, or `"*"`.
/// * `lhs_i` - Left [`RInteger`].
/// * `rhs_i` - Right [`RInteger`].
///
/// # Returns
/// Pair of resulting [`RInteger`] and [`IntegerOverflow`] flag.
#[inline]
fn apply_fast_i32_op(op: &str, lhs_i: RInteger, rhs_i: RInteger) -> (RInteger, IntegerOverflow) {
    match op {
        "+" => lhs_i.checked_r_add(rhs_i),
        "-" => lhs_i.checked_r_sub(rhs_i),
        _ => lhs_i.checked_r_mul(rhs_i),
    }
}

/// Mutates uniquely owned `dst` in place against `other` (`dst <op> other` or `other <op> dst`).
///
/// # Arguments
/// * `op` - One of `"+"`, `"-"`, `"*"`, or `"/"`.
/// * `dst` - Mutable destination `RDouble` slice.
/// * `other` - Read-only partner slice (`len == dst.len()` or `1`).
/// * `dst_is_lhs` - `true` when `dst` is LHS, `false` when `dst` is RHS.
/// * `both_no_na` - `true` when neither operand contains `NA_real_`.
fn mutate_dbl_in_place(
    op: &str,
    dst: &mut [RDouble],
    other: &[RDouble],
    dst_is_lhs: bool,
    both_no_na: bool,
) {
    let other_is_scalar = other.len() == 1;
    for (idx, slot) in dst.iter_mut().enumerate() {
        let partner = other
            .get(if other_is_scalar { 0 } else { idx })
            .copied()
            .unwrap_or(RDouble::NA);
        let (lhs_d, rhs_d) = if dst_is_lhs {
            (*slot, partner)
        } else {
            (partner, *slot)
        };
        *slot = apply_fast_f64_lane(op, lhs_d, rhs_d, both_no_na);
    }
}

/// Evaluates `lhs %% rhs` in place when `rhs` is an unattributed scalar `Double` (`n2 == 1`).
///
/// # Arguments
/// * `lhs` - Owned left [`RVal`].
/// * `rhs` - Owned right [`RVal`].
/// * `n1` - Left length (`>= 1`).
/// * `n2` - Right length (`>= 1`).
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Ok(RVal)` when handled, or `Err((lhs, rhs))` to fall back to general recycling.
///
/// # Errors
/// Returns `Err((lhs, rhs))` when `n2 != 1` or `lhs` is shared with `n1 > 1`.
fn eval_double_mod_owned(
    mut lhs: RVal,
    rhs: RVal,
    n1: usize,
    n2: usize,
    warns: &mut Vec<&'static str>,
) -> Result<RVal, (RVal, RVal)> {
    if n2 != 1 {
        return Err((lhs, rhs));
    }
    let rhs_d = unattributed_dbl_slice(&rhs)
        .and_then(|s| s.first().copied())
        .unwrap_or(RDouble::NA);
    if let Some(lhs_mut) = unique_unattributed_dbl_mut(&mut lhs) {
        let mut nan_warn = false;
        for slot in lhs_mut.iter_mut() {
            let cur = *slot;
            let res = RDouble::from_raw_bits(rook_rt_f64_mod(cur.to_bits(), rhs_d.to_bits()));
            nan_warn |= !cur.is_na_or_nan() && !rhs_d.is_na_or_nan() && res.is_nan_not_na();
            *slot = res;
        }
        if nan_warn {
            warns.push(NAN_PRODUCED_WARNING);
        }
        return Ok(lhs);
    }
    if n1 == 1 {
        let lhs_d = unattributed_dbl_slice(&lhs)
            .and_then(|s| s.first().copied())
            .unwrap_or(RDouble::NA);
        let res = RDouble::from_raw_bits(rook_rt_f64_mod(lhs_d.to_bits(), rhs_d.to_bits()));
        if !lhs_d.is_na_or_nan() && !rhs_d.is_na_or_nan() && res.is_nan_not_na() {
            warns.push(NAN_PRODUCED_WARNING);
        }
        return Ok(RVal::scalar_dbl(res));
    }
    Err((lhs, rhs))
}

/// Attempts zero-allocation in-place or single-pass unattributed `Double` `+`, `-`, `*`, `/`, or `%%`.
///
/// # Arguments
/// * `op` - Operator (`"+"`, `"-"`, `"*"`, `"/"`, or `"%%"`).
/// * `lhs` - Owned left [`RVal`].
/// * `rhs` - Owned right [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Ok(RVal)` on fast-path completion, or `Err((lhs, rhs))` to delegate to general fallback.
///
/// # Errors
/// Returns `Err((lhs, rhs))` unchanged when the inputs require general coercion or recycling.
fn try_eval_double_owned(
    op: &str,
    mut lhs: RVal,
    mut rhs: RVal,
    warns: &mut Vec<&'static str>,
) -> Result<RVal, (RVal, RVal)> {
    if matches!(op, "+" | "-" | "*" | "/")
        && let RVal::CompactSeq(ref seq, _, ref attrs) = lhs
        && attrs.is_completely_empty()
        && seq.len <= CompactSeqDesc::MAX_MATERIALIZE_LEN
        && let Some(&[scalar]) = unattributed_dbl_slice(&rhs)
    {
        let no_na = !scalar.is_na_real();
        let out = (0..seq.len)
            .map(|k| {
                let lhs_d =
                    RDouble::from_f64(i64_to_f64_approx(seq.get_zero_based(k).unwrap_or(0)));
                apply_fast_f64_lane(op, lhs_d, scalar, no_na)
            })
            .collect();
        return Ok(RVal::dbl_vec_with_no_na(out, no_na));
    }

    let (Some(lhs_peek), Some(rhs_peek)) =
        (unattributed_dbl_slice(&lhs), unattributed_dbl_slice(&rhs))
    else {
        return Err((lhs, rhs));
    };
    let (n1, n2) = (lhs_peek.len(), rhs_peek.len());
    if op == "%%" {
        return eval_double_mod_owned(lhs, rhs, n1, n2, warns);
    }
    if !matches!(op, "+" | "-" | "*" | "/") || (n1 != n2 && n1 != 1 && n2 != 1) {
        return Err((lhs, rhs));
    }

    let both_no_na = lhs.is_no_na_dbl() && rhs.is_no_na_dbl();
    if (n1 == n2 || n2 == 1)
        && let Some(lhs_mut) = unique_unattributed_dbl_mut_set_no_na(&mut lhs, both_no_na)
    {
        mutate_dbl_in_place(
            op,
            lhs_mut,
            unattributed_dbl_slice(&rhs).unwrap_or_default(),
            true,
            both_no_na,
        );
        return Ok(lhs);
    }
    if (n1 == n2 || n1 == 1)
        && let Some(rhs_mut) = unique_unattributed_dbl_mut_set_no_na(&mut rhs, both_no_na)
    {
        mutate_dbl_in_place(
            op,
            rhs_mut,
            unattributed_dbl_slice(&lhs).unwrap_or_default(),
            false,
            both_no_na,
        );
        return Ok(rhs);
    }

    let lhs_slice = unattributed_dbl_slice(&lhs).unwrap_or_default();
    let rhs_slice = unattributed_dbl_slice(&rhs).unwrap_or_default();
    let out_len = n1.max(n2);
    let out = (0..out_len)
        .map(|idx| {
            let lhs_d = lhs_slice
                .get(if n1 == 1 { 0 } else { idx })
                .copied()
                .unwrap_or(RDouble::NA);
            let rhs_d = rhs_slice
                .get(if n2 == 1 { 0 } else { idx })
                .copied()
                .unwrap_or(RDouble::NA);
            apply_fast_f64_lane(op, lhs_d, rhs_d, both_no_na)
        })
        .collect();
    Ok(RVal::dbl_vec_with_no_na(out, both_no_na))
}

/// Mutates uniquely owned `dst` integer buffer in place against `other` (`dst <op> other` or `other <op> dst`).
///
/// # Arguments
/// * `op` - One of `"+"`, `"-"`, or `"*"`.
/// * `dst` - Mutable destination `RInteger` slice.
/// * `other` - Read-only partner slice (`len == dst.len()` or `1`).
/// * `dst_is_lhs` - `true` when `dst` is LHS, `false` when `dst` is RHS.
/// * `warns` - Warning accumulator.
fn mutate_int_in_place(
    op: &str,
    dst: &mut [RInteger],
    other: &[RInteger],
    dst_is_lhs: bool,
    warns: &mut Vec<&'static str>,
) {
    let other_is_scalar = other.len() == 1;
    let mut overflowed = false;
    for (idx, slot) in dst.iter_mut().enumerate() {
        let partner = other
            .get(if other_is_scalar { 0 } else { idx })
            .copied()
            .unwrap_or(RInteger::NA);
        let (lhs_i, rhs_i) = if dst_is_lhs {
            (*slot, partner)
        } else {
            (partner, *slot)
        };
        let (res, ov) = apply_fast_i32_op(op, lhs_i, rhs_i);
        overflowed |= ov == IntegerOverflow::OverflowToNa;
        *slot = res;
    }
    if overflowed {
        warns.push(INT_OVERFLOW_WARNING);
    }
}

/// Attempts zero-allocation in-place unattributed `Integer` arithmetic for `+`, `-`, `*`.
///
/// # Arguments
/// * `op` - Operator (`"+"`, `"-"`, or `"*"`).
/// * `lhs` - Owned left [`RVal`].
/// * `rhs` - Owned right [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Ok(RVal)` on fast-path completion, or `Err((lhs, rhs))` to delegate to general fallback.
///
/// # Errors
/// Returns `Err((lhs, rhs))` unchanged when the inputs require general coercion or recycling.
fn try_eval_integer_owned(
    op: &str,
    mut lhs: RVal,
    mut rhs: RVal,
    warns: &mut Vec<&'static str>,
) -> Result<RVal, (RVal, RVal)> {
    if !matches!(op, "+" | "-" | "*") {
        return Err((lhs, rhs));
    }
    let (Some(lhs_peek), Some(rhs_peek)) =
        (unattributed_int_slice(&lhs), unattributed_int_slice(&rhs))
    else {
        return Err((lhs, rhs));
    };
    let (n1, n2) = (lhs_peek.len(), rhs_peek.len());
    if n1 != n2 && n1 != 1 && n2 != 1 {
        return Err((lhs, rhs));
    }
    if (n1 == n2 || n2 == 1)
        && let Some(lhs_mut) = unique_unattributed_int_mut(&mut lhs)
    {
        mutate_int_in_place(
            op,
            lhs_mut,
            unattributed_int_slice(&rhs).unwrap_or_default(),
            true,
            warns,
        );
        return Ok(lhs);
    }
    if (n1 == n2 || n1 == 1)
        && let Some(rhs_mut) = unique_unattributed_int_mut(&mut rhs)
    {
        mutate_int_in_place(
            op,
            rhs_mut,
            unattributed_int_slice(&lhs).unwrap_or_default(),
            false,
            warns,
        );
        return Ok(rhs);
    }
    Err((lhs, rhs))
}

/// Evaluates binary arithmetic on owned `lhs`/`rhs`, reusing single-owner buffers in place.
///
/// # Arguments
/// * `op` - Arithmetic operator symbol (`"+"`, `"-"`, `"*"`, `"/"`, `"^"`, `"%%"`, `"%/%"`).
/// * `lhs` - Owned left [`RVal`].
/// * `rhs` - Owned right [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Resulting [`RVal`] with propagated attributes.
///
/// # Errors
/// Propagates non-numeric or non-conformable array errors from [`eval_binary_arith`].
pub fn eval_binary_arith_owned(
    op: &str,
    lhs: RVal,
    rhs: RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let (lhs, rhs) = match try_eval_double_owned(op, lhs, rhs, warns) {
        Ok(res) => return Ok(res),
        Err(pair) => pair,
    };
    let (lhs, rhs) = match try_eval_integer_owned(op, lhs, rhs, warns) {
        Ok(res) => return Ok(res),
        Err(pair) => pair,
    };
    eval_binary_arith(op, &lhs, &rhs, warns)
}

/// Multi-operation ternary elemental `f64` combinator kind evaluated by [`eval_ternary_f64_owned`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TernaryF64Op {
    /// Fused multiply-add `a * b + c`.
    Fma,
    /// Fused multiply-subtract `a * b - c`.
    Fms,
    /// Fused subtract-add `(a - b) + c`.
    SubAdd,
    /// Fused scaled multiply-add `(scale * a) * b + c` (raw IEEE-754 `u64` bits for `scale`).
    ScaledMulAdd(
        /// Raw IEEE-754 bit pattern of the constant scalar multiplier.
        u64,
    ),
}

impl TernaryF64Op {
    /// Evaluates one lane of this ternary `f64` combinator on non-`NA_real_` inputs.
    ///
    /// # Arguments
    /// * `x_lane` - First lane `f64`.
    /// * `y_lane` - Second lane `f64`.
    /// * `z_lane` - Third lane `f64`.
    ///
    /// # Returns
    /// Resulting canonical [`RDouble`].
    #[inline]
    fn eval_lane(self, x_lane: f64, y_lane: f64, z_lane: f64) -> RDouble {
        let out = match self {
            Self::Fma => fast_contract_fma_f64(x_lane, y_lane, z_lane),
            Self::Fms => fast_contract_fma_f64(x_lane, y_lane, -z_lane),
            Self::SubAdd => (x_lane - y_lane) + z_lane,
            Self::ScaledMulAdd(bits) => {
                fast_contract_fma_f64(f64::from_bits(bits) * x_lane, y_lane, z_lane)
            }
        };
        f64_to_rdouble_no_na_real(out)
    }

    /// Returns `true` when `self` carries no `NA_real_` scalar constant.
    ///
    /// # Returns
    /// `true` when `no_na` SIMD execution is sound.
    const fn scale_is_no_na(self) -> bool {
        match self {
            Self::Fma | Self::Fms | Self::SubAdd => true,
            Self::ScaledMulAdd(bits) => !RDouble::from_raw_bits(bits).is_na_real(),
        }
    }
}

/// Fetches a scalar-or-indexed `f64` lane from `slice` (`len == 1` broadcasts element `0`).
///
/// # Arguments
/// * `slice` - Source `no_na` [`RDouble`] slice.
/// * `idx` - Current lane index.
///
/// # Returns
/// Unboxed `f64`.
#[inline]
fn lane_f64(slice: &[RDouble], idx: usize) -> f64 {
    slice
        .get(if slice.len() == 1 { 0 } else { idx })
        .copied()
        .map_or(0.0, RDouble::to_f64)
}

/// Executes [`TernaryF64Op`] on verified `no_na` unattributed `Double` slices with COW reuse.
///
/// # Arguments
/// * `kind` - [`TernaryF64Op`] combinator.
/// * `first` - First operand [`RVal`].
/// * `second` - Second operand [`RVal`].
/// * `third` - Third operand [`RVal`].
/// * `out_len` - Broadcast output length.
///
/// # Returns
/// Evaluated [`RVal`].
fn eval_ternary_no_na_fast(
    kind: TernaryF64Op,
    mut first: RVal,
    mut second: RVal,
    mut third: RVal,
    out_len: usize,
) -> RVal {
    if unattributed_dbl_slice(&first).is_some_and(|s| s.len() == out_len)
        && let Some(mut1) = unique_unattributed_dbl_mut_set_no_na(&mut first, true)
    {
        let slice2 = unattributed_dbl_slice(&second).unwrap_or_default();
        let slice3 = unattributed_dbl_slice(&third).unwrap_or_default();
        for (idx, slot) in mut1.iter_mut().enumerate() {
            *slot = kind.eval_lane(slot.to_f64(), lane_f64(slice2, idx), lane_f64(slice3, idx));
        }
        return first;
    }
    if unattributed_dbl_slice(&second).is_some_and(|s| s.len() == out_len)
        && let Some(mut2) = unique_unattributed_dbl_mut_set_no_na(&mut second, true)
    {
        let slice1 = unattributed_dbl_slice(&first).unwrap_or_default();
        let slice3 = unattributed_dbl_slice(&third).unwrap_or_default();
        for (idx, slot) in mut2.iter_mut().enumerate() {
            *slot = kind.eval_lane(lane_f64(slice1, idx), slot.to_f64(), lane_f64(slice3, idx));
        }
        return second;
    }
    if unattributed_dbl_slice(&third).is_some_and(|s| s.len() == out_len)
        && let Some(mut3) = unique_unattributed_dbl_mut_set_no_na(&mut third, true)
    {
        let slice1 = unattributed_dbl_slice(&first).unwrap_or_default();
        let slice2 = unattributed_dbl_slice(&second).unwrap_or_default();
        for (idx, slot) in mut3.iter_mut().enumerate() {
            *slot = kind.eval_lane(lane_f64(slice1, idx), lane_f64(slice2, idx), slot.to_f64());
        }
        return third;
    }
    let slice1 = unattributed_dbl_slice(&first).unwrap_or_default();
    let slice2 = unattributed_dbl_slice(&second).unwrap_or_default();
    let slice3 = unattributed_dbl_slice(&third).unwrap_or_default();
    let out = (0..out_len)
        .map(|idx| {
            kind.eval_lane(
                lane_f64(slice1, idx),
                lane_f64(slice2, idx),
                lane_f64(slice3, idx),
            )
        })
        .collect();
    RVal::dbl_vec_no_na(out)
}

/// Evaluates a fused 3-input `f64` elemental kernel (`Fma`, `Fms`, `SubAdd`, `ScaledMulAdd`) in one SIMD pass.
///
/// # Arguments
/// * `kind` - [`TernaryF64Op`] combinator.
/// * `a` - First [`RVal`] operand.
/// * `b` - Second [`RVal`] operand.
/// * `c` - Third [`RVal`] operand.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Resulting [`RVal`].
///
/// # Errors
/// Propagates non-numeric or non-conformable errors from [`eval_binary_arith_owned`].
pub fn eval_ternary_f64_owned(
    kind: TernaryF64Op,
    a: RVal,
    b: RVal,
    c: RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    if kind.scale_is_no_na()
        && a.is_no_na_dbl()
        && b.is_no_na_dbl()
        && c.is_no_na_dbl()
        && let (Some(slice1), Some(slice2), Some(slice3)) = (
            unattributed_dbl_slice(&a),
            unattributed_dbl_slice(&b),
            unattributed_dbl_slice(&c),
        )
    {
        let out_len = slice1.len().max(slice2.len()).max(slice3.len());
        if (slice1.len() == out_len || slice1.len() == 1)
            && (slice2.len() == out_len || slice2.len() == 1)
            && (slice3.len() == out_len || slice3.len() == 1)
        {
            return Ok(eval_ternary_no_na_fast(kind, a, b, c, out_len));
        }
    }

    match kind {
        TernaryF64Op::Fma => {
            let prod = eval_binary_arith_owned("*", a, b, warns)?;
            eval_binary_arith_owned("+", prod, c, warns)
        }
        TernaryF64Op::Fms => {
            let prod = eval_binary_arith_owned("*", a, b, warns)?;
            eval_binary_arith_owned("-", prod, c, warns)
        }
        TernaryF64Op::SubAdd => {
            let diff = eval_binary_arith_owned("-", a, b, warns)?;
            eval_binary_arith_owned("+", diff, c, warns)
        }
        TernaryF64Op::ScaledMulAdd(bits) => {
            let sc_val = RVal::scalar_dbl(RDouble::from_raw_bits(bits));
            let scaled = eval_binary_arith_owned("*", sc_val, a, warns)?;
            let prod = eval_binary_arith_owned("*", scaled, b, warns)?;
            eval_binary_arith_owned("+", prod, c, warns)
        }
    }
}

/// Evaluates recycled integer binary arithmetic (`+`, `-`, `*`, `%/%`, `%%`).
///
/// # Arguments
/// * `op` - Arithmetic operator symbol.
/// * `lhs` - Left [`RVal`].
/// * `rhs` - Right [`RVal`].
/// * `out_len` - Recycled length.
/// * `attrs` - Propagated attributes.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Resulting `Integer` [`RVal`].
///
/// # Errors
/// Propagates integer coercion errors.
fn eval_binary_arith_integer(
    op: &str,
    lhs: &RVal,
    rhs: &RVal,
    out_len: usize,
    attrs: RAttrs,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let lhs_vec = to_int_vec(lhs, warns)?;
    let rhs_vec = to_int_vec(rhs, warns)?;
    let mut overflowed = false;
    let mut out = Vec::with_capacity(out_len);
    for idx in 0..out_len {
        let lhs_i = recycled_copy(&lhs_vec, idx, RInteger::NA);
        let rhs_i = recycled_copy(&rhs_vec, idx, RInteger::NA);
        let (res, ov) = match op {
            "+" => lhs_i.checked_r_add(rhs_i),
            "-" => lhs_i.checked_r_sub(rhs_i),
            "*" => lhs_i.checked_r_mul(rhs_i),
            "%/%" => (lhs_i.r_div_floor(rhs_i), IntegerOverflow::Exact),
            _ => (lhs_i.r_mod_floor(rhs_i), IntegerOverflow::Exact),
        };
        overflowed |= ov == IntegerOverflow::OverflowToNa;
        out.push(res);
    }
    if overflowed {
        warns.push(INT_OVERFLOW_WARNING);
    }
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(out),
        attrs,
    ))))
}

/// Evaluates vectorized binary arithmetic (`+`, `-`, `*`, `/`, `^`, `%%`, `%/%`).
///
/// # Arguments
/// * `op` - Arithmetic operator symbol.
/// * `lhs` - Left [`RVal`].
/// * `rhs` - Right [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Resulting [`RVal`] with propagated attributes.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on non-numeric operands or non-conformable arrays.
pub fn eval_binary_arith(
    op: &str,
    lhs: &RVal,
    rhs: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let (Some(rank_l), Some(rank_r)) = (numeric_rank(lhs), numeric_rank(rhs)) else {
        return Err(rt_err("non-numeric argument to binary operator"));
    };
    let max_rank = rank_l.max(rank_r);
    let n1 = usize::try_from(lhs.r_len_u64()).unwrap_or(0);
    let n2 = usize::try_from(rhs.r_len_u64()).unwrap_or(0);
    let out_len = recycle_binary_len(n1, n2, warns);
    let attrs = binary_op_attrs(lhs, rhs, out_len, false)?;

    if max_rank == CoerceRank::Complex {
        let lhs_vec = to_cplx_vec(lhs, warns)?;
        let rhs_vec = to_cplx_vec(rhs, warns)?;
        let mut out = Vec::with_capacity(out_len);
        for idx in 0..out_len {
            out.push(eval_complex_op(
                op,
                recycled_copy(&lhs_vec, idx, RComplex::NA),
                recycled_copy(&rhs_vec, idx, RComplex::NA),
            )?);
        }
        return Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Complex(out),
            attrs,
        ))));
    }

    if !matches!(op, "/" | "^") && max_rank != CoerceRank::Double && max_rank != CoerceRank::Null {
        return eval_binary_arith_integer(op, lhs, rhs, out_len, attrs, warns);
    }

    let lhs_vec = to_dbl_vec(lhs, warns)?;
    let rhs_vec = to_dbl_vec(rhs, warns)?;
    let mut nan_warn = false;
    let mut out = Vec::with_capacity(out_len);
    for idx in 0..out_len {
        let lhs_d = recycled_copy(&lhs_vec, idx, RDouble::NA);
        let rhs_d = recycled_copy(&rhs_vec, idx, RDouble::NA);
        let bits = match op {
            "+" => rook_rt_f64_add(lhs_d.to_bits(), rhs_d.to_bits()),
            "-" => rook_rt_f64_sub(lhs_d.to_bits(), rhs_d.to_bits()),
            "*" => rook_rt_f64_mul(lhs_d.to_bits(), rhs_d.to_bits()),
            "/" => rook_rt_f64_div(lhs_d.to_bits(), rhs_d.to_bits()),
            "^" => rook_rt_f64_pow(lhs_d.to_bits(), rhs_d.to_bits()),
            "%/%" => rook_rt_f64_idiv(lhs_d.to_bits(), rhs_d.to_bits()),
            _ => rook_rt_f64_mod(lhs_d.to_bits(), rhs_d.to_bits()),
        };
        let res = RDouble::from_raw_bits(bits);
        nan_warn |= matches!(op, "^" | "%%")
            && !lhs_d.is_na_or_nan()
            && !rhs_d.is_na_or_nan()
            && res.is_nan_not_na();
        out.push(res);
    }
    if nan_warn {
        warns.push(NAN_PRODUCED_WARNING);
    }
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(out),
        attrs,
    ))))
}

/// Maps a `core::cmp::Ordering` into an [`RLogical`] for relational operator `op`.
///
/// # Arguments
/// * `op` - Relational operator (`"<"`, `"<="`, `">"`, `">="`, `"=="`, `"!="`).
/// * `ord` - Total/partial ordering result.
///
/// # Returns
/// [`RLogical::True`] or [`RLogical::False`].
fn ordering_to_rlogical(op: &str, ord: core::cmp::Ordering) -> RLogical {
    RLogical::from_bool(match op {
        "<" => ord.is_lt(),
        "<=" => ord.is_le(),
        ">" => ord.is_gt(),
        ">=" => ord.is_ge(),
        "==" => ord.is_eq(),
        _ => ord.is_ne(),
    })
}

/// Evaluates recycled `character` or `complex` relational lanes.
///
/// # Arguments
/// * `max_rank` - Either `Character` or `Complex`.
/// * `op` - Relational operator spelling.
/// * `lhs` - Left [`RVal`].
/// * `rhs` - Right [`RVal`].
/// * `out_len` - Recycled output length.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Logical comparison vector.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on ordered complex comparisons.
fn eval_relational_chr_or_cplx(
    max_rank: CoerceRank,
    op: &str,
    lhs: &RVal,
    rhs: &RVal,
    out_len: usize,
    warns: &mut Vec<&'static str>,
) -> RookResult<Vec<RLogical>> {
    let n1 = usize::try_from(lhs.r_len_u64()).unwrap_or(1);
    let n2 = usize::try_from(rhs.r_len_u64()).unwrap_or(1);
    if max_rank == CoerceRank::Character {
        let (lhs_vec, rhs_vec) = (to_chr_vec(lhs)?, to_chr_vec(rhs)?);
        return Ok((0..out_len)
            .map(|i| {
                let left_s = lhs_vec
                    .get(i.checked_rem(n1).unwrap_or(0))
                    .and_then(Option::as_deref);
                let right_s = rhs_vec
                    .get(i.checked_rem(n2).unwrap_or(0))
                    .and_then(Option::as_deref);
                match (left_s, right_s) {
                    (Some(s1), Some(s2)) => ordering_to_rlogical(op, s1.cmp(s2)),
                    _ => RLogical::Na,
                }
            })
            .collect());
    }
    if !matches!(op, "==" | "!=") {
        return Err(rt_err("invalid comparison with complex values"));
    }
    let (lhs_vec, rhs_vec) = (to_cplx_vec(lhs, warns)?, to_cplx_vec(rhs, warns)?);
    Ok((0..out_len)
        .map(|i| {
            let left_z = recycled_copy(&lhs_vec, i, RComplex::NA);
            let right_z = recycled_copy(&rhs_vec, i, RComplex::NA);
            if left_z.is_na() || right_z.is_na() {
                RLogical::Na
            } else {
                let eq = (left_z.re.to_f64() - right_z.re.to_f64()).abs() == 0.0
                    && (left_z.im.to_f64() - right_z.im.to_f64()).abs() == 0.0;
                RLogical::from_bool(if op == "==" { eq } else { !eq })
            }
        })
        .collect())
}

/// Evaluates relational comparison `<`, `<=`, `>`, `>=`, `==`, `!=`.
///
/// # Arguments
/// * `op` - Relational operator symbol.
/// * `lhs` - Left [`RVal`].
/// * `rhs` - Right [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Logical [`RVal`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on non-comparable types or ordered complex comparison.
pub fn eval_relational(
    op: &str,
    lhs: &RVal,
    rhs: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let (rank_l, rank_r) = (rank_of(lhs)?, rank_of(rhs)?);
    if rank_l >= CoerceRank::List || rank_r >= CoerceRank::List {
        return Err(rt_err("comparison of these types is not implemented"));
    }
    let n1 = usize::try_from(lhs.r_len_u64()).unwrap_or(0);
    let n2 = usize::try_from(rhs.r_len_u64()).unwrap_or(0);
    if n1 == 0 || n2 == 0 {
        return Ok(RVal::lgl_vec(Vec::new()));
    }
    let out_len = recycle_binary_len(n1, n2, warns);
    let attrs = binary_op_attrs(lhs, rhs, out_len, true)?;
    let max_rank = rank_l.max(rank_r);

    let out = match max_rank {
        CoerceRank::Character | CoerceRank::Complex => {
            eval_relational_chr_or_cplx(max_rank, op, lhs, rhs, out_len, warns)?
        }
        CoerceRank::Logical | CoerceRank::Integer => {
            let (lhs_vec, rhs_vec) = (to_int_vec(lhs, warns)?, to_int_vec(rhs, warns)?);
            (0..out_len)
                .map(|i| {
                    match (
                        recycled_copy(&lhs_vec, i, RInteger::NA).to_finite_i32(),
                        recycled_copy(&rhs_vec, i, RInteger::NA).to_finite_i32(),
                    ) {
                        (Some(v1), Some(v2)) => ordering_to_rlogical(op, v1.cmp(&v2)),
                        _ => RLogical::Na,
                    }
                })
                .collect()
        }
        CoerceRank::Raw
        | CoerceRank::Double
        | CoerceRank::Null
        | CoerceRank::List
        | CoerceRank::Expression => {
            let (lhs_vec, rhs_vec) = (to_dbl_vec(lhs, warns)?, to_dbl_vec(rhs, warns)?);
            (0..out_len)
                .map(|i| {
                    let (left_d, right_d) = (
                        recycled_copy(&lhs_vec, i, RDouble::NA),
                        recycled_copy(&rhs_vec, i, RDouble::NA),
                    );
                    if left_d.is_na_or_nan() || right_d.is_na_or_nan() {
                        RLogical::Na
                    } else {
                        left_d
                            .to_f64()
                            .partial_cmp(&right_d.to_f64())
                            .map_or(RLogical::Na, |ord| ordering_to_rlogical(op, ord))
                    }
                })
                .collect()
        }
    };
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Logical(out),
        attrs,
    ))))
}

/// Evaluates vectorized `&`, `|`, or `xor`.
///
/// # Arguments
/// * `op` - `"&"`, `"|"`, or `"xor"`.
/// * `lhs` - Left [`RVal`].
/// * `rhs` - Right [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Logical (or raw) [`RVal`].
///
/// # Errors
/// Propagates coercion or conformability errors.
pub fn eval_vec_logic(
    op: &str,
    lhs: &RVal,
    rhs: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let n1 = usize::try_from(lhs.r_len_u64()).unwrap_or(0);
    let n2 = usize::try_from(rhs.r_len_u64()).unwrap_or(0);
    let out_len = recycle_binary_len(n1, n2, warns);
    let attrs = binary_op_attrs(lhs, rhs, out_len, true)?;

    if let (RVal::Atomic(lhs_vb), RVal::Atomic(rhs_vb)) = (lhs, rhs)
        && let (AtomicStorage::Raw(lhs_raw), AtomicStorage::Raw(rhs_raw)) =
            (&lhs_vb.storage, &rhs_vb.storage)
    {
        let out = (0..out_len)
            .map(|i| {
                let (left_b, right_b) =
                    (recycled_copy(lhs_raw, i, 0), recycled_copy(rhs_raw, i, 0));
                match op {
                    "&" => left_b & right_b,
                    "|" => left_b | right_b,
                    _ => left_b ^ right_b,
                }
            })
            .collect();
        return Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Raw(out),
            attrs,
        ))));
    }

    let (lhs_lgl, rhs_lgl) = (to_lgl_vec(lhs)?, to_lgl_vec(rhs)?);
    let out = (0..out_len)
        .map(|i| {
            let left_l = recycled_copy(&lhs_lgl, i, RLogical::Na);
            let right_l = recycled_copy(&rhs_lgl, i, RLogical::Na);
            match op {
                "&" => left_l.kleene_and(right_l),
                "|" => left_l.kleene_or(right_l),
                _ => left_l.kleene_xor(right_l),
            }
        })
        .collect();
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Logical(out),
        attrs,
    ))))
}
