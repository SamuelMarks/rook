// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Parametric `"htest"` builtins (`t.test`, `var.test`, `prop.test`, `binom.test`, `cor.test`).

use super::{
    AltHypothesis, HtestSpec, build_htest_rval, collect_complete_pairs, collect_finite_sample,
    parse_conf_level,
};
use crate::stats_builtins::{
    arg_opt, opt_bool_arg, opt_dbl_arg, opt_str_arg_or, req_arg, req_dbl_arg,
};
use crate::stats_models::usize_f64;
use crate::stats_numerics::extract_numeric_table;
use rook_core::{ProbScale, RDouble, TailSide};
use rook_eval_core::coerce::to_dbl_vec;
use rook_eval_core::format::deparse_val;
use rook_eval_core::value::{EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_stats::{
    CorMethod, NaUsePolicy, cov_or_cor_matrix, dbinom, pbinom, pchisq, pf_dist, pnorm, pt_dist,
    qbeta, qf_dist, qnorm, qt_dist, var_1d,
};

/// Computes `(t_stat, p_value, ci_lower, ci_upper)` for a Student-$t$ test `(est - null_v) / se`.
///
/// # Arguments
/// * `est` - Point estimate.
/// * `null_v` - Hypothesized value.
/// * `se` - Standard error (`> 0`).
/// * `df` - Degrees of freedom (`> 0`).
/// * `alt` - [`AltHypothesis`].
/// * `level` - Confidence level in `(0, 1)`.
///
/// # Returns
/// `(t_stat, p_value, ci_lo, ci_hi)`.
#[must_use]
fn student_t_pval_and_ci(
    est: f64,
    null_v: f64,
    se: f64,
    df: f64,
    alt: AltHypothesis,
    level: f64,
) -> (f64, f64, f64, f64) {
    let t_stat = (est - null_v) / se;
    let p_val = match alt {
        AltHypothesis::TwoSided => {
            2.0 * pt_dist(-t_stat.abs(), df, None, TailSide::Lower, ProbScale::Linear)
        }
        AltHypothesis::Less => pt_dist(t_stat, df, None, TailSide::Lower, ProbScale::Linear),
        AltHypothesis::Greater => pt_dist(t_stat, df, None, TailSide::Upper, ProbScale::Linear),
    };
    let (ci_lo, ci_hi) = match alt {
        AltHypothesis::TwoSided => {
            let q = qt_dist(
                f64::midpoint(1.0, level),
                df,
                None,
                TailSide::Lower,
                ProbScale::Linear,
            );
            (q.mul_add(-se, est), q.mul_add(se, est))
        }
        AltHypothesis::Less => {
            let q = qt_dist(level, df, None, TailSide::Lower, ProbScale::Linear);
            (f64::NEG_INFINITY, q.mul_add(se, est))
        }
        AltHypothesis::Greater => {
            let q = qt_dist(level, df, None, TailSide::Lower, ProbScale::Linear);
            (q.mul_add(-se, est), f64::INFINITY)
        }
    };
    (t_stat, p_val, ci_lo, ci_hi)
}

/// Evaluates 1-sample or paired Student-$t$ test.
///
/// # Arguments
/// * `x_val` - Primary sample [`RVal`].
/// * `y_opt` - Optional paired second sample [`RVal`].
/// * `paired` - Whether `paired = TRUE` was requested.
/// * `mu0_alt_lvl` - `(mu0, alt, conf_level)` tuple.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// S3 `"htest"` [`EvalOutput`].
///
/// # Errors
/// Propagates missing `y`, insufficient observations, or constant-data errors.
fn eval_one_or_paired_t_test(
    x_val: &RVal,
    y_opt: Option<&RVal>,
    paired: bool,
    mu0_alt_lvl: (f64, AltHypothesis, f64),
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let (mu0, alt, level) = mu0_alt_lvl;
    let (diffs, method_str, est_lbl, null_lbl, dname) = if let Some(yv) = y_opt {
        let (xs, ys) = collect_complete_pairs(x_val, yv, warns)?;
        let ds: Vec<f64> = xs.into_iter().zip(ys).map(|(a, b)| a - b).collect();
        (
            ds,
            "Paired t-test".to_owned(),
            "mean difference",
            "mean difference",
            "x and y".to_owned(),
        )
    } else {
        if paired {
            return Err(rt_err("'y' is missing for paired test").into());
        }
        (
            collect_finite_sample(x_val, warns)?,
            "One Sample t-test".to_owned(),
            "mean of x",
            "mean",
            deparse_val(x_val),
        )
    };
    let n = diffs.len();
    if n < 2 {
        return Err(rt_err("not enough 'x' observations").into());
    }
    let nf = usize_f64(n);
    let mean = diffs.iter().copied().sum::<f64>() / nf;
    let var = diffs.iter().map(|&v| (v - mean) * (v - mean)).sum::<f64>() / (nf - 1.0);
    let se = (var / nf).sqrt();
    if se <= 0.0 {
        return Err(rt_err("data are essentially constant").into());
    }
    let df = nf - 1.0;
    let (t_stat, p_val, ci_lo, ci_hi) = student_t_pval_and_ci(mean, mu0, se, df, alt, level);
    Ok(EvalOutput::vis(build_htest_rval(HtestSpec {
        statistic: Some(("t", t_stat)),
        parameters: vec![("df", df)],
        p_value: p_val,
        conf_int: Some((ci_lo, ci_hi, level)),
        estimates: vec![(est_lbl, mean)],
        null_value: Some((null_lbl, mu0)),
        alternative: Some(alt),
        method: method_str,
        data_name: dname,
        extras: Vec::new(),
    })))
}

/// Evaluates 1-sample, paired, Welch 2-sample, and pooled 2-sample `t.test`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// S3 `"htest"` [`EvalOutput`].
///
/// # Errors
/// Propagates insufficient observations, constant data, or invalid parameter errors.
pub fn eval_t_test(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let x_val = req_arg(args, "x", 0)?;
    let y_opt = arg_opt(args, "y", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let alt_str = opt_str_arg_or(args, "alternative", 2, "two.sided")?;
    let alt = AltHypothesis::from_r_str(&alt_str)?;
    let mu0 = opt_dbl_arg(args, "mu", 3, 0.0, warns)?
        .first()
        .copied()
        .map_or(0.0, RDouble::to_f64);
    let paired = opt_bool_arg(vm, args, "paired", 4, false)?;
    let var_equal = opt_bool_arg(vm, args, "var.equal", 5, false)?;
    let level = parse_conf_level(args, 6, warns)?;

    let Some(yv) = y_opt.filter(|_| !paired) else {
        return eval_one_or_paired_t_test(x_val, y_opt, paired, (mu0, alt, level), warns);
    };

    let xs = collect_finite_sample(x_val, warns)?;
    let ys = collect_finite_sample(yv, warns)?;
    if [xs.len() < 2, ys.len() < 2].into_iter().any(|b| b) {
        return Err(rt_err("not enough observations in 'x' or 'y'").into());
    }
    let nx = usize_f64(xs.len());
    let ny = usize_f64(ys.len());
    let mx = xs.iter().copied().sum::<f64>() / nx;
    let my = ys.iter().copied().sum::<f64>() / ny;
    let vx = xs.iter().map(|&v| (v - mx) * (v - mx)).sum::<f64>() / (nx - 1.0);
    let vy = ys.iter().map(|&v| (v - my) * (v - my)).sum::<f64>() / (ny - 1.0);

    let (se, df, method_str) = if var_equal {
        let df_p = nx + ny - 2.0;
        let vp = ((nx - 1.0).mul_add(vx, (ny - 1.0) * vy)) / df_p;
        (
            (vp * (1.0 / nx + 1.0 / ny)).sqrt(),
            df_p,
            " Two Sample t-test".to_owned(),
        )
    } else {
        let sx = vx / nx;
        let sy = vy / ny;
        let se_w = (sx + sy).sqrt();
        let df_w = ((sx + sy) * (sx + sy)) / ((sx * sx) / (nx - 1.0) + (sy * sy) / (ny - 1.0));
        (se_w, df_w, "Welch Two Sample t-test".to_owned())
    };
    if se <= 0.0 {
        return Err(rt_err("data are essentially constant").into());
    }
    let diff = mx - my;
    let (t_stat, p_val, ci_lo, ci_hi) = student_t_pval_and_ci(diff, mu0, se, df, alt, level);
    Ok(EvalOutput::vis(build_htest_rval(HtestSpec {
        statistic: Some(("t", t_stat)),
        parameters: vec![("df", df)],
        p_value: p_val,
        conf_int: Some((ci_lo, ci_hi, level)),
        estimates: vec![("mean of x", mx), ("mean of y", my)],
        null_value: Some(("difference in means", mu0)),
        alternative: Some(alt),
        method: method_str,
        data_name: "x and y".to_owned(),
        extras: Vec::new(),
    })))
}

/// Evaluates two-sample variance $F$-test `var.test(x, y, ratio = 1, alternative, conf.level)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// S3 `"htest"` [`EvalOutput`].
///
/// # Errors
/// Propagates insufficient observations, zero variance, or non-positive `ratio` errors.
pub fn eval_var_test(args: &[(Option<String>, RVal)], warns: &mut Vec<&'static str>) -> FlowResult {
    let x_val = req_arg(args, "x", 0)?;
    let y_val = req_arg(args, "y", 1)?;
    let ratio = opt_dbl_arg(args, "ratio", 2, 1.0, warns)?
        .first()
        .copied()
        .map_or(1.0, RDouble::to_f64);
    if [!ratio.is_finite(), ratio <= 0.0].into_iter().any(|b| b) {
        return Err(rt_err("'ratio' must be a single positive number").into());
    }
    let alt = AltHypothesis::from_r_str(&opt_str_arg_or(args, "alternative", 3, "two.sided")?)?;
    let level = parse_conf_level(args, 4, warns)?;
    let xs: Vec<RDouble> = collect_finite_sample(x_val, warns)?
        .into_iter()
        .map(RDouble::from_f64)
        .collect();
    let ys: Vec<RDouble> = collect_finite_sample(y_val, warns)?
        .into_iter()
        .map(RDouble::from_f64)
        .collect();
    if [xs.len() < 2, ys.len() < 2].into_iter().any(|b| b) {
        return Err(rt_err("not enough observations in 'x' or 'y'").into());
    }
    let vx = var_1d(&xs, true).to_f64();
    let vy = var_1d(&ys, true).to_f64();
    if vy <= 0.0 {
        return Err(rt_err("zero variance in 'y'").into());
    }
    let df_x = usize_f64(xs.len().saturating_sub(1));
    let df_y = usize_f64(ys.len().saturating_sub(1));
    let est = vx / vy;
    let f_stat = est / ratio;
    let p_lo = pf_dist(f_stat, df_x, df_y, None, TailSide::Lower, ProbScale::Linear);
    let p_hi = pf_dist(f_stat, df_x, df_y, None, TailSide::Upper, ProbScale::Linear);
    let p_val = match alt {
        AltHypothesis::Less => p_lo,
        AltHypothesis::Greater => p_hi,
        AltHypothesis::TwoSided => (2.0 * p_lo.min(p_hi)).min(1.0),
    };
    let (ci_lo, ci_hi) = match alt {
        AltHypothesis::Less => (
            0.0,
            est / qf_dist(
                1.0 - level,
                df_x,
                df_y,
                None,
                TailSide::Lower,
                ProbScale::Linear,
            ),
        ),
        AltHypothesis::Greater => (
            est / qf_dist(level, df_x, df_y, None, TailSide::Lower, ProbScale::Linear),
            f64::INFINITY,
        ),
        AltHypothesis::TwoSided => {
            let a2 = 0.5 * (1.0 - level);
            let q_lo = qf_dist(a2, df_x, df_y, None, TailSide::Lower, ProbScale::Linear);
            let q_hi = qf_dist(
                1.0 - a2,
                df_x,
                df_y,
                None,
                TailSide::Lower,
                ProbScale::Linear,
            );
            (est / q_hi, est / q_lo)
        }
    };
    Ok(EvalOutput::vis(build_htest_rval(HtestSpec {
        statistic: Some(("F", f_stat)),
        parameters: vec![("num df", df_x), ("denom df", df_y)],
        p_value: p_val,
        conf_int: Some((ci_lo, ci_hi, level)),
        estimates: vec![("ratio of variances", est)],
        null_value: Some(("ratio of variances", ratio)),
        alternative: Some(alt),
        method: "F test to compare two variances".to_owned(),
        data_name: "x and y".to_owned(),
        extras: Vec::new(),
    })))
}

/// Computes Wilson-score (1-sample) or Wald-Yates (2-sample) confidence interval for `prop.test`.
///
/// # Arguments
/// * `p_hats` - Sample proportions.
/// * `ns` - Sample trial totals.
/// * `has_explicit_p` - Whether explicit null `p` was supplied.
/// * `alt` - [`AltHypothesis`].
/// * `level` - Confidence level in `(0, 1)`.
/// * `correct` - Whether Yates continuity correction is enabled.
///
/// # Returns
/// Optional `(lower, upper, level)` confidence interval.
#[must_use]
fn compute_prop_test_ci(
    p_hats: &[f64],
    ns: &[f64],
    has_explicit_p: bool,
    alt: AltHypothesis,
    level: f64,
    correct: bool,
) -> Option<(f64, f64, f64)> {
    let k = p_hats.len();
    let z_alpha = match alt {
        AltHypothesis::TwoSided => qnorm(
            f64::midpoint(1.0, level),
            0.0,
            1.0,
            TailSide::Lower,
            ProbScale::Linear,
        ),
        AltHypothesis::Less | AltHypothesis::Greater => {
            qnorm(level, 0.0, 1.0, TailSide::Lower, ProbScale::Linear)
        }
    };
    if k == 1 {
        let ph = p_hats.first().copied().unwrap_or(0.5);
        let n0 = ns.first().copied().unwrap_or(1.0);
        let z22n = z_alpha * z_alpha / (2.0 * n0);
        let y_c = if correct { 0.5 / n0 } else { 0.0 };
        let p_l = (ph - y_c).max(0.0);
        let p_u = (ph + y_c).min(1.0);
        let den_w = 2.0_f64.mul_add(z22n, 1.0);
        let lo = if p_l <= 0.0 || alt == AltHypothesis::Less {
            0.0
        } else {
            let rad = ((p_l * (1.0 - p_l) / n0) + z22n / (2.0 * n0)).sqrt();
            z_alpha.mul_add(-rad, p_l + z22n) / den_w
        };
        let hi = if p_u >= 1.0 || alt == AltHypothesis::Greater {
            1.0
        } else {
            let rad = ((p_u * (1.0 - p_u) / n0) + z22n / (2.0 * n0)).sqrt();
            z_alpha.mul_add(rad, p_u + z22n) / den_w
        };
        Some((lo.clamp(0.0, 1.0), hi.clamp(0.0, 1.0), level))
    } else if k == 2 && !has_explicit_p {
        let ph0 = p_hats.first().copied().unwrap_or(0.0);
        let ph1 = p_hats.get(1).copied().unwrap_or(0.0);
        let n0 = ns.first().copied().unwrap_or(1.0);
        let n1 = ns.get(1).copied().unwrap_or(1.0);
        let se = (ph0 * (1.0 - ph0) / n0 + ph1 * (1.0 - ph1) / n1).sqrt();
        let yc = if correct {
            f64::midpoint(1.0 / n0, 1.0 / n1)
        } else {
            0.0
        };
        let diff = ph0 - ph1;
        let lo = if alt == AltHypothesis::Less {
            -1.0
        } else {
            (z_alpha.mul_add(-se, diff) - yc).max(-1.0)
        };
        let hi = if alt == AltHypothesis::Greater {
            1.0
        } else {
            (z_alpha.mul_add(se, diff) + yc).min(1.0)
        };
        Some((lo, hi, level))
    } else {
        None
    }
}

/// Extracts `(xs, ns)` count and trial vectors for `prop.test`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `(xs, ns)` vectors.
///
/// # Errors
/// Propagates missing or non-conformable count/trial errors.
fn extract_prop_test_counts(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult<(Vec<f64>, Vec<f64>)> {
    let x_raw = req_arg(args, "x", 0)?;
    let (xs, ns): (Vec<f64>, Vec<f64>) = if x_raw
        .attrs()
        .and_then(|a| a.dim.as_ref())
        .is_some_and(|d| d.len() == 2 && d.get(1).copied().unwrap_or(0) == 2)
    {
        let xt = extract_numeric_table(x_raw, warns)?;
        let succ: Vec<f64> = xt
            .data
            .iter()
            .take(xt.nrows)
            .copied()
            .map(RDouble::to_f64)
            .collect();
        let fail: Vec<f64> = xt
            .data
            .iter()
            .skip(xt.nrows)
            .take(xt.nrows)
            .copied()
            .map(RDouble::to_f64)
            .collect();
        let tot = succ.iter().zip(fail.iter()).map(|(&s, &f)| s + f).collect();
        (succ, tot)
    } else {
        let sx: Vec<f64> = to_dbl_vec(x_raw, warns)?
            .into_iter()
            .map(RDouble::to_f64)
            .collect();
        let sn: Vec<f64> = req_dbl_arg(args, "n", 1, warns)?
            .into_iter()
            .map(RDouble::to_f64)
            .collect();
        (sx, sn)
    };
    let k = xs.len();
    if [
        k == 0,
        ns.len() != k,
        xs.iter()
            .zip(ns.iter())
            .any(|(&x, &n)| !x.is_finite() || !n.is_finite() || x < 0.0 || n <= 0.0 || x > n),
    ]
    .into_iter()
    .any(|b| b)
    {
        return Err(rt_err("invalid counts 'x' and 'n' in prop.test").into());
    }
    Ok((xs, ns))
}

/// Evaluates 1-sample Wilson score and $k$-sample Pearson `prop.test`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// S3 `"htest"` [`EvalOutput`].
///
/// # Errors
/// Propagates invalid counts, probabilities, or $>2$-group one-sided errors.
pub fn eval_prop_test(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let (xs, ns) = extract_prop_test_counts(args, warns)?;
    let k = xs.len();
    let alt = AltHypothesis::from_r_str(&opt_str_arg_or(args, "alternative", 3, "two.sided")?)?;
    if k > 2 && alt != AltHypothesis::TwoSided {
        return Err(rt_err("alternative must be \"two.sided\" when more than 2 groups").into());
    }
    let level = parse_conf_level(args, 4, warns)?;
    let correct = opt_bool_arg(vm, args, "correct", 5, true)?;
    let p_arg_opt: Option<Vec<f64>> = if let Some(pv) =
        arg_opt(args, "p", 2).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        let ps: Vec<f64> = to_dbl_vec(pv, warns)?
            .into_iter()
            .map(RDouble::to_f64)
            .collect();
        if ps.len() != k || ps.iter().any(|&p| !p.is_finite() || p <= 0.0 || p >= 1.0) {
            return Err(rt_err("elements of 'p' must be in (0, 1) matching length(x)").into());
        }
        Some(ps)
    } else {
        None
    };

    let p_hats: Vec<f64> = xs.iter().zip(ns.iter()).map(|(&x, &n)| x / n).collect();
    let p_nulls: Vec<f64> = p_arg_opt.clone().unwrap_or_else(|| {
        if k == 1 {
            vec![0.5]
        } else {
            vec![xs.iter().copied().sum::<f64>() / ns.iter().copied().sum::<f64>(); k]
        }
    });
    let yates = if correct && k == 1 {
        0.5
    } else if correct && k == 2 && p_arg_opt.is_none() {
        let (n0, n1) = (
            ns.first().copied().unwrap_or(1.0),
            ns.get(1).copied().unwrap_or(1.0),
        );
        let delta =
            (p_hats.first().copied().unwrap_or(0.0) - p_hats.get(1).copied().unwrap_or(0.0)).abs();
        0.5_f64.min(delta / (1.0 / n0 + 1.0 / n1))
    } else {
        0.0
    };

    let mut chi2 = 0.0_f64;
    for i in 0..k {
        let (xi, ni) = (
            xs.get(i).copied().unwrap_or(0.0),
            ns.get(i).copied().unwrap_or(1.0),
        );
        let ei = ni * p_nulls.get(i).copied().unwrap_or(0.5);
        let diff = ((xi - ei).abs() - yates.min((xi - ei).abs())).max(0.0);
        chi2 += (diff * diff) / ei + (diff * diff) / (ni - ei).max(1e-15);
    }
    let df = usize_f64(if p_arg_opt.is_some() {
        k
    } else {
        k.saturating_sub(1).max(1)
    });
    let p_val = if (k == 1 || (k == 2 && p_arg_opt.is_none())) && alt != AltHypothesis::TwoSided {
        let ph0 = p_hats.first().copied().unwrap_or(0.0);
        let dir = ph0
            - if k == 1 {
                p_nulls.first().copied().unwrap_or(0.5)
            } else {
                p_hats.get(1).copied().unwrap_or(0.0)
            };
        let side = if alt == AltHypothesis::Less {
            TailSide::Lower
        } else {
            TailSide::Upper
        };
        pnorm(chi2.sqrt().copysign(dir), 0.0, 1.0, side, ProbScale::Linear)
    } else {
        pchisq(chi2, df, None, TailSide::Upper, ProbScale::Linear)
    };
    let ci = compute_prop_test_ci(&p_hats, &ns, p_arg_opt.is_some(), alt, level, correct);
    let ests = if k == 1 {
        vec![("p", p_hats.first().copied().unwrap_or(0.0))]
    } else {
        p_hats.into_iter().map(|ph| ("prop", ph)).collect()
    };
    Ok(EvalOutput::vis(build_htest_rval(HtestSpec {
        statistic: Some(("X-squared", chi2)),
        parameters: vec![("df", df)],
        p_value: p_val,
        conf_int: ci,
        estimates: ests,
        null_value: (k == 1).then(|| ("p", p_nulls.first().copied().unwrap_or(0.5))),
        alternative: Some(alt),
        method: format!("{k}-sample test for equality of proportions"),
        data_name: "x out of n".to_owned(),
        extras: Vec::new(),
    })))
}

/// Evaluates exact Clopper-Pearson `binom.test(x, n, p = 0.5, alternative, conf.level)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// S3 `"htest"` [`EvalOutput`].
///
/// # Errors
/// Propagates invalid `x`, `n`, or `p` errors.
pub fn eval_binom_test(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let xv = req_dbl_arg(args, "x", 0, warns)?;
    let (x_s, n_t) = if xv.len() == 2 {
        let s = xv.first().copied().map_or(0.0, RDouble::to_f64);
        (s, s + xv.get(1).copied().map_or(0.0, RDouble::to_f64))
    } else {
        let s = xv.first().copied().map_or(f64::NAN, RDouble::to_f64);
        let n = req_dbl_arg(args, "n", 1, warns)?
            .first()
            .copied()
            .map_or(f64::NAN, RDouble::to_f64);
        (s, n)
    };
    if !x_s.is_finite()
        || !n_t.is_finite()
        || x_s < 0.0
        || n_t <= 0.0
        || x_s > n_t
        || (x_s - x_s.round()).abs() > 1e-7
        || (n_t - n_t.round()).abs() > 1e-7
    {
        return Err(rt_err("invalid 'x' or 'n' in binom.test").into());
    }
    let (x_f, n_f) = (x_s.round(), n_t.round());
    let p0 = opt_dbl_arg(args, "p", 2, 0.5, warns)?
        .first()
        .copied()
        .map_or(0.5, RDouble::to_f64);
    if !p0.is_finite() || !(0.0..=1.0).contains(&p0) {
        return Err(rt_err("'p' must be a single number between 0 and 1").into());
    }
    let alt = AltHypothesis::from_r_str(&opt_str_arg_or(args, "alternative", 3, "two.sided")?)?;
    let level = parse_conf_level(args, 4, warns)?;

    let p_val = match alt {
        AltHypothesis::Less => pbinom(x_f, n_f, p0, TailSide::Lower, ProbScale::Linear),
        AltHypothesis::Greater => pbinom(x_f - 1.0, n_f, p0, TailSide::Upper, ProbScale::Linear),
        AltHypothesis::TwoSided => {
            if (p0 - 0.0).abs() == 0.0 {
                f64::from(u8::from((x_f - 0.0).abs() == 0.0))
            } else if (p0 - 1.0).abs() == 0.0 {
                f64::from(u8::from((x_f - n_f).abs() == 0.0))
            } else {
                let d_obs = dbinom(x_f, n_f, p0, ProbScale::Linear) * (1.0 + 1e-7);
                let n_u = format!("{n_f:.0}").parse::<usize>().unwrap_or(0);
                (0..=n_u)
                    .map(|k| dbinom(usize_f64(k), n_f, p0, ProbScale::Linear))
                    .filter(|&dk| dk <= d_obs)
                    .sum::<f64>()
                    .min(1.0)
            }
        }
    };
    let alpha = if alt == AltHypothesis::TwoSided {
        0.5 * (1.0 - level)
    } else {
        1.0 - level
    };
    let ci_lo = if alt == AltHypothesis::Less || (x_f - 0.0).abs() == 0.0 {
        0.0
    } else {
        qbeta(
            alpha,
            x_f,
            n_f - x_f + 1.0,
            None,
            TailSide::Lower,
            ProbScale::Linear,
        )
    };
    let ci_hi = if alt == AltHypothesis::Greater || (x_f - n_f).abs() == 0.0 {
        1.0
    } else {
        qbeta(
            1.0 - alpha,
            x_f + 1.0,
            n_f - x_f,
            None,
            TailSide::Lower,
            ProbScale::Linear,
        )
    };
    Ok(EvalOutput::vis(build_htest_rval(HtestSpec {
        statistic: Some(("number of successes", x_f)),
        parameters: vec![("number of trials", n_f)],
        p_value: p_val,
        conf_int: Some((ci_lo, ci_hi, level)),
        estimates: vec![("probability of success", x_f / n_f)],
        null_value: Some(("probability of success", p0)),
        alternative: Some(alt),
        method: "Exact binomial test".to_owned(),
        data_name: "x and n".to_owned(),
        extras: Vec::new(),
    })))
}

/// Evaluates Pearson product-moment `cor.test` with Fisher-$z$ confidence interval.
///
/// # Arguments
/// * `n` - Complete pair count (`>= 3`).
/// * `r_est` - Sample Pearson correlation.
/// * `alt` - [`AltHypothesis`].
/// * `level` - Confidence level in `(0, 1)`.
///
/// # Returns
/// S3 `"htest"` [`EvalOutput`].
#[must_use]
fn eval_pearson_cor_test(n: usize, r_est: f64, alt: AltHypothesis, level: f64) -> EvalOutput {
    let nf = usize_f64(n);
    let df = nf - 2.0;
    let denom = r_est.mul_add(-r_est, 1.0).max(1e-30).sqrt();
    let t_stat = r_est * df.sqrt() / denom;
    let p_val = match alt {
        AltHypothesis::TwoSided => {
            2.0 * pt_dist(-t_stat.abs(), df, None, TailSide::Lower, ProbScale::Linear)
        }
        AltHypothesis::Less => pt_dist(t_stat, df, None, TailSide::Lower, ProbScale::Linear),
        AltHypothesis::Greater => pt_dist(t_stat, df, None, TailSide::Upper, ProbScale::Linear),
    };
    let ci = (n >= 4).then(|| {
        let z = r_est.clamp(-0.999_999_999, 0.999_999_999).atanh();
        let sigma = 1.0 / (nf - 3.0).sqrt();
        let (zlo, zhi) = match alt {
            AltHypothesis::Less => (
                f64::NEG_INFINITY,
                sigma.mul_add(
                    qnorm(level, 0.0, 1.0, TailSide::Lower, ProbScale::Linear),
                    z,
                ),
            ),
            AltHypothesis::Greater => (
                sigma.mul_add(
                    -qnorm(level, 0.0, 1.0, TailSide::Lower, ProbScale::Linear),
                    z,
                ),
                f64::INFINITY,
            ),
            AltHypothesis::TwoSided => {
                let q = qnorm(
                    f64::midpoint(1.0, level),
                    0.0,
                    1.0,
                    TailSide::Lower,
                    ProbScale::Linear,
                );
                (sigma.mul_add(-q, z), sigma.mul_add(q, z))
            }
        };
        (zlo.tanh(), zhi.tanh(), level)
    });
    EvalOutput::vis(build_htest_rval(HtestSpec {
        statistic: Some(("t", t_stat)),
        parameters: vec![("df", df)],
        p_value: p_val,
        conf_int: ci,
        estimates: vec![("cor", r_est)],
        null_value: Some(("correlation", 0.0)),
        alternative: Some(alt),
        method: "Pearson's product-moment correlation".to_owned(),
        data_name: "x and y".to_owned(),
        extras: Vec::new(),
    }))
}

/// Evaluates `cor.test(x, y, alternative, method = c("pearson", "kendall", "spearman"), conf.level)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// S3 `"htest"` [`EvalOutput`].
///
/// # Errors
/// Propagates `< 3` finite pairs or unrecognized `method` errors.
pub fn eval_cor_test(args: &[(Option<String>, RVal)], warns: &mut Vec<&'static str>) -> FlowResult {
    let (x_val, y_val) = (req_arg(args, "x", 0)?, req_arg(args, "y", 1)?);
    let alt = AltHypothesis::from_r_str(&opt_str_arg_or(args, "alternative", 2, "two.sided")?)?;
    let method = CorMethod::from_r_str(&opt_str_arg_or(args, "method", 3, "pearson")?)?;
    let level = parse_conf_level(args, 5, warns)?;
    let (xs, ys) = collect_complete_pairs(x_val, y_val, warns)?;
    let n = xs.len();
    if n < 3 {
        return Err(rt_err("not enough finite observations in cor.test").into());
    }
    let nf = usize_f64(n);
    let x_rd: Vec<RDouble> = xs.iter().copied().map(RDouble::from_f64).collect();
    let y_rd: Vec<RDouble> = ys.iter().copied().map(RDouble::from_f64).collect();
    let r_est = cov_or_cor_matrix(
        (&x_rd, n, 1),
        Some((&y_rd, 1)),
        NaUsePolicy::Everything,
        method,
        true,
    )
    .ok()
    .and_then(|(_, _, v)| v.first().copied())
    .map_or(0.0, RDouble::to_f64);

    match method {
        CorMethod::Pearson => Ok(eval_pearson_cor_test(n, r_est, alt, level)),
        CorMethod::Spearman => {
            let s_stat = (nf * nf).mul_add(nf, -nf) * (1.0 - r_est) / 6.0;
            let df = nf - 2.0;
            let t_stat = r_est * df.sqrt() / r_est.mul_add(-r_est, 1.0).max(1e-30).sqrt();
            let p_val = match alt {
                AltHypothesis::TwoSided => {
                    2.0 * pt_dist(-t_stat.abs(), df, None, TailSide::Lower, ProbScale::Linear)
                }
                AltHypothesis::Less => {
                    pt_dist(t_stat, df, None, TailSide::Lower, ProbScale::Linear)
                }
                AltHypothesis::Greater => {
                    pt_dist(t_stat, df, None, TailSide::Upper, ProbScale::Linear)
                }
            };
            Ok(EvalOutput::vis(build_htest_rval(HtestSpec {
                statistic: Some(("S", s_stat)),
                parameters: Vec::new(),
                p_value: p_val,
                conf_int: None,
                estimates: vec![("rho", r_est)],
                null_value: Some(("rho", 0.0)),
                alternative: Some(alt),
                method: "Spearman's rank correlation rho".to_owned(),
                data_name: "x and y".to_owned(),
                extras: Vec::new(),
            })))
        }
        CorMethod::Kendall => {
            let mut s_score = 0.0_f64;
            for i in 0..n {
                for j in i.saturating_add(1)..n {
                    let prod = (xs.get(i).copied().unwrap_or(0.0)
                        - xs.get(j).copied().unwrap_or(0.0))
                        * (ys.get(i).copied().unwrap_or(0.0) - ys.get(j).copied().unwrap_or(0.0));
                    s_score += if prod > 0.0 {
                        1.0
                    } else if prod < 0.0 {
                        -1.0
                    } else {
                        0.0
                    };
                }
            }
            let z = s_score
                / (nf * (nf - 1.0) * 2.0_f64.mul_add(nf, 5.0) / 18.0)
                    .max(1e-30)
                    .sqrt();
            let p_val = match alt {
                AltHypothesis::TwoSided => {
                    2.0 * pnorm(-z.abs(), 0.0, 1.0, TailSide::Lower, ProbScale::Linear)
                }
                AltHypothesis::Less => pnorm(z, 0.0, 1.0, TailSide::Lower, ProbScale::Linear),
                AltHypothesis::Greater => pnorm(z, 0.0, 1.0, TailSide::Upper, ProbScale::Linear),
            };
            Ok(EvalOutput::vis(build_htest_rval(HtestSpec {
                statistic: Some(("z", z)),
                parameters: Vec::new(),
                p_value: p_val,
                conf_int: None,
                estimates: vec![("tau", r_est)],
                null_value: Some(("tau", 0.0)),
                alternative: Some(alt),
                method: "Kendall's rank correlation tau".to_owned(),
                data_name: "x and y".to_owned(),
                extras: Vec::new(),
            })))
        }
    }
}
