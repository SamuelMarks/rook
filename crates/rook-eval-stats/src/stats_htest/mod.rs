// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Classical `"htest"` hypothesis test suite and `kmeans` clustering builtins.

/// Rank/distribution nonparametric tests (`wilcox`, `ks`, `chisq`, `fisher`, `shapiro`) and `kmeans`.
///
pub mod nonparametric_cluster;
/// Parametric `"htest"` builtins (`t.test`, `var.test`, `prop.test`, `binom.test`, `cor.test`).
///
pub mod parametric;

pub use nonparametric_cluster::{
    eval_chisq_test, eval_fisher_test, eval_kmeans, eval_ks_test, eval_print_kmeans,
    eval_shapiro_test, eval_wilcox_test,
};
pub use parametric::{eval_binom_test, eval_cor_test, eval_prop_test, eval_t_test, eval_var_test};

use crate::stats_builtins::{arg_opt, opt_dbl_arg, req_arg};
use crate::stats_models::{build_model_frame_and_spec, coerce_to_formula, usize_f64};
use core::fmt::Write as _;
use rook_core::{ProbScale, RDouble, TailSide};
use rook_error::RookResult;
use rook_eval_core::coerce::{to_chr_vec, to_dbl_vec};
use rook_eval_core::core_types::as_data_frame_list;
use rook_eval_core::value::{
    AtomicStorage, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err,
};
use rook_eval_core::vm::{S3ActiveContext, Vm};
use rook_eval_data::relational::coerce_to_factor_parts;
use rook_rt_linalg::DenseMatrix;
use rook_rt_stats::{lchoose_fn, pnorm, qnorm};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Directional alternative hypothesis shared across the `"htest"` suite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AltHypothesis {
    /// `"two.sided"` (`theta != theta0`).
    TwoSided,
    /// `"less"` (`theta < theta0`).
    Less,
    /// `"greater"` (`theta > theta0`).
    Greater,
}

impl AltHypothesis {
    /// Parses an R `alternative` string (`"two.sided"`, `"less"`, `"greater"`, or unambiguous prefix).
    ///
    /// # Arguments
    /// * `s` - Alternative specification string.
    ///
    /// # Returns
    /// Parsed [`AltHypothesis`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Runtime`] on unrecognized alternative strings.
    pub fn from_r_str(s: &str) -> RookResult<Self> {
        if !s.is_empty() && "two.sided".starts_with(s) {
            Ok(Self::TwoSided)
        } else if !s.is_empty() && "less".starts_with(s) {
            Ok(Self::Less)
        } else if !s.is_empty() && "greater".starts_with(s) {
            Ok(Self::Greater)
        } else {
            Err(rt_err(format!(
                "'alternative' must be one of \"two.sided\", \"less\", \"greater\", got '{s}'"
            )))
        }
    }

    /// Canonical R string representation.
    ///
    /// # Returns
    /// `"two.sided"`, `"less"`, or `"greater"`.
    #[must_use]
    pub const fn as_r_str(self) -> &'static str {
        match self {
            Self::TwoSided => "two.sided",
            Self::Less => "less",
            Self::Greater => "greater",
        }
    }
}

/// Structured specification for building an S3 `"htest"` result list.
pub struct HtestSpec {
    /// Named test statistic (`Some(("t", val))`, `None` for `fisher.test`).
    pub statistic: Option<(&'static str, f64)>,
    /// Optional named parameter vector (`vec![("df", 18.0)]`).
    pub parameters: Vec<(&'static str, f64)>,
    /// Computed $p$-value in `[0, 1]`.
    pub p_value: f64,
    /// Optional `(lower, upper, conf_level)` confidence interval.
    pub conf_int: Option<(f64, f64, f64)>,
    /// Optional named point estimates (`vec![("mean of x", 1.2)]`).
    pub estimates: Vec<(&'static str, f64)>,
    /// Optional named null-hypothesis parameter (`Some(("mean", 0.0))`).
    pub null_value: Option<(&'static str, f64)>,
    /// Optional directional alternative.
    pub alternative: Option<AltHypothesis>,
    /// Human-readable test method title.
    pub method: String,
    /// Data description string.
    pub data_name: String,
    /// Extra named components (`observed`, `expected`, `residuals` in `chisq.test`).
    pub extras: Vec<(&'static str, RVal)>,
}

/// Constructs a named `double` vector [`RVal`] from `(name, f64)` pairs.
///
/// # Arguments
/// * `pairs` - `(label, value)` slice.
///
/// # Returns
/// Named `double` [`RVal`].
#[must_use]
fn named_f64_vec(pairs: &[(&str, f64)]) -> RVal {
    let vals = pairs.iter().map(|&(_, v)| RDouble::from_f64(v)).collect();
    let names = pairs.iter().map(|&(k, _)| Some(k.to_owned())).collect();
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(vals),
        RAttrs {
            names: Some(names),
            ..RAttrs::default()
        },
    )))
}

/// Assembles a canonical S3 `"htest"` list [`RVal`] from an [`HtestSpec`].
///
/// # Arguments
/// * `spec` - Populated [`HtestSpec`].
///
/// # Returns
/// S3 `"htest"` list [`RVal`].
#[must_use]
pub fn build_htest_rval(spec: HtestSpec) -> RVal {
    let (mut elems, mut names) = (Vec::new(), Vec::new());
    if let Some((lbl, val)) = spec.statistic {
        elems.push(named_f64_vec(&[(lbl, val)]));
        names.push(Some("statistic".to_owned()));
    }
    if !spec.parameters.is_empty() {
        elems.push(named_f64_vec(&spec.parameters));
        names.push(Some("parameter".to_owned()));
    }
    elems.push(RVal::scalar_dbl(RDouble::from_f64(
        spec.p_value.clamp(0.0, 1.0),
    )));
    names.push(Some("p.value".to_owned()));
    if let Some((lo, hi, level)) = spec.conf_int {
        let mut custom = BTreeMap::new();
        custom.insert(
            "conf.level".to_owned(),
            RVal::scalar_dbl(RDouble::from_f64(level)),
        );
        let storage = AtomicStorage::Double(vec![RDouble::from_f64(lo), RDouble::from_f64(hi)]);
        elems.push(RVal::Atomic(Rc::new(VecBox::new(
            storage,
            RAttrs {
                custom,
                ..RAttrs::default()
            },
        ))));
        names.push(Some("conf.int".to_owned()));
    }
    if !spec.estimates.is_empty() {
        elems.push(named_f64_vec(&spec.estimates));
        names.push(Some("estimate".to_owned()));
    }
    if let Some((nlbl, nval)) = spec.null_value {
        elems.push(named_f64_vec(&[(nlbl, nval)]));
        names.push(Some("null.value".to_owned()));
    }
    if let Some(alt) = spec.alternative {
        elems.push(RVal::scalar_str(alt.as_r_str()));
        names.push(Some("alternative".to_owned()));
    }
    elems.push(RVal::scalar_str(spec.method));
    names.push(Some("method".to_owned()));
    elems.push(RVal::scalar_str(spec.data_name));
    names.push(Some("data.name".to_owned()));
    for (ek, ev) in spec.extras {
        elems.push(ev);
        names.push(Some(ek.to_owned()));
    }
    let attrs = RAttrs {
        names: Some(names),
        class: Some(vec!["htest".to_owned()]),
        ..RAttrs::default()
    };
    RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs,
    }))
}

/// Filters finite `f64` observations from an [`RVal`] (omitting `NA`/`NaN`).
///
/// # Arguments
/// * `val` - Input numeric vector [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Finite `Vec<f64>`.
///
/// # Errors
/// Propagates numeric coercion errors.
pub(super) fn collect_finite_sample(
    val: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<Vec<f64>> {
    Ok(to_dbl_vec(val, warns)?
        .into_iter()
        .filter(|d| !d.is_na_or_nan() && d.to_f64().is_finite())
        .map(RDouble::to_f64)
        .collect())
}

/// Extracts complete finite pairs `(xs, ys)` from two equal-length vectors.
///
/// # Arguments
/// * `x_val` - First vector [`RVal`].
/// * `y_val` - Second vector [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `(xs, ys)` complete finite vectors.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `x` and `y` lengths differ.
pub(super) fn collect_complete_pairs(
    x_val: &RVal,
    y_val: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<(Vec<f64>, Vec<f64>)> {
    let (xd, yd) = (to_dbl_vec(x_val, warns)?, to_dbl_vec(y_val, warns)?);
    if xd.len() != yd.len() {
        return Err(rt_err("'x' and 'y' must have the same length"));
    }
    let (mut xs, mut ys) = (Vec::with_capacity(xd.len()), Vec::with_capacity(yd.len()));
    for (a, b) in xd.into_iter().zip(yd) {
        if !a.is_na_or_nan()
            && !b.is_na_or_nan()
            && a.to_f64().is_finite()
            && b.to_f64().is_finite()
        {
            xs.push(a.to_f64());
            ys.push(b.to_f64());
        }
    }
    Ok((xs, ys))
}

/// Parses and validates `conf.level` in `(0, 1)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `pos` - Positional slot (`usize::MAX` for tag-only).
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Confidence level `f64`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `conf.level` is outside `(0, 1)`.
pub(super) fn parse_conf_level(
    args: &[(Option<String>, RVal)],
    pos: usize,
    warns: &mut Vec<&'static str>,
) -> RookResult<f64> {
    let level = opt_dbl_arg(args, "conf.level", pos, 0.95, warns)?
        .first()
        .copied()
        .map_or(0.95, RDouble::to_f64);
    if !level.is_finite() || level <= 0.0 || level >= 1.0 {
        return Err(rt_err(
            "'conf.level' must be a single number between 0 and 1",
        ));
    }
    Ok(level)
}

/// Cross-tabulates two equal-length R vectors `(x, y)` into an $R \times C$ [`DenseMatrix`].
///
/// # Arguments
/// * `x_val` - Row grouping vector.
/// * `y_val` - Column grouping vector.
///
/// # Returns
/// $R \times C$ count [`DenseMatrix`] (`R >= 2`, `C >= 2`).
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if lengths differ or either factor has `< 2` levels.
pub(super) fn cross_tabulate_two_vectors(x_val: &RVal, y_val: &RVal) -> RookResult<DenseMatrix> {
    let (fx, fy) = (
        coerce_to_factor_parts(x_val)?,
        coerce_to_factor_parts(y_val)?,
    );
    if fx.codes.len() != fy.codes.len() {
        return Err(rt_err("'x' and 'y' must have the same length"));
    }
    let (nr, nc) = (fx.levels.len(), fy.levels.len());
    if nr < 2 || nc < 2 {
        return Err(rt_err("'x' and 'y' must have at least 2 levels"));
    }
    let mut tbl = DenseMatrix::zeros(nr, nc);
    for (cx, cy) in fx.codes.into_iter().zip(fy.codes) {
        if let (Some(ix), Some(iy)) = (cx.to_finite_i32(), cy.to_finite_i32()) {
            let r = usize::try_from(ix.saturating_sub(1)).unwrap_or(0);
            let c = usize::try_from(iy.saturating_sub(1)).unwrap_or(0);
            tbl.set(r, c, tbl.get(r, c) + 1.0);
        }
    }
    Ok(tbl)
}

/// Counts tied-group multiplicities `> 1` in a finite `f64` slice and returns `sum(t^3 - t)`.
///
/// # Arguments
/// * `vals` - Unsorted finite `f64` slice.
///
/// # Returns
/// `(tie_cube_sum, has_ties)`.
#[must_use]
pub(super) fn tie_correction_sum(vals: &[f64]) -> (f64, bool) {
    let mut sorted = vals.to_vec();
    sorted.sort_by(f64::total_cmp);
    let (mut sum_t3, mut has_ties, mut i) = (0.0_f64, false, 0_usize);
    while i < sorted.len() {
        let v0 = sorted.get(i).copied().unwrap_or(0.0);
        let mut j = i.saturating_add(1);
        while j < sorted.len() && (sorted.get(j).copied().unwrap_or(0.0) - v0).abs() == 0.0 {
            j = j.saturating_add(1);
        }
        let len = j.saturating_sub(i);
        if len > 1 {
            has_ties = true;
            let tf = usize_f64(len);
            sum_t3 += (tf * tf).mul_add(tf, -tf);
        }
        i = j;
    }
    (sum_t3, has_ties)
}

/// Evaluates the asymptotic two-sided Kolmogorov distribution survival probability $1 - K(z)$.
///
/// # Arguments
/// * `z` - Scaled KS statistic $\sqrt{n_{\text{eff}}} D \ge 0$.
///
/// # Returns
/// Two-sided $p$-value in `[0, 1]`.
#[must_use]
pub(super) fn kolmogorov_two_sided_surv(z: f64) -> f64 {
    if z <= 0.05 {
        return 1.0;
    }
    if z >= 6.5 {
        return 0.0;
    }
    let mut sum = 0.0_f64;
    for k in 1_u32..=100 {
        let kf = f64::from(k);
        let term = (-2.0 * kf * kf * z * z).exp();
        sum += if (k & 1) == 1 { term } else { -term };
        if term <= 1e-16 {
            break;
        }
    }
    (2.0 * sum).clamp(0.0, 1.0)
}

/// Evaluates a polynomial via Horner's rule (`coeffs` ordered highest degree first).
///
/// # Arguments
/// * `coeffs` - Polynomial coefficients from highest degree to constant term.
/// * `x` - Evaluation point.
///
/// # Returns
/// Evaluated polynomial value.
#[must_use]
fn horner_desc(coeffs: &[f64], x: f64) -> f64 {
    coeffs.iter().fold(0.0_f64, |acc, &c| acc.mul_add(x, c))
}

/// Computes Royston AS R94 antisymmetric order-statistic weights `a` for `n >= 4`.
///
/// # Arguments
/// * `n` - Sample size (`4..=5000`).
///
/// # Returns
/// Weight vector `a_weights` of length `n`.
#[must_use]
fn compute_shapiro_weights(n: usize) -> Vec<f64> {
    let nf = usize_f64(n);
    let m_ord: Vec<f64> = (1..=n)
        .map(|i| {
            qnorm(
                (usize_f64(i) - 0.375) / (nf + 0.25),
                0.0,
                1.0,
                TailSide::Lower,
                ProbScale::Linear,
            )
        })
        .collect();
    let m_norm = m_ord.iter().map(|&v| v * v).sum::<f64>().sqrt();
    let inv_sqrt_n = 1.0 / nf.sqrt();
    let m_last = m_ord.last().copied().unwrap_or(0.0);
    let c1 = [
        -2.706_056,
        4.434_685,
        -2.071_19,
        -0.147_981,
        0.221_157,
        m_last / m_norm,
    ];
    let a_n = horner_desc(&c1, inv_sqrt_n);
    let mut a_weights = vec![0.0_f64; n];
    let _ = a_weights.get_mut(n.saturating_sub(1)).map(|s| *s = a_n);
    let _ = a_weights.first_mut().map(|s| *s = -a_n);
    if n <= 5 {
        let num_p = (2.0 * m_last).mul_add(-m_last, m_norm * m_norm);
        let scale = (num_p / (2.0 * a_n).mul_add(-a_n, 1.0)).max(1e-30).sqrt();
        for i in 1..n.saturating_sub(1) {
            let mi = m_ord.get(i).copied().unwrap_or(0.0);
            let _ = a_weights.get_mut(i).map(|s| *s = mi / scale);
        }
    } else {
        let m_nm1 = m_ord.get(n.saturating_sub(2)).copied().unwrap_or(0.0);
        let c2 = [
            -3.582_633,
            5.682_633,
            -1.752_461,
            -0.293_762,
            0.042_981,
            m_nm1 / m_norm,
        ];
        let a_nm1 = horner_desc(&c2, inv_sqrt_n);
        let _ = a_weights.get_mut(n.saturating_sub(2)).map(|s| *s = a_nm1);
        let _ = a_weights.get_mut(1).map(|s| *s = -a_nm1);
        let m_sq_pair = m_nm1.mul_add(m_nm1, m_last * m_last);
        let a_sq_pair = a_nm1.mul_add(a_nm1, a_n * a_n);
        let num_phi = m_norm.mul_add(m_norm, -2.0 * m_sq_pair);
        let scale = (num_phi / 2.0_f64.mul_add(-a_sq_pair, 1.0).max(1e-12))
            .max(1e-30)
            .sqrt();
        for i in 2..n.saturating_sub(2) {
            let mi = m_ord.get(i).copied().unwrap_or(0.0);
            let _ = a_weights.get_mut(i).map(|s| *s = mi / scale);
        }
    }
    a_weights
}

/// Computes Royston (1992 / 1995 AS R94) clean-room Shapiro-Wilk `(W, p_value)` for $3 \le n \le 5000$.
///
/// # Arguments
/// * `sample` - Finite sample of length `3..=5000`.
///
/// # Returns
/// `(w_stat, p_value)`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `sample.len()` is outside `3..=5000` or constant.
pub(super) fn shapiro_wilk_royston(sample: &[f64]) -> RookResult<(f64, f64)> {
    let n = sample.len();
    if !(3..=5000).contains(&n) {
        return Err(rt_err("sample size must be between 3 and 5000"));
    }
    let mut x = sample.to_vec();
    x.sort_by(f64::total_cmp);
    if x.last().copied().unwrap_or(0.0) - x.first().copied().unwrap_or(0.0) <= 0.0 {
        return Err(rt_err("all 'x' values are identical"));
    }
    let nf = usize_f64(n);
    let mean = x.iter().copied().sum::<f64>() / nf;
    let ss: f64 = x.iter().map(|&xi| (xi - mean) * (xi - mean)).sum();
    if n == 3 {
        let num = core::f64::consts::FRAC_1_SQRT_2
            * (x.get(2).copied().unwrap_or(0.0) - x.first().copied().unwrap_or(0.0));
        let w = ((num * num) / ss).clamp(0.75, 1.0);
        let angle = w.sqrt().clamp(-1.0, 1.0).acos();
        let p = (6.0 / core::f64::consts::PI)
            .mul_add(-(angle - 0.75_f64.sqrt().acos()), 1.0)
            .clamp(0.0, 1.0);
        return Ok((w, p));
    }
    let a_weights = compute_shapiro_weights(n);
    let a_norm = a_weights.iter().map(|&a| a * a).sum::<f64>().sqrt();
    let dot_ax: f64 = a_weights
        .iter()
        .zip(x.iter())
        .map(|(&a, &xi)| (a / a_norm) * xi)
        .sum();
    let w_stat = ((dot_ax * dot_ax) / ss).clamp(1e-15, 1.0);
    let one_m_w = (1.0 - w_stat).max(1e-15);
    let (y_tr, mu_z, sd_z) = if n <= 11 {
        let raw = (horner_desc(&[0.459, -2.273], nf) - one_m_w.ln()).max(1e-15);
        let mu = horner_desc(&[-0.000_671_4, 0.025_054, -0.399_78, 0.544], nf);
        let sd = horner_desc(&[-0.002_032_2, 0.062_767, -0.778_57, 1.382_2], nf).exp();
        (-raw.ln(), mu, sd)
    } else {
        let ln_n = nf.ln();
        let mu = horner_desc(&[0.003_891_5, -0.083_751, -0.310_82, -1.586_1], ln_n);
        let sd = horner_desc(&[0.003_030_2, -0.082_676, -0.480_3], ln_n).exp();
        (one_m_w.ln(), mu, sd)
    };
    Ok((
        w_stat,
        pnorm(
            (y_tr - mu_z) / sd_z,
            0.0,
            1.0,
            TailSide::Upper,
            ProbScale::Linear,
        ),
    ))
}

/// Evaluates exact hypergeometric log-weights over $j \in [lo..=hi]$ for a $2 \times 2$ table.
///
/// # Arguments
/// * `r1` - Row 1 total (`a + b`).
/// * `r2` - Row 2 total (`c + d`).
/// * `col1` - Column 1 total (`a + c`).
/// * `lo` - Minimum support `max(0, col1 - r2)`.
/// * `hi` - Maximum support `min(r1, col1)`.
/// * `log_or` - Natural logarithm of hypothesized odds ratio $\ln \psi$.
///
/// # Returns
/// Normalized probability vector for $j = lo \dots hi$.
#[must_use]
pub(super) fn fisher_hyper_probs(
    r1: usize,
    r2: usize,
    col1: usize,
    lo: usize,
    hi: usize,
    log_or: f64,
) -> Vec<f64> {
    let (r1_f, r2_f) = (usize_f64(r1), usize_f64(r2));
    let mut log_w = Vec::with_capacity(hi.saturating_sub(lo).saturating_add(1));
    let mut max_lw = f64::NEG_INFINITY;
    for j in lo..=hi {
        let (jf, kf) = (usize_f64(j), usize_f64(col1.saturating_sub(j)));
        let lw = jf.mul_add(log_or, lchoose_fn(r1_f, jf).0 + lchoose_fn(r2_f, kf).0);
        max_lw = max_lw.max(lw);
        log_w.push(lw);
    }
    let mut probs: Vec<f64> = log_w.into_iter().map(|lw| (lw - max_lw).exp()).collect();
    let total: f64 = probs.iter().copied().sum();
    for p in &mut probs {
        *p /= total;
    }
    probs
}

/// Solves a monotone increasing root of `eval_fn(log_or) == target` via bisection.
///
/// # Arguments
/// * `target` - Target value.
/// * `eval_fn` - Monotone increasing function of `log_or`.
///
/// # Returns
/// Odds ratio $\exp(\text{log\_or}) \in (0, \infty)$.
#[must_use]
pub(super) fn solve_fisher_log_or(target: f64, eval_fn: &dyn Fn(f64) -> f64) -> f64 {
    let (mut lo, mut hi) = (-25.0_f64, 25.0_f64);
    for _ in 0..64 {
        let mid = f64::midpoint(lo, hi);
        if eval_fn(mid) < target {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    f64::midpoint(lo, hi).exp()
}

/// Squared Euclidean distance between row `row_i` of `data` and row `c_idx` of `centers`.
///
/// # Arguments
/// * `data` - `n x p` observation [`DenseMatrix`].
/// * `row_i` - Zero-based observation row index.
/// * `centers` - `k x p` centroid [`DenseMatrix`].
/// * `c_idx` - Zero-based centroid row index.
///
/// # Returns
/// Non-negative squared Euclidean distance.
#[must_use]
pub(super) fn sq_dist_row_center(
    data: &DenseMatrix,
    row_i: usize,
    centers: &DenseMatrix,
    c_idx: usize,
) -> f64 {
    let mut acc = 0.0_f64;
    for col in 0..data.cols {
        let d = data.get(row_i, col) - centers.get(c_idx, col);
        acc = d.mul_add(d, acc);
    }
    acc
}

/// Finds index `c in 0..centers.rows` minimizing squared Euclidean distance to `data[row_i, :]`.
///
/// # Arguments
/// * `data` - `n x p` observation [`DenseMatrix`].
/// * `row_i` - Zero-based observation row index.
/// * `centers` - `k x p` centroid [`DenseMatrix`].
///
/// # Returns
/// Nearest centroid index in `0..centers.rows`.
#[must_use]
pub(super) fn nearest_center_idx(data: &DenseMatrix, row_i: usize, centers: &DenseMatrix) -> usize {
    let (mut best_c, mut best_d2) = (0_usize, f64::INFINITY);
    for c in 0..centers.rows {
        let d2 = sq_dist_row_center(data, row_i, centers, c);
        if d2 < best_d2 {
            best_d2 = d2;
            best_c = c;
        }
    }
    best_c
}

/// Recomputes all `k` cluster means from scratch (`Lloyd` / initialization pass).
///
/// # Arguments
/// * `data` - `n x p` observation [`DenseMatrix`].
/// * `cluster` - Zero-based cluster assignment per observation.
/// * `sizes` - Cluster cardinalities (`len == k`).
/// * `centers` - Mutable `k x p` centroid [`DenseMatrix`] updated in place.
pub(super) fn recompute_batch_centers(
    data: &DenseMatrix,
    cluster: &[usize],
    sizes: &[usize],
    centers: &mut DenseMatrix,
) {
    let (k, p) = (centers.rows, data.cols);
    let mut sums = DenseMatrix::zeros(k, p);
    for (i, &c) in cluster.iter().enumerate() {
        for col in 0..p {
            sums.set(c, col, sums.get(c, col) + data.get(i, col));
        }
    }
    for c in 0..k {
        let sz = sizes.get(c).copied().unwrap_or(0);
        if sz > 0 {
            let inv = 1.0 / usize_f64(sz);
            for col in 0..p {
                centers.set(c, col, sums.get(c, col) * inv);
            }
        }
    }
}

/// Incrementally updates `centers` and `sizes` when observation `row_i` transfers from `c1` to `c2`.
///
/// # Arguments
/// * `data` - `n x p` observation [`DenseMatrix`].
/// * `row_i` - Transferred observation row index.
/// * `c1` - Source cluster index.
/// * `c2` - Destination cluster index.
/// * `sizes` - Mutable cluster sizes slice.
/// * `centers` - Mutable `k x p` centroid [`DenseMatrix`].
pub(super) fn update_centers_transfer(
    data: &DenseMatrix,
    row_i: usize,
    c1: usize,
    c2: usize,
    sizes: &mut [usize],
    centers: &mut DenseMatrix,
) {
    let (n1, n2) = (
        sizes.get(c1).copied().unwrap_or(2),
        sizes.get(c2).copied().unwrap_or(0),
    );
    let (n1_new, n2_new) = (n1.saturating_sub(1), n2.saturating_add(1));
    let _ = sizes.get_mut(c1).map(|s| *s = n1_new);
    let _ = sizes.get_mut(c2).map(|s| *s = n2_new);
    let (n1_f, n1_new_f, n2_f, n2_new_f) = (
        usize_f64(n1),
        usize_f64(n1_new),
        usize_f64(n2),
        usize_f64(n2_new),
    );
    for col in 0..data.cols {
        let xij = data.get(row_i, col);
        centers.set(c1, col, n1_f.mul_add(centers.get(c1, col), -xij) / n1_new_f);
        centers.set(c2, col, n2_f.mul_add(centers.get(c2, col), xij) / n2_new_f);
    }
}

/// Executes one optimal-transfer (`OPTRA`) Hartigan-Wong sweep across all `n` observations.
///
/// # Arguments
/// * `data` - `n x p` observation [`DenseMatrix`].
/// * `cluster` - Mutable zero-based cluster assignment slice.
/// * `sizes` - Mutable cluster sizes slice.
/// * `centers` - Mutable `k x p` centroid [`DenseMatrix`].
///
/// # Returns
/// `true` if at least one observation changed cluster assignment.
pub(super) fn hartigan_wong_pass(
    data: &DenseMatrix,
    cluster: &mut [usize],
    sizes: &mut [usize],
    centers: &mut DenseMatrix,
) -> bool {
    let mut moved = false;
    for i in 0..data.rows {
        let c1 = cluster.get(i).copied().unwrap_or(0);
        let n1 = sizes.get(c1).copied().unwrap_or(0);
        if n1 <= 1 {
            continue;
        }
        let n1_f = usize_f64(n1);
        let (mut best_dst, mut best_cost) = (
            c1,
            (n1_f / (n1_f - 1.0)) * sq_dist_row_center(data, i, centers, c1),
        );
        for c2 in 0..centers.rows {
            if c2 == c1 {
                continue;
            }
            let n2_f = usize_f64(sizes.get(c2).copied().unwrap_or(0));
            let r2_cost = (n2_f / (n2_f + 1.0)) * sq_dist_row_center(data, i, centers, c2);
            if r2_cost + 1e-14 < best_cost {
                best_cost = r2_cost;
                best_dst = c2;
            }
        }
        if best_dst != c1 {
            moved = true;
            update_centers_transfer(data, i, c1, best_dst, sizes, centers);
            let _ = cluster.get_mut(i).map(|s| *s = best_dst);
        }
    }
    moved
}

/// Evaluates `print.htest(x, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Invisible [`EvalOutput`] returning `x`.
pub fn eval_print_htest(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> EvalOutput {
    let obj = args.first().map_or(RVal::Null, |(_, v)| v.clone());
    if let RVal::List(lb) = &obj
        && let Some(nms) = &lb.attrs.names
    {
        let find_f = |k: &str| {
            nms.iter()
                .position(|n| n.as_deref() == Some(k))
                .and_then(|idx| lb.elems.get(idx))
        };
        if let Some(m) = find_f("method")
            .and_then(|v| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
        {
            let _ = writeln!(vm.stdout, "\n\t{m}\n");
        }
        if let Some(dn) = find_f("data.name")
            .and_then(|v| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
        {
            let _ = writeln!(vm.stdout, "data:  {dn}");
        }
        if let Some(pv) = find_f("p.value")
            .and_then(|v| to_dbl_vec(v, &mut Vec::new()).ok())
            .and_then(|v| v.first().copied())
        {
            let _ = writeln!(vm.stdout, "p-value = {:.5}", pv.to_f64());
        }
    }
    EvalOutput::invis(obj)
}

/// Splits a 2-level `y ~ group` formula and delegates to `t.test`, `wilcox.test`, or `var.test`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Formula method name (`"t.test.formula"`, `"wilcox.test.formula"`, `"var.test.formula"`).
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// S3 `"htest"` [`EvalOutput`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] if `formula` is not `y ~ group` with 2 levels.
fn eval_two_group_formula_test(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let mut mf_args = vec![(
        Some("formula".to_owned()),
        coerce_to_formula(req_arg(args, "formula", 0)?, env_id)?,
    )];
    for (k, pos) in [("data", 1), ("subset", 2), ("na.action", 3)] {
        if let Some(v) = arg_opt(args, k, pos) {
            mf_args.push((Some(k.to_owned()), v.clone()));
        }
    }
    let (mf, spec) = build_model_frame_and_spec(vm, &mf_args, env_id)?;
    if spec.response_expr.is_none() || spec.rhs_var_exprs.len() != 1 {
        return Err(rt_err("formula must be of the form 'response ~ group'").into());
    }
    let cols = as_data_frame_list(&mf).map_or(&[][..], |lb| lb.elems.as_slice());
    let y_vals = to_dbl_vec(cols.first().unwrap_or(&RVal::Null), warns)?;
    let grp_fp = coerce_to_factor_parts(cols.get(1).unwrap_or(&RVal::Null))?;
    if grp_fp.levels.len() != 2 {
        return Err(rt_err("grouping factor must have exactly 2 levels").into());
    }
    let (mut g1, mut g2) = (Vec::new(), Vec::new());
    for (yd, code) in y_vals.into_iter().zip(grp_fp.codes) {
        match code.to_finite_i32() {
            Some(1) => g1.push(yd),
            Some(2) => g2.push(yd),
            _ => {}
        }
    }
    let mut forwarded = vec![
        (Some("x".to_owned()), RVal::dbl_vec(g1)),
        (Some("y".to_owned()), RVal::dbl_vec(g2)),
    ];
    for (tag, val) in args {
        if !matches!(
            tag.as_deref(),
            Some("formula" | "data" | "subset" | "na.action") | None
        ) {
            forwarded.push((tag.clone(), val.clone()));
        }
    }
    match name {
        "t.test.formula" => eval_t_test(vm, &forwarded, warns),
        "wilcox.test.formula" => eval_wilcox_test(vm, &forwarded, warns),
        _ => eval_var_test(&forwarded, warns),
    }
}

/// Returns `true` if `name` is an `"htest"` hypothesis test or `kmeans` builtin.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` when handled by [`eval_stats_htest_builtin`].
#[must_use]
pub fn is_stats_htest_builtin(name: &str) -> bool {
    matches!(
        name,
        "print.htest"
            | "t.test"
            | "t.test.default"
            | "t.test.formula"
            | "wilcox.test"
            | "wilcox.test.default"
            | "wilcox.test.formula"
            | "chisq.test"
            | "fisher.test"
            | "prop.test"
            | "binom.test"
            | "ks.test"
            | "var.test"
            | "var.test.default"
            | "var.test.formula"
            | "cor.test"
            | "shapiro.test"
            | "kmeans"
            | "print.kmeans"
    )
}

/// Dispatches `"htest"` hypothesis tests and `kmeans` clustering builtins.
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
/// Propagates domain, sample-size, or coercion errors.
pub fn eval_stats_htest_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult {
    if matches!(name, "t.test" | "wilcox.test" | "var.test")
        && let Some((_, x0)) = args.first()
        && x0.is_object()
        && let Some((mname, mfn, rem)) = vm.find_s3_op_or_group(name, None, x0, env_id)
    {
        let ctx = S3ActiveContext {
            generic: name.to_owned(),
            method_name: mname,
            remaining_classes: rem,
            forwarded_args: args,
            search_env: env_id,
        };
        return vm.invoke_s3_method_with_ctx(mfn, ctx);
    }
    let mut warns = Vec::new();
    let out = match name {
        "print.htest" => eval_print_htest(vm, &args),
        "t.test" | "t.test.default" => eval_t_test(vm, &args, &mut warns)?,
        "t.test.formula" | "wilcox.test.formula" | "var.test.formula" => {
            eval_two_group_formula_test(vm, name, &args, env_id, &mut warns)?
        }
        "wilcox.test" | "wilcox.test.default" => eval_wilcox_test(vm, &args, &mut warns)?,
        "chisq.test" => eval_chisq_test(vm, &args, &mut warns)?,
        "fisher.test" => eval_fisher_test(vm, &args, &mut warns)?,
        "prop.test" => eval_prop_test(vm, &args, &mut warns)?,
        "binom.test" => eval_binom_test(&args, &mut warns)?,
        "ks.test" => eval_ks_test(vm, &args, env_id, &mut warns)?,
        "var.test" | "var.test.default" => eval_var_test(&args, &mut warns)?,
        "cor.test" => eval_cor_test(&args, &mut warns)?,
        "shapiro.test" => eval_shapiro_test(&args, &mut warns)?,
        "kmeans" => eval_kmeans(vm, &args, &mut warns)?,
        _ => eval_print_kmeans(vm, &args),
    };
    vm.flush_warnings(warns, env_id)?;
    Ok(out)
}
