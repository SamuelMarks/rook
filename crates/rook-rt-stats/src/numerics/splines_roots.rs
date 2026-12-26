// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 1-D root-finding (`uniroot`), `polyroot`, cubic splines (`CubicSplineModel`), and `optimize`.

use super::{
    Cpx, ExtendInt, Optimize1dResult, ScalarCallback, SplineMethod, UnirootResult, f64_at,
    prepare_sorted_knots, set_at, usize_to_f64,
};
use crate::special_math::{cospi_fn, sinpi_fn};
use rook_core::{RComplex, RDouble};
use rook_error::{RookError, RookResult};
use rook_rt_linalg::blocked_linalg::clean_room_blocked_solve;
use rook_rt_linalg::linalg::DenseMatrix;

/// Three-point `(a, b, c)` abscissa and ordinate snapshot for Brent-Dekker root finding.
#[derive(Debug, Clone, Copy)]
struct BrentIqTriplet {
    /// Previous iterate abscissa.
    pt_a: f64,
    /// Best current iterate abscissa.
    pt_b: f64,
    /// Opposite-sign bracket abscissa.
    pt_c: f64,
    /// `f(pt_a)`.
    fa: f64,
    /// `f(pt_b)`.
    fb: f64,
    /// `f(pt_c)`.
    fc: f64,
}

/// Finds a root of `f(x) == 0` in `[lower, upper]` via Brent-Dekker inverse quadratic / secant / bisection.
///
/// # Arguments
/// * `func` - Fallible real scalar objective `f(x)`.
/// * `lower` - Finite lower bracket endpoint.
/// * `upper` - Finite upper bracket endpoint (`lower < upper`).
/// * `tol` - Convergence tolerance (`> 0`).
/// * `maxiter` - Maximum iteration budget (`>= 1`).
/// * `extend_int` - [`ExtendInt`] bracket-extension mode.
///
/// # Returns
/// Converged [`UnirootResult`].
///
/// # Errors
/// Propagates callback errors, [`RookError::DistributionDomainError`] on invalid interval/same-sign
/// endpoints (when `extend_int == ExtendInt::No`), or [`RookError::OptimizerNonConvergence`] (`E1203`).
pub fn uniroot_brent(
    func: ScalarCallback<'_>,
    lower: f64,
    upper: f64,
    tol: f64,
    maxiter: u32,
    extend_int: ExtendInt,
) -> RookResult<UnirootResult> {
    let bad_iv = [!lower.is_finite(), !upper.is_finite(), lower >= upper].contains(&true);
    let bad_tol = [!tol.is_finite(), tol <= 0.0, maxiter == 0].contains(&true);
    if [bad_iv, bad_tol].contains(&true) {
        return Err(RookError::DistributionDomainError {
            distribution: "uniroot",
            detail: "invalid interval or tolerance in uniroot()".to_owned(),
        });
    }
    let (mut pt_a, mut pt_b, mut fa, mut fb) =
        bracket_uniroot_endpoints(func, lower, upper, maxiter, extend_int)?;
    if [fa == 0.0, fb == 0.0].into_iter().any(|b| b) {
        return Ok(UnirootResult {
            root: if fa == 0.0 { pt_a } else { pt_b },
            f_root: 0.0,
            iter: 0,
            estim_prec: 0.0,
        });
    }
    let mut pt_c = pt_a;
    let mut fc = fa;
    let mut d_step = pt_b - pt_a;
    let mut e_step = d_step;

    for iter in 1..=maxiter {
        if fb.signum() == fc.signum() {
            pt_c = pt_a;
            fc = fa;
            d_step = pt_b - pt_a;
            e_step = d_step;
        }
        if fc.abs() < fb.abs() {
            pt_a = pt_b;
            pt_b = pt_c;
            pt_c = pt_a;
            fa = fb;
            fb = fc;
            fc = fa;
        }
        let tol1 = (2.0 * f64::EPSILON).mul_add(pt_b.abs(), 0.5 * tol);
        let xm = 0.5 * (pt_c - pt_b);
        if [xm.abs() <= tol1, fb == 0.0].into_iter().any(|cond| cond) {
            return Ok(UnirootResult {
                root: pt_b,
                f_root: fb,
                iter,
                estim_prec: xm.abs(),
            });
        }
        let pts = BrentIqTriplet {
            pt_a,
            pt_b,
            pt_c,
            fa,
            fb,
            fc,
        };
        (d_step, e_step) = brent_iq_step(pts, xm, tol1, d_step, e_step);
        pt_a = pt_b;
        fa = fb;
        pt_b += if d_step.abs() > tol1 {
            d_step
        } else {
            tol1.copysign(xm)
        };
        fb = func(pt_b)?;
    }
    Err(RookError::OptimizerNonConvergence {
        method: "uniroot",
        iterations: maxiter,
        detail: format!(
            "did not converge within {maxiter} iterations; last bracket width {}",
            (pt_c - pt_b).abs()
        ),
    })
}

/// Computes one Brent-Dekker inverse-quadratic / secant / bisection step `(d_step, e_step)`.
///
/// # Arguments
/// * `pts` - Current [`BrentIqTriplet`] snapshot.
/// * `xm` - Bisection half-step `0.5 * (pt_c - pt_b)`.
/// * `tol1` - Effective local tolerance.
/// * `d_prev` - Previous accepted step.
/// * `e_prev` - Penultimate step bound.
///
/// # Returns
/// Updated `(d_step, e_step)` pair.
#[must_use]
fn brent_iq_step(pts: BrentIqTriplet, xm: f64, tol1: f64, d_prev: f64, e_prev: f64) -> (f64, f64) {
    if ![e_prev.abs() >= tol1, pts.fa.abs() > pts.fb.abs()]
        .into_iter()
        .all(|cond| cond)
    {
        return (xm, xm);
    }
    let ratio_s = pts.fb / pts.fa;
    let (mut p_num, mut q_den) = if (pts.pt_a - pts.pt_c).abs() == 0.0 {
        (2.0 * xm * ratio_s, 1.0 - ratio_s)
    } else {
        let q0 = pts.fa / pts.fc;
        let r0 = pts.fb / pts.fc;
        (
            ratio_s * ((2.0 * xm * q0).mul_add(q0 - r0, -(pts.pt_b - pts.pt_a) * (r0 - 1.0))),
            (q0 - 1.0) * (r0 - 1.0) * (ratio_s - 1.0),
        )
    };
    if p_num > 0.0 {
        q_den = -q_den;
    }
    p_num = p_num.abs();
    let bound1 = 3.0_f64.mul_add(xm * q_den, -(tol1 * q_den).abs());
    let bound2 = (e_prev * q_den).abs();
    if 2.0 * p_num < bound1.min(bound2) {
        (p_num / q_den, d_prev)
    } else {
        (xm, xm)
    }
}

/// Validates or expands `[a, b]` until `f(a)` and `f(b)` have opposite signs (or hit `0.0`).
///
/// # Arguments
/// * `func` - Mutable objective callback.
/// * `a` - Initial lower bound.
/// * `b` - Initial upper bound.
/// * `maxiter` - Expansion step limit.
/// * `extend_int` - [`ExtendInt`] mode.
///
/// # Returns
/// `(a, b, f(a), f(b))` with opposite signs or exact root.
///
/// # Errors
/// Propagates callback errors, [`RookError::DistributionDomainError`] when `extend_int == ExtendInt::No`,
/// or [`RookError::OptimizerNonConvergence`] if expansion exhausts `maxiter`.
fn bracket_uniroot_endpoints(
    func: ScalarCallback<'_>,
    mut a: f64,
    mut b: f64,
    maxiter: u32,
    extend_int: ExtendInt,
) -> RookResult<(f64, f64, f64, f64)> {
    let mut fa = func(a)?;
    let mut fb = func(b)?;
    if [fa == 0.0, fb == 0.0, fa.signum() != fb.signum()]
        .into_iter()
        .any(|cond| cond)
    {
        return Ok((a, b, fa, fb));
    }
    if extend_int == ExtendInt::No {
        return Err(RookError::DistributionDomainError {
            distribution: "uniroot",
            detail: "f() values at end points not of opposite sign".to_owned(),
        });
    }
    let mut delta = (b - a).max(1e-7);
    for _ in 0..maxiter {
        let expand_left = match extend_int {
            ExtendInt::Yes | ExtendInt::No => true,
            ExtendInt::UpX => fa > 0.0,
            ExtendInt::DownX => fa < 0.0,
        };
        let expand_right = match extend_int {
            ExtendInt::Yes | ExtendInt::No => true,
            ExtendInt::UpX => fb < 0.0,
            ExtendInt::DownX => fb > 0.0,
        };
        if expand_left {
            a -= delta;
            fa = func(a)?;
        }
        if expand_right {
            b += delta;
            fb = func(b)?;
        }
        if [fa == 0.0, fb == 0.0, fa.signum() != fb.signum()]
            .into_iter()
            .any(|cond| cond)
        {
            return Ok((a, b, fa, fb));
        }
        delta *= 2.0;
    }
    Err(RookError::OptimizerNonConvergence {
        method: "uniroot",
        iterations: maxiter,
        detail: "failed to extend interval to opposite-sign endpoints".to_owned(),
    })
}

/// Refines `z_cur` in-place by simultaneous cubic-convergence Aberth-Ehrlich steps.
///
/// # Arguments
/// * `monic` - Monic polynomial coefficients `[c_0, ..., c_{deg-1}, 1]`.
/// * `deg` - Polynomial degree (`>= 2`).
/// * `z_cur` - Mutable candidate root array of length `deg`.
fn aberth_refine_roots(monic: &[Cpx], deg: usize, z_cur: &mut [Cpx]) {
    for _ in 0..250 {
        let mut max_step = 0.0_f64;
        for k in 0..deg {
            let zk = z_cur.get(k).copied().unwrap_or(Cpx::ZERO);
            let mut p_val = Cpx::ONE;
            let mut dp_val = Cpx::ZERO;
            for idx in (0..deg).rev() {
                dp_val = dp_val.mul(zk).add(p_val);
                let ck = monic.get(idx).copied().unwrap_or(Cpx::ZERO);
                p_val = p_val.mul(zk).add(ck);
            }
            if p_val.norm() <= 1e-14 * (1.0 + zk.norm().powi(i32::try_from(deg).unwrap_or(2))) {
                continue;
            }
            let safe_dp = Cpx::new(dp_val.re.abs().max(1e-300).copysign(dp_val.re), dp_val.im);
            let newton = p_val.div(safe_dp);
            let mut repel = Cpx::ZERO;
            for j in 0..deg {
                if j != k {
                    let diff = zk.sub(z_cur.get(j).copied().unwrap_or(Cpx::ZERO));
                    let safe_diff = Cpx::new(diff.re.abs().max(1e-300).copysign(diff.re), diff.im);
                    repel = repel.add(Cpx::ONE.div(safe_diff));
                }
            }
            let denom = Cpx::ONE.sub(newton.mul(repel));
            let safe_denom = Cpx::new(denom.re.abs().max(1e-300).copysign(denom.re), denom.im);
            let step = newton.div(safe_denom);
            max_step = max_step.max(step.norm());
            set_at(z_cur, k, zk.sub(step));
        }
        if max_step <= 1e-14 {
            break;
        }
    }
}

/// Finds all complex roots of `c_0 + c_1*z + ... + c_d*z^d = 0` (`polyroot(z)`).
///
/// Uses simultaneous cubic-convergence Aberth-Ehrlich iteration.
///
/// # Arguments
/// * `coeffs` - Ascending-degree polynomial coefficients `[c_0, c_1, ..., c_d]`.
///
/// # Returns
/// Vector of `d` complex roots (after stripping trailing zero leading coefficients).
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] if `coeffs` contains `NA`/`NaN`/`Inf`.
pub fn polyroot_aberth(coeffs: &[RComplex]) -> RookResult<Vec<RComplex>> {
    let mut cpx = Vec::with_capacity(coeffs.len());
    for &item in coeffs {
        let re = item.re.to_f64();
        let im = item.im.to_f64();
        if [!re.is_finite(), !im.is_finite()].into_iter().any(|b| b) {
            return Err(RookError::DistributionDomainError {
                distribution: "polyroot",
                detail: "invalid polynomial coefficient in polyroot()".to_owned(),
            });
        }
        cpx.push(Cpx::new(re, im));
    }
    while cpx.last().is_some_and(|c| c.norm() == 0.0) {
        let _ = cpx.pop();
    }
    if cpx.len() <= 1 {
        return Ok(Vec::new());
    }
    let mut zero_count = 0_usize;
    while cpx.first().is_some_and(|c| c.norm() == 0.0) {
        zero_count = zero_count.saturating_add(1);
        let _ = cpx.remove(0);
    }
    let mut roots = vec![RComplex::from_f64_pair(0.0, 0.0); zero_count];
    let deg = cpx.len().saturating_sub(1);
    if deg == 0 {
        return Ok(roots);
    }
    let lead = cpx.last().copied().unwrap_or(Cpx::ONE);
    let monic: Vec<Cpx> = cpx.into_iter().map(|c| c.div(lead)).collect();
    if deg == 1 {
        let c0 = monic.first().copied().unwrap_or(Cpx::ZERO);
        roots.push(RComplex::from_f64_pair(-c0.re, -c0.im));
        return Ok(roots);
    }
    let max_mod = monic
        .get(..deg)
        .unwrap_or(&[])
        .iter()
        .fold(0.0_f64, |acc, c| acc.max(c.norm()));
    let radius = (1.0 + max_mod).min(1e12);
    let deg_f = usize_to_f64(deg);
    let mut z_cur: Vec<Cpx> = (0..deg)
        .map(|k| {
            let frac_pi = 2.0 * (usize_to_f64(k) + 0.137) / deg_f;
            let r_k = radius * 0.05_f64.mul_add(usize_to_f64(k) / deg_f, 0.85);
            Cpx::new(r_k * cospi_fn(frac_pi), r_k * sinpi_fn(frac_pi))
        })
        .collect();

    aberth_refine_roots(&monic, deg, &mut z_cur);
    for z in z_cur {
        roots.push(RComplex::from_f64_pair(z.re, z.im));
    }
    Ok(roots)
}

/// Fitted piecewise cubic polynomial `S_i(x) = y_i + b_i dx + c_i dx^2 + d_i dx^3` (`dx = x - x_i`).
#[derive(Debug, Clone, PartialEq)]
pub struct CubicSplineModel {
    /// Strictly increasing knot abscissae (`len == n >= 2`).
    pub knots_x: Vec<f64>,
    /// Knot ordinates `y_i` (`len == n`).
    pub knots_y: Vec<f64>,
    /// First-derivative coefficients `b_i = S'(x_i)` (`len == n`).
    pub coef_b: Vec<f64>,
    /// Quadratic coefficients `c_i = S''(x_i) / 2` (`len == n`).
    pub coef_c: Vec<f64>,
    /// Cubic coefficients `d_i = S'''(x_i+) / 6` (`len == n`).
    pub coef_d: Vec<f64>,
    /// Spline construction method (controls periodic wrap-around & natural linear extrapolation).
    pub method: SplineMethod,
}

impl CubicSplineModel {
    /// Fits a [`CubicSplineModel`] to `(xs, ys)` under `method`.
    ///
    /// # Arguments
    /// * `xs` - Knot abscissae.
    /// * `ys` - Knot ordinates.
    /// * `method` - [`SplineMethod`].
    ///
    /// # Returns
    /// Fitted [`CubicSplineModel`].
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] if fewer than 2 unique non-`NA` knots exist,
    /// or if `method == SplineMethod::Periodic` and `y[0] != y[n - 1]`.
    pub fn fit(xs: &[RDouble], ys: &[RDouble], method: SplineMethod) -> RookResult<Self> {
        let (kx, ky) = prepare_sorted_knots(xs, ys)?;
        let n = kx.len();
        if n < 2 {
            return Err(RookError::DistributionDomainError {
                distribution: "spline",
                detail: "need at least 2 unique non-NA points for spline()".to_owned(),
            });
        }
        if method == SplineMethod::Periodic {
            let y_first = ky.first().copied().unwrap_or(0.0);
            let y_last = ky.last().copied().unwrap_or(0.0);
            if (y_first - y_last).abs() > 1e-12 * (1.0 + y_first.abs().max(y_last.abs())) {
                return Err(RookError::DistributionDomainError {
                    distribution: "spline",
                    detail: "spline: first and last y values must be equal for 'periodic'"
                        .to_owned(),
                });
            }
        }
        if n == 2 {
            let h = kx.get(1).copied().unwrap_or(1.0) - kx.first().copied().unwrap_or(0.0);
            let slope = if method == SplineMethod::Periodic {
                0.0
            } else {
                (ky.get(1).copied().unwrap_or(0.0) - ky.first().copied().unwrap_or(0.0)) / h
            };
            return Ok(Self {
                knots_x: kx,
                knots_y: ky,
                coef_b: vec![slope, slope],
                coef_c: vec![0.0, 0.0],
                coef_d: vec![0.0, 0.0],
                method,
            });
        }
        match method {
            SplineMethod::Natural | SplineMethod::Fmm => {
                Ok(fit_natural_or_fmm_spline(kx, ky, method))
            }
            SplineMethod::Periodic => Ok(fit_periodic_spline(kx, ky)),
            SplineMethod::MonoHFC => Ok(fit_fritsch_carlson_spline(kx, ky)),
        }
    }

    /// Evaluates the fitted cubic spline (or derivative `deriv` in `0..=3`) at `x_val`.
    ///
    /// # Arguments
    /// * `x_val` - Query abscissa.
    /// * `deriv` - Derivative order (`0` = value, `1` = `S'`, `2` = `S''`, `3` = `S'''`).
    ///
    /// # Returns
    /// Evaluated [`RDouble`] (`0.0` for `deriv > 3`, `NA_real_` for `NA` input).
    #[must_use]
    pub fn eval_one(&self, x_val: RDouble, deriv: usize) -> RDouble {
        if x_val.is_na_or_nan() {
            return RDouble::NA;
        }
        if deriv > 3 {
            return RDouble::ZERO;
        }
        let n_knots = self.knots_x.len();
        let x_first = f64_at(&self.knots_x, 0);
        let x_last = self.knots_x.last().copied().unwrap_or(0.0);
        let mut x_pt = x_val.to_f64();
        if self.method == SplineMethod::Periodic {
            let period = x_last - x_first;
            x_pt = x_first + (x_pt - x_first).rem_euclid(period);
        }
        if self.method == SplineMethod::Natural
            && ![x_pt >= x_first, x_pt <= x_last].into_iter().all(|b| b)
        {
            let y_last = self.knots_y.last().copied().unwrap_or(0.0);
            let b_last = self.coef_b.last().copied().unwrap_or(0.0);
            let (xb, yb, bb) = if x_pt < x_first {
                (x_first, f64_at(&self.knots_y, 0), f64_at(&self.coef_b, 0))
            } else {
                (x_last, y_last, b_last)
            };
            let dx = x_pt - xb;
            let res = match deriv {
                0 => bb.mul_add(dx, yb),
                1 => bb,
                _ => 0.0,
            };
            return RDouble::from_f64(res);
        }
        let seg = if x_pt <= x_first {
            0
        } else if x_pt >= x_last {
            n_knots.saturating_sub(2)
        } else {
            self.knots_x
                .partition_point(|&kx| kx <= x_pt)
                .saturating_sub(1)
                .min(n_knots.saturating_sub(2))
        };
        let dx = x_pt - f64_at(&self.knots_x, seg);
        let y_seg = f64_at(&self.knots_y, seg);
        let b_seg = f64_at(&self.coef_b, seg);
        let c_seg = f64_at(&self.coef_c, seg);
        let d_seg = f64_at(&self.coef_d, seg);
        let val = match deriv {
            0 => dx.mul_add(dx.mul_add(d_seg.mul_add(dx, c_seg), b_seg), y_seg),
            1 => dx.mul_add((3.0 * d_seg).mul_add(dx, 2.0 * c_seg), b_seg),
            2 => (6.0 * d_seg).mul_add(dx, 2.0 * c_seg),
            _ => 6.0 * d_seg,
        };
        RDouble::from_f64(val)
    }

    /// Evaluates the spline (or `deriv`-th derivative) over a slice `xout`.
    ///
    /// # Arguments
    /// * `xout` - Query abscissae.
    /// * `deriv` - Derivative order (`0..=3`).
    ///
    /// # Returns
    /// Vector of evaluated [`RDouble`] values.
    #[must_use]
    pub fn eval_slice(&self, xout: &[RDouble], deriv: usize) -> Vec<RDouble> {
        xout.iter().map(|&x| self.eval_one(x, deriv)).collect()
    }
}

/// Solves a tridiagonal linear system `l_i x_{i-1} + diag_i x_i + u_i x_{i+1} = rhs_i`.
///
/// # Arguments
/// * `lower` - Subdiagonal entries of length `m - 1`.
/// * `diag` - Main diagonal entries of length `m`.
/// * `upper` - Superdiagonal entries of length `m - 1`.
/// * `rhs` - Right-hand side vector of length `m`.
///
/// # Returns
/// Solution vector of length `m`.
#[must_use]
fn solve_tridiagonal(
    lower: &[f64],
    mut diag: Vec<f64>,
    upper: &[f64],
    mut rhs: Vec<f64>,
) -> Vec<f64> {
    let m = diag.len();
    for i in 1..m {
        let prev_d = diag.get(i.saturating_sub(1)).copied().unwrap_or(1.0);
        let factor = f64_at(lower, i.saturating_sub(1)) / prev_d;
        let prev_u = f64_at(upper, i.saturating_sub(1));
        let cur_d = diag.get(i).copied().unwrap_or(1.0);
        set_at(&mut diag, i, factor.mul_add(-prev_u, cur_d));
        let prev_r = f64_at(&rhs, i.saturating_sub(1));
        let cur_r = f64_at(&rhs, i);
        set_at(&mut rhs, i, factor.mul_add(-prev_r, cur_r));
    }
    let mut sol = vec![0.0_f64; m];
    let last = m.saturating_sub(1);
    let last_val = f64_at(&rhs, last) / diag.get(last).copied().unwrap_or(1.0);
    set_at(&mut sol, last, last_val);
    for i in (0..last).rev() {
        let r_i = f64_at(&rhs, i);
        let u_i = f64_at(upper, i);
        let next_x = f64_at(&sol, i.saturating_add(1));
        let d_i = diag.get(i).copied().unwrap_or(1.0);
        set_at(&mut sol, i, u_i.mul_add(-next_x, r_i) / d_i);
    }
    sol
}

/// Fits `"natural"` or `"fmm"` (not-a-knot third-derivative continuity) cubic spline.
///
/// # Arguments
/// * `kx` - Strictly increasing knot abscissae (`len >= 3`).
/// * `ky` - Knot ordinates.
/// * `method` - [`SplineMethod::Natural`] or [`SplineMethod::Fmm`].
///
/// # Returns
/// Fitted [`CubicSplineModel`].
#[must_use]
fn fit_natural_or_fmm_spline(kx: Vec<f64>, ky: Vec<f64>, method: SplineMethod) -> CubicSplineModel {
    let n = kx.len();
    let segs = n.saturating_sub(1);
    let mut h = Vec::with_capacity(segs);
    let mut slope = Vec::with_capacity(segs);
    for i in 0..segs {
        let hi = f64_at(&kx, i.saturating_add(1)) - f64_at(&kx, i);
        let si = (f64_at(&ky, i.saturating_add(1)) - f64_at(&ky, i)) / hi;
        h.push(hi);
        slope.push(si);
    }
    let c_vec = if [n == 3, method == SplineMethod::Fmm].into_iter().all(|b| b) {
        let h0 = h.first().copied().unwrap_or(1.0);
        let h1 = h.get(1).copied().unwrap_or(1.0);
        let c_const = (f64_at(&slope, 1) - f64_at(&slope, 0)) / (h0 + h1);
        vec![c_const, c_const, c_const]
    } else if method == SplineMethod::Natural {
        let m = n.saturating_sub(2);
        let mut lower = Vec::with_capacity(m.saturating_sub(1));
        let mut diag = Vec::with_capacity(m);
        let mut upper = Vec::with_capacity(m.saturating_sub(1));
        let mut rhs = Vec::with_capacity(m);
        for i in 1..segs {
            let hm1 = h.get(i.saturating_sub(1)).copied().unwrap_or(1.0);
            let hi = h.get(i).copied().unwrap_or(1.0);
            diag.push(2.0 * (hm1 + hi));
            rhs.push(3.0 * (f64_at(&slope, i) - f64_at(&slope, i.saturating_sub(1))));
            if i < segs.saturating_sub(1) {
                lower.push(hi);
                upper.push(hi);
            }
        }
        let interior = solve_tridiagonal(&lower, diag, &upper, rhs);
        let mut all_c = Vec::with_capacity(n);
        all_c.push(0.0);
        all_c.extend(interior);
        all_c.push(0.0);
        all_c
    } else {
        let mut mat = DenseMatrix::zeros(n, n);
        let mut rhs = DenseMatrix::zeros(n, 1);
        let h0 = h.first().copied().unwrap_or(1.0);
        let h1 = h.get(1).copied().unwrap_or(1.0);
        mat.set(0, 0, h1);
        mat.set(0, 1, -(h0 + h1));
        mat.set(0, 2, h0);
        for i in 1..segs {
            let hm1 = h.get(i.saturating_sub(1)).copied().unwrap_or(1.0);
            let hi = h.get(i).copied().unwrap_or(1.0);
            mat.set(i, i.saturating_sub(1), hm1);
            mat.set(i, i, 2.0 * (hm1 + hi));
            mat.set(i, i.saturating_add(1), hi);
            rhs.set(
                i,
                0,
                3.0 * (slope.get(i).copied().unwrap_or(0.0)
                    - slope.get(i.saturating_sub(1)).copied().unwrap_or(0.0)),
            );
        }
        let hn2 = h.get(segs.saturating_sub(2)).copied().unwrap_or(1.0);
        let hn1 = h.get(segs.saturating_sub(1)).copied().unwrap_or(1.0);
        mat.set(segs, n.saturating_sub(3), hn1);
        mat.set(segs, n.saturating_sub(2), -(hn2 + hn1));
        mat.set(segs, segs, hn2);
        clean_room_blocked_solve(&mat, &rhs).map_or_default(|sol| sol.data)
    };
    build_spline_from_c(kx, ky, &h, &slope, c_vec, method)
}

/// Fits a `"periodic"` cubic spline via cyclic system solve (`n >= 3`).
///
/// # Arguments
/// * `kx` - Strictly increasing knot abscissae (`len >= 3`).
/// * `ky` - Knot ordinates (`ky[0] == ky[n - 1]`).
///
/// # Returns
/// Fitted periodic [`CubicSplineModel`].
#[must_use]
fn fit_periodic_spline(kx: Vec<f64>, ky: Vec<f64>) -> CubicSplineModel {
    let n = kx.len();
    let m = n.saturating_sub(1);
    let mut h = Vec::with_capacity(m);
    let mut slope = Vec::with_capacity(m);
    for i in 0..m {
        let hi = f64_at(&kx, i.saturating_add(1)) - f64_at(&kx, i);
        let si = (f64_at(&ky, i.saturating_add(1)) - f64_at(&ky, i)) / hi;
        h.push(hi);
        slope.push(si);
    }
    let mut mat = DenseMatrix::zeros(m, m);
    let mut rhs = DenseMatrix::zeros(m, 1);
    for i in 0..m {
        let prev = if i == 0 {
            m.saturating_sub(1)
        } else {
            i.saturating_sub(1)
        };
        let next = (i.saturating_add(1)).checked_rem(m).unwrap_or(0);
        let h_prev = h.get(prev).copied().unwrap_or(1.0);
        let h_cur = h.get(i).copied().unwrap_or(1.0);
        mat.set(i, prev, h_prev);
        mat.set(i, i, 2.0 * (h_prev + h_cur));
        mat.set(i, next, mat.get(i, next) + h_cur);
        let s_cur = slope.get(i).copied().unwrap_or(0.0);
        let s_prev = slope.get(prev).copied().unwrap_or(0.0);
        rhs.set(i, 0, 3.0 * (s_cur - s_prev));
    }
    let mut c_vec = clean_room_blocked_solve(&mat, &rhs).map_or_default(|sol| sol.data);
    let c0 = c_vec.first().copied().unwrap_or(0.0);
    c_vec.push(c0);
    build_spline_from_c(kx, ky, &h, &slope, c_vec, SplineMethod::Periodic)
}

/// Recovers `(b_i, c_i, d_i)` from `c_i = S''(x_i) / 2` across all `n` knots.
///
/// # Arguments
/// * `kx` - Knot abscissae.
/// * `ky` - Knot ordinates.
/// * `h` - Knot spacings `x_{i+1} - x_i`.
/// * `slope` - Secant slopes `(y_{i+1} - y_i) / h_i`.
/// * `c_vec` - Quadratic coefficients `c_i`.
/// * `method` - [`SplineMethod`].
///
/// # Returns
/// Constructed [`CubicSplineModel`].
#[must_use]
fn build_spline_from_c(
    kx: Vec<f64>,
    ky: Vec<f64>,
    h: &[f64],
    slope: &[f64],
    c_vec: Vec<f64>,
    method: SplineMethod,
) -> CubicSplineModel {
    let n = kx.len();
    let segs = n.saturating_sub(1);
    let mut coef_b = vec![0.0_f64; n];
    let mut coef_d = vec![0.0_f64; n];
    for i in 0..segs {
        let hi = h.get(i).copied().unwrap_or(1.0);
        let si = f64_at(slope, i);
        let ci = f64_at(&c_vec, i);
        let ci1 = f64_at(&c_vec, i.saturating_add(1));
        let bi = (hi / 3.0).mul_add(-2.0_f64.mul_add(ci, ci1), si);
        let di = (ci1 - ci) / (3.0 * hi);
        set_at(&mut coef_b, i, bi);
        set_at(&mut coef_d, i, di);
    }
    let last_seg = segs.saturating_sub(1);
    let h_last = h.get(last_seg).copied().unwrap_or(1.0);
    let b_prev = f64_at(&coef_b, last_seg);
    let c_prev = f64_at(&c_vec, last_seg);
    let d_prev = f64_at(&coef_d, last_seg);
    let b_end = h_last.mul_add((3.0 * d_prev).mul_add(h_last, 2.0 * c_prev), b_prev);
    set_at(&mut coef_b, segs, b_end);
    CubicSplineModel {
        knots_x: kx,
        knots_y: ky,
        coef_b,
        coef_c: c_vec,
        coef_d,
        method,
    }
}

/// Fits Fritsch & Carlson (1980) monotone piecewise cubic Hermite spline (`"monoH.FC"`, `n >= 3`).
///
/// # Arguments
/// * `kx` - Strictly increasing knot abscissae (`len >= 3`).
/// * `ky` - Knot ordinates.
///
/// # Returns
/// Monotone [`CubicSplineModel`].
#[must_use]
fn fit_fritsch_carlson_spline(kx: Vec<f64>, ky: Vec<f64>) -> CubicSplineModel {
    let n = kx.len();
    let segs = n.saturating_sub(1);
    let mut h = Vec::with_capacity(segs);
    let mut delta = Vec::with_capacity(segs);
    for i in 0..segs {
        let hi = f64_at(&kx, i.saturating_add(1)) - f64_at(&kx, i);
        let di = (f64_at(&ky, i.saturating_add(1)) - f64_at(&ky, i)) / hi;
        h.push(hi);
        delta.push(di);
    }
    let mut m_slopes = vec![0.0_f64; n];
    set_at(&mut m_slopes, 0, f64_at(&delta, 0));
    set_at(&mut m_slopes, segs, delta.last().copied().unwrap_or(0.0));
    for i in 1..segs {
        let dm1 = f64_at(&delta, i.saturating_sub(1));
        let di = f64_at(&delta, i);
        let mi = if dm1 * di <= 0.0 {
            0.0
        } else {
            f64::midpoint(dm1, di)
        };
        set_at(&mut m_slopes, i, mi);
    }
    for i in 0..segs {
        let di = f64_at(&delta, i);
        if di == 0.0 {
            set_at(&mut m_slopes, i, 0.0);
            set_at(&mut m_slopes, i.saturating_add(1), 0.0);
        } else {
            let alpha = f64_at(&m_slopes, i) / di;
            let beta = f64_at(&m_slopes, i.saturating_add(1)) / di;
            let rad = alpha.hypot(beta);
            if rad > 3.0 {
                let tau = 3.0 / rad;
                set_at(&mut m_slopes, i, tau * alpha * di);
                set_at(&mut m_slopes, i.saturating_add(1), tau * beta * di);
            }
        }
    }
    let mut coef_c = vec![0.0_f64; n];
    let mut coef_d = vec![0.0_f64; n];
    for i in 0..segs {
        let hi = h.get(i).copied().unwrap_or(1.0);
        let di = f64_at(&delta, i);
        let b0 = f64_at(&m_slopes, i);
        let b1 = f64_at(&m_slopes, i.saturating_add(1));
        set_at(&mut coef_c, i, (3.0_f64.mul_add(di, -2.0 * b0) - b1) / hi);
        set_at(&mut coef_d, i, 2.0_f64.mul_add(-di, b0 + b1) / (hi * hi));
    }
    CubicSplineModel {
        knots_x: kx,
        knots_y: ky,
        coef_b: m_slopes,
        coef_c,
        coef_d,
        method: SplineMethod::MonoHFC,
    }
}

/// Active bracket and 3-point history state for [`optimize_1d_brent`].
struct BrentMinBracket {
    /// Active bracket lower bound.
    lo_a: f64,
    /// Active bracket upper bound.
    hi_b: f64,
    /// Best abscissa so far.
    best_x: f64,
    /// Second-best abscissa.
    sec_w: f64,
    /// Previous value of `sec_w`.
    third_v: f64,
    /// Objective at `best_x`.
    fx: f64,
    /// Objective at `sec_w`.
    fw: f64,
    /// Objective at `third_v`.
    fv: f64,
    /// Previous step `d`.
    d_step: f64,
    /// Penultimate step `e`.
    e_step: f64,
}

/// Minimizes (or maximizes when `maximum == true`) a 1-D function on `[lower, upper]`.
///
/// Uses Brent's (1973) golden-section + parabolic interpolation algorithm.
///
/// # Arguments
/// * `func` - Fallible scalar objective `f(x)`.
/// * `lower` - Finite lower interval bound.
/// * `upper` - Finite upper interval bound (`lower < upper`).
/// * `maximum` - `true` to maximize `func`, `false` to minimize `func`.
/// * `tol` - Convergence tolerance (`> 0`).
///
/// # Returns
/// Converged [`Optimize1dResult`].
///
/// # Errors
/// Propagates objective errors or [`RookError::DistributionDomainError`] on invalid bounds/tolerance.
pub fn optimize_1d_brent(
    func: ScalarCallback<'_>,
    lower: f64,
    upper: f64,
    maximum: bool,
    tol: f64,
) -> RookResult<Optimize1dResult> {
    let bad_iv = [!lower.is_finite(), !upper.is_finite(), lower >= upper].contains(&true);
    if [bad_iv, !tol.is_finite(), tol <= 0.0].contains(&true) {
        return Err(RookError::DistributionDomainError {
            distribution: "optimize",
            detail: "invalid interval or tolerance in optimize()".to_owned(),
        });
    }
    let sign = if maximum { -1.0 } else { 1.0 };
    let golden_c = 0.381_966_011_250_105_15_f64;
    let sqrt_eps = f64::EPSILON.sqrt();

    let init_x = golden_c.mul_add(upper - lower, lower);
    let init_f = sign * func(init_x)?;
    let mut st = BrentMinBracket {
        lo_a: lower,
        hi_b: upper,
        best_x: init_x,
        sec_w: init_x,
        third_v: init_x,
        fx: init_f,
        fw: init_f,
        fv: init_f,
        d_step: 0.0,
        e_step: 0.0,
    };

    for _ in 0..200 {
        let xm = f64::midpoint(st.lo_a, st.hi_b);
        let tol1 = sqrt_eps.mul_add(st.best_x.abs(), tol / 3.0);
        let tol2 = 2.0 * tol1;
        if (st.best_x - xm).abs() <= 0.5_f64.mul_add(-(st.hi_b - st.lo_a), tol2) {
            break;
        }
        (st.d_step, st.e_step) = brent_min_step(&st, xm, tol1, tol2, golden_c);
        let cand_u = if st.d_step.abs() >= tol1 {
            st.best_x + st.d_step
        } else {
            st.best_x + tol1.copysign(st.d_step)
        };
        let fu = sign * func(cand_u)?;
        update_brent_min_bracket(&mut st, cand_u, fu);
    }
    Ok(Optimize1dResult {
        location: st.best_x,
        objective: sign * st.fx,
    })
}

/// Updates [`BrentMinBracket`] after evaluating candidate point `cand_u` with value `fu`.
///
/// # Arguments
/// * `st` - Mutable [`BrentMinBracket`] state.
/// * `cand_u` - Candidate abscissa.
/// * `fu` - Scaled objective value at `cand_u`.
fn update_brent_min_bracket(st: &mut BrentMinBracket, cand_u: f64, fu: f64) {
    if fu <= st.fx {
        if cand_u >= st.best_x {
            st.lo_a = st.best_x;
        } else {
            st.hi_b = st.best_x;
        }
        st.third_v = st.sec_w;
        st.fv = st.fw;
        st.sec_w = st.best_x;
        st.fw = st.fx;
        st.best_x = cand_u;
        st.fx = fu;
    } else {
        if cand_u < st.best_x {
            st.lo_a = cand_u;
        } else {
            st.hi_b = cand_u;
        }
        if [fu <= st.fw, (st.sec_w - st.best_x).abs() == 0.0]
            .into_iter()
            .any(|cond| cond)
        {
            st.third_v = st.sec_w;
            st.fv = st.fw;
            st.sec_w = cand_u;
            st.fw = fu;
        } else if [
            fu <= st.fv,
            (st.third_v - st.best_x).abs() == 0.0,
            (st.third_v - st.sec_w).abs() == 0.0,
        ]
        .contains(&true)
        {
            st.third_v = cand_u;
            st.fv = fu;
        }
    }
}

/// Computes one parabolic or golden-section step `(d_step, e_step)` in [`optimize_1d_brent`].
///
/// # Arguments
/// * `st` - Current [`BrentMinBracket`] state.
/// * `xm` - Midpoint of `[lo_a, hi_b]`.
/// * `tol1` - Primary tolerance.
/// * `tol2` - `2 * tol1`.
/// * `golden_c` - Squared inverse golden ratio.
///
/// # Returns
/// `(d_step, e_step)` pair.
#[must_use]
fn brent_min_step(
    st: &BrentMinBracket,
    xm: f64,
    tol1: f64,
    tol2: f64,
    golden_c: f64,
) -> (f64, f64) {
    if st.e_step.abs() > tol1 {
        let r_term = (st.best_x - st.sec_w) * (st.fx - st.fv);
        let mut q_den = (st.best_x - st.third_v) * (st.fx - st.fw);
        let mut p_num = (st.best_x - st.third_v).mul_add(q_den, -(st.best_x - st.sec_w) * r_term);
        q_den = 2.0 * (q_den - r_term);
        if q_den > 0.0 {
            p_num = -p_num;
        } else {
            q_den = -q_den;
        }
        if [
            p_num.abs() < (0.5 * q_den * st.e_step).abs(),
            p_num > q_den * (st.lo_a - st.best_x),
            p_num < q_den * (st.hi_b - st.best_x),
        ]
        .into_iter()
        .all(|cond| cond)
        {
            let mut d_new = p_num / q_den;
            let u_cand = st.best_x + d_new;
            if [u_cand - st.lo_a < tol2, st.hi_b - u_cand < tol2]
                .into_iter()
                .any(|cond| cond)
            {
                d_new = tol1.copysign(xm - st.best_x);
            }
            return (d_new, st.d_step);
        }
    }
    let e_gold = if st.best_x >= xm {
        st.lo_a - st.best_x
    } else {
        st.hi_b - st.best_x
    };
    (golden_c * e_gold, e_gold)
}
