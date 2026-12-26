// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Vectorized `d/p/q/r` continuous, discrete, and nonparametric probability distributions.

use super::{
    eval_n_ary_dbl, eval_rng_draws, has_explicit_arg, opt_bool_arg, opt_dbl_arg, prob_scale,
    req_arg, req_dbl_arg, sv, tail_side,
};
use rook_core::{ProbScale, RDouble, TailSide};
use rook_error::RookResult;
use rook_eval_core::arith::recycle_binary_len;
use rook_eval_core::coerce::to_dbl_vec;
use rook_eval_core::value::{EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_stats::{
    dbeta, dbinom, dcauchy, dchisq, dexp, df_dist, dgamma, dgeom, dhyper, dlnorm, dlogis, dnbinom,
    dnorm, dpois, dsignrank, dt_dist, dunif, dweibull, dwilcox, pbeta, pbinom, pcauchy, pchisq,
    pexp, pf_dist, pgamma, pgeom, phyper, plnorm, plogis, pnbinom, pnorm, ppois, psignrank,
    pt_dist, punif, pweibull, pwilcox, qbeta, qbinom, qcauchy, qchisq, qexp, qf_dist, qgamma,
    qgeom, qhyper, qlnorm, qlogis, qnbinom, qnorm, qpois, qsignrank, qt_dist, qunif, qweibull,
    qwilcox, rbeta, rbinom, rcauchy, rchisq, rexp, rf_dist, rgamma, rgeom, rhyper, rlnorm, rlogis,
    rnbinom, rnorm, rpois, rsignrank, rt_dist, runif, rweibull, rwilcox,
};

/// Extracted parameter vectors and metadata shared across `d*`, `p*`, `q*`, and `r*`.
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

/// Resolves R's `(size, prob, mu)` negative-binomial parameterization into `(size, prob)`.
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

/// Extracts parameters for continuous distribution families (`norm`, `unif`, `exp`, `gamma`, etc.).
///
/// # Arguments
/// * `family` - Continuous distribution suffix.
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Some(DistFamilyParams)` when `family` is continuous, or `None` for discrete families.
///
/// # Errors
/// Propagates missing required parameter or coercion errors.
fn extract_continuous_family_params(
    family: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<Option<DistFamilyParams>> {
    let out = match family {
        "norm" | "unif" | "lnorm" | "cauchy" | "logis" => {
            let (t1, d1, t2, d2) = match family {
                "norm" => ("mean", 0.0, "sd", 1.0),
                "unif" => ("min", 0.0, "max", 1.0),
                "lnorm" => ("meanlog", 0.0, "sdlog", 1.0),
                _ => ("location", 0.0, "scale", 1.0),
            };
            DistFamilyParams {
                params: vec![
                    opt_dbl_arg(args, t1, 1, d1, warns)?,
                    opt_dbl_arg(args, t2, 2, d2, warns)?,
                ],
                has_ncp: false,
                tail_pos: 3,
                r_as_int: false,
            }
        }
        "exp" => DistFamilyParams {
            params: vec![opt_dbl_arg(args, "rate", 1, 1.0, warns)?],
            has_ncp: false,
            tail_pos: 2,
            r_as_int: false,
        },
        "gamma" => DistFamilyParams {
            params: vec![
                req_dbl_arg(args, "shape", 1, warns)?,
                extract_gamma_rate(args, 2, 3, warns)?,
            ],
            has_ncp: false,
            tail_pos: 4,
            r_as_int: false,
        },
        "chisq" | "t" => {
            let p1 = req_dbl_arg(args, "df", 1, warns)?;
            let has_ncp = has_explicit_arg(args, "ncp", 2);
            let ncp = opt_dbl_arg(args, "ncp", 2, 0.0, warns)?;
            DistFamilyParams {
                params: vec![p1, ncp],
                has_ncp,
                tail_pos: 3,
                r_as_int: false,
            }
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
            DistFamilyParams {
                params: vec![p1, p2, ncp],
                has_ncp,
                tail_pos: 4,
                r_as_int: false,
            }
        }
        "weibull" => DistFamilyParams {
            params: vec![
                req_dbl_arg(args, "shape", 1, warns)?,
                opt_dbl_arg(args, "scale", 2, 1.0, warns)?,
            ],
            has_ncp: false,
            tail_pos: 3,
            r_as_int: false,
        },
        _ => return Ok(None),
    };
    Ok(Some(out))
}

/// Extracts distribution parameter vectors shared by `d*`, `p*`, `q*`, and `r*` across 19 families.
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
fn extract_dist_family_params(
    family: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<DistFamilyParams> {
    if let Some(cont) = extract_continuous_family_params(family, args, warns)? {
        return Ok(cont);
    }
    match family {
        "binom" | "wilcox" => {
            let is_binom = family == "binom";
            let (t1, t2) = if is_binom {
                ("size", "prob")
            } else {
                ("m", "n")
            };
            Ok(DistFamilyParams {
                params: vec![
                    req_dbl_arg(args, t1, 1, warns)?,
                    req_dbl_arg(args, t2, 2, warns)?,
                ],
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
            Ok(DistFamilyParams {
                params: vec![req_dbl_arg(args, tag, 1, warns)?],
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
        _ => Ok(DistFamilyParams {
            params: vec![
                req_dbl_arg(args, "m", 1, warns)?,
                req_dbl_arg(args, "n", 2, warns)?,
                req_dbl_arg(args, "k", 3, warns)?,
            ],
            has_ncp: false,
            tail_pos: 4,
            r_as_int: true,
        }),
    }
}

/// Dispatches all 19 standard vectorized `d*/p*/q*/r*` distribution families.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin name (`"dnorm"`, `"pchisq"`, `"qnbinom"`, `"rgamma"`, etc.).
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Vectorized distribution [`EvalOutput`].
///
/// # Errors
/// Propagates missing-argument, parameterization, or RNG errors.
pub fn eval_dpqr_family_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let mut chars = name.chars();
    let prefix = chars.next().unwrap_or('d');
    let family = chars.as_str();
    let out = match prefix {
        'r' => eval_r_family(vm, family, args, warns)?,
        'd' => eval_d_family(vm, family, args, warns)?,
        'p' => eval_pq_family(vm, family, true, args, warns)?,
        _ => eval_pq_family(vm, family, false, args, warns)?,
    };
    Ok(EvalOutput::vis(out))
}

/// Evaluates density/mass `d<family>(x, ..., log = FALSE)` across all 19 standard families.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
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
    vm: &Vm,
    family: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let x_raw = req_arg(args, "x", 0)?;
    let xs = to_dbl_vec(x_raw, warns)?;
    let fp = extract_dist_family_params(family, args, warns)?;
    let sc = prob_scale(opt_bool_arg(vm, args, "log", fp.tail_pos, false)?);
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

/// Evaluates scalar `p*` (`is_p = true`) or `q*` (`is_p = false`) for continuous distribution families.
///
/// # Arguments
/// * `family` - Continuous family suffix.
/// * `is_p` - `true` for CDF, `false` for quantile.
/// * `has_ncp` - Whether explicit noncentrality was supplied.
/// * `tl` - [`TailSide`].
/// * `sc` - [`ProbScale`].
/// * `v` - Parameter slice.
///
/// # Returns
/// `Some(f64)` for continuous families, `None` for discrete families.
#[must_use]
fn eval_continuous_pq_scalar(
    family: &str,
    is_p: bool,
    has_ncp: bool,
    tl: TailSide,
    sc: ProbScale,
    v: &[f64],
) -> Option<f64> {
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
        _ => return None,
    };
    Some(y)
}

/// Evaluates CDF `p<family>` (`is_p = true`) and quantile `q<family>` (`is_p = false`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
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
    vm: &Vm,
    family: &str,
    is_p: bool,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let first_tag = if is_p { "q" } else { "p" };
    let qp_raw = req_arg(args, first_tag, 0)?;
    let qp = to_dbl_vec(qp_raw, warns)?;
    let fp = extract_dist_family_params(family, args, warns)?;
    let tl = tail_side(opt_bool_arg(vm, args, "lower.tail", fp.tail_pos, true)?);
    let sc = prob_scale(opt_bool_arg(
        vm,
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
        if let Some(cont) = eval_continuous_pq_scalar(family, is_p, has_ncp, tl, sc, v) {
            return (cont, None);
        }
        let y = match (family, is_p) {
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
/// * `vm` - Active [`Vm`].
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
    vm: &mut Vm,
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
        vm,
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
