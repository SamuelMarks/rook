// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Regularized incomplete gamma (`pgamma_reg`, `qgamma_reg`) and incomplete beta (`pbeta_reg`, `qbeta_reg`).

use super::{extract_target_prob, gamma_fn, lbeta_fn, lgamma_fn, project_tail_prob};
use crate::rng::inv_std_normal_wichura;
use rook_core::{ProbScale, TailSide};

/// Evaluates regularized incomplete gamma `P(shape, x)` / `Q(shape, x)` across `(tail, scale)`.
///
/// # Arguments
/// * `x` - Evaluation point (`x <= 0` returns boundary `0` / `1`).
/// * `shape` - Positive shape parameter `a > 0` (`shape == 0` returns point mass at `0`).
/// * `tail` - [`TailSide::Lower`] (`P(a, x)`) or [`TailSide::Upper`] (`Q(a, x)`).
/// * `scale` - [`ProbScale::Linear`] or [`ProbScale::Log`].
///
/// # Returns
/// Regularized incomplete gamma probability or log-probability.
#[must_use]
pub fn pgamma_reg(x: f64, shape: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [x.is_nan(), shape.is_nan(), shape < 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    if shape == 0.0 {
        return if x < 0.0 {
            project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale)
        } else {
            project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale)
        };
    }
    if x <= 0.0 {
        return project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale);
    }
    if !x.is_finite() {
        return project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale);
    }
    if x < shape + 1.0 {
        let log_p = pgamma_series_log(x, shape);
        let p = log_p.exp().clamp(0.0, 1.0);
        let q = (-log_p.exp_m1()).clamp(0.0, 1.0);
        let log_q = (-p).ln_1p();
        project_tail_prob(p, q, log_p.min(0.0), log_q, tail, scale)
    } else {
        let log_q = pgamma_cf_upper_log(x, shape);
        let q = log_q.exp().clamp(0.0, 1.0);
        let p = (-log_q.exp_m1()).clamp(0.0, 1.0);
        let log_p = (-q).ln_1p();
        project_tail_prob(p, q, log_p, log_q.min(0.0), tail, scale)
    }
}

/// Computes `ln P(a, x)` for `0 < x < a + 1` via power series expansion.
///
/// # Arguments
/// * `x` - Positive point `< a + 1`.
/// * `a` - Positive shape.
///
/// # Returns
/// `ln P(a, x)`.
#[must_use]
fn pgamma_series_log(x: f64, a: f64) -> f64 {
    let mut ap = a;
    let mut term = 1.0 / a;
    let mut sum = term;
    for _ in 0..500 {
        ap += 1.0;
        term *= x / ap;
        sum += term;
        if term.abs() <= sum.abs() * 1e-16 {
            break;
        }
    }
    a.mul_add(x.ln(), -x - lgamma_fn(a)) + sum.ln()
}

/// Computes `ln Q(a, x)` for `x >= a + 1` via modified Lentz continued fraction.
///
/// # Arguments
/// * `x` - Positive point `>= a + 1`.
/// * `a` - Positive shape.
///
/// # Returns
/// `ln Q(a, x)`.
#[must_use]
fn pgamma_cf_upper_log(x: f64, a: f64) -> f64 {
    let tiny = 1e-300_f64;
    let mut b_term = x + 1.0 - a;
    let mut c_conv = 1.0 / tiny;
    let mut d_conv = 1.0 / b_term.max(tiny);
    let mut cf_val = d_conv;
    for step in 1_u32..=500 {
        let i_f = f64::from(step);
        let an = -i_f * (i_f - a);
        b_term += 2.0;
        let d_raw = an.mul_add(d_conv, b_term);
        d_conv = 1.0 / d_raw.abs().max(tiny).copysign(d_raw);
        let c_raw = b_term + an / c_conv;
        c_conv = c_raw.abs().max(tiny).copysign(c_raw);
        let del = d_conv * c_conv;
        cf_val *= del;
        if (del - 1.0).abs() <= 1e-15 {
            break;
        }
    }
    a.mul_add(x.ln(), -x - lgamma_fn(a)) + cf_val.ln()
}

/// Computes the Wilson-Hilferty or small-shape power-law starting seed for [`qgamma_reg`].
///
/// # Arguments
/// * `lower_p` - Target lower-tail probability in `(0, 1)`.
/// * `upper_p` - Target upper-tail probability in `(0, 1)`.
/// * `shape` - Positive gamma shape parameter.
///
/// # Returns
/// Positive initial quantile seed.
#[must_use]
fn qgamma_initial_seed(lower_p: f64, upper_p: f64, shape: f64) -> f64 {
    let u_norm = if lower_p <= upper_p {
        lower_p.clamp(1e-300, 0.5)
    } else {
        (1.0 - upper_p.clamp(1e-300, 0.5)).clamp(0.5, 1.0 - 1e-16)
    };
    let z = inv_std_normal_wichura(u_norm);
    if shape > 0.25 {
        let nine_a = 9.0 * shape;
        let cube = 1.0 - 1.0 / nine_a + z / nine_a.sqrt();
        if cube > 0.05 {
            shape * cube * cube * cube
        } else {
            (lower_p * gamma_fn(shape + 1.0))
                .powf(1.0 / shape)
                .max(1e-300)
        }
    } else {
        let lg = lgamma_fn(shape + 1.0);
        ((lower_p.ln() + lg) / shape).exp().max(1e-300)
    }
}

/// Evaluates inverse regularized incomplete gamma `qgamma(p, shape, rate = 1)` across `(tail, scale)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `shape` - Non-negative shape parameter `a >= 0`.
/// * `tail` - [`TailSide::Lower`] or [`TailSide::Upper`].
/// * `scale` - [`ProbScale::Linear`] or [`ProbScale::Log`].
///
/// # Returns
/// Quantile `x >= 0` satisfying `P(shape, x) == lower_p`.
#[must_use]
pub fn qgamma_reg(p: f64, shape: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [p.is_nan(), shape.is_nan(), shape < 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    let Some((lower_p, upper_p)) = extract_target_prob(p, tail, scale) else {
        return f64::NAN;
    };
    if [shape == 0.0, lower_p == 0.0].into_iter().any(|b| b) {
        return 0.0;
    }
    if upper_p == 0.0 {
        return f64::INFINITY;
    }
    let mut x = qgamma_initial_seed(lower_p, upper_p, shape);
    let lg_a = lgamma_fn(shape);
    let use_upper = upper_p < lower_p;
    let mut lo = 0.0_f64;
    let mut hi = f64::INFINITY;
    for _ in 0..48 {
        let err = if use_upper {
            upper_p - pgamma_reg(x, shape, TailSide::Upper, ProbScale::Linear)
        } else {
            pgamma_reg(x, shape, TailSide::Lower, ProbScale::Linear) - lower_p
        };
        if err > 0.0 {
            hi = x;
        } else {
            lo = x;
        }
        let log_pdf = (shape - 1.0).mul_add(x.ln(), -x - lg_a);
        let pdf = log_pdf.exp();
        let fallback = if hi.is_finite() {
            f64::midpoint(lo, hi)
        } else {
            (x * 2.0).max(1e-200)
        };
        let t = err / pdf.max(1e-300);
        let h_adj = 0.5 * (shape - 1.0 - x) / x;
        let denom = t.mul_add(-h_adj, 1.0).clamp(0.25, 4.0);
        let cand = x - t / denom;
        let next_x = if cand > lo && cand < hi {
            cand
        } else {
            fallback
        };
        if (next_x - x).abs() <= 1e-14 * x.max(1e-300) {
            x = next_x;
            break;
        }
        x = next_x;
    }
    x.max(0.0)
}

/// Evaluates regularized incomplete beta `I_x(a, b)` across `(tail, scale)`.
///
/// # Arguments
/// * `x` - Evaluation point (`<= 0` -> `0`, `>= 1` -> `1`).
/// * `a` - First positive shape parameter `a > 0`.
/// * `b` - Second positive shape parameter `b > 0`.
/// * `tail` - [`TailSide::Lower`] (`I_x(a, b)`) or [`TailSide::Upper`] (`1 - I_x(a, b)`).
/// * `scale` - [`ProbScale::Linear`] or [`ProbScale::Log`].
///
/// # Returns
/// Regularized incomplete beta probability or log-probability.
#[must_use]
pub fn pbeta_reg(x: f64, a: f64, b: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if x.is_nan() || [a, b].into_iter().any(|v| v.is_nan() || v <= 0.0) {
        return f64::NAN;
    }
    if x <= 0.0 {
        return project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale);
    }
    if x >= 1.0 {
        return project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale);
    }
    let split = (a + 1.0) / (a + b + 2.0);
    if x < split {
        let log_i = pbeta_cf_log(x, a, b);
        let lower = log_i.exp().clamp(0.0, 1.0);
        let upper = (-log_i.exp_m1()).clamp(0.0, 1.0);
        let log_u = (-lower).ln_1p();
        project_tail_prob(lower, upper, log_i.min(0.0), log_u, tail, scale)
    } else {
        let log_u = pbeta_cf_log(1.0 - x, b, a);
        let upper = log_u.exp().clamp(0.0, 1.0);
        let lower = (-log_u.exp_m1()).clamp(0.0, 1.0);
        let log_l = (-upper).ln_1p();
        project_tail_prob(lower, upper, log_l, log_u.min(0.0), tail, scale)
    }
}

/// Computes `ln I_x(a, b)` for `0 < x < (a + 1) / (a + b + 2)` via Lentz's continued fraction.
///
/// # Arguments
/// * `x` - Point in `(0, 1)`.
/// * `a` - First shape `> 0`.
/// * `b` - Second shape `> 0`.
///
/// # Returns
/// `ln I_x(a, b)`.
#[must_use]
fn pbeta_cf_log(x: f64, a: f64, b: f64) -> f64 {
    let tiny = 1e-300_f64;
    let qab = a + b;
    let qap = a + 1.0;
    let qam = a - 1.0;
    let mut c_conv = 1.0_f64;
    let d0 = 1.0 - qab * x / qap;
    let mut d_conv = 1.0 / d0.abs().max(tiny).copysign(d0);
    let mut cf_val = d_conv;
    for step in 1_u32..=400 {
        let m_idx = f64::from(step);
        let m2 = 2.0 * m_idx;
        let aa_even = m_idx * (b - m_idx) * x / ((qam + m2) * (a + m2));
        let de = aa_even.mul_add(d_conv, 1.0);
        d_conv = 1.0 / de.abs().max(tiny).copysign(de);
        let ce = 1.0 + aa_even / c_conv;
        c_conv = ce.abs().max(tiny).copysign(ce);
        cf_val *= d_conv * c_conv;

        let aa_odd = -(a + m_idx) * (qab + m_idx) * x / ((a + m2) * (qap + m2));
        let do_raw = aa_odd.mul_add(d_conv, 1.0);
        d_conv = 1.0 / do_raw.abs().max(tiny).copysign(do_raw);
        let co_raw = 1.0 + aa_odd / c_conv;
        c_conv = co_raw.abs().max(tiny).copysign(co_raw);
        let del = d_conv * c_conv;
        cf_val *= del;
        if (del - 1.0).abs() <= 1e-15 {
            break;
        }
    }
    let log_front = a.mul_add(x.ln(), b * (-x).ln_1p()) - lbeta_fn(a, b) - a.ln();
    log_front + cf_val.ln()
}

/// Computes the initial normal/power-law starting estimate in `(0, 1)` for [`qbeta_reg`].
///
/// # Arguments
/// * `lower_p` - Target lower-tail probability in `(0, 1)`.
/// * `upper_p` - Target upper-tail probability in `(0, 1)`.
/// * `a` - First positive shape parameter.
/// * `b` - Second positive shape parameter.
///
/// # Returns
/// Initial quantile seed clamped inside `(0, 1)`.
#[must_use]
fn qbeta_initial_seed(lower_p: f64, upper_p: f64, a: f64, b: f64) -> f64 {
    let u_norm = lower_p.clamp(1e-300, 1.0 - 1e-16);
    let z_norm = inv_std_normal_wichura(u_norm);
    if [a, b].into_iter().all(|v| v >= 1.0) {
        let al = z_norm.mul_add(z_norm, -3.0) / 6.0;
        let inv_first = 1.0 / 2.0_f64.mul_add(a, -1.0);
        let inv_second = 1.0 / 2.0_f64.mul_add(b, -1.0);
        let h_harm = 2.0 / (inv_first + inv_second);
        let asym = al + 5.0 / 6.0 - 2.0 / (3.0 * h_harm);
        let w_term =
            (inv_second - inv_first).mul_add(-asym, z_norm * (al + h_harm).sqrt() / h_harm);
        a / b.mul_add((2.0 * w_term).exp(), a)
    } else {
        let lna = (a / (a + b)).ln();
        let lnb = (b / (a + b)).ln();
        let t1 = (a * lna).exp() / a;
        let t2 = (b * lnb).exp() / b;
        let sum_t = t1 + t2;
        if lower_p < t1 / sum_t {
            (a * sum_t * lower_p).powf(1.0 / a)
        } else {
            1.0 - (b * sum_t * upper_p).powf(1.0 / b)
        }
    }
    .clamp(1e-300, 1.0 - 1e-16)
}

/// Evaluates inverse regularized incomplete beta `qbeta(p, a, b)` across `(tail, scale)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `a` - First positive shape parameter `a > 0`.
/// * `b` - Second positive shape parameter `b > 0`.
/// * `tail` - [`TailSide::Lower`] or [`TailSide::Upper`].
/// * `scale` - [`ProbScale::Linear`] or [`ProbScale::Log`].
///
/// # Returns
/// Quantile `x` in `[0, 1]`.
#[must_use]
pub fn qbeta_reg(p: f64, a: f64, b: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if p.is_nan() || [a, b].into_iter().any(|v| v.is_nan() || v <= 0.0) {
        return f64::NAN;
    }
    let Some((lower_p, upper_p)) = extract_target_prob(p, tail, scale) else {
        return f64::NAN;
    };
    if lower_p == 0.0 {
        return 0.0;
    }
    if upper_p == 0.0 {
        return 1.0;
    }
    let mut x_est = qbeta_initial_seed(lower_p, upper_p, a, b);
    let lb = lbeta_fn(a, b);
    let use_upper = upper_p < lower_p;
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    for _ in 0..56 {
        let err = if use_upper {
            upper_p - pbeta_reg(x_est, a, b, TailSide::Upper, ProbScale::Linear)
        } else {
            pbeta_reg(x_est, a, b, TailSide::Lower, ProbScale::Linear) - lower_p
        };
        if err > 0.0 {
            hi = x_est;
        } else {
            lo = x_est;
        }
        let log_pdf = (a - 1.0).mul_add(x_est.ln(), (b - 1.0) * (-x_est).ln_1p()) - lb;
        let pdf = log_pdf.exp();
        let mid = f64::midpoint(lo, hi);
        let step_ratio = err / pdf.max(1e-300);
        let h_adj = 0.5 * ((a - 1.0) / x_est - (b - 1.0) / (1.0 - x_est));
        let denom = step_ratio.mul_add(-h_adj, 1.0).clamp(0.25, 4.0);
        let cand = x_est - step_ratio / denom;
        let next_x = if cand > lo && cand < hi { cand } else { mid };
        if (next_x - x_est).abs() <= 1e-15 * x_est.max(1e-300) {
            x_est = next_x;
            break;
        }
        x_est = next_x;
    }
    x_est.clamp(0.0, 1.0)
}
