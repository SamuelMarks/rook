// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Column-pivoted weighted `QR` least squares, `lm`/`lm.fit`/`lm.wfit`, `summary.lm`, and `predict.lm`.

use super::contrasts_frame::{build_design_matrix_from_frame, build_model_frame_and_spec};
use super::formula::coerce_to_formula;
use super::{
    build_qr_list_rval, extract_prediction_design_matrix, lookup_named_list_elem, model_f64_field,
    model_usize_field, usize_f64, wrap_design_matrix_rval,
};
use crate::stats_builtins::{
    arg_opt, opt_bool_arg, opt_dbl_arg, opt_str_arg_or, req_arg, req_dbl_arg,
};
use crate::stats_numerics::{dense_with_data, extract_numeric_table};
use core::fmt::Write as _;
use rook_core::{ProbScale, RDouble, RInteger, TailSide};
use rook_error::RookResult;
use rook_eval_core::arrays::{dense_to_rval, rval_to_dense};
use rook_eval_core::coerce::{to_dbl_vec, to_int_vec};
use rook_eval_core::core_types::as_data_frame_list;
use rook_eval_core::format::format_rval_for_print;
use rook_eval_core::value::{
    AtomicStorage, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err,
};
use rook_eval_core::vm::Vm;
use rook_rt_linalg::DenseMatrix;
use rook_rt_stats::{pt_dist, qt_dist};
use std::rc::Rc;

/// Complete least-squares decomposition from column-pivoted Householder `QR` of $\sqrt{w} X$.
#[derive(Debug, Clone)]
pub struct PivotedQrLsResult {
    /// Numerical rank $r \in 0..=\min(n, p)$.
    pub rank: usize,
    /// 1-based column permutation (`len == p`).
    pub pivot_1based: Vec<usize>,
    /// Parameter estimates in original column order (`NA` for aliased columns).
    pub coefficients: Vec<RDouble>,
    /// Fitted values `offset[i] + X[i, :] * beta`.
    pub fitted: Vec<f64>,
    /// Response residuals `y[i] - fitted[i]`.
    pub residuals: Vec<f64>,
    /// Orthonormal effects `Q^T (sqrt(w) * (y - offset))` (`len == n`).
    pub effects: Vec<f64>,
    /// Packed upper-triangular `R` + Householder vectors (`n x p` in pivoted order).
    pub qr_packed: DenseMatrix,
    /// Householder scalar factors (`len == p`).
    pub qraux: Vec<f64>,
    /// Inverse of active upper-triangular $R_{11}$ (`r x r`).
    pub r11_inv: DenseMatrix,
    /// Unscaled parameter covariance `R11^{-1} * R11^{-T}` (`r x r`).
    pub cov_unscaled: DenseMatrix,
    /// Diagonal leverage values `h[i]` (`len == n`).
    pub hat: Vec<f64>,
    /// Residual degrees of freedom (`n_pos_weights - rank`).
    pub df_residual: usize,
}

/// Applies Householder reflector $H = I - \tau v v^T$ starting at row `k` to `work`, `wy`, and `q_full`.
///
/// # Arguments
/// * `work` - Working `n x p` `QR` matrix.
/// * `wy` - Working `Q^T y` vector.
/// * `q_full` - Accumulated `n x n` orthogonal matrix `Q`.
/// * `k` - Active pivot step index.
/// * `v_vec` - Householder vector of length `n - k`.
/// * `tau` - Scalar reflector weight `2 / ||v||^2`.
fn apply_householder_cols(
    work: &mut DenseMatrix,
    wy: &mut [f64],
    q_full: &mut DenseMatrix,
    k: usize,
    v_vec: &[f64],
    tau: f64,
) {
    let (n, p) = (work.rows, work.cols);
    for col in k.saturating_add(1)..p {
        let dot: f64 = v_vec
            .iter()
            .enumerate()
            .map(|(off, &vi)| vi * work.get(k.saturating_add(off), col))
            .sum();
        let scale = tau * dot;
        for (off, &vi) in v_vec.iter().enumerate() {
            let r = k.saturating_add(off);
            work.set(r, col, (-scale).mul_add(vi, work.get(r, col)));
        }
    }
    let dot_y: f64 = v_vec
        .iter()
        .enumerate()
        .map(|(off, &vi)| vi * wy.get(k.saturating_add(off)).copied().unwrap_or(0.0))
        .sum();
    let scale_y = tau * dot_y;
    for (off, &vi) in v_vec.iter().enumerate() {
        let r = k.saturating_add(off);
        let cur = wy.get(r).copied().unwrap_or(0.0);
        let _ = wy.get_mut(r).map(|s| *s = (-scale_y).mul_add(vi, cur));
    }
    for row in 0..n {
        let dot_q: f64 = v_vec
            .iter()
            .enumerate()
            .map(|(off, &vi)| q_full.get(row, k.saturating_add(off)) * vi)
            .sum();
        let scale_q = tau * dot_q;
        for (off, &vi) in v_vec.iter().enumerate() {
            let col = k.saturating_add(off);
            q_full.set(row, col, (-scale_q).mul_add(vi, q_full.get(row, col)));
        }
    }
}

/// Computes the exact `rank x rank` upper-triangular inverse $R_{11}^{-1}$ of `r_mat`.
///
/// # Arguments
/// * `r_mat` - Packed `QR` matrix containing upper-triangular $R_{11}$.
/// * `rank` - Active numerical rank.
///
/// # Returns
/// Upper-triangular `rank x rank` [`DenseMatrix`] $R_{11}^{-1}$.
#[must_use]
fn invert_upper_tri(r_mat: &DenseMatrix, rank: usize) -> DenseMatrix {
    let mut inv = DenseMatrix::zeros(rank, rank);
    for col in 0..rank {
        inv.set(col, col, 1.0 / r_mat.get(col, col));
        for rev in 1..=col {
            let row = col.saturating_sub(rev);
            let sum: f64 = (row.saturating_add(1)..=col)
                .map(|m| r_mat.get(row, m) * inv.get(m, col))
                .sum();
            inv.set(row, col, -sum / r_mat.get(row, row));
        }
    }
    inv
}

/// Back-substitutes and computes fitted/residual/covariance/hat quantities after pivoted `QR`.
///
/// # Arguments
/// * `x_mat` - Original `n x p` design [`DenseMatrix`].
/// * `y_off_w` - `(y_vec, offset_opt, weights_opt)` input slices.
/// * `factored` - `(work, wy, q_full, qraux, piv0, rank, n_eff)` factored state.
///
/// # Returns
/// Populated [`PivotedQrLsResult`].
#[must_use]
fn finalize_qr_ls_result(
    x_mat: &DenseMatrix,
    y_off_w: (&[f64], Option<&[f64]>, Option<&[f64]>),
    factored: (
        DenseMatrix,
        Vec<f64>,
        DenseMatrix,
        Vec<f64>,
        Vec<usize>,
        usize,
        usize,
    ),
) -> PivotedQrLsResult {
    let (y_vec, offset_opt, weights_opt) = y_off_w;
    let (work, wy, q_full, qraux, piv0, rank, n_eff) = factored;
    let (n, p) = (x_mat.rows, x_mat.cols);
    let r11_inv = invert_upper_tri(&work, rank);
    let mut beta_piv = vec![0.0_f64; rank];
    for i in 0..rank {
        let acc: f64 = (i..rank)
            .map(|j| r11_inv.get(i, j) * wy.get(j).copied().unwrap_or(0.0))
            .sum();
        let _ = beta_piv.get_mut(i).map(|s| *s = acc);
    }
    let mut coefficients = vec![RDouble::NA; p];
    for (pos, &orig_col) in piv0.iter().take(rank).enumerate() {
        let _ = coefficients
            .get_mut(orig_col)
            .map(|s| *s = RDouble::from_f64(beta_piv.get(pos).copied().unwrap_or(0.0)));
    }
    let (mut fitted, mut residuals) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for r in 0..n {
        let mut eta = offset_opt.and_then(|o| o.get(r)).copied().unwrap_or(0.0);
        for (pos, &orig_col) in piv0.iter().take(rank).enumerate() {
            eta = x_mat
                .get(r, orig_col)
                .mul_add(beta_piv.get(pos).copied().unwrap_or(0.0), eta);
        }
        fitted.push(eta);
        residuals.push(y_vec.get(r).copied().unwrap_or(0.0) - eta);
    }
    let mut cov_unscaled = DenseMatrix::zeros(rank, rank);
    for i in 0..rank {
        for j in i..rank {
            let acc: f64 = (i.max(j)..rank)
                .map(|m| r11_inv.get(i, m) * r11_inv.get(j, m))
                .sum();
            cov_unscaled.set(i, j, acc);
            cov_unscaled.set(j, i, acc);
        }
    }
    let mut hat = vec![0.0_f64; n];
    for r in 0..n {
        if weights_opt.and_then(|w| w.get(r)).copied().unwrap_or(1.0) > 0.0 {
            let h_i: f64 = (0..rank).map(|c| q_full.get(r, c).powi(2)).sum();
            let _ = hat.get_mut(r).map(|s| *s = h_i.clamp(0.0, 1.0));
        }
    }
    PivotedQrLsResult {
        rank,
        pivot_1based: piv0.into_iter().map(|c| c.saturating_add(1)).collect(),
        coefficients,
        fitted,
        residuals,
        effects: wy,
        qr_packed: work,
        qraux,
        r11_inv,
        cov_unscaled,
        hat,
        df_residual: n_eff.saturating_sub(rank),
    }
}

/// Solves weighted linear least squares via `dqrdc2`-compatible column-pivoted Householder `QR`.
///
/// # Arguments
/// * `x_mat` - `n x p` design [`DenseMatrix`].
/// * `y_vec` - Length-`n` response vector.
/// * `weights_opt` - Optional length-`n` non-negative case weights.
/// * `offset_opt` - Optional length-`n` known offset vector.
/// * `tol` - Relative rank-deficiency tolerance (`1e-7`).
///
/// # Returns
/// [`PivotedQrLsResult`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on dimension mismatch, negative weights, or non-finite inputs.
pub fn solve_pivoted_weighted_qr(
    x_mat: &DenseMatrix,
    y_vec: &[f64],
    weights_opt: Option<&[f64]>,
    offset_opt: Option<&[f64]>,
    tol: f64,
) -> RookResult<PivotedQrLsResult> {
    let (n, p) = (x_mat.rows, x_mat.cols);
    if n == 0
        || y_vec.len() != n
        || y_vec.iter().any(|v| !v.is_finite())
        || x_mat.data.iter().any(|v| !v.is_finite())
    {
        return Err(rt_err(
            "incompatible or non-finite x/y in least-squares QR fit",
        ));
    }
    if let Some(ws) = weights_opt
        && (ws.len() != n || ws.iter().any(|&w| !w.is_finite() || w < 0.0))
    {
        return Err(rt_err("weights must be finite and non-negative"));
    }
    if let Some(offs) = offset_opt
        && (offs.len() != n || offs.iter().any(|v| !v.is_finite()))
    {
        return Err(rt_err("offset must be finite and match length(y)"));
    }

    let sqrt_w: Vec<f64> = (0..n)
        .map(|i| {
            weights_opt
                .and_then(|w| w.get(i))
                .copied()
                .unwrap_or(1.0)
                .sqrt()
        })
        .collect();
    let n_eff = weights_opt.map_or(n, |ws| ws.iter().filter(|&&w| w > 0.0).count());
    let mut work = DenseMatrix::zeros(n, p);
    for c in 0..p {
        for r in 0..n {
            work.set(
                r,
                c,
                sqrt_w.get(r).copied().unwrap_or(1.0) * x_mat.get(r, c),
            );
        }
    }
    let mut wy: Vec<f64> = (0..n)
        .map(|i| {
            sqrt_w.get(i).copied().unwrap_or(1.0)
                * (y_vec.get(i).copied().unwrap_or(0.0)
                    - offset_opt.and_then(|o| o.get(i)).copied().unwrap_or(0.0))
        })
        .collect();
    let orig_norms: Vec<f64> = (0..p)
        .map(|c| (0..n).map(|r| work.get(r, c).powi(2)).sum::<f64>().sqrt())
        .collect();

    let (mut piv0, mut qraux, mut active_end, mut k, mut q_full) = (
        (0..p).collect::<Vec<_>>(),
        vec![0.0_f64; p],
        p,
        0_usize,
        DenseMatrix::identity(n),
    );
    while k < active_end && k < n {
        let col_norm = (k..n).map(|r| work.get(r, k).powi(2)).sum::<f64>().sqrt();
        let orig_n = orig_norms
            .get(piv0.get(k).copied().unwrap_or(k))
            .copied()
            .unwrap_or(0.0);
        if orig_n == 0.0 || col_norm <= tol * orig_n {
            for shift in k..active_end.saturating_sub(1) {
                piv0.swap(shift, shift.saturating_add(1));
                for r in 0..n {
                    let tmp = work.get(r, shift);
                    work.set(r, shift, work.get(r, shift.saturating_add(1)));
                    work.set(r, shift.saturating_add(1), tmp);
                }
            }
            active_end = active_end.saturating_sub(1);
            continue;
        }
        let xkk = work.get(k, k);
        let alpha = if xkk >= 0.0 { -col_norm } else { col_norm };
        let mut v_vec = vec![0.0_f64; n.saturating_sub(k)];
        let _ = v_vec.first_mut().map(|s| *s = xkk - alpha);
        for r in k.saturating_add(1)..n {
            let _ = v_vec
                .get_mut(r.saturating_sub(k))
                .map(|s| *s = work.get(r, k));
        }
        let tau = 2.0 / v_vec.iter().map(|&v| v * v).sum::<f64>();
        work.set(k, k, alpha);
        for r in k.saturating_add(1)..n {
            work.set(
                r,
                k,
                v_vec.get(r.saturating_sub(k)).copied().unwrap_or(0.0) / col_norm.max(1e-300),
            );
        }
        let _ = qraux
            .get_mut(k)
            .map(|s| *s = 1.0 + xkk.abs() / col_norm.max(1e-300));
        apply_householder_cols(&mut work, &mut wy, &mut q_full, k, &v_vec, tau);
        k = k.saturating_add(1);
    }

    Ok(finalize_qr_ls_result(
        x_mat,
        (y_vec, offset_opt, weights_opt),
        (work, wy, q_full, qraux, piv0, k, n_eff),
    ))
}

/// Input bundle for assembling a canonical S3 `"lm"` list [`RVal`].
struct LmAssemblyInput<'a> {
    /// Least-squares [`PivotedQrLsResult`].
    qr: &'a PivotedQrLsResult,
    /// Design matrix column names.
    col_names: Vec<Option<String>>,
    /// Response slice.
    y_vec: &'a [f64],
    /// Optional prior weights slice.
    w_opt: Option<&'a [f64]>,
    /// Optional offset slice.
    off_opt: Option<&'a [f64]>,
    /// Optional term assignment codes.
    assign_opt: Option<Vec<i32>>,
    /// Optional S3 `"terms"` object.
    terms_opt: Option<RVal>,
    /// Optional stored `model.frame`.
    mf_opt: Option<RVal>,
    /// Optional stored design matrix.
    x_opt: Option<RVal>,
}

/// Packages an [`LmAssemblyInput`] into a canonical S3 `"lm"` named `list` [`RVal`].
///
/// # Arguments
/// * `inp` - [`LmAssemblyInput`] bundle.
///
/// # Returns
/// S3 `"lm"` named `list` [`RVal`].
#[must_use]
fn assemble_lm_rval(inp: LmAssemblyInput<'_>) -> RVal {
    let qr = inp.qr;
    let coef_val = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(qr.coefficients.clone()),
        RAttrs {
            names: Some(inp.col_names),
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
        RVal::dbl_vec(qr.effects.iter().copied().map(RDouble::from_f64).collect()),
        RVal::scalar_int(RInteger::from_raw_abi(i32::try_from(qr.rank).unwrap_or(0))),
        RVal::dbl_vec(qr.fitted.iter().copied().map(RDouble::from_f64).collect()),
        RVal::scalar_int(RInteger::from_raw_abi(
            i32::try_from(qr.df_residual).unwrap_or(0),
        )),
        build_qr_list_rval(qr, 1e-7),
        RVal::dbl_vec(inp.y_vec.iter().copied().map(RDouble::from_f64).collect()),
    ];
    let mut names: Vec<Option<String>> = [
        "coefficients",
        "residuals",
        "effects",
        "rank",
        "fitted.values",
        "df.residual",
        "qr",
        "y",
    ]
    .into_iter()
    .map(|s| Some(s.to_owned()))
    .collect();
    if let Some(ws) = inp.w_opt {
        elems.push(RVal::dbl_vec(
            ws.iter().copied().map(RDouble::from_f64).collect(),
        ));
        names.push(Some("weights".to_owned()));
    }
    if let Some(offs) = inp.off_opt {
        elems.push(RVal::dbl_vec(
            offs.iter().copied().map(RDouble::from_f64).collect(),
        ));
        names.push(Some("offset".to_owned()));
    }
    if let Some(asgn) = inp.assign_opt {
        elems.push(RVal::int_vec(
            asgn.into_iter().map(RInteger::from_raw_abi).collect(),
        ));
        names.push(Some("assign".to_owned()));
    }
    for (key, opt_v) in [
        ("terms", inp.terms_opt),
        ("model", inp.mf_opt),
        ("x", inp.x_opt),
    ] {
        if let Some(v) = opt_v {
            elems.push(v);
            names.push(Some(key.to_owned()));
        }
    }
    let attrs = RAttrs {
        names: Some(names),
        class: Some(vec!["lm".to_owned()]),
        ..RAttrs::default()
    };
    RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs,
    }))
}

/// Builds the 4-column `Estimate / Std. Error / t value / Pr(>|t|)` matrix for `summary.lm`.
///
/// # Arguments
/// * `coefs` - Full coefficient vector.
/// * `coef_names` - Parameter names.
/// * `piv` - 0-based active column pivot order.
/// * `cov_u` - Unscaled parameter covariance (`rank x rank`).
/// * `rank_df_sigma` - `(rank, df_res, sigma)`.
///
/// # Returns
/// `(coef_table_rval, active_row_names)`.
#[must_use]
fn build_lm_coef_table(
    coefs: &[RDouble],
    coef_names: &[Option<String>],
    piv: &[usize],
    cov_u: &DenseMatrix,
    rank_df_sigma: (usize, usize, f64),
) -> (RVal, Vec<Option<String>>) {
    let (rank, df_res, sigma) = rank_df_sigma;
    let (mut est_col, mut se_col, mut t_col, mut p_col, mut row_nms) = (
        Vec::with_capacity(rank),
        Vec::with_capacity(rank),
        Vec::with_capacity(rank),
        Vec::with_capacity(rank),
        Vec::with_capacity(rank),
    );
    for j in 0..rank {
        let orig = piv.get(j).copied().unwrap_or(j);
        let est = coefs.get(orig).copied().map_or(0.0, RDouble::to_f64);
        let se = sigma * cov_u.get(j, j).max(0.0).sqrt();
        let tv = est / se;
        let pv = if df_res > 0 && tv.is_finite() {
            2.0 * pt_dist(
                -tv.abs(),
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
        t_col.push(tv);
        p_col.push(pv);
        row_nms.push(coef_names.get(orig).cloned().flatten());
    }
    let mut flat = Vec::with_capacity(rank.saturating_mul(4));
    flat.extend(est_col);
    flat.extend(se_col);
    flat.extend(t_col);
    flat.extend(p_col);
    let col_hdrs = ["Estimate", "Std. Error", "t value", "Pr(>|t|)"]
        .into_iter()
        .map(|s| Some(s.to_owned()))
        .collect();
    let rval = dense_to_rval(
        &dense_with_data(rank, 4, flat),
        Some(vec![Some(row_nms.clone()), Some(col_hdrs)]),
    );
    (rval, row_nms)
}

/// Computes weighted total sum of squares (`TSS`) for [`compute_summary_lm`].
///
/// # Arguments
/// * `resids` - Model residual vector.
/// * `fitted` - Model fitted-value vector.
/// * `weights` - Optional observation weights.
/// * `offsets` - Optional linear-predictor offsets.
/// * `has_int` - `true` when the model includes `(Intercept)`.
///
/// # Returns
/// Centered (if `has_int`) or uncentered weighted `TSS`.
fn compute_lm_tss(
    resids: &[f64],
    fitted: &[f64],
    weights: &[f64],
    offsets: &[f64],
    has_int: bool,
) -> f64 {
    let n = resids.len();
    let y_adj: Vec<f64> = (0..n)
        .map(|i| {
            fitted.get(i).copied().unwrap_or(0.0) + resids.get(i).copied().unwrap_or(0.0)
                - offsets.get(i).copied().unwrap_or(0.0)
        })
        .collect();
    if has_int {
        let w_sum: f64 = if weights.is_empty() {
            usize_f64(n)
        } else {
            weights.iter().copied().sum()
        };
        let y_bar: f64 = (0..n)
            .map(|i| weights.get(i).copied().unwrap_or(1.0) * y_adj.get(i).copied().unwrap_or(0.0))
            .sum::<f64>()
            / w_sum.max(1e-30);
        (0..n)
            .map(|i| {
                weights.get(i).copied().unwrap_or(1.0)
                    * (y_adj.get(i).copied().unwrap_or(0.0) - y_bar).powi(2)
            })
            .sum()
    } else {
        (0..n)
            .map(|i| {
                weights.get(i).copied().unwrap_or(1.0)
                    * y_adj.get(i).copied().unwrap_or(0.0).powi(2)
            })
            .sum()
    }
}

/// Builds the named `c(value, numdf, dendf)` `"fstatistic"` vector for [`compute_summary_lm`].
///
/// # Arguments
/// * `rank` - Fitted design-matrix rank.
/// * `df_int` - Intercept degrees of freedom (`1` or `0`).
/// * `df_res` - Residual degrees of freedom.
/// * `tss` - Weighted total sum of squares.
/// * `rss` - Weighted residual sum of squares.
///
/// # Returns
/// Named 3-element numeric [`RVal`], or [`RVal::Null`] when `rank <= df_int || df_res == 0`.
fn build_lm_fstat_rval(rank: usize, df_int: usize, df_res: usize, tss: f64, rss: f64) -> RVal {
    if rank > df_int && df_res > 0 {
        let (numdf, dendf) = (usize_f64(rank.saturating_sub(df_int)), usize_f64(df_res));
        let f_val = ((tss - rss).max(0.0) / numdf) / (rss / dendf).max(1e-300);
        let f_names = ["value", "numdf", "dendf"]
            .into_iter()
            .map(|s| Some(s.to_owned()))
            .collect();
        let storage = AtomicStorage::Double(vec![
            RDouble::from_f64(f_val),
            RDouble::from_f64(numdf),
            RDouble::from_f64(dendf),
        ]);
        RVal::Atomic(Rc::new(VecBox::new(
            storage,
            RAttrs {
                names: Some(f_names),
                ..RAttrs::default()
            },
        )))
    } else {
        RVal::Null
    }
}

/// Computes S3 `"summary.lm"` (`$coefficients`, `$sigma`, `$df`, `$r.squared`, `$fstatistic`).
///
/// # Arguments
/// * `obj` - Fitted S3 `"lm"` object [`RVal`].
///
/// # Returns
/// S3 `"summary.lm"` named `list` [`RVal`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `obj` is missing required `"lm"` fields.
pub(super) fn compute_summary_lm(obj: &RVal) -> RookResult<RVal> {
    let coefs_rval = lookup_named_list_elem(Some(obj), "coefficients")
        .ok_or_else(|| rt_err("invalid 'lm' object: missing 'coefficients'"))?;
    let mut warns = Vec::new();
    let coefs = to_dbl_vec(coefs_rval, &mut warns)?;
    let coef_names = coefs_rval
        .attrs()
        .and_then(|a| a.names.clone())
        .unwrap_or_else(|| (1..=coefs.len()).map(|i| Some(format!("x{i}"))).collect());
    let (resids, fitted, weights, offsets) = (
        model_f64_field(obj, "residuals"),
        model_f64_field(obj, "fitted.values"),
        model_f64_field(obj, "weights"),
        model_f64_field(obj, "offset"),
    );
    let (rank, df_res) = (
        model_usize_field(obj, "rank"),
        model_usize_field(obj, "df.residual"),
    );
    let qr_obj = lookup_named_list_elem(Some(obj), "qr")
        .ok_or_else(|| rt_err("invalid 'lm' object: missing 'qr'"))?;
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
            .ok_or_else(|| rt_err("missing cov.unscaled in qr"))?,
        &mut warns,
    )?;

    let n = resids.len();
    let rss: f64 = (0..n)
        .map(|i| {
            weights.get(i).copied().unwrap_or(1.0) * resids.get(i).copied().unwrap_or(0.0).powi(2)
        })
        .sum();
    let sigma = if df_res > 0 {
        (rss / usize_f64(df_res)).sqrt()
    } else {
        f64::NAN
    };
    let has_int = coef_names
        .iter()
        .any(|nm| nm.as_deref() == Some("(Intercept)"));
    let df_int = usize::from(has_int);
    let n_eff = if weights.is_empty() {
        n
    } else {
        weights.iter().filter(|&&w| w > 0.0).count()
    };
    let tss = compute_lm_tss(&resids, &fitted, &weights, &offsets, has_int);
    let r_sq = if rank <= df_int || tss <= 0.0 {
        0.0
    } else {
        (1.0_f64 - rss / tss).clamp(0.0, 1.0)
    };
    let adj_r_sq = if df_res > 0 {
        1.0 - (1.0 - r_sq) * usize_f64(n_eff.saturating_sub(df_int)) / usize_f64(df_res)
    } else {
        f64::NAN
    };
    let (ctab_rval, row_nms) =
        build_lm_coef_table(&coefs, &coef_names, &piv, &cov_u, (rank, df_res, sigma));
    let fstat_rval = build_lm_fstat_rval(rank, df_int, df_res, tss, rss);
    let df_vec = RVal::int_vec(
        [rank, df_res, coefs.len()]
            .into_iter()
            .map(|v| RInteger::from_raw_abi(i32::try_from(v).unwrap_or(0)))
            .collect(),
    );
    let names = [
        "residuals",
        "coefficients",
        "sigma",
        "df",
        "r.squared",
        "adj.r.squared",
        "fstatistic",
        "cov.unscaled",
    ]
    .into_iter()
    .map(|s| Some(s.to_owned()))
    .collect();
    let elems = vec![
        RVal::dbl_vec(resids.into_iter().map(RDouble::from_f64).collect()),
        ctab_rval,
        RVal::scalar_dbl(RDouble::from_f64(sigma)),
        df_vec,
        RVal::scalar_dbl(RDouble::from_f64(r_sq)),
        RVal::scalar_dbl(RDouble::from_f64(adj_r_sq)),
        fstat_rval,
        dense_to_rval(&cov_u, Some(vec![Some(row_nms.clone()), Some(row_nms)])),
    ];
    let attrs = RAttrs {
        names: Some(names),
        class: Some(vec!["summary.lm".to_owned()]),
        ..RAttrs::default()
    };
    Ok(RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs,
    })))
}

/// Evaluates `predict.lm(object, newdata, se.fit = FALSE, interval, level = 0.95)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// [`EvalOutput`] containing predicted values, interval matrix, or `se.fit` list.
///
/// # Errors
/// Propagates formula reconstruction or invalid `interval` errors.
pub(super) fn eval_predict_lm_call(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let obj = req_arg(args, "object", 0)?;
    let newdata_opt =
        arg_opt(args, "newdata", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let se_fit = opt_bool_arg(vm, args, "se.fit", usize::MAX, false)?;
    let interval = opt_str_arg_or(args, "interval", usize::MAX, "none")?;
    let level = opt_dbl_arg(args, "level", usize::MAX, 0.95, warns)?
        .first()
        .copied()
        .map_or(0.95, RDouble::to_f64);

    if newdata_opt.is_none() && !se_fit && interval == "none" {
        return Ok(EvalOutput::vis(
            lookup_named_list_elem(Some(obj), "fitted.values")
                .cloned()
                .unwrap_or(RVal::Null),
        ));
    }
    let x_new = extract_prediction_design_matrix(vm, obj, newdata_opt, env_id)?;
    let coefs = to_dbl_vec(
        lookup_named_list_elem(Some(obj), "coefficients")
            .ok_or_else(|| rt_err("missing coefficients in lm object"))?,
        warns,
    )?;
    let qr_obj =
        lookup_named_list_elem(Some(obj), "qr").ok_or_else(|| rt_err("missing qr in lm object"))?;
    let (rank, df_res) = (
        model_usize_field(obj, "rank"),
        model_usize_field(obj, "df.residual"),
    );
    let piv: Vec<usize> = lookup_named_list_elem(Some(qr_obj), "pivot")
        .and_then(|v| to_int_vec(v, warns).ok())
        .map_or_default(|v| {
            v.into_iter()
                .filter_map(RInteger::to_finite_i32)
                .filter_map(|i| usize::try_from(i.saturating_sub(1)).ok())
                .collect()
        });
    let r11_inv = rval_to_dense(
        lookup_named_list_elem(Some(qr_obj), "r11.inv")
            .ok_or_else(|| rt_err("missing r11.inv in qr"))?,
        warns,
    )?;
    let (resids, weights) = (
        model_f64_field(obj, "residuals"),
        model_f64_field(obj, "weights"),
    );
    let rss: f64 = (0..resids.len())
        .map(|i| {
            weights.get(i).copied().unwrap_or(1.0) * resids.get(i).copied().unwrap_or(0.0).powi(2)
        })
        .sum();
    let sigma = if df_res > 0 {
        (rss / usize_f64(df_res)).sqrt()
    } else {
        f64::NAN
    };

    let n_pred = x_new.rows;
    let (mut yhat, mut se_vec) = (Vec::with_capacity(n_pred), Vec::with_capacity(n_pred));
    for i in 0..n_pred {
        let (mut fit_i, mut x_piv) = (0.0_f64, Vec::with_capacity(rank));
        for j in 0..rank {
            let orig = piv.get(j).copied().unwrap_or(j);
            let xij = x_new.get(i, orig);
            fit_i = xij.mul_add(coefs.get(orig).copied().map_or(0.0, RDouble::to_f64), fit_i);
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
        yhat.push(fit_i);
        se_vec.push(sigma * u_sq.sqrt());
    }

    let fit_rval = match interval.as_str() {
        "none" => RVal::dbl_vec(yhat.into_iter().map(RDouble::from_f64).collect()),
        "confidence" | "prediction" => build_lm_interval_matrix(
            yhat,
            &se_vec,
            sigma,
            df_res,
            level,
            interval == "prediction",
        ),
        other => return Err(rt_err(format!("invalid 'interval' argument '{other}'")).into()),
    };

    if se_fit {
        let names = ["fit", "se.fit", "df", "residual.scale"]
            .into_iter()
            .map(|s| Some(s.to_owned()))
            .collect();
        let df_i = RInteger::from_raw_abi(i32::try_from(df_res).unwrap_or(0));
        let elems = vec![
            fit_rval,
            RVal::dbl_vec(se_vec.into_iter().map(RDouble::from_f64).collect()),
            RVal::scalar_int(df_i),
            RVal::scalar_dbl(RDouble::from_f64(sigma)),
        ];
        Ok(EvalOutput::vis(RVal::list_with_names(elems, Some(names))))
    } else {
        Ok(EvalOutput::vis(fit_rval))
    }
}

/// Builds the 3-column (`fit`, `lwr`, `upr`) interval matrix for [`eval_predict_lm_call`].
///
/// # Arguments
/// * `yhat` - Point predictions.
/// * `se_vec` - Standard errors of `yhat`.
/// * `sigma` - Residual standard deviation.
/// * `df_res` - Residual degrees of freedom.
/// * `level` - Confidence/prediction coverage level (e.g. `0.95`).
/// * `is_pred` - `true` for prediction intervals, `false` for confidence intervals.
///
/// # Returns
/// `n x 3` dense numeric matrix [`RVal`].
fn build_lm_interval_matrix(
    yhat: Vec<f64>,
    se_vec: &[f64],
    sigma: f64,
    df_res: usize,
    level: f64,
    is_pred: bool,
) -> RVal {
    let n_pred = yhat.len();
    let t_crit = qt_dist(
        f64::midpoint(1.0, level),
        usize_f64(df_res),
        None,
        TailSide::Lower,
        ProbScale::Linear,
    );
    let (mut flat, mut lwr, mut upr) = (
        Vec::with_capacity(n_pred.saturating_mul(3)),
        Vec::with_capacity(n_pred),
        Vec::with_capacity(n_pred),
    );
    for (&yh, &sef) in yhat.iter().zip(se_vec.iter()) {
        let half = t_crit * if is_pred { sigma.hypot(sef) } else { sef };
        lwr.push(yh - half);
        upr.push(yh + half);
    }
    flat.extend(yhat);
    flat.extend(lwr);
    flat.extend(upr);
    let col_hdrs = ["fit", "lwr", "upr"]
        .into_iter()
        .map(|s| Some(s.to_owned()))
        .collect();
    dense_to_rval(
        &dense_with_data(n_pred, 3, flat),
        Some(vec![None, Some(col_hdrs)]),
    )
}

/// Evaluates `lm(formula, data, subset, weights, na.action, ..., model = TRUE, x = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// S3 `"lm"` [`EvalOutput`].
///
/// # Errors
/// Propagates formula, missing response, or `QR` fitting errors.
fn eval_lm_formula_call(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let f_val = coerce_to_formula(req_arg(args, "formula", 0)?, env_id)?;
    let mut mf_args = vec![(Some("formula".to_owned()), f_val.clone())];
    for (tag, pos) in [
        ("data", 1),
        ("subset", 2),
        ("weights", 3),
        ("na.action", 4),
        ("offset", usize::MAX),
    ] {
        if let Some(v) = arg_opt(args, tag, pos) {
            mf_args.push((Some(tag.to_owned()), v.clone()));
        }
    }
    let (mf, spec) = build_model_frame_and_spec(vm, &mf_args, env_id)?;
    if spec.response_expr.is_none() {
        return Err(rt_err("'lm' requires a two-sided formula with a response").into());
    }
    let contr_arg = arg_opt(args, "contrasts", usize::MAX)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let (x_mat, col_names, assign) = build_design_matrix_from_frame(&spec, &mf, contr_arg)?;
    let y_raw = as_data_frame_list(&mf)
        .and_then(|lb| lb.elems.first())
        .unwrap_or(&RVal::Null);
    let y_vec: Vec<f64> = to_dbl_vec(y_raw, warns)?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    let w_opt =
        lookup_named_list_elem(Some(&mf), "(weights)").map(|_| model_f64_field(&mf, "(weights)"));
    let off_opt =
        lookup_named_list_elem(Some(&mf), "(offset)").map(|_| model_f64_field(&mf, "(offset)"));
    let keep_x = opt_bool_arg(vm, args, "x", usize::MAX, false)?;
    let keep_model = opt_bool_arg(vm, args, "model", usize::MAX, true)?;
    let qr = solve_pivoted_weighted_qr(&x_mat, &y_vec, w_opt.as_deref(), off_opt.as_deref(), 1e-7)?;
    let x_stored = keep_x.then(|| wrap_design_matrix_rval(&x_mat, &col_names, &assign));
    Ok(EvalOutput::vis(assemble_lm_rval(LmAssemblyInput {
        qr: &qr,
        col_names: col_names.into_iter().map(Some).collect(),
        y_vec: &y_vec,
        w_opt: w_opt.as_deref(),
        off_opt: off_opt.as_deref(),
        assign_opt: Some(assign),
        terms_opt: Some(spec.to_terms_rval(&f_val)),
        mf_opt: keep_model.then_some(mf),
        x_opt: x_stored,
    })))
}

/// Evaluates `lm`, `lm.fit`, `lm.wfit`, `summary.lm`, `print.lm`, `print.summary.lm`, and `predict.lm`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Linear model builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates rank, conformability, or formula errors.
pub fn eval_lm_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    match name {
        "lm.fit" | "lm.wfit" => {
            let mut xt = extract_numeric_table(req_arg(args, "x", 0)?, warns)?;
            let raw_cnames = xt.colnames.take();
            let x_mat = xt.into_dense_matrix();
            let y_vec: Vec<f64> = req_dbl_arg(args, "y", 1, warns)?
                .into_iter()
                .map(RDouble::to_f64)
                .collect();
            let (w_opt, off_pos) = if name == "lm.wfit" {
                (
                    Some(
                        req_dbl_arg(args, "w", 2, warns)?
                            .into_iter()
                            .map(RDouble::to_f64)
                            .collect::<Vec<_>>(),
                    ),
                    3,
                )
            } else {
                (None, 2)
            };
            let off_opt: Option<Vec<f64>> = match arg_opt(args, "offset", off_pos)
                .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            {
                Some(ov) => Some(
                    to_dbl_vec(ov, warns)?
                        .into_iter()
                        .map(RDouble::to_f64)
                        .collect(),
                ),
                None => None,
            };
            let tol = opt_dbl_arg(args, "tol", usize::MAX, 1e-7, warns)?
                .first()
                .copied()
                .map_or(1e-7, RDouble::to_f64);
            let qr = solve_pivoted_weighted_qr(
                &x_mat,
                &y_vec,
                w_opt.as_deref(),
                off_opt.as_deref(),
                tol,
            )?;
            let col_names = raw_cnames
                .unwrap_or_else(|| (1..=x_mat.cols).map(|i| Some(format!("x{i}"))).collect());
            Ok(EvalOutput::vis(assemble_lm_rval(LmAssemblyInput {
                qr: &qr,
                col_names,
                y_vec: &y_vec,
                w_opt: w_opt.as_deref(),
                off_opt: off_opt.as_deref(),
                assign_opt: None,
                terms_opt: None,
                mf_opt: None,
                x_opt: None,
            })))
        }
        "lm" => eval_lm_formula_call(vm, args, env_id, warns),
        "summary.lm" => Ok(EvalOutput::vis(compute_summary_lm(req_arg(
            args, "object", 0,
        )?)?)),
        "print.lm" => {
            let obj = args.first().map_or(RVal::Null, |(_, v)| v.clone());
            if let Some(coefs) = lookup_named_list_elem(Some(&obj), "coefficients") {
                let _ = writeln!(vm.stdout, "Coefficients:\n{}", format_rval_for_print(coefs));
            }
            Ok(EvalOutput::invis(obj))
        }
        "print.summary.lm" => {
            let obj = args.first().map_or(RVal::Null, |(_, v)| v.clone());
            if let Some(ct) = lookup_named_list_elem(Some(&obj), "coefficients") {
                let _ = writeln!(vm.stdout, "Coefficients:\n{}", format_rval_for_print(ct));
            }
            let r2 = model_f64_field(&obj, "r.squared")
                .first()
                .copied()
                .unwrap_or(0.0);
            let ar2 = model_f64_field(&obj, "adj.r.squared")
                .first()
                .copied()
                .unwrap_or(0.0);
            let sig = model_f64_field(&obj, "sigma")
                .first()
                .copied()
                .unwrap_or(0.0);
            let _ = writeln!(
                vm.stdout,
                "Residual standard error: {sig:.4}, Multiple R-squared: {r2:.4}, Adjusted R-squared: {ar2:.4}"
            );
            Ok(EvalOutput::invis(obj))
        }
        _ => eval_predict_lm_call(vm, args, env_id, warns),
    }
}
