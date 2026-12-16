// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Classical `"htest"` hypothesis test suite and `kmeans` clustering builtins (`rook-eval::stats_htest`).

use crate::arrays::dense_to_rval;
use crate::coerce::{to_chr_vec, to_dbl_vec, to_int_vec};
use crate::format::{deparse_val, format_rval_for_print};
use crate::relational::coerce_to_factor_parts;
use crate::stats_builtins::{
    arg_opt, opt_bool_arg, opt_dbl_arg, opt_str_arg_or, req_arg, req_dbl_arg,
};
use crate::stats_models::{coerce_to_formula, usize_f64};
use crate::stats_numerics::extract_numeric_table;
use crate::value::{AtomicStorage, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err};
use crate::vm::{S3ActiveContext, Vm};
use core::fmt::Write as _;
use rook_core::{ProbScale, RDouble, RInteger, TailSide};
use rook_error::RookResult;
use rook_rt::{
    CorMethod, DenseMatrix, NaUsePolicy, average_ranks_finite, cov_or_cor_matrix, dbinom,
    lchoose_fn, pbinom, pchisq, pf_dist, pnorm, psignrank, pt_dist, pwilcox, qbeta, qf_dist, qnorm,
    qt_dist, var_1d,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Directional alternative hypothesis shared across the `"htest"` suite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AltHypothesis {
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
    fn from_r_str(s: &str) -> RookResult<Self> {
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
    const fn as_r_str(self) -> &'static str {
        match self {
            Self::TwoSided => "two.sided",
            Self::Less => "less",
            Self::Greater => "greater",
        }
    }
}

/// Structured specification for building an S3 `"htest"` result list.
struct HtestSpec {
    /// Named test statistic (`Some(("t", val))`, `None` for `fisher.test` when omitted).
    statistic: Option<(&'static str, f64)>,
    /// Optional named parameter vector (`vec![("df", 18.0)]`, `vec![("num df", 4.0), ("denom df", 6.0)]`).
    parameters: Vec<(&'static str, f64)>,
    /// Computed $p$-value in `[0, 1]`.
    p_value: f64,
    /// Optional `(lower, upper, conf_level)` confidence interval.
    conf_int: Option<(f64, f64, f64)>,
    /// Optional named point estimates (`vec![("mean of x", 1.2)]`).
    estimates: Vec<(&'static str, f64)>,
    /// Optional named null-hypothesis parameter (`Some(("mean", 0.0))`).
    null_value: Option<(&'static str, f64)>,
    /// Optional directional alternative.
    alternative: Option<AltHypothesis>,
    /// Human-readable test method title.
    method: String,
    /// Data description string.
    data_name: String,
    /// Extra named components (`observed`, `expected`, `residuals` in `chisq.test`).
    extras: Vec<(&'static str, RVal)>,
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
fn build_htest_rval(spec: HtestSpec) -> RVal {
    let mut elems = Vec::new();
    let mut names = Vec::new();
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
        elems.push(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Double(vec![RDouble::from_f64(lo), RDouble::from_f64(hi)]),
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
    RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(names),
            class: Some(vec!["htest".to_owned()]),
            ..RAttrs::default()
        },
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
fn collect_finite_sample(val: &RVal, warns: &mut Vec<&'static str>) -> RookResult<Vec<f64>> {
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
fn collect_complete_pairs(
    x_val: &RVal,
    y_val: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<(Vec<f64>, Vec<f64>)> {
    let xd = to_dbl_vec(x_val, warns)?;
    let yd = to_dbl_vec(y_val, warns)?;
    if xd.len() != yd.len() {
        return Err(rt_err("'x' and 'y' must have the same length"));
    }
    let mut xs = Vec::with_capacity(xd.len());
    let mut ys = Vec::with_capacity(yd.len());
    for (a, b) in xd.into_iter().zip(yd) {
        if [
            !a.is_na_or_nan(),
            !b.is_na_or_nan(),
            a.to_f64().is_finite(),
            b.to_f64().is_finite(),
        ]
        .into_iter()
        .all(|ok| ok)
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
fn parse_conf_level(
    args: &[(Option<String>, RVal)],
    pos: usize,
    warns: &mut Vec<&'static str>,
) -> RookResult<f64> {
    let level = opt_dbl_arg(args, "conf.level", pos, 0.95, warns)?
        .first()
        .copied()
        .map_or(0.95, RDouble::to_f64);
    if [!level.is_finite(), level <= 0.0, level >= 1.0]
        .into_iter()
        .any(|b| b)
    {
        return Err(rt_err(
            "'conf.level' must be a single number between 0 and 1",
        ));
    }
    Ok(level)
}

/// Computes `(p_value, ci_lower, ci_upper)` for a Student-$t$ test statistic `(est - null_v) / se`.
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

/// Counts tied-group multiplicities `> 1` in a sorted `f64` slice and returns `sum(t^3 - t)`.
///
/// # Arguments
/// * `vals` - Unsorted finite `f64` slice.
///
/// # Returns
/// `(tie_cube_sum, has_ties)`.
#[must_use]
fn tie_correction_sum(vals: &[f64]) -> (f64, bool) {
    let mut sorted = vals.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mut sum_t3 = 0.0_f64;
    let mut has_ties = false;
    let mut i = 0_usize;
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
fn kolmogorov_two_sided_surv(z: f64) -> f64 {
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
        if (k & 1) == 1 {
            sum += term;
        } else {
            sum -= term;
        }
        if term <= 1e-16 {
            break;
        }
    }
    (2.0 * sum).clamp(0.0, 1.0)
}

/// Evaluates a polynomial `sum_{i=0}^{m-1} c[i] * x^{m - 1 - i}` via Horner's rule (`c` ordered highest degree first).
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

/// Computes Royston (1992 / 1995 AS R94) clean-room Shapiro-Wilk `(W, p_value)` for $3 \le n \le 5000$.
///
/// # Arguments
/// * `sample` - Finite sample of length `3..=5000`.
///
/// # Returns
/// `(w_stat, p_value)`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `sample.len()` is outside `3..=5000` or all values are identical.
fn shapiro_wilk_royston(sample: &[f64]) -> RookResult<(f64, f64)> {
    let n = sample.len();
    if !(3..=5000).contains(&n) {
        return Err(rt_err("sample size must be between 3 and 5000"));
    }
    let mut x = sample.to_vec();
    x.sort_by(f64::total_cmp);
    let range = x.last().copied().unwrap_or(0.0) - x.first().copied().unwrap_or(0.0);
    if range <= 0.0 {
        return Err(rt_err("all 'x' values are identical"));
    }
    let nf = usize_f64(n);
    let mean = x.iter().copied().sum::<f64>() / nf;
    let ss: f64 = x.iter().map(|&xi| (xi - mean) * (xi - mean)).sum();

    if n == 3 {
        let sq_half = core::f64::consts::FRAC_1_SQRT_2;
        let num = sq_half * (x.get(2).copied().unwrap_or(0.0) - x.first().copied().unwrap_or(0.0));
        let w = ((num * num) / ss).clamp(0.75, 1.0);
        let angle = ((w.sqrt()).clamp(-1.0, 1.0)).acos();
        let p = (6.0 / core::f64::consts::PI)
            .mul_add(-(angle - (0.75_f64.sqrt()).acos()), 1.0)
            .clamp(0.0, 1.0);
        return Ok((w, p));
    }

    let m_ord: Vec<f64> = (1..=n)
        .map(|i| {
            let p_i = (usize_f64(i) - 0.375) / (nf + 0.25);
            qnorm(p_i, 0.0, 1.0, TailSide::Lower, ProbScale::Linear)
        })
        .collect();
    let m_norm = m_ord.iter().map(|&v| v * v).sum::<f64>().sqrt();
    let inv_sqrt_n = 1.0 / nf.sqrt();
    let c1 = [
        -2.706_056,
        4.434_685,
        -2.071_19,
        -0.147_981,
        0.221_157,
        m_ord.last().copied().unwrap_or(0.0) / m_norm,
    ];
    let a_n = horner_desc(&c1, inv_sqrt_n);
    let mut a_weights = vec![0.0_f64; n];
    let _ = a_weights.get_mut(n.saturating_sub(1)).map(|s| *s = a_n);
    let _ = a_weights.first_mut().map(|s| *s = -a_n);

    if n <= 5 {
        let m_end = m_ord.last().copied().unwrap_or(0.0);
        let num_p = (2.0 * m_end).mul_add(-m_end, m_norm * m_norm);
        let den_p = (2.0 * a_n).mul_add(-a_n, 1.0);
        let phi = (num_p / den_p).max(1e-30);
        let scale = phi.sqrt();
        for i in 1..n.saturating_sub(1) {
            let mi = m_ord.get(i).copied().unwrap_or(0.0);
            let _ = a_weights.get_mut(i).map(|s| *s = mi / scale);
        }
    } else {
        let c2 = [
            -3.582_633,
            5.682_633,
            -1.752_461,
            -0.293_762,
            0.042_981,
            m_ord.get(n.saturating_sub(2)).copied().unwrap_or(0.0) / m_norm,
        ];
        let a_nm1 = horner_desc(&c2, inv_sqrt_n);
        let _ = a_weights.get_mut(n.saturating_sub(2)).map(|s| *s = a_nm1);
        let _ = a_weights.get_mut(1).map(|s| *s = -a_nm1);
        let m_n = m_ord.last().copied().unwrap_or(0.0);
        let m_nm1 = m_ord.get(n.saturating_sub(2)).copied().unwrap_or(0.0);
        let m_sq_pair = m_nm1.mul_add(m_nm1, m_n * m_n);
        let a_sq_pair = a_nm1.mul_add(a_nm1, a_n * a_n);
        let num_phi = m_norm.mul_add(m_norm, -2.0 * m_sq_pair);
        let den_phi = 2.0_f64.mul_add(-a_sq_pair, 1.0);
        let scale = (num_phi / den_phi.max(1e-12)).max(1e-30).sqrt();
        for i in 2..n.saturating_sub(2) {
            let mi = m_ord.get(i).copied().unwrap_or(0.0);
            let _ = a_weights.get_mut(i).map(|s| *s = mi / scale);
        }
    }

    // Re-normalize `a_weights` so `sum(a^2) == 1` exactly.
    let a_norm = a_weights.iter().map(|&a| a * a).sum::<f64>().sqrt();
    let dot_ax: f64 = a_weights
        .iter()
        .zip(x.iter())
        .map(|(&a, &xi)| (a / a_norm) * xi)
        .sum();
    let w_stat = ((dot_ax * dot_ax) / ss).clamp(1e-15, 1.0);
    let one_m_w = (1.0 - w_stat).max(1e-15);

    let (y_tr, mu_z, sd_z) = if n <= 11 {
        let gamma = horner_desc(&[0.459, -2.273], nf);
        let raw = (gamma - one_m_w.ln()).max(1e-15);
        let mu = horner_desc(&[-0.000_671_4, 0.025_054, -0.399_78, 0.544], nf);
        let sd = horner_desc(&[-0.002_032_2, 0.062_767, -0.778_57, 1.382_2], nf).exp();
        (-raw.ln(), mu, sd)
    } else {
        let ln_n = nf.ln();
        let mu = horner_desc(&[0.003_891_5, -0.083_751, -0.310_82, -1.586_1], ln_n);
        let sd = horner_desc(&[0.003_030_2, -0.082_676, -0.480_3], ln_n).exp();
        (one_m_w.ln(), mu, sd)
    };
    let z_val = (y_tr - mu_z) / sd_z;
    let p_val = pnorm(z_val, 0.0, 1.0, TailSide::Upper, ProbScale::Linear);
    Ok((w_stat, p_val))
}

/// Evaluates exact hypergeometric log-weights `log P(A = j; psi)` over $j \in [lo..=hi]$ for a $2 \times 2$ table.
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
fn fisher_hyper_probs(
    r1: usize,
    r2: usize,
    col1: usize,
    lo: usize,
    hi: usize,
    log_or: f64,
) -> Vec<f64> {
    let r1_f = usize_f64(r1);
    let r2_f = usize_f64(r2);
    let mut log_w = Vec::with_capacity(hi.saturating_sub(lo).saturating_add(1));
    let mut max_lw = f64::NEG_INFINITY;
    for j in lo..=hi {
        let jf = usize_f64(j);
        let kf = usize_f64(col1.saturating_sub(j));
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

/// Solves a monotone increasing root of `f(log_or) == target` over `[-30, 30]` via bisection.
///
/// # Arguments
/// * `target` - Target value.
/// * `eval_fn` - Monotone increasing function of `log_or`.
///
/// # Returns
/// Odds ratio $\exp(\text{log\_or}) \in (0, \infty)$.
#[must_use]
fn solve_fisher_log_or(target: f64, eval_fn: &dyn Fn(f64) -> f64) -> f64 {
    let mut lo = -25.0_f64;
    let mut hi = 25.0_f64;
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
    let n = data.rows;
    let p = data.cols;
    let k = init_centers.rows;
    let mut centers = init_centers.clone();
    let mut cluster = vec![0_usize; n];
    let mut sizes = vec![0_usize; k];

    // Initial nearest-center assignment.
    for i in 0..n {
        let best = nearest_center_idx(data, i, &centers);
        let _ = cluster.get_mut(i).map(|s| *s = best);
        let _ = sizes.get_mut(best).map(|s| *s = s.saturating_add(1));
    }
    recompute_batch_centers(data, &cluster, &sizes, &mut centers);

    let mut iters_used = 1_usize;
    let mut converged = false;

    for iter in 1..=iter_max {
        iters_used = iter;
        let mut moved = false;
        if alg == "MacQueen" {
            for i in 0..n {
                let old_c = cluster.get(i).copied().unwrap_or(0);
                if sizes.get(old_c).copied().unwrap_or(0) <= 1 {
                    continue;
                }
                let new_c = nearest_center_idx(data, i, &centers);
                if new_c != old_c {
                    moved = true;
                    update_centers_transfer(data, i, old_c, new_c, &mut sizes, &mut centers);
                    let _ = cluster.get_mut(i).map(|s| *s = new_c);
                }
            }
        } else if alg == "Hartigan-Wong" {
            // Optimal-transfer (`OPTRA`) stage minimizing exact total within-cluster SS!
            for i in 0..n {
                let c1 = cluster.get(i).copied().unwrap_or(0);
                let n1 = sizes.get(c1).copied().unwrap_or(0);
                if n1 <= 1 {
                    continue;
                }
                let n1_f = usize_f64(n1);
                let r1_cost = (n1_f / (n1_f - 1.0)) * sq_dist_row_center(data, i, &centers, c1);
                let mut best_dst = c1;
                let mut best_cost = r1_cost;
                for c2 in 0..k {
                    if c2 == c1 {
                        continue;
                    }
                    let n2_f = usize_f64(sizes.get(c2).copied().unwrap_or(0));
                    let r2_cost = (n2_f / (n2_f + 1.0)) * sq_dist_row_center(data, i, &centers, c2);
                    if r2_cost + 1e-14 < best_cost {
                        best_cost = r2_cost;
                        best_dst = c2;
                    }
                }
                if best_dst != c1 {
                    moved = true;
                    update_centers_transfer(data, i, c1, best_dst, &mut sizes, &mut centers);
                    let _ = cluster.get_mut(i).map(|s| *s = best_dst);
                }
            }
        } else {
            // "Lloyd" | "Forgy"
            let mut next_sizes = vec![0_usize; k];
            for i in 0..n {
                let best = nearest_center_idx(data, i, &centers);
                if best != cluster.get(i).copied().unwrap_or(0) {
                    moved = true;
                    let _ = cluster.get_mut(i).map(|s| *s = best);
                }
                let _ = next_sizes.get_mut(best).map(|s| *s = s.saturating_add(1));
            }
            sizes = next_sizes;
            recompute_batch_centers(data, &cluster, &sizes, &mut centers);
        }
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
    let _ = p;
    let ifault = if converged { 0 } else { 2 };
    KmeansTrial {
        cluster,
        centers,
        withinss,
        sizes,
        iters_used,
        ifault,
    }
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
fn sq_dist_row_center(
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
fn nearest_center_idx(data: &DenseMatrix, row_i: usize, centers: &DenseMatrix) -> usize {
    let mut best_c = 0_usize;
    let mut best_d2 = f64::INFINITY;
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
fn recompute_batch_centers(
    data: &DenseMatrix,
    cluster: &[usize],
    sizes: &[usize],
    centers: &mut DenseMatrix,
) {
    let k = centers.rows;
    let p = data.cols;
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
fn update_centers_transfer(
    data: &DenseMatrix,
    row_i: usize,
    c1: usize,
    c2: usize,
    sizes: &mut [usize],
    centers: &mut DenseMatrix,
) {
    let n1 = sizes.get(c1).copied().unwrap_or(2);
    let n2 = sizes.get(c2).copied().unwrap_or(0);
    let n1_new = n1.saturating_sub(1);
    let n2_new = n2.saturating_add(1);
    let _ = sizes.get_mut(c1).map(|s| *s = n1_new);
    let _ = sizes.get_mut(c2).map(|s| *s = n2_new);
    let n1_f = usize_f64(n1);
    let n1_new_f = usize_f64(n1_new);
    let n2_f = usize_f64(n2);
    let n2_new_f = usize_f64(n2_new);
    for col in 0..data.cols {
        let xij = data.get(row_i, col);
        let mu1 = centers.get(c1, col);
        let mu2 = centers.get(c2, col);
        centers.set(c1, col, n1_f.mul_add(mu1, -xij) / n1_new_f);
        centers.set(c2, col, n2_f.mul_add(mu2, xij) / n2_new_f);
    }
}

impl Vm {
    /// Dispatches Phase 5.5.4 `"htest"` hypothesis tests and `kmeans` clustering builtins.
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
    /// Propagates domain, sample-size, or coercion errors.
    pub fn eval_stats_htest_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        if matches!(name, "t.test" | "wilcox.test" | "var.test")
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

        let mut warns = Vec::new();
        let out = match name {
            "print.htest" => self.eval_print_htest(&args),
            "t.test" | "t.test.default" => self.eval_t_test(&args, &mut warns)?,
            "t.test.formula" | "wilcox.test.formula" | "var.test.formula" => {
                self.eval_two_group_formula_test(name, &args, env_id, &mut warns)?
            }
            "wilcox.test" | "wilcox.test.default" => self.eval_wilcox_test(&args, &mut warns)?,
            "chisq.test" => self.eval_chisq_test(&args, &mut warns)?,
            "fisher.test" => self.eval_fisher_test(&args, &mut warns)?,
            "prop.test" => self.eval_prop_test(&args, &mut warns)?,
            "binom.test" => Self::eval_binom_test(&args, &mut warns)?,
            "ks.test" => self.eval_ks_test(&args, env_id, &mut warns)?,
            "var.test" | "var.test.default" => Self::eval_var_test(&args, &mut warns)?,
            "cor.test" => Self::eval_cor_test(&args, &mut warns)?,
            "shapiro.test" => Self::eval_shapiro_test(&args, &mut warns)?,
            "kmeans" => self.eval_kmeans(&args, &mut warns)?,
            _ => {
                // "print.kmeans"
                let obj = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let text = format_rval_for_print(&obj);
                let _ = writeln!(self.stdout, "K-means clustering:\n{text}");
                EvalOutput::invis(obj)
            }
        };
        self.flush_warnings(warns, env_id)?;
        Ok(out)
    }

    /// Evaluates `print.htest(x, ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Invisible [`EvalOutput`] returning `x`.
    fn eval_print_htest(&mut self, args: &[(Option<String>, RVal)]) -> EvalOutput {
        let obj = args.first().map_or(RVal::Null, |(_, v)| v.clone());
        if let RVal::List(lb) = &obj
            && let Some(nms) = &lb.attrs.names
        {
            let find_f = |k: &str| -> Option<&RVal> {
                let idx = nms.iter().position(|n| n.as_deref() == Some(k))?;
                lb.elems.get(idx)
            };
            if let Some(m) = find_f("method")
                .and_then(|v| to_chr_vec(v).ok())
                .and_then(|v| v.first().cloned().flatten())
            {
                let _ = writeln!(self.stdout, "\n\t{m}\n");
            }
            if let Some(dn) = find_f("data.name")
                .and_then(|v| to_chr_vec(v).ok())
                .and_then(|v| v.first().cloned().flatten())
            {
                let _ = writeln!(self.stdout, "data:  {dn}");
            }
            if let Some(pv) = find_f("p.value")
                .and_then(|v| to_dbl_vec(v, &mut Vec::new()).ok())
                .and_then(|v| v.first().copied())
            {
                let _ = writeln!(self.stdout, "p-value = {:.5}", pv.to_f64());
            }
        }
        EvalOutput::invis(obj)
    }

    /// Splits a 2-level `y ~ group` formula into `(group1_vec, group2_vec)` and delegates to
    /// `t.test.default`, `wilcox.test.default`, or `var.test.default`.
    ///
    /// # Arguments
    /// * `name` - Formula method name (`"t.test.formula"`, `"wilcox.test.formula"`, `"var.test.formula"`).
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// S3 `"htest"` [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`crate::value::EvalFlow::Error`] if `formula` is not `y ~ group` or `group` does not have 2 levels.
    fn eval_two_group_formula_test(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let f_arg = req_arg(args, "formula", 0)?;
        let f_val = coerce_to_formula(f_arg, env_id)?;
        let mut mf_args = vec![(Some("formula".to_owned()), f_val)];
        if let Some(dv) = arg_opt(args, "data", 1) {
            mf_args.push((Some("data".to_owned()), dv.clone()));
        }
        if let Some(sv) = arg_opt(args, "subset", 2) {
            mf_args.push((Some("subset".to_owned()), sv.clone()));
        }
        if let Some(nv) = arg_opt(args, "na.action", 3) {
            mf_args.push((Some("na.action".to_owned()), nv.clone()));
        }
        let (mf, spec) = self.build_model_frame_and_spec(&mf_args, env_id)?;
        if [spec.response_expr.is_none(), spec.rhs_var_exprs.len() != 1]
            .into_iter()
            .any(|b| b)
        {
            return Err(rt_err("formula must be of the form 'response ~ group'").into());
        }
        let cols =
            crate::dataframe::as_data_frame_list(&mf).map_or(&[][..], |lb| lb.elems.as_slice());
        let y_vals = to_dbl_vec(cols.first().unwrap_or(&RVal::Null), warns)?;
        let grp_fp = coerce_to_factor_parts(cols.get(1).unwrap_or(&RVal::Null))?;
        if grp_fp.levels.len() != 2 {
            return Err(rt_err("grouping factor must have exactly 2 levels").into());
        }
        let mut g1 = Vec::new();
        let mut g2 = Vec::new();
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
            "t.test.formula" => self.eval_t_test(&forwarded, warns),
            "wilcox.test.formula" => self.eval_wilcox_test(&forwarded, warns),
            _ => Self::eval_var_test(&forwarded, warns),
        }
    }

    /// Evaluates 1-sample, paired, Welch 2-sample, and pooled 2-sample `t.test`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// S3 `"htest"` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates insufficient observations, constant data, or invalid parameter errors.
    #[allow(clippy::too_many_lines)]
    fn eval_t_test(
        &self,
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
        let paired = opt_bool_arg(self, args, "paired", 4, false)?;
        let var_equal = opt_bool_arg(self, args, "var.equal", 5, false)?;
        let level = parse_conf_level(args, 6, warns)?;

        let Some(yv) = y_opt.filter(|_| !paired) else {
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
            let (t_stat, p_val, ci_lo, ci_hi) =
                student_t_pval_and_ci(mean, mu0, se, df, alt, level);
            return Ok(EvalOutput::vis(build_htest_rval(HtestSpec {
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
            })));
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
        let ci_shifted = (ci_lo, ci_hi, level);
        Ok(EvalOutput::vis(build_htest_rval(HtestSpec {
            statistic: Some(("t", t_stat)),
            parameters: vec![("df", df)],
            p_value: p_val,
            conf_int: Some(ci_shifted),
            estimates: vec![("mean of x", mx), ("mean of y", my)],
            null_value: Some(("difference in means", mu0)),
            alternative: Some(alt),
            method: method_str,
            data_name: "x and y".to_owned(),
            extras: Vec::new(),
        })))
    }

    /// Evaluates 1-sample signed-rank and 2-sample Mann-Whitney-Wilcoxon `wilcox.test`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// S3 `"htest"` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates empty sample, all-zero differences, or coercion errors.
    #[allow(clippy::too_many_lines)]
    fn eval_wilcox_test(
        &self,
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
        let paired = opt_bool_arg(self, args, "paired", 4, false)?;
        let exact_opt = match arg_opt(args, "exact", 5)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            Some(ev) => Some(self.eval_scalar_cond(ev)?),
            None => None,
        };
        let correct = opt_bool_arg(self, args, "correct", 6, true)?;

        let Some(yv) = y_opt.filter(|_| !paired) else {
            let raw_d = if let Some(yv) = y_opt {
                let (xs, ys) = collect_complete_pairs(x_val, yv, warns)?;
                xs.into_iter().zip(ys).map(|(a, b)| a - b - mu0).collect()
            } else {
                if paired {
                    return Err(rt_err("'y' is missing for paired wilcox.test").into());
                }
                collect_finite_sample(x_val, warns)?
                    .into_iter()
                    .map(|v| v - mu0)
                    .collect::<Vec<f64>>()
            };
            let had_zeros = raw_d.contains(&0.0);
            let nz: Vec<f64> = raw_d.into_iter().filter(|&d| d != 0.0).collect();
            if nz.is_empty() {
                return Err(
                    rt_err("cannot compute wilcox.test p-value with all zero differences").into(),
                );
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
            let n = nz.len();
            let nf = usize_f64(n);
            let use_exact = exact_opt.unwrap_or(n < 50) && !has_ties && !had_zeros;
            let p_val = if use_exact {
                let max_v = nf * (nf + 1.0) * 0.5;
                match alt {
                    AltHypothesis::Less => {
                        psignrank(v_stat, nf, TailSide::Lower, ProbScale::Linear)
                    }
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
                let diff = v_stat - mean_v;
                let cc = if correct {
                    match alt {
                        AltHypothesis::TwoSided => 0.5_f64.copysign(diff),
                        AltHypothesis::Greater => 0.5,
                        AltHypothesis::Less => -0.5,
                    }
                } else {
                    0.0
                };
                let z = (diff - cc) / var_v.max(1e-30).sqrt();
                match alt {
                    AltHypothesis::Less => pnorm(z, 0.0, 1.0, TailSide::Lower, ProbScale::Linear),
                    AltHypothesis::Greater => {
                        pnorm(z, 0.0, 1.0, TailSide::Upper, ProbScale::Linear)
                    }
                    AltHypothesis::TwoSided => {
                        2.0 * pnorm(-z.abs(), 0.0, 1.0, TailSide::Lower, ProbScale::Linear)
                    }
                }
            };
            return Ok(EvalOutput::vis(build_htest_rval(HtestSpec {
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
            })));
        };

        let xs: Vec<f64> = collect_finite_sample(x_val, warns)?
            .into_iter()
            .map(|v| v - mu0)
            .collect();
        let ys = collect_finite_sample(yv, warns)?;
        if [xs.is_empty(), ys.is_empty()].into_iter().any(|b| b) {
            return Err(rt_err("not enough observations in 'x' or 'y'").into());
        }
        let nx = xs.len();
        let ny = ys.len();
        let nxf = usize_f64(nx);
        let nyf = usize_f64(ny);
        let mut pooled = Vec::with_capacity(nx.saturating_add(ny));
        pooled.extend(&xs);
        pooled.extend(&ys);
        let ranks = average_ranks_finite(&pooled);
        let w_stat = (nxf * (nxf + 1.0)).mul_add(-0.5, ranks.iter().take(nx).copied().sum::<f64>());
        let (tie_sum, has_ties) = tie_correction_sum(&pooled);
        let use_exact = exact_opt.unwrap_or(nx < 50 && ny < 50) && !has_ties;
        let p_val = if use_exact {
            let max_w = nxf * nyf;
            match alt {
                AltHypothesis::Less => {
                    pwilcox(w_stat, nxf, nyf, TailSide::Lower, ProbScale::Linear)
                }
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
            let mean_w = 0.5 * nxf * nyf;
            let var_w =
                (nxf * nyf / 12.0) * (n_tot + 1.0 - tie_sum / (n_tot * (n_tot - 1.0)).max(1.0));
            let diff = w_stat - mean_w;
            let cc = if correct {
                match alt {
                    AltHypothesis::TwoSided => 0.5_f64.copysign(diff),
                    AltHypothesis::Greater => 0.5,
                    AltHypothesis::Less => -0.5,
                }
            } else {
                0.0
            };
            let z = (diff - cc) / var_w.max(1e-30).sqrt();
            match alt {
                AltHypothesis::Less => pnorm(z, 0.0, 1.0, TailSide::Lower, ProbScale::Linear),
                AltHypothesis::Greater => pnorm(z, 0.0, 1.0, TailSide::Upper, ProbScale::Linear),
                AltHypothesis::TwoSided => {
                    2.0 * pnorm(-z.abs(), 0.0, 1.0, TailSide::Lower, ProbScale::Linear)
                }
            }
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

    /// Evaluates 1-D goodness-of-fit and 2-D contingency-table Pearson `chisq.test`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// S3 `"htest"` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates negative counts, zero marginals, or invalid probability vector errors.
    #[allow(clippy::too_many_lines)]
    fn eval_chisq_test(
        &self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let x_val = req_arg(args, "x", 0)?;
        let y_opt = arg_opt(args, "y", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
        let correct = opt_bool_arg(self, args, "correct", 2, true)?;

        let two_d: Option<DenseMatrix> = if let Some(yv) = y_opt {
            Some(cross_tabulate_two_vectors(x_val, yv)?)
        } else if x_val.attrs().and_then(|a| a.dim.as_ref()).is_some_and(|d| {
            d.len() == 2
                && d.first().copied().unwrap_or(0) >= 2
                && d.get(1).copied().unwrap_or(0) >= 2
        }) {
            Some(extract_numeric_table(x_val, warns)?.into_dense_matrix())
        } else {
            None
        };

        if let Some(obs) = two_d {
            if obs.data.iter().any(|&v| !v.is_finite() || v < 0.0) {
                return Err(rt_err("all entries of 'x' must be nonnegative and finite").into());
            }
            let nr = obs.rows;
            let nc = obs.cols;
            let mut row_sums = vec![0.0_f64; nr];
            let mut col_sums = vec![0.0_f64; nc];
            let mut total = 0.0_f64;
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
            let mut exp_mat = DenseMatrix::zeros(nr, nc);
            let mut res_mat = DenseMatrix::zeros(nr, nc);
            let mut chi2 = 0.0_f64;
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
            return Ok(EvalOutput::vis(build_htest_rval(HtestSpec {
                statistic: Some(("X-squared", chi2)),
                parameters: vec![("df", df)],
                p_value: p_val,
                conf_int: None,
                estimates: Vec::new(),
                null_value: None,
                alternative: None,
                method: title.to_owned(),
                data_name: "x".to_owned(),
                extras: vec![
                    ("observed", dense_to_rval(&obs, None)),
                    ("expected", dense_to_rval(&exp_mat, None)),
                    ("residuals", dense_to_rval(&res_mat, None)),
                ],
            })));
        }

        // 1-D goodness-of-fit test.
        let obs: Vec<f64> = to_dbl_vec(x_val, warns)?
            .into_iter()
            .map(RDouble::to_f64)
            .collect();
        if [
            obs.len() < 2,
            obs.iter().any(|&v| !v.is_finite() || v < 0.0),
        ]
        .into_iter()
        .any(|b| b)
        {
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
            let rescale = opt_bool_arg(self, args, "rescale.p", 4, false)?;
            if [
                ps.len() != k,
                ps.iter().any(|&v| !v.is_finite() || v <= 0.0),
            ]
            .into_iter()
            .any(|b| b)
            {
                return Err(
                    rt_err("'p' must have positive probabilities matching length(x)").into(),
                );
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
            extras: vec![
                (
                    "observed",
                    RVal::dbl_vec(obs.into_iter().map(RDouble::from_f64).collect()),
                ),
                (
                    "expected",
                    RVal::dbl_vec(exp.into_iter().map(RDouble::from_f64).collect()),
                ),
            ],
        })))
    }

    /// Evaluates exact `fisher.test(x, y = NULL, alternative = "two.sided", or = 1, conf.int = TRUE, conf.level = 0.95)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// S3 `"htest"` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-`2x2`, negative/non-integer count, or invalid `or` errors.
    #[allow(clippy::too_many_lines)]
    fn eval_fisher_test(
        &self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let x_val = req_arg(args, "x", 0)?;
        let y_opt = arg_opt(args, "y", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
        let tbl = if let Some(yv) = y_opt {
            cross_tabulate_two_vectors(x_val, yv)?
        } else {
            extract_numeric_table(x_val, warns)?.into_dense_matrix()
        };
        if [tbl.rows != 2, tbl.cols != 2].into_iter().any(|b| b) {
            return Err(rt_err("fisher.test requires a 2x2 contingency table").into());
        }
        let mut cells = [0_usize; 4];
        for (slot, &v) in cells.iter_mut().zip(tbl.data.iter()) {
            if [!v.is_finite(), v < 0.0, (v - v.round()).abs() > 1e-7]
                .into_iter()
                .any(|b| b)
            {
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
        if [!or_null.is_finite(), or_null <= 0.0]
            .into_iter()
            .any(|x| x)
        {
            return Err(rt_err("'or' must be a positive finite number").into());
        }
        let conf_int_flag = opt_bool_arg(self, args, "conf.int", usize::MAX, true)?;
        let level = parse_conf_level(args, usize::MAX, warns)?;

        let r1 = n00.saturating_add(n01);
        let r2 = n10.saturating_add(n11);
        let col1 = n00.saturating_add(n10);
        let lo = col1.saturating_sub(r2);
        let hi = r1.min(col1);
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
            let a_f = usize_f64(n00);
            solve_fisher_log_or(a_f, &|lor| {
                let ps = fisher_hyper_probs(r1, r2, col1, lo, hi, lor);
                ps.into_iter()
                    .enumerate()
                    .map(|(idx, pj)| usize_f64(lo.saturating_add(idx)) * pj)
                    .sum()
            })
        };

        let ci = conf_int_flag.then(|| {
            let alpha = match alt {
                AltHypothesis::TwoSided => 0.5 * (1.0 - level),
                AltHypothesis::Less | AltHypothesis::Greater => 1.0 - level,
            };
            let lo_ci = if matches!(alt, AltHypothesis::Less) || n00 == lo {
                0.0
            } else {
                // `P(A >= a; psi_lo) == alpha` (monotone increasing in `log_or`).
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
                // `P(A <= a; psi_hi) == alpha` -> `1 - P(A <= a; psi_hi) == 1 - alpha` (increasing!).
                solve_fisher_log_or(1.0 - alpha, &|lor| {
                    1.0 - fisher_hyper_probs(r1, r2, col1, lo, hi, lor)
                        .into_iter()
                        .take(a_off.saturating_add(1))
                        .sum::<f64>()
                })
            };
            (lo_ci, hi_ci, level)
        });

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

    /// Evaluates 1-sample Wilson score and $k$-sample Pearson `prop.test`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// S3 `"htest"` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid counts, probabilities, or $>2$-group one-sided errors.
    #[allow(clippy::too_many_lines)]
    fn eval_prop_test(
        &self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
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
        let alt = AltHypothesis::from_r_str(&opt_str_arg_or(args, "alternative", 3, "two.sided")?)?;
        if k > 2 && alt != AltHypothesis::TwoSided {
            return Err(rt_err("alternative must be \"two.sided\" when more than 2 groups").into());
        }
        let level = parse_conf_level(args, 4, warns)?;
        let correct = opt_bool_arg(self, args, "correct", 5, true)?;
        let p_arg_opt: Option<Vec<f64>> = if let Some(pv) =
            arg_opt(args, "p", 2).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            let ps: Vec<f64> = to_dbl_vec(pv, warns)?
                .into_iter()
                .map(RDouble::to_f64)
                .collect();
            if [
                ps.len() != k,
                ps.iter().any(|&p| !p.is_finite() || p <= 0.0 || p >= 1.0),
            ]
            .into_iter()
            .any(|b| b)
            {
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
                let sum_x: f64 = xs.iter().copied().sum();
                let sum_n: f64 = ns.iter().copied().sum();
                vec![sum_x / sum_n; k]
            }
        });
        let yates = if correct {
            if k == 1 {
                0.5
            } else if k == 2 && p_arg_opt.is_none() {
                let n0 = ns.first().copied().unwrap_or(1.0);
                let n1 = ns.get(1).copied().unwrap_or(1.0);
                let ph0 = p_hats.first().copied().unwrap_or(0.0);
                let ph1 = p_hats.get(1).copied().unwrap_or(0.0);
                let delta = (ph0 - ph1).abs();
                0.5_f64.min(delta / (1.0 / n0 + 1.0 / n1))
            } else {
                0.0
            }
        } else {
            0.0
        };

        let mut chi2 = 0.0_f64;
        for i in 0..k {
            let xi = xs.get(i).copied().unwrap_or(0.0);
            let ni = ns.get(i).copied().unwrap_or(1.0);
            let ei = ni * p_nulls.get(i).copied().unwrap_or(0.5);
            let diff = ((xi - ei).abs() - yates.min((xi - ei).abs())).max(0.0);
            chi2 += (diff * diff) / ei + (diff * diff) / (ni - ei).max(1e-15);
        }
        let df = if p_arg_opt.is_some() {
            usize_f64(k)
        } else {
            usize_f64((k.saturating_sub(1)).max(1))
        };
        let p_val = if k == 1 || (k == 2 && p_arg_opt.is_none()) {
            let signed_z = {
                let ph0 = p_hats.first().copied().unwrap_or(0.0);
                let pn0 = p_nulls.first().copied().unwrap_or(0.5);
                let dir = if k == 1 {
                    ph0 - pn0
                } else {
                    ph0 - p_hats.get(1).copied().unwrap_or(0.0)
                };
                chi2.sqrt().copysign(dir)
            };
            match alt {
                AltHypothesis::TwoSided => {
                    pchisq(chi2, df, None, TailSide::Upper, ProbScale::Linear)
                }
                AltHypothesis::Less => {
                    pnorm(signed_z, 0.0, 1.0, TailSide::Lower, ProbScale::Linear)
                }
                AltHypothesis::Greater => {
                    pnorm(signed_z, 0.0, 1.0, TailSide::Upper, ProbScale::Linear)
                }
            }
        } else {
            pchisq(chi2, df, None, TailSide::Upper, ProbScale::Linear)
        };

        let ci = if k == 1 {
            let ph = p_hats.first().copied().unwrap_or(0.5);
            let n0 = ns.first().copied().unwrap_or(1.0);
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
        } else if k == 2 && p_arg_opt.is_none() {
            let ph0 = p_hats.first().copied().unwrap_or(0.0);
            let ph1 = p_hats.get(1).copied().unwrap_or(0.0);
            let n0 = ns.first().copied().unwrap_or(1.0);
            let n1 = ns.get(1).copied().unwrap_or(1.0);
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
        };

        let ests: Vec<(&'static str, f64)> = if k == 1 {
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

    /// Evaluates exact Clopper-Pearson `binom.test(x, n, p = 0.5, alternative = "two.sided", conf.level = 0.95)`.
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
    #[allow(clippy::too_many_lines)]
    fn eval_binom_test(
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let xv = req_dbl_arg(args, "x", 0, warns)?;
        let (x_s, n_t) = if xv.len() == 2 {
            let s = xv.first().copied().map_or(0.0, RDouble::to_f64);
            let f = xv.get(1).copied().map_or(0.0, RDouble::to_f64);
            (s, s + f)
        } else {
            let s = xv.first().copied().map_or(f64::NAN, RDouble::to_f64);
            let n = req_dbl_arg(args, "n", 1, warns)?
                .first()
                .copied()
                .map_or(f64::NAN, RDouble::to_f64);
            (s, n)
        };
        if [
            !x_s.is_finite(),
            !n_t.is_finite(),
            x_s < 0.0,
            n_t <= 0.0,
            x_s > n_t,
            (x_s - x_s.round()).abs() > 1e-7,
            (n_t - n_t.round()).abs() > 1e-7,
        ]
        .into_iter()
        .any(|b| b)
        {
            return Err(rt_err("invalid 'x' or 'n' in binom.test").into());
        }
        let x_f = x_s.round();
        let n_f = n_t.round();
        let p0 = opt_dbl_arg(args, "p", 2, 0.5, warns)?
            .first()
            .copied()
            .map_or(0.5, RDouble::to_f64);
        if [!p0.is_finite(), !(0.0..=1.0).contains(&p0)]
            .into_iter()
            .any(|b| b)
        {
            return Err(rt_err("'p' must be a single number between 0 and 1").into());
        }
        let alt = AltHypothesis::from_r_str(&opt_str_arg_or(args, "alternative", 3, "two.sided")?)?;
        let level = parse_conf_level(args, 4, warns)?;

        let p_val = match alt {
            AltHypothesis::Less => pbinom(x_f, n_f, p0, TailSide::Lower, ProbScale::Linear),
            AltHypothesis::Greater => {
                pbinom(x_f - 1.0, n_f, p0, TailSide::Upper, ProbScale::Linear)
            }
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

        let alpha = match alt {
            AltHypothesis::TwoSided => 0.5 * (1.0 - level),
            AltHypothesis::Less | AltHypothesis::Greater => 1.0 - level,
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

    /// Evaluates 1-sample and 2-sample Kolmogorov-Smirnov `ks.test(x, y, ..., alternative)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// S3 `"htest"` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates empty sample or invalid CDF callback errors.
    #[allow(clippy::too_many_lines)]
    fn eval_ks_test(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let x_val = req_arg(args, "x", 0)?;
        let y_val = req_arg(args, "y", 1)?.clone();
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
        let nx = xs.len();
        let nxf = usize_f64(nx);

        let is_numeric_y = matches!(y_val.typeof_str(), "integer" | "double");
        let (d_stat, n_eff, method_str) = if is_numeric_y {
            let mut ys = collect_finite_sample(&y_val, warns).unwrap_or_default();
            if ys.is_empty() {
                return Err(rt_err("not enough 'y' data").into());
            }
            ys.sort_by(f64::total_cmp);
            let ny = ys.len();
            let nyf = usize_f64(ny);
            // Evaluate sup / directional difference `F_x(t) - F_y(t)` at all jump points.
            let mut all_pts = Vec::with_capacity(nx.saturating_add(ny));
            all_pts.extend(&xs);
            all_pts.extend(&ys);
            all_pts.sort_by(f64::total_cmp);
            let mut d_plus = 0.0_f64;
            let mut d_minus = 0.0_f64;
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
            let cdf_fn = self.resolve_fun_arg(y_val, env_id)?;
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
            let mut call_args = Vec::with_capacity(extra.len().saturating_add(1));
            call_args.push((
                None,
                RVal::dbl_vec(xs.iter().copied().map(RDouble::from_f64).collect()),
            ));
            call_args.extend(extra);
            let cdf_out = self
                .invoke_evaluated_callable(cdf_fn, call_args, env_id)?
                .value;
            let u_vals: Vec<f64> = to_dbl_vec(&cdf_out, warns)?
                .into_iter()
                .map(RDouble::to_f64)
                .collect();
            if u_vals.len() != nx {
                return Err(
                    rt_err("CDF in ks.test must return a vector matching length(x)").into(),
                );
            }
            let mut d_plus = 0.0_f64;
            let mut d_minus = 0.0_f64;
            for (i, &ui) in u_vals.iter().enumerate() {
                d_plus = d_plus.max(usize_f64(i.saturating_add(1)) / nxf - ui);
                d_minus = d_minus.max(ui - usize_f64(i) / nxf);
            }
            let d = match alt {
                AltHypothesis::TwoSided => d_plus.max(d_minus),
                AltHypothesis::Greater => d_plus,
                AltHypothesis::Less => d_minus,
            };
            (
                d,
                nxf,
                "Asymptotic one-sample Kolmogorov-Smirnov test".to_owned(),
            )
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

    /// Evaluates two-sample variance $F$-test `var.test(x, y, ratio = 1, alternative = "two.sided", conf.level = 0.95)`.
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
    fn eval_var_test(args: &[(Option<String>, RVal)], warns: &mut Vec<&'static str>) -> FlowResult {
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

    /// Evaluates `cor.test(x, y, alternative = "two.sided", method = c("pearson", "kendall", "spearman"), conf.level = 0.95)`.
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
    #[allow(clippy::too_many_lines)]
    fn eval_cor_test(args: &[(Option<String>, RVal)], warns: &mut Vec<&'static str>) -> FlowResult {
        let x_val = req_arg(args, "x", 0)?;
        let y_val = req_arg(args, "y", 1)?;
        let alt = AltHypothesis::from_r_str(&opt_str_arg_or(args, "alternative", 2, "two.sided")?)?;
        let m_str = opt_str_arg_or(args, "method", 3, "pearson")?;
        let method = CorMethod::from_r_str(&m_str)?;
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
            &x_rd,
            n,
            1,
            Some((&y_rd, 1)),
            NaUsePolicy::Everything,
            method,
            true,
        )
        .ok()
        .and_then(|(_, _, v)| v.first().copied())
        .map_or(0.0, RDouble::to_f64);

        match method {
            CorMethod::Pearson => {
                let df = nf - 2.0;
                let denom = r_est.mul_add(-r_est, 1.0).max(1e-30).sqrt();
                let t_stat = r_est * df.sqrt() / denom;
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
                Ok(EvalOutput::vis(build_htest_rval(HtestSpec {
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
                })))
            }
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
                        let dx =
                            xs.get(i).copied().unwrap_or(0.0) - xs.get(j).copied().unwrap_or(0.0);
                        let dy =
                            ys.get(i).copied().unwrap_or(0.0) - ys.get(j).copied().unwrap_or(0.0);
                        let prod = dx * dy;
                        if prod > 0.0 {
                            s_score += 1.0;
                        } else if prod < 0.0 {
                            s_score -= 1.0;
                        }
                    }
                }
                let var_s = nf * (nf - 1.0) * 2.0_f64.mul_add(nf, 5.0) / 18.0;
                let z = s_score / var_s.max(1e-30).sqrt();
                let p_val = match alt {
                    AltHypothesis::TwoSided => {
                        2.0 * pnorm(-z.abs(), 0.0, 1.0, TailSide::Lower, ProbScale::Linear)
                    }
                    AltHypothesis::Less => pnorm(z, 0.0, 1.0, TailSide::Lower, ProbScale::Linear),
                    AltHypothesis::Greater => {
                        pnorm(z, 0.0, 1.0, TailSide::Upper, ProbScale::Linear)
                    }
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
    fn eval_shapiro_test(
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let x_val = req_arg(args, "x", 0)?;
        let xs = collect_finite_sample(x_val, warns)?;
        let (w_stat, p_val) = shapiro_wilk_royston(&xs)?;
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

    /// Evaluates `kmeans(x, centers, iter.max = 10, nstart = 1, algorithm = c("Hartigan-Wong", "Lloyd", "Forgy", "MacQueen"))`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// S3 `"kmeans"` list [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-finite data, invalid `centers`, or unknown `algorithm` errors.
    #[allow(clippy::too_many_lines)]
    fn eval_kmeans(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let x_val = req_arg(args, "x", 0)?;
        let mut xt = extract_numeric_table(x_val, warns)?;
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

        let n = data.rows;
        let p = data.cols;
        let is_scalar_k = centers_arg.r_len_u64() == 1
            && centers_arg.attrs().and_then(|a| a.dim.as_ref()).is_none();

        let trial = if is_scalar_k {
            let k_i = to_int_vec(centers_arg, warns)?
                .first()
                .copied()
                .and_then(RInteger::to_finite_i32)
                .ok_or_else(|| rt_err("invalid 'centers' count"))?;
            let k = usize::try_from(k_i).map_err(|_| rt_err("invalid 'centers' count"))?;
            if [k == 0, k > n].into_iter().any(|b| b) {
                return Err(rt_err("more cluster centers than data points or k == 0").into());
            }
            self.sync_rng_from_global_seed()?;
            let sample_init = |rng: &mut rook_rt::SessionRng| -> KmeansTrial {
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
            let mut best_run = sample_init(&mut self.rng);
            let mut best_tot: f64 = best_run.withinss.iter().copied().sum();
            for _ in 1..nstart {
                let run = sample_init(&mut self.rng);
                let tot_w: f64 = run.withinss.iter().copied().sum();
                if tot_w < best_tot {
                    best_tot = tot_w;
                    best_run = run;
                }
            }
            self.publish_rng_to_global_seed();
            best_run
        } else {
            let ct = extract_numeric_table(centers_arg, warns)?;
            if [ct.ncols != p, ct.nrows == 0, ct.nrows > n]
                .into_iter()
                .any(|b| b)
            {
                return Err(rt_err("'centers' matrix dimensions do not match 'x'").into());
            }
            let init_c = ct.into_dense_matrix();
            run_kmeans_once(&data, &init_c, iter_max, &alg)
        };

        let nf = usize_f64(n);
        let mut totss = 0.0_f64;
        for col in 0..p {
            let mean_c: f64 = (0..n).map(|r| data.get(r, col)).sum::<f64>() / nf;
            totss += (0..n)
                .map(|r| {
                    let d = data.get(r, col) - mean_c;
                    d * d
                })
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

        Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
            elems: vec![
                RVal::int_vec(cluster_ints),
                centers_rval,
                RVal::scalar_dbl(RDouble::from_f64(totss)),
                RVal::dbl_vec(trial.withinss.into_iter().map(RDouble::from_f64).collect()),
                RVal::scalar_dbl(RDouble::from_f64(tot_withinss)),
                RVal::scalar_dbl(RDouble::from_f64(betweenss)),
                RVal::int_vec(size_ints),
                RVal::scalar_int(RInteger::from_raw_abi(
                    i32::try_from(trial.iters_used).unwrap_or(1),
                )),
                RVal::scalar_int(RInteger::from_raw_abi(trial.ifault)),
            ],
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(vec![
                    Some("cluster".to_owned()),
                    Some("centers".to_owned()),
                    Some("totss".to_owned()),
                    Some("withinss".to_owned()),
                    Some("tot.withinss".to_owned()),
                    Some("betweenss".to_owned()),
                    Some("size".to_owned()),
                    Some("iter".to_owned()),
                    Some("ifault".to_owned()),
                ]),
                class: Some(vec!["kmeans".to_owned()]),
                ..RAttrs::default()
            },
        }))))
    }
}

/// Cross-tabulates two equal-length R vectors `(x, y)` into an $R \times C$ [`DenseMatrix`] of non-`NA` pair counts.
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
fn cross_tabulate_two_vectors(x_val: &RVal, y_val: &RVal) -> RookResult<DenseMatrix> {
    let fx = coerce_to_factor_parts(x_val)?;
    let fy = coerce_to_factor_parts(y_val)?;
    if fx.codes.len() != fy.codes.len() {
        return Err(rt_err("'x' and 'y' must have the same length"));
    }
    let nr = fx.levels.len();
    let nc = fy.levels.len();
    if [nr < 2, nc < 2].into_iter().any(|b| b) {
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
