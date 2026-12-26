// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Generalized linear model families/links, `glm.control`, `IRLS` `glm.fit`/`glm`, and S3 methods.

pub use super::{GlmFamilyKind, GlmLinkKind};

use super::contrasts_frame::{build_design_matrix_from_frame, build_model_frame_and_spec};
use super::formula::coerce_to_formula;
use super::lm::{PivotedQrLsResult, solve_pivoted_weighted_qr};
use super::{
    build_qr_list_rval, extract_prediction_design_matrix, known_summary_dense,
    lookup_named_list_elem, model_f64_field, model_usize_field, usize_f64, wrap_design_matrix_rval,
};
use crate::stats_builtins::{
    arg_opt, as_chr_slice, opt_bool_arg, opt_dbl_arg, opt_str_arg_or, req_arg,
};
use crate::stats_numerics::{dense_with_data, extract_numeric_table};
use core::fmt::Write as _;
use rook_core::{ProbScale, RDouble, RInteger, RLogical, TailSide};
use rook_error::RookResult;
use rook_eval_core::arrays::{dense_to_rval, rval_to_dense};
use rook_eval_core::coerce::{to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec};
use rook_eval_core::core_types::as_data_frame_list;
use rook_eval_core::format::format_rval_for_print;
use rook_eval_core::value::{
    AtomicStorage, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err,
};
use rook_eval_core::vm::Vm;
use rook_eval_data::relational::extract_factor_parts;
use rook_rt_linalg::DenseMatrix;
use rook_rt_stats::{pnorm, pt_dist};
use std::rc::Rc;

/// Constructs an S3 `"family"` object [`RVal`] from `(GlmFamilyKind, GlmLinkKind)`.
///
/// # Arguments
/// * `fam` - [`GlmFamilyKind`].
/// * `link` - [`GlmLinkKind`].
/// * `var_name` - Variance label stored for `"quasi"`.
///
/// # Returns
/// S3 `"family"` `list` [`RVal`].
#[must_use]
fn build_family_rval(fam: GlmFamilyKind, link: GlmLinkKind, var_name: &str) -> RVal {
    let q_code = match fam {
        GlmFamilyKind::Quasi(c) => i32::from(c),
        GlmFamilyKind::Gaussian
        | GlmFamilyKind::Binomial
        | GlmFamilyKind::Poisson
        | GlmFamilyKind::Gamma
        | GlmFamilyKind::QuasiBinomial
        | GlmFamilyKind::QuasiPoisson => -1,
    };
    let names = ["family", "link", "variance", ".quasi_code"]
        .into_iter()
        .map(|s| Some(s.to_owned()))
        .collect();
    let elems = vec![
        RVal::scalar_str(fam.as_r_str()),
        RVal::scalar_str(link.as_r_str()),
        RVal::scalar_str(var_name),
        RVal::scalar_int(RInteger::from_raw_abi(q_code)),
    ];
    let attrs = RAttrs {
        names: Some(names),
        class: Some(vec!["family".to_owned()]),
        ..RAttrs::default()
    };
    RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs,
    }))
}

/// Resolves a `family` argument into `(GlmFamilyKind, GlmLinkKind, RVal)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `fam_arg` - Optional `family` [`RVal`] (`gaussian()` by default).
/// * `env_id` - Caller environment id.
///
/// # Returns
/// `(GlmFamilyKind, GlmLinkKind, family_rval)`.
///
/// # Errors
/// Propagates unrecognized family or link errors.
fn resolve_glm_family(
    vm: &mut Vm,
    fam_arg: Option<&RVal>,
    env_id: u32,
) -> FlowResult<(GlmFamilyKind, GlmLinkKind, RVal)> {
    let fam_val = match fam_arg {
        None | Some(RVal::Null | RVal::MissingArg) => {
            build_family_rval(GlmFamilyKind::Gaussian, GlmLinkKind::Identity, "constant")
        }
        Some(RVal::Closure(_) | RVal::Builtin(_)) => {
            vm.invoke_evaluated_callable(
                fam_arg.cloned().unwrap_or(RVal::Null),
                Vec::new(),
                env_id,
            )?
            .value
        }
        Some(v) if as_chr_slice(v).is_some() => {
            let fname = as_chr_slice(v)
                .and_then(|s| s.first())
                .cloned()
                .flatten()
                .unwrap_or_else(|| "gaussian".to_owned());
            let callee = vm.lookup_var(env_id, &fname, true)?;
            vm.invoke_evaluated_callable(callee, Vec::new(), env_id)?
                .value
        }
        Some(v) => v.clone(),
    };
    let f_str = lookup_named_list_elem(Some(&fam_val), "family")
        .and_then(|v| to_chr_vec(v).ok())
        .and_then(|v| v.first().cloned().flatten())
        .ok_or_else(|| rt_err("'family' argument is not a valid GLM family object"))?;
    let l_str = lookup_named_list_elem(Some(&fam_val), "link")
        .and_then(|v| to_chr_vec(v).ok())
        .and_then(|v| v.first().cloned().flatten())
        .unwrap_or_else(|| "identity".to_owned());
    let q_code = lookup_named_list_elem(Some(&fam_val), ".quasi_code")
        .and_then(|v| to_int_vec(v, &mut Vec::new()).ok())
        .and_then(|v| v.first().copied())
        .and_then(RInteger::to_finite_i32)
        .unwrap_or(0);
    let fam_kind = match f_str.as_str() {
        "gaussian" => GlmFamilyKind::Gaussian,
        "binomial" => GlmFamilyKind::Binomial,
        "poisson" => GlmFamilyKind::Poisson,
        "Gamma" => GlmFamilyKind::Gamma,
        "quasi" => GlmFamilyKind::Quasi(u8::try_from(q_code.max(0)).unwrap_or(0)),
        "quasibinomial" => GlmFamilyKind::QuasiBinomial,
        "quasipoisson" => GlmFamilyKind::QuasiPoisson,
        other => return Err(rt_err(format!("unknown GLM family '{other}'")).into()),
    };
    Ok((fam_kind, GlmLinkKind::from_r_str(&l_str)?, fam_val))
}

/// Extracts `(y_prop, effective_weights)` for `binomial` / `quasibinomial` responses.
///
/// # Arguments
/// * `y_val` - Raw response [`RVal`].
/// * `prior_w` - Optional user-supplied prior weights of length `n`.
/// * `n` - Row count.
///
/// # Returns
/// `(y_proportions, effective_weights)`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if response values lie outside `[0, 1]` or counts `< 0`.
fn prepare_binomial_response(
    y_val: &RVal,
    prior_w: Option<&[f64]>,
    n: usize,
) -> RookResult<(Vec<f64>, Vec<f64>)> {
    let mut warns = Vec::new();
    if let Some(dims) = y_val.attrs().and_then(|a| a.dim.as_ref())
        && dims.len() == 2
        && dims.get(1).copied().unwrap_or(0) == 2
    {
        let dbls = to_dbl_vec(y_val, &mut warns)?;
        let (mut yp, mut wt) = (Vec::with_capacity(n), Vec::with_capacity(n));
        for i in 0..n {
            let succ = dbls.get(i).copied().map_or(0.0, RDouble::to_f64);
            let fail = dbls
                .get(n.saturating_add(i))
                .copied()
                .map_or(0.0, RDouble::to_f64);
            if succ < 0.0 || fail < 0.0 {
                return Err(rt_err("negative counts not allowed for binomial family"));
            }
            let tot = succ + fail;
            yp.push(if tot > 0.0 { succ / tot } else { 0.0 });
            wt.push(prior_w.and_then(|w| w.get(i)).copied().unwrap_or(1.0) * tot);
        }
        return Ok((yp, wt));
    }
    let yp: Vec<f64> = if let Some(fp) = extract_factor_parts(y_val) {
        fp.codes
            .into_iter()
            .take(n)
            .map(|c| {
                if c.to_finite_i32().unwrap_or(1) > 1 {
                    1.0
                } else {
                    0.0
                }
            })
            .collect()
    } else if y_val.typeof_str() == "logical" {
        to_lgl_vec(y_val)
            .unwrap_or_default()
            .into_iter()
            .take(n)
            .map(|l| if l == RLogical::True { 1.0 } else { 0.0 })
            .collect()
    } else {
        let ys: Vec<f64> = to_dbl_vec(y_val, &mut warns)?
            .into_iter()
            .take(n)
            .map(RDouble::to_f64)
            .collect();
        if ys.iter().any(|&v| !(0.0..=1.0).contains(&v)) {
            return Err(rt_err("y values must be 0 <= y <= 1 for binomial family"));
        }
        ys
    };
    let wt: Vec<f64> = (0..n)
        .map(|i| prior_w.and_then(|w| w.get(i)).copied().unwrap_or(1.0))
        .collect();
    Ok((yp, wt))
}

/// Input problem bundle passed to [`run_glm_irls`].
struct GlmIrlsInput<'a> {
    /// `n x p` design [`DenseMatrix`].
    x_mat: &'a DenseMatrix,
    /// Length-`n` response vector.
    y: &'a [f64],
    /// Length-`n` prior weights.
    prior_wt: &'a [f64],
    /// Length-`n` offset vector.
    offset: &'a [f64],
    /// [`GlmFamilyKind`].
    fam: GlmFamilyKind,
    /// [`GlmLinkKind`].
    link: GlmLinkKind,
}

/// Converged Iteratively Reweighted Least Squares (`IRLS`) state produced by [`run_glm_irls`].
struct GlmIrlsFit {
    /// Final working-response pivoted weighted `QR` decomposition.
    qr: PivotedQrLsResult,
    /// Converged linear predictor $\eta = X \hat{\beta} + \text{offset}$.
    eta: Vec<f64>,
    /// Converged fitted mean $\mu = g^{-1}(\eta)$.
    mu: Vec<f64>,
    /// Final working `IRLS` weights.
    irls_w: Vec<f64>,
    /// Residual deviance.
    dev: f64,
    /// Null model deviance.
    null_dev: f64,
    /// Null model degrees of freedom.
    df_null: usize,
    /// Executed `IRLS` iteration count.
    iters: usize,
    /// Whether relative deviance change satisfied `epsilon`.
    converged: bool,
}

/// Runs Iteratively Reweighted Least Squares (`IRLS`) for `glm.fit`.
///
/// # Arguments
/// * `inp` - [`GlmIrlsInput`] problem data and family/link.
/// * `ctrl` - `(epsilon, maxit)` convergence settings.
///
/// # Returns
/// [`GlmIrlsFit`].
///
/// # Errors
/// Propagates weighted `QR` domain errors.
fn run_glm_irls(inp: &GlmIrlsInput<'_>, ctrl: (f64, usize)) -> RookResult<GlmIrlsFit> {
    let (x_mat, y, prior_wt, offset, fam, link) = (
        inp.x_mat,
        inp.y,
        inp.prior_wt,
        inp.offset,
        inp.fam,
        inp.link,
    );
    let (n, (eps, maxit)) = (x_mat.rows, ctrl);
    let mut mu: Vec<f64> = y
        .iter()
        .zip(prior_wt.iter())
        .map(|(&yi, &wi)| fam.init_mu(yi, wi))
        .collect();
    let mut eta: Vec<f64> = mu.iter().map(|&m| link.linkfun(m)).collect();
    let mut dev_old = f64::INFINITY;
    let (mut irls_w, mut work_z) = (vec![1.0_f64; n], vec![0.0_f64; n]);
    let (total_iters, mut iter) = (maxit.max(1), 1_usize);

    let (qr_final, dev, iters, converged) = loop {
        for i in 0..n {
            let (yi, mi, ei) = (
                y.get(i).copied().unwrap_or(0.0),
                mu.get(i).copied().unwrap_or(0.5),
                eta.get(i).copied().unwrap_or(0.0),
            );
            let (oi, pwi) = (
                offset.get(i).copied().unwrap_or(0.0),
                prior_wt.get(i).copied().unwrap_or(1.0),
            );
            let dmu = link.mu_eta(ei);
            let wi = if pwi <= 0.0 {
                0.0
            } else {
                (pwi * (dmu * dmu) / fam.variance(mi)).max(1e-15)
            };
            let _ = irls_w.get_mut(i).map(|s| *s = wi);
            let _ = work_z.get_mut(i).map(|s| *s = (ei - oi) + (yi - mi) / dmu);
        }
        let qr = solve_pivoted_weighted_qr(x_mat, &work_z, Some(&irls_w), None, 1e-7)?;
        for i in 0..n {
            let ei =
                qr.fitted.get(i).copied().unwrap_or(0.0) + offset.get(i).copied().unwrap_or(0.0);
            let _ = eta.get_mut(i).map(|s| *s = ei);
            let _ = mu.get_mut(i).map(|s| *s = link.linkinv(ei));
        }
        let cur_dev: f64 = (0..n)
            .map(|i| {
                fam.dev_resids_sq(
                    y.get(i).copied().unwrap_or(0.0),
                    mu.get(i).copied().unwrap_or(0.0),
                    prior_wt.get(i).copied().unwrap_or(1.0),
                )
            })
            .sum();
        if (cur_dev - dev_old).abs() / (0.1 + cur_dev.abs()) < eps {
            break (qr, cur_dev, iter, true);
        }
        if iter >= total_iters {
            break (qr, cur_dev, iter, false);
        }
        dev_old = cur_dev;
        iter = iter.saturating_add(1);
    };

    let n_pos = prior_wt.iter().filter(|&&w| w > 0.0).count();
    let has_int_col = x_mat.cols > 0 && (0..n).all(|r| (x_mat.get(r, 0) - 1.0).abs() <= 1e-12);
    let w_sum: f64 = prior_wt.iter().copied().sum();
    let null_mu = if has_int_col && w_sum > 0.0 {
        vec![
            y.iter()
                .zip(prior_wt.iter())
                .map(|(&yi, &wi)| wi * yi)
                .sum::<f64>()
                / w_sum;
            n
        ]
    } else {
        offset.iter().map(|&oi| link.linkinv(oi)).collect()
    };
    let null_dev: f64 = (0..n)
        .map(|i| {
            fam.dev_resids_sq(
                y.get(i).copied().unwrap_or(0.0),
                null_mu.get(i).copied().unwrap_or(0.0),
                prior_wt.get(i).copied().unwrap_or(1.0),
            )
        })
        .sum();
    Ok(GlmIrlsFit {
        qr: qr_final,
        eta,
        mu,
        irls_w,
        dev,
        null_dev,
        df_null: n_pos.saturating_sub(usize::from(has_int_col)),
        iters,
        converged,
    })
}

/// Packages converged `IRLS` outputs into an S3 `c("glm", "lm")` list [`RVal`].
///
/// # Arguments
/// * `fit` - Converged [`GlmIrlsFit`].
/// * `meta` - `(col_names, family_rval, aic_val)`.
/// * `inputs` - `(y_vec, prior_wt, offset)`.
/// * `extras` - `(terms_opt, model_frame_opt, design_x_opt)`.
///
/// # Returns
/// S3 `c("glm", "lm")` named `list` [`RVal`].
#[must_use]
fn assemble_glm_rval(
    fit: &GlmIrlsFit,
    meta: (Vec<Option<String>>, RVal, RDouble),
    inputs: (&[f64], &[f64], &[f64]),
    extras: (Option<RVal>, Option<RVal>, Option<RVal>),
) -> RVal {
    let (col_names, fam_rval, aic) = meta;
    let (y_vec, prior_wt, offset) = inputs;
    let qr = &fit.qr;
    let coef_val = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(qr.coefficients.clone()),
        RAttrs {
            names: Some(col_names),
            ..RAttrs::default()
        },
    )));
    let mut elems = vec![
        coef_val,
        RVal::dbl_vec(
            qr.residuals
                .iter()
                .copied()
                .map(RDouble::from_f64)
                .collect(),
        ),
        RVal::dbl_vec(fit.mu.iter().copied().map(RDouble::from_f64).collect()),
        RVal::dbl_vec(qr.effects.iter().copied().map(RDouble::from_f64).collect()),
        RVal::scalar_int(RInteger::from_raw_abi(i32::try_from(qr.rank).unwrap_or(0))),
        build_qr_list_rval(qr, 1e-7),
        fam_rval,
        RVal::dbl_vec(fit.eta.iter().copied().map(RDouble::from_f64).collect()),
        RVal::scalar_dbl(RDouble::from_f64(fit.dev)),
        RVal::scalar_dbl(aic),
        RVal::scalar_dbl(RDouble::from_f64(fit.null_dev)),
        RVal::scalar_int(RInteger::from_raw_abi(
            i32::try_from(fit.iters).unwrap_or(1),
        )),
        RVal::dbl_vec(fit.irls_w.iter().copied().map(RDouble::from_f64).collect()),
        RVal::dbl_vec(prior_wt.iter().copied().map(RDouble::from_f64).collect()),
        RVal::scalar_int(RInteger::from_raw_abi(
            i32::try_from(qr.df_residual).unwrap_or(0),
        )),
        RVal::scalar_int(RInteger::from_raw_abi(
            i32::try_from(fit.df_null).unwrap_or(0),
        )),
        RVal::dbl_vec(y_vec.iter().copied().map(RDouble::from_f64).collect()),
        RVal::scalar_bool(fit.converged),
        RVal::dbl_vec(offset.iter().copied().map(RDouble::from_f64).collect()),
    ];
    let mut names: Vec<Option<String>> = [
        "coefficients",
        "residuals",
        "fitted.values",
        "effects",
        "rank",
        "qr",
        "family",
        "linear.predictors",
        "deviance",
        "aic",
        "null.deviance",
        "iter",
        "weights",
        "prior.weights",
        "df.residual",
        "df.null",
        "y",
        "converged",
        "offset",
    ]
    .into_iter()
    .map(|s| Some(s.to_owned()))
    .collect();
    for (key, opt_v) in [("terms", extras.0), ("model", extras.1), ("x", extras.2)] {
        if let Some(v) = opt_v {
            elems.push(v);
            names.push(Some(key.to_owned()));
        }
    }
    let attrs = RAttrs {
        names: Some(names),
        class: Some(vec!["glm".to_owned(), "lm".to_owned()]),
        ..RAttrs::default()
    };
    RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs,
    }))
}

/// Computes GLM dispersion (`1.0` for `binomial`/`poisson`, Pearson WRSS / `df.residual` otherwise).
///
/// # Arguments
/// * `obj` - Fitted `"glm"` list [`RVal`].
/// * `fixed_unit` - `true` for fixed unit dispersion (`binomial`, `poisson`).
/// * `disp_override` - Optional user-supplied dispersion parameter.
///
/// # Returns
/// Estimated or fixed dispersion scalar.
#[must_use]
fn compute_glm_dispersion(obj: &RVal, fixed_unit: bool, disp_override: Option<f64>) -> f64 {
    disp_override.unwrap_or_else(|| {
        if fixed_unit {
            1.0
        } else {
            let df_res = model_usize_field(obj, "df.residual");
            if df_res > 0 {
                let wrss: f64 = model_f64_field(obj, "weights")
                    .iter()
                    .zip(model_f64_field(obj, "residuals").iter())
                    .map(|(&w, &r)| w * r * r)
                    .sum();
                wrss / usize_f64(df_res)
            } else {
                f64::NAN
            }
        }
    })
}

/// Computes S3 `"summary.glm"`.
///
/// Builds the 4-column (`Estimate`, `Std. Error`, `z/t value`, `Pr(>|z/t|)`) `"summary.glm"` table.
///
/// # Arguments
/// * `coefs` - Fitted coefficient vector.
/// * `coef_names` - Parameter labels aligned with `coefs`.
/// * `piv` - Zero-based QR column pivot order.
/// * `cov_u` - Unscaled `(X'WX)^{-1}` matrix of rank `spec.0`.
/// * `spec` - `(rank, df_res, dispersion, fixed_unit)` summary parameters.
///
/// # Returns
/// `(coef_table_rval, pivoted_row_names)` pair.
fn build_glm_coef_table(
    coefs: &[RDouble],
    coef_names: &[Option<String>],
    piv: &[usize],
    cov_u: &DenseMatrix,
    spec: (usize, usize, f64, bool),
) -> (RVal, Vec<Option<String>>) {
    let (rank, df_res, dispersion, fixed_unit) = spec;
    let (mut est_col, mut se_col, mut stat_col, mut p_col, mut row_nms) = (
        Vec::with_capacity(rank),
        Vec::with_capacity(rank),
        Vec::with_capacity(rank),
        Vec::with_capacity(rank),
        Vec::with_capacity(rank),
    );
    for j in 0..rank {
        let orig = piv.get(j).copied().unwrap_or(j);
        let est = coefs.get(orig).copied().map_or(0.0, RDouble::to_f64);
        let se = (dispersion * cov_u.get(j, j)).max(0.0).sqrt();
        let st = est / se;
        let pv = if fixed_unit {
            2.0 * pnorm(-st.abs(), 0.0, 1.0, TailSide::Lower, ProbScale::Linear)
        } else if df_res > 0 {
            2.0 * pt_dist(
                -st.abs(),
                usize_f64(df_res),
                None,
                TailSide::Lower,
                ProbScale::Linear,
            )
        } else {
            f64::NAN
        };
        est_col.push(est);
        se_col.push(se);
        stat_col.push(st);
        p_col.push(pv);
        row_nms.push(coef_names.get(orig).cloned().flatten());
    }
    let mut flat = Vec::with_capacity(rank.saturating_mul(4));
    flat.extend(est_col);
    flat.extend(se_col);
    flat.extend(stat_col);
    flat.extend(p_col);
    let (stat_lbl, p_lbl) = if fixed_unit {
        ("z value", "Pr(>|z|)")
    } else {
        ("t value", "Pr(>|t|)")
    };
    let col_hdrs = ["Estimate", "Std. Error", stat_lbl, p_lbl]
        .into_iter()
        .map(|s| Some(s.to_owned()))
        .collect();
    let ctab_rval = dense_to_rval(
        &dense_with_data(rank, 4, flat),
        Some(vec![Some(row_nms.clone()), Some(col_hdrs)]),
    );
    (ctab_rval, row_nms)
}

/// Computes S3 `"summary.glm"` (`$coefficients`, `$dispersion`, `$cov.unscaled`, `$cov.scaled`).
///
/// # Arguments
/// * `obj` - Fitted S3 `"glm"` object [`RVal`].
/// * `disp_override` - Optional user-specified dispersion parameter.
///
/// # Returns
/// S3 `"summary.glm"` named `list` [`RVal`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `obj` lacks required `"glm"` fields.
pub(super) fn compute_summary_glm(obj: &RVal, disp_override: Option<f64>) -> RookResult<RVal> {
    let mut warns = Vec::new();
    let coefs_rval = lookup_named_list_elem(Some(obj), "coefficients")
        .ok_or_else(|| rt_err("missing coefficients in glm object"))?;
    let coefs = to_dbl_vec(coefs_rval, &mut warns)?;
    let coef_names = coefs_rval
        .attrs()
        .and_then(|a| a.names.clone())
        .unwrap_or_else(|| (1..=coefs.len()).map(|i| Some(format!("x{i}"))).collect());
    let fam_rval = lookup_named_list_elem(Some(obj), "family")
        .ok_or_else(|| rt_err("missing family in glm object"))?;
    let fam_name = lookup_named_list_elem(Some(fam_rval), "family")
        .and_then(as_chr_slice)
        .and_then(|v| v.first().cloned().flatten())
        .unwrap_or_else(|| "gaussian".to_owned());
    let fixed_unit = matches!(fam_name.as_str(), "binomial" | "poisson");
    let (rank, df_res, df_null) = (
        model_usize_field(obj, "rank"),
        model_usize_field(obj, "df.residual"),
        model_usize_field(obj, "df.null"),
    );
    let dispersion = compute_glm_dispersion(obj, fixed_unit, disp_override);

    let qr_obj = lookup_named_list_elem(Some(obj), "qr")
        .ok_or_else(|| rt_err("missing qr in glm object"))?;
    let piv: Vec<usize> = lookup_named_list_elem(Some(qr_obj), "pivot")
        .and_then(|v| to_int_vec(v, &mut warns).ok())
        .map_or_default(|v| {
            v.into_iter()
                .filter_map(RInteger::to_finite_i32)
                .filter_map(|i| usize::try_from(i.saturating_sub(1)).ok())
                .collect()
        });
    let cov_u = rval_to_dense(
        lookup_named_list_elem(Some(qr_obj), "cov.unscaled")
            .ok_or_else(|| rt_err("missing cov.unscaled"))?,
        &mut warns,
    )?;

    let (ctab_rval, row_nms) = build_glm_coef_table(
        &coefs,
        &coef_names,
        &piv,
        &cov_u,
        (rank, df_res, dispersion, fixed_unit),
    );
    let cov_s = dense_with_data(
        cov_u.rows,
        cov_u.cols,
        cov_u.data.iter().map(|&v| v * dispersion).collect(),
    );
    let dn = Some(vec![Some(row_nms.clone()), Some(row_nms)]);
    let names = "coefficients,dispersion,deviance,null.deviance,aic,df.residual,df.null,cov.unscaled,cov.scaled"
        .split(',')
        .map(|s| Some(s.to_owned()))
        .collect();
    let na_dbl = || RVal::scalar_dbl(RDouble::NA);
    let elems = vec![
        ctab_rval,
        RVal::scalar_dbl(RDouble::from_f64(dispersion)),
        lookup_named_list_elem(Some(obj), "deviance")
            .cloned()
            .unwrap_or_else(na_dbl),
        lookup_named_list_elem(Some(obj), "null.deviance")
            .cloned()
            .unwrap_or_else(na_dbl),
        lookup_named_list_elem(Some(obj), "aic")
            .cloned()
            .unwrap_or_else(na_dbl),
        RVal::scalar_int(RInteger::from_raw_abi(i32::try_from(df_res).unwrap_or(0))),
        RVal::scalar_int(RInteger::from_raw_abi(i32::try_from(df_null).unwrap_or(0))),
        dense_to_rval(&cov_u, dn.clone()),
        dense_to_rval(&cov_s, dn),
    ];
    let attrs = RAttrs {
        names: Some(names),
        class: Some(vec!["summary.glm".to_owned()]),
        ..RAttrs::default()
    };
    Ok(RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs,
    })))
}

/// Parses `(epsilon, maxit)` from an optional `glm.control` list [`RVal`].
///
/// # Arguments
/// * `ctrl_val` - Optional `control` [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `(epsilon, maxit)` pair.
#[must_use]
fn extract_glm_control(ctrl_val: Option<&RVal>, warns: &mut Vec<&'static str>) -> (f64, usize) {
    let eps = lookup_named_list_elem(ctrl_val, "epsilon")
        .and_then(|v| to_dbl_vec(v, warns).ok())
        .and_then(|v| v.first().copied())
        .map_or(1e-8, RDouble::to_f64);
    let maxit_f = lookup_named_list_elem(ctrl_val, "maxit")
        .and_then(|v| to_dbl_vec(v, warns).ok())
        .and_then(|v| v.first().copied())
        .map_or(25.0, RDouble::to_f64);
    (eps, format!("{maxit_f:.0}").parse::<usize>().unwrap_or(25))
}

/// Evaluates `glm.fit(x, y, weights, ..., offset, family, control)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// [`EvalOutput`] wrapping S3 `c("glm", "lm")` list.
///
/// # Errors
/// Propagates conformability, binomial domain, or `IRLS` `QR` errors.
fn eval_glm_fit_call(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let mut xt = extract_numeric_table(req_arg(args, "x", 0)?, warns)?;
    let raw_cnames = xt.colnames.take();
    let x_mat = xt.into_dense_matrix();
    let y_raw = req_arg(args, "y", 1)?;
    let prior_opt = arg_opt(args, "weights", 2)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(|wv| to_dbl_vec(wv, warns))
        .transpose()?
        .map(|v| v.into_iter().map(RDouble::to_f64).collect::<Vec<_>>());
    let offset = arg_opt(args, "offset", 6)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(|ov| to_dbl_vec(ov, warns))
        .transpose()?
        .map_or_else(
            || vec![0.0; x_mat.rows],
            |v| v.into_iter().map(RDouble::to_f64).collect(),
        );
    let (fam, link, fam_rval) = resolve_glm_family(vm, arg_opt(args, "family", 7), env_id)?;
    let ctrl = extract_glm_control(arg_opt(args, "control", 8), warns);
    let (y_vec, prior_wt) = if matches!(
        fam,
        GlmFamilyKind::Binomial | GlmFamilyKind::QuasiBinomial | GlmFamilyKind::Quasi(3)
    ) {
        prepare_binomial_response(y_raw, prior_opt.as_deref(), x_mat.rows)?
    } else {
        (
            to_dbl_vec(y_raw, warns)?
                .into_iter()
                .map(RDouble::to_f64)
                .collect(),
            prior_opt.unwrap_or_else(|| vec![1.0; x_mat.rows]),
        )
    };
    let fit = run_glm_irls(
        &GlmIrlsInput {
            x_mat: &x_mat,
            y: &y_vec,
            prior_wt: &prior_wt,
            offset: &offset,
            fam,
            link,
        },
        ctrl,
    )?;
    let aic = fam.compute_aic(&y_vec, &fit.mu, &prior_wt, fit.dev, fit.qr.rank);
    let col_names =
        raw_cnames.unwrap_or_else(|| (1..=x_mat.cols).map(|i| Some(format!("x{i}"))).collect());
    Ok(EvalOutput::vis(assemble_glm_rval(
        &fit,
        (col_names, fam_rval, aic),
        (&y_vec, &prior_wt, &offset),
        (None, None, None),
    )))
}

/// Evaluates `glm(formula, family = gaussian, data, weights, subset, na.action, ..., control, model, x)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// [`EvalOutput`] wrapping S3 `c("glm", "lm")` list.
///
/// # Errors
/// Propagates formula, family, binomial domain, or `IRLS` `QR` errors.
fn eval_glm_formula_call(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let f_val = coerce_to_formula(req_arg(args, "formula", 0)?, env_id)?;
    let (fam, link, fam_rval) = resolve_glm_family(vm, arg_opt(args, "family", 1), env_id)?;
    let mut mf_args = vec![(Some("formula".to_owned()), f_val.clone())];
    for (tag, pos) in [("data", 2), ("weights", 3), ("subset", 4), ("na.action", 5)] {
        if let Some(v) = arg_opt(args, tag, pos) {
            mf_args.push((Some(tag.to_owned()), v.clone()));
        }
    }
    if let Some(v) = arg_opt(args, "offset", usize::MAX) {
        mf_args.push((Some("offset".to_owned()), v.clone()));
    }
    let (mf, spec) = build_model_frame_and_spec(vm, &mf_args, env_id)?;
    if spec.response_expr.is_none() {
        return Err(rt_err("'glm' requires a two-sided formula with a response").into());
    }
    let contr_arg = arg_opt(args, "contrasts", usize::MAX)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let (x_mat, col_names, assign) = build_design_matrix_from_frame(&spec, &mf, contr_arg)?;
    let y_raw = as_data_frame_list(&mf)
        .and_then(|lb| lb.elems.first())
        .unwrap_or(&RVal::Null);
    let prior_opt =
        lookup_named_list_elem(Some(&mf), "(weights)").map(|_| model_f64_field(&mf, "(weights)"));
    let offset = lookup_named_list_elem(Some(&mf), "(offset)").map_or_else(
        || vec![0.0; x_mat.rows],
        |_| model_f64_field(&mf, "(offset)"),
    );
    let (y_vec, prior_wt) = if matches!(
        fam,
        GlmFamilyKind::Binomial | GlmFamilyKind::QuasiBinomial | GlmFamilyKind::Quasi(3)
    ) {
        prepare_binomial_response(y_raw, prior_opt.as_deref(), x_mat.rows)?
    } else {
        (
            to_dbl_vec(y_raw, warns)?
                .into_iter()
                .map(RDouble::to_f64)
                .collect(),
            prior_opt.unwrap_or_else(|| vec![1.0; x_mat.rows]),
        )
    };
    let ctrl = extract_glm_control(arg_opt(args, "control", usize::MAX), warns);
    let keep_x = opt_bool_arg(vm, args, "x", usize::MAX, false)?;
    let keep_model = opt_bool_arg(vm, args, "model", usize::MAX, true)?;
    let fit = run_glm_irls(
        &GlmIrlsInput {
            x_mat: &x_mat,
            y: &y_vec,
            prior_wt: &prior_wt,
            offset: &offset,
            fam,
            link,
        },
        ctrl,
    )?;
    let aic = fam.compute_aic(&y_vec, &fit.mu, &prior_wt, fit.dev, fit.qr.rank);
    let x_stored = keep_x.then(|| wrap_design_matrix_rval(&x_mat, &col_names, &assign));
    let cn_opt: Vec<Option<String>> = col_names.into_iter().map(Some).collect();
    Ok(EvalOutput::vis(assemble_glm_rval(
        &fit,
        (cn_opt, fam_rval, aic),
        (&y_vec, &prior_wt, &offset),
        (
            Some(spec.to_terms_rval(&f_val)),
            keep_model.then_some(mf),
            x_stored,
        ),
    )))
}

/// Evaluates `predict.glm(object, newdata = NULL, type = c("link", "response"), se.fit = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// [`EvalOutput`] containing predicted link/response values or `se.fit` list.
///
/// # Errors
/// Propagates invalid `type` or design matrix reconstruction errors.
fn eval_predict_glm_call(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let obj = req_arg(args, "object", 0)?;
    let newdata_opt =
        arg_opt(args, "newdata", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let ptype = opt_str_arg_or(args, "type", 2, "link")?;
    let se_fit = opt_bool_arg(vm, args, "se.fit", 3, false)?;
    let (fam, link, _) =
        resolve_glm_family(vm, lookup_named_list_elem(Some(obj), "family"), env_id)?;

    let x_new = extract_prediction_design_matrix(vm, obj, newdata_opt, env_id)?;
    let coefs = to_dbl_vec(
        lookup_named_list_elem(Some(obj), "coefficients")
            .ok_or_else(|| rt_err("missing coefficients"))?,
        warns,
    )?;
    let qr_obj = lookup_named_list_elem(Some(obj), "qr").ok_or_else(|| rt_err("missing qr"))?;
    let rank = model_usize_field(obj, "rank");
    let piv: Vec<usize> = lookup_named_list_elem(Some(qr_obj), "pivot")
        .and_then(|v| to_int_vec(v, warns).ok())
        .map_or_default(|v| {
            v.into_iter()
                .filter_map(RInteger::to_finite_i32)
                .filter_map(|i| usize::try_from(i.saturating_sub(1)).ok())
                .collect()
        });
    let r11_inv = rval_to_dense(
        lookup_named_list_elem(Some(qr_obj), "r11.inv").ok_or_else(|| rt_err("missing r11.inv"))?,
        warns,
    )?;
    let disp_sqrt = compute_glm_dispersion(
        obj,
        matches!(fam, GlmFamilyKind::Binomial | GlmFamilyKind::Poisson),
        None,
    )
    .max(0.0)
    .sqrt();
    let train_off = model_f64_field(obj, "offset");

    let n_pred = x_new.rows;
    let (mut pred_vec, mut se_vec) = (Vec::with_capacity(n_pred), Vec::with_capacity(n_pred));
    for i in 0..n_pred {
        let mut eta_i = if newdata_opt.is_none() {
            train_off.get(i).copied().unwrap_or(0.0)
        } else {
            0.0
        };
        let mut x_piv = Vec::with_capacity(rank);
        for j in 0..rank {
            let orig = piv.get(j).copied().unwrap_or(j);
            let xij = x_new.get(i, orig);
            eta_i = xij.mul_add(coefs.get(orig).copied().map_or(0.0, RDouble::to_f64), eta_i);
            x_piv.push(xij);
        }
        let u_sq: f64 = (0..rank)
            .map(|m| {
                (0..=m)
                    .map(|j| r11_inv.get(j, m) * x_piv.get(j).copied().unwrap_or(0.0))
                    .sum::<f64>()
                    .powi(2)
            })
            .sum();
        let se_eta = disp_sqrt * u_sq.sqrt();
        match ptype.as_str() {
            "link" => {
                pred_vec.push(eta_i);
                se_vec.push(se_eta);
            }
            "response" => {
                pred_vec.push(link.linkinv(eta_i));
                se_vec.push(se_eta * link.mu_eta(eta_i).abs());
            }
            other => return Err(rt_err(format!("invalid predict.glm type '{other}'")).into()),
        }
    }
    let fit_rval = RVal::dbl_vec(pred_vec.into_iter().map(RDouble::from_f64).collect());
    if se_fit {
        let names = ["fit", "se.fit", "residual.scale"]
            .into_iter()
            .map(|s| Some(s.to_owned()))
            .collect();
        let elems = vec![
            fit_rval,
            RVal::dbl_vec(se_vec.into_iter().map(RDouble::from_f64).collect()),
            RVal::scalar_dbl(RDouble::from_f64(disp_sqrt)),
        ];
        Ok(EvalOutput::vis(RVal::list_with_names(elems, Some(names))))
    } else {
        Ok(EvalOutput::vis(fit_rval))
    }
}

/// Computes `"deviance"`, `"pearson"`, `"working"`, or `"response"` residuals for a `"glm"` object.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `obj` - Fitted S3 `"glm"` object [`RVal`].
/// * `rtype` - Residual type (`"deviance"`, `"pearson"`, `"working"`, `"response"`).
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Residual `double` vector [`RVal`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] on unrecognized `rtype` or invalid family.
fn compute_glm_residuals(vm: &mut Vm, obj: &RVal, rtype: &str, env_id: u32) -> FlowResult<RVal> {
    let (y, mu, pw) = (
        model_f64_field(obj, "y"),
        model_f64_field(obj, "fitted.values"),
        model_f64_field(obj, "prior.weights"),
    );
    let (fam, _, _) = resolve_glm_family(vm, lookup_named_list_elem(Some(obj), "family"), env_id)?;
    let out: Vec<RDouble> = match rtype {
        "working" => model_f64_field(obj, "residuals")
            .into_iter()
            .map(RDouble::from_f64)
            .collect(),
        "response" => y
            .iter()
            .zip(mu.iter())
            .map(|(&yi, &mi)| RDouble::from_f64(yi - mi))
            .collect(),
        "pearson" => (0..y.len())
            .map(|i| {
                let (yi, mi, wi) = (
                    y.get(i).copied().unwrap_or(0.0),
                    mu.get(i).copied().unwrap_or(0.0),
                    pw.get(i).copied().unwrap_or(1.0),
                );
                RDouble::from_f64((yi - mi) * wi.sqrt() / fam.variance(mi).sqrt())
            })
            .collect(),
        "deviance" => (0..y.len())
            .map(|i| {
                let (yi, mi, wi) = (
                    y.get(i).copied().unwrap_or(0.0),
                    mu.get(i).copied().unwrap_or(0.0),
                    pw.get(i).copied().unwrap_or(1.0),
                );
                let sign = if yi >= mi { 1.0 } else { -1.0 };
                RDouble::from_f64(sign * fam.dev_resids_sq(yi, mi, wi).sqrt())
            })
            .collect(),
        other => return Err(rt_err(format!("invalid residuals.glm type '{other}'")).into()),
    };
    Ok(RVal::dbl_vec(out))
}

/// Evaluates GLM family constructors, `glm.control`, `glm.fit`, `glm`, and S3 `*.glm` methods.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin function name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates invalid family/link, control, or `IRLS` fitting errors.
pub fn eval_glm_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    match name {
        "gaussian" | "binomial" | "poisson" | "Gamma" | "quasibinomial" | "quasipoisson" => {
            let (fam, def_link, var_lbl) = match name {
                "gaussian" => (GlmFamilyKind::Gaussian, "identity", "constant"),
                "binomial" => (GlmFamilyKind::Binomial, "logit", "mu(1-mu)"),
                "poisson" => (GlmFamilyKind::Poisson, "log", "mu"),
                "Gamma" => (GlmFamilyKind::Gamma, "inverse", "mu^2"),
                "quasibinomial" => (GlmFamilyKind::QuasiBinomial, "logit", "mu(1-mu)"),
                _ => (GlmFamilyKind::QuasiPoisson, "log", "mu"),
            };
            let l_str = match arg_opt(args, "link", 0) {
                Some(RVal::Symbol(s) | RVal::Builtin(s)) => s.clone(),
                Some(_) | None => opt_str_arg_or(args, "link", 0, def_link)?,
            };
            Ok(EvalOutput::vis(build_family_rval(
                fam,
                GlmLinkKind::from_r_str(&l_str)?,
                var_lbl,
            )))
        }
        "quasi" => {
            let l_str = opt_str_arg_or(args, "link", 0, "identity")?;
            let v_str = opt_str_arg_or(args, "variance", 1, "constant")?;
            let q_code = match v_str.as_str() {
                "constant" => 0,
                "mu" => 1,
                "mu^2" => 2,
                "mu(1-mu)" => 3,
                other => return Err(rt_err(format!("unknown quasi variance '{other}'")).into()),
            };
            Ok(EvalOutput::vis(build_family_rval(
                GlmFamilyKind::Quasi(q_code),
                GlmLinkKind::from_r_str(&l_str)?,
                &v_str,
            )))
        }
        "glm.control" => eval_glm_control_call(vm, args, warns),
        "glm.fit" => eval_glm_fit_call(vm, args, env_id, warns),
        "glm" => eval_glm_formula_call(vm, args, env_id, warns),
        "summary.glm" => {
            let obj = req_arg(args, "object", 0)?;
            let disp_override = arg_opt(args, "dispersion", usize::MAX)
                .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
                .and_then(|v| to_dbl_vec(v, &mut Vec::new()).ok())
                .and_then(|v| v.first().copied())
                .filter(|d| !d.is_na_or_nan())
                .map(RDouble::to_f64);
            Ok(EvalOutput::vis(compute_summary_glm(obj, disp_override)?))
        }
        "print.glm" | "print.summary.glm" => Ok(eval_print_glm_call(vm, name, args)),
        "predict.glm" => eval_predict_glm_call(vm, args, env_id, warns),
        "residuals.glm" => {
            let rtype = opt_str_arg_or(args, "type", 1, "deviance")?;
            Ok(EvalOutput::vis(compute_glm_residuals(
                vm,
                req_arg(args, "object", 0)?,
                &rtype,
                env_id,
            )?))
        }
        _ => {
            let sum = compute_summary_glm(req_arg(args, "object", 0)?, None)?;
            let cu = known_summary_dense(&sum, "cov.unscaled");
            let disp = model_f64_field(&sum, "dispersion")
                .first()
                .copied()
                .unwrap_or(1.0);
            let scaled = dense_with_data(
                cu.rows,
                cu.cols,
                cu.data.into_iter().map(|v| v * disp).collect(),
            );
            let dn = lookup_named_list_elem(Some(&sum), "cov.unscaled")
                .and_then(RVal::attrs)
                .and_then(|a| a.dimnames.clone());
            Ok(EvalOutput::vis(dense_to_rval(&scaled, dn)))
        }
    }
}

/// Evaluates `glm.control(epsilon = 1e-8, maxit = 25, trace = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Named `glm.control` list [`EvalOutput`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `epsilon <= 0` or `maxit < 1`.
fn eval_glm_control_call(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let eps = opt_dbl_arg(args, "epsilon", 0, 1e-8, warns)?
        .first()
        .copied()
        .map_or(1e-8, RDouble::to_f64);
    let maxit_f = opt_dbl_arg(args, "maxit", 1, 25.0, warns)?
        .first()
        .copied()
        .map_or(25.0, RDouble::to_f64);
    let trace = opt_bool_arg(vm, args, "trace", 2, false)?;
    if eps <= 0.0 || maxit_f < 1.0 {
        return Err(rt_err("invalid 'epsilon' or 'maxit' in glm.control").into());
    }
    let names = ["epsilon", "maxit", "trace"]
        .into_iter()
        .map(|s| Some(s.to_owned()))
        .collect();
    let elems = vec![
        RVal::scalar_dbl(RDouble::from_f64(eps)),
        RVal::scalar_dbl(RDouble::from_f64(maxit_f)),
        RVal::scalar_bool(trace),
    ];
    Ok(EvalOutput::vis(RVal::list_with_names(elems, Some(names))))
}

/// Formats `print.glm` and `print.summary.glm` summaries to `vm.stdout`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"print.glm"` or `"print.summary.glm"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Invisible input object [`EvalOutput`].
fn eval_print_glm_call(vm: &mut Vm, name: &str, args: &[(Option<String>, RVal)]) -> EvalOutput {
    let obj = args.first().map_or(RVal::Null, |(_, v)| v.clone());
    if let Some(coefs) = lookup_named_list_elem(Some(&obj), "coefficients") {
        let _ = writeln!(vm.stdout, "Coefficients:\n{}", format_rval_for_print(coefs));
    }
    let dev = model_f64_field(&obj, "deviance")
        .first()
        .copied()
        .unwrap_or(0.0);
    if name == "print.glm" {
        let ndev = model_f64_field(&obj, "null.deviance")
            .first()
            .copied()
            .unwrap_or(0.0);
        let _ = writeln!(
            vm.stdout,
            "Null Deviance: {ndev:.4}, Residual Deviance: {dev:.4}"
        );
    } else {
        let _ = writeln!(vm.stdout, "Residual deviance: {dev:.4}");
    }
    EvalOutput::invis(obj)
}
