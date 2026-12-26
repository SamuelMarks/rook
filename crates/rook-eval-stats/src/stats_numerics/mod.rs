// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Descriptive statistics, `fft`, quadrature, root-finding, splines, and `optim` builtins.

/// R callback bridges, `uniroot`, `integrate`, `optimize`, `optim`, `nlm`, and `nlminb`.
///
pub mod optim_quad;
/// `fft`, `mvfft`, `convolve`, `filter`, `acf`/`ccf`/`pacf`, `approx*`, `spline*`, and `polyroot`.
///
pub mod signal_interp;

pub use optim_quad::{eval_integrate_or_root_builtin, eval_optim_family_builtin};
pub use signal_interp::{eval_interp_or_polyroot_builtin, eval_signal_fft_builtin};

use crate::stats_builtins::{
    arg_opt, opt_bool_arg, opt_dbl_arg, opt_str_arg_or, req_arg, req_dbl_arg,
};
use rook_core::{RDouble, RInteger};
use rook_error::RookResult;
use rook_eval_core::arrays::{dense_to_rval, rval_to_dense};
use rook_eval_core::coerce::{to_chr_vec, to_dbl_vec, to_int_vec};
use rook_eval_core::core_types::{as_data_frame_list, data_frame_dims, is_data_frame};
use rook_eval_core::format::format_rval_for_print;
use rook_eval_core::value::{AtomicStorage, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err};
use rook_eval_core::vm::{S3ActiveContext, Vm};
use rook_rt_linalg::DenseMatrix;
use rook_rt_stats::{
    CorMethod, DistMetric, NaUsePolicy, QuantileType, cov_or_cor_matrix, cov2cor_matrix,
    dist_lower_triangle, fivenum_r, iqr_r, mad_r, mahalanobis_sq, median_r, quantile_r, sd_1d,
    var_1d, weighted_mean_r,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Column-major 2-D numeric table view extracted from a vector, matrix, or `data.frame`.
pub struct NumericTableView {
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
    pub fn into_dense_matrix(self) -> DenseMatrix {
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
pub fn dense_with_data(rows: usize, cols: usize, data: Vec<f64>) -> DenseMatrix {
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
pub fn extract_numeric_table(
    val: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<NumericTableView> {
    if let Some(lb) = as_data_frame_list(val) {
        let (nrows, ncols) = data_frame_dims(val).unwrap_or((0, 0));
        let mut cols_buf = Vec::with_capacity(nrows.saturating_mul(ncols));
        for col in &lb.elems {
            cols_buf.extend(to_dbl_vec(col, warns)?.into_iter().take(nrows));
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
        let dn = val.attrs().and_then(|a| a.dimnames.as_ref());
        return Ok(NumericTableView {
            nrows: dims.first().copied().unwrap_or(0),
            ncols: dims.get(1).copied().unwrap_or(0),
            data: dbls,
            rownames: dn.and_then(|v| v.first()).cloned().flatten(),
            colnames: dn.and_then(|v| v.get(1)).cloned().flatten(),
            was_2d: true,
        });
    }
    Ok(NumericTableView {
        nrows: dbls.len(),
        ncols: 1,
        data: dbls,
        rownames: val.attrs().and_then(|a| a.names.clone()),
        colnames: None,
        was_2d: false,
    })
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
pub(super) fn make_linear_grid(lo: f64, hi: f64, n_pts: usize) -> Vec<RDouble> {
    if n_pts == 0 {
        return Vec::new();
    }
    if n_pts == 1 {
        return vec![RDouble::from_f64(lo)];
    }
    let denom = f64::from(u32::try_from(n_pts.saturating_sub(1)).unwrap_or(1));
    (0..n_pts)
        .map(|i| {
            RDouble::from_f64(
                (f64::from(u32::try_from(i).unwrap_or(0)) / denom).mul_add(hi - lo, lo),
            )
        })
        .collect()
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
                    Some(format!(
                        "{}%",
                        s.trim_end_matches('0').trim_end_matches('.')
                    ))
                }
            }
        })
        .collect()
}

/// Evaluates `quantile` / `quantile.default`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Quantile `double` vector [`RVal`].
///
/// # Errors
/// Propagates probability bounds or quantile type errors.
fn eval_quantile_call(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let xs = req_dbl_arg(args, "x", 0, warns)?;
    let probs = match arg_opt(args, "probs", 1).filter(|v| !matches!(v, RVal::MissingArg)) {
        Some(pv) => to_dbl_vec(pv, warns)?,
        None => make_linear_grid(0.0, 1.0, 5),
    };
    let na_rm = opt_bool_arg(vm, args, "na.rm", 2, false)?;
    let with_names = opt_bool_arg(vm, args, "names", 3, true)?;
    let t_code = opt_dbl_arg(args, "type", 4, 7.0, warns)?
        .first()
        .copied()
        .map_or(7.0, RDouble::to_f64);
    let qtype = QuantileType::from_i32(format!("{t_code:.0}").parse::<i32>().unwrap_or(0))?;
    let qs = quantile_r(&xs, &probs, na_rm, qtype)?;
    let names = with_names.then(|| format_quantile_names(&probs));
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(qs),
        RAttrs {
            names,
            ..RAttrs::default()
        },
    ))))
}

/// Evaluates `mad(x, center = median(x), constant = 1.4826, na.rm = FALSE, low = FALSE, high = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Scalar MAD [`RVal`].
///
/// # Errors
/// Propagates coercion or logical flag errors.
fn eval_mad_call(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let xs = req_dbl_arg(args, "x", 0, warns)?;
    let center_opt =
        match arg_opt(args, "center", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) {
            Some(cv) => {
                let d0 = to_dbl_vec(cv, warns)?
                    .first()
                    .copied()
                    .unwrap_or(RDouble::NA);
                if d0.is_na_or_nan() {
                    return Ok(RVal::scalar_dbl(RDouble::NA));
                }
                Some(d0.to_f64())
            }
            None => None,
        };
    let constant = opt_dbl_arg(args, "constant", 2, 1.4826, warns)?
        .first()
        .copied()
        .map_or(1.4826, RDouble::to_f64);
    let na_rm = opt_bool_arg(vm, args, "na.rm", 3, false)?;
    let low = opt_bool_arg(vm, args, "low", 4, false)?;
    let high = opt_bool_arg(vm, args, "high", 5, false)?;
    Ok(RVal::scalar_dbl(mad_r(
        &xs, center_opt, constant, na_rm, low, high,
    )))
}

/// Evaluates descriptive statistics (`median`, `quantile`, `IQR`, `mad`, `fivenum`, `var`/`sd`/`cov`/`cor`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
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
fn eval_descriptive_stat_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    if matches!(name, "median" | "quantile" | "weighted.mean")
        && let Some((_, x0)) = args.first()
        && x0.is_object()
        && let Some((mname, mfn, rem)) = vm.find_s3_op_or_group(name, None, x0, env_id)
    {
        return vm.invoke_s3_method_with_ctx(
            mfn,
            S3ActiveContext {
                generic: name.to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: args,
                search_env: env_id,
            },
        );
    }

    let res = match name {
        "median" | "median.default" => {
            let xs = req_dbl_arg(&args, "x", 0, warns)?;
            RVal::scalar_dbl(median_r(&xs, opt_bool_arg(vm, &args, "na.rm", 1, false)?))
        }
        "quantile" | "quantile.default" => eval_quantile_call(vm, &args, warns)?,
        "IQR" => {
            let xs = req_dbl_arg(&args, "x", 0, warns)?;
            let na_rm = opt_bool_arg(vm, &args, "na.rm", 1, false)?;
            let t_code = opt_dbl_arg(&args, "type", 2, 7.0, warns)?
                .first()
                .copied()
                .map_or(7.0, RDouble::to_f64);
            let qtype = QuantileType::from_i32(format!("{t_code:.0}").parse::<i32>().unwrap_or(0))?;
            RVal::scalar_dbl(iqr_r(&xs, na_rm, qtype)?)
        }
        "mad" => eval_mad_call(vm, &args, warns)?,
        "fivenum" => {
            let xs = req_dbl_arg(&args, "x", 0, warns)?;
            RVal::dbl_vec(fivenum_r(&xs, opt_bool_arg(vm, &args, "na.rm", 1, true)?))
        }
        "weighted.mean" | "weighted.mean.default" => {
            let xs = req_dbl_arg(&args, "x", 0, warns)?;
            let w_opt = match arg_opt(&args, "w", 1)
                .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            {
                Some(wv) => Some(to_dbl_vec(wv, warns)?),
                None => None,
            };
            RVal::scalar_dbl(weighted_mean_r(
                &xs,
                w_opt.as_deref(),
                opt_bool_arg(vm, &args, "na.rm", 2, false)?,
            )?)
        }
        "sd" => {
            let xs = req_dbl_arg(&args, "x", 0, warns)?;
            RVal::scalar_dbl(sd_1d(&xs, opt_bool_arg(vm, &args, "na.rm", 1, false)?))
        }
        "cov2cor" => {
            let v_raw = req_arg(&args, "V", 0)?;
            dense_to_rval(
                &cov2cor_matrix(&rval_to_dense(v_raw, warns)?)?,
                v_raw.attrs().and_then(|a| a.dimnames.clone()),
            )
        }
        "mahalanobis" => eval_mahalanobis_call(vm, &args, warns)?,
        _ => eval_var_cov_cor_call(vm, name, &args, warns)?,
    };
    Ok(EvalOutput::vis(res))
}

/// Evaluates two-argument `var(x, y)` / `cov(x, y)` / `cor(x, y)`.
///
/// # Arguments
/// * `xt` - Left [`NumericTableView`].
/// * `yt` - Right [`NumericTableView`].
/// * `na_policy` - [`NaUsePolicy`].
/// * `method` - [`CorMethod`].
/// * `is_cor` - `true` for correlation, `false` for covariance.
///
/// # Returns
/// Scalar `double` or 2-D matrix [`RVal`].
///
/// # Errors
/// Propagates row-count mismatch or complete-observation errors.
fn eval_paired_cov_cor(
    xt: NumericTableView,
    yt: NumericTableView,
    na_policy: NaUsePolicy,
    method: CorMethod,
    is_cor: bool,
) -> RookResult<RVal> {
    if xt.nrows != yt.nrows {
        return Err(rt_err("incompatible dimensions"));
    }
    let (px, py, data) = cov_or_cor_matrix(
        (&xt.data, xt.nrows, xt.ncols),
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
    let dn =
        (xt.colnames.is_some() || yt.colnames.is_some()).then_some(vec![xt.colnames, yt.colnames]);
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(data),
        RAttrs {
            dim: Some(vec![px, py]),
            dimnames: dn,
            ..RAttrs::default()
        },
    ))))
}

/// Evaluates `var`, `cov`, and `cor` across 1-D vectors, 2-D matrices, and `data.frame`s.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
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
    vm: &Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let x_val = req_arg(args, "x", 0)?;
    let y_opt = arg_opt(args, "y", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let is_cor = name == "cor";
    let xt = extract_numeric_table(x_val, warns)?;
    if name == "var" && y_opt.is_none() && !xt.was_2d {
        return Ok(RVal::scalar_dbl(var_1d(
            &xt.data,
            opt_bool_arg(vm, args, "na.rm", 2, false)?,
        )));
    }

    let (policy_pos, method_pos) = if name == "var" { (3, 4) } else { (2, 3) };
    let na_rm_var = name == "var" && opt_bool_arg(vm, args, "na.rm", 2, false)?;
    let def_use = if na_rm_var {
        "na.or.complete"
    } else {
        "everything"
    };
    let na_policy = NaUsePolicy::from_r_str(&opt_str_arg_or(args, "use", policy_pos, def_use)?)?;
    let method_str = if name == "var" {
        "pearson".to_owned()
    } else {
        opt_str_arg_or(args, "method", method_pos, "pearson")?
    };
    let method = CorMethod::from_r_str(&method_str)?;

    if let Some(yv) = y_opt {
        return Ok(eval_paired_cov_cor(
            xt,
            extract_numeric_table(yv, warns)?,
            na_policy,
            method,
            is_cor,
        )?);
    }
    if !xt.was_2d {
        return Err(rt_err("supply both 'x' and 'y' or a matrix-like 'x'").into());
    }
    let (px, py, data) = cov_or_cor_matrix(
        (&xt.data, xt.nrows, xt.ncols),
        None,
        na_policy,
        method,
        is_cor,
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
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Squared Mahalanobis distance vector [`RVal`].
///
/// # Errors
/// Propagates dimension mismatch or singular covariance errors.
fn eval_mahalanobis_call(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let x_val = req_arg(args, "x", 0)?;
    let center_val = req_arg(args, "center", 1)?;
    let cov_mat = rval_to_dense(req_arg(args, "cov", 2)?, warns)?;
    let inverted = opt_bool_arg(vm, args, "inverted", 3, false)?;
    let p = cov_mat.cols;
    let center: Vec<f64> = if center_val.typeof_str() == "logical"
        && center_val.r_len_u64() == 1
        && !vm.eval_scalar_cond(center_val)?
    {
        vec![0.0; p]
    } else {
        to_dbl_vec(center_val, warns)?
            .into_iter()
            .map(RDouble::to_f64)
            .collect()
    };
    let xt = extract_numeric_table(x_val, warns)?;
    let (was_2d, rownames) = (xt.was_2d, xt.rownames.clone());
    let x_mat = if !was_2d && xt.nrows == p {
        dense_with_data(1, p, xt.data.into_iter().map(RDouble::to_f64).collect())
    } else {
        xt.into_dense_matrix()
    };
    let out_dbls = mahalanobis_sq(&x_mat, &center, &cov_mat, inverted)?
        .into_iter()
        .map(RDouble::from_f64)
        .collect();
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(out_dbls),
        RAttrs {
            names: was_2d.then_some(rownames).flatten(),
            ..RAttrs::default()
        },
    ))))
}

/// Evaluates `dist`, `print.dist`, and `as.matrix` (`default`, `data.frame`, `dist`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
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
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    match name {
        "dist" => {
            let x_val = req_arg(args, "x", 0)?;
            let method_str = opt_str_arg_or(args, "method", 1, "euclidean")?;
            let diag = opt_bool_arg(vm, args, "diag", 2, false)?;
            let upper = opt_bool_arg(vm, args, "upper", 3, false)?;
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
            let rendered = format_rval_for_print(&expand_dist_to_matrix(&d_val)?);
            vm.emit_stdout_str(&format!("{rendered}\n"));
            Ok(EvalOutput::invis(d_val))
        }
        "as.matrix.dist" => Ok(EvalOutput::vis(expand_dist_to_matrix(req_arg(
            args, "x", 0,
        )?)?)),
        _ => eval_as_matrix_core(req_arg(args, "x", 0)?, warns),
    }
}

/// Converts a vector, 2-D matrix, sparse S4 matrix, or `data.frame` into a 2-D matrix [`EvalOutput`].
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
    if let Some(lb) = as_data_frame_list(x)
        && lb.elems.iter().any(|c| c.typeof_str() == "character")
    {
        let (nr, nc) = data_frame_dims(x).unwrap_or((0, 0));
        let dn = lb.attrs.names.clone().map(|c| vec![None, Some(c)]);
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
    let xt = extract_numeric_table(x, warns)?;
    let dn =
        (xt.rownames.is_some() || xt.colnames.is_some()).then_some(vec![xt.rownames, xt.colnames]);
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
            let _ = mat
                .get_mut(col.saturating_mul(n).saturating_add(row))
                .map(|s| *s = d);
            let _ = mat
                .get_mut(row.saturating_mul(n).saturating_add(col))
                .map(|s| *s = d);
        }
    }
    let dn = d_val
        .attrs()
        .and_then(|a| a.custom.get("Labels"))
        .and_then(|lv| to_chr_vec(lv).ok())
        .map(|l| vec![Some(l.clone()), Some(l)]);
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(mat),
        RAttrs {
            dim: Some(vec![n, n]),
            dimnames: dn,
            ..RAttrs::default()
        },
    ))))
}

/// Returns `true` if `name` is a descriptive-stat, signal/interpolation, or optimization builtin.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` when handled by [`eval_stats_numeric_builtin`].
#[must_use]
pub fn is_stats_numeric_builtin(name: &str) -> bool {
    matches!(
        name,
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
            | "mahalanobis"
            | "dist"
            | "print.dist"
            | "as.matrix"
            | "as.matrix.default"
            | "as.matrix.data.frame"
            | "as.matrix.dist"
            | "fft"
            | "mvfft"
            | "convolve"
            | "filter"
            | "acf"
            | "pacf"
            | "ccf"
            | "print.acf"
            | "uniroot"
            | "polyroot"
            | "integrate"
            | "print.integrate"
            | "approx"
            | "approxfun"
            | ".rook_approxfun_eval"
            | "spline"
            | "splinefun"
            | ".rook_splinefun_eval"
            | "optimize"
            | "optimise"
            | "optim"
            | "nlminb"
            | "nlm"
    )
}

/// Dispatches descriptive statistics, `fft`/signal, quadrature, spline, and `optim` builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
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
    vm: &mut Vm,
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
        | "mahalanobis" => eval_descriptive_stat_builtin(vm, name, args, env_id, &mut warns)?,
        "dist"
        | "print.dist"
        | "as.matrix"
        | "as.matrix.default"
        | "as.matrix.data.frame"
        | "as.matrix.dist" => eval_dist_or_as_matrix_builtin(vm, name, &args, &mut warns)?,
        "fft" | "mvfft" | "convolve" | "filter" | "acf" | "pacf" | "ccf" | "print.acf" => {
            eval_signal_fft_builtin(vm, name, &args, &mut warns)?
        }
        "polyroot"
        | "approx"
        | "approxfun"
        | ".rook_approxfun_eval"
        | "spline"
        | "splinefun"
        | ".rook_splinefun_eval" => eval_interp_or_polyroot_builtin(vm, name, &args, &mut warns)?,
        "uniroot" | "integrate" | "print.integrate" => {
            eval_integrate_or_root_builtin(vm, name, &args, env_id, &mut warns)?
        }
        _ => eval_optim_family_builtin(vm, name, &args, env_id, &mut warns)?,
    };
    vm.flush_warnings(warns, env_id)?;
    Ok(out)
}
