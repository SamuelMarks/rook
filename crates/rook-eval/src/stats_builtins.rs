// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic PRNG, special math, and `d/p/q/r` probability distribution builtins (`rook-eval::stats_builtins`).

use crate::arith::recycle_binary_len;
use crate::coerce::{propagate_binary_attrs, to_chr_vec, to_dbl_vec, to_int_vec};
use crate::subset::eval_subset_single;
use crate::value::{AtomicStorage, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err};
use crate::vm::{VarSlot, Vm};
use rook_core::{ProbScale, RDouble, RInteger, TailSide};
use rook_error::RookResult;
use rook_rt::kernels::{NAN_PRODUCED_WARNING, RECYCLE_LENGTH_WARNING};
use rook_rt::{
    NormalKind, PAdjustMethod, RngAlgorithm, SampleKind, SessionRng, atan2_fn, bessel_i, bessel_j,
    bessel_k, bessel_y, beta_fn, choose_fn, dbeta, dbinom, dcauchy, dchisq, dexp, df_dist, dgamma,
    dgeom, dhyper, dlnorm, dlogis, dmultinom, dnbinom, dnorm, dpois, dsignrank, dt_dist, dunif,
    dweibull, dwilcox, lbeta_fn, lchoose_fn, p_adjust, pbeta, pbinom, pcauchy, pchisq, pexp,
    pf_dist, pgamma, pgeom, phyper, plnorm, plogis, pnbinom, pnorm, ppois, psigamma_fn, psignrank,
    pt_dist, ptukey, punif, pweibull, pwilcox, qbeta, qbinom, qcauchy, qchisq, qexp, qf_dist,
    qgamma, qgeom, qhyper, qlnorm, qlogis, qnbinom, qnorm, qpois, qsignrank, qt_dist, qtukey,
    qunif, qweibull, qwilcox, rbeta, rbinom, rcauchy, rchisq, rexp, rf_dist, rgamma, rgeom, rhyper,
    rlnorm, rlogis, rmultinom, rnbinom, rnorm, rpois, rsignrank, rt_dist, runif, rweibull, rwilcox,
};
use std::rc::Rc;

/// Warning message emitted when random variate generators encounter invalid parameter domains.
const NAS_PRODUCED_WARNING: &str = "NAs produced";

/// Warning message emitted by `choose` / `lchoose` when `k` is not an integer.
const CHOOSE_NON_INT_WARNING: &str = "'k' is not an integer";

/// Scalar numerical evaluation kernel for [`eval_n_ary_dbl`].
type VecKernel<'a> = &'a mut dyn FnMut(&[f64]) -> (f64, Option<&'static str>);

/// Looks up an argument by `tag` or unnamed `pos` without `Self` method qualification inside `impl Vm`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `tag` - Formal parameter name.
/// * `pos` - 0-based positional index among unnamed arguments.
///
/// # Returns
/// Optional reference to matched [`RVal`].
#[must_use]
pub(crate) fn arg_opt<'a>(
    args: &'a [(Option<String>, RVal)],
    tag: &str,
    pos: usize,
) -> Option<&'a RVal> {
    Vm::arg_by_tag_or_pos(args, tag, pos)
}

/// Returns `true` when `args` explicitly supplies non-missing argument `tag` (or unnamed position `pos`).
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `tag` - Formal parameter name.
/// * `pos` - 0-based positional index among unnamed arguments.
///
/// # Returns
/// `true` iff the argument is present and not [`RVal::MissingArg`].
#[must_use]
pub(crate) fn has_explicit_arg(args: &[(Option<String>, RVal)], tag: &str, pos: usize) -> bool {
    arg_opt(args, tag, pos).is_some_and(|v| !matches!(v, RVal::MissingArg))
}

/// Extracts a required argument by tag or 0-based unnamed position.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `tag` - Formal parameter name.
/// * `pos` - 0-based positional index among unnamed arguments.
///
/// # Returns
/// Reference to the argument [`RVal`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] when missing.
pub(crate) fn req_arg<'a>(
    args: &'a [(Option<String>, RVal)],
    tag: &str,
    pos: usize,
) -> RookResult<&'a RVal> {
    arg_opt(args, tag, pos)
        .filter(|v| !matches!(v, RVal::MissingArg))
        .ok_or_else(|| rt_err(format!("argument \"{tag}\" is missing, with no default")))
}

/// Returns `Some(slice)` when `val` is an atomic `character` vector.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// Borrowed character slice when `val` has `character` storage, else `None`.
#[must_use]
pub(crate) fn as_chr_slice(val: &RVal) -> Option<&[Option<String>]> {
    let RVal::Atomic(vb) = val else {
        return None;
    };
    let AtomicStorage::Character(chrs) = &vb.storage else {
        return None;
    };
    Some(chrs.as_slice())
}

/// Extracts a required numeric vector argument coerced to `Vec<RDouble>`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `tag` - Formal parameter name.
/// * `pos` - 0-based positional index among unnamed arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Coerced [`RDouble`] vector.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] when missing or non-numeric.
pub(crate) fn req_dbl_arg(
    args: &[(Option<String>, RVal)],
    tag: &str,
    pos: usize,
    warns: &mut Vec<&'static str>,
) -> RookResult<Vec<RDouble>> {
    to_dbl_vec(req_arg(args, tag, pos)?, warns)
}

/// Extracts an optional numeric vector argument, defaulting to `vec![RDouble::from_f64(default)]`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `tag` - Formal parameter name.
/// * `pos` - 0-based positional index among unnamed arguments.
/// * `default` - Default scalar `f64` value.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Coerced [`RDouble`] vector.
///
/// # Errors
/// Propagates numeric coercion errors.
pub(crate) fn opt_dbl_arg(
    args: &[(Option<String>, RVal)],
    tag: &str,
    pos: usize,
    default: f64,
    warns: &mut Vec<&'static str>,
) -> RookResult<Vec<RDouble>> {
    arg_opt(args, tag, pos)
        .filter(|v| !matches!(v, RVal::MissingArg))
        .map_or_else(
            || Ok(vec![RDouble::from_f64(default)]),
            |val| to_dbl_vec(val, warns),
        )
}

/// Extracts an optional scalar boolean argument (`default` when omitted).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `tag` - Formal parameter name.
/// * `pos` - 0-based positional index among unnamed arguments.
/// * `default` - Default boolean value.
///
/// # Returns
/// Resolved boolean flag.
///
/// # Errors
/// Propagates non-scalar or `NA` logical condition errors.
pub(crate) fn opt_bool_arg(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    tag: &str,
    pos: usize,
    default: bool,
) -> FlowResult<bool> {
    arg_opt(args, tag, pos)
        .filter(|v| !matches!(v, RVal::MissingArg))
        .map_or(Ok(default), |val| vm.eval_scalar_cond(val))
}

/// Extracts an optional character scalar (`None` when omitted or `NULL`).
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `tag` - Formal parameter name.
/// * `pos` - 0-based positional index among unnamed arguments.
///
/// # Returns
/// Optional first string element.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if supplied as empty/`NA` character vector.
pub(crate) fn opt_str_arg(
    args: &[(Option<String>, RVal)],
    tag: &str,
    pos: usize,
) -> RookResult<Option<String>> {
    let Some(val) = arg_opt(args, tag, pos).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    else {
        return Ok(None);
    };
    let chrs = to_chr_vec(val)?;
    let s = chrs
        .first()
        .cloned()
        .flatten()
        .ok_or_else(|| rt_err(format!("invalid '{tag}' argument")))?;
    Ok(Some(s))
}

/// Extracts an optional character scalar, returning `default.to_owned()` when omitted or `NULL`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `tag` - Formal parameter name.
/// * `pos` - 0-based positional index among unnamed arguments.
/// * `default` - Fallback string when omitted or `NULL`.
///
/// # Returns
/// Resolved string argument.
///
/// # Errors
/// Propagates [`opt_str_arg`] coercion or empty/`NA` string errors.
pub(crate) fn opt_str_arg_or(
    args: &[(Option<String>, RVal)],
    tag: &str,
    pos: usize,
    default: &str,
) -> RookResult<String> {
    Ok(opt_str_arg(args, tag, pos)?.unwrap_or_else(|| default.to_owned()))
}

/// Maps an R `log` / `log.p` boolean to [`ProbScale`].
///
/// # Arguments
/// * `log_flag` - `true` for log-density / log-probability.
///
/// # Returns
/// [`ProbScale`].
#[must_use]
const fn prob_scale(log_flag: bool) -> ProbScale {
    if log_flag {
        ProbScale::Log
    } else {
        ProbScale::Linear
    }
}

/// Maps an R `lower.tail` boolean to [`TailSide`].
///
/// # Arguments
/// * `lower_tail` - `true` for $P(X \le x)$, `false` for $P(X > x)$.
///
/// # Returns
/// [`TailSide`].
#[must_use]
const fn tail_side(lower_tail: bool) -> TailSide {
    if lower_tail {
        TailSide::Lower
    } else {
        TailSide::Upper
    }
}

/// Bounds-checked parameter buffer accessor (`f64::NAN` fallback).
///
/// # Arguments
/// * `vals` - Recycled parameter buffer.
/// * `idx` - Zero-based parameter slot.
///
/// # Returns
/// Parameter `f64` value.
#[inline]
#[must_use]
fn sv(vals: &[f64], idx: usize) -> f64 {
    vals.get(idx).copied().unwrap_or(f64::NAN)
}

/// Vectorizes an $N$-ary real numerical kernel with R recycling, `NA_real_` vs `NaN` propagation,
/// and `"NaNs produced"` domain warnings.
///
/// # Arguments
/// * `inputs` - Non-empty slice of [`RDouble`] parameter slices.
/// * `primary_attrs` - Optional attributes from the primary argument (preserved when `len == out_len`).
/// * `warns` - Warning accumulator.
/// * `kernel` - Scalar evaluator returning `(result_f64, optional_extra_warning)`.
///
/// # Returns
/// Vectorized `double` [`RVal`].
fn eval_n_ary_dbl(
    inputs: &[&[RDouble]],
    primary_attrs: Option<&RAttrs>,
    warns: &mut Vec<&'static str>,
    kernel: VecKernel<'_>,
) -> RVal {
    if inputs.iter().any(|s| s.is_empty()) {
        return RVal::dbl_vec(Vec::new());
    }
    let out_len = inputs.iter().map(|s| s.len()).max().unwrap_or(0);
    if inputs
        .iter()
        .any(|s| out_len.checked_rem(s.len()).unwrap_or(0) != 0)
    {
        warns.push(RECYCLE_LENGTH_WARNING);
    }
    let mut out = Vec::with_capacity(out_len);
    let mut buf = vec![0.0_f64; inputs.len()];
    let mut nan_warn = false;
    let mut extra_warn: Option<&'static str> = None;

    for idx in 0..out_len {
        let mut saw_na_real = false;
        let mut saw_nan = false;
        for (slot, slice) in buf.iter_mut().zip(inputs.iter()) {
            let elem = slice
                .get(idx.checked_rem(slice.len()).unwrap_or(0))
                .copied()
                .unwrap_or(RDouble::NA);
            if elem.is_na_real() {
                saw_na_real = true;
            } else if elem.is_nan_not_na() {
                saw_nan = true;
            } else {
                *slot = elem.to_f64();
            }
        }
        if saw_na_real {
            out.push(RDouble::NA);
        } else if saw_nan {
            out.push(RDouble::NAN);
        } else {
            let (res, warn_opt) = kernel(&buf);
            if warn_opt.is_some() {
                extra_warn = warn_opt;
            }
            if res.is_nan() {
                nan_warn = true;
                out.push(RDouble::NAN);
            } else {
                out.push(RDouble::from_f64(res));
            }
        }
    }
    if let Some(w) = extra_warn {
        warns.push(w);
    }
    if nan_warn {
        warns.push(NAN_PRODUCED_WARNING);
    }
    let first_len = inputs.first().map_or(0, |s| s.len());
    let attrs = if first_len == out_len {
        primary_attrs.cloned().map_or_default(|mut a| {
            a.class = None;
            a
        })
    } else {
        RAttrs::default()
    };
    RVal::Atomic(Rc::new(VecBox::new(AtomicStorage::Double(out), attrs)))
}

/// Parses R's random-variate `n` argument (`if length(n) > 1` -> `length(n)`, else non-negative integer `n`).
///
/// # Arguments
/// * `n_val` - First argument passed to `r*` or `rmultinom`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Sample count `usize`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] when `n` is empty, `NA`, or negative.
fn parse_rng_count(n_val: &RVal, warns: &mut Vec<&'static str>) -> RookResult<usize> {
    let raw_len = usize::try_from(n_val.r_len_u64()).unwrap_or(0);
    if raw_len > 1 {
        return Ok(raw_len);
    }
    let ints = to_int_vec(n_val, warns)?;
    let n_i32 = ints
        .first()
        .and_then(|ri| ri.to_finite_i32())
        .ok_or_else(|| rt_err("invalid arguments"))?;
    usize::try_from(n_i32).map_err(|_| rt_err("invalid arguments"))
}

/// Evaluates `count` recycled random variate draws, synchronizing `.GlobalEnv$.Random.seed`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `n_val` - Sample size [`RVal`].
/// * `params` - Parameter slices recycled across draws.
/// * `as_integer` - When `true`, returns `integer` storage whenever all finite draws fit in `i32`.
/// * `warns` - Warning accumulator.
/// * `draw_fn` - Single-variate generator callback.
///
/// # Returns
/// Drawn [`RVal`] (`integer` or `double` vector).
///
/// # Errors
/// Propagates invalid `n`, empty parameter vectors, or `.Random.seed` errors.
fn eval_rng_draws(
    vm: &mut Vm,
    n_val: &RVal,
    params: &[&[RDouble]],
    as_integer: bool,
    warns: &mut Vec<&'static str>,
    draw_fn: &mut dyn FnMut(&mut SessionRng, &[f64]) -> f64,
) -> RookResult<RVal> {
    let count = parse_rng_count(n_val, warns)?;
    vm.sync_rng_from_global_seed()?;
    if count == 0 {
        vm.publish_rng_to_global_seed();
        return Ok(if as_integer {
            RVal::int_vec(Vec::new())
        } else {
            RVal::dbl_vec(Vec::new())
        });
    }
    if params.iter().any(|p| p.is_empty()) {
        warns.push(NAS_PRODUCED_WARNING);
        vm.publish_rng_to_global_seed();
        return Ok(if as_integer {
            RVal::int_vec(vec![RInteger::NA; count])
        } else {
            RVal::dbl_vec(vec![RDouble::NA; count])
        });
    }
    let mut raw_out = Vec::with_capacity(count);
    let mut buf = vec![0.0_f64; params.len()];
    let mut nas_produced = false;

    for idx in 0..count {
        let mut any_bad = false;
        for (slot, slice) in buf.iter_mut().zip(params.iter()) {
            let elem = slice
                .get(idx.checked_rem(slice.len()).unwrap_or(0))
                .copied()
                .unwrap_or(RDouble::NA);
            if elem.is_na_or_nan() {
                any_bad = true;
            } else {
                *slot = elem.to_f64();
            }
        }
        let val = if any_bad {
            f64::NAN
        } else {
            draw_fn(&mut vm.rng, &buf)
        };
        if val.is_nan() {
            nas_produced = true;
        }
        raw_out.push(val);
    }
    vm.publish_rng_to_global_seed();
    if nas_produced {
        warns.push(NAS_PRODUCED_WARNING);
    }
    if as_integer {
        let mut ints = Vec::with_capacity(count);
        let mut fits_i32 = true;
        for &v in &raw_out {
            if v.is_nan() {
                ints.push(RInteger::NA);
            } else if let Ok(iv) = format!("{v:.0}").parse::<i32>() {
                ints.push(RInteger::from_raw_abi(iv));
            } else {
                fits_i32 = false;
                break;
            }
        }
        if fits_i32 {
            return Ok(RVal::int_vec(ints));
        }
    }
    let dbls = raw_out
        .into_iter()
        .map(|v| {
            if v.is_nan() {
                RDouble::NA
            } else {
                RDouble::from_f64(v)
            }
        })
        .collect();
    Ok(RVal::dbl_vec(dbls))
}

/// Resolves R's `(rate = 1, scale = 1/rate)` gamma parameterization.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `rate_pos` - Positional slot of `rate`.
/// * `scale_pos` - Positional slot of `scale`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Effective `rate` [`RDouble`] vector.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if both `rate` and `scale` are supplied.
fn extract_gamma_rate(
    args: &[(Option<String>, RVal)],
    rate_pos: usize,
    scale_pos: usize,
    warns: &mut Vec<&'static str>,
) -> RookResult<Vec<RDouble>> {
    let has_rate = has_explicit_arg(args, "rate", rate_pos);
    let has_scale = has_explicit_arg(args, "scale", scale_pos);
    if [has_rate, has_scale].into_iter().all(|b| b) {
        return Err(rt_err("specify 'rate' or 'scale' but not both"));
    }
    if has_scale {
        let scales = req_dbl_arg(args, "scale", scale_pos, warns)?;
        return Ok(scales
            .into_iter()
            .map(|d| {
                if d.is_na_or_nan() {
                    d
                } else {
                    let s = d.to_f64();
                    if s < 0.0 {
                        RDouble::NAN
                    } else {
                        RDouble::from_f64(1.0 / s)
                    }
                }
            })
            .collect());
    }
    opt_dbl_arg(args, "rate", rate_pos, 1.0, warns)
}

/// Resolves R's `(size, prob, mu)` negative-binomial parameterization into `(recycled_size, recycled_prob)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `size_vec` - Parsed `size` vector.
/// * `prob_pos` - Positional slot of `prob`.
/// * `mu_pos` - Positional slot of `mu`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `(size_vec, prob_vec)` pair.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if both or neither of `prob` and `mu` are supplied.
fn extract_nbinom_size_prob(
    args: &[(Option<String>, RVal)],
    size_vec: Vec<RDouble>,
    prob_pos: usize,
    mu_pos: usize,
    warns: &mut Vec<&'static str>,
) -> RookResult<(Vec<RDouble>, Vec<RDouble>)> {
    let has_prob = has_explicit_arg(args, "prob", prob_pos);
    let has_mu = has_explicit_arg(args, "mu", mu_pos);
    if [has_prob, has_mu].into_iter().all(|b| b) {
        return Err(rt_err("'prob' and 'mu' both specified"));
    }
    if has_prob {
        let probs = req_dbl_arg(args, "prob", prob_pos, warns)?;
        return Ok((size_vec, probs));
    }
    if !has_mu {
        return Err(rt_err("argument \"prob\" is missing, with no default"));
    }
    let mus = req_dbl_arg(args, "mu", mu_pos, warns)?;
    if [size_vec.is_empty(), mus.is_empty()].into_iter().any(|b| b) {
        return Ok((Vec::new(), Vec::new()));
    }
    let len = recycle_binary_len(size_vec.len(), mus.len(), warns);
    let mut out_sz = Vec::with_capacity(len);
    let mut out_pr = Vec::with_capacity(len);
    for idx in 0..len {
        let sz = size_vec
            .get(idx.checked_rem(size_vec.len()).unwrap_or(0))
            .copied()
            .unwrap_or(RDouble::NA);
        let mu = mus
            .get(idx.checked_rem(mus.len()).unwrap_or(0))
            .copied()
            .unwrap_or(RDouble::NA);
        out_sz.push(sz);
        if sz.is_na_real() || mu.is_na_real() {
            out_pr.push(RDouble::NA);
        } else if sz.is_nan_not_na() || mu.is_nan_not_na() {
            out_pr.push(RDouble::NAN);
        } else {
            let s_f = sz.to_f64();
            let m_f = mu.to_f64();
            let p_f = if [s_f <= 0.0, m_f < 0.0, !m_f.is_finite()]
                .into_iter()
                .any(|b| b)
            {
                f64::NAN
            } else if [m_f == 0.0, !s_f.is_finite()].into_iter().any(|b| b) {
                1.0
            } else {
                s_f / (s_f + m_f)
            };
            out_pr.push(if p_f.is_nan() {
                RDouble::NAN
            } else {
                RDouble::from_f64(p_f)
            });
        }
    }
    Ok((out_sz, out_pr))
}

/// Extracted parameter vectors and metadata shared across `d<family>`, `p<family>`, `q<family>`, and `r<family>`.
struct DistFamilyParams {
    /// Distribution parameter vectors (slots `1..tail_pos`).
    params: Vec<Vec<RDouble>>,
    /// Whether an explicit `ncp` argument was supplied (for `chisq`, `t`, `f`, `beta`).
    has_ncp: bool,
    /// Positional slot index of `log` (in `d*`) or `lower.tail` (in `p*`/`q*`).
    tail_pos: usize,
    /// Whether `r<family>` returns `integer` storage when draws fit in `i32`.
    r_as_int: bool,
}

/// Extracts distribution parameter vectors shared by `d*`, `p*`, `q*`, and `r*` for any of the 19 standard families.
///
/// # Arguments
/// * `family` - Distribution suffix (`"norm"`, `"gamma"`, `"nbinom"`, etc.).
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// [`DistFamilyParams`] with coerced [`RDouble`] parameter vectors.
///
/// # Errors
/// Propagates missing required parameter or coercion/parameterization errors.
#[allow(clippy::too_many_lines)]
fn extract_dist_family_params(
    family: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<DistFamilyParams> {
    match family {
        "norm" | "unif" | "lnorm" | "cauchy" | "logis" => {
            let (t1, d1, t2, d2) = match family {
                "norm" => ("mean", 0.0, "sd", 1.0),
                "unif" => ("min", 0.0, "max", 1.0),
                "lnorm" => ("meanlog", 0.0, "sdlog", 1.0),
                _ => ("location", 0.0, "scale", 1.0),
            };
            let p1 = opt_dbl_arg(args, t1, 1, d1, warns)?;
            let p2 = opt_dbl_arg(args, t2, 2, d2, warns)?;
            Ok(DistFamilyParams {
                params: vec![p1, p2],
                has_ncp: false,
                tail_pos: 3,
                r_as_int: false,
            })
        }
        "exp" => {
            let p1 = opt_dbl_arg(args, "rate", 1, 1.0, warns)?;
            Ok(DistFamilyParams {
                params: vec![p1],
                has_ncp: false,
                tail_pos: 2,
                r_as_int: false,
            })
        }
        "gamma" => {
            let p1 = req_dbl_arg(args, "shape", 1, warns)?;
            let p2 = extract_gamma_rate(args, 2, 3, warns)?;
            Ok(DistFamilyParams {
                params: vec![p1, p2],
                has_ncp: false,
                tail_pos: 4,
                r_as_int: false,
            })
        }
        "chisq" | "t" => {
            let p1 = req_dbl_arg(args, "df", 1, warns)?;
            let has_ncp = has_explicit_arg(args, "ncp", 2);
            let ncp = opt_dbl_arg(args, "ncp", 2, 0.0, warns)?;
            Ok(DistFamilyParams {
                params: vec![p1, ncp],
                has_ncp,
                tail_pos: 3,
                r_as_int: false,
            })
        }
        "f" | "beta" => {
            let (t1, t2) = if family == "f" {
                ("df1", "df2")
            } else {
                ("shape1", "shape2")
            };
            let p1 = req_dbl_arg(args, t1, 1, warns)?;
            let p2 = req_dbl_arg(args, t2, 2, warns)?;
            let has_ncp = has_explicit_arg(args, "ncp", 3);
            let ncp = opt_dbl_arg(args, "ncp", 3, 0.0, warns)?;
            Ok(DistFamilyParams {
                params: vec![p1, p2, ncp],
                has_ncp,
                tail_pos: 4,
                r_as_int: false,
            })
        }
        "weibull" => {
            let p1 = req_dbl_arg(args, "shape", 1, warns)?;
            let p2 = opt_dbl_arg(args, "scale", 2, 1.0, warns)?;
            Ok(DistFamilyParams {
                params: vec![p1, p2],
                has_ncp: false,
                tail_pos: 3,
                r_as_int: false,
            })
        }
        "binom" | "wilcox" => {
            let is_binom = family == "binom";
            let (t1, t2) = if is_binom {
                ("size", "prob")
            } else {
                ("m", "n")
            };
            let p1 = req_dbl_arg(args, t1, 1, warns)?;
            let p2 = req_dbl_arg(args, t2, 2, warns)?;
            Ok(DistFamilyParams {
                params: vec![p1, p2],
                has_ncp: false,
                tail_pos: 3,
                r_as_int: is_binom,
            })
        }
        "pois" | "geom" | "signrank" => {
            let tag = match family {
                "pois" => "lambda",
                "geom" => "prob",
                _ => "n",
            };
            let p1 = req_dbl_arg(args, tag, 1, warns)?;
            Ok(DistFamilyParams {
                params: vec![p1],
                has_ncp: false,
                tail_pos: 2,
                r_as_int: matches!(family, "pois" | "geom"),
            })
        }
        "nbinom" => {
            let sz_raw = req_dbl_arg(args, "size", 1, warns)?;
            let (p1, p2) = extract_nbinom_size_prob(args, sz_raw, 2, 3, warns)?;
            Ok(DistFamilyParams {
                params: vec![p1, p2],
                has_ncp: false,
                tail_pos: 4,
                r_as_int: true,
            })
        }
        _ => {
            let p1 = req_dbl_arg(args, "m", 1, warns)?;
            let p2 = req_dbl_arg(args, "n", 2, warns)?;
            let p3 = req_dbl_arg(args, "k", 3, warns)?;
            Ok(DistFamilyParams {
                params: vec![p1, p2, p3],
                has_ncp: false,
                tail_pos: 4,
                r_as_int: true,
            })
        }
    }
}

impl Vm {
    /// Synchronizes `self.rng` from `.GlobalEnv$.Random.seed` when an explicit binding exists.
    ///
    /// # Returns
    /// `Ok(())` when `.Random.seed` is absent or valid.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `.Random.seed` is not an `integer` vector or is corrupt.
    pub fn sync_rng_from_global_seed(&mut self) -> RookResult<()> {
        let slot_opt = usize::try_from(Self::GLOBAL_ENV)
            .ok()
            .and_then(|i| self.envs.get(i))
            .and_then(|e| e.bindings.get(".Random.seed").cloned());
        let Some(slot) = slot_opt else {
            return Ok(());
        };
        let VarSlot::Eager(RVal::Atomic(vb)) = slot else {
            return Err(rt_err(".Random.seed is not an integer vector"));
        };
        let AtomicStorage::Integer(ints) = &vb.storage else {
            return Err(rt_err(".Random.seed is not an integer vector"));
        };
        self.rng = SessionRng::from_random_seed_ints(ints)?;
        Ok(())
    }

    /// Publishes `self.rng.to_random_seed_ints()` into `.GlobalEnv$.Random.seed`.
    pub fn publish_rng_to_global_seed(&mut self) {
        let seed_ints = self.rng.to_random_seed_ints();
        self.set_var(
            Self::GLOBAL_ENV,
            ".Random.seed".to_owned(),
            RVal::int_vec(seed_ints),
        );
    }

    /// Dispatches Phase 5.1–5.3 PRNG, special-math, and probability-distribution builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates runtime domain, coercion, or RNG errors.
    pub fn eval_stats_prob_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let mut warns = Vec::new();
        let out = match name {
            "set.seed" | "RNGkind" | "RNGversion" | "sample" | "sample.int" => {
                self.eval_rng_sample_builtin(name, args, &mut warns)?
            }
            "psigamma" | "beta" | "lbeta" | "choose" | "lchoose" | "atan2" | "besselI"
            | "besselJ" | "besselK" | "besselY" => {
                self.eval_special_math_builtin(name, args, &mut warns)?
            }
            "dmultinom" => self.eval_dmultinom_builtin(args, &mut warns)?,
            "rmultinom" => self.eval_rmultinom_builtin(args, &mut warns)?,
            "ptukey" | "qtukey" => self.eval_tukey_builtin(name, args, &mut warns)?,
            "p.adjust" => Self::eval_p_adjust_builtin(args, &mut warns)?,
            _ => self.eval_dpqr_family_builtin(name, args, &mut warns)?,
        };
        self.flush_warnings(warns, env_id)?;
        Ok(out)
    }

    /// Evaluates `set.seed`, `RNGkind`, `RNGversion`, `sample`, and `sample.int`.
    ///
    /// # Arguments
    /// * `name` - PRNG builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates seed, kind, or sampling domain errors.
    fn eval_rng_sample_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        match name {
            "set.seed" => {
                let seed_val = req_arg(args, "seed", 0)?;
                let raw_seed = if matches!(seed_val, RVal::Null) {
                    None
                } else {
                    let ints = to_int_vec(seed_val, warns)?;
                    let s = ints
                        .first()
                        .and_then(|ri| ri.to_finite_i32())
                        .ok_or_else(|| rt_err("supplied seed is not a valid integer"))?;
                    Some(s)
                };
                let kind = opt_str_arg(args, "kind", 1)?
                    .as_deref()
                    .map(RngAlgorithm::from_r_str)
                    .transpose()?;
                let nkind = opt_str_arg(args, "normal.kind", 2)?
                    .as_deref()
                    .map(NormalKind::from_r_str)
                    .transpose()?;
                let skind = opt_str_arg(args, "sample.kind", 3)?
                    .as_deref()
                    .map(SampleKind::from_r_str)
                    .transpose()?;
                self.rng.set_seed(raw_seed, kind, nkind, skind);
                self.mc_stream_seed = None;
                self.publish_rng_to_global_seed();
                Ok(EvalOutput::invis(RVal::Null))
            }
            "RNGkind" => {
                self.sync_rng_from_global_seed()?;
                let kind = opt_str_arg(args, "kind", 0)?
                    .as_deref()
                    .map(RngAlgorithm::from_r_str)
                    .transpose()?;
                let nkind = opt_str_arg(args, "normal.kind", 1)?
                    .as_deref()
                    .map(NormalKind::from_r_str)
                    .transpose()?;
                let skind = opt_str_arg(args, "sample.kind", 2)?
                    .as_deref()
                    .map(SampleKind::from_r_str)
                    .transpose()?;
                let mutated = [kind.is_some(), nkind.is_some(), skind.is_some()]
                    .into_iter()
                    .any(|b| b);
                let prev = self.rng.set_kinds(kind, nkind, skind);
                if mutated {
                    self.publish_rng_to_global_seed();
                }
                let out = RVal::chr_vec(prev.into_iter().map(|s| Some(s.to_owned())).collect());
                Ok(EvalOutput::vis(out))
            }
            "RNGversion" => {
                self.sync_rng_from_global_seed()?;
                let vstr = opt_str_arg(args, "vstr", 0)?
                    .ok_or_else(|| rt_err("argument \"vstr\" is missing, with no default"))?;
                let prev = self.rng.apply_rng_version(&vstr)?;
                self.publish_rng_to_global_seed();
                let out = RVal::chr_vec(prev.into_iter().map(|s| Some(s.to_owned())).collect());
                Ok(EvalOutput::invis(out))
            }
            "sample.int" => self.eval_sample_int_call(args, warns),
            _ => self.eval_sample_call(args, warns),
        }
    }

    /// Evaluates `sample.int(n, size = n, replace = FALSE, prob = NULL, useHash = ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// 1-based `integer` sample [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid `n`, `size`, or `prob` errors.
    fn eval_sample_int_call(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        self.sync_rng_from_global_seed()?;
        let n_dbls = req_dbl_arg(args, "n", 0, warns)?;
        let n_f = n_dbls
            .first()
            .copied()
            .filter(|d| !d.is_na_or_nan())
            .map(RDouble::to_f64)
            .filter(|&f| f.is_finite() && f >= 0.0)
            .ok_or_else(|| rt_err("invalid first argument"))?;
        let n = format!("{:.0}", n_f.floor())
            .parse::<usize>()
            .map_err(|_| rt_err("invalid first argument"))?;
        let size = match arg_opt(args, "size", 1)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            Some(sv) => {
                let s_ints = to_int_vec(sv, warns)?;
                let s_i = s_ints
                    .first()
                    .and_then(|ri| ri.to_finite_i32())
                    .ok_or_else(|| rt_err("invalid 'size' argument"))?;
                usize::try_from(s_i).map_err(|_| rt_err("invalid 'size' argument"))?
            }
            None => n,
        };
        let replace = opt_bool_arg(self, args, "replace", 2, false)?;
        let prob_opt: Option<Vec<f64>> = match arg_opt(args, "prob", 3)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            Some(pv) => {
                let pd = to_dbl_vec(pv, warns)?;
                Some(
                    pd.into_iter()
                        .map(|d| {
                            if d.is_na_or_nan() {
                                f64::NAN
                            } else {
                                d.to_f64()
                            }
                        })
                        .collect(),
                )
            }
            None => None,
        };
        let use_hash: Option<bool> = match arg_opt(args, "useHash", 4)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            Some(hv) => Some(self.eval_scalar_cond(hv)?),
            None => None,
        };
        let indices =
            self.rng
                .sample_int_1based(n, size, replace, prob_opt.as_deref(), use_hash)?;
        self.publish_rng_to_global_seed();
        let ints = indices
            .into_iter()
            .map(|idx1| RInteger::from_raw_abi(i32::try_from(idx1).unwrap_or(i32::MAX)))
            .collect();
        Ok(EvalOutput::vis(RVal::int_vec(ints)))
    }

    /// Evaluates `sample(x, size, replace = FALSE, prob = NULL)` including R's `length(x) == 1` numeric rule.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// Sampled vector/list [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates sampling or subsetting errors.
    fn eval_sample_call(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let x = req_arg(args, "x", 0)?;
        let is_len1_numeric =
            x.r_len_u64() == 1 && matches!(x.typeof_str(), "integer" | "double") && !x.is_object();
        if is_len1_numeric {
            let d0 = to_dbl_vec(x, warns)
                .ok()
                .and_then(|v| v.first().copied())
                .unwrap_or(RDouble::NA);
            if !d0.is_na_or_nan() && d0.to_f64().is_finite() && d0.to_f64() >= 1.0 {
                let mut forwarded = Vec::with_capacity(args.len());
                for (tag, val) in args {
                    let mapped_tag = if tag.as_deref() == Some("x") {
                        Some("n".to_owned())
                    } else {
                        tag.clone()
                    };
                    forwarded.push((mapped_tag, val.clone()));
                }
                return self.eval_sample_int_call(&forwarded, warns);
            }
        }
        let n_pop = usize::try_from(x.r_len_u64()).unwrap_or(0);
        let n_rval = RVal::scalar_int(RInteger::from_raw_abi(
            i32::try_from(n_pop).unwrap_or(i32::MAX),
        ));
        let mut int_args = vec![(Some("n".to_owned()), n_rval)];
        if let Some(sv) = arg_opt(args, "size", 1).filter(|v| !matches!(v, RVal::MissingArg)) {
            int_args.push((Some("size".to_owned()), sv.clone()));
        }
        if let Some(rv) = arg_opt(args, "replace", 2).filter(|v| !matches!(v, RVal::MissingArg)) {
            int_args.push((Some("replace".to_owned()), rv.clone()));
        }
        if let Some(pv) = arg_opt(args, "prob", 3).filter(|v| !matches!(v, RVal::MissingArg)) {
            int_args.push((Some("prob".to_owned()), pv.clone()));
        }
        let idx_val = self.eval_sample_int_call(&int_args, warns)?.value;
        let sampled = eval_subset_single(x, &[idx_val], true, warns)?;
        Ok(EvalOutput::vis(sampled))
    }

    /// Evaluates multi-argument special mathematical functions (`psigamma`, `beta`, `lbeta`,
    /// `choose`, `lchoose`, `atan2`, `besselI`, `besselJ`, `besselK`, `besselY`).
    ///
    /// # Arguments
    /// * `name` - Special math builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// Vectorized `double` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing-argument, coercion, or binary conformability errors.
    fn eval_special_math_builtin(
        &self,
        name: &str,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let res = match name {
            "psigamma" => {
                let x_raw = req_arg(args, "x", 0)?;
                let xs = to_dbl_vec(x_raw, warns)?;
                let derivs = opt_dbl_arg(args, "deriv", 1, 0.0, warns)?;
                eval_n_ary_dbl(&[&xs, &derivs], x_raw.attrs(), warns, &mut |vals| {
                    let xv = vals.first().copied().unwrap_or(f64::NAN);
                    let dv = vals.get(1).copied().unwrap_or(0.0).round();
                    let res = format!("{dv:.0}")
                        .parse::<i32>()
                        .map_or(f64::NAN, |d_i| psigamma_fn(xv, d_i));
                    (res, None)
                })
            }
            "besselI" | "besselK" => {
                let x_raw = req_arg(args, "x", 0)?;
                let xs = to_dbl_vec(x_raw, warns)?;
                let nus = req_dbl_arg(args, "nu", 1, warns)?;
                let scaled = opt_bool_arg(self, args, "expon.scaled", 2, false)?;
                let is_i = name == "besselI";
                eval_n_ary_dbl(&[&xs, &nus], x_raw.attrs(), warns, &mut |vals| {
                    let xv = vals.first().copied().unwrap_or(f64::NAN);
                    let nv = vals.get(1).copied().unwrap_or(f64::NAN);
                    let y = if is_i {
                        bessel_i(xv, nv, scaled)
                    } else {
                        bessel_k(xv, nv, scaled)
                    };
                    (y, None)
                })
            }
            _ => {
                let (t0, t1) = match name {
                    "beta" | "lbeta" => ("a", "b"),
                    "choose" | "lchoose" => ("n", "k"),
                    "atan2" => ("y", "x"),
                    _ => ("x", "nu"),
                };
                let v0 = req_arg(args, t0, 0)?;
                let v1 = req_arg(args, t1, 1)?;
                let a_vec = to_dbl_vec(v0, warns)?;
                let b_vec = to_dbl_vec(v1, warns)?;
                let mut out = eval_n_ary_dbl(&[&a_vec, &b_vec], None, warns, &mut |vals| {
                    let a = vals.first().copied().unwrap_or(f64::NAN);
                    let b = vals.get(1).copied().unwrap_or(f64::NAN);
                    match name {
                        "beta" => (beta_fn(a, b), None),
                        "lbeta" => (lbeta_fn(a, b), None),
                        "choose" => {
                            let (y, non_int) = choose_fn(a, b);
                            (y, non_int.then_some(CHOOSE_NON_INT_WARNING))
                        }
                        "lchoose" => {
                            let (y, non_int) = lchoose_fn(a, b);
                            (y, non_int.then_some(CHOOSE_NON_INT_WARNING))
                        }
                        "atan2" => (atan2_fn(a, b), None),
                        "besselJ" => (bessel_j(a, b), None),
                        _ => (bessel_y(a, b), None),
                    }
                });
                let out_len = usize::try_from(out.r_len_u64()).unwrap_or(0);
                if out_len > 0 {
                    let mut bin_attrs = propagate_binary_attrs(v0, v1, out_len)?;
                    bin_attrs.class = None;
                    if !bin_attrs.is_completely_empty() {
                        let mut dummy = 0_u64;
                        let _ = out.attrs_mut(&mut dummy).map(|at| *at = bin_attrs);
                    }
                }
                out
            }
        };
        Ok(EvalOutput::vis(res))
    }

    /// Evaluates `dmultinom(x, size = NULL, prob, log = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// Scalar density or log-density [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates multinomial domain errors.
    fn eval_dmultinom_builtin(
        &self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let x_vec = req_dbl_arg(args, "x", 0, warns)?;
        let mut size_is_na_real = false;
        let mut size_is_nan = false;
        let size_opt = match arg_opt(args, "size", 1)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            Some(sv) => {
                let sd = to_dbl_vec(sv, warns)?;
                let s0 = sd.first().copied().unwrap_or(RDouble::NA);
                if s0.is_na_real() {
                    size_is_na_real = true;
                    None
                } else if s0.is_nan_not_na() {
                    size_is_nan = true;
                    None
                } else {
                    Some(s0.to_f64())
                }
            }
            None => None,
        };
        let p_vec = req_dbl_arg(args, "prob", 2, warns)?;
        let log_flag = opt_bool_arg(self, args, "log", 3, false)?;
        if size_is_na_real || x_vec.iter().chain(p_vec.iter()).any(|d| d.is_na_real()) {
            return Ok(EvalOutput::vis(RVal::scalar_dbl(RDouble::NA)));
        }
        if size_is_nan || x_vec.iter().chain(p_vec.iter()).any(|d| d.is_nan_not_na()) {
            return Ok(EvalOutput::vis(RVal::scalar_dbl(RDouble::NAN)));
        }
        let counts: Vec<f64> = x_vec.into_iter().map(RDouble::to_f64).collect();
        let probs: Vec<f64> = p_vec.into_iter().map(RDouble::to_f64).collect();
        let val = dmultinom(&counts, size_opt, &probs, prob_scale(log_flag))?;
        Ok(EvalOutput::vis(RVal::scalar_dbl(RDouble::from_f64(val))))
    }

    /// Evaluates `rmultinom(n, size, prob)` returning a `K x n` integer matrix.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// `K x n` integer matrix [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates multinomial domain or RNG state errors.
    fn eval_rmultinom_builtin(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let n_val = req_arg(args, "n", 0)?;
        let n_draws = parse_rng_count(n_val, warns)?;
        let size_val = req_arg(args, "size", 1)?;
        let size_ints = to_int_vec(size_val, warns)?;
        let size_i = size_ints
            .first()
            .and_then(|ri| ri.to_finite_i32())
            .ok_or_else(|| rt_err("invalid 'size' argument"))?;
        let size = usize::try_from(size_i).map_err(|_| rt_err("invalid 'size' argument"))?;
        let prob_val = req_arg(args, "prob", 2)?;
        let p_vec = to_dbl_vec(prob_val, warns)?;
        let probs: Vec<f64> = p_vec
            .into_iter()
            .map(|d| {
                if d.is_na_or_nan() {
                    f64::NAN
                } else {
                    d.to_f64()
                }
            })
            .collect();
        self.sync_rng_from_global_seed()?;
        let draws = rmultinom(&mut self.rng, n_draws, size, &probs)?;
        self.publish_rng_to_global_seed();
        let row_nms = prob_val.attrs().and_then(|a| a.names.clone());
        let dimnames = row_nms.map(|rn| vec![Some(rn), None]);
        Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Integer(draws),
            RAttrs {
                dim: Some(vec![probs.len(), n_draws]),
                dimnames,
                ..RAttrs::default()
            },
        )))))
    }

    /// Evaluates `ptukey(q, nmeans, df, nranges = 1, lower.tail = TRUE, log.p = FALSE)` and `qtukey`.
    ///
    /// # Arguments
    /// * `name` - `"ptukey"` or `"qtukey"`.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// Vectorized `double` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing-argument or coercion errors.
    fn eval_tukey_builtin(
        &self,
        name: &str,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let is_p = name == "ptukey";
        let first_tag = if is_p { "q" } else { "p" };
        let qp = req_dbl_arg(args, first_tag, 0, warns)?;
        let nmeans = req_dbl_arg(args, "nmeans", 1, warns)?;
        let df = req_dbl_arg(args, "df", 2, warns)?;
        let nranges = opt_dbl_arg(args, "nranges", 3, 1.0, warns)?;
        let tail = tail_side(opt_bool_arg(self, args, "lower.tail", 4, true)?);
        let scale = prob_scale(opt_bool_arg(self, args, "log.p", 5, false)?);
        let res = eval_n_ary_dbl(&[&qp, &nmeans, &df, &nranges], None, warns, &mut |v| {
            let x0 = v.first().copied().unwrap_or(f64::NAN);
            let nm = v.get(1).copied().unwrap_or(f64::NAN);
            let d0 = v.get(2).copied().unwrap_or(f64::NAN);
            let nr = v.get(3).copied().unwrap_or(1.0);
            let y = if is_p {
                ptukey(x0, nm, d0, nr, tail, scale)
            } else {
                qtukey(x0, nm, d0, nr, tail, scale)
            };
            (y, None)
        });
        Ok(EvalOutput::vis(res))
    }

    /// Evaluates `p.adjust(p, method = p.adjust.methods, n = length(p))`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// Adjusted `double` vector [`EvalOutput`] preserving `names(p)`.
    ///
    /// # Errors
    /// Propagates invalid `method` or `n < non_na_count` errors.
    fn eval_p_adjust_builtin(
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let p_raw = req_arg(args, "p", 0)?;
        let p_vals = to_dbl_vec(p_raw, warns)?;
        let method_str = opt_str_arg_or(args, "method", 1, "holm")?;
        let method = PAdjustMethod::from_r_str(&method_str)?;
        let n_total =
            match arg_opt(args, "n", 2).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) {
                Some(nv) => {
                    let n_ints = to_int_vec(nv, warns)?;
                    let ni = n_ints
                        .first()
                        .and_then(|ri| ri.to_finite_i32())
                        .ok_or_else(|| rt_err("invalid 'n' argument"))?;
                    usize::try_from(ni).map_err(|_| rt_err("invalid 'n' argument"))?
                }
                None => p_vals.len(),
            };
        let adjusted = p_adjust(&p_vals, method, n_total)?;
        let names = p_raw.attrs().and_then(|a| a.names.clone());
        Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Double(adjusted),
            RAttrs {
                names,
                ..RAttrs::default()
            },
        )))))
    }

    /// Dispatches all 19 standard vectorized `d*/p*/q*/r*` distribution families.
    ///
    /// # Arguments
    /// * `name` - Builtin name (`"dnorm"`, `"pchisq"`, `"qnbinom"`, `"rgamma"`, etc.).
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// Vectorized distribution [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing-argument, parameterization, or RNG errors.
    fn eval_dpqr_family_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let mut chars = name.chars();
        let prefix = chars.next().unwrap_or('d');
        let family = chars.as_str();
        let out = match prefix {
            'r' => self.eval_r_family(family, args, warns)?,
            'd' => self.eval_d_family(family, args, warns)?,
            'p' => self.eval_pq_family(family, true, args, warns)?,
            _ => self.eval_pq_family(family, false, args, warns)?,
        };
        Ok(EvalOutput::vis(out))
    }

    /// Evaluates density/mass `d<family>(x, ..., log = FALSE)` across all 19 standard families.
    ///
    /// # Arguments
    /// * `family` - Family suffix (`"norm"`, `"gamma"`, `"nbinom"`, etc.).
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// Vectorized `double` [`RVal`].
    ///
    /// # Errors
    /// Propagates missing-argument or parameterization errors.
    fn eval_d_family(
        &self,
        family: &str,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult<RVal> {
        let x_raw = req_arg(args, "x", 0)?;
        let xs = to_dbl_vec(x_raw, warns)?;
        let fp = extract_dist_family_params(family, args, warns)?;
        let sc = prob_scale(opt_bool_arg(self, args, "log", fp.tail_pos, false)?);
        let mut inputs: Vec<&[RDouble]> = Vec::with_capacity(fp.params.len().saturating_add(1));
        inputs.push(&xs);
        for p in &fp.params {
            inputs.push(p);
        }
        let has_ncp = fp.has_ncp;
        Ok(eval_n_ary_dbl(&inputs, x_raw.attrs(), warns, &mut |v| {
            let y = match family {
                "norm" => dnorm(sv(v, 0), sv(v, 1), sv(v, 2), sc),
                "unif" => dunif(sv(v, 0), sv(v, 1), sv(v, 2), sc),
                "exp" => dexp(sv(v, 0), sv(v, 1), sc),
                "gamma" => dgamma(sv(v, 0), sv(v, 1), sv(v, 2), sc),
                "chisq" => dchisq(sv(v, 0), sv(v, 1), has_ncp.then_some(sv(v, 2)), sc),
                "t" => dt_dist(sv(v, 0), sv(v, 1), has_ncp.then_some(sv(v, 2)), sc),
                "f" => df_dist(
                    sv(v, 0),
                    sv(v, 1),
                    sv(v, 2),
                    has_ncp.then_some(sv(v, 3)),
                    sc,
                ),
                "beta" => dbeta(
                    sv(v, 0),
                    sv(v, 1),
                    sv(v, 2),
                    has_ncp.then_some(sv(v, 3)),
                    sc,
                ),
                "lnorm" => dlnorm(sv(v, 0), sv(v, 1), sv(v, 2), sc),
                "weibull" => dweibull(sv(v, 0), sv(v, 1), sv(v, 2), sc),
                "cauchy" => dcauchy(sv(v, 0), sv(v, 1), sv(v, 2), sc),
                "logis" => dlogis(sv(v, 0), sv(v, 1), sv(v, 2), sc),
                "binom" => dbinom(sv(v, 0), sv(v, 1), sv(v, 2), sc),
                "pois" => dpois(sv(v, 0), sv(v, 1), sc),
                "geom" => dgeom(sv(v, 0), sv(v, 1), sc),
                "signrank" => dsignrank(sv(v, 0), sv(v, 1), sc),
                "nbinom" => dnbinom(sv(v, 0), sv(v, 1), sv(v, 2), sc),
                "hyper" => dhyper(sv(v, 0), sv(v, 1), sv(v, 2), sv(v, 3), sc),
                _ => dwilcox(sv(v, 0), sv(v, 1), sv(v, 2), sc),
            };
            (y, None)
        }))
    }

    /// Evaluates CDF `p<family>(q, ..., lower.tail = TRUE, log.p = FALSE)` (`is_p = true`) and
    /// quantile `q<family>(p, ..., lower.tail = TRUE, log.p = FALSE)` (`is_p = false`).
    ///
    /// # Arguments
    /// * `family` - Family suffix (`"norm"`, `"gamma"`, `"nbinom"`, etc.).
    /// * `is_p` - `true` for `p*` CDF, `false` for `q*` quantile.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// Vectorized `double` [`RVal`].
    ///
    /// # Errors
    /// Propagates missing-argument or parameterization errors.
    fn eval_pq_family(
        &self,
        family: &str,
        is_p: bool,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult<RVal> {
        let first_tag = if is_p { "q" } else { "p" };
        let qp_raw = req_arg(args, first_tag, 0)?;
        let qp = to_dbl_vec(qp_raw, warns)?;
        let fp = extract_dist_family_params(family, args, warns)?;
        let tl = tail_side(opt_bool_arg(self, args, "lower.tail", fp.tail_pos, true)?);
        let sc = prob_scale(opt_bool_arg(
            self,
            args,
            "log.p",
            fp.tail_pos.saturating_add(1),
            false,
        )?);
        let mut inputs: Vec<&[RDouble]> = Vec::with_capacity(fp.params.len().saturating_add(1));
        inputs.push(&qp);
        for p in &fp.params {
            inputs.push(p);
        }
        let has_ncp = fp.has_ncp;
        Ok(eval_n_ary_dbl(&inputs, qp_raw.attrs(), warns, &mut |v| {
            let y = match (family, is_p) {
                ("norm", true) => pnorm(sv(v, 0), sv(v, 1), sv(v, 2), tl, sc),
                ("norm", false) => qnorm(sv(v, 0), sv(v, 1), sv(v, 2), tl, sc),
                ("unif", true) => punif(sv(v, 0), sv(v, 1), sv(v, 2), tl, sc),
                ("unif", false) => qunif(sv(v, 0), sv(v, 1), sv(v, 2), tl, sc),
                ("exp", true) => pexp(sv(v, 0), sv(v, 1), tl, sc),
                ("exp", false) => qexp(sv(v, 0), sv(v, 1), tl, sc),
                ("gamma", true) => pgamma(sv(v, 0), sv(v, 1), sv(v, 2), tl, sc),
                ("gamma", false) => qgamma(sv(v, 0), sv(v, 1), sv(v, 2), tl, sc),
                ("chisq", true) => pchisq(sv(v, 0), sv(v, 1), has_ncp.then_some(sv(v, 2)), tl, sc),
                ("chisq", false) => qchisq(sv(v, 0), sv(v, 1), has_ncp.then_some(sv(v, 2)), tl, sc),
                ("t", true) => pt_dist(sv(v, 0), sv(v, 1), has_ncp.then_some(sv(v, 2)), tl, sc),
                ("t", false) => qt_dist(sv(v, 0), sv(v, 1), has_ncp.then_some(sv(v, 2)), tl, sc),
                ("f", true) => pf_dist(
                    sv(v, 0),
                    sv(v, 1),
                    sv(v, 2),
                    has_ncp.then_some(sv(v, 3)),
                    tl,
                    sc,
                ),
                ("f", false) => qf_dist(
                    sv(v, 0),
                    sv(v, 1),
                    sv(v, 2),
                    has_ncp.then_some(sv(v, 3)),
                    tl,
                    sc,
                ),
                ("beta", true) => pbeta(
                    sv(v, 0),
                    sv(v, 1),
                    sv(v, 2),
                    has_ncp.then_some(sv(v, 3)),
                    tl,
                    sc,
                ),
                ("beta", false) => qbeta(
                    sv(v, 0),
                    sv(v, 1),
                    sv(v, 2),
                    has_ncp.then_some(sv(v, 3)),
                    tl,
                    sc,
                ),
                ("lnorm", true) => plnorm(sv(v, 0), sv(v, 1), sv(v, 2), tl, sc),
                ("lnorm", false) => qlnorm(sv(v, 0), sv(v, 1), sv(v, 2), tl, sc),
                ("weibull", true) => pweibull(sv(v, 0), sv(v, 1), sv(v, 2), tl, sc),
                ("weibull", false) => qweibull(sv(v, 0), sv(v, 1), sv(v, 2), tl, sc),
                ("cauchy", true) => pcauchy(sv(v, 0), sv(v, 1), sv(v, 2), tl, sc),
                ("cauchy", false) => qcauchy(sv(v, 0), sv(v, 1), sv(v, 2), tl, sc),
                ("logis", true) => plogis(sv(v, 0), sv(v, 1), sv(v, 2), tl, sc),
                ("logis", false) => qlogis(sv(v, 0), sv(v, 1), sv(v, 2), tl, sc),
                ("binom", true) => pbinom(sv(v, 0), sv(v, 1), sv(v, 2), tl, sc),
                ("binom", false) => qbinom(sv(v, 0), sv(v, 1), sv(v, 2), tl, sc),
                ("wilcox", true) => pwilcox(sv(v, 0), sv(v, 1), sv(v, 2), tl, sc),
                ("wilcox", false) => qwilcox(sv(v, 0), sv(v, 1), sv(v, 2), tl, sc),
                ("pois", true) => ppois(sv(v, 0), sv(v, 1), tl, sc),
                ("pois", false) => qpois(sv(v, 0), sv(v, 1), tl, sc),
                ("geom", true) => pgeom(sv(v, 0), sv(v, 1), tl, sc),
                ("geom", false) => qgeom(sv(v, 0), sv(v, 1), tl, sc),
                ("signrank", true) => psignrank(sv(v, 0), sv(v, 1), tl, sc),
                ("signrank", false) => qsignrank(sv(v, 0), sv(v, 1), tl, sc),
                ("nbinom", true) => pnbinom(sv(v, 0), sv(v, 1), sv(v, 2), tl, sc),
                ("nbinom", false) => qnbinom(sv(v, 0), sv(v, 1), sv(v, 2), tl, sc),
                (_, true) => phyper(sv(v, 0), sv(v, 1), sv(v, 2), sv(v, 3), tl, sc),
                (_, false) => qhyper(sv(v, 0), sv(v, 1), sv(v, 2), sv(v, 3), tl, sc),
            };
            (y, None)
        }))
    }

    /// Evaluates random variate `r<family>(n, ...)` across all 19 standard families.
    ///
    /// # Arguments
    /// * `family` - Family suffix (`"norm"`, `"gamma"`, `"nbinom"`, etc.).
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// Drawn `double` or `integer` [`RVal`].
    ///
    /// # Errors
    /// Propagates invalid `n`, missing-argument, parameterization, or `.Random.seed` errors.
    fn eval_r_family(
        &mut self,
        family: &str,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<RVal> {
        let count_tag = if matches!(family, "wilcox" | "signrank" | "hyper") {
            "nn"
        } else {
            "n"
        };
        let n_val = req_arg(args, count_tag, 0)?;
        let fp = extract_dist_family_params(family, args, warns)?;
        let param_refs: Vec<&[RDouble]> = fp.params.iter().map(Vec::as_slice).collect();
        let has_ncp = fp.has_ncp;
        eval_rng_draws(
            self,
            n_val,
            &param_refs,
            fp.r_as_int,
            warns,
            &mut |rng, v| match family {
                "norm" => rnorm(rng, sv(v, 0), sv(v, 1)),
                "unif" => runif(rng, sv(v, 0), sv(v, 1)),
                "exp" => rexp(rng, sv(v, 0)),
                "gamma" => rgamma(rng, sv(v, 0), sv(v, 1)),
                "chisq" => rchisq(rng, sv(v, 0), has_ncp.then_some(sv(v, 1))),
                "t" => rt_dist(rng, sv(v, 0), has_ncp.then_some(sv(v, 1))),
                "f" => rf_dist(rng, sv(v, 0), sv(v, 1), has_ncp.then_some(sv(v, 2))),
                "beta" => rbeta(rng, sv(v, 0), sv(v, 1), has_ncp.then_some(sv(v, 2))),
                "lnorm" => rlnorm(rng, sv(v, 0), sv(v, 1)),
                "weibull" => rweibull(rng, sv(v, 0), sv(v, 1)),
                "cauchy" => rcauchy(rng, sv(v, 0), sv(v, 1)),
                "logis" => rlogis(rng, sv(v, 0), sv(v, 1)),
                "binom" => rbinom(rng, sv(v, 0), sv(v, 1)),
                "pois" => rpois(rng, sv(v, 0)),
                "geom" => rgeom(rng, sv(v, 0)),
                "signrank" => rsignrank(rng, sv(v, 0)),
                "wilcox" => rwilcox(rng, sv(v, 0), sv(v, 1)),
                "nbinom" => rnbinom(rng, sv(v, 0), sv(v, 1)),
                _ => rhyper(rng, sv(v, 0), sv(v, 1), sv(v, 2)),
            },
        )
    }
}
