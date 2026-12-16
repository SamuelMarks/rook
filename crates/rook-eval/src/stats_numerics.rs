// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Descriptive statistics, `fft`, quadrature, root-finding, splines, and `optim` builtins (`rook-eval::stats_numerics`).

use crate::arrays::{dense_to_rval, rval_to_dense};
use crate::coerce::{to_chr_vec, to_cplx_vec, to_dbl_vec, to_int_vec};
use crate::dataframe::{as_data_frame_list, data_frame_dims, is_data_frame};
use crate::format::format_rval_for_print;
use crate::stats_builtins::{
    arg_opt, opt_bool_arg, opt_dbl_arg, opt_str_arg_or, req_arg, req_dbl_arg,
};
use crate::value::{
    AtomicStorage, ClosureVal, EvalFlow, EvalOutput, FlowResult, FormalSpec, ListBox, RAttrs, RVal,
    VecBox, rt_err,
};
use crate::vm::{S3ActiveContext, Vm};
use core::fmt::Write as _;
use rook_core::{RDouble, RInteger};
use rook_error::RookResult;
use rook_rt::{
    AcfType, ApproxInterpolant, ApproxMethod, ApproxRule, ConvolveType, CorMethod,
    CubicSplineModel, DenseMatrix, DistMetric, ExtendInt, FilterMethod, NaUsePolicy, NlminbResult,
    OptimConfig, OptimMethod, QuantileType, SplineMethod, acf_1d, ccf_1d, convolve_1d,
    cov_or_cor_matrix, cov2cor_matrix, dist_lower_triangle, fft_1d, fivenum_r, integrate_gk15,
    iqr_r, mad_r, mahalanobis_sq, median_r, mvfft_cols, nlm_unconstrained, nlminb_box,
    optim_multivariate, optimize_1d_brent, polyroot_aberth, quantile_r, sd_1d, time_series_filter,
    uniroot_brent, var_1d, weighted_mean_r,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Column-major 2-D numeric table view extracted from a vector, matrix, or `data.frame`.
pub(crate) struct NumericTableView {
    /// Number of rows (`nrow`).
    pub nrows: usize,
    /// Number of columns (`ncol`).
    pub ncols: usize,
    /// Column-major [`RDouble`] elements (`len == nrows * ncols`).
    pub data: Vec<RDouble>,
    /// Optional row names (`rownames` or `names`).
    pub rownames: Option<Vec<Option<String>>>,
    /// Optional column names (`colnames`).
    pub colnames: Option<Vec<Option<String>>>,
    /// `true` when the input was a 2-D matrix or `data.frame`.
    pub was_2d: bool,
}

impl NumericTableView {
    /// Converts this column-major [`NumericTableView`] into an `f64` [`DenseMatrix`].
    ///
    /// # Returns
    /// Column-major [`DenseMatrix`] of shape `self.nrows x self.ncols`.
    #[must_use]
    pub(crate) fn into_dense_matrix(self) -> DenseMatrix {
        dense_with_data(
            self.nrows,
            self.ncols,
            self.data.into_iter().map(RDouble::to_f64).collect(),
        )
    }
}

/// Constructs a `rows x cols` [`DenseMatrix`] from a pre-sized column-major buffer (`len == rows * cols`).
///
/// # Arguments
/// * `rows` - Row count.
/// * `cols` - Column count.
/// * `data` - Column-major `f64` buffer of length `rows * cols`.
///
/// # Returns
/// Populated [`DenseMatrix`].
#[must_use]
pub(crate) fn dense_with_data(rows: usize, cols: usize, data: Vec<f64>) -> DenseMatrix {
    let mut mat = DenseMatrix::zeros(rows, cols);
    mat.data = data;
    mat
}

/// Extracts a column-major [`NumericTableView`] from a vector, matrix, or `data.frame`.
///
/// # Arguments
/// * `val` - Input vector, 2-D matrix, or `data.frame` [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Populated [`NumericTableView`].
///
/// # Errors
/// Propagates numeric coercion or >2-D array errors.
pub(crate) fn extract_numeric_table(
    val: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<NumericTableView> {
    if let Some(lb) = as_data_frame_list(val) {
        let (nrows, ncols) = data_frame_dims(val).unwrap_or((0, 0));
        let mut cols_buf = Vec::with_capacity(nrows.saturating_mul(ncols));
        for col in &lb.elems {
            let col_dbls = to_dbl_vec(col, warns)?;
            cols_buf.extend(col_dbls.into_iter().take(nrows));
        }
        return Ok(NumericTableView {
            nrows,
            ncols,
            data: cols_buf,
            rownames: None,
            colnames: lb.attrs.names.clone(),
            was_2d: true,
        });
    }
    let dbls = to_dbl_vec(val, warns)?;
    if let Some(dims) = val.attrs().and_then(|a| a.dim.as_ref()) {
        if dims.len() != 2 {
            return Err(rt_err("requires a numeric vector, matrix, or data.frame"));
        }
        let nr = dims.first().copied().unwrap_or(0);
        let nc = dims.get(1).copied().unwrap_or(0);
        let dn = val.attrs().and_then(|a| a.dimnames.as_ref());
        let rn = dn.and_then(|v| v.first()).cloned().flatten();
        let cn = dn.and_then(|v| v.get(1)).cloned().flatten();
        return Ok(NumericTableView {
            nrows: nr,
            ncols: nc,
            data: dbls,
            rownames: rn,
            colnames: cn,
            was_2d: true,
        });
    }
    let n = dbls.len();
    let rn = val.attrs().and_then(|a| a.names.clone());
    Ok(NumericTableView {
        nrows: n,
        ncols: 1,
        data: dbls,
        rownames: rn,
        colnames: None,
        was_2d: false,
    })
}

/// Formats percentage labels (`"0%"`, `"25%"`, `"33.33333%"`) for `quantile(..., names = TRUE)`.
///
/// # Arguments
/// * `probs` - Quantile probabilities in `[0, 1]`.
///
/// # Returns
/// Optional name vector matching `probs.len()`.
#[must_use]
fn format_quantile_names(probs: &[RDouble]) -> Vec<Option<String>> {
    probs
        .iter()
        .map(|&pr| {
            if pr.is_na_or_nan() {
                None
            } else {
                let pct = pr.to_f64() * 100.0;
                if (pct - pct.round()).abs() <= 1e-12 {
                    Some(format!("{pct:.0}%"))
                } else {
                    let s = format!("{pct:.5}");
                    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
                    Some(format!("{trimmed}%"))
                }
            }
        })
        .collect()
}

/// Extracts `(x_vec, y_vec)` coordinate vectors from `(x, y = NULL)` supporting 2-column matrix and
/// `list(x = ..., y = ...)` `xy.coords` inputs.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `(xs, ys)` [`RDouble`] vectors.
///
/// # Errors
/// Propagates missing `x` or numeric coercion errors.
fn extract_xy_coords(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<(Vec<RDouble>, Vec<RDouble>)> {
    let x_val = req_arg(args, "x", 0)?;
    let y_opt = arg_opt(args, "y", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    if let Some(yv) = y_opt {
        return Ok((to_dbl_vec(x_val, warns)?, to_dbl_vec(yv, warns)?));
    }
    if let RVal::List(lb) = x_val {
        let (x_el, y_el) = if let Some(nms) = &lb.attrs.names
            && let Some(xi) = nms.iter().position(|n| n.as_deref() == Some("x"))
            && let Some(yi) = nms.iter().position(|n| n.as_deref() == Some("y"))
        {
            (lb.elems.get(xi), lb.elems.get(yi))
        } else {
            (lb.elems.first(), lb.elems.get(1))
        };
        let xv = x_el.ok_or_else(|| rt_err("invalid 'x' list in xy.coords"))?;
        let yv = y_el.ok_or_else(|| rt_err("invalid 'y' list in xy.coords"))?;
        return Ok((to_dbl_vec(xv, warns)?, to_dbl_vec(yv, warns)?));
    }
    if let Some(dims) = x_val.attrs().and_then(|a| a.dim.as_ref())
        && dims.len() == 2
        && dims.get(1).copied().unwrap_or(0) >= 2
    {
        let nr = dims.first().copied().unwrap_or(0);
        let dbls = to_dbl_vec(x_val, warns)?;
        let xs = dbls.get(0..nr).unwrap_or_default().to_vec();
        let ys = dbls
            .get(nr..nr.saturating_mul(2))
            .unwrap_or_default()
            .to_vec();
        return Ok((xs, ys));
    }
    let ys = to_dbl_vec(x_val, warns)?;
    let xs = (1..=ys.len())
        .map(|i| RDouble::from_f64(f64::from(u32::try_from(i).unwrap_or(u32::MAX))))
        .collect();
    Ok((xs, ys))
}

/// Builds a uniform linear grid of `n_pts` points across `[lo, hi]`.
///
/// # Arguments
/// * `lo` - Finite minimum abscissa.
/// * `hi` - Finite maximum abscissa.
/// * `n_pts` - Number of grid points (`>= 1`).
///
/// # Returns
/// Vector of [`RDouble`] grid points.
#[must_use]
fn make_linear_grid(lo: f64, hi: f64, n_pts: usize) -> Vec<RDouble> {
    if n_pts == 0 {
        return Vec::new();
    }
    if n_pts == 1 {
        return vec![RDouble::from_f64(lo)];
    }
    let denom = f64::from(u32::try_from(n_pts.saturating_sub(1)).unwrap_or(1));
    (0..n_pts)
        .map(|i| {
            let t = f64::from(u32::try_from(i).unwrap_or(0)) / denom;
            RDouble::from_f64(t.mul_add(hi - lo, lo))
        })
        .collect()
}

/// Parses an [`ApproxRule`] from integer code `1` or `2`.
///
/// # Arguments
/// * `code` - Rule integer (`1` = `NA`, `2` = clamp).
///
/// # Returns
/// [`ApproxRule`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `code` is not `1` or `2`.
fn parse_approx_rule(code: i32) -> RookResult<ApproxRule> {
    match code {
        1 => Ok(ApproxRule::NaOutside),
        2 => Ok(ApproxRule::ClampOutside),
        other => Err(rt_err(format!(
            "approx(): 'rule' must be 1 or 2, got {other}"
        ))),
    }
}

/// Evaluates an R callable `f(x_rval, extra_args...)` and extracts a finite/non-`NA` scalar `f64`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `fun` - Resolved callable [`RVal`].
/// * `x_rval` - Primary argument [`RVal`].
/// * `extra` - Forwarded `...` `(tag, RVal)` pairs.
/// * `env_id` - Caller environment id.
/// * `pending_flow` - Slot capturing non-error control transfers (`ExitingCatch`, `Return`, etc.).
///
/// # Returns
/// Scalar `f64` objective result.
///
/// # Errors
/// Propagates runtime errors or non-scalar objective return values.
fn invoke_scalar_r_obj(
    vm: &mut Vm,
    fun: &RVal,
    x_rval: RVal,
    extra: &[(Option<String>, RVal)],
    env_id: u32,
    pending_flow: &mut Option<EvalFlow>,
) -> RookResult<f64> {
    let mut call_args = Vec::with_capacity(extra.len().saturating_add(1));
    call_args.push((None, x_rval));
    call_args.extend(extra.iter().cloned());
    let out = match vm.invoke_evaluated_callable(fun.clone(), call_args, env_id) {
        Ok(o) => o.value,
        Err(EvalFlow::Error(err)) => return Err(err),
        Err(flow) => {
            *pending_flow = Some(flow);
            return Err(rt_err("non-local control transfer inside callback"));
        }
    };
    let mut warns = Vec::new();
    let dbls = to_dbl_vec(&out, &mut warns)?;
    let [only] = dbls.as_slice() else {
        return Err(rt_err(
            "objective function must return a scalar numeric value",
        ));
    };
    if only.is_na_real() {
        return Err(rt_err("NA/NaN replaced by maximum positive value"));
    }
    Ok(only.to_f64())
}

/// Evaluates an R gradient callable `gr(par_rval, extra_args...)` into `Vec<f64>` of length `dim`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `grad_fun` - Resolved gradient callable [`RVal`].
/// * `par_rval` - Parameter vector [`RVal`].
/// * `dim` - Expected gradient length.
/// * `extra` - Forwarded `...` `(tag, RVal)` pairs.
/// * `env_id` - Caller environment id.
/// * `pending_flow` - Slot capturing non-error control transfers.
///
/// # Returns
/// Gradient `Vec<f64>`.
///
/// # Errors
/// Propagates callback errors or gradient length mismatches.
fn invoke_vec_r_grad(
    vm: &mut Vm,
    grad_fun: &RVal,
    par_rval: RVal,
    dim: usize,
    extra: &[(Option<String>, RVal)],
    env_id: u32,
    pending_flow: &mut Option<EvalFlow>,
) -> RookResult<Vec<f64>> {
    let mut call_args = Vec::with_capacity(extra.len().saturating_add(1));
    call_args.push((None, par_rval));
    call_args.extend(extra.iter().cloned());
    let out = match vm.invoke_evaluated_callable(grad_fun.clone(), call_args, env_id) {
        Ok(o) => o.value,
        Err(EvalFlow::Error(err)) => return Err(err),
        Err(flow) => {
            *pending_flow = Some(flow);
            return Err(rt_err("non-local control transfer inside gradient"));
        }
    };
    let mut warns = Vec::new();
    let dbls = to_dbl_vec(&out, &mut warns)?;
    if dbls.len() != dim {
        return Err(rt_err(format!(
            "gradient in optim evaluated to length {}; expected {dim}",
            dbls.len()
        )));
    }
    Ok(dbls.into_iter().map(RDouble::to_f64).collect())
}

/// Extracts a named scalar `f64` option from an R `control = list(...)` [`RVal`].
///
/// # Arguments
/// * `ctrl` - Optional `control` [`RVal`].
/// * `key` - Control field name.
///
/// # Returns
/// `Some(f64)` when `key` is present and finite.
#[must_use]
fn control_f64(ctrl: Option<&RVal>, key: &str) -> Option<f64> {
    let RVal::List(lb) = ctrl? else {
        return None;
    };
    let nms = lb.attrs.names.as_ref()?;
    let elem = nms
        .iter()
        .zip(lb.elems.iter())
        .find_map(|(n, el)| (n.as_deref() == Some(key)).then_some(el))?;
    let mut warns = Vec::new();
    let d0 = to_dbl_vec(elem, &mut warns).ok()?.first().copied()?;
    (!d0.is_na_or_nan()).then(|| d0.to_f64())
}

/// Extracts `(lower, upper)` scalar `f64` endpoints from `interval` or explicit `lower` / `upper`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `interval_pos` - Positional index of `interval`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `(lower, upper)` pair.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if neither a length->=2 `interval` nor `(lower, upper)` are given.
fn extract_interval_bounds(
    args: &[(Option<String>, RVal)],
    interval_pos: usize,
    warns: &mut Vec<&'static str>,
) -> RookResult<(f64, f64)> {
    let lo_explicit =
        arg_opt(args, "lower", usize::MAX).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let hi_explicit =
        arg_opt(args, "upper", usize::MAX).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    if let (Some(lv), Some(hv)) = (lo_explicit, hi_explicit) {
        let lo = to_dbl_vec(lv, warns)?
            .first()
            .copied()
            .unwrap_or(RDouble::NAN)
            .to_f64();
        let hi = to_dbl_vec(hv, warns)?
            .first()
            .copied()
            .unwrap_or(RDouble::NAN)
            .to_f64();
        return Ok((lo, hi));
    }
    let iv = req_arg(args, "interval", interval_pos)?;
    let dbls = to_dbl_vec(iv, warns)?;
    if dbls.len() < 2 {
        return Err(rt_err("'interval' must be a vector of length 2"));
    }
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for d in dbls {
        if d.is_na_or_nan() {
            return Err(rt_err("'interval' contains missing values"));
        }
        lo = lo.min(d.to_f64());
        hi = hi.max(d.to_f64());
    }
    Ok((lo, hi))
}

impl Vm {
    /// Dispatches Phase 5.4 descriptive statistics, `fft`/signal, quadrature, spline, and `optim` builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates domain, coercion, S3 dispatch, or callback errors.
    pub fn eval_stats_numeric_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        let mut warns = Vec::new();
        let out = match name {
            "median"
            | "median.default"
            | "quantile"
            | "quantile.default"
            | "IQR"
            | "mad"
            | "fivenum"
            | "weighted.mean"
            | "weighted.mean.default"
            | "var"
            | "sd"
            | "cov"
            | "cor"
            | "cov2cor"
            | "mahalanobis" => {
                self.eval_descriptive_stat_builtin(name, args, env_id, &mut warns)?
            }
            "dist"
            | "print.dist"
            | "as.matrix"
            | "as.matrix.default"
            | "as.matrix.data.frame"
            | "as.matrix.dist" => self.eval_dist_or_as_matrix_builtin(name, &args, &mut warns)?,
            "fft" | "mvfft" | "convolve" | "filter" | "acf" | "pacf" | "ccf" | "print.acf" => {
                self.eval_signal_fft_builtin(name, &args, &mut warns)?
            }
            "uniroot"
            | "polyroot"
            | "integrate"
            | "print.integrate"
            | "approx"
            | "approxfun"
            | ".rook_approxfun_eval"
            | "spline"
            | "splinefun"
            | ".rook_splinefun_eval" => {
                self.eval_root_quad_interp_builtin(name, &args, env_id, &mut warns)?
            }
            _ => self.eval_optim_family_builtin(name, &args, env_id, &mut warns)?,
        };
        self.flush_warnings(warns, env_id)?;
        Ok(out)
    }

    /// Evaluates descriptive statistics (`median`, `quantile`, `IQR`, `mad`, `fivenum`,
    /// `weighted.mean`, `var`, `sd`, `cov`, `cor`, `cov2cor`, `mahalanobis`).
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates domain, dimension, or S3 dispatch errors.
    #[allow(clippy::too_many_lines)]
    fn eval_descriptive_stat_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        if matches!(name, "median" | "quantile" | "weighted.mean")
            && let Some((_, x0)) = args.first()
            && x0.is_object()
            && let Some((mname, mfn, rem)) = self.find_s3_op_or_group(name, None, x0, env_id)
        {
            let ctx = S3ActiveContext {
                generic: name.to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: args,
                search_env: env_id,
            };
            return self.invoke_s3_method_with_ctx(mfn, ctx);
        }

        let res = match name {
            "median" | "median.default" => {
                let xs = req_dbl_arg(&args, "x", 0, warns)?;
                let na_rm = opt_bool_arg(self, &args, "na.rm", 1, false)?;
                RVal::scalar_dbl(median_r(&xs, na_rm))
            }
            "quantile" | "quantile.default" => {
                let xs = req_dbl_arg(&args, "x", 0, warns)?;
                let probs =
                    match arg_opt(&args, "probs", 1).filter(|v| !matches!(v, RVal::MissingArg)) {
                        Some(pv) => to_dbl_vec(pv, warns)?,
                        None => make_linear_grid(0.0, 1.0, 5),
                    };
                let na_rm = opt_bool_arg(self, &args, "na.rm", 2, false)?;
                let with_names = opt_bool_arg(self, &args, "names", 3, true)?;
                let t_code = opt_dbl_arg(&args, "type", 4, 7.0, warns)?
                    .first()
                    .copied()
                    .map_or(7.0, RDouble::to_f64);
                let ti = format!("{t_code:.0}").parse::<i32>().unwrap_or(0);
                let qtype = QuantileType::from_i32(ti)?;
                let qs = quantile_r(&xs, &probs, na_rm, qtype)?;
                let names = with_names.then(|| format_quantile_names(&probs));
                RVal::Atomic(Rc::new(VecBox::new(
                    AtomicStorage::Double(qs),
                    RAttrs {
                        names,
                        ..RAttrs::default()
                    },
                )))
            }
            "IQR" => {
                let xs = req_dbl_arg(&args, "x", 0, warns)?;
                let na_rm = opt_bool_arg(self, &args, "na.rm", 1, false)?;
                let t_code = opt_dbl_arg(&args, "type", 2, 7.0, warns)?
                    .first()
                    .copied()
                    .map_or(7.0, RDouble::to_f64);
                let ti = format!("{t_code:.0}").parse::<i32>().unwrap_or(0);
                RVal::scalar_dbl(iqr_r(&xs, na_rm, QuantileType::from_i32(ti)?)?)
            }
            "mad" => {
                let xs = req_dbl_arg(&args, "x", 0, warns)?;
                let center_opt = match arg_opt(&args, "center", 1)
                    .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
                {
                    Some(cv) => {
                        let d0 = to_dbl_vec(cv, warns)?
                            .first()
                            .copied()
                            .unwrap_or(RDouble::NA);
                        if d0.is_na_or_nan() {
                            return Ok(EvalOutput::vis(RVal::scalar_dbl(RDouble::NA)));
                        }
                        Some(d0.to_f64())
                    }
                    None => None,
                };
                let constant = opt_dbl_arg(&args, "constant", 2, 1.4826, warns)?
                    .first()
                    .copied()
                    .map_or(1.4826, RDouble::to_f64);
                let na_rm = opt_bool_arg(self, &args, "na.rm", 3, false)?;
                let low = opt_bool_arg(self, &args, "low", 4, false)?;
                let high = opt_bool_arg(self, &args, "high", 5, false)?;
                RVal::scalar_dbl(mad_r(&xs, center_opt, constant, na_rm, low, high))
            }
            "fivenum" => {
                let xs = req_dbl_arg(&args, "x", 0, warns)?;
                let na_rm = opt_bool_arg(self, &args, "na.rm", 1, true)?;
                RVal::dbl_vec(fivenum_r(&xs, na_rm))
            }
            "weighted.mean" | "weighted.mean.default" => {
                let xs = req_dbl_arg(&args, "x", 0, warns)?;
                let w_opt = match arg_opt(&args, "w", 1)
                    .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
                {
                    Some(wv) => Some(to_dbl_vec(wv, warns)?),
                    None => None,
                };
                let na_rm = opt_bool_arg(self, &args, "na.rm", 2, false)?;
                RVal::scalar_dbl(weighted_mean_r(&xs, w_opt.as_deref(), na_rm)?)
            }
            "sd" => {
                let xs = req_dbl_arg(&args, "x", 0, warns)?;
                let na_rm = opt_bool_arg(self, &args, "na.rm", 1, false)?;
                RVal::scalar_dbl(sd_1d(&xs, na_rm))
            }
            "cov2cor" => {
                let v_raw = req_arg(&args, "V", 0)?;
                let mat = rval_to_dense(v_raw, warns)?;
                let cor = cov2cor_matrix(&mat)?;
                let dn = v_raw.attrs().and_then(|a| a.dimnames.clone());
                dense_to_rval(&cor, dn)
            }
            "mahalanobis" => self.eval_mahalanobis_call(&args, warns)?,
            _ => self.eval_var_cov_cor_call(name, &args, warns)?,
        };
        Ok(EvalOutput::vis(res))
    }

    /// Evaluates `var`, `cov`, and `cor` across 1-D vectors, 2-D matrices, and `data.frame`s.
    ///
    /// # Arguments
    /// * `name` - `"var"`, `"cov"`, or `"cor"`.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// Scalar `double` or 2-D covariance/correlation matrix [`RVal`].
    ///
    /// # Errors
    /// Propagates conformability or `NaUsePolicy` errors.
    fn eval_var_cov_cor_call(
        &self,
        name: &str,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult<RVal> {
        let x_val = req_arg(args, "x", 0)?;
        let y_opt = arg_opt(args, "y", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
        let is_cor = name == "cor";

        let xt = extract_numeric_table(x_val, warns)?;
        if name == "var" && y_opt.is_none() && !xt.was_2d {
            let na_rm = opt_bool_arg(self, args, "na.rm", 2, false)?;
            return Ok(RVal::scalar_dbl(var_1d(&xt.data, na_rm)));
        }

        let (policy_pos, method_pos) = if name == "var" { (3, 4) } else { (2, 3) };
        let na_rm_var = if name == "var" {
            opt_bool_arg(self, args, "na.rm", 2, false)?
        } else {
            false
        };
        let def_use = if na_rm_var {
            "na.or.complete"
        } else {
            "everything"
        };
        let use_str = opt_str_arg_or(args, "use", policy_pos, def_use)?;
        let method_str = if name == "var" {
            "pearson".to_owned()
        } else {
            opt_str_arg_or(args, "method", method_pos, "pearson")?
        };
        let na_policy = NaUsePolicy::from_r_str(&use_str)?;
        let method = CorMethod::from_r_str(&method_str)?;

        if let Some(yv) = y_opt {
            let yt = extract_numeric_table(yv, warns)?;
            if xt.nrows != yt.nrows {
                return Err(rt_err("incompatible dimensions").into());
            }
            let (px, py, data) = cov_or_cor_matrix(
                &xt.data,
                xt.nrows,
                xt.ncols,
                Some((&yt.data, yt.ncols)),
                na_policy,
                method,
                is_cor,
            )?;
            if !xt.was_2d && !yt.was_2d {
                return Ok(RVal::scalar_dbl(
                    data.first().copied().unwrap_or(RDouble::NA),
                ));
            }
            let dn = if xt.colnames.is_some() || yt.colnames.is_some() {
                Some(vec![xt.colnames, yt.colnames])
            } else {
                None
            };
            return Ok(RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Double(data),
                RAttrs {
                    dim: Some(vec![px, py]),
                    dimnames: dn,
                    ..RAttrs::default()
                },
            ))));
        }
        if !xt.was_2d {
            return Err(rt_err("supply both 'x' and 'y' or a matrix-like 'x'").into());
        }
        let (px, py, data) = cov_or_cor_matrix(
            &xt.data, xt.nrows, xt.ncols, None, na_policy, method, is_cor,
        )?;
        let dn = xt.colnames.map(|c| vec![Some(c.clone()), Some(c)]);
        Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Double(data),
            RAttrs {
                dim: Some(vec![px, py]),
                dimnames: dn,
                ..RAttrs::default()
            },
        ))))
    }

    /// Evaluates `mahalanobis(x, center, cov, inverted = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// Squared Mahalanobis distance vector [`RVal`].
    ///
    /// # Errors
    /// Propagates dimension mismatch or singular covariance errors.
    fn eval_mahalanobis_call(
        &self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult<RVal> {
        let x_val = req_arg(args, "x", 0)?;
        let center_val = req_arg(args, "center", 1)?;
        let cov_val = req_arg(args, "cov", 2)?;
        let inverted = opt_bool_arg(self, args, "inverted", 3, false)?;
        let cov_mat = rval_to_dense(cov_val, warns)?;
        let p = cov_mat.cols;
        let center: Vec<f64> = if center_val.typeof_str() == "logical"
            && center_val.r_len_u64() == 1
            && !self.eval_scalar_cond(center_val)?
        {
            vec![0.0; p]
        } else {
            to_dbl_vec(center_val, warns)?
                .into_iter()
                .map(RDouble::to_f64)
                .collect()
        };
        let xt = extract_numeric_table(x_val, warns)?;
        let was_2d = xt.was_2d;
        let rownames = xt.rownames.clone();
        let x_mat = if !was_2d && xt.nrows == p {
            dense_with_data(1, p, xt.data.into_iter().map(RDouble::to_f64).collect())
        } else {
            xt.into_dense_matrix()
        };
        let sq = mahalanobis_sq(&x_mat, &center, &cov_mat, inverted)?;
        let out_dbls = sq.into_iter().map(RDouble::from_f64).collect();
        let names = was_2d.then_some(rownames).flatten();
        Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Double(out_dbls),
            RAttrs {
                names,
                ..RAttrs::default()
            },
        ))))
    }

    /// Evaluates `dist`, `print.dist`, and `as.matrix` (`as.matrix.default`, `as.matrix.data.frame`, `as.matrix.dist`).
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates metric or coercion errors.
    fn eval_dist_or_as_matrix_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        match name {
            "dist" => {
                let x_val = req_arg(args, "x", 0)?;
                let method_str = opt_str_arg_or(args, "method", 1, "euclidean")?;
                let diag = opt_bool_arg(self, args, "diag", 2, false)?;
                let upper = opt_bool_arg(self, args, "upper", 3, false)?;
                let p_pow = opt_dbl_arg(args, "p", 4, 2.0, warns)?
                    .first()
                    .copied()
                    .map_or(2.0, RDouble::to_f64);
                let metric = DistMetric::from_r_str(&method_str, p_pow)?;
                let xt = extract_numeric_table(x_val, warns)?;
                let tri = dist_lower_triangle(&xt.data, xt.nrows, xt.ncols, metric);
                let mut custom = BTreeMap::new();
                custom.insert(
                    "Size".to_owned(),
                    RVal::scalar_int(RInteger::from_raw_abi(i32::try_from(xt.nrows).unwrap_or(0))),
                );
                if let Some(lbls) = xt.rownames {
                    custom.insert("Labels".to_owned(), RVal::chr_vec(lbls));
                }
                custom.insert("Diag".to_owned(), RVal::scalar_bool(diag));
                custom.insert("Upper".to_owned(), RVal::scalar_bool(upper));
                custom.insert("method".to_owned(), RVal::scalar_str(method_str));
                Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
                    AtomicStorage::Double(tri),
                    RAttrs {
                        class: Some(vec!["dist".to_owned()]),
                        custom,
                        ..RAttrs::default()
                    },
                )))))
            }
            "print.dist" => {
                let d_val = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let full_mat = Self::expand_dist_to_matrix(&d_val)?;
                let rendered = format_rval_for_print(&full_mat);
                self.emit_stdout_str(&format!("{rendered}\n"));
                Ok(EvalOutput::invis(d_val))
            }
            "as.matrix.dist" => {
                let d_val = req_arg(args, "x", 0)?;
                Ok(EvalOutput::vis(Self::expand_dist_to_matrix(d_val)?))
            }
            _ => {
                let x = req_arg(args, "x", 0)?;
                Self::eval_as_matrix_core(x, warns)
            }
        }
    }

    /// Converts a vector, 2-D matrix, or `data.frame` into a 2-D matrix [`EvalOutput`].
    ///
    /// # Arguments
    /// * `x` - Input [`RVal`].
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// 2-D matrix [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates coercion errors.
    fn eval_as_matrix_core(x: &RVal, warns: &mut Vec<&'static str>) -> FlowResult {
        if crate::linalg_sparse_builtins::is_sparse_s4(x) {
            return Ok(EvalOutput::vis(
                crate::linalg_sparse_builtins::sparse_as_matrix(x)?,
            ));
        }
        if !is_data_frame(x)
            && x.attrs()
                .and_then(|a| a.dim.as_ref())
                .is_some_and(|d| d.len() == 2)
        {
            let mut out = x.clone();
            let mut dummy = 0_u64;
            let _ = out.attrs_mut(&mut dummy).map(|a| a.class = None);
            return Ok(EvalOutput::vis(out));
        }
        if let Some(lb) = as_data_frame_list(x) {
            let any_chr = lb.elems.iter().any(|c| c.typeof_str() == "character");
            let (nr, nc) = data_frame_dims(x).unwrap_or((0, 0));
            let cn = lb.attrs.names.clone();
            let dn = cn.map(|c| vec![None, Some(c)]);
            if any_chr {
                let mut chrs = Vec::with_capacity(nr.saturating_mul(nc));
                for col in &lb.elems {
                    chrs.extend(to_chr_vec(col)?.into_iter().take(nr));
                }
                return Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
                    AtomicStorage::Character(chrs),
                    RAttrs {
                        dim: Some(vec![nr, nc]),
                        dimnames: dn,
                        ..RAttrs::default()
                    },
                )))));
            }
        }
        let xt = extract_numeric_table(x, warns)?;
        let dn = if xt.rownames.is_some() || xt.colnames.is_some() {
            Some(vec![xt.rownames, xt.colnames])
        } else {
            None
        };
        Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Double(xt.data),
            RAttrs {
                dim: Some(vec![xt.nrows, xt.ncols]),
                dimnames: dn,
                ..RAttrs::default()
            },
        )))))
    }

    /// Expands an S3 `"dist"` lower-triangle vector into a full `Size x Size` symmetric `double` matrix.
    ///
    /// # Arguments
    /// * `d_val` - S3 `"dist"` [`RVal`].
    ///
    /// # Returns
    /// Symmetric 2-D `double` matrix [`RVal`].
    ///
    /// # Errors
    /// Propagates missing `"Size"` attribute or coercion errors.
    fn expand_dist_to_matrix(d_val: &RVal) -> RookResult<RVal> {
        let mut warns = Vec::new();
        let tri = to_dbl_vec(d_val, &mut warns)?;
        let size_val = d_val
            .attrs()
            .and_then(|a| a.custom.get("Size"))
            .ok_or_else(|| rt_err("invalid 'dist' object: missing 'Size' attribute"))?;
        let n_i = to_int_vec(size_val, &mut warns)?
            .first()
            .and_then(|ri| ri.to_finite_i32())
            .unwrap_or(0);
        let n = usize::try_from(n_i).unwrap_or(0);
        let mut mat = vec![RDouble::ZERO; n.saturating_mul(n)];
        let mut cursor = 0_usize;
        for col in 0..n {
            for row in col.saturating_add(1)..n {
                let d = tri.get(cursor).copied().unwrap_or(RDouble::NA);
                cursor = cursor.saturating_add(1);
                let idx1 = col.saturating_mul(n).saturating_add(row);
                let idx2 = row.saturating_mul(n).saturating_add(col);
                let _ = mat.get_mut(idx1).map(|s| core::mem::replace(s, d));
                let _ = mat.get_mut(idx2).map(|s| core::mem::replace(s, d));
            }
        }
        let labels = d_val
            .attrs()
            .and_then(|a| a.custom.get("Labels"))
            .and_then(|lv| to_chr_vec(lv).ok());
        let dn = labels.map(|l| {
            let clean: Vec<Option<String>> = l;
            vec![Some(clean.clone()), Some(clean)]
        });
        Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Double(mat),
            RAttrs {
                dim: Some(vec![n, n]),
                dimnames: dn,
                ..RAttrs::default()
            },
        ))))
    }

    /// Evaluates `fft`, `mvfft`, `convolve`, `filter`, `acf`, `pacf`, `ccf`, and `print.acf`.
    ///
    /// # Arguments
    /// * `name` - Signal/FFT builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates length, domain, or coercion errors.
    #[allow(clippy::too_many_lines)]
    fn eval_signal_fft_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let res = match name {
            "fft" => {
                let z_raw = req_arg(args, "z", 0)?;
                let zs = to_cplx_vec(z_raw, warns)?;
                let inverse = opt_bool_arg(self, args, "inverse", 1, false)?;
                let out = if zs.is_empty() {
                    Vec::new()
                } else {
                    fft_1d(&zs, inverse)?
                };
                let dim = z_raw.attrs().and_then(|a| a.dim.clone());
                RVal::Atomic(Rc::new(VecBox::new(
                    AtomicStorage::Complex(out),
                    RAttrs {
                        dim,
                        ..RAttrs::default()
                    },
                )))
            }
            "mvfft" => {
                let z_raw = req_arg(args, "z", 0)?;
                let zs = to_cplx_vec(z_raw, warns)?;
                let inverse = opt_bool_arg(self, args, "inverse", 1, false)?;
                let (nr, nc) = if let Some(dims) = z_raw.attrs().and_then(|a| a.dim.as_ref()) {
                    if dims.len() != 2 {
                        return Err(rt_err("'mvfft' requires a matrix or vector").into());
                    }
                    (
                        dims.first().copied().unwrap_or(0),
                        dims.get(1).copied().unwrap_or(0),
                    )
                } else {
                    (zs.len(), 1)
                };
                let out = mvfft_cols(&zs, nr, nc, inverse)?;
                RVal::Atomic(Rc::new(VecBox::new(
                    AtomicStorage::Complex(out),
                    RAttrs {
                        dim: Some(vec![nr, nc]),
                        ..RAttrs::default()
                    },
                )))
            }
            "convolve" => {
                let xs: Vec<f64> = req_dbl_arg(args, "x", 0, warns)?
                    .into_iter()
                    .map(RDouble::to_f64)
                    .collect();
                let ys: Vec<f64> = req_dbl_arg(args, "y", 1, warns)?
                    .into_iter()
                    .map(RDouble::to_f64)
                    .collect();
                let conj = opt_bool_arg(self, args, "conj", 2, true)?;
                let t_str = opt_str_arg_or(args, "type", 3, "circular")?;
                let ctype = ConvolveType::from_r_str(&t_str)?;
                let out = convolve_1d(&xs, &ys, conj, ctype)?;
                RVal::dbl_vec(out.into_iter().map(RDouble::from_f64).collect())
            }
            "filter" => {
                let x_raw = req_arg(args, "x", 0)?;
                let filt: Vec<f64> = req_dbl_arg(args, "filter", 1, warns)?
                    .into_iter()
                    .map(RDouble::to_f64)
                    .collect();
                let m_str = opt_str_arg_or(args, "method", 2, "convolution")?;
                let method = match m_str.as_str() {
                    "convolution" => FilterMethod::Convolution,
                    "recursive" => FilterMethod::Recursive,
                    other => return Err(rt_err(format!("invalid filter method '{other}'")).into()),
                };
                let sides = opt_dbl_arg(args, "sides", 3, 2.0, warns)?
                    .first()
                    .copied()
                    .map_or(2.0, RDouble::to_f64);
                let two_sided = (sides - 2.0).abs() <= 1e-9;
                let circular = opt_bool_arg(self, args, "circular", 4, false)?;
                let init_opt: Option<Vec<f64>> = match arg_opt(args, "init", 5)
                    .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
                {
                    Some(iv) => Some(
                        to_dbl_vec(iv, warns)?
                            .into_iter()
                            .map(RDouble::to_f64)
                            .collect(),
                    ),
                    None => None,
                };
                let xt = extract_numeric_table(x_raw, warns)?;
                let mut out_cols = Vec::with_capacity(xt.nrows.saturating_mul(xt.ncols));
                for c in 0..xt.ncols {
                    let slice = xt
                        .data
                        .get(
                            c.saturating_mul(xt.nrows)
                                ..c.saturating_add(1).saturating_mul(xt.nrows),
                        )
                        .unwrap_or_default();
                    let col_res = time_series_filter(
                        slice,
                        &filt,
                        method,
                        two_sided,
                        circular,
                        init_opt.as_deref(),
                    )?;
                    out_cols.extend(col_res);
                }
                if xt.was_2d {
                    RVal::Atomic(Rc::new(VecBox::new(
                        AtomicStorage::Double(out_cols),
                        RAttrs {
                            dim: Some(vec![xt.nrows, xt.ncols]),
                            dimnames: xt.colnames.map(|c| vec![None, Some(c)]),
                            ..RAttrs::default()
                        },
                    )))
                } else {
                    RVal::dbl_vec(out_cols)
                }
            }
            "acf" | "pacf" | "ccf" => {
                let xs: Vec<f64> = req_dbl_arg(args, "x", 0, warns)?
                    .into_iter()
                    .map(RDouble::to_f64)
                    .collect();
                let lag_pos = if name == "ccf" { 2 } else { 1 };
                let lag_opt = match arg_opt(args, "lag.max", lag_pos)
                    .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
                {
                    Some(lv) => {
                        let li = to_int_vec(lv, warns)?
                            .first()
                            .and_then(|ri| ri.to_finite_i32())
                            .ok_or_else(|| rt_err("invalid 'lag.max'"))?;
                        Some(usize::try_from(li).map_err(|_| rt_err("invalid 'lag.max'"))?)
                    }
                    None => None,
                };
                let (lags, vals, type_label) = if name == "ccf" {
                    let ys: Vec<f64> = req_dbl_arg(args, "y", 1, warns)?
                        .into_iter()
                        .map(RDouble::to_f64)
                        .collect();
                    let t_str = opt_str_arg_or(args, "type", 3, "correlation")?;
                    let is_cor = match t_str.as_str() {
                        "correlation" => true,
                        "covariance" => false,
                        other => return Err(rt_err(format!("invalid ccf type '{other}'")).into()),
                    };
                    let (l, v) = ccf_1d(&xs, &ys, lag_opt, is_cor)?;
                    (l, v, t_str)
                } else {
                    let (acf_ty, label) = if name == "pacf" {
                        (AcfType::Partial, "partial".to_owned())
                    } else {
                        let t_str = opt_str_arg_or(args, "type", 2, "correlation")?;
                        let ty = match t_str.as_str() {
                            "correlation" => AcfType::Correlation,
                            "covariance" => AcfType::Covariance,
                            "partial" => AcfType::Partial,
                            other => {
                                return Err(rt_err(format!("invalid acf type '{other}'")).into());
                            }
                        };
                        (ty, t_str)
                    };
                    let demean = opt_bool_arg(self, args, "demean", 5, true)?;
                    let (l, v) = acf_1d(&xs, lag_opt, acf_ty, demean)?;
                    (l, v, label)
                };
                let nl = vals.len();
                let acf_arr = RVal::Atomic(Rc::new(VecBox::new(
                    AtomicStorage::Double(vals.into_iter().map(RDouble::from_f64).collect()),
                    RAttrs {
                        dim: Some(vec![nl, 1, 1]),
                        ..RAttrs::default()
                    },
                )));
                let lag_arr = RVal::Atomic(Rc::new(VecBox::new(
                    AtomicStorage::Double(lags.into_iter().map(RDouble::from_f64).collect()),
                    RAttrs {
                        dim: Some(vec![nl, 1, 1]),
                        ..RAttrs::default()
                    },
                )));
                let n_used =
                    RVal::scalar_int(RInteger::from_raw_abi(i32::try_from(xs.len()).unwrap_or(0)));
                RVal::List(Rc::new(ListBox {
                    elems: vec![acf_arr, RVal::scalar_str(type_label), n_used, lag_arr],
                    is_pairlist: false,
                    is_expr_vec: false,
                    attrs: RAttrs {
                        names: Some(vec![
                            Some("acf".to_owned()),
                            Some("type".to_owned()),
                            Some("n.used".to_owned()),
                            Some("lag".to_owned()),
                        ]),
                        class: Some(vec!["acf".to_owned()]),
                        ..RAttrs::default()
                    },
                }))
            }
            _ => {
                // "print.acf"
                let obj = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let text = format_rval_for_print(&obj);
                self.emit_stdout_str(&format!("{text}\n"));
                return Ok(EvalOutput::invis(obj));
            }
        };
        Ok(EvalOutput::vis(res))
    }

    /// Evaluates `uniroot`, `polyroot`, `integrate`, `approx`, `approxfun`, `spline`, and `splinefun`.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates convergence, domain, or callback errors.
    #[allow(clippy::too_many_lines)]
    fn eval_root_quad_interp_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        match name {
            "polyroot" => {
                let z_raw = req_arg(args, "z", 0)?;
                let coeffs = to_cplx_vec(z_raw, warns)?;
                let roots = polyroot_aberth(&coeffs)?;
                Ok(EvalOutput::vis(RVal::cplx_vec(roots)))
            }
            "uniroot" => {
                let f_raw = req_arg(args, "f", 0)?.clone();
                let fun = self.resolve_fun_arg(f_raw, env_id)?;
                let (lo, hi) = extract_interval_bounds(args, 1, warns)?;
                let tol = opt_dbl_arg(args, "tol", usize::MAX, 1.220_703_125e-4, warns)?
                    .first()
                    .copied()
                    .map_or(1e-4, RDouble::to_f64);
                let maxit_f = opt_dbl_arg(args, "maxiter", usize::MAX, 1000.0, warns)?
                    .first()
                    .copied()
                    .map_or(1000.0, RDouble::to_f64);
                let maxiter = format!("{maxit_f:.0}").parse::<u32>().unwrap_or(1000);
                let ext_str = opt_str_arg_or(args, "extendInt", usize::MAX, "no")?;
                let ext = ExtendInt::from_r_str(&ext_str)?;
                let extra: Vec<(Option<String>, RVal)> = args
                    .iter()
                    .enumerate()
                    .filter(|(idx, (tag, _))| match tag.as_deref() {
                        Some(
                            "f" | "interval" | "lower" | "upper" | "f.lower" | "f.upper"
                            | "extendInt" | "check.conv" | "tol" | "maxiter" | "trace",
                        ) => false,
                        None => *idx >= 2,
                        Some(_) => true,
                    })
                    .map(|(_, pair)| pair.clone())
                    .collect();
                let mut pending: Option<EvalFlow> = None;
                let res = uniroot_brent(
                    &mut |x| {
                        invoke_scalar_r_obj(
                            self,
                            &fun,
                            RVal::scalar_dbl(RDouble::from_f64(x)),
                            &extra,
                            env_id,
                            &mut pending,
                        )
                    },
                    lo,
                    hi,
                    tol,
                    maxiter,
                    ext,
                );
                if let Some(flow) = pending {
                    return Err(flow);
                }
                let u = res?;
                Ok(EvalOutput::vis(RVal::list_with_names(
                    vec![
                        RVal::scalar_dbl(RDouble::from_f64(u.root)),
                        RVal::scalar_dbl(RDouble::from_f64(u.f_root)),
                        RVal::scalar_int(RInteger::from_raw_abi(
                            i32::try_from(u.iter).unwrap_or(i32::MAX),
                        )),
                        RVal::scalar_int(RInteger::NA),
                        RVal::scalar_dbl(RDouble::from_f64(u.estim_prec)),
                    ],
                    Some(vec![
                        Some("root".to_owned()),
                        Some("f.root".to_owned()),
                        Some("iter".to_owned()),
                        Some("init.it".to_owned()),
                        Some("estim.prec".to_owned()),
                    ]),
                )))
            }
            "integrate" => {
                let f_raw = req_arg(args, "f", 0)?.clone();
                let fun = self.resolve_fun_arg(f_raw, env_id)?;
                let lo = req_dbl_arg(args, "lower", 1, warns)?
                    .first()
                    .copied()
                    .unwrap_or(RDouble::NAN)
                    .to_f64();
                let hi = req_dbl_arg(args, "upper", 2, warns)?
                    .first()
                    .copied()
                    .unwrap_or(RDouble::NAN)
                    .to_f64();
                let subdiv_f = opt_dbl_arg(args, "subdivisions", usize::MAX, 100.0, warns)?
                    .first()
                    .copied()
                    .map_or(100.0, RDouble::to_f64);
                let subdiv = format!("{subdiv_f:.0}").parse::<usize>().unwrap_or(100);
                let rel_tol = opt_dbl_arg(args, "rel.tol", usize::MAX, 1.220_703_125e-4, warns)?
                    .first()
                    .copied()
                    .map_or(1.22e-4, RDouble::to_f64);
                let abs_tol = opt_dbl_arg(args, "abs.tol", usize::MAX, rel_tol, warns)?
                    .first()
                    .copied()
                    .map_or(rel_tol, RDouble::to_f64);
                let extra: Vec<(Option<String>, RVal)> = args
                    .iter()
                    .enumerate()
                    .filter(|(idx, (tag, _))| match tag.as_deref() {
                        Some(
                            "f" | "lower" | "upper" | "subdivisions" | "rel.tol" | "abs.tol"
                            | "stop.on.error" | "keep.xy" | "aux",
                        ) => false,
                        None => *idx >= 3,
                        Some(_) => true,
                    })
                    .map(|(_, pair)| pair.clone())
                    .collect();
                let mut pending: Option<EvalFlow> = None;
                let res = integrate_gk15(
                    &mut |x| {
                        invoke_scalar_r_obj(
                            self,
                            &fun,
                            RVal::scalar_dbl(RDouble::from_f64(x)),
                            &extra,
                            env_id,
                            &mut pending,
                        )
                    },
                    lo,
                    hi,
                    subdiv,
                    rel_tol,
                    abs_tol,
                );
                if let Some(flow) = pending {
                    return Err(flow);
                }
                let q = res?;
                Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
                    elems: vec![
                        RVal::scalar_dbl(RDouble::from_f64(q.value)),
                        RVal::scalar_dbl(RDouble::from_f64(q.abs_error)),
                        RVal::scalar_int(RInteger::from_raw_abi(
                            i32::try_from(q.subdivisions).unwrap_or(i32::MAX),
                        )),
                        RVal::scalar_str("OK"),
                        RVal::Null,
                    ],
                    is_pairlist: false,
                    is_expr_vec: false,
                    attrs: RAttrs {
                        names: Some(vec![
                            Some("value".to_owned()),
                            Some("abs.error".to_owned()),
                            Some("subdivisions".to_owned()),
                            Some("message".to_owned()),
                            Some("call".to_owned()),
                        ]),
                        class: Some(vec!["integrate".to_owned()]),
                        ..RAttrs::default()
                    },
                }))))
            }
            "print.integrate" => {
                let obj = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                if let RVal::List(lb) = &obj
                    && let (Some(v), Some(e)) = (lb.elems.first(), lb.elems.get(1))
                {
                    let vf = to_dbl_vec(v, warns)
                        .ok()
                        .and_then(|d| d.first().copied())
                        .map_or(0.0, RDouble::to_f64);
                    let ef = to_dbl_vec(e, warns)
                        .ok()
                        .and_then(|d| d.first().copied())
                        .map_or(0.0, RDouble::to_f64);
                    let _ = writeln!(self.stdout, "{vf} with absolute error < {ef:.2e}");
                }
                Ok(EvalOutput::invis(obj))
            }
            "approx" | "approxfun" => self.eval_approx_call(name == "approxfun", args, warns),
            ".rook_approxfun_eval" => {
                let id_i = to_int_vec(args.first().map_or(&RVal::Null, |(_, v)| v), warns)?
                    .first()
                    .and_then(|ri| ri.to_finite_i32())
                    .unwrap_or(0);
                let idx = usize::try_from(id_i).unwrap_or(usize::MAX);
                let model = self
                    .approxfun_models
                    .get(idx)
                    .ok_or_else(|| rt_err("invalid approxfun handle"))?
                    .clone();
                let xout = to_dbl_vec(args.get(1).map_or(&RVal::Null, |(_, v)| v), warns)?;
                Ok(EvalOutput::vis(RVal::dbl_vec(model.eval_slice(&xout))))
            }
            "spline" | "splinefun" => self.eval_spline_call(name == "splinefun", args, warns),
            _ => {
                // ".rook_splinefun_eval"
                let id_i = to_int_vec(args.first().map_or(&RVal::Null, |(_, v)| v), warns)?
                    .first()
                    .and_then(|ri| ri.to_finite_i32())
                    .unwrap_or(0);
                let idx = usize::try_from(id_i).unwrap_or(usize::MAX);
                let model = self
                    .splinefun_models
                    .get(idx)
                    .ok_or_else(|| rt_err("invalid splinefun handle"))?
                    .clone();
                let xout = to_dbl_vec(args.get(1).map_or(&RVal::Null, |(_, v)| v), warns)?;
                let zero_int = RVal::scalar_int(RInteger::ZERO);
                let deriv_arg = args.get(2).map_or(&zero_int, |(_, v)| v);
                let deriv_i = to_int_vec(deriv_arg, warns)?
                    .first()
                    .and_then(|ri| ri.to_finite_i32())
                    .unwrap_or(0);
                if !(0..=3).contains(&deriv_i) {
                    return Err(rt_err("'deriv' must be between 0 and 3").into());
                }
                let deriv = usize::try_from(deriv_i).unwrap_or(0);
                Ok(EvalOutput::vis(RVal::dbl_vec(
                    model.eval_slice(&xout, deriv),
                )))
            }
        }
    }

    /// Evaluates `approx` (`as_fun = false`) and `approxfun` (`as_fun = true`).
    ///
    /// # Arguments
    /// * `as_fun` - `true` to return a callable closure, `false` to return `list(x, y)`.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// `list(x, y)` or [`RVal::Closure`].
    ///
    /// # Errors
    /// Propagates knot or option validation errors.
    fn eval_approx_call(
        &mut self,
        as_fun: bool,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let (xs, ys) = extract_xy_coords(args, warns)?;
        let m_pos = if as_fun { 2 } else { 3 };
        let m_str = opt_str_arg_or(args, "method", m_pos, "linear")?;
        let method = match m_str.as_str() {
            "linear" => ApproxMethod::Linear,
            "constant" => ApproxMethod::Constant,
            other => return Err(rt_err(format!("unknown approx method '{other}'")).into()),
        };
        let rule_pos = if as_fun { 5 } else { 7 };
        let rules = match arg_opt(args, "rule", rule_pos)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            Some(rv) => to_int_vec(rv, warns)?,
            None => vec![RInteger::ONE],
        };
        let r_left =
            parse_approx_rule(rules.first().and_then(|ri| ri.to_finite_i32()).unwrap_or(0))?;
        let r_right = parse_approx_rule(
            rules
                .get(1)
                .or_else(|| rules.first())
                .and_then(|ri| ri.to_finite_i32())
                .unwrap_or(0),
        )?;
        let f_pos = if as_fun { 6 } else { 8 };
        let f_w = opt_dbl_arg(args, "f", f_pos, 0.0, warns)?
            .first()
            .copied()
            .unwrap_or(RDouble::ZERO)
            .to_f64();
        let model = ApproxInterpolant::fit(&xs, &ys, method, r_left, r_right, f_w)?;
        if as_fun {
            let mid = i32::try_from(self.approxfun_models.len()).unwrap_or(0);
            self.approxfun_models.push(model);
            let cid = self.next_id;
            self.next_id = self.next_id.saturating_add(1);
            let params = vec![FormalSpec {
                name: "v".to_owned(),
                default_expr: None,
                is_dots: false,
            }];
            let body = RVal::make_call(
                RVal::Symbol(".rook_approxfun_eval".to_owned()),
                vec![
                    (None, RVal::scalar_int(RInteger::from_raw_abi(mid))),
                    (None, RVal::Symbol("v".to_owned())),
                ],
            );
            return Ok(EvalOutput::vis(RVal::Closure(Rc::new(ClosureVal::new(
                cid,
                params,
                body,
                Self::BASE_ENV,
                self.base_guard_epoch,
            )))));
        }
        let xout = if let Some(xv) =
            arg_opt(args, "xout", 2).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            to_dbl_vec(xv, warns)?
        } else {
            let n_f = opt_dbl_arg(args, "n", 4, 50.0, warns)?
                .first()
                .copied()
                .map_or(50.0, RDouble::to_f64);
            let n_pts = format!("{n_f:.0}").parse::<usize>().unwrap_or(50);
            let lo = model.knots_x.first().copied().unwrap_or(0.0);
            let hi = model.knots_x.last().copied().unwrap_or(0.0);
            make_linear_grid(lo, hi, n_pts)
        };
        let yout = model.eval_slice(&xout);
        Ok(EvalOutput::vis(RVal::list_with_names(
            vec![RVal::dbl_vec(xout), RVal::dbl_vec(yout)],
            Some(vec![Some("x".to_owned()), Some("y".to_owned())]),
        )))
    }

    /// Evaluates `spline` (`as_fun = false`) and `splinefun` (`as_fun = true`).
    ///
    /// # Arguments
    /// * `as_fun` - `true` to return `function(x, deriv = 0L)`, `false` to return `list(x, y)`.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// `list(x, y)` or [`RVal::Closure`].
    ///
    /// # Errors
    /// Propagates spline fitting errors.
    fn eval_spline_call(
        &mut self,
        as_fun: bool,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let (xs, ys) = extract_xy_coords(args, warns)?;
        let m_pos = if as_fun { 2 } else { 3 };
        let m_str = opt_str_arg_or(args, "method", m_pos, "fmm")?;
        let method = SplineMethod::from_r_str(&m_str)?;
        let model = CubicSplineModel::fit(&xs, &ys, method)?;
        if as_fun {
            let mid = i32::try_from(self.splinefun_models.len()).unwrap_or(0);
            self.splinefun_models.push(model);
            let cid = self.next_id;
            self.next_id = self.next_id.saturating_add(1);
            let params = vec![
                FormalSpec {
                    name: "x".to_owned(),
                    default_expr: None,
                    is_dots: false,
                },
                FormalSpec {
                    name: "deriv".to_owned(),
                    default_expr: Some(RVal::scalar_int(RInteger::ZERO)),
                    is_dots: false,
                },
            ];
            let body = RVal::make_call(
                RVal::Symbol(".rook_splinefun_eval".to_owned()),
                vec![
                    (None, RVal::scalar_int(RInteger::from_raw_abi(mid))),
                    (None, RVal::Symbol("x".to_owned())),
                    (None, RVal::Symbol("deriv".to_owned())),
                ],
            );
            return Ok(EvalOutput::vis(RVal::Closure(Rc::new(ClosureVal::new(
                cid,
                params,
                body,
                Self::BASE_ENV,
                self.base_guard_epoch,
            )))));
        }
        let xout = if let Some(xv) =
            arg_opt(args, "xout", 6).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            to_dbl_vec(xv, warns)?
        } else {
            let def_n = f64::from(u32::try_from(xs.len().saturating_mul(3)).unwrap_or(3));
            let n_f = opt_dbl_arg(args, "n", 2, def_n, warns)?
                .first()
                .copied()
                .map_or(def_n, RDouble::to_f64);
            let n_pts = format!("{n_f:.0}").parse::<usize>().unwrap_or(10);
            let lo_def = model.knots_x.first().copied().unwrap_or(0.0);
            let hi_def = model.knots_x.last().copied().unwrap_or(0.0);
            let xmin = opt_dbl_arg(args, "xmin", 4, lo_def, warns)?
                .first()
                .copied()
                .map_or(lo_def, RDouble::to_f64);
            let xmax = opt_dbl_arg(args, "xmax", 5, hi_def, warns)?
                .first()
                .copied()
                .map_or(hi_def, RDouble::to_f64);
            make_linear_grid(xmin, xmax, n_pts)
        };
        let yout = model.eval_slice(&xout, 0);
        Ok(EvalOutput::vis(RVal::list_with_names(
            vec![RVal::dbl_vec(xout), RVal::dbl_vec(yout)],
            Some(vec![Some("x".to_owned()), Some("y".to_owned())]),
        )))
    }

    /// Evaluates `optimize` / `optimise`, `optim`, `nlminb`, and `nlm`.
    ///
    /// # Arguments
    /// * `name` - Optimizer builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// Named optimizer result list [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates objective/gradient callback or domain errors.
    fn eval_optim_family_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        match name {
            "optimize" | "optimise" => {
                let f_raw = req_arg(args, "f", 0)?.clone();
                let fun = self.resolve_fun_arg(f_raw, env_id)?;
                let (lo, hi) = extract_interval_bounds(args, 1, warns)?;
                let maximum = opt_bool_arg(self, args, "maximum", usize::MAX, false)?;
                let tol = opt_dbl_arg(args, "tol", usize::MAX, 1.220_703_125e-4, warns)?
                    .first()
                    .copied()
                    .map_or(1.22e-4, RDouble::to_f64);
                let extra: Vec<(Option<String>, RVal)> = args
                    .iter()
                    .enumerate()
                    .filter(|(idx, (tag, _))| match tag.as_deref() {
                        Some("f" | "interval" | "lower" | "upper" | "maximum" | "tol") => false,
                        None => *idx >= 2,
                        Some(_) => true,
                    })
                    .map(|(_, pair)| pair.clone())
                    .collect();
                let mut pending: Option<EvalFlow> = None;
                let res = optimize_1d_brent(
                    &mut |x| {
                        invoke_scalar_r_obj(
                            self,
                            &fun,
                            RVal::scalar_dbl(RDouble::from_f64(x)),
                            &extra,
                            env_id,
                            &mut pending,
                        )
                    },
                    lo,
                    hi,
                    maximum,
                    tol,
                );
                if let Some(flow) = pending {
                    return Err(flow);
                }
                let opt = res?;
                let loc_key = if maximum { "maximum" } else { "minimum" };
                Ok(EvalOutput::vis(RVal::list_with_names(
                    vec![
                        RVal::scalar_dbl(RDouble::from_f64(opt.location)),
                        RVal::scalar_dbl(RDouble::from_f64(opt.objective)),
                    ],
                    Some(vec![Some(loc_key.to_owned()), Some("objective".to_owned())]),
                )))
            }
            "optim" => self.eval_optim_multivariate_call(args, env_id, warns),
            "nlminb" => self.eval_nlminb_call(args, env_id, warns),
            _ => self.eval_nlm_call(args, env_id, warns),
        }
    }

    /// Evaluates `optim(par, fn, gr = NULL, ..., method, lower, upper, control, hessian)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// Named `optim` list [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates method, bound, or callback errors.
    #[allow(clippy::too_many_lines)]
    fn eval_optim_multivariate_call(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let par_raw = req_arg(args, "par", 0)?;
        let par_names = par_raw.attrs().and_then(|a| a.names.clone());
        let init_par: Vec<f64> = to_dbl_vec(par_raw, warns)?
            .into_iter()
            .map(RDouble::to_f64)
            .collect();
        let fn_raw = req_arg(args, "fn", 1)?.clone();
        let fun = self.resolve_fun_arg(fn_raw, env_id)?;
        let gr_opt =
            match arg_opt(args, "gr", 2).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) {
                Some(gv) => Some(self.resolve_fun_arg(gv.clone(), env_id)?),
                None => None,
            };
        let m_str = opt_str_arg_or(args, "method", usize::MAX, "Nelder-Mead")?;
        let method = OptimMethod::from_r_str(&m_str)?;
        let lower: Vec<f64> = opt_dbl_arg(args, "lower", usize::MAX, f64::NEG_INFINITY, warns)?
            .into_iter()
            .map(RDouble::to_f64)
            .collect();
        let upper: Vec<f64> = opt_dbl_arg(args, "upper", usize::MAX, f64::INFINITY, warns)?
            .into_iter()
            .map(RDouble::to_f64)
            .collect();
        let ctrl = arg_opt(args, "control", usize::MAX);
        let hessian = opt_bool_arg(self, args, "hessian", usize::MAX, false)?;
        let def_maxit = match method {
            OptimMethod::NelderMead => 500.0,
            OptimMethod::Sann => 10_000.0,
            OptimMethod::Bfgs | OptimMethod::Cg | OptimMethod::LBfgsB => 100.0,
        };
        let maxit_f = control_f64(ctrl, "maxit").unwrap_or(def_maxit);
        let cfg = OptimConfig {
            method,
            maxit: format!("{maxit_f:.0}").parse::<usize>().unwrap_or(100),
            reltol: control_f64(ctrl, "reltol").unwrap_or(1e-8),
            abstol: control_f64(ctrl, "abstol").unwrap_or(f64::NEG_INFINITY),
            fnscale: control_f64(ctrl, "fnscale").unwrap_or(1.0),
            ndeps: control_f64(ctrl, "ndeps").unwrap_or(1e-3),
            lower,
            upper,
            temp: control_f64(ctrl, "temp").unwrap_or(10.0),
            tmax: format!("{:.0}", control_f64(ctrl, "tmax").unwrap_or(10.0))
                .parse::<usize>()
                .unwrap_or(10),
            compute_hessian: hessian,
        };
        let extra: Vec<(Option<String>, RVal)> = args
            .iter()
            .enumerate()
            .filter(|(idx, (tag, _))| match tag.as_deref() {
                Some(
                    "par" | "fn" | "gr" | "method" | "lower" | "upper" | "control" | "hessian",
                ) => false,
                None => *idx >= 3,
                Some(_) => true,
            })
            .map(|(_, pair)| pair.clone())
            .collect();

        if method == OptimMethod::Sann {
            self.sync_rng_from_global_seed()?;
        }
        let mut sann_rng = self.rng.clone();
        let dim = init_par.len();
        let make_par_rval = |xs: &[f64]| -> RVal {
            RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Double(xs.iter().copied().map(RDouble::from_f64).collect()),
                RAttrs {
                    names: par_names.clone(),
                    ..RAttrs::default()
                },
            )))
        };
        let mut pending_fn: Option<EvalFlow> = None;
        let mut pending_gr: Option<EvalFlow> = None;
        let vm_ptr = core::ptr::from_mut::<Self>(self);
        let mut obj_cb = |xs: &[f64]| -> RookResult<f64> {
            // SAFETY: `obj_cb` and `grad_cb` are invoked sequentially, never concurrently.
            let vm_ref = unsafe { &mut *vm_ptr };
            invoke_scalar_r_obj(
                vm_ref,
                &fun,
                make_par_rval(xs),
                &extra,
                env_id,
                &mut pending_fn,
            )
        };
        let sann_opt = (method == OptimMethod::Sann).then_some(&mut sann_rng);
        let res = if let Some(gfun) = gr_opt {
            let mut grad_cb = |xs: &[f64]| -> RookResult<Vec<f64>> {
                // SAFETY: Sequential callback invocation inside `optim_multivariate`; no aliasing `&mut Vm` exists.
                let vm_ref = unsafe { &mut *vm_ptr };
                invoke_vec_r_grad(
                    vm_ref,
                    &gfun,
                    make_par_rval(xs),
                    dim,
                    &extra,
                    env_id,
                    &mut pending_gr,
                )
            };
            optim_multivariate(&init_par, &mut obj_cb, Some(&mut grad_cb), &cfg, sann_opt)
        } else {
            optim_multivariate(&init_par, &mut obj_cb, None, &cfg, sann_opt)
        };
        if let Some(flow) = pending_fn.or(pending_gr) {
            return Err(flow);
        }
        let opt = res?;
        if method == OptimMethod::Sann {
            self.rng = sann_rng;
            self.publish_rng_to_global_seed();
        }
        let fn_c = RInteger::from_raw_abi(i32::try_from(opt.fn_counts).unwrap_or(i32::MAX));
        let gr_c = opt.gr_counts.map_or(RInteger::NA, |g| {
            RInteger::from_raw_abi(i32::try_from(g).unwrap_or(i32::MAX))
        });
        let counts_val = RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Integer(vec![fn_c, gr_c]),
            RAttrs {
                names: Some(vec![
                    Some("function".to_owned()),
                    Some("gradient".to_owned()),
                ]),
                ..RAttrs::default()
            },
        )));
        let mut elems = vec![
            make_par_rval(&opt.par),
            RVal::scalar_dbl(RDouble::from_f64(opt.value)),
            counts_val,
            RVal::scalar_int(RInteger::from_raw_abi(opt.convergence)),
            RVal::scalar_str(opt.message),
        ];
        let mut names = vec![
            Some("par".to_owned()),
            Some("value".to_owned()),
            Some("counts".to_owned()),
            Some("convergence".to_owned()),
            Some("message".to_owned()),
        ];
        if let Some(hess) = opt.hessian {
            let dn = par_names.map(|n| vec![Some(n.clone()), Some(n)]);
            elems.push(dense_to_rval(&hess, dn));
            names.push(Some("hessian".to_owned()));
        }
        Ok(EvalOutput::vis(RVal::list_with_names(elems, Some(names))))
    }

    /// Evaluates `nlminb(start, objective, gradient = NULL, ..., control = list(), lower = -Inf, upper = Inf)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// Named `nlminb` result list [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates bound or callback errors.
    fn eval_nlminb_call(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let start_raw = req_arg(args, "start", 0)?;
        let par_names = start_raw.attrs().and_then(|a| a.names.clone());
        let start: Vec<f64> = to_dbl_vec(start_raw, warns)?
            .into_iter()
            .map(RDouble::to_f64)
            .collect();
        let obj_raw = req_arg(args, "objective", 1)?.clone();
        let fun = self.resolve_fun_arg(obj_raw, env_id)?;
        let gr_opt = match arg_opt(args, "gradient", 2)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            Some(gv) => Some(self.resolve_fun_arg(gv.clone(), env_id)?),
            None => None,
        };
        let lower: Vec<f64> = opt_dbl_arg(args, "lower", usize::MAX, f64::NEG_INFINITY, warns)?
            .into_iter()
            .map(RDouble::to_f64)
            .collect();
        let upper: Vec<f64> = opt_dbl_arg(args, "upper", usize::MAX, f64::INFINITY, warns)?
            .into_iter()
            .map(RDouble::to_f64)
            .collect();
        let ctrl = arg_opt(args, "control", usize::MAX);
        let max_iter = format!("{:.0}", control_f64(ctrl, "iter.max").unwrap_or(150.0))
            .parse::<usize>()
            .unwrap_or(150);
        let rel_tol = control_f64(ctrl, "rel.tol").unwrap_or(1e-10);

        let dim = start.len();
        let make_par_rval = |xs: &[f64]| -> RVal {
            RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Double(xs.iter().copied().map(RDouble::from_f64).collect()),
                RAttrs {
                    names: par_names.clone(),
                    ..RAttrs::default()
                },
            )))
        };
        let mut pending_fn: Option<EvalFlow> = None;
        let mut pending_gr: Option<EvalFlow> = None;
        let vm_ptr = core::ptr::from_mut::<Self>(self);
        let mut obj_cb = |xs: &[f64]| -> RookResult<f64> {
            // SAFETY: Sequential callback invocation inside `nlminb_box`; no aliasing `&mut Vm` exists.
            let vm_ref = unsafe { &mut *vm_ptr };
            invoke_scalar_r_obj(
                vm_ref,
                &fun,
                make_par_rval(xs),
                &[],
                env_id,
                &mut pending_fn,
            )
        };
        let res = if let Some(gfun) = gr_opt {
            let mut grad_cb = |xs: &[f64]| -> RookResult<Vec<f64>> {
                // SAFETY: Sequential callback invocation inside `nlminb_box`; no aliasing `&mut Vm` exists.
                let vm_ref = unsafe { &mut *vm_ptr };
                invoke_vec_r_grad(
                    vm_ref,
                    &gfun,
                    make_par_rval(xs),
                    dim,
                    &[],
                    env_id,
                    &mut pending_gr,
                )
            };
            nlminb_box(
                &start,
                &mut obj_cb,
                Some(&mut grad_cb),
                &lower,
                &upper,
                max_iter,
                rel_tol,
            )
        } else {
            nlminb_box(&start, &mut obj_cb, None, &lower, &upper, max_iter, rel_tol)
        };
        if let Some(flow) = pending_fn.or(pending_gr) {
            return Err(flow);
        }
        Ok(EvalOutput::vis(format_nlminb_output(res?, par_names)))
    }

    /// Evaluates `nlm(f, p, ..., hessian = FALSE, gradtol = 1e-6, steptol = 1e-6, iterlim = 100)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// Named `nlm` result list [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates objective callback or domain errors.
    fn eval_nlm_call(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let f_raw = req_arg(args, "f", 0)?.clone();
        let fun = self.resolve_fun_arg(f_raw, env_id)?;
        let start: Vec<f64> = req_dbl_arg(args, "p", 1, warns)?
            .into_iter()
            .map(RDouble::to_f64)
            .collect();
        let hessian = opt_bool_arg(self, args, "hessian", usize::MAX, false)?;
        let gradtol = opt_dbl_arg(args, "gradtol", usize::MAX, 1e-6, warns)?
            .first()
            .copied()
            .map_or(1e-6, RDouble::to_f64);
        let steptol = opt_dbl_arg(args, "steptol", usize::MAX, 1e-6, warns)?
            .first()
            .copied()
            .map_or(1e-6, RDouble::to_f64);
        let iter_f = opt_dbl_arg(args, "iterlim", usize::MAX, 100.0, warns)?
            .first()
            .copied()
            .map_or(100.0, RDouble::to_f64);
        let iterlim = format!("{iter_f:.0}").parse::<usize>().unwrap_or(100);
        let extra: Vec<(Option<String>, RVal)> = args
            .iter()
            .enumerate()
            .filter(|(idx, (tag, _))| match tag.as_deref() {
                Some(
                    "f" | "p" | "hessian" | "typsize" | "fscale" | "print.level" | "ndigit"
                    | "gradtol" | "stepmax" | "steptol" | "iterlim" | "check.analyticals",
                ) => false,
                None => *idx >= 2,
                Some(_) => true,
            })
            .map(|(_, pair)| pair.clone())
            .collect();

        let mut pending: Option<EvalFlow> = None;
        let res = nlm_unconstrained(
            &mut |xs| {
                let pv = RVal::dbl_vec(xs.iter().copied().map(RDouble::from_f64).collect());
                invoke_scalar_r_obj(self, &fun, pv, &extra, env_id, &mut pending)
            },
            &start,
            gradtol,
            steptol,
            iterlim,
            hessian,
        );
        if let Some(flow) = pending {
            return Err(flow);
        }
        let r = res?;
        let mut elems = vec![
            RVal::scalar_dbl(RDouble::from_f64(r.minimum)),
            RVal::dbl_vec(r.estimate.into_iter().map(RDouble::from_f64).collect()),
            RVal::dbl_vec(r.gradient.into_iter().map(RDouble::from_f64).collect()),
            RVal::scalar_int(RInteger::from_raw_abi(r.code)),
            RVal::scalar_int(RInteger::from_raw_abi(
                i32::try_from(r.iterations).unwrap_or(i32::MAX),
            )),
        ];
        let mut names = vec![
            Some("minimum".to_owned()),
            Some("estimate".to_owned()),
            Some("gradient".to_owned()),
            Some("code".to_owned()),
            Some("iterations".to_owned()),
        ];
        if let Some(hess) = r.hessian {
            elems.insert(3, dense_to_rval(&hess, None));
            names.insert(3, Some("hessian".to_owned()));
        }
        Ok(EvalOutput::vis(RVal::list_with_names(elems, Some(names))))
    }
}

/// Converts an [`NlminbResult`] into R's named `nlminb` result `list`.
///
/// # Arguments
/// * `res` - Converged or terminated [`NlminbResult`].
/// * `par_names` - Optional parameter names copied from `start`.
///
/// # Returns
/// Named `list` [`RVal`].
#[must_use]
fn format_nlminb_output(res: NlminbResult, par_names: Option<Vec<Option<String>>>) -> RVal {
    let par_val = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(res.par.into_iter().map(RDouble::from_f64).collect()),
        RAttrs {
            names: par_names,
            ..RAttrs::default()
        },
    )));
    let evals_val = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(vec![
            RInteger::from_raw_abi(i32::try_from(res.evaluations.0).unwrap_or(i32::MAX)),
            RInteger::from_raw_abi(i32::try_from(res.evaluations.1).unwrap_or(i32::MAX)),
        ]),
        RAttrs {
            names: Some(vec![
                Some("function".to_owned()),
                Some("gradient".to_owned()),
            ]),
            ..RAttrs::default()
        },
    )));
    RVal::list_with_names(
        vec![
            par_val,
            RVal::scalar_dbl(RDouble::from_f64(res.objective)),
            RVal::scalar_int(RInteger::from_raw_abi(res.convergence)),
            RVal::scalar_int(RInteger::from_raw_abi(
                i32::try_from(res.iterations).unwrap_or(i32::MAX),
            )),
            evals_val,
            RVal::scalar_str(res.message),
        ],
        Some(vec![
            Some("par".to_owned()),
            Some("objective".to_owned()),
            Some("convergence".to_owned()),
            Some("iterations".to_owned()),
            Some("evaluations".to_owned()),
            Some("message".to_owned()),
        ]),
    )
}
