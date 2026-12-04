// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Vectorized R 4.x arithmetic, relational, Kleene logic, math intrinsics, and reductions (`rook-eval::arith`).
//!
//! Reuses `rook-core` and `rook-rt::kernels` for deterministic cross-platform `NA_real_` (`1954`)
//! vs `NaN` propagation, checked `i32` overflow warnings, IEC 60559 `round_ties_even`, and `O(1)`
//! `CompactSeqDesc` closed-form reductions.

use crate::coerce::{
    CoerceRank, propagate_binary_attrs, rank_of, to_chr_vec, to_cplx_vec, to_dbl_vec, to_int_vec,
    to_lgl_vec,
};
use crate::value::{AtomicStorage, RAttrs, RVal, VecBox, rt_err};
use rook_core::{IntegerOverflow, RComplex, RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_rt::kernels::{
    INT_OVERFLOW_WARNING, NAN_PRODUCED_WARNING, RECYCLE_LENGTH_WARNING, rook_rt_f64_add,
    rook_rt_f64_div, rook_rt_f64_idiv, rook_rt_f64_mod, rook_rt_f64_mul, rook_rt_f64_pow,
    rook_rt_f64_sub,
};
use std::rc::Rc;

/// Computes R's recycled binary result length (`0` if either input is empty) and records warnings.
///
/// # Arguments
/// * `n1` - Left operand length.
/// * `n2` - Right operand length.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Recycled vector length.
#[must_use]
pub fn recycle_binary_len(n1: usize, n2: usize, warns: &mut Vec<&'static str>) -> usize {
    if n1 == 0 || n2 == 0 {
        return 0;
    }
    let big = n1.max(n2);
    let small = n1.min(n2);
    if big.checked_rem(small).unwrap_or(0) != 0 {
        warns.push(RECYCLE_LENGTH_WARNING);
    }
    big
}

/// Evaluates a complex binary arithmetic operator (`+`, `-`, `*`, `/`, `^`).
///
/// # Arguments
/// * `op` - Operator spelling.
/// * `a` - Left [`RComplex`].
/// * `b` - Right [`RComplex`].
///
/// # Returns
/// Resulting [`RComplex`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on unsupported complex operator (`%%`, `%/%`).
fn eval_complex_op(op: &str, a: RComplex, b: RComplex) -> RookResult<RComplex> {
    if a.is_na() || b.is_na() {
        return Ok(RComplex::NA);
    }
    let ar = a.re.to_f64();
    let ai = a.im.to_f64();
    let br = b.re.to_f64();
    let bi = b.im.to_f64();
    match op {
        "+" => Ok(RComplex::new(
            RDouble::from_f64(ar + br),
            RDouble::from_f64(ai + bi),
        )),
        "-" => Ok(RComplex::new(
            RDouble::from_f64(ar - br),
            RDouble::from_f64(ai - bi),
        )),
        "*" => Ok(RComplex::new(
            RDouble::from_f64(ar.mul_add(br, -(ai * bi))),
            RDouble::from_f64(ar.mul_add(bi, ai * br)),
        )),
        "/" => {
            let denom = br.mul_add(br, bi * bi);
            Ok(RComplex::new(
                RDouble::from_f64(ar.mul_add(br, ai * bi) / denom),
                RDouble::from_f64(ai.mul_add(br, -(ar * bi)) / denom),
            ))
        }
        "^" => {
            let r = ar.hypot(ai);
            if r == 0.0 && br > 0.0 && bi == 0.0 {
                return Ok(RComplex::new(RDouble::ZERO, RDouble::ZERO));
            }
            let theta = (if ai == 0.0 { 0.0 } else { ai }).atan2(ar);
            let ln_r = r.ln();
            let mag = br.mul_add(ln_r, -(bi * theta)).exp();
            let ang = br.mul_add(theta, bi * ln_r);
            Ok(RComplex::new(
                RDouble::from_f64(mag * ang.cos()),
                RDouble::from_f64(mag * ang.sin()),
            ))
        }
        _ => Err(rt_err("unimplemented complex operation")),
    }
}

/// Returns the [`CoerceRank`] when `val` is a valid numeric/logical/null arithmetic operand.
///
/// # Arguments
/// * `val` - Operand [`RVal`].
///
/// # Returns
/// `Some(CoerceRank)` for `NULL`, `logical`, `integer`, `double`, `complex`, and `CompactSeq`.
fn numeric_rank(val: &RVal) -> Option<CoerceRank> {
    match val {
        RVal::Null => Some(CoerceRank::Null),
        RVal::CompactSeq(_, crate::value::CompactSeqMode::Integer, _) => Some(CoerceRank::Integer),
        RVal::CompactSeq(_, crate::value::CompactSeqMode::Double, _) => Some(CoerceRank::Double),
        RVal::Atomic(vb) => match &vb.storage {
            AtomicStorage::Logical(_) => Some(CoerceRank::Logical),
            AtomicStorage::Integer(_) => Some(CoerceRank::Integer),
            AtomicStorage::Double(_) => Some(CoerceRank::Double),
            AtomicStorage::Complex(_) => Some(CoerceRank::Complex),
            AtomicStorage::Raw(_) | AtomicStorage::Character(_) => None,
        },
        RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_) => None,
    }
}

/// Returns `Some(&[RDouble])` when `val` is a non-empty, attribute-free `Double` atomic vector.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// Borrowed non-empty [`RDouble`] slice when eligible.
fn unattributed_dbl_slice(val: &RVal) -> Option<&[RDouble]> {
    let RVal::Atomic(vb) = val else {
        return None;
    };
    if !vb.attrs.is_completely_empty() {
        return None;
    }
    let AtomicStorage::Double(s) = &vb.storage else {
        return None;
    };
    (!s.is_empty()).then_some(s.as_slice())
}

/// Returns `Some(&mut Vec<RDouble>)` when `val` is a uniquely owned (`Rc::strong_count == 1`),
/// non-empty, attribute-free `Double` atomic vector.
///
/// # Arguments
/// * `val` - Mutable [`RVal`].
///
/// # Returns
/// Mutable `Vec<RDouble>` reference when in-place reuse is safe.
#[must_use]
pub fn unique_unattributed_dbl_mut(val: &mut RVal) -> Option<&mut Vec<RDouble>> {
    let RVal::Atomic(rc) = val else {
        return None;
    };
    let vb = Rc::get_mut(rc)?;
    if !vb.attrs.is_completely_empty() {
        return None;
    }
    let AtomicStorage::Double(v) = &mut vb.storage else {
        return None;
    };
    (!v.is_empty()).then_some(v)
}

/// Returns `Some(&[RInteger])` when `val` is a non-empty, attribute-free `Integer` atomic vector.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// Borrowed non-empty [`RInteger`] slice when eligible.
fn unattributed_int_slice(val: &RVal) -> Option<&[RInteger]> {
    let RVal::Atomic(vb) = val else {
        return None;
    };
    if !vb.attrs.is_completely_empty() {
        return None;
    }
    let AtomicStorage::Integer(s) = &vb.storage else {
        return None;
    };
    (!s.is_empty()).then_some(s.as_slice())
}

/// Returns `Some(&mut Vec<RInteger>)` when `val` is a uniquely owned (`Rc::strong_count == 1`),
/// non-empty, attribute-free `Integer` atomic vector.
///
/// # Arguments
/// * `val` - Mutable [`RVal`].
///
/// # Returns
/// Mutable `Vec<RInteger>` reference when in-place reuse is safe.
#[must_use]
pub fn unique_unattributed_int_mut(val: &mut RVal) -> Option<&mut Vec<RInteger>> {
    let RVal::Atomic(rc) = val else {
        return None;
    };
    let vb = Rc::get_mut(rc)?;
    if !vb.attrs.is_completely_empty() {
        return None;
    }
    let AtomicStorage::Integer(v) = &mut vb.storage else {
        return None;
    };
    (!v.is_empty()).then_some(v)
}

/// Evaluates a single-lane `RDouble` `+`, `-`, `*`, or `/` operation preserving `NA_real_` (`1954`) > `NaN`.
///
/// # Arguments
/// * `op` - One of `"+"`, `"-"`, `"*"`, or `"/"`.
/// * `a` - Left [`RDouble`].
/// * `b` - Right [`RDouble`].
///
/// # Returns
/// Resulting [`RDouble`].
#[inline]
fn apply_fast_f64_op(op: &str, a: RDouble, b: RDouble) -> RDouble {
    match op {
        "+" => a.r_add(b),
        "-" => a.r_sub(b),
        "*" => a.r_mul(b),
        _ => a.r_div(b),
    }
}

/// Evaluates a single-lane checked `RInteger` `+`, `-`, or `*` operation.
///
/// # Arguments
/// * `op` - One of `"+"`, `"-"`, or `"*"`.
/// * `a` - Left [`RInteger`].
/// * `b` - Right [`RInteger`].
///
/// # Returns
/// Pair of resulting [`RInteger`] and [`IntegerOverflow`] flag.
#[inline]
fn apply_fast_i32_op(op: &str, a: RInteger, b: RInteger) -> (RInteger, IntegerOverflow) {
    match op {
        "+" => a.checked_r_add(b),
        "-" => a.checked_r_sub(b),
        _ => a.checked_r_mul(b),
    }
}

/// Attempts zero-allocation in-place or single-pass unattributed `Double` arithmetic for `+`, `-`, `*`, `/`, and scalar `%%`.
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
    let (Some(lv_peek), Some(rv_peek)) =
        (unattributed_dbl_slice(&lhs), unattributed_dbl_slice(&rhs))
    else {
        return Err((lhs, rhs));
    };
    let (n1, n2) = (lv_peek.len(), rv_peek.len());

    if op == "%%" {
        if n1 != 1 || n2 != 1 {
            return Err((lhs, rhs));
        }
        let a = lv_peek.first().copied().unwrap_or(RDouble::NA);
        let b = rv_peek.first().copied().unwrap_or(RDouble::NA);
        let res = RDouble::from_raw_bits(rook_rt_f64_mod(a.to_bits(), b.to_bits()));
        if !a.is_na_or_nan() && !b.is_na_or_nan() && res.is_nan_not_na() {
            warns.push(NAN_PRODUCED_WARNING);
        }
        if let Some(lv_mut) = unique_unattributed_dbl_mut(&mut lhs) {
            let _ = lv_mut.first_mut().map(|slot| *slot = res);
            return Ok(lhs);
        }
        return Ok(RVal::scalar_dbl(res));
    }

    if !matches!(op, "+" | "-" | "*" | "/") || (n1 != n2 && n1 != 1 && n2 != 1) {
        return Err((lhs, rhs));
    }

    if (n1 == n2 || n2 == 1)
        && let Some(lv_mut) = unique_unattributed_dbl_mut(&mut lhs)
    {
        let rv = unattributed_dbl_slice(&rhs).unwrap_or_default();
        if n2 == 1 {
            let b0 = rv.first().copied().unwrap_or(RDouble::NA);
            for slot in lv_mut.iter_mut() {
                *slot = apply_fast_f64_op(op, *slot, b0);
            }
        } else {
            for (slot, &b) in lv_mut.iter_mut().zip(rv.iter()) {
                *slot = apply_fast_f64_op(op, *slot, b);
            }
        }
        return Ok(lhs);
    }

    if (n1 == n2 || n1 == 1)
        && let Some(rv_mut) = unique_unattributed_dbl_mut(&mut rhs)
    {
        let lv = unattributed_dbl_slice(&lhs).unwrap_or_default();
        if n1 == 1 {
            let a0 = lv.first().copied().unwrap_or(RDouble::NA);
            for slot in rv_mut.iter_mut() {
                *slot = apply_fast_f64_op(op, a0, *slot);
            }
        } else {
            for (&a, slot) in lv.iter().zip(rv_mut.iter_mut()) {
                *slot = apply_fast_f64_op(op, a, *slot);
            }
        }
        return Ok(rhs);
    }

    let lv = unattributed_dbl_slice(&lhs).unwrap_or_default();
    let rv = unattributed_dbl_slice(&rhs).unwrap_or_default();
    let out_len = n1.max(n2);
    let mut out = Vec::with_capacity(out_len);
    for idx in 0..out_len {
        let a = lv
            .get(if n1 == 1 { 0 } else { idx })
            .copied()
            .unwrap_or(RDouble::NA);
        let b = rv
            .get(if n2 == 1 { 0 } else { idx })
            .copied()
            .unwrap_or(RDouble::NA);
        out.push(apply_fast_f64_op(op, a, b));
    }
    Ok(RVal::dbl_vec(out))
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
    let (Some(lv_peek), Some(rv_peek)) =
        (unattributed_int_slice(&lhs), unattributed_int_slice(&rhs))
    else {
        return Err((lhs, rhs));
    };
    let (n1, n2) = (lv_peek.len(), rv_peek.len());
    if n1 != n2 && n1 != 1 && n2 != 1 {
        return Err((lhs, rhs));
    }

    if (n1 == n2 || n2 == 1)
        && let Some(lv_mut) = unique_unattributed_int_mut(&mut lhs)
    {
        let rv = unattributed_int_slice(&rhs).unwrap_or_default();
        let mut overflowed = false;
        for (idx, slot) in lv_mut.iter_mut().enumerate() {
            let b = rv
                .get(if n2 == 1 { 0 } else { idx })
                .copied()
                .unwrap_or(RInteger::NA);
            let (res, ov) = apply_fast_i32_op(op, *slot, b);
            if ov == IntegerOverflow::OverflowToNa {
                overflowed = true;
            }
            *slot = res;
        }
        if overflowed {
            warns.push(INT_OVERFLOW_WARNING);
        }
        return Ok(lhs);
    }

    if (n1 == n2 || n1 == 1)
        && let Some(rv_mut) = unique_unattributed_int_mut(&mut rhs)
    {
        let lv = unattributed_int_slice(&lhs).unwrap_or_default();
        let mut overflowed = false;
        for (idx, slot) in rv_mut.iter_mut().enumerate() {
            let a = lv
                .get(if n1 == 1 { 0 } else { idx })
                .copied()
                .unwrap_or(RInteger::NA);
            let (res, ov) = apply_fast_i32_op(op, a, *slot);
            if ov == IntegerOverflow::OverflowToNa {
                overflowed = true;
            }
            *slot = res;
        }
        if overflowed {
            warns.push(INT_OVERFLOW_WARNING);
        }
        return Ok(rhs);
    }

    Err((lhs, rhs))
}

/// Evaluates vectorized binary arithmetic consuming owned `lhs` and `rhs` so uniquely owned
/// (`Rc::strong_count == 1`) unattributed `Double` / `Integer` buffers are reused **in place**.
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

/// Evaluates fused multiply-add (`a * b + c`) in a single pass using `f64::mul_add` and in-place
/// `Rc::get_mut` buffer reuse whenever `a`, `b`, and `c` are unattributed `no_na` `Double` vectors/scalars.
///
/// Falls back transparently to `(a * b) + c` via [`eval_binary_arith_owned`] when any operand has
/// attributes, non-`Double` storage, unequal recycling lengths, or `NA`/`NaN` values.
///
/// # Arguments
/// * `a` - First multiplicative [`RVal`].
/// * `b` - Second multiplicative [`RVal`].
/// * `c` - Additive [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Resulting [`RVal`].
///
/// # Errors
/// Propagates non-numeric or non-conformable errors from [`eval_binary_arith_owned`].
pub fn eval_fma_owned(
    mut a: RVal,
    mut b: RVal,
    mut c: RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let eligible_dims = match (
        unattributed_dbl_slice(&a),
        unattributed_dbl_slice(&b),
        unattributed_dbl_slice(&c),
    ) {
        (Some(sa), Some(sb), Some(sc))
            if !sa.iter().any(|d| d.is_na_or_nan())
                && !sb.iter().any(|d| d.is_na_or_nan())
                && !sc.iter().any(|d| d.is_na_or_nan()) =>
        {
            let out_len = sa.len().max(sb.len()).max(sc.len());
            let compat = (sa.len() == out_len || sa.len() == 1)
                && (sb.len() == out_len || sb.len() == 1)
                && (sc.len() == out_len || sc.len() == 1);
            compat.then_some((sa.len(), sb.len(), sc.len(), out_len))
        }
        _ => None,
    };

    if let Some((la, lb, lc, out_len)) = eligible_dims {
        if la == out_len
            && let Some(sa_mut) = unique_unattributed_dbl_mut(&mut a)
        {
            let sb = unattributed_dbl_slice(&b).unwrap_or_default();
            let sc = unattributed_dbl_slice(&c).unwrap_or_default();
            for (idx, slot) in sa_mut.iter_mut().enumerate() {
                let vb = sb
                    .get(if lb == 1 { 0 } else { idx })
                    .map_or(0.0, |d| d.to_f64());
                let vc = sc
                    .get(if lc == 1 { 0 } else { idx })
                    .map_or(0.0, |d| d.to_f64());
                *slot = RDouble::from_f64(slot.to_f64().mul_add(vb, vc));
            }
            return Ok(a);
        }

        if lb == out_len
            && let Some(sb_mut) = unique_unattributed_dbl_mut(&mut b)
        {
            let sa = unattributed_dbl_slice(&a).unwrap_or_default();
            let sc = unattributed_dbl_slice(&c).unwrap_or_default();
            for (idx, slot) in sb_mut.iter_mut().enumerate() {
                let va = sa
                    .get(if la == 1 { 0 } else { idx })
                    .map_or(0.0, |d| d.to_f64());
                let vc = sc
                    .get(if lc == 1 { 0 } else { idx })
                    .map_or(0.0, |d| d.to_f64());
                *slot = RDouble::from_f64(va.mul_add(slot.to_f64(), vc));
            }
            return Ok(b);
        }

        if lc == out_len
            && let Some(sc_mut) = unique_unattributed_dbl_mut(&mut c)
        {
            let sa = unattributed_dbl_slice(&a).unwrap_or_default();
            let sb = unattributed_dbl_slice(&b).unwrap_or_default();
            for (idx, slot) in sc_mut.iter_mut().enumerate() {
                let va = sa
                    .get(if la == 1 { 0 } else { idx })
                    .map_or(0.0, |d| d.to_f64());
                let vb = sb
                    .get(if lb == 1 { 0 } else { idx })
                    .map_or(0.0, |d| d.to_f64());
                *slot = RDouble::from_f64(va.mul_add(vb, slot.to_f64()));
            }
            return Ok(c);
        }

        let sa = unattributed_dbl_slice(&a).unwrap_or_default();
        let sb = unattributed_dbl_slice(&b).unwrap_or_default();
        let sc = unattributed_dbl_slice(&c).unwrap_or_default();
        let mut out = Vec::with_capacity(out_len);
        for idx in 0..out_len {
            let va = sa
                .get(if la == 1 { 0 } else { idx })
                .map_or(0.0, |d| d.to_f64());
            let vb = sb
                .get(if lb == 1 { 0 } else { idx })
                .map_or(0.0, |d| d.to_f64());
            let vc = sc
                .get(if lc == 1 { 0 } else { idx })
                .map_or(0.0, |d| d.to_f64());
            out.push(RDouble::from_f64(va.mul_add(vb, vc)));
        }
        return Ok(RVal::dbl_vec(out));
    }

    let prod = eval_binary_arith_owned("*", a, b, warns)?;
    eval_binary_arith_owned("+", prod, c, warns)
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
#[allow(clippy::too_many_lines)]
pub fn eval_binary_arith(
    op: &str,
    lhs: &RVal,
    rhs: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let (Some(r_l), Some(r_r)) = (numeric_rank(lhs), numeric_rank(rhs)) else {
        return Err(rt_err("non-numeric argument to binary operator"));
    };
    let max_rank = r_l.max(r_r);
    let n1 = usize::try_from(lhs.r_len_u64()).unwrap_or(0);
    let n2 = usize::try_from(rhs.r_len_u64()).unwrap_or(0);
    let out_len = recycle_binary_len(n1, n2, warns);
    let attrs = propagate_binary_attrs(lhs, rhs, out_len)?;

    if max_rank == CoerceRank::Complex {
        let lv = to_cplx_vec(lhs, warns)?;
        let rv = to_cplx_vec(rhs, warns)?;
        let mut out = Vec::with_capacity(out_len);
        for idx in 0..out_len {
            let a = lv
                .get(idx.checked_rem(n1).unwrap_or(0))
                .copied()
                .unwrap_or(RComplex::NA);
            let b = rv
                .get(idx.checked_rem(n2).unwrap_or(0))
                .copied()
                .unwrap_or(RComplex::NA);
            out.push(eval_complex_op(op, a, b)?);
        }
        return Ok(RVal::Atomic(Rc::new(VecBox {
            storage: AtomicStorage::Complex(out),
            attrs,
        })));
    }

    let force_double =
        matches!(op, "/" | "^") || max_rank == CoerceRank::Double || max_rank == CoerceRank::Null;
    if !force_double {
        let lv = to_int_vec(lhs, warns)?;
        let rv = to_int_vec(rhs, warns)?;
        let mut overflowed = false;
        let mut out = Vec::with_capacity(out_len);
        for idx in 0..out_len {
            let a = lv
                .get(idx.checked_rem(n1).unwrap_or(0))
                .copied()
                .unwrap_or(RInteger::NA);
            let b = rv
                .get(idx.checked_rem(n2).unwrap_or(0))
                .copied()
                .unwrap_or(RInteger::NA);
            let (res, ov) = match op {
                "+" => a.checked_r_add(b),
                "-" => a.checked_r_sub(b),
                "*" => a.checked_r_mul(b),
                "%/%" => (a.r_div_floor(b), IntegerOverflow::Exact),
                _ => (a.r_mod_floor(b), IntegerOverflow::Exact),
            };
            if ov == IntegerOverflow::OverflowToNa {
                overflowed = true;
            }
            out.push(res);
        }
        if overflowed {
            warns.push(INT_OVERFLOW_WARNING);
        }
        return Ok(RVal::Atomic(Rc::new(VecBox {
            storage: AtomicStorage::Integer(out),
            attrs,
        })));
    }

    let lv = to_dbl_vec(lhs, warns)?;
    let rv = to_dbl_vec(rhs, warns)?;
    let mut nan_warn = false;
    let mut out = Vec::with_capacity(out_len);
    for idx in 0..out_len {
        let a = lv
            .get(idx.checked_rem(n1).unwrap_or(0))
            .copied()
            .unwrap_or(RDouble::NA);
        let b = rv
            .get(idx.checked_rem(n2).unwrap_or(0))
            .copied()
            .unwrap_or(RDouble::NA);
        let bits = match op {
            "+" => rook_rt_f64_add(a.to_bits(), b.to_bits()),
            "-" => rook_rt_f64_sub(a.to_bits(), b.to_bits()),
            "*" => rook_rt_f64_mul(a.to_bits(), b.to_bits()),
            "/" => rook_rt_f64_div(a.to_bits(), b.to_bits()),
            "^" => rook_rt_f64_pow(a.to_bits(), b.to_bits()),
            "%/%" => rook_rt_f64_idiv(a.to_bits(), b.to_bits()),
            _ => rook_rt_f64_mod(a.to_bits(), b.to_bits()),
        };
        let res = RDouble::from_raw_bits(bits);
        if matches!(op, "^" | "%%") && !a.is_na_or_nan() && !b.is_na_or_nan() && res.is_nan_not_na()
        {
            nan_warn = true;
        }
        out.push(res);
    }
    if nan_warn {
        warns.push(NAN_PRODUCED_WARNING);
    }
    Ok(RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(out),
        attrs,
    })))
}

/// Evaluates unary `+x`, `-x`, or `!x`.
///
/// # Arguments
/// * `op` - Unary operator (`"+"`, `"-"`, or `"!"`).
/// * `arg` - Operand [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Resulting [`RVal`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on invalid operand types.
pub fn eval_unary_op(op: &str, arg: &RVal, warns: &mut Vec<&'static str>) -> RookResult<RVal> {
    let attrs = arg.attrs().cloned().unwrap_or_default();
    if op == "!" {
        if let RVal::Atomic(vb) = arg
            && let AtomicStorage::Raw(v) = &vb.storage
        {
            let inv = v.iter().map(|&b| !b).collect();
            return Ok(RVal::Atomic(Rc::new(VecBox {
                storage: AtomicStorage::Raw(inv),
                attrs,
            })));
        }
        if numeric_rank(arg).is_none() {
            return Err(rt_err("invalid argument type"));
        }
        let lgls = to_lgl_vec(arg)?;
        let inv = lgls.into_iter().map(RLogical::kleene_not).collect();
        return Ok(RVal::Atomic(Rc::new(VecBox {
            storage: AtomicStorage::Logical(inv),
            attrs: RAttrs {
                class: None,
                ..attrs
            },
        })));
    }
    let negate = op == "-";
    match numeric_rank(arg) {
        Some(CoerceRank::Logical | CoerceRank::Integer) => {
            let ints = to_int_vec(arg, warns)?;
            let mapped = if negate {
                ints.into_iter().map(RInteger::r_neg).collect()
            } else {
                ints
            };
            Ok(RVal::Atomic(Rc::new(VecBox {
                storage: AtomicStorage::Integer(mapped),
                attrs,
            })))
        }
        Some(CoerceRank::Double) => {
            let dbls = to_dbl_vec(arg, warns).unwrap_or_default();
            let mapped = if negate {
                dbls.into_iter()
                    .map(|d| {
                        if d.is_na_or_nan() {
                            d
                        } else {
                            RDouble::from_f64(-d.to_f64())
                        }
                    })
                    .collect()
            } else {
                dbls
            };
            Ok(RVal::Atomic(Rc::new(VecBox {
                storage: AtomicStorage::Double(mapped),
                attrs,
            })))
        }
        Some(CoerceRank::Complex) => {
            let cplx = to_cplx_vec(arg, warns).unwrap_or_default();
            let mapped = if negate {
                cplx.into_iter()
                    .map(|z| {
                        if z.is_na() {
                            RComplex::NA
                        } else {
                            RComplex::new(
                                RDouble::from_f64(-z.re.to_f64()),
                                RDouble::from_f64(-z.im.to_f64()),
                            )
                        }
                    })
                    .collect()
            } else {
                cplx
            };
            Ok(RVal::Atomic(Rc::new(VecBox {
                storage: AtomicStorage::Complex(mapped),
                attrs,
            })))
        }
        Some(
            CoerceRank::Null
            | CoerceRank::Raw
            | CoerceRank::Character
            | CoerceRank::List
            | CoerceRank::Expression,
        )
        | None => Err(rt_err("invalid argument to unary operator")),
    }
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
#[allow(clippy::too_many_lines)]
pub fn eval_relational(
    op: &str,
    lhs: &RVal,
    rhs: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let r_l = rank_of(lhs)?;
    let r_r = rank_of(rhs)?;
    if r_l >= CoerceRank::List || r_r >= CoerceRank::List {
        return Err(rt_err("comparison of these types is not implemented"));
    }
    let n1 = usize::try_from(lhs.r_len_u64()).unwrap_or(0);
    let n2 = usize::try_from(rhs.r_len_u64()).unwrap_or(0);
    if n1 == 0 || n2 == 0 {
        return Ok(RVal::lgl_vec(Vec::new()));
    }
    let out_len = recycle_binary_len(n1, n2, warns);
    let mut attrs = propagate_binary_attrs(lhs, rhs, out_len)?;
    attrs.class = None;
    let max_rank = r_l.max(r_r);

    let cmp_ord = |ord: core::cmp::Ordering| -> RLogical {
        let b = match op {
            "<" => ord.is_lt(),
            "<=" => ord.is_le(),
            ">" => ord.is_gt(),
            ">=" => ord.is_ge(),
            "==" => ord.is_eq(),
            _ => ord.is_ne(),
        };
        RLogical::from_bool(b)
    };

    let out = match max_rank {
        CoerceRank::Character => {
            let lv = to_chr_vec(lhs)?;
            let rv = to_chr_vec(rhs)?;
            (0..out_len)
                .map(|i| {
                    let a = lv
                        .get(i.checked_rem(n1).unwrap_or(0))
                        .and_then(Option::as_deref);
                    let b = rv
                        .get(i.checked_rem(n2).unwrap_or(0))
                        .and_then(Option::as_deref);
                    match (a, b) {
                        (Some(sa), Some(sb)) => cmp_ord(sa.cmp(sb)),
                        _ => RLogical::Na,
                    }
                })
                .collect()
        }
        CoerceRank::Complex => {
            if !matches!(op, "==" | "!=") {
                return Err(rt_err("invalid comparison with complex values"));
            }
            let lv = to_cplx_vec(lhs, warns)?;
            let rv = to_cplx_vec(rhs, warns)?;
            (0..out_len)
                .map(|i| {
                    let a = lv
                        .get(i.checked_rem(n1).unwrap_or(0))
                        .copied()
                        .unwrap_or(RComplex::NA);
                    let b = rv
                        .get(i.checked_rem(n2).unwrap_or(0))
                        .copied()
                        .unwrap_or(RComplex::NA);
                    if a.is_na() || b.is_na() {
                        RLogical::Na
                    } else {
                        let eq = (a.re.to_f64() - b.re.to_f64()).abs() == 0.0
                            && (a.im.to_f64() - b.im.to_f64()).abs() == 0.0;
                        RLogical::from_bool(if op == "==" { eq } else { !eq })
                    }
                })
                .collect()
        }
        CoerceRank::Logical | CoerceRank::Integer => {
            let lv = to_int_vec(lhs, warns)?;
            let rv = to_int_vec(rhs, warns)?;
            (0..out_len)
                .map(|i| {
                    let a = lv
                        .get(i.checked_rem(n1).unwrap_or(0))
                        .and_then(|x| x.to_finite_i32());
                    let b = rv
                        .get(i.checked_rem(n2).unwrap_or(0))
                        .and_then(|x| x.to_finite_i32());
                    match (a, b) {
                        (Some(ia), Some(ib)) => cmp_ord(ia.cmp(&ib)),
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
            let lv = to_dbl_vec(lhs, warns)?;
            let rv = to_dbl_vec(rhs, warns)?;
            (0..out_len)
                .map(|i| {
                    let a = lv
                        .get(i.checked_rem(n1).unwrap_or(0))
                        .copied()
                        .unwrap_or(RDouble::NA);
                    let b = rv
                        .get(i.checked_rem(n2).unwrap_or(0))
                        .copied()
                        .unwrap_or(RDouble::NA);
                    if a.is_na_or_nan() || b.is_na_or_nan() {
                        RLogical::Na
                    } else {
                        a.to_f64()
                            .partial_cmp(&b.to_f64())
                            .map_or(RLogical::Na, cmp_ord)
                    }
                })
                .collect()
        }
    };

    Ok(RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Logical(out),
        attrs,
    })))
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
    let mut attrs = propagate_binary_attrs(lhs, rhs, out_len)?;
    attrs.class = None;

    if let (RVal::Atomic(lvb), RVal::Atomic(rvb)) = (lhs, rhs)
        && let (AtomicStorage::Raw(lv), AtomicStorage::Raw(rv)) = (&lvb.storage, &rvb.storage)
    {
        let out = (0..out_len)
            .map(|i| {
                let a = lv.get(i.checked_rem(n1).unwrap_or(0)).copied().unwrap_or(0);
                let b = rv.get(i.checked_rem(n2).unwrap_or(0)).copied().unwrap_or(0);
                match op {
                    "&" => a & b,
                    "|" => a | b,
                    _ => a ^ b,
                }
            })
            .collect();
        return Ok(RVal::Atomic(Rc::new(VecBox {
            storage: AtomicStorage::Raw(out),
            attrs,
        })));
    }

    let lv = to_lgl_vec(lhs)?;
    let rv = to_lgl_vec(rhs)?;
    let out = (0..out_len)
        .map(|i| {
            let a = lv
                .get(i.checked_rem(n1).unwrap_or(0))
                .copied()
                .unwrap_or(RLogical::Na);
            let b = rv
                .get(i.checked_rem(n2).unwrap_or(0))
                .copied()
                .unwrap_or(RLogical::Na);
            match op {
                "&" => a.kleene_and(b),
                "|" => a.kleene_or(b),
                _ => a.kleene_xor(b),
            }
        })
        .collect();
    Ok(RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Logical(out),
        attrs,
    })))
}

/// Rounds `x` to `digits` decimal places using IEC 60559 round-half-to-even (`round_ties_even`).
///
/// # Arguments
/// * `x` - Finite `f64` value.
/// * `digits` - Decimal places (`0` for integer rounding, negative for powers of 10).
///
/// # Returns
/// Rounded `f64`.
#[must_use]
pub fn round_half_even(x: f64, digits: i32) -> f64 {
    if !x.is_finite() || x == 0.0 {
        return x;
    }
    if digits == 0 {
        return x.round_ties_even();
    }
    let scale = 10.0_f64.powi(digits);
    if !scale.is_finite() || scale == 0.0 {
        return if digits > 0 { x } else { 0.0 };
    }
    (x * scale).round_ties_even() / scale
}

/// Rounds `x` to `digits` significant figures using IEC 60559 round-half-to-even (`signif`).
///
/// # Arguments
/// * `x` - Finite `f64` value.
/// * `digits` - Significant digit count (`clamped >= 1`).
///
/// # Returns
/// Rounded `f64`.
#[must_use]
pub fn signif_half_even(x: f64, digits: i32) -> f64 {
    if !x.is_finite() || x == 0.0 {
        return x;
    }
    let sig = digits.max(1);
    let sci = format!("{:.14e}", x.abs());
    let exp: i32 = sci
        .split_once('e')
        .and_then(|(_, e)| e.parse().ok())
        .unwrap_or(0);
    let dec = sig.saturating_sub(1).saturating_sub(exp);
    round_half_even(x, dec)
}

/// Evaluates unary mathematical and complex intrinsics (`sqrt`, `log`, `exp`, `sin`, `cos`, `abs`,
/// `floor`, `ceiling`, `trunc`, `Re`, `Im`, `Mod`, `Arg`, `Conj`, `sign`).
///
/// # Arguments
/// * `func` - Builtin function name.
/// * `arg` - Input [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Resulting [`RVal`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on non-numeric arguments (e.g. `abs(t)` on closure!).
#[allow(clippy::too_many_lines)]
pub fn eval_math_unary(func: &str, arg: &RVal, warns: &mut Vec<&'static str>) -> RookResult<RVal> {
    let Some(arg_rank) = numeric_rank(arg).filter(|&r| r != CoerceRank::Null) else {
        return Err(rt_err("non-numeric argument to mathematical function"));
    };
    let attrs = arg.attrs().cloned().unwrap_or_default();

    if matches!(func, "Re" | "Im" | "Mod" | "Arg" | "Conj") {
        let zs = to_cplx_vec(arg, warns)?;
        if func == "Conj" {
            let out = zs
                .into_iter()
                .map(|z| {
                    if z.is_na() {
                        RComplex::NA
                    } else {
                        RComplex::new(z.re, RDouble::from_f64(-z.im.to_f64()))
                    }
                })
                .collect();
            return Ok(RVal::Atomic(Rc::new(VecBox {
                storage: AtomicStorage::Complex(out),
                attrs,
            })));
        }
        let out = zs
            .into_iter()
            .map(|z| {
                if z.is_na() {
                    RDouble::NA
                } else {
                    let r = z.re.to_f64();
                    let im = if z.im.to_f64() == 0.0 {
                        0.0
                    } else {
                        z.im.to_f64()
                    };
                    match func {
                        "Re" => z.re,
                        "Im" => z.im,
                        "Mod" => RDouble::from_f64(r.hypot(im)),
                        _ => RDouble::from_f64(im.atan2(r)),
                    }
                }
            })
            .collect();
        return Ok(RVal::Atomic(Rc::new(VecBox {
            storage: AtomicStorage::Double(out),
            attrs,
        })));
    }

    if let RVal::Atomic(vb) = arg
        && let AtomicStorage::Complex(zs) = &vb.storage
    {
        if func == "abs" {
            let out = zs
                .iter()
                .map(|z| {
                    if z.is_na() {
                        RDouble::NA
                    } else {
                        RDouble::from_f64(z.re.to_f64().hypot(z.im.to_f64()))
                    }
                })
                .collect();
            return Ok(RVal::Atomic(Rc::new(VecBox {
                storage: AtomicStorage::Double(out),
                attrs,
            })));
        }
        let out = zs
            .iter()
            .map(|z| {
                if z.is_na() {
                    return RComplex::NA;
                }
                let re = z.re.to_f64();
                let im = if z.im.to_f64() == 0.0 {
                    0.0
                } else {
                    z.im.to_f64()
                };
                let r = re.hypot(im);
                let theta = im.atan2(re);
                match func {
                    "sqrt" => {
                        let sr = r.sqrt();
                        let half = theta * 0.5;
                        RComplex::new(
                            RDouble::from_f64(sr * half.cos()),
                            RDouble::from_f64(sr * half.sin()),
                        )
                    }
                    "log" => RComplex::new(RDouble::from_f64(r.ln()), RDouble::from_f64(theta)),
                    _ => {
                        let er = re.exp();
                        RComplex::new(
                            RDouble::from_f64(er * im.cos()),
                            RDouble::from_f64(er * im.sin()),
                        )
                    }
                }
            })
            .collect();
        return Ok(RVal::Atomic(Rc::new(VecBox {
            storage: AtomicStorage::Complex(out),
            attrs,
        })));
    }

    if func == "abs" && matches!(arg_rank, CoerceRank::Integer | CoerceRank::Logical) {
        let ints = to_int_vec(arg, warns)?;
        let out = ints
            .into_iter()
            .map(|i| {
                i.to_finite_i32()
                    .and_then(|n| RInteger::from_finite_i32(n.abs()))
                    .unwrap_or(RInteger::NA)
            })
            .collect();
        return Ok(RVal::Atomic(Rc::new(VecBox {
            storage: AtomicStorage::Integer(out),
            attrs,
        })));
    }

    let dbls = to_dbl_vec(arg, warns)?;
    let mut nan_warn = false;
    let out = dbls
        .into_iter()
        .map(|d| {
            if d.is_na_real() {
                return RDouble::NA;
            }
            if d.is_nan_not_na() {
                return RDouble::NAN;
            }
            let x = d.to_f64();
            let y = match func {
                "sqrt" => x.sqrt(),
                "abs" => x.abs(),
                "sign" => {
                    if x > 0.0 {
                        1.0
                    } else if x < 0.0 {
                        -1.0
                    } else {
                        0.0
                    }
                }
                "sin" => x.sin(),
                "cos" => x.cos(),
                "tan" => x.tan(),
                "asin" => x.asin(),
                "acos" => x.acos(),
                "atan" => x.atan(),
                "exp" => x.exp(),
                "expm1" => x.exp_m1(),
                "log" => x.ln(),
                "log1p" => x.ln_1p(),
                "log2" => x.log2(),
                "log10" => x.log10(),
                "floor" => x.floor(),
                "ceiling" => x.ceil(),
                _ => x.trunc(),
            };
            if y.is_nan() {
                nan_warn = true;
                RDouble::NAN
            } else {
                RDouble::from_f64(y)
            }
        })
        .collect();
    if nan_warn {
        warns.push(NAN_PRODUCED_WARNING);
    }
    Ok(RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(out),
        attrs,
    })))
}

/// Evaluates `sum(...)` with `O(1)` compact-range fast paths and `i64 -> f64` overflow promotion.
///
/// # Arguments
/// * `args` - Arguments to sum.
/// * `na_rm` - Whether to ignore missing values.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Scalar `integer` or `double` sum.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on non-numeric arguments.
pub fn eval_sum(args: &[RVal], na_rm: bool, warns: &mut Vec<&'static str>) -> RookResult<RVal> {
    let mut any_double = false;
    for a in args {
        let Some(r) = numeric_rank(a) else {
            return Err(rt_err("invalid 'type' of argument"));
        };
        if r >= CoerceRank::Double {
            any_double = true;
        }
    }
    if !any_double {
        let mut total: i128 = 0;
        for a in args {
            if let RVal::CompactSeq(seq, ..) = a {
                let first = i128::from(seq.start);
                let last = first.saturating_add(
                    i128::from(seq.step).saturating_mul(i128::from(seq.len.saturating_sub(1))),
                );
                let s = first
                    .saturating_add(last)
                    .saturating_mul(i128::from(seq.len))
                    / 2;
                total = total.saturating_add(s);
            } else {
                for i in to_int_vec(a, warns).unwrap_or_default() {
                    if let Some(n) = i.to_finite_i32() {
                        total = total.saturating_add(i128::from(n));
                    } else if !na_rm {
                        return Ok(RVal::scalar_int(RInteger::NA));
                    }
                }
            }
        }
        if let Ok(i32_v) = i32::try_from(total)
            && let Some(ri) = RInteger::from_finite_i32(i32_v)
        {
            return Ok(RVal::scalar_int(ri));
        }
        let as_f = total.to_string().parse::<f64>().unwrap_or(f64::INFINITY);
        return Ok(RVal::scalar_dbl(RDouble::from_f64(as_f)));
    }

    let mut acc = RDouble::ZERO;
    for a in args {
        if let RVal::CompactSeq(seq, ..) = a {
            let s = seq.sum_f64();
            acc = RDouble::from_raw_bits(rook_rt_f64_add(acc.to_bits(), s.to_bits()));
        } else {
            for d in to_dbl_vec(a, warns).unwrap_or_default() {
                if d.is_na_or_nan() {
                    if !na_rm {
                        return Ok(RVal::scalar_dbl(d));
                    }
                } else {
                    acc = RDouble::from_raw_bits(rook_rt_f64_add(acc.to_bits(), d.to_bits()));
                }
            }
        }
    }
    Ok(RVal::scalar_dbl(acc))
}

/// Computes the `O(1)` minimum or maximum endpoint of a non-empty [`rook_rt::CompactSeqDesc`].
///
/// # Arguments
/// * `seq` - Non-empty compact arithmetic sequence descriptor.
/// * `is_max` - `true` for maximum, `false` for minimum.
///
/// # Returns
/// Signed 64-bit extremum value.
fn compact_seq_extremum_i64(seq: &rook_rt::CompactSeqDesc, is_max: bool) -> i64 {
    let first = seq.start;
    let last = i128::from(seq.start)
        .saturating_add(i128::from(seq.step).saturating_mul(i128::from(seq.len.saturating_sub(1))));
    let last_i64 = i64::try_from(last).unwrap_or(first);
    if is_max {
        first.max(last_i64)
    } else {
        first.min(last_i64)
    }
}

/// Evaluates `min(...)` or `max(...)` (`is_max = true`), supporting `O(1)` `CompactSeqDesc`.
///
/// # Arguments
/// * `args` - Input vectors.
/// * `is_max` - `true` for `max`, `false` for `min`.
/// * `na_rm` - Whether to skip `NA`/`NaN` values.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Scalar extremum (`Inf` / `-Inf` with warning when empty).
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on non-comparable arguments.
#[allow(clippy::too_many_lines)]
pub fn eval_min_max(
    args: &[RVal],
    is_max: bool,
    na_rm: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let mut top = CoerceRank::Null;
    for a in args {
        let r = rank_of(a)?;
        if r >= CoerceRank::Complex && r != CoerceRank::Character {
            return Err(rt_err("invalid 'type' of argument"));
        }
        top = top.max(r);
    }

    if top == CoerceRank::Character {
        let mut best: Option<String> = None;
        for a in args {
            for ch in to_chr_vec(a)? {
                if let Some(s) = ch {
                    best = Some(match best {
                        None => s,
                        Some(cur) => {
                            if (is_max && s > cur) || (!is_max && s < cur) {
                                s
                            } else {
                                cur
                            }
                        }
                    });
                } else if !na_rm {
                    return Ok(RVal::scalar_chr(None));
                }
            }
        }
        return Ok(RVal::scalar_chr(best));
    }

    if matches!(top, CoerceRank::Logical | CoerceRank::Integer) {
        let mut best: Option<i64> = None;
        for a in args {
            if let RVal::CompactSeq(seq, ..) = a {
                let cand = compact_seq_extremum_i64(seq, is_max);
                best = Some(best.map_or(
                    cand,
                    |cur| if is_max { cur.max(cand) } else { cur.min(cand) },
                ));
            } else {
                for i in to_int_vec(a, warns).unwrap_or_default() {
                    if let Some(n) = i.to_finite_i32() {
                        let ni = i64::from(n);
                        best = Some(
                            best.map_or(ni, |cur| if is_max { cur.max(ni) } else { cur.min(ni) }),
                        );
                    } else if !na_rm {
                        return Ok(RVal::scalar_int(RInteger::NA));
                    }
                }
            }
        }
        if let Some(v) = best {
            if let Ok(i32_v) = i32::try_from(v)
                && let Some(ri) = RInteger::from_finite_i32(i32_v)
            {
                return Ok(RVal::scalar_int(ri));
            }
            return Ok(RVal::scalar_dbl(RDouble::from_f64(
                v.to_string().parse::<f64>().unwrap_or(0.0),
            )));
        }
    } else {
        let mut best: Option<RDouble> = None;
        for a in args {
            if let RVal::CompactSeq(seq, ..) = a {
                let bound = compact_seq_extremum_i64(seq, is_max);
                let d = RDouble::from_f64(rook_rt::seq::i64_to_f64_approx(bound));
                best = Some(best.map_or(d, |cur| {
                    if (is_max && d.to_f64() > cur.to_f64())
                        || (!is_max && d.to_f64() < cur.to_f64())
                    {
                        d
                    } else {
                        cur
                    }
                }));
            } else {
                for d in to_dbl_vec(a, warns).unwrap_or_default() {
                    if d.is_na_or_nan() {
                        if !na_rm {
                            return Ok(RVal::scalar_dbl(d));
                        }
                    } else {
                        best = Some(best.map_or(d, |cur| {
                            if (is_max && d.to_f64() > cur.to_f64())
                                || (!is_max && d.to_f64() < cur.to_f64())
                            {
                                d
                            } else {
                                cur
                            }
                        }));
                    }
                }
            }
        }
        if let Some(v) = best {
            return Ok(RVal::scalar_dbl(v));
        }
    }

    if is_max {
        warns.push("no non-missing arguments to max; returning -Inf");
        Ok(RVal::scalar_dbl(RDouble::NEG_INF))
    } else {
        warns.push("no non-missing arguments to min; returning Inf");
        Ok(RVal::scalar_dbl(RDouble::POS_INF))
    }
}

/// Evaluates `cumsum`, `cumprod`, `cummin`, or `cummax` with sticky `NA` semantics.
///
/// # Arguments
/// * `op` - `"cumsum"`, `"cumprod"`, `"cummin"`, or `"cummax"`.
/// * `arg` - Input [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Cumulative scan [`RVal`].
///
/// # Errors
/// Propagates non-numeric coercion errors.
pub fn eval_cumulative(op: &str, arg: &RVal, warns: &mut Vec<&'static str>) -> RookResult<RVal> {
    let Some(arg_rank) = numeric_rank(arg) else {
        return Err(rt_err("non-numeric argument to mathematical function"));
    };
    let attrs = RAttrs {
        names: arg.attrs().and_then(|a| a.names.clone()),
        ..RAttrs::default()
    };
    if op != "cumprod" && matches!(arg_rank, CoerceRank::Logical | CoerceRank::Integer) {
        let ints = to_int_vec(arg, warns)?;
        let mut out = Vec::with_capacity(ints.len());
        let mut seen_na = false;
        let mut acc: i32 = 0;
        for (idx, item) in ints.into_iter().enumerate() {
            if seen_na || item.is_na() {
                seen_na = true;
                out.push(RInteger::NA);
                continue;
            }
            let v = item.to_finite_i32().unwrap_or(0);
            if idx == 0 {
                acc = v;
            } else {
                match op {
                    "cumsum" => {
                        let (sum_ri, ov) = RInteger::from_finite_i32(acc)
                            .unwrap_or(RInteger::NA)
                            .checked_r_add(item);
                        if ov == IntegerOverflow::OverflowToNa {
                            warns.push(INT_OVERFLOW_WARNING);
                            seen_na = true;
                            out.push(RInteger::NA);
                            continue;
                        }
                        acc = sum_ri.to_finite_i32().unwrap_or(0);
                    }
                    "cummin" => acc = acc.min(v),
                    _ => acc = acc.max(v),
                }
            }
            out.push(RInteger::from_finite_i32(acc).unwrap_or(RInteger::NA));
        }
        return Ok(RVal::Atomic(Rc::new(VecBox {
            storage: AtomicStorage::Integer(out),
            attrs,
        })));
    }

    let dbls = to_dbl_vec(arg, warns)?;
    let mut out = Vec::with_capacity(dbls.len());
    let mut sticky_na: Option<RDouble> = None;
    let mut acc: f64 = 0.0;
    for (idx, d) in dbls.into_iter().enumerate() {
        if let Some(na_d) = sticky_na {
            out.push(na_d);
            continue;
        }
        if d.is_na_or_nan() {
            sticky_na = Some(d);
            out.push(d);
            continue;
        }
        let v = d.to_f64();
        if idx == 0 {
            acc = v;
        } else {
            acc = match op {
                "cumsum" => acc + v,
                "cumprod" => acc * v,
                "cummin" => acc.min(v),
                _ => acc.max(v),
            };
        }
        out.push(RDouble::from_f64(acc));
    }
    Ok(RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(out),
        attrs,
    })))
}

/// Evaluates parallel `pmin(..., na.rm)` or `pmax(..., na.rm)` across recycled vectors.
///
/// # Arguments
/// * `args` - Input vectors.
/// * `is_max` - `true` for `pmax`, `false` for `pmin`.
/// * `na_rm` - Whether to skip `NA` when another operand at that lane is non-`NA`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Elementwise extremum vector.
///
/// # Errors
/// Propagates coercion errors.
pub fn eval_pmin_pmax(
    args: &[RVal],
    is_max: bool,
    na_rm: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    if args.is_empty() {
        return Ok(RVal::Null);
    }
    let mut max_rank = CoerceRank::Null;
    let mut max_len: usize = 0;
    let mut has_zero = false;
    for a in args {
        max_rank = max_rank.max(rank_of(a)?);
        let n = usize::try_from(a.r_len_u64()).unwrap_or(0);
        if n == 0 {
            has_zero = true;
        } else {
            max_len = max_len.max(n);
        }
    }
    if has_zero {
        return Ok(if max_rank >= CoerceRank::Character {
            RVal::chr_vec(Vec::new())
        } else if max_rank >= CoerceRank::Double {
            RVal::dbl_vec(Vec::new())
        } else {
            RVal::int_vec(Vec::new())
        });
    }

    if matches!(max_rank, CoerceRank::Logical | CoerceRank::Integer) {
        let cols: Vec<Vec<RInteger>> = args
            .iter()
            .map(|a| to_int_vec(a, warns))
            .collect::<RookResult<_>>()?;
        let mut out = Vec::with_capacity(max_len);
        for idx in 0..max_len {
            let mut lane: Option<i32> = None;
            let mut lane_na = false;
            for col in &cols {
                let item = col
                    .get(idx.checked_rem(col.len()).unwrap_or(0))
                    .copied()
                    .unwrap_or(RInteger::NA);
                if let Some(v) = item.to_finite_i32() {
                    lane = Some(lane.map_or(v, |c| if is_max { c.max(v) } else { c.min(v) }));
                } else if !na_rm {
                    lane_na = true;
                }
            }
            if lane_na {
                out.push(RInteger::NA);
            } else {
                out.push(
                    lane.and_then(RInteger::from_finite_i32)
                        .unwrap_or(RInteger::NA),
                );
            }
        }
        return Ok(RVal::int_vec(out));
    }

    let cols: Vec<Vec<RDouble>> = args
        .iter()
        .map(|a| to_dbl_vec(a, warns))
        .collect::<RookResult<_>>()?;
    let mut out = Vec::with_capacity(max_len);
    for idx in 0..max_len {
        let mut lane: Option<RDouble> = None;
        let mut lane_na: Option<RDouble> = None;
        for col in &cols {
            let item = col
                .get(idx.checked_rem(col.len()).unwrap_or(0))
                .copied()
                .unwrap_or(RDouble::NA);
            if item.is_na_or_nan() {
                if !na_rm && lane_na.is_none() {
                    lane_na = Some(item);
                }
            } else {
                lane = Some(lane.map_or(item, |c| {
                    if (is_max && item.to_f64() > c.to_f64())
                        || (!is_max && item.to_f64() < c.to_f64())
                    {
                        item
                    } else {
                        c
                    }
                }));
            }
        }
        if let Some(na_v) = lane_na {
            out.push(na_v);
        } else {
            out.push(lane.unwrap_or(RDouble::NA));
        }
    }
    Ok(RVal::dbl_vec(out))
}
