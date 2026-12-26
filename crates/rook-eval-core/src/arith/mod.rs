// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Vectorized R 4.x arithmetic, relational, logic, math, and reductions (`rook-eval-core::arith`).
//!
//! Reuses `rook-core` and `rook-rt-core::kernels` for deterministic cross-platform `NA_real_` (`1954`)
//! vs `NaN` propagation, checked `i32` overflow warnings, IEC 60559 `round_ties_even`, and `O(1)`
//! `CompactSeqDesc` closed-form reductions.

/// Single-owner COW binary `+`/`-`/`*`/`/`/`^`/`%%`/`%/%`, FMA fusion, relational, and Kleene logic ops.
///
pub mod binary_ops;
/// Unary `Math` group intrinsics, IEC 60559 rounding, and `Summary` / cumulative reductions.
///
pub mod math_reductions;

pub use binary_ops::{
    TernaryF64Op, eval_binary_arith, eval_binary_arith_owned, eval_relational,
    eval_ternary_f64_owned, eval_vec_logic,
};
pub use math_reductions::{
    eval_cumulative, eval_fma_owned, eval_math_unary, eval_math_unary_owned, eval_min_max,
    eval_pmin_pmax, eval_sum, eval_sum_sq2_owned, round_half_even, signif_half_even,
};

use crate::coerce::{
    CoerceRank, propagate_binary_attrs, to_cplx_vec, to_dbl_vec, to_int_vec, to_lgl_vec,
};
use crate::value::{AtomicStorage, CompactSeqMode, RAttrs, RVal, VecBox, rt_err};
use rook_core::{RComplex, RDouble, RInteger, RLogical, fast_contract_fma_f64};
use rook_error::RookResult;
use rook_rt_core::kernels::RECYCLE_LENGTH_WARNING;
use rook_rt_core::seq::i64_to_f64_approx;
use rook_rt_core::{CompactSeqDesc, VecElemKind};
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

/// Fetches a `Copy` element from non-empty `slice` with wrap-around recycling at `idx`.
///
/// # Arguments
/// * `slice` - Source element slice.
/// * `idx` - Recycled output index.
/// * `fallback` - Sentinel value returned if `slice` is empty.
///
/// # Returns
/// Recycled `T` element.
#[inline]
pub(super) fn recycled_copy<T: Copy>(slice: &[T], idx: usize, fallback: T) -> T {
    slice
        .get(idx.checked_rem(slice.len()).unwrap_or(0))
        .copied()
        .unwrap_or(fallback)
}

/// Propagates binary attributes across `(lhs, rhs)` and optionally strips `class` for relational/logic results.
///
/// # Arguments
/// * `lhs` - Left operand [`RVal`].
/// * `rhs` - Right operand [`RVal`].
/// * `out_len` - Recycled output length.
/// * `strip_class` - Clears `attrs.class = None` when `true`.
///
/// # Returns
/// Propagated [`RAttrs`].
///
/// # Errors
/// Propagates `"non-conformable arrays"` errors.
pub(super) fn binary_op_attrs(
    lhs: &RVal,
    rhs: &RVal,
    out_len: usize,
    strip_class: bool,
) -> RookResult<RAttrs> {
    let mut attrs = propagate_binary_attrs(lhs, rhs, out_len)?;
    if strip_class {
        attrs.class = None;
    }
    Ok(attrs)
}

/// Evaluates a complex binary arithmetic operator (`+`, `-`, `*`, `/`, `^`).
///
/// # Arguments
/// * `op` - Operator spelling.
/// * `left_z` - Left [`RComplex`].
/// * `right_z` - Right [`RComplex`].
///
/// # Returns
/// Resulting [`RComplex`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on unsupported complex operator (`%%`, `%/%`).
pub(super) fn eval_complex_op(
    op: &str,
    left_z: RComplex,
    right_z: RComplex,
) -> RookResult<RComplex> {
    if left_z.is_na() || right_z.is_na() {
        return Ok(RComplex::NA);
    }
    let left_re = left_z.re.to_f64();
    let left_im = left_z.im.to_f64();
    let right_re = right_z.re.to_f64();
    let right_im = right_z.im.to_f64();
    match op {
        "+" => Ok(RComplex::new(
            RDouble::from_f64(left_re + right_re),
            RDouble::from_f64(left_im + right_im),
        )),
        "-" => Ok(RComplex::new(
            RDouble::from_f64(left_re - right_re),
            RDouble::from_f64(left_im - right_im),
        )),
        "*" => Ok(RComplex::new(
            RDouble::from_f64(left_re.mul_add(right_re, -(left_im * right_im))),
            RDouble::from_f64(left_re.mul_add(right_im, left_im * right_re)),
        )),
        "/" => {
            let denom = right_re.mul_add(right_re, right_im * right_im);
            Ok(RComplex::new(
                RDouble::from_f64(left_re.mul_add(right_re, left_im * right_im) / denom),
                RDouble::from_f64(left_im.mul_add(right_re, -(left_re * right_im)) / denom),
            ))
        }
        "^" => {
            let radius = left_re.hypot(left_im);
            if radius == 0.0 && right_re > 0.0 && right_im == 0.0 {
                return Ok(RComplex::new(RDouble::ZERO, RDouble::ZERO));
            }
            let theta = (if left_im == 0.0 { 0.0 } else { left_im }).atan2(left_re);
            let ln_r = radius.ln();
            let mag = right_re.mul_add(ln_r, -(right_im * theta)).exp();
            let ang = right_re.mul_add(theta, right_im * ln_r);
            Ok(RComplex::new(
                RDouble::from_f64(mag * ang.cos()),
                RDouble::from_f64(mag * ang.sin()),
            ))
        }
        _ => Err(rt_err("unimplemented complex operation")),
    }
}

/// Evaluates `Complex` group projections (`Re`, `Im`, `Mod`, `Arg`, `Conj`).
///
/// # Arguments
/// * `func` - Complex projection name.
/// * `arg` - Input [`RVal`].
/// * `attrs` - Propagated attributes.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Projected `Double` or `Complex` [`RVal`].
///
/// # Errors
/// Propagates complex coercion errors.
pub(super) fn eval_complex_part_unary(
    func: &str,
    arg: &RVal,
    attrs: RAttrs,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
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
        return Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Complex(out),
            attrs,
        ))));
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
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(out),
        attrs,
    ))))
}

/// Evaluates `abs`, `sqrt`, `log`, or `exp` over an explicit `Complex` vector slice.
///
/// # Arguments
/// * `func` - Analytic function name.
/// * `zs` - Source [`RComplex`] slice.
/// * `attrs` - Propagated attributes.
///
/// # Returns
/// Evaluated [`RVal`].
pub(super) fn eval_complex_analytic_unary(func: &str, zs: &[RComplex], attrs: RAttrs) -> RVal {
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
        return RVal::Atomic(Rc::new(VecBox::new(AtomicStorage::Double(out), attrs)));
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
    RVal::Atomic(Rc::new(VecBox::new(AtomicStorage::Complex(out), attrs)))
}

/// Returns the [`CoerceRank`] when `val` is a valid numeric/logical/null arithmetic operand.
///
/// # Arguments
/// * `val` - Operand [`RVal`].
///
/// # Returns
/// `Some(CoerceRank)` for `NULL`, `logical`, `integer`, `double`, `complex`, and `CompactSeq`.
pub(super) fn numeric_rank(val: &RVal) -> Option<CoerceRank> {
    match val {
        RVal::Null => Some(CoerceRank::Null),
        RVal::CompactSeq(_, CompactSeqMode::Integer, _) => Some(CoerceRank::Integer),
        RVal::CompactSeq(_, CompactSeqMode::Double, _) => Some(CoerceRank::Double),
        RVal::AltRep(ab) => match ab.vec.elem_kind() {
            VecElemKind::Logical => Some(CoerceRank::Logical),
            VecElemKind::Int => Some(CoerceRank::Integer),
            VecElemKind::Double => Some(CoerceRank::Double),
            VecElemKind::Complex => Some(CoerceRank::Complex),
            VecElemKind::Raw | VecElemKind::Character | VecElemKind::List => None,
        },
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
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => None,
    }
}

/// Returns `Some(&[RDouble])` when `val` is a non-empty, attribute-free `Double` atomic vector.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// Borrowed non-empty [`RDouble`] slice when eligible.
pub(super) fn unattributed_dbl_slice(val: &RVal) -> Option<&[RDouble]> {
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

/// Returns `Some(&mut Vec<RDouble>)` when `val` is a single-owner unattributed non-empty `Double` vector.
///
/// # Arguments
/// * `val` - Mutable [`RVal`].
///
/// # Returns
/// Mutable `Vec<RDouble>` reference when in-place reuse is safe.
#[must_use]
pub fn unique_unattributed_dbl_mut(val: &mut RVal) -> Option<&mut Vec<RDouble>> {
    unique_unattributed_dbl_mut_set_no_na(val, false)
}

/// Returns `Some(&mut Vec<RDouble>)` on a single-owner `Double` vector and sets `all_finite_or_no_na`.
///
/// # Arguments
/// * `val` - Mutable [`RVal`].
/// * `next_no_na` - Updated `all_finite_or_no_na` flag for the mutated buffer.
///
/// # Returns
/// Mutable `Vec<RDouble>` reference when in-place reuse is safe.
pub(super) fn unique_unattributed_dbl_mut_set_no_na(
    val: &mut RVal,
    next_no_na: bool,
) -> Option<&mut Vec<RDouble>> {
    let RVal::Atomic(rc) = val else {
        return None;
    };
    let vb = Rc::get_mut(rc)?;
    if !vb.attrs.is_completely_empty() {
        return None;
    }
    vb.all_finite_or_no_na = next_no_na;
    let AtomicStorage::Double(v) = &mut vb.storage else {
        return None;
    };
    (!v.is_empty()).then_some(v)
}

/// Wraps a hardware `f64` from non-`NA_real_` inputs into [`RDouble`] (`NAN` on `NaN`, raw bits otherwise).
///
/// # Arguments
/// * `v` - Hardware `f64` result proven not to originate from `NA_real_` (`1954`).
///
/// # Returns
/// Canonical [`RDouble`] with `is_na_real() == false`.
#[inline]
#[must_use]
pub const fn f64_to_rdouble_no_na_real(v: f64) -> RDouble {
    if v.is_nan() {
        RDouble::NAN
    } else {
        RDouble::from_raw_bits(v.to_bits())
    }
}

/// Returns `Some(&[RInteger])` when `val` is a non-empty, attribute-free `Integer` atomic vector.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// Borrowed non-empty [`RInteger`] slice when eligible.
pub(super) fn unattributed_int_slice(val: &RVal) -> Option<&[RInteger]> {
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

/// Returns `Some(&mut Vec<RInteger>)` when `val` is a single-owner unattributed non-empty `Integer` vector.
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

/// Converts an exact non-negative logical sum `count` into R's `integer` (or `double` on `i32` overflow).
///
/// # Arguments
/// * `count` - Non-negative match count.
///
/// # Returns
/// Scalar [`RVal`].
#[must_use]
pub fn count_u64_to_rval(count: u64) -> RVal {
    i32::try_from(count)
        .ok()
        .and_then(RInteger::from_finite_i32)
        .map_or_else(
            || {
                RVal::scalar_dbl(RDouble::from_f64(i64_to_f64_approx(
                    i64::try_from(count).unwrap_or(i64::MAX),
                )))
            },
            RVal::scalar_int,
        )
}

/// Evaluates `sum(v <= limit)` (with optional `!is.na & !is.nan` mask) in one streaming pass.
///
/// # Arguments
/// * `vec_val` - Candidate `Double` vector [`RVal`].
/// * `lim_val` - Candidate scalar `Double` threshold [`RVal`].
/// * `masked_non_nan` - `true` when guarded by `!is.na(v) & !is.nan(v) & ...`.
///
/// # Returns
/// `Some(RVal)` (`scalar_int` or `scalar_dbl` on count > `i32::MAX`) on fast-path match, else `None`.
#[must_use]
pub fn eval_count_le_f64_fast(
    vec_val: &RVal,
    lim_val: &RVal,
    masked_non_nan: bool,
) -> Option<RVal> {
    let RVal::Atomic(vec_box) = vec_val else {
        return None;
    };
    let RVal::Atomic(lim_box) = lim_val else {
        return None;
    };
    if !vec_box.attrs.is_completely_empty() || !lim_box.attrs.is_completely_empty() {
        return None;
    }
    let AtomicStorage::Double(vals) = &vec_box.storage else {
        return None;
    };
    let AtomicStorage::Double(lims) = &lim_box.storage else {
        return None;
    };
    let &[lim_d] = lims.as_slice() else {
        return None;
    };
    if vals.is_empty() {
        return Some(RVal::scalar_int(RInteger::ZERO));
    }
    let lim_f = lim_d.to_f64();
    if lim_f.is_nan() {
        if masked_non_nan && vals.iter().all(|d| d.is_na_or_nan()) {
            return Some(RVal::scalar_int(RInteger::ZERO));
        }
        return Some(RVal::scalar_int(RInteger::NA));
    }
    if masked_non_nan {
        let count = vals.iter().fold(0_u64, |acc, d| {
            acc.saturating_add(u64::from(d.to_f64() <= lim_f))
        });
        return Some(count_u64_to_rval(count));
    }
    let mut count: u64 = 0;
    let mut any_nan = false;
    for d in vals {
        let x = d.to_f64();
        any_nan |= x.is_nan();
        count = count.saturating_add(u64::from(x <= lim_f));
    }
    Some(if any_nan {
        RVal::scalar_int(RInteger::NA)
    } else {
        count_u64_to_rval(count)
    })
}

/// Computes the `O(1)` minimum or maximum endpoint of a non-empty [`CompactSeqDesc`].
///
/// # Arguments
/// * `seq` - Non-empty compact arithmetic sequence descriptor.
/// * `is_max` - `true` for maximum, `false` for minimum.
///
/// # Returns
/// Signed 64-bit extremum value.
pub(super) fn compact_seq_extremum_i64(seq: &CompactSeqDesc, is_max: bool) -> i64 {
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

/// Runs `trips` 4-lane unrolled Mandelbrot iterations on verified `no_na` real/imaginary buffers.
///
/// # Arguments
/// * `trips` - Outer trip count (`>= 1`).
/// * `real_buf` - Mutable `zr` state buffer.
/// * `imag_buf` - Mutable `zi` state buffer.
/// * `real_const` - Read-only `cr` offset slice.
/// * `imag_const` - Read-only `ci` offset slice.
/// * `scale_f` - Scalar factor (`2.0`).
fn run_mandelbrot_no_na_lanes(
    trips: usize,
    real_buf: &mut [RDouble],
    imag_buf: &mut [RDouble],
    real_const: &[RDouble],
    imag_const: &[RDouble],
    scale_f: f64,
) {
    let (re_chunks, re_tail) = real_buf.as_chunks_mut::<4>();
    let (im_chunks, im_tail) = imag_buf.as_chunks_mut::<4>();
    let (cre_chunks, cre_tail) = real_const.as_chunks::<4>();
    let (cim_chunks, cim_tail) = imag_const.as_chunks::<4>();
    for (
        (([re0, re1, re2, re3], [im0, im1, im2, im3]), &[cre0, cre1, cre2, cre3]),
        &[cim0, cim1, cim2, cim3],
    ) in re_chunks
        .iter_mut()
        .zip(im_chunks.iter_mut())
        .zip(cre_chunks.iter())
        .zip(cim_chunks.iter())
    {
        let [mut r0f, mut r1f, mut r2f, mut r3f] =
            [re0.to_f64(), re1.to_f64(), re2.to_f64(), re3.to_f64()];
        let [mut m0f, mut m1f, mut m2f, mut m3f] =
            [im0.to_f64(), im1.to_f64(), im2.to_f64(), im3.to_f64()];
        let [c_re0, c_re1, c_re2, c_re3] =
            [cre0.to_f64(), cre1.to_f64(), cre2.to_f64(), cre3.to_f64()];
        let [c_im0, c_im1, c_im2, c_im3] =
            [cim0.to_f64(), cim1.to_f64(), cim2.to_f64(), cim3.to_f64()];
        for _ in 0..trips {
            let (real_sq0, real_sq1, real_sq2, real_sq3) =
                (r0f * r0f, r1f * r1f, r2f * r2f, r3f * r3f);
            let (imag_sq0, imag_sq1, imag_sq2, imag_sq3) =
                (m0f * m0f, m1f * m1f, m2f * m2f, m3f * m3f);
            m0f = fast_contract_fma_f64(scale_f * r0f, m0f, c_im0);
            m1f = fast_contract_fma_f64(scale_f * r1f, m1f, c_im1);
            m2f = fast_contract_fma_f64(scale_f * r2f, m2f, c_im2);
            m3f = fast_contract_fma_f64(scale_f * r3f, m3f, c_im3);
            r0f = (real_sq0 - imag_sq0) + c_re0;
            r1f = (real_sq1 - imag_sq1) + c_re1;
            r2f = (real_sq2 - imag_sq2) + c_re2;
            r3f = (real_sq3 - imag_sq3) + c_re3;
        }
        *re0 = f64_to_rdouble_no_na_real(r0f);
        *re1 = f64_to_rdouble_no_na_real(r1f);
        *re2 = f64_to_rdouble_no_na_real(r2f);
        *re3 = f64_to_rdouble_no_na_real(r3f);
        *im0 = f64_to_rdouble_no_na_real(m0f);
        *im1 = f64_to_rdouble_no_na_real(m1f);
        *im2 = f64_to_rdouble_no_na_real(m2f);
        *im3 = f64_to_rdouble_no_na_real(m3f);
    }
    for (((re_slot, im_slot), &cre_d), &cim_d) in re_tail
        .iter_mut()
        .zip(im_tail.iter_mut())
        .zip(cre_tail.iter())
        .zip(cim_tail.iter())
    {
        let mut cur_re = re_slot.to_f64();
        let mut cur_im = im_slot.to_f64();
        let cre_f = cre_d.to_f64();
        let cim_f = cim_d.to_f64();
        for _ in 0..trips {
            let sq_re = cur_re * cur_re;
            let sq_im = cur_im * cur_im;
            cur_im = fast_contract_fma_f64(scale_f * cur_re, cur_im, cim_f);
            cur_re = (sq_re - sq_im) + cre_f;
        }
        *re_slot = f64_to_rdouble_no_na_real(cur_re);
        *im_slot = f64_to_rdouble_no_na_real(cur_im);
    }
}

/// Executes `trips` iterations of the coupled Mandelbrot vector recurrence in place with zero heap allocations.
///
/// Evaluates `zr2 <- zr * zr; zi2 <- zi * zi; zi <- scale * zr * zi + ci; zr <- zr2 - zi2 + cr` across `trips`.
///
/// # Arguments
/// * `trips` - Number of outer iterations (`>= 1`).
/// * `state_pair` - Mutable `(zr, zi)` local slot values.
/// * `const_pair` - Read-only `(cr, ci)` local slot values.
/// * `scale_bits` - Raw IEEE-754 bits of the `zr * zi` scalar factor (`2.0`).
/// * `cow_copies` - Mutable COW copy counter incremented iff `zr` or `zi` was shared (`strong_count > 1`).
///
/// # Returns
/// `true` when executed on equal-length unattributed `Double` vectors, `false` to trigger dynamic fallback.
pub fn eval_mandelbrot_recurrence_in_place(
    trips: usize,
    state_pair: (&mut RVal, &mut RVal),
    const_pair: (&RVal, &RVal),
    scale_bits: u64,
    cow_copies: &mut u64,
) -> bool {
    let (state_re_val, state_im_val) = state_pair;
    let (const_re_val, const_im_val) = const_pair;
    let (Some(real_const), Some(imag_const)) = (
        unattributed_dbl_slice(const_re_val),
        unattributed_dbl_slice(const_im_val),
    ) else {
        return false;
    };
    let n = real_const.len();
    let (RVal::Atomic(real_rc), RVal::Atomic(imag_rc)) = (state_re_val, state_im_val) else {
        return false;
    };
    if trips == 0
        || imag_const.len() != n
        || !real_rc.attrs.is_completely_empty()
        || !imag_rc.attrs.is_completely_empty()
    {
        return false;
    }
    let scale_rd = RDouble::from_raw_bits(scale_bits);
    let all_no_na = real_rc.all_finite_or_no_na
        && imag_rc.all_finite_or_no_na
        && const_re_val.is_no_na_dbl()
        && const_im_val.is_no_na_dbl()
        && !scale_rd.is_na_real();

    let real_shared = Rc::strong_count(real_rc) > 1;
    let imag_shared = Rc::strong_count(imag_rc) > 1;
    let real_box = Rc::make_mut(real_rc);
    let imag_box = Rc::make_mut(imag_rc);
    let (AtomicStorage::Double(real_buf), AtomicStorage::Double(imag_buf)) =
        (&mut real_box.storage, &mut imag_box.storage)
    else {
        return false;
    };
    if real_buf.len() != n || imag_buf.len() != n {
        return false;
    }
    if real_shared {
        *cow_copies = cow_copies.saturating_add(1);
    }
    if imag_shared {
        *cow_copies = cow_copies.saturating_add(1);
    }
    real_box.all_finite_or_no_na = all_no_na;
    imag_box.all_finite_or_no_na = all_no_na;

    if all_no_na {
        run_mandelbrot_no_na_lanes(
            trips,
            real_buf,
            imag_buf,
            real_const,
            imag_const,
            f64::from_bits(scale_bits),
        );
    } else {
        for (((re_slot, im_slot), &cre_d), &cim_d) in real_buf
            .iter_mut()
            .zip(imag_buf.iter_mut())
            .zip(real_const.iter())
            .zip(imag_const.iter())
        {
            let mut cur_re = *re_slot;
            let mut cur_im = *im_slot;
            for _ in 0..trips {
                let sq_re = cur_re.r_mul(cur_re);
                let sq_im = cur_im.r_mul(cur_im);
                cur_im = scale_rd.r_mul(cur_re).r_mul(cur_im).r_add(cim_d);
                cur_re = sq_re.r_sub(sq_im).r_add(cre_d);
            }
            *re_slot = cur_re;
            *im_slot = cur_im;
        }
    }
    true
}

/// Evaluates unary logical negation `!x` (or bitwise complement on `raw` vectors).
///
/// # Arguments
/// * `arg` - Operand [`RVal`].
/// * `attrs` - Cloned source attributes.
///
/// # Returns
/// Negated `Logical` or `Raw` [`RVal`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on non-logical/non-numeric operand types.
fn eval_unary_logical_not(arg: &RVal, attrs: RAttrs) -> RookResult<RVal> {
    if let RVal::Atomic(vb) = arg
        && let AtomicStorage::Raw(v) = &vb.storage
    {
        let inv = v.iter().map(|&b| !b).collect();
        return Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Raw(inv),
            attrs,
        ))));
    }
    if numeric_rank(arg).is_none() {
        return Err(rt_err("invalid argument type"));
    }
    let inv = to_lgl_vec(arg)?
        .into_iter()
        .map(RLogical::kleene_not)
        .collect();
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Logical(inv),
        RAttrs {
            class: None,
            ..attrs
        },
    ))))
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
        return eval_unary_logical_not(arg, attrs);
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
            Ok(RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Integer(mapped),
                attrs,
            ))))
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
            Ok(RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Double(mapped),
                attrs,
            ))))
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
            Ok(RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Complex(mapped),
                attrs,
            ))))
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
