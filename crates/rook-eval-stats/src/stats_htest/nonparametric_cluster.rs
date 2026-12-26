// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Nonparametric tests (`wilcox`, `ks`, `chisq`, `fisher`, `shapiro`) and `kmeans` clustering.

use super::{
    AltHypothesis, HtestSpec, build_htest_rval, collect_complete_pairs, collect_finite_sample,
    cross_tabulate_two_vectors, fisher_hyper_probs, hartigan_wong_pass, kolmogorov_two_sided_surv,
    nearest_center_idx, parse_conf_level, recompute_batch_centers, shapiro_wilk_royston,
    solve_fisher_log_or, sq_dist_row_center, tie_correction_sum, update_centers_transfer,
};
use crate::stats_builtins::{arg_opt, opt_bool_arg, opt_dbl_arg, opt_str_arg_or, req_arg};
use crate::stats_models::usize_f64;
use crate::stats_numerics::extract_numeric_table;
use core::fmt::Write as _;
use rook_core::{ProbScale, RDouble, RInteger, TailSide};
use rook_eval_core::arrays::dense_to_rval;
use rook_eval_core::coerce::{to_dbl_vec, to_int_vec};
use rook_eval_core::format::{deparse_val, format_rval_for_print};
use rook_eval_core::value::{EvalOutput, FlowResult, ListBox, RAttrs, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_linalg::DenseMatrix;
use rook_rt_stats::{SessionRng, average_ranks_finite, pchisq, pnorm, psignrank, pwilcox};
use std::rc::Rc;

/// Evaluates normal-approximation directional $p$-value with optional continuity correction.
///
/// # Arguments
/// * `diff` - Centered rank statistic `stat - mean`.
/// * `var` - Variance under null hypothesis.
/// * `alt` - [`AltHypothesis`].
/// * `correct` - Whether `0.5` continuity correction is applied.
///
/// # Returns
/// Asymptotic $p$-value in `[0, 1]`.
#[must_use]
fn wilcox_normal_approx_pval(diff: f64, var: f64, alt: AltHypothesis, correct: bool) -> f64 {
    let cc = if correct {
        match alt {
            AltHypothesis::TwoSided => 0.5_f64.copysign(diff),
            AltHypothesis::Greater => 0.5,
            AltHypothesis::Less => -0.5,
        }
    } else {
        0.0
    };
    let z = (diff - cc) / var.max(1e-30).sqrt();
    match alt {
        AltHypothesis::Less => pnorm(z, 0.0, 1.0, TailSide::Lower, ProbScale::Linear),
        AltHypothesis::Greater => pnorm(z, 0.0, 1.0, TailSide::Upper, ProbScale::Linear),
        AltHypothesis::TwoSided => {
            2.0 * pnorm(-z.abs(), 0.0, 1.0, TailSide::Lower, ProbScale::Linear)
        }
    }
}

/// Evaluates 1-sample or paired Wilcoxon signed-rank test.
///
/// # Arguments
/// * `raw_d` - Shifted finite differences `x - mu0` or `x - y - mu0`.
/// * `mu0` - Hypothesized location shift.
/// * `alt` - [`AltHypothesis`].
/// * `exact_opt` - Explicit `exact` flag (`None` selects `n < 50`).
/// * `correct` - Continuity correction flag.
///
/// # Returns
/// S3 `"htest"` [`EvalOutput`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] when all differences are zero.
fn eval_wilcox_signed_rank(
    raw_d: Vec<f64>,
    mu0: f64,
    alt: AltHypothesis,
    exact_opt: Option<bool>,
    correct: bool,
) -> FlowResult {
    let had_zeros = raw_d.contains(&0.0);
    let nz: Vec<f64> = raw_d.into_iter().filter(|&d| d != 0.0).collect();
    if nz.is_empty() {
        return Err(rt_err("cannot compute wilcox.test p-value with all zero differences").into());
    }
    let abs_d: Vec<f64> = nz.iter().map(|&d| d.abs()).collect();
    let ranks = average_ranks_finite(&abs_d);
    let v_stat: f64 = nz
        .iter()
        .zip(ranks.iter())
        .filter(|&(&d, _)| d > 0.0)
        .map(|(_, &r)| r)
        .sum();
    let (tie_sum, has_ties) = tie_correction_sum(&abs_d);
    let (n, nf) = (nz.len(), usize_f64(nz.len()));
    let p_val = if exact_opt.unwrap_or(n < 50) && !has_ties && !had_zeros {
        let max_v = nf * (nf + 1.0) * 0.5;
        match alt {
            AltHypothesis::Less => psignrank(v_stat, nf, TailSide::Lower, ProbScale::Linear),
            AltHypothesis::Greater => {
                psignrank(v_stat - 1.0, nf, TailSide::Upper, ProbScale::Linear)
            }
            AltHypothesis::TwoSided => {
                let tail_q = if v_stat > 0.5 * max_v {
                    max_v - v_stat
                } else {
                    v_stat
                };
                (2.0 * psignrank(tail_q, nf, TailSide::Lower, ProbScale::Linear)).min(1.0)
            }
        }
    } else {
        let mean_v = nf * (nf + 1.0) * 0.25;
        let var_v = nf * (nf + 1.0) * 2.0_f64.mul_add(nf, 1.0) / 24.0 - tie_sum / 48.0;
        wilcox_normal_approx_pval(v_stat - mean_v, var_v, alt, correct)
    };
    Ok(EvalOutput::vis(build_htest_rval(HtestSpec {
        statistic: Some(("V", v_stat)),
        parameters: Vec::new(),
        p_value: p_val,
        conf_int: None,
        estimates: Vec::new(),
        null_value: Some(("location", mu0)),
        alternative: Some(alt),
        method: "Wilcoxon signed rank test".to_owned(),
        data_name: "x".to_owned(),
        extras: Vec::new(),
    })))
}

/// Evaluates 1-sample signed-rank and 2-sample Mann-Whitney-Wilcoxon `wilcox.test`.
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
/// Propagates empty sample, all-zero differences, or coercion errors.
pub fn eval_wilcox_test(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let x_val = req_arg(args, "x", 0)?;
    let y_opt = arg_opt(args, "y", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let alt = AltHypothesis::from_r_str(&opt_str_arg_or(args, "alternative", 2, "two.sided")?)?;
    let mu0 = opt_dbl_arg(args, "mu", 3, 0.0, warns)?
        .first()
        .copied()
        .map_or(0.0, RDouble::to_f64);
    let paired = opt_bool_arg(vm, args, "paired", 4, false)?;
    let exact_opt =
        match arg_opt(args, "exact", 5).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) {
            Some(ev) => Some(vm.eval_scalar_cond(ev)?),
            None => None,
        };
    let correct = opt_bool_arg(vm, args, "correct", 6, true)?;

    let Some(yv) = y_opt.filter(|_| !paired) else {
        let raw_d = if let Some(yv) = y_opt {
            let (xs, ys) = collect_complete_pairs(x_val, yv, warns)?;
            xs.into_iter().zip(ys).map(|(a, b)| a - b - mu0).collect()
        } else if paired {
            return Err(rt_err("'y' is missing for paired wilcox.test").into());
        } else {
            collect_finite_sample(x_val, warns)?
                .into_iter()
                .map(|v| v - mu0)
                .collect()
        };
        return eval_wilcox_signed_rank(raw_d, mu0, alt, exact_opt, correct);
    };

    let xs: Vec<f64> = collect_finite_sample(x_val, warns)?
        .into_iter()
        .map(|v| v - mu0)
        .collect();
    let ys = collect_finite_sample(yv, warns)?;
    if xs.is_empty() || ys.is_empty() {
        return Err(rt_err("not enough observations in 'x' or 'y'").into());
    }
    let (nx, ny) = (xs.len(), ys.len());
    let (nxf, nyf) = (usize_f64(nx), usize_f64(ny));
    let mut pooled = Vec::with_capacity(nx.saturating_add(ny));
    pooled.extend(&xs);
    pooled.extend(&ys);
    let ranks = average_ranks_finite(&pooled);
    let w_stat = (nxf * (nxf + 1.0)).mul_add(-0.5, ranks.iter().take(nx).copied().sum::<f64>());
    let (tie_sum, has_ties) = tie_correction_sum(&pooled);
    let p_val = if exact_opt.unwrap_or(nx < 50 && ny < 50) && !has_ties {
        let max_w = nxf * nyf;
        match alt {
            AltHypothesis::Less => pwilcox(w_stat, nxf, nyf, TailSide::Lower, ProbScale::Linear),
            AltHypothesis::Greater => {
                pwilcox(w_stat - 1.0, nxf, nyf, TailSide::Upper, ProbScale::Linear)
            }
            AltHypothesis::TwoSided => {
                let tail_q = if w_stat > 0.5 * max_w {
                    max_w - w_stat
                } else {
                    w_stat
                };
                (2.0 * pwilcox(tail_q, nxf, nyf, TailSide::Lower, ProbScale::Linear)).min(1.0)
            }
        }
    } else {
        let n_tot = nxf + nyf;
        let var_w = (nxf * nyf / 12.0) * (n_tot + 1.0 - tie_sum / (n_tot * (n_tot - 1.0)).max(1.0));
        wilcox_normal_approx_pval(f64::mul_add(0.5 * nxf, -nyf, w_stat), var_w, alt, correct)
    };
    Ok(EvalOutput::vis(build_htest_rval(HtestSpec {
        statistic: Some(("W", w_stat)),
        parameters: Vec::new(),
        p_value: p_val,
        conf_int: None,
        estimates: Vec::new(),
        null_value: Some(("location shift", mu0)),
        alternative: Some(alt),
        method: "Wilcoxon rank sum test".to_owned(),
        data_name: "x and y".to_owned(),
        extras: Vec::new(),
    })))
}

/// Evaluates 2-D contingency-table Pearson `chisq.test`.
///
/// # Arguments
/// * `obs` - Observed count matrix (`rows >= 2`, `cols >= 2`).
/// * `correct` - Whether Yates continuity correction is enabled on `2 x 2` tables.
///
/// # Returns
/// S3 `"htest"` [`EvalOutput`].
///
/// # Errors
/// Propagates negative counts or zero marginal sum errors.
fn eval_chisq_2d(obs: &DenseMatrix, correct: bool) -> FlowResult {
    if obs.data.iter().any(|&v| !v.is_finite() || v < 0.0) {
        return Err(rt_err("all entries of 'x' must be nonnegative and finite").into());
    }
    let (nr, nc) = (obs.rows, obs.cols);
    let (mut row_sums, mut col_sums, mut total) = (vec![0.0_f64; nr], vec![0.0_f64; nc], 0.0_f64);
    for r in 0..nr {
        for c in 0..nc {
            let v = obs.get(r, c);
            let _ = row_sums.get_mut(r).map(|s| *s += v);
            let _ = col_sums.get_mut(c).map(|s| *s += v);
            total += v;
        }
    }
    if total <= 0.0 {
        return Err(rt_err("at least one entry of 'x' must be positive").into());
    }
    let is_2x2_yates = correct && nr == 2 && nc == 2;
    let (mut exp_mat, mut res_mat, mut chi2) = (
        DenseMatrix::zeros(nr, nc),
        DenseMatrix::zeros(nr, nc),
        0.0_f64,
    );
    for r in 0..nr {
        for c in 0..nc {
            let e_rc = row_sums.get(r).copied().unwrap_or(0.0)
                * col_sums.get(c).copied().unwrap_or(0.0)
                / total;
            if e_rc <= 0.0 {
                return Err(rt_err("zero marginal sum in contingency table").into());
            }
            let o_rc = obs.get(r, c);
            exp_mat.set(r, c, e_rc);
            res_mat.set(r, c, (o_rc - e_rc) / e_rc.sqrt());
            let yates = if is_2x2_yates {
                (o_rc - e_rc).abs().min(0.5)
            } else {
                0.0
            };
            let diff = (o_rc - e_rc).abs() - yates;
            chi2 += (diff * diff) / e_rc;
        }
    }
    let df = usize_f64(nr.saturating_sub(1).saturating_mul(nc.saturating_sub(1)));
    let p_val = pchisq(chi2, df, None, TailSide::Upper, ProbScale::Linear);
    let title = if is_2x2_yates {
        "Pearson's Chi-squared test with Yates' continuity correction"
    } else {
        "Pearson's Chi-squared test"
    };
    let extras = vec![
        ("observed", dense_to_rval(obs, None)),
        ("expected", dense_to_rval(&exp_mat, None)),
        ("residuals", dense_to_rval(&res_mat, None)),
    ];
    Ok(EvalOutput::vis(build_htest_rval(HtestSpec {
        statistic: Some(("X-squared", chi2)),
        parameters: vec![("df", df)],
        p_value: p_val,
        conf_int: None,
        estimates: Vec::new(),
        null_value: None,
        alternative: None,
        method: title.to_owned(),
        data_name: "x".to_owned(),
        extras,
    })))
}

/// Evaluates 1-D goodness-of-fit and 2-D contingency-table Pearson `chisq.test`.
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
/// Propagates negative counts, zero marginals, or invalid probability vector errors.
pub fn eval_chisq_test(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let x_val = req_arg(args, "x", 0)?;
    let y_opt = arg_opt(args, "y", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let correct = opt_bool_arg(vm, args, "correct", 2, true)?;
    let is_mat_2d = x_val.attrs().and_then(|a| a.dim.as_ref()).is_some_and(|d| {
        d.len() == 2 && d.first().copied().unwrap_or(0) >= 2 && d.get(1).copied().unwrap_or(0) >= 2
    });
    if let Some(yv) = y_opt {
        return eval_chisq_2d(&cross_tabulate_two_vectors(x_val, yv)?, correct);
    } else if is_mat_2d {
        return eval_chisq_2d(
            &extract_numeric_table(x_val, warns)?.into_dense_matrix(),
            correct,
        );
    }

    let obs: Vec<f64> = to_dbl_vec(x_val, warns)?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    if obs.len() < 2 || obs.iter().any(|&v| !v.is_finite() || v < 0.0) {
        return Err(rt_err("'x' must have >= 2 nonnegative finite entries").into());
    }
    let total: f64 = obs.iter().copied().sum();
    if total <= 0.0 {
        return Err(rt_err("at least one entry of 'x' must be positive").into());
    }
    let k = obs.len();
    let probs: Vec<f64> = if let Some(pv) =
        arg_opt(args, "p", 3).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        let ps: Vec<f64> = to_dbl_vec(pv, warns)?
            .into_iter()
            .map(RDouble::to_f64)
            .collect();
        let rescale = opt_bool_arg(vm, args, "rescale.p", 4, false)?;
        if ps.len() != k || ps.iter().any(|&v| !v.is_finite() || v <= 0.0) {
            return Err(rt_err("'p' must have positive probabilities matching length(x)").into());
        }
        let p_sum: f64 = ps.iter().copied().sum();
        if rescale {
            ps.into_iter().map(|v| v / p_sum).collect()
        } else if (p_sum - 1.0).abs() > 1e-7 {
            return Err(rt_err("probabilities must sum to 1").into());
        } else {
            ps
        }
    } else {
        vec![1.0 / usize_f64(k); k]
    };
    let exp: Vec<f64> = probs.into_iter().map(|p| total * p).collect();
    let chi2: f64 = obs
        .iter()
        .zip(exp.iter())
        .map(|(&o, &e)| (o - e) * (o - e) / e)
        .sum();
    let df = usize_f64(k.saturating_sub(1));
    let p_val = pchisq(chi2, df, None, TailSide::Upper, ProbScale::Linear);
    let extras = vec![
        (
            "observed",
            RVal::dbl_vec(obs.into_iter().map(RDouble::from_f64).collect()),
        ),
        (
            "expected",
            RVal::dbl_vec(exp.into_iter().map(RDouble::from_f64).collect()),
        ),
    ];
    Ok(EvalOutput::vis(build_htest_rval(HtestSpec {
        statistic: Some(("X-squared", chi2)),
        parameters: vec![("df", df)],
        p_value: p_val,
        conf_int: None,
        estimates: Vec::new(),
        null_value: None,
        alternative: None,
        method: "Chi-squared test for given probabilities".to_owned(),
        data_name: "x".to_owned(),
        extras,
    })))
}

/// Computes exact conditional odds-ratio confidence interval `(lo, hi, level)` for `fisher.test`.
///
/// # Arguments
/// * `margins` - `(r1, r2, col1, lo, hi, n00)` hypergeometric support bounds.
/// * `alt` - [`AltHypothesis`].
/// * `level` - Confidence level in `(0, 1)`.
///
/// # Returns
/// `(ci_lower, ci_upper, level)`.
#[must_use]
fn compute_fisher_ci(
    margins: (usize, usize, usize, usize, usize, usize),
    alt: AltHypothesis,
    level: f64,
) -> (f64, f64, f64) {
    let (r1, r2, col1, lo, hi, n00) = margins;
    let a_off = n00.saturating_sub(lo);
    let alpha = if matches!(alt, AltHypothesis::TwoSided) {
        0.5 * (1.0 - level)
    } else {
        1.0 - level
    };
    let lo_ci = if matches!(alt, AltHypothesis::Less) || n00 == lo {
        0.0
    } else {
        solve_fisher_log_or(alpha, &|lor| {
            fisher_hyper_probs(r1, r2, col1, lo, hi, lor)
                .into_iter()
                .skip(a_off)
                .sum()
        })
    };
    let hi_ci = if matches!(alt, AltHypothesis::Greater) || n00 == hi {
        f64::INFINITY
    } else {
        solve_fisher_log_or(1.0 - alpha, &|lor| {
            1.0 - fisher_hyper_probs(r1, r2, col1, lo, hi, lor)
                .into_iter()
                .take(a_off.saturating_add(1))
                .sum::<f64>()
        })
    };
    (lo_ci, hi_ci, level)
}

/// Evaluates exact `fisher.test(x, y = NULL, alternative, or = 1, conf.int = TRUE, conf.level)`.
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
/// Propagates non-`2x2`, negative/non-integer count, or invalid `or` errors.
pub fn eval_fisher_test(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let x_val = req_arg(args, "x", 0)?;
    let y_opt = arg_opt(args, "y", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let tbl = match y_opt {
        Some(yv) => cross_tabulate_two_vectors(x_val, yv)?,
        None => extract_numeric_table(x_val, warns)?.into_dense_matrix(),
    };
    if tbl.rows != 2 || tbl.cols != 2 {
        return Err(rt_err("fisher.test requires a 2x2 contingency table").into());
    }
    let mut cells = [0_usize; 4];
    for (slot, &v) in cells.iter_mut().zip(tbl.data.iter()) {
        if !v.is_finite() || v < 0.0 || (v - v.round()).abs() > 1e-7 {
            return Err(rt_err("all entries of 'x' must be nonnegative integers").into());
        }
        *slot = format!("{:.0}", v.round())
            .parse::<usize>()
            .map_err(|_| rt_err("cell count overflow"))?;
    }
    let [n00, n10, n01, n11] = cells;
    let alt = AltHypothesis::from_r_str(&opt_str_arg_or(
        args,
        "alternative",
        usize::MAX,
        "two.sided",
    )?)?;
    let or_null = opt_dbl_arg(args, "or", usize::MAX, 1.0, warns)?
        .first()
        .copied()
        .map_or(1.0, RDouble::to_f64);
    if !or_null.is_finite() || or_null <= 0.0 {
        return Err(rt_err("'or' must be a positive finite number").into());
    }
    let conf_int_flag = opt_bool_arg(vm, args, "conf.int", usize::MAX, true)?;
    let level = parse_conf_level(args, usize::MAX, warns)?;

    let (r1, r2, col1) = (
        n00.saturating_add(n01),
        n10.saturating_add(n11),
        n00.saturating_add(n10),
    );
    let (lo, hi) = (col1.saturating_sub(r2), r1.min(col1));
    let a_off = n00.saturating_sub(lo);
    let probs_null = fisher_hyper_probs(r1, r2, col1, lo, hi, or_null.ln());
    let p_obs = probs_null.get(a_off).copied().unwrap_or(0.0);
    let p_val = match alt {
        AltHypothesis::Less => probs_null.iter().take(a_off.saturating_add(1)).sum(),
        AltHypothesis::Greater => probs_null.iter().skip(a_off).sum(),
        AltHypothesis::TwoSided => probs_null
            .iter()
            .copied()
            .filter(|&pj| pj <= p_obs * (1.0 + 1e-7))
            .sum(),
    };
    let mle_or = if n00 == lo {
        0.0
    } else if n00 == hi {
        f64::INFINITY
    } else {
        solve_fisher_log_or(usize_f64(n00), &|lor| {
            fisher_hyper_probs(r1, r2, col1, lo, hi, lor)
                .into_iter()
                .enumerate()
                .map(|(idx, pj)| usize_f64(lo.saturating_add(idx)) * pj)
                .sum()
        })
    };
    let ci = conf_int_flag.then(|| compute_fisher_ci((r1, r2, col1, lo, hi, n00), alt, level));
    Ok(EvalOutput::vis(build_htest_rval(HtestSpec {
        statistic: None,
        parameters: Vec::new(),
        p_value: p_val,
        conf_int: ci,
        estimates: vec![("odds ratio", mle_or)],
        null_value: Some(("odds ratio", or_null)),
        alternative: Some(alt),
        method: "Fisher's Exact Test for Count Data".to_owned(),
        data_name: "x".to_owned(),
        extras: Vec::new(),
    })))
}

/// Evaluates 1-sample Kolmogorov-Smirnov statistic against an R CDF callable `y_val`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `xs` - Sorted finite sample `x`.
/// * `y_val` - CDF function or name [`RVal`].
/// * `args` - Full argument slice (for `...` forwarding).
/// * `env_id` - Active lexical environment id.
/// * `alt` - [`AltHypothesis`].
///
/// # Returns
/// `(d_stat, n_eff, method_title)`.
///
/// # Errors
/// Propagates CDF resolution, invocation, or length mismatch errors.
fn eval_ks_one_sample(
    vm: &mut Vm,
    xs: &[f64],
    y_val: RVal,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    alt: AltHypothesis,
) -> FlowResult<(f64, f64, String)> {
    let (nx, nxf) = (xs.len(), usize_f64(xs.len()));
    let cdf_fn = vm.resolve_fun_arg(y_val, env_id)?;
    let extra: Vec<(Option<String>, RVal)> = args
        .iter()
        .enumerate()
        .filter(|(idx, (tag, _))| match tag.as_deref() {
            Some("x" | "y" | "alternative" | "exact") => false,
            None => *idx >= 2,
            Some(_) => true,
        })
        .map(|(_, pair)| pair.clone())
        .collect();
    let mut call_args = vec![(
        None,
        RVal::dbl_vec(xs.iter().copied().map(RDouble::from_f64).collect()),
    )];
    call_args.extend(extra);
    let cdf_out = vm
        .invoke_evaluated_callable(cdf_fn, call_args, env_id)?
        .value;
    let u_vals: Vec<f64> = to_dbl_vec(&cdf_out, &mut Vec::new())?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    if u_vals.len() != nx {
        return Err(rt_err("CDF in ks.test must return a vector matching length(x)").into());
    }
    let (mut d_plus, mut d_minus) = (0.0_f64, 0.0_f64);
    for (i, &ui) in u_vals.iter().enumerate() {
        d_plus = d_plus.max(usize_f64(i.saturating_add(1)) / nxf - ui);
        d_minus = d_minus.max(ui - usize_f64(i) / nxf);
    }
    let d = match alt {
        AltHypothesis::TwoSided => d_plus.max(d_minus),
        AltHypothesis::Greater => d_plus,
        AltHypothesis::Less => d_minus,
    };
    Ok((
        d,
        nxf,
        "Asymptotic one-sample Kolmogorov-Smirnov test".to_owned(),
    ))
}

/// Evaluates 1-sample and 2-sample Kolmogorov-Smirnov `ks.test(x, y, ..., alternative)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// S3 `"htest"` [`EvalOutput`].
///
/// # Errors
/// Propagates empty sample or invalid CDF callback errors.
pub fn eval_ks_test(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let (x_val, y_val) = (req_arg(args, "x", 0)?, req_arg(args, "y", 1)?.clone());
    let alt = AltHypothesis::from_r_str(&opt_str_arg_or(
        args,
        "alternative",
        usize::MAX,
        "two.sided",
    )?)?;
    let mut xs = collect_finite_sample(x_val, warns)?;
    if xs.is_empty() {
        return Err(rt_err("not enough 'x' data").into());
    }
    xs.sort_by(f64::total_cmp);
    let (nx, nxf) = (xs.len(), usize_f64(xs.len()));

    let (d_stat, n_eff, method_str) = if matches!(y_val.typeof_str(), "integer" | "double") {
        let mut ys = collect_finite_sample(&y_val, warns).unwrap_or_default();
        if ys.is_empty() {
            return Err(rt_err("not enough 'y' data").into());
        }
        ys.sort_by(f64::total_cmp);
        let (ny, nyf) = (ys.len(), usize_f64(ys.len()));
        let mut all_pts = Vec::with_capacity(nx.saturating_add(ny));
        all_pts.extend(&xs);
        all_pts.extend(&ys);
        all_pts.sort_by(f64::total_cmp);
        let (mut d_plus, mut d_minus) = (0.0_f64, 0.0_f64);
        for &t in &all_pts {
            let fx = usize_f64(xs.partition_point(|&v| v <= t)) / nxf;
            let fy = usize_f64(ys.partition_point(|&v| v <= t)) / nyf;
            d_plus = d_plus.max(fx - fy);
            d_minus = d_minus.max(fy - fx);
        }
        let d = match alt {
            AltHypothesis::TwoSided => d_plus.max(d_minus),
            AltHypothesis::Greater => d_plus,
            AltHypothesis::Less => d_minus,
        };
        (
            d,
            (nxf * nyf) / (nxf + nyf),
            "Asymptotic two-sample Kolmogorov-Smirnov test".to_owned(),
        )
    } else {
        eval_ks_one_sample(vm, &xs, y_val, args, env_id, alt)?
    };

    let z = n_eff.sqrt() * d_stat;
    let p_val = match alt {
        AltHypothesis::TwoSided => kolmogorov_two_sided_surv(z),
        AltHypothesis::Less | AltHypothesis::Greater => (-2.0 * z * z).exp(),
    };
    let stat_lbl = match alt {
        AltHypothesis::TwoSided => "D",
        AltHypothesis::Greater => "D^+",
        AltHypothesis::Less => "D^-",
    };
    Ok(EvalOutput::vis(build_htest_rval(HtestSpec {
        statistic: Some((stat_lbl, d_stat)),
        parameters: Vec::new(),
        p_value: p_val,
        conf_int: None,
        estimates: Vec::new(),
        null_value: None,
        alternative: Some(alt),
        method: method_str,
        data_name: "x".to_owned(),
        extras: Vec::new(),
    })))
}

/// Evaluates Royston AS R94 `shapiro.test(x)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// S3 `"htest"` [`EvalOutput`].
///
/// # Errors
/// Propagates sample size outside `3..=5000` or constant sample errors.
pub fn eval_shapiro_test(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let x_val = req_arg(args, "x", 0)?;
    let (w_stat, p_val) = shapiro_wilk_royston(&collect_finite_sample(x_val, warns)?)?;
    Ok(EvalOutput::vis(build_htest_rval(HtestSpec {
        statistic: Some(("W", w_stat)),
        parameters: Vec::new(),
        p_value: p_val,
        conf_int: None,
        estimates: Vec::new(),
        null_value: None,
        alternative: None,
        method: "Shapiro-Wilk normality test".to_owned(),
        data_name: deparse_val(x_val),
        extras: Vec::new(),
    })))
}

/// Outcome of a single $K$-means clustering trial (`run_kmeans_once`).
struct KmeansTrial {
    /// Zero-based cluster assignment per row (`len == n`).
    cluster: Vec<usize>,
    /// Converged `k x p` centroid matrix.
    centers: DenseMatrix,
    /// Within-cluster sum of squares per cluster (`len == k`).
    withinss: Vec<f64>,
    /// Point count per cluster (`len == k`).
    sizes: Vec<usize>,
    /// Iteration count executed.
    iters_used: usize,
    /// Convergence fault indicator (`0` converged, `2` reached `iter.max`).
    ifault: i32,
}

/// Runs a single $K$-means clustering trial (`Lloyd`/`Forgy`, `MacQueen`, or `Hartigan-Wong`).
///
/// # Arguments
/// * `data` - `n x p` observation [`DenseMatrix`].
/// * `init_centers` - `k x p` initial centroid [`DenseMatrix`].
/// * `iter_max` - Maximum iteration count (`>= 1`).
/// * `alg` - `"Hartigan-Wong"`, `"Lloyd"`, `"Forgy"`, or `"MacQueen"`.
///
/// # Returns
/// [`KmeansTrial`].
#[must_use]
fn run_kmeans_once(
    data: &DenseMatrix,
    init_centers: &DenseMatrix,
    iter_max: usize,
    alg: &str,
) -> KmeansTrial {
    let (n, k) = (data.rows, init_centers.rows);
    let (mut centers, mut cluster, mut sizes) =
        (init_centers.clone(), vec![0_usize; n], vec![0_usize; k]);
    for i in 0..n {
        let best = nearest_center_idx(data, i, &centers);
        let _ = cluster.get_mut(i).map(|s| *s = best);
        let _ = sizes.get_mut(best).map(|s| *s = s.saturating_add(1));
    }
    recompute_batch_centers(data, &cluster, &sizes, &mut centers);

    let (mut iters_used, mut converged) = (1_usize, false);
    for iter in 1..=iter_max {
        iters_used = iter;
        let moved = if alg == "MacQueen" {
            let mut any_moved = false;
            for i in 0..n {
                let old_c = cluster.get(i).copied().unwrap_or(0);
                if sizes.get(old_c).copied().unwrap_or(0) <= 1 {
                    continue;
                }
                let new_c = nearest_center_idx(data, i, &centers);
                if new_c != old_c {
                    any_moved = true;
                    update_centers_transfer(data, i, old_c, new_c, &mut sizes, &mut centers);
                    let _ = cluster.get_mut(i).map(|s| *s = new_c);
                }
            }
            any_moved
        } else if alg == "Hartigan-Wong" {
            hartigan_wong_pass(data, &mut cluster, &mut sizes, &mut centers)
        } else {
            let (mut any_moved, mut next_sizes) = (false, vec![0_usize; k]);
            for i in 0..n {
                let best = nearest_center_idx(data, i, &centers);
                if best != cluster.get(i).copied().unwrap_or(0) {
                    any_moved = true;
                    let _ = cluster.get_mut(i).map(|s| *s = best);
                }
                let _ = next_sizes.get_mut(best).map(|s| *s = s.saturating_add(1));
            }
            sizes = next_sizes;
            recompute_batch_centers(data, &cluster, &sizes, &mut centers);
            any_moved
        };
        if !moved {
            converged = true;
            break;
        }
    }
    let mut withinss = vec![0.0_f64; k];
    for i in 0..n {
        let c = cluster.get(i).copied().unwrap_or(0);
        let d2 = sq_dist_row_center(data, i, &centers, c);
        let _ = withinss.get_mut(c).map(|s| *s += d2);
    }
    KmeansTrial {
        cluster,
        centers,
        withinss,
        sizes,
        iters_used,
        ifault: if converged { 0 } else { 2 },
    }
}

/// Assembles the S3 `"kmeans"` output [`RVal`] from a converged [`KmeansTrial`].
///
/// # Arguments
/// * `data` - `n x p` observation [`DenseMatrix`].
/// * `trial` - Selected [`KmeansTrial`].
/// * `colnames` - Optional column names from `x`.
///
/// # Returns
/// S3 `"kmeans"` list [`RVal`].
#[must_use]
fn format_kmeans_output(
    data: &DenseMatrix,
    trial: KmeansTrial,
    colnames: Option<Vec<Option<String>>>,
) -> RVal {
    let (n, p, nf) = (data.rows, data.cols, usize_f64(data.rows));
    let mut totss = 0.0_f64;
    for col in 0..p {
        let mean_c: f64 = (0..n).map(|r| data.get(r, col)).sum::<f64>() / nf;
        totss += (0..n)
            .map(|r| (data.get(r, col) - mean_c).powi(2))
            .sum::<f64>();
    }
    let tot_withinss: f64 = trial.withinss.iter().copied().sum();
    let betweenss = (totss - tot_withinss).max(0.0);
    let k_rows: Vec<Option<String>> = (1..=trial.centers.rows)
        .map(|i| Some(i.to_string()))
        .collect();
    let centers_rval = dense_to_rval(&trial.centers, Some(vec![Some(k_rows), colnames]));
    let cluster_ints = trial
        .cluster
        .into_iter()
        .map(|c0| RInteger::from_raw_abi(i32::try_from(c0.saturating_add(1)).unwrap_or(1)))
        .collect();
    let size_ints = trial
        .sizes
        .into_iter()
        .map(|sz| RInteger::from_raw_abi(i32::try_from(sz).unwrap_or(0)))
        .collect();
    let names = [
        "cluster",
        "centers",
        "totss",
        "withinss",
        "tot.withinss",
        "betweenss",
        "size",
        "iter",
        "ifault",
    ]
    .into_iter()
    .map(|s| Some(s.to_owned()))
    .collect();
    let it_i = RInteger::from_raw_abi(i32::try_from(trial.iters_used).unwrap_or(1));
    let elems = vec![
        RVal::int_vec(cluster_ints),
        centers_rval,
        RVal::scalar_dbl(RDouble::from_f64(totss)),
        RVal::dbl_vec(trial.withinss.into_iter().map(RDouble::from_f64).collect()),
        RVal::scalar_dbl(RDouble::from_f64(tot_withinss)),
        RVal::scalar_dbl(RDouble::from_f64(betweenss)),
        RVal::int_vec(size_ints),
        RVal::scalar_int(it_i),
        RVal::scalar_int(RInteger::from_raw_abi(trial.ifault)),
    ];
    let attrs = RAttrs {
        names: Some(names),
        class: Some(vec!["kmeans".to_owned()]),
        ..RAttrs::default()
    };
    RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs,
    }))
}

/// Evaluates `kmeans(x, centers, iter.max = 10, nstart = 1, algorithm)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// S3 `"kmeans"` list [`EvalOutput`].
///
/// # Errors
/// Propagates non-finite data, invalid `centers`, or unknown `algorithm` errors.
pub fn eval_kmeans(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let mut xt = extract_numeric_table(req_arg(args, "x", 0)?, warns)?;
    let colnames = xt.colnames.take();
    let data = xt.into_dense_matrix();
    data.ensure_all_finite("kmeans")?;
    let centers_arg = req_arg(args, "centers", 1)?;
    let iter_f = opt_dbl_arg(args, "iter.max", 2, 10.0, warns)?
        .first()
        .copied()
        .map_or(10.0, RDouble::to_f64);
    let iter_max = format!("{iter_f:.0}").parse::<usize>().unwrap_or(0);
    if iter_max < 1 {
        return Err(rt_err("'iter.max' must be positive").into());
    }
    let nstart_f = opt_dbl_arg(args, "nstart", 3, 1.0, warns)?
        .first()
        .copied()
        .map_or(1.0, RDouble::to_f64);
    let nstart = format!("{nstart_f:.0}")
        .parse::<usize>()
        .unwrap_or(1)
        .max(1);
    let alg = opt_str_arg_or(args, "algorithm", 4, "Hartigan-Wong")?;
    if !matches!(
        alg.as_str(),
        "Hartigan-Wong" | "Lloyd" | "Forgy" | "MacQueen"
    ) {
        return Err(rt_err(format!("unknown kmeans algorithm '{alg}'")).into());
    }

    let (n, p) = (data.rows, data.cols);
    let is_scalar_k =
        centers_arg.r_len_u64() == 1 && centers_arg.attrs().and_then(|a| a.dim.as_ref()).is_none();
    let trial = if is_scalar_k {
        let k_i = to_int_vec(centers_arg, warns)?
            .first()
            .copied()
            .and_then(RInteger::to_finite_i32)
            .ok_or_else(|| rt_err("invalid 'centers' count"))?;
        let k = usize::try_from(k_i).map_err(|_| rt_err("invalid 'centers' count"))?;
        if k == 0 || k > n {
            return Err(rt_err("more cluster centers than data points or k == 0").into());
        }
        vm.sync_rng_from_global_seed()?;
        let sample_init = |rng: &mut SessionRng| -> KmeansTrial {
            let picks = rng
                .sample_int_1based(n, k, false, None, None)
                .unwrap_or_default();
            let mut init_c = DenseMatrix::zeros(k, p);
            for (ci, &r1) in picks.iter().enumerate() {
                let r0 = r1.saturating_sub(1);
                for col in 0..p {
                    init_c.set(ci, col, data.get(r0, col));
                }
            }
            run_kmeans_once(&data, &init_c, iter_max, &alg)
        };
        let mut best_run = sample_init(&mut vm.rng);
        let mut best_tot: f64 = best_run.withinss.iter().copied().sum();
        for _ in 1..nstart {
            let run = sample_init(&mut vm.rng);
            let tot_w: f64 = run.withinss.iter().copied().sum();
            if tot_w < best_tot {
                best_tot = tot_w;
                best_run = run;
            }
        }
        vm.publish_rng_to_global_seed();
        best_run
    } else {
        let ct = extract_numeric_table(centers_arg, warns)?;
        if ct.ncols != p || ct.nrows == 0 || ct.nrows > n {
            return Err(rt_err("'centers' matrix dimensions do not match 'x'").into());
        }
        run_kmeans_once(&data, &ct.into_dense_matrix(), iter_max, &alg)
    };
    Ok(EvalOutput::vis(format_kmeans_output(
        &data, trial, colnames,
    )))
}

/// Evaluates `print.kmeans(x, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Invisible [`EvalOutput`] returning `x`.
pub fn eval_print_kmeans(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> EvalOutput {
    let obj = args.first().map_or(RVal::Null, |(_, v)| v.clone());
    let text = format_rval_for_print(&obj);
    let _ = writeln!(vm.stdout, "K-means clustering:\n{text}");
    EvalOutput::invis(obj)
}
