// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic `PRNG`, special math, and `d/p/q/r` probability distribution builtins.

/// Vectorized `d/p/q/r` continuous, discrete, and nonparametric probability distributions.
///
pub mod dpqr_dispatch;
/// Deterministic `PRNG` seeding, discrete sampling, special math, `Tukey`, and `p.adjust`.
///
pub mod rng_special;

pub use dpqr_dispatch::eval_dpqr_family_builtin;
pub use rng_special::{
    eval_dmultinom_builtin, eval_p_adjust_builtin, eval_rmultinom_builtin, eval_rng_sample_builtin,
    eval_special_math_builtin, eval_tukey_builtin,
};

use rook_core::{ProbScale, RDouble, RInteger, TailSide};
use rook_error::RookResult;
use rook_eval_core::coerce::{to_chr_vec, to_dbl_vec, to_int_vec};
use rook_eval_core::value::{AtomicStorage, FlowResult, RAttrs, RVal, VecBox, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_core::kernels::{NAN_PRODUCED_WARNING, RECYCLE_LENGTH_WARNING};
use rook_rt_stats::SessionRng;
use std::rc::Rc;

/// Warning message emitted when random variate generators encounter invalid parameter domains.
pub(super) const NAS_PRODUCED_WARNING: &str = "NAs produced";

/// Scalar numerical evaluation kernel for [`eval_n_ary_dbl`].
pub(super) type VecKernel<'a> = &'a mut dyn FnMut(&[f64]) -> (f64, Option<&'static str>);

/// Looks up an argument by `tag` or unnamed `pos`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `tag` - Formal parameter name.
/// * `pos` - 0-based positional index among unnamed arguments.
///
/// # Returns
/// Optional reference to matched [`RVal`].
#[must_use]
pub fn arg_opt<'a>(args: &'a [(Option<String>, RVal)], tag: &str, pos: usize) -> Option<&'a RVal> {
    Vm::arg_by_tag_or_pos(args, tag, pos)
}

/// Returns `true` when `args` explicitly supplies non-missing argument `tag` (or unnamed `pos`).
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `tag` - Formal parameter name.
/// * `pos` - 0-based positional index among unnamed arguments.
///
/// # Returns
/// `true` iff the argument is present and not [`RVal::MissingArg`].
#[must_use]
pub fn has_explicit_arg(args: &[(Option<String>, RVal)], tag: &str, pos: usize) -> bool {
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
pub fn req_arg<'a>(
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
pub fn as_chr_slice(val: &RVal) -> Option<&[Option<String>]> {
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
pub fn req_dbl_arg(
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
pub fn opt_dbl_arg(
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
pub fn opt_bool_arg(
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
pub fn opt_str_arg(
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
pub fn opt_str_arg_or(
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
pub(super) const fn prob_scale(log_flag: bool) -> ProbScale {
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
pub(super) const fn tail_side(lower_tail: bool) -> TailSide {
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
pub(super) fn sv(vals: &[f64], idx: usize) -> f64 {
    vals.get(idx).copied().unwrap_or(f64::NAN)
}

/// Vectorizes an $N$-ary real numerical kernel with R recycling and `NA_real_` vs `NaN` rules.
///
/// # Arguments
/// * `inputs` - Non-empty slice of [`RDouble`] parameter slices.
/// * `primary_attrs` - Optional attributes from the primary argument (preserved when `len == out_len`).
/// * `warns` - Warning accumulator.
/// * `kernel` - Scalar evaluator returning `(result_f64, optional_extra_warning)`.
///
/// # Returns
/// Vectorized `double` [`RVal`].
pub(super) fn eval_n_ary_dbl(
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

/// Parses R's random-variate `n` argument (`length(n) > 1` -> `length(n)`, else non-negative `n`).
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
pub(super) fn parse_rng_count(n_val: &RVal, warns: &mut Vec<&'static str>) -> RookResult<usize> {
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

/// Packages raw `f64` variate draws into an `integer` (when `as_integer` fits `i32`) or `double` [`RVal`].
///
/// # Arguments
/// * `raw_out` - Drawn `f64` variates (`NaN` marks `NA`).
/// * `as_integer` - Prefer `integer` vector storage when all finite draws fit in `i32`.
///
/// # Returns
/// Atomic `integer` or `double` [`RVal`].
#[must_use]
fn finalize_rng_draws(raw_out: Vec<f64>, as_integer: bool) -> RVal {
    if as_integer {
        let mut ints = Vec::with_capacity(raw_out.len());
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
            return RVal::int_vec(ints);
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
    RVal::dbl_vec(dbls)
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
pub(super) fn eval_rng_draws(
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
    Ok(finalize_rng_draws(raw_out, as_integer))
}

/// Returns `true` if `name` is a `PRNG`, special-math, or `d/p/q/r` probability builtin.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` when handled by [`eval_stats_prob_builtin`].
#[must_use]
pub fn is_stats_prob_builtin(name: &str) -> bool {
    matches!(
        name,
        "set.seed"
            | "RNGkind"
            | "RNGversion"
            | "sample"
            | "sample.int"
            | "psigamma"
            | "beta"
            | "lbeta"
            | "choose"
            | "lchoose"
            | "atan2"
            | "besselI"
            | "besselJ"
            | "besselK"
            | "besselY"
            | "dnorm"
            | "pnorm"
            | "qnorm"
            | "rnorm"
            | "dunif"
            | "punif"
            | "qunif"
            | "runif"
            | "dexp"
            | "pexp"
            | "qexp"
            | "rexp"
            | "dgamma"
            | "pgamma"
            | "qgamma"
            | "rgamma"
            | "dchisq"
            | "pchisq"
            | "qchisq"
            | "rchisq"
            | "dt"
            | "pt"
            | "qt"
            | "rt"
            | "df"
            | "pf"
            | "qf"
            | "rf"
            | "dbeta"
            | "pbeta"
            | "qbeta"
            | "rbeta"
            | "dlnorm"
            | "plnorm"
            | "qlnorm"
            | "rlnorm"
            | "dweibull"
            | "pweibull"
            | "qweibull"
            | "rweibull"
            | "dcauchy"
            | "pcauchy"
            | "qcauchy"
            | "rcauchy"
            | "dlogis"
            | "plogis"
            | "qlogis"
            | "rlogis"
            | "dbinom"
            | "pbinom"
            | "qbinom"
            | "rbinom"
            | "dpois"
            | "ppois"
            | "qpois"
            | "rpois"
            | "dgeom"
            | "pgeom"
            | "qgeom"
            | "rgeom"
            | "dnbinom"
            | "pnbinom"
            | "qnbinom"
            | "rnbinom"
            | "dhyper"
            | "phyper"
            | "qhyper"
            | "rhyper"
            | "dmultinom"
            | "rmultinom"
            | "dwilcox"
            | "pwilcox"
            | "qwilcox"
            | "rwilcox"
            | "dsignrank"
            | "psignrank"
            | "qsignrank"
            | "rsignrank"
            | "ptukey"
            | "qtukey"
            | "p.adjust"
    )
}

/// Dispatches `PRNG`, special-math, and probability-distribution builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin function name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// [`rook_eval_core::value::EvalOutput`].
///
/// # Errors
/// Propagates runtime domain, coercion, or RNG errors.
pub fn eval_stats_prob_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let mut warns = Vec::new();
    let out = match name {
        "set.seed" | "RNGkind" | "RNGversion" | "sample" | "sample.int" => {
            eval_rng_sample_builtin(vm, name, args, &mut warns)?
        }
        "psigamma" | "beta" | "lbeta" | "choose" | "lchoose" | "atan2" | "besselI" | "besselJ"
        | "besselK" | "besselY" => eval_special_math_builtin(vm, name, args, &mut warns)?,
        "dmultinom" => eval_dmultinom_builtin(vm, args, &mut warns)?,
        "rmultinom" => eval_rmultinom_builtin(vm, args, &mut warns)?,
        "ptukey" | "qtukey" => eval_tukey_builtin(vm, name, args, &mut warns)?,
        "p.adjust" => eval_p_adjust_builtin(args, &mut warns)?,
        _ => eval_dpqr_family_builtin(vm, name, args, &mut warns)?,
    };
    vm.flush_warnings(warns, env_id)?;
    Ok(out)
}
