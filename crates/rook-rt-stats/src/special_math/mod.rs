// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room high-accuracy Special Mathematical Functions (`rook-rt-stats::special_math`).
//!
//! Implements `gamma`, `lgamma`, `digamma`, `trigamma`, `psigamma`, `factorial`, `lfactorial`,
//! `beta`, `lbeta`, `choose`, `lchoose`, `erf`, `erfc`, `erfcx`, `atan2`, hyperbolic and
//! `pi`-scaled trigonometric functions (`cospi`, `sinpi`, `tanpi`), regularized incomplete gamma
//! (`pgamma_reg`, `qgamma_reg`), regularized incomplete beta (`pbeta_reg`, `qbeta_reg`), and
//! cylindrical/modified Bessel functions (`besselJ`, `besselY`, `besselI`, `besselK`).

/// Gauss error functions (`erf`, `erfc`, `erfcx`) and cylindrical/modified Bessel functions.
///
mod bessel_erf;
/// Euler `gamma`, `lgamma`, `psigamma`, `factorial`, `beta`, `lbeta`, `choose`, and `lchoose`.
///
mod gamma_polygamma;
/// Regularized incomplete gamma (`pgamma_reg`, `qgamma_reg`) and incomplete beta (`pbeta_reg`, `qbeta_reg`).
///
mod inc_gamma_beta;

pub use bessel_erf::{bessel_i, bessel_j, bessel_k, bessel_y, erf_fn, erfc_fn, erfcx_fn};
pub use gamma_polygamma::{
    beta_fn, choose_fn, digamma_fn, factorial_fn, gamma_fn, lbeta_fn, lchoose_fn, lfactorial_fn,
    lgamma_fn, psigamma_fn, trigamma_fn,
};
pub use inc_gamma_beta::{pbeta_reg, pgamma_reg, qbeta_reg, qgamma_reg};

use rook_core::{ProbScale, TailSide};

/// Evaluates `cos(pi * x)` with exact zeros at half-integers (`k + 0.5`).
///
/// # Arguments
/// * `x` - Input angle in half-turns.
///
/// # Returns
/// `cos(pi * x)`, or `NaN` when `x` is non-finite.
#[must_use]
pub fn cospi_fn(x: f64) -> f64 {
    if !x.is_finite() {
        return f64::NAN;
    }
    let r = x.abs().rem_euclid(2.0);
    if (r - 0.5).abs() == 0.0 || (r - 1.5).abs() == 0.0 {
        return 0.0;
    }
    if r == 0.0 {
        return 1.0;
    }
    if (r - 1.0).abs() == 0.0 {
        return -1.0;
    }
    (core::f64::consts::PI * r).cos()
}

/// Evaluates `sin(pi * x)` with exact zeros at all integers.
///
/// # Arguments
/// * `x` - Input angle in half-turns.
///
/// # Returns
/// `sin(pi * x)`, or `NaN` when `x` is non-finite.
#[must_use]
pub fn sinpi_fn(x: f64) -> f64 {
    if !x.is_finite() {
        return f64::NAN;
    }
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let r = x.abs().rem_euclid(2.0);
    if r == 0.0 || (r - 1.0).abs() == 0.0 {
        return 0.0 * sign;
    }
    if (r - 0.5).abs() == 0.0 {
        return sign;
    }
    if (r - 1.5).abs() == 0.0 {
        return -sign;
    }
    sign * (core::f64::consts::PI * r).sin()
}

/// Evaluates `tan(pi * x)` returning `NaN` at half-integer poles (`k + 0.5`) per R 4.6 semantics.
///
/// # Arguments
/// * `x` - Input angle in half-turns.
///
/// # Returns
/// `tan(pi * x)`, or `NaN` at poles and non-finite inputs.
#[must_use]
pub fn tanpi_fn(x: f64) -> f64 {
    if !x.is_finite() {
        return f64::NAN;
    }
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let r = x.abs().rem_euclid(1.0);
    if r == 0.0 {
        return 0.0 * sign;
    }
    if (r - 0.5).abs() == 0.0 {
        return f64::NAN;
    }
    sign * (core::f64::consts::PI * r).tan()
}

/// Evaluates two-argument quadrant-preserving arc-tangent `atan2(y, x)`.
///
/// # Arguments
/// * `y` - Ordinate coordinate.
/// * `x` - Abscissa coordinate.
///
/// # Returns
/// Angle in `[-pi, pi]`.
#[must_use]
pub fn atan2_fn(y: f64, x: f64) -> f64 {
    y.atan2(x)
}

/// Evaluates hyperbolic cosine `cosh(x)`.
///
/// # Arguments
/// * `x` - Real argument.
///
/// # Returns
/// `cosh(x)`.
#[must_use]
pub fn cosh_fn(x: f64) -> f64 {
    x.cosh()
}

/// Evaluates hyperbolic sine `sinh(x)`.
///
/// # Arguments
/// * `x` - Real argument.
///
/// # Returns
/// `sinh(x)`.
#[must_use]
pub fn sinh_fn(x: f64) -> f64 {
    x.sinh()
}

/// Evaluates hyperbolic tangent `tanh(x)`.
///
/// # Arguments
/// * `x` - Real argument.
///
/// # Returns
/// `tanh(x)`.
#[must_use]
pub fn tanh_fn(x: f64) -> f64 {
    x.tanh()
}

/// Evaluates inverse hyperbolic cosine `acosh(x)` (`NaN` for `x < 1`).
///
/// # Arguments
/// * `x` - Real argument (`>= 1` for real result).
///
/// # Returns
/// `acosh(x)`.
#[must_use]
pub fn acosh_fn(x: f64) -> f64 {
    x.acosh()
}

/// Evaluates inverse hyperbolic sine `asinh(x)`.
///
/// # Arguments
/// * `x` - Real argument.
///
/// # Returns
/// `asinh(x)`.
#[must_use]
pub fn asinh_fn(x: f64) -> f64 {
    x.asinh()
}

/// Evaluates inverse hyperbolic tangent `atanh(x)` (`+-Inf` at `+-1`, `NaN` for `|x| > 1`).
///
/// # Arguments
/// * `x` - Real argument in `[-1, 1]`.
///
/// # Returns
/// `atanh(x)`.
#[must_use]
pub fn atanh_fn(x: f64) -> f64 {
    x.atanh()
}

/// Projects paired `(lower_p, upper_p)` and `(log_lower, log_upper)` probabilities onto `(tail, scale)`.
///
/// # Arguments
/// * `lower_p` - Linear lower-tail probability `P(X <= x)` in `[0, 1]`.
/// * `upper_p` - Linear upper-tail probability `P(X > x)` in `[0, 1]`.
/// * `log_lower` - Natural-log lower-tail probability `ln P(X <= x) <= 0`.
/// * `log_upper` - Natural-log upper-tail probability `ln P(X > x) <= 0`.
/// * `tail` - Requested [`TailSide`].
/// * `scale` - Requested [`ProbScale`].
///
/// # Returns
/// Selected tail probability in linear or natural-log scale.
#[must_use]
pub const fn project_tail_prob(
    lower_p: f64,
    upper_p: f64,
    log_lower: f64,
    log_upper: f64,
    tail: TailSide,
    scale: ProbScale,
) -> f64 {
    match (tail, scale) {
        (TailSide::Lower, ProbScale::Linear) => lower_p,
        (TailSide::Upper, ProbScale::Linear) => upper_p,
        (TailSide::Lower, ProbScale::Log) => log_lower,
        (TailSide::Upper, ProbScale::Log) => log_upper,
    }
}

/// Validates a `q*` probability input `p` under `(tail, scale)` and returns `(lower_p, upper_p)`.
///
/// Avoids `1 - p` cancellation via `expm1`, returning `None` when `p` lies outside `[0, 1]`
/// (`Linear`) or `(-Inf, 0]` (`Log`).
///
/// # Arguments
/// * `p` - Input probability or log-probability.
/// * `tail` - Active [`TailSide`].
/// * `scale` - Active [`ProbScale`].
///
/// # Returns
/// `Some((lower_p, upper_p))` when valid, or `None` on domain violation.
#[must_use]
pub fn extract_target_prob(p: f64, tail: TailSide, scale: ProbScale) -> Option<(f64, f64)> {
    if p.is_nan() {
        return None;
    }
    let (same, comp) = match scale {
        ProbScale::Linear => {
            if !(0.0..=1.0).contains(&p) {
                return None;
            }
            (p, (1.0 - p).clamp(0.0, 1.0))
        }
        ProbScale::Log => {
            if p > 0.0 {
                return None;
            }
            let lin = p.exp();
            let c = (-p.exp_m1()).clamp(0.0, 1.0);
            (lin, c)
        }
    };
    Some(match tail {
        TailSide::Lower => (same, comp),
        TailSide::Upper => (comp, same),
    })
}

/// Dekker/Knuth double-double (`~106`-bit) accumulator avoiding series cancellation in `besselJ`/`besselY`.
#[derive(Debug, Clone, Copy)]
pub(super) struct DoubleDouble {
    /// High-order IEEE-754 word.
    pub(super) hi: f64,
    /// Low-order rounding error residual.
    pub(super) lo: f64,
}

impl DoubleDouble {
    /// Zero constant in double-double precision.
    pub(super) const ZERO: Self = Self { hi: 0.0, lo: 0.0 };

    /// Wraps a scalar `f64`.
    ///
    /// # Arguments
    /// * `v` - Scalar value.
    ///
    /// # Returns
    /// Exact [`DoubleDouble`].
    pub(super) const fn from_f64(v: f64) -> Self {
        Self { hi: v, lo: 0.0 }
    }

    /// Error-free Knuth `TwoSum` addition of `self + other`.
    ///
    /// # Arguments
    /// * `other` - Addend [`DoubleDouble`].
    ///
    /// # Returns
    /// Normalized sum [`DoubleDouble`].
    pub(super) fn add(self, other: Self) -> Self {
        let s = self.hi + other.hi;
        let v = s - self.hi;
        let e = (self.hi - (s - v)) + (other.hi - v) + self.lo + other.lo;
        let hi = s + e;
        let lo = e - (hi - s);
        Self { hi, lo }
    }

    /// Error-free FMA `TwoProd` multiplication `self * factor`.
    ///
    /// # Arguments
    /// * `factor` - Scalar multiplier.
    ///
    /// # Returns
    /// Normalized product [`DoubleDouble`].
    #[allow(
        clippy::suboptimal_flops,
        reason = "Dekker/FMA TwoProd error-free transform requires unfused outer addition"
    )]
    pub(super) fn mul_f64(self, factor: f64) -> Self {
        let p = self.hi * factor;
        let err = self.hi.mul_add(factor, -p) + self.lo * factor;
        let hi = p + err;
        let lo = err - (hi - p);
        Self { hi, lo }
    }

    /// Collapses `(hi, lo)` back to IEEE-754 `f64`.
    ///
    /// # Returns
    /// Rounded `f64`.
    pub(super) fn to_f64(self) -> f64 {
        self.hi + self.lo
    }
}

/// Returns `true` when `(x, nu)` is outside the real Bessel domain (`x < 0`, `NaN`, or infinite `nu`).
///
/// # Arguments
/// * `x` - Real argument (`>= 0` required).
/// * `nu` - Real order (finite required).
///
/// # Returns
/// `true` when Bessel evaluation should return `NaN`.
#[must_use]
pub(super) fn invalid_bessel_args(x: f64, nu: f64) -> bool {
    [x.is_nan(), x < 0.0, !nu.is_finite()]
        .into_iter()
        .any(|b| b)
}

/// Evaluates Hankel's asymptotic expansion `(J_nu(x), Y_nu(x))` for large `x > 24`.
///
/// # Arguments
/// * `x` - Large positive argument.
/// * `nu` - Real order.
///
/// # Returns
/// `(J_nu(x), Y_nu(x))`.
#[must_use]
pub(super) fn bessel_jy_hankel(x: f64, nu: f64) -> (f64, f64) {
    let mu = 4.0 * nu * nu;
    let eight_x = 8.0 * x;
    let mut p = 1.0_f64;
    let mut q = 0.0_f64;
    let mut term = 1.0_f64;
    for k in 1_u32..=24 {
        let two_k_m1 = f64::from(k.saturating_mul(2).saturating_sub(1));
        term *= two_k_m1.mul_add(-two_k_m1, mu) / (f64::from(k) * eight_x);
        match k.checked_rem(4).unwrap_or(0) {
            1 => q += term,
            2 => p -= term,
            3 => q -= term,
            _ => p += term,
        }
        if term.abs() < 1e-16 {
            break;
        }
    }
    let phase_shift = 0.5_f64.mul_add(nu, 0.25);
    let chi = phase_shift.mul_add(-core::f64::consts::PI, x);
    let (sin_c, cos_c) = chi.sin_cos();
    let amp = (2.0 / (core::f64::consts::PI * x)).sqrt();
    let jv = amp * (p.mul_add(cos_c, -q * sin_c));
    let yv = amp * (p.mul_add(sin_c, q * cos_c));
    (jv, yv)
}
