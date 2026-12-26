// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `anova`, `AIC`/`BIC`, `logLik`, `vcov`, `confint`, and studentized/Cook influence diagnostics.

use super::glm::compute_summary_glm;
use super::lm::{compute_summary_lm, eval_predict_lm_call};
use super::{
    inherits_s3, known_summary_dense, lookup_named_list_elem, model_f64_field, model_usize_field,
    usize_f64,
};
use crate::stats_builtins::{as_chr_slice, opt_dbl_arg};
use crate::stats_numerics::dense_with_data;
use core::fmt::Write as _;
use rook_core::{ProbScale, RDouble, RInteger, TailSide};
use rook_error::RookResult;
use rook_eval_core::arrays::dense_to_rval;
use rook_eval_core::coerce::{to_chr_vec, to_dbl_vec, to_int_vec};
use rook_eval_core::core_types::{RowCount, RowNamesStorage, build_data_frame_rval};
use rook_eval_core::value::{AtomicStorage, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err};
use rook_eval_core::vm::{S3ActiveContext, Vm};
use rook_rt_stats::{pf_dist, qnorm, qt_dist};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Evaluates `confint(object, parm, level = 0.95)` across `"lm"` and `"glm"` objects.
///
/// # Arguments
/// * `obj` - Fitted `"lm"` or `"glm"` object [`RVal`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// 2-column confidence interval matrix [`EvalOutput`].
///
/// # Errors
/// Propagates summary extraction errors.
fn eval_confint_call(
    obj: &RVal,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let level = opt_dbl_arg(args, "level", 2, 0.95, warns)?
        .first()
        .copied()
        .map_or(0.95, RDouble::to_f64);
    let is_glm = inherits_s3(obj, "glm");
    let sum = if is_glm {
        compute_summary_glm(obj, None)?
    } else {
        compute_summary_lm(obj)?
    };
    let ctab = known_summary_dense(&sum, "coefficients");
    let df_res = model_usize_field(obj, "df.residual");
    let fam_name = lookup_named_list_elem(Some(obj), "family")
        .and_then(|f| lookup_named_list_elem(Some(f), "family"))
        .and_then(as_chr_slice)
        .and_then(|v| v.first().cloned().flatten())
        .unwrap_or_default();
    let use_z = is_glm && matches!(fam_name.as_str(), "binomial" | "poisson");
    let alpha_hi = f64::midpoint(1.0, level);
    let crit = if use_z {
        qnorm(alpha_hi, 0.0, 1.0, TailSide::Lower, ProbScale::Linear)
    } else {
        qt_dist(
            alpha_hi,
            usize_f64(df_res),
            None,
            TailSide::Lower,
            ProbScale::Linear,
        )
    };
    let nr = ctab.rows;
    let mut flat = Vec::with_capacity(nr.saturating_mul(2));
    let mut lwr = Vec::with_capacity(nr);
    let mut upr = Vec::with_capacity(nr);
    for r in 0..nr {
        let (est, se) = (ctab.get(r, 0), ctab.get(r, 1));
        lwr.push(crit.mul_add(-se, est));
        upr.push(crit.mul_add(se, est));
    }
    flat.extend(lwr);
    flat.extend(upr);
    let rn = lookup_named_list_elem(Some(&sum), "coefficients")
        .and_then(RVal::attrs)
        .and_then(|a| a.dimnames.as_ref())
        .and_then(|dn| dn.first())
        .cloned()
        .flatten();
    let lo_pct = format!("{:.1} %", (1.0 - alpha_hi) * 100.0);
    let hi_pct = format!("{:.1} %", alpha_hi * 100.0);
    Ok(EvalOutput::vis(dense_to_rval(
        &dense_with_data(nr, 2, flat),
        Some(vec![rn, Some(vec![Some(lo_pct), Some(hi_pct)])]),
    )))
}

/// Attaches `"df"`, `"nobs"`, and `class = "logLik"` onto a scalar log-likelihood [`RDouble`].
///
/// # Arguments
/// * `ll` - Log-likelihood scalar [`RDouble`].
/// * `df` - Effective parameter count (`rank + scale_params`).
/// * `nobs` - Positive-weight observation count.
///
/// # Returns
/// S3 `"logLik"` scalar [`RVal`].
#[must_use]
fn wrap_log_lik_rval(ll: RDouble, df: f64, nobs: usize) -> RVal {
    let mut custom = BTreeMap::new();
    custom.insert("df".to_owned(), RVal::scalar_dbl(RDouble::from_f64(df)));
    custom.insert(
        "nobs".to_owned(),
        RVal::scalar_int(RInteger::from_raw_abi(i32::try_from(nobs).unwrap_or(0))),
    );
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(vec![ll]),
        RAttrs {
            class: Some(vec!["logLik".to_owned()]),
            custom,
            ..RAttrs::default()
        },
    )))
}

/// Computes S3 `"logLik"` with `"df"` and `"nobs"` attributes for `"lm"` and `"glm"` objects.
///
/// # Arguments
/// * `obj` - Fitted `"lm"` or `"glm"` object [`RVal`].
///
/// # Returns
/// S3 `"logLik"` scalar [`RVal`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `obj` is not a fitted `"lm"`/`"glm"` model.
fn compute_log_lik(obj: &RVal) -> RookResult<RVal> {
    let rank = model_usize_field(obj, "rank");
    if inherits_s3(obj, "glm") {
        let fam_name = lookup_named_list_elem(Some(obj), "family")
            .and_then(|f| lookup_named_list_elem(Some(f), "family"))
            .and_then(|v| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_default();
        let extra_scale = usize::from(matches!(fam_name.as_str(), "gaussian" | "Gamma"));
        let df_ll = usize_f64(rank.saturating_add(extra_scale));
        let aic_d = lookup_named_list_elem(Some(obj), "aic")
            .and_then(|v| to_dbl_vec(v, &mut Vec::new()).ok())
            .and_then(|v| v.first().copied())
            .unwrap_or(RDouble::NA);
        let ll = if aic_d.is_na_or_nan() {
            RDouble::NA
        } else {
            RDouble::from_f64(0.5_f64.mul_add(-aic_d.to_f64(), df_ll))
        };
        let nobs = model_f64_field(obj, "prior.weights")
            .into_iter()
            .filter(|&w| w > 0.0)
            .count();
        return Ok(wrap_log_lik_rval(ll, df_ll, nobs));
    }
    let resids = model_f64_field(obj, "residuals");
    let weights = model_f64_field(obj, "weights");
    if resids.is_empty() {
        return Err(rt_err("object is not a fitted 'lm' or 'glm' model"));
    }
    let n_eff = if weights.is_empty() {
        resids.len()
    } else {
        weights.iter().filter(|&&w| w > 0.0).count()
    };
    let rss: f64 = (0..resids.len())
        .map(|i| {
            let e = resids.get(i).copied().unwrap_or(0.0);
            weights.get(i).copied().unwrap_or(1.0) * e * e
        })
        .sum();
    let log_w: f64 = weights.iter().filter(|&&w| w > 0.0).map(|w| w.ln()).sum();
    let nf = usize_f64(n_eff);
    let log_term = (2.0 * core::f64::consts::PI).ln() + 1.0 - nf.ln() + rss.max(1e-300).ln();
    let ll_val = 0.5 * nf.mul_add(-log_term, log_w);
    Ok(wrap_log_lik_rval(
        RDouble::from_f64(ll_val),
        usize_f64(rank.saturating_add(1)),
        n_eff,
    ))
}

/// Computes `(IC_value, df)` for `AIC` (`is_bic = false`) or `BIC` (`is_bic = true`).
///
/// # Arguments
/// * `obj` - Fitted model or `"logLik"` [`RVal`].
/// * `is_bic` - `true` for `BIC` ($\ln(n)$ penalty), `false` for `AIC` (`k_pen` penalty).
/// * `k_pen` - Penalty per parameter for `AIC` (`default: 2.0`).
///
/// # Returns
/// `(information_criterion, df)`.
///
/// # Errors
/// Propagates [`compute_log_lik`] errors.
fn compute_ic_one(obj: &RVal, is_bic: bool, k_pen: f64) -> RookResult<(RDouble, f64)> {
    let ll_rval = if inherits_s3(obj, "logLik") {
        obj.clone()
    } else {
        compute_log_lik(obj)?
    };
    let ll = to_dbl_vec(&ll_rval, &mut Vec::new())?
        .first()
        .copied()
        .unwrap_or(RDouble::NA);
    let df = ll_rval
        .attrs()
        .and_then(|a| a.custom.get("df"))
        .and_then(|v| to_dbl_vec(v, &mut Vec::new()).ok())
        .and_then(|v| v.first().copied())
        .map_or(0.0, RDouble::to_f64);
    let nobs = ll_rval
        .attrs()
        .and_then(|a| a.custom.get("nobs"))
        .and_then(|v| to_int_vec(v, &mut Vec::new()).ok())
        .and_then(|v| v.first().copied())
        .and_then(RInteger::to_finite_i32)
        .and_then(|i| usize::try_from(i).ok())
        .unwrap_or(1);
    if ll.is_na_or_nan() {
        return Ok((RDouble::NA, df));
    }
    let mult = if is_bic { usize_f64(nobs).ln() } else { k_pen };
    Ok((RDouble::from_f64(mult.mul_add(df, -2.0 * ll.to_f64())), df))
}

/// Computes `rstandard`, `rstudent`, or `cooks.distance` from a fitted `"lm"` / `"glm"` object.
///
/// # Arguments
/// * `obj` - Fitted model [`RVal`].
/// * `kind` - `"rstandard"`, `"rstudent"`, or `"cooks.distance"`.
///
/// # Returns
/// Diagnostic `double` vector [`RVal`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `obj` lacks `"qr"`.
fn compute_lm_influence_stat(obj: &RVal, kind: &str) -> RookResult<RVal> {
    let resids = model_f64_field(obj, "residuals");
    let weights = model_f64_field(obj, "weights");
    let rank = model_usize_field(obj, "rank");
    let df_res = model_usize_field(obj, "df.residual");
    let qr_obj =
        lookup_named_list_elem(Some(obj), "qr").ok_or_else(|| rt_err("missing qr in model"))?;
    let hat = model_f64_field(qr_obj, "hat");
    let n = resids.len();
    let rss: f64 = (0..n)
        .map(|i| {
            let e = resids.get(i).copied().unwrap_or(0.0);
            weights.get(i).copied().unwrap_or(1.0) * e * e
        })
        .sum();
    let s2 = if df_res > 0 {
        rss / usize_f64(df_res)
    } else {
        f64::NAN
    };
    let sigma = s2.sqrt();
    let p_f = usize_f64(rank.max(1));

    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let ei = resids.get(i).copied().unwrap_or(0.0);
        let wi = weights.get(i).copied().unwrap_or(1.0);
        let hi = hat.get(i).copied().unwrap_or(0.0);
        let one_m_h = (1.0 - hi).max(0.0);
        let e_tilde = wi.sqrt() * ei;
        let val = if one_m_h <= 1e-14 {
            f64::NAN
        } else {
            match kind {
                "rstandard" => e_tilde / (sigma * one_m_h.sqrt()),
                "rstudent" => {
                    if df_res <= 1 {
                        f64::NAN
                    } else {
                        let s2_i = ((rss - (e_tilde * e_tilde) / one_m_h).max(0.0))
                            / usize_f64(df_res.saturating_sub(1));
                        e_tilde / (s2_i.sqrt() * one_m_h.sqrt())
                    }
                }
                _ => (e_tilde.powi(2) / (p_f * s2)) * (hi / one_m_h.powi(2)),
            }
        };
        out.push(if val.is_nan() {
            RDouble::NAN
        } else {
            RDouble::from_f64(val)
        });
    }
    Ok(RVal::dbl_vec(out))
}

/// Extracts residual deviance (for `"glm"`) or weighted RSS (for `"lm"`).
///
/// # Arguments
/// * `model` - Fitted `"lm"` or `"glm"` list [`RVal`].
///
/// # Returns
/// Non-negative residual deviance or weighted RSS.
#[must_use]
fn extract_rss_or_dev(model: &RVal) -> f64 {
    if let Some(d) = model_f64_field(model, "deviance").first().copied() {
        return d;
    }
    let resids = model_f64_field(model, "residuals");
    let weights = model_f64_field(model, "weights");
    (0..resids.len())
        .map(|i| {
            let e = resids.get(i).copied().unwrap_or(0.0);
            weights.get(i).copied().unwrap_or(1.0) * e * e
        })
        .sum()
}

/// Computes nested multi-model `anova(fit1, fit2, ...)` $F$-test comparison table.
///
/// # Arguments
/// * `models` - Slice of `>= 2` fitted model references.
///
/// # Returns
/// S3 `c("anova", "data.frame")` [`RVal`].
#[must_use]
fn compute_nested_anova(models: &[&RVal]) -> RVal {
    let mut res_dfs = Vec::with_capacity(models.len());
    let mut rss_vec = Vec::with_capacity(models.len());
    let mut df_diffs = Vec::with_capacity(models.len());
    let mut ss_diffs = Vec::with_capacity(models.len());
    let mut f_vals = Vec::with_capacity(models.len());
    let mut p_vals = Vec::with_capacity(models.len());

    let mut min_df = usize::MAX;
    let mut fine_mse = f64::NAN;
    for &m in models {
        let dfr = model_usize_field(m, "df.residual");
        let rss = extract_rss_or_dev(m);
        if dfr > 0 && dfr < min_df {
            min_df = dfr;
            fine_mse = rss / usize_f64(dfr);
        }
    }

    let mut prev: Option<(usize, f64)> = None;
    for &m in models {
        let dfr = model_usize_field(m, "df.residual");
        let rss = extract_rss_or_dev(m);
        res_dfs.push(RDouble::from_f64(usize_f64(dfr)));
        rss_vec.push(RDouble::from_f64(rss));
        if let Some((pd, pr)) = prev {
            let dd = usize_f64(pd) - usize_f64(dfr);
            let ds = pr - rss;
            df_diffs.push(RDouble::from_f64(dd));
            ss_diffs.push(RDouble::from_f64(ds));
            if dd > 0.0 && fine_mse > 0.0 {
                let fv = (ds.max(0.0) / dd) / fine_mse;
                let pv = pf_dist(
                    fv,
                    dd,
                    usize_f64(min_df),
                    None,
                    TailSide::Upper,
                    ProbScale::Linear,
                );
                f_vals.push(RDouble::from_f64(fv));
                p_vals.push(RDouble::from_f64(pv));
            } else {
                f_vals.push(RDouble::NA);
                p_vals.push(RDouble::NA);
            }
        } else {
            df_diffs.push(RDouble::NA);
            ss_diffs.push(RDouble::NA);
            f_vals.push(RDouble::NA);
            p_vals.push(RDouble::NA);
        }
        prev = Some((dfr, rss));
    }
    let rn = RowNamesStorage::CompactAuto(RowCount::new(models.len()));
    let col_names = ["Res.Df", "RSS", "Df", "Sum of Sq", "F", "Pr(>F)"]
        .into_iter()
        .map(ToOwned::to_owned)
        .collect();
    build_data_frame_rval(
        vec![
            RVal::dbl_vec(res_dfs),
            RVal::dbl_vec(rss_vec),
            RVal::dbl_vec(df_diffs),
            RVal::dbl_vec(ss_diffs),
            RVal::dbl_vec(f_vals),
            RVal::dbl_vec(p_vals),
        ],
        col_names,
        &rn,
        Some(vec!["anova".to_owned(), "data.frame".to_owned()]),
    )
}

/// Computes Type-I sequential `anova(fit)` or nested multi-model `anova(fit1, fit2, ...)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` model arguments.
///
/// # Returns
/// S3 `c("anova", "data.frame")` table [`RVal`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if no model is supplied or `"qr"` is missing.
fn compute_anova(args: &[(Option<String>, RVal)]) -> RookResult<RVal> {
    let models: Vec<&RVal> = args.iter().map(|(_, v)| v).collect();
    let Some(&first) = models.first() else {
        return Err(rt_err("argument \"object\" is missing, with no default"));
    };
    if models.len() > 1 {
        return Ok(compute_nested_anova(&models));
    }

    let mut warns = Vec::new();
    let effects = model_f64_field(first, "effects");
    let (rank, df_res, rss) = (
        model_usize_field(first, "rank"),
        model_usize_field(first, "df.residual"),
        extract_rss_or_dev(first),
    );
    let qr_obj = lookup_named_list_elem(Some(first), "qr")
        .ok_or_else(|| rt_err("missing qr in model for anova()"))?;
    let piv: Vec<usize> = lookup_named_list_elem(Some(qr_obj), "pivot")
        .and_then(|v| to_int_vec(v, &mut warns).ok())
        .map_or_default(|v| {
            v.into_iter()
                .filter_map(RInteger::to_finite_i32)
                .filter_map(|i| usize::try_from(i.saturating_sub(1)).ok())
                .collect()
        });
    let assign: Vec<i32> = lookup_named_list_elem(Some(first), "assign")
        .and_then(|v| to_int_vec(v, &mut warns).ok())
        .map_or_default(|v| v.into_iter().filter_map(RInteger::to_finite_i32).collect());
    let term_labels: Vec<String> = lookup_named_list_elem(Some(first), "terms")
        .and_then(RVal::attrs)
        .and_then(|a| a.custom.get("term.labels"))
        .and_then(|v| to_chr_vec(v).ok())
        .map_or_default(|v| v.into_iter().flatten().collect());

    let n_terms = term_labels.len();
    let (mut term_df, mut term_ss) = (vec![0_usize; n_terms], vec![0.0_f64; n_terms]);
    for j in 0..rank {
        let orig_col = piv.get(j).copied().unwrap_or(j);
        let asgn_code = assign.get(orig_col).copied().unwrap_or(0);
        if asgn_code >= 1 {
            let tidx = usize::try_from(asgn_code.saturating_sub(1)).unwrap_or(0);
            let eff = effects.get(j).copied().unwrap_or(0.0);
            let _ = term_df.get_mut(tidx).map(|d| *d = d.saturating_add(1));
            let _ = term_ss.get_mut(tidx).map(|s| *s = eff.mul_add(eff, *s));
        }
    }
    let mse = if df_res > 0 {
        rss / usize_f64(df_res)
    } else {
        f64::NAN
    };
    let cap = n_terms.saturating_add(1);
    let (mut dfs, mut ssqs, mut msqs) = (
        Vec::with_capacity(cap),
        Vec::with_capacity(cap),
        Vec::with_capacity(cap),
    );
    let (mut fvals, mut pvals, mut row_names) = (
        Vec::with_capacity(cap),
        Vec::with_capacity(cap),
        Vec::with_capacity(cap),
    );
    for ((lbl, d), ss) in term_labels.into_iter().zip(term_df).zip(term_ss) {
        let df_f = usize_f64(d);
        let ms = if d > 0 { ss / df_f } else { 0.0 };
        dfs.push(RInteger::from_raw_abi(i32::try_from(d).unwrap_or(0)));
        ssqs.push(RDouble::from_f64(ss));
        msqs.push(RDouble::from_f64(ms));
        if d > 0 && df_res > 0 && mse > 0.0 {
            let fv = ms / mse;
            fvals.push(RDouble::from_f64(fv));
            pvals.push(RDouble::from_f64(pf_dist(
                fv,
                df_f,
                usize_f64(df_res),
                None,
                TailSide::Upper,
                ProbScale::Linear,
            )));
        } else {
            fvals.push(RDouble::NA);
            pvals.push(RDouble::NA);
        }
        row_names.push(lbl);
    }
    dfs.push(RInteger::from_raw_abi(i32::try_from(df_res).unwrap_or(0)));
    ssqs.push(RDouble::from_f64(rss));
    msqs.push(RDouble::from_f64(if df_res > 0 { mse } else { f64::NAN }));
    fvals.push(RDouble::NA);
    pvals.push(RDouble::NA);
    row_names.push("Residuals".to_owned());

    let col_names = ["Df", "Sum Sq", "Mean Sq", "F value", "Pr(>F)"]
        .into_iter()
        .map(ToOwned::to_owned)
        .collect();
    let cols = vec![
        RVal::int_vec(dfs),
        RVal::dbl_vec(ssqs),
        RVal::dbl_vec(msqs),
        RVal::dbl_vec(fvals),
        RVal::dbl_vec(pvals),
    ];
    Ok(build_data_frame_rval(
        cols,
        col_names,
        &RowNamesStorage::ExplicitChr(row_names),
        Some(vec!["anova".to_owned(), "data.frame".to_owned()]),
    ))
}

/// Evaluates `AIC` or `BIC` across one or multiple fitted models.
///
/// # Arguments
/// * `name` - `"AIC"` or `"BIC"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Scalar `double` or multi-model `data.frame` [`EvalOutput`].
///
/// # Errors
/// Propagates log-likelihood computation errors.
fn eval_aic_bic_call(
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let is_bic = name == "BIC";
    let k_pen = opt_dbl_arg(args, "k", usize::MAX, 2.0, warns)?
        .first()
        .copied()
        .map_or(2.0, RDouble::to_f64);
    let models: Vec<&RVal> = args
        .iter()
        .filter(|(t, _)| t.as_deref() != Some("k"))
        .map(|(_, v)| v)
        .collect();
    if models.len() == 1 {
        let (ic, _) = compute_ic_one(
            models.first().copied().unwrap_or(&RVal::Null),
            is_bic,
            k_pen,
        )?;
        return Ok(EvalOutput::vis(RVal::scalar_dbl(ic)));
    }
    let mut dfs = Vec::with_capacity(models.len());
    let mut ics = Vec::with_capacity(models.len());
    for m in &models {
        let (ic, df) = compute_ic_one(m, is_bic, k_pen)?;
        dfs.push(RDouble::from_f64(df));
        ics.push(ic);
    }
    let rn = RowNamesStorage::CompactAuto(RowCount::new(models.len()));
    Ok(EvalOutput::vis(build_data_frame_rval(
        vec![RVal::dbl_vec(dfs), RVal::dbl_vec(ics)],
        vec!["df".to_owned(), name.to_owned()],
        &rn,
        None,
    )))
}

/// Evaluates S3 model generics (`coef`, `residuals`, `fitted`, `vcov`, `anova`, `AIC`/`BIC`, influence).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Model generic or diagnostic builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates S3 method dispatch or model extraction errors.
pub fn eval_model_s3_generic_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let s3_gen = match name {
        "coefficients" => Some("coef"),
        "resid" => Some("residuals"),
        "fitted.values" => Some("fitted"),
        "coef" | "residuals" | "fitted" | "vcov" | "confint" | "predict" | "anova" | "deviance"
        | "df.residual" | "nobs" | "logLik" | "AIC" | "BIC" | "hatvalues" | "cooks.distance"
        | "rstandard" | "rstudent" => Some(name),
        _ => None,
    };
    if let Some(gen_nm) = s3_gen
        && let Some((_, x0)) = args.first()
        && x0.is_object()
        && let Some((mname, mfn, rem)) = vm.find_s3_op_or_group(gen_nm, None, x0, env_id)
    {
        return vm.invoke_s3_method_with_ctx(
            mfn,
            S3ActiveContext {
                generic: gen_nm.to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: args,
                search_env: env_id,
            },
        );
    }

    let obj = args.first().map_or(&RVal::Null, |(_, v)| v);
    match name {
        "coef" | "coefficients" => Ok(EvalOutput::vis(
            lookup_named_list_elem(Some(obj), "coefficients")
                .cloned()
                .unwrap_or(RVal::Null),
        )),
        "residuals" | "resid" => Ok(EvalOutput::vis(
            lookup_named_list_elem(Some(obj), "residuals")
                .cloned()
                .unwrap_or(RVal::Null),
        )),
        "fitted" | "fitted.values" => Ok(EvalOutput::vis(
            lookup_named_list_elem(Some(obj), "fitted.values")
                .cloned()
                .unwrap_or(RVal::Null),
        )),
        "deviance" => Ok(EvalOutput::vis(RVal::scalar_dbl(RDouble::from_f64(
            extract_rss_or_dev(obj),
        )))),
        "df.residual" => Ok(EvalOutput::vis(
            lookup_named_list_elem(Some(obj), "df.residual")
                .cloned()
                .unwrap_or(RVal::Null),
        )),
        "nobs" => Ok(EvalOutput::vis(eval_model_nobs(obj))),
        "vcov" => Ok(EvalOutput::vis(eval_model_vcov(obj)?)),
        "confint" => eval_confint_call(obj, &args, warns),
        "predict" => eval_predict_lm_call(vm, &args, env_id, warns),
        "logLik" => Ok(EvalOutput::vis(compute_log_lik(obj)?)),
        "print.logLik" => {
            let ll = args.first().map_or(RVal::Null, |(_, v)| v.clone());
            let val = to_dbl_vec(&ll, warns)
                .ok()
                .and_then(|v| v.first().copied())
                .map_or(f64::NAN, RDouble::to_f64);
            let df = ll
                .attrs()
                .and_then(|a| a.custom.get("df"))
                .and_then(|v| to_dbl_vec(v, warns).ok())
                .and_then(|v| v.first().copied())
                .map_or(0.0, RDouble::to_f64);
            let _ = writeln!(vm.stdout, "'log Lik.' {val:.4} (df={df:.0})");
            Ok(EvalOutput::invis(ll))
        }
        "AIC" | "BIC" => eval_aic_bic_call(name, &args, warns),
        "hatvalues" => {
            let qr_obj = lookup_named_list_elem(Some(obj), "qr")
                .ok_or_else(|| rt_err("missing qr in model"))?;
            Ok(EvalOutput::vis(
                lookup_named_list_elem(Some(qr_obj), "hat")
                    .cloned()
                    .unwrap_or_else(|| RVal::dbl_vec(Vec::new())),
            ))
        }
        "rstandard" | "rstudent" | "cooks.distance" => {
            Ok(EvalOutput::vis(compute_lm_influence_stat(obj, name)?))
        }
        "anova" | "anova.lm" | "anova.glm" => Ok(EvalOutput::vis(compute_anova(&args)?)),
        _ => {
            let tbl = args.first().map_or(RVal::Null, |(_, v)| v.clone());
            let mut as_df = tbl.clone();
            let mut dummy = 0_u64;
            let _ = as_df
                .attrs_mut(&mut dummy)
                .map(|a| a.class = Some(vec!["data.frame".to_owned()]));
            let _ = vm.eval_print(as_df, env_id)?;
            Ok(EvalOutput::invis(tbl))
        }
    }
}

/// Computes `nobs(object)` for `"lm"` and `"glm"` fitted model objects.
///
/// # Arguments
/// * `obj` - Fitted model [`RVal`].
///
/// # Returns
/// Scalar integer [`RVal`] of non-zero-weight observations.
fn eval_model_nobs(obj: &RVal) -> RVal {
    let n = if inherits_s3(obj, "glm") {
        model_f64_field(obj, "prior.weights")
            .into_iter()
            .filter(|&w| w > 0.0)
            .count()
    } else {
        let ws = model_f64_field(obj, "weights");
        if ws.is_empty() {
            model_f64_field(obj, "residuals").len()
        } else {
            ws.into_iter().filter(|&w| w > 0.0).count()
        }
    };
    RVal::scalar_int(RInteger::from_raw_abi(i32::try_from(n).unwrap_or(0)))
}

/// Computes the scaled variance-covariance matrix `vcov(object)` for a fitted `"lm"` object.
///
/// # Arguments
/// * `obj` - Fitted `"lm"` model [`RVal`].
///
/// # Returns
/// Dense covariance matrix [`RVal`].
///
/// # Errors
/// Propagates `summary.lm` extraction errors.
fn eval_model_vcov(obj: &RVal) -> RookResult<RVal> {
    let sum = compute_summary_lm(obj)?;
    let sig = model_f64_field(&sum, "sigma")
        .first()
        .copied()
        .unwrap_or(f64::NAN);
    let cu = known_summary_dense(&sum, "cov.unscaled");
    let mat = dense_with_data(
        cu.rows,
        cu.cols,
        cu.data.into_iter().map(|v| v * sig * sig).collect(),
    );
    let dn = lookup_named_list_elem(Some(&sum), "cov.unscaled")
        .and_then(RVal::attrs)
        .and_then(|a| a.dimnames.clone());
    Ok(dense_to_rval(&mat, dn))
}
