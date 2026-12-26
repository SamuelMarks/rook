// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unary `Math` intrinsics, rounding, and `Summary` reductions (`rook-eval-core::arith::math_reductions`).

use super::{
    TernaryF64Op, compact_seq_extremum_i64, eval_binary_arith_owned, eval_complex_analytic_unary,
    eval_complex_part_unary, eval_ternary_f64_owned, f64_to_rdouble_no_na_real, numeric_rank,
    recycled_copy, unattributed_dbl_slice, unique_unattributed_dbl_mut,
    unique_unattributed_dbl_mut_set_no_na,
};
use crate::coerce::{CoerceRank, rank_of, to_chr_vec, to_dbl_vec, to_int_vec};
use crate::value::{AtomicStorage, RAttrs, RVal, VecBox, rt_err};
use rook_core::{IntegerOverflow, RDouble, RInteger, fast_contract_fma_f64};
use rook_error::RookResult;
use rook_rt_core::kernels::{INT_OVERFLOW_WARNING, NAN_PRODUCED_WARNING, rook_rt_f64_add};
use rook_rt_core::seq::i64_to_f64_approx;
use rook_rt_stats::{
    acosh_fn, asinh_fn, atanh_fn, cosh_fn, cospi_fn, digamma_fn, erf_fn, erfc_fn, factorial_fn,
    gamma_fn, lfactorial_fn, lgamma_fn, sinh_fn, sinpi_fn, tanh_fn, tanpi_fn, trigamma_fn,
};
use std::rc::Rc;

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

/// Evaluates unary math intrinsics on owned `arg`, reusing single-owner `Double` buffers in place.
///
/// # Arguments
/// * `func` - Unary math builtin name (`"floor"`, `"ceiling"`, `"trunc"`, `"sqrt"`, `"abs"`, etc.).
/// * `arg` - Owned input [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Resulting [`RVal`].
///
/// # Errors
/// Propagates non-numeric errors from [`eval_math_unary`].
pub fn eval_math_unary_owned(
    func: &str,
    mut arg: RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    if !matches!(func, "Re" | "Im" | "Mod" | "Arg" | "Conj")
        && let Some(dv_mut) = unique_unattributed_dbl_mut(&mut arg)
    {
        let mut nan_warn = false;
        for slot in dv_mut.iter_mut() {
            let d = *slot;
            if !d.is_na_or_nan() {
                let y = eval_scalar_f64_math(func, d.to_f64());
                if y.is_nan() {
                    nan_warn = true;
                    *slot = RDouble::NAN;
                } else {
                    *slot = RDouble::from_f64(y);
                }
            } else if d.is_nan_not_na() {
                *slot = RDouble::NAN;
            }
        }
        if nan_warn {
            warns.push(NAN_PRODUCED_WARNING);
        }
        return Ok(arg);
    }
    eval_math_unary(func, &arg, warns)
}

/// Evaluates a single real `f64` math intrinsic (`sqrt`, `abs`, `sign`, `sin`..`trunc`, special math).
///
/// # Arguments
/// * `func` - Builtin math function name.
/// * `x` - Non-`NaN` `f64` input.
///
/// # Returns
/// Evaluated `f64` result.
#[inline]
fn eval_scalar_f64_math(func: &str, x: f64) -> f64 {
    match func {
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
        "cosh" => cosh_fn(x),
        "sinh" => sinh_fn(x),
        "tanh" => tanh_fn(x),
        "acosh" => acosh_fn(x),
        "asinh" => asinh_fn(x),
        "atanh" => atanh_fn(x),
        "cospi" => cospi_fn(x),
        "sinpi" => sinpi_fn(x),
        "tanpi" => tanpi_fn(x),
        "gamma" => gamma_fn(x),
        "lgamma" => lgamma_fn(x),
        "digamma" => digamma_fn(x),
        "trigamma" => trigamma_fn(x),
        "factorial" => factorial_fn(x),
        "lfactorial" => lfactorial_fn(x),
        "erf" => erf_fn(x),
        "erfc" => erfc_fn(x),
        "exp" => x.exp(),
        "expm1" => x.exp_m1(),
        "log" => x.ln(),
        "log1p" => x.ln_1p(),
        "log2" => x.log2(),
        "log10" => x.log10(),
        "floor" => x.floor(),
        "ceiling" => x.ceil(),
        _ => x.trunc(),
    }
}

/// Evaluates unary `Math` and `Complex` intrinsics (`sqrt`, `log`, `exp`, trig, `abs`, `Re`..`Conj`).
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
/// Returns [`rook_error::RookError::Runtime`] on non-numeric arguments.
pub fn eval_math_unary(func: &str, arg: &RVal, warns: &mut Vec<&'static str>) -> RookResult<RVal> {
    let Some(arg_rank) = numeric_rank(arg).filter(|&r| r != CoerceRank::Null) else {
        return Err(rt_err("non-numeric argument to mathematical function"));
    };
    let attrs = arg.attrs().cloned().unwrap_or_default();

    if matches!(func, "Re" | "Im" | "Mod" | "Arg" | "Conj") {
        return eval_complex_part_unary(func, arg, attrs, warns);
    }
    if let RVal::Atomic(vb) = arg
        && let AtomicStorage::Complex(zs) = &vb.storage
    {
        return Ok(eval_complex_analytic_unary(func, zs, attrs));
    }
    if func == "abs" && matches!(arg_rank, CoerceRank::Integer | CoerceRank::Logical) {
        let out = to_int_vec(arg, warns)?
            .into_iter()
            .map(|i| {
                i.to_finite_i32()
                    .and_then(|n| RInteger::from_finite_i32(n.abs()))
                    .unwrap_or(RInteger::NA)
            })
            .collect();
        return Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Integer(out),
            attrs,
        ))));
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
            let y = eval_scalar_f64_math(func, d.to_f64());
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
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(out),
        attrs,
    ))))
}

/// Evaluates exact integer/logical `sum(...)` with `O(1)` compact-range fast paths and `i32` overflow promotion.
///
/// # Arguments
/// * `args` - Arguments to sum.
/// * `na_rm` - Whether to ignore missing values.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Scalar `integer` or `double` sum.
fn eval_sum_integer(args: &[RVal], na_rm: bool, warns: &mut Vec<&'static str>) -> RVal {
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
                .checked_div(2)
                .unwrap_or(0);
            total = total.saturating_add(s);
        } else if let RVal::AltRep(ab) = a
            && let Some(fast_s) = ab.vec.backing.fast_sum_f64(na_rm)
        {
            if fast_s.is_na_or_nan() {
                return RVal::scalar_int(RInteger::NA);
            }
            let parsed = format!("{:.0}", fast_s.to_f64())
                .parse::<i128>()
                .unwrap_or(0);
            total = total.saturating_add(parsed);
        } else {
            for i in to_int_vec(a, warns).unwrap_or_default() {
                if let Some(n) = i.to_finite_i32() {
                    total = total.saturating_add(i128::from(n));
                } else if !na_rm {
                    return RVal::scalar_int(RInteger::NA);
                }
            }
        }
    }
    if let Ok(i32_v) = i32::try_from(total)
        && let Some(ri) = RInteger::from_finite_i32(i32_v)
    {
        return RVal::scalar_int(ri);
    }
    let as_f = total.to_string().parse::<f64>().unwrap_or(f64::INFINITY);
    RVal::scalar_dbl(RDouble::from_f64(as_f))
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
        any_double |= r >= CoerceRank::Double;
    }
    if !any_double {
        return Ok(eval_sum_integer(args, na_rm, warns));
    }

    let mut acc = RDouble::ZERO;
    for a in args {
        if let RVal::CompactSeq(seq, ..) = a {
            let s = seq.sum_f64();
            acc = RDouble::from_raw_bits(rook_rt_f64_add(acc.to_bits(), s.to_bits()));
        } else if let RVal::AltRep(ab) = a {
            if let Some(fast_s) = ab.vec.backing.fast_sum_f64(na_rm) {
                if fast_s.is_na_or_nan() && !na_rm {
                    return Ok(RVal::scalar_dbl(fast_s));
                }
                if !fast_s.is_na_or_nan() {
                    acc = RDouble::from_raw_bits(rook_rt_f64_add(acc.to_bits(), fast_s.to_bits()));
                }
            } else {
                let mut chunk = [RDouble::ZERO; 512];
                let mut pos: u64 = 0;
                let total_len = ab.vec.len();
                while pos < total_len {
                    let got = ab.vec.backing.extract_region_f64(pos, &mut chunk)?;
                    if got == 0 {
                        break;
                    }
                    for &d in chunk.iter().take(got) {
                        if d.is_na_or_nan() {
                            if !na_rm {
                                return Ok(RVal::scalar_dbl(d));
                            }
                        } else {
                            acc =
                                RDouble::from_raw_bits(rook_rt_f64_add(acc.to_bits(), d.to_bits()));
                        }
                    }
                    pos = pos.saturating_add(u64::try_from(got).unwrap_or(0));
                }
            }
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

/// Evaluates `min`/`max` over `Logical` or `Integer` arguments (`None` when zero non-missing values exist).
///
/// # Arguments
/// * `args` - Input vectors.
/// * `is_max` - `true` for `max`, `false` for `min`.
/// * `na_rm` - Whether to skip `NA` values.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Some(scalar_rval)` if at least one non-missing value or unremoved `NA` occurred, else `None`.
fn eval_min_max_integer(
    args: &[RVal],
    is_max: bool,
    na_rm: bool,
    warns: &mut Vec<&'static str>,
) -> Option<RVal> {
    let fold_i64 = |cur: Option<i64>, cand: i64| -> Option<i64> {
        Some(cur.map_or(cand, |c| if is_max { c.max(cand) } else { c.min(cand) }))
    };
    let mut best: Option<i64> = None;
    for a in args {
        if let RVal::CompactSeq(seq, ..) = a {
            best = fold_i64(best, compact_seq_extremum_i64(seq, is_max));
        } else if let RVal::AltRep(ab) = a
            && let Some((lo, hi)) = ab.vec.backing.fast_min_max_f64()
        {
            let cand = format!("{:.0}", (if is_max { hi } else { lo }).to_f64())
                .parse::<i64>()
                .unwrap_or(0);
            best = fold_i64(best, cand);
        } else {
            for i in to_int_vec(a, warns).unwrap_or_default() {
                if let Some(n) = i.to_finite_i32() {
                    best = fold_i64(best, i64::from(n));
                } else if !na_rm {
                    return Some(RVal::scalar_int(RInteger::NA));
                }
            }
        }
    }
    best.map(|v| {
        i32::try_from(v)
            .ok()
            .and_then(RInteger::from_finite_i32)
            .map_or_else(
                || {
                    RVal::scalar_dbl(RDouble::from_f64(
                        v.to_string().parse::<f64>().unwrap_or(0.0),
                    ))
                },
                RVal::scalar_int,
            )
    })
}

/// Evaluates `min`/`max` over `Double` arguments (`None` when zero non-missing values exist).
///
/// # Arguments
/// * `args` - Input vectors.
/// * `is_max` - `true` for `max`, `false` for `min`.
/// * `na_rm` - Whether to skip `NA`/`NaN` values.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Some(scalar_rval)` if at least one non-missing value or unremoved `NA` occurred, else `None`.
fn eval_min_max_double(
    args: &[RVal],
    is_max: bool,
    na_rm: bool,
    warns: &mut Vec<&'static str>,
) -> Option<RVal> {
    let pick = |cur: Option<RDouble>, cand: RDouble| -> Option<RDouble> {
        Some(cur.map_or(cand, |c| {
            if (is_max && cand.to_f64() > c.to_f64()) || (!is_max && cand.to_f64() < c.to_f64()) {
                cand
            } else {
                c
            }
        }))
    };
    let mut best: Option<RDouble> = None;
    for a in args {
        if let RVal::CompactSeq(seq, ..) = a {
            let bound = compact_seq_extremum_i64(seq, is_max);
            best = pick(best, RDouble::from_f64(i64_to_f64_approx(bound)));
        } else if let RVal::AltRep(ab) = a
            && let Some((lo, hi)) = ab.vec.backing.fast_min_max_f64()
        {
            best = pick(best, if is_max { hi } else { lo });
        } else {
            for d in to_dbl_vec(a, warns).unwrap_or_default() {
                if d.is_na_or_nan() {
                    if !na_rm {
                        return Some(RVal::scalar_dbl(d));
                    }
                } else {
                    best = pick(best, d);
                }
            }
        }
    }
    best.map(RVal::scalar_dbl)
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
                        Some(cur) if (is_max && s > cur) || (!is_max && s < cur) => s,
                        Some(cur) => cur,
                    });
                } else if !na_rm {
                    return Ok(RVal::scalar_chr(None));
                }
            }
        }
        return Ok(RVal::scalar_chr(best));
    }

    let found = if matches!(top, CoerceRank::Logical | CoerceRank::Integer) {
        eval_min_max_integer(args, is_max, na_rm, warns)
    } else {
        eval_min_max_double(args, is_max, na_rm, warns)
    };
    if let Some(res) = found {
        return Ok(res);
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
        return Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Integer(out),
            attrs,
        ))));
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
        acc = if idx == 0 {
            v
        } else {
            match op {
                "cumsum" => acc + v,
                "cumprod" => acc * v,
                "cummin" => acc.min(v),
                _ => acc.max(v),
            }
        };
        out.push(RDouble::from_f64(acc));
    }
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(out),
        attrs,
    ))))
}

/// Evaluates parallel `pmin(..., na.rm)` or `pmax(..., na.rm)` across integer/logical columns.
///
/// # Arguments
/// * `args` - Non-empty input vectors.
/// * `max_len` - Recycled output length.
/// * `is_max` - `true` for `pmax`, `false` for `pmin`.
/// * `na_rm` - Skip `NA` when another operand at that lane is non-`NA`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Elementwise integer extremum vector.
///
/// # Errors
/// Propagates integer coercion errors.
fn eval_pmin_pmax_int(
    args: &[RVal],
    max_len: usize,
    is_max: bool,
    na_rm: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let cols: Vec<Vec<RInteger>> = args
        .iter()
        .map(|a| to_int_vec(a, warns))
        .collect::<RookResult<_>>()?;
    let mut out = Vec::with_capacity(max_len);
    for idx in 0..max_len {
        let mut lane: Option<i32> = None;
        let mut lane_na = false;
        for col in &cols {
            let item = recycled_copy(col, idx, RInteger::NA);
            if let Some(v) = item.to_finite_i32() {
                lane = Some(lane.map_or(v, |c| if is_max { c.max(v) } else { c.min(v) }));
            } else if !na_rm {
                lane_na = true;
            }
        }
        out.push(if lane_na {
            RInteger::NA
        } else {
            lane.and_then(RInteger::from_finite_i32)
                .unwrap_or(RInteger::NA)
        });
    }
    Ok(RVal::int_vec(out))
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
        return eval_pmin_pmax_int(args, max_len, is_max, na_rm, warns);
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
            let item = recycled_copy(col, idx, RDouble::NA);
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
        out.push(lane_na.or(lane).unwrap_or(RDouble::NA));
    }
    Ok(RVal::dbl_vec(out))
}

/// Evaluates fused sum-of-squares (`a * a + b * b`) in a single pass with in-place buffer reuse.
///
/// # Arguments
/// * `a` - First [`RVal`] operand.
/// * `b` - Second [`RVal`] operand.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Resulting [`RVal`].
///
/// # Errors
/// Propagates non-numeric or non-conformable errors from [`eval_binary_arith_owned`].
pub fn eval_sum_sq2_owned(
    mut a: RVal,
    mut b: RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    if a.is_no_na_dbl()
        && b.is_no_na_dbl()
        && let (Some(peek1), Some(peek2)) = (unattributed_dbl_slice(&a), unattributed_dbl_slice(&b))
        && peek1.len() == peek2.len()
    {
        if let Some(mut1) = unique_unattributed_dbl_mut_set_no_na(&mut a, true) {
            let slice2 = unattributed_dbl_slice(&b).unwrap_or_default();
            for (slot, &rhs_d) in mut1.iter_mut().zip(slice2.iter()) {
                let (x_f, y_f) = (slot.to_f64(), rhs_d.to_f64());
                *slot = f64_to_rdouble_no_na_real(fast_contract_fma_f64(x_f, x_f, y_f * y_f));
            }
            return Ok(a);
        }
        if let Some(mut2) = unique_unattributed_dbl_mut_set_no_na(&mut b, true) {
            let slice1 = unattributed_dbl_slice(&a).unwrap_or_default();
            for (&lhs_d, slot) in slice1.iter().zip(mut2.iter_mut()) {
                let (x_f, y_f) = (lhs_d.to_f64(), slot.to_f64());
                *slot = f64_to_rdouble_no_na_real(fast_contract_fma_f64(x_f, x_f, y_f * y_f));
            }
            return Ok(b);
        }
        let slice1 = unattributed_dbl_slice(&a).unwrap_or_default();
        let slice2 = unattributed_dbl_slice(&b).unwrap_or_default();
        let out = slice1
            .iter()
            .zip(slice2.iter())
            .map(|(&lhs_d, &rhs_d)| {
                let (x_f, y_f) = (lhs_d.to_f64(), rhs_d.to_f64());
                f64_to_rdouble_no_na_real(fast_contract_fma_f64(x_f, x_f, y_f * y_f))
            })
            .collect();
        return Ok(RVal::dbl_vec_no_na(out));
    }
    let sq1 = eval_binary_arith_owned("*", a.clone(), a, warns)?;
    let sq2 = eval_binary_arith_owned("*", b.clone(), b, warns)?;
    eval_binary_arith_owned("+", sq1, sq2, warns)
}

/// Evaluates fused multiply-add (`a * b + c`) in a single pass with single-owner buffer reuse.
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
    a: RVal,
    b: RVal,
    c: RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    eval_ternary_f64_owned(TernaryF64Op::Fma, a, b, c, warns)
}
