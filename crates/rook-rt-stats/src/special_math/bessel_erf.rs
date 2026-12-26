// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Gauss error functions (`erf`, `erfc`, `erfcx`) and cylindrical/modified Bessel functions.

use super::{
    DoubleDouble, bessel_jy_hankel, cospi_fn, gamma_fn, invalid_bessel_args, lgamma_fn, sinpi_fn,
};
use crate::rng::u64_to_f64_exact_53;

/// `1 / sqrt(pi)`.
const INV_SQRT_PI: f64 = 0.564_189_583_547_756_3;

/// Evaluates Gauss error function `erf(x)` to `< 1 ULP` using W. J. Cody's (1969) rational forms.
///
/// # Arguments
/// * `x` - Real input.
///
/// # Returns
/// `erf(x)` in `[-1, 1]`.
#[must_use]
#[allow(
    clippy::excessive_precision,
    reason = "W. J. Cody (1969) published minimax rational table constants"
)]
pub fn erf_fn(x: f64) -> f64 {
    if x.is_nan() {
        return f64::NAN;
    }
    let ax = x.abs();
    if ax <= 0.468_75 {
        if ax < 1e-16 {
            return core::f64::consts::FRAC_2_SQRT_PI * x;
        }
        let y_sq = ax * ax;
        let num = ((1.857_777_061_846_031_53e-1_f64
            .mul_add(y_sq, 3.161_123_743_870_565_60e0)
            .mul_add(y_sq, 1.138_641_541_510_501_56e2))
        .mul_add(y_sq, 3.774_852_376_853_020_21e2))
        .mul_add(y_sq, 3.209_377_589_138_469_47e3);
        let den = ((1.0_f64
            .mul_add(y_sq, 2.360_129_095_234_412_09e1)
            .mul_add(y_sq, 2.440_246_379_344_441_73e2))
        .mul_add(y_sq, 1.282_616_526_077_372_28e3))
        .mul_add(y_sq, 2.844_236_833_439_170_62e3);
        return x * (num / den);
    }
    let c = erfc_positive_tail(ax);
    let res = 1.0 - c;
    if x < 0.0 { -res } else { res }
}

/// Evaluates complementary error function `erfc(x) = 1 - erf(x)` without cancellation for `x > 0`.
///
/// # Arguments
/// * `x` - Real input.
///
/// # Returns
/// `erfc(x)` in `[0, 2]`.
#[must_use]
pub fn erfc_fn(x: f64) -> f64 {
    if x.is_nan() {
        return f64::NAN;
    }
    let ax = x.abs();
    if ax <= 0.468_75 {
        return 1.0 - erf_fn(x);
    }
    let c = erfc_positive_tail(ax);
    if x < 0.0 { 2.0 - c } else { c }
}

/// Evaluates scaled complementary error function `erfcx(x) = exp(x^2) * erfc(x)` for `x >= 0`.
///
/// # Arguments
/// * `x` - Non-negative real input (`x >= 0`).
///
/// # Returns
/// `exp(x^2) * erfc(x)`.
#[must_use]
#[allow(
    clippy::excessive_precision,
    reason = "W. J. Cody (1969) published minimax rational table constants"
)]
pub fn erfcx_fn(x: f64) -> f64 {
    if x.is_nan() {
        return f64::NAN;
    }
    if x < 0.468_75 {
        return (x * x).exp() * erfc_fn(x);
    }
    if !x.is_finite() {
        return 0.0;
    }
    if x <= 4.0 {
        let num = ((((((2.153_115_354_744_038_46e-8_f64
            .mul_add(x, 5.641_884_969_886_700_89e-1)
            .mul_add(x, 8.883_149_794_388_375_94e0))
        .mul_add(x, 6.611_919_063_714_162_95e1))
        .mul_add(x, 2.986_351_381_974_001_31e2))
        .mul_add(x, 8.819_522_212_417_690_90e2))
        .mul_add(x, 1.712_047_612_634_070_58e3))
        .mul_add(x, 2.051_078_377_826_071_47e3))
        .mul_add(x, 1.230_339_354_797_997_25e3);
        let den = ((((((1.0_f64
            .mul_add(x, 1.574_492_611_070_983_47e1)
            .mul_add(x, 1.176_939_508_913_124_99e2))
        .mul_add(x, 5.371_811_018_620_098_58e2))
        .mul_add(x, 1.621_389_574_566_690_19e3))
        .mul_add(x, 3.290_799_235_733_459_63e3))
        .mul_add(x, 4.362_619_090_143_247_16e3))
        .mul_add(x, 3.439_367_674_143_721_64e3))
        .mul_add(x, 1.230_339_354_803_749_42e3);
        return num / den;
    }
    if x > 1e8 {
        return INV_SQRT_PI / x;
    }
    let y = 1.0 / (x * x);
    let num = y
        * ((((1.631_538_713_730_209_78e-2_f64
            .mul_add(y, 3.053_266_349_612_323_44e-1)
            .mul_add(y, 3.603_448_999_498_044_39e-1))
        .mul_add(y, 1.257_817_261_112_292_46e-1))
        .mul_add(y, 1.608_378_514_874_227_66e-2))
        .mul_add(y, 6.587_491_615_298_378_03e-4));
    let den = (((1.0_f64
        .mul_add(y, 2.568_520_192_289_822_42e0)
        .mul_add(y, 1.872_952_849_923_460_47e0))
    .mul_add(y, 5.279_051_029_514_284_12e-1))
    .mul_add(y, 6.051_834_131_244_131_91e-2))
    .mul_add(y, 2.335_204_976_268_691_85e-3);
    (INV_SQRT_PI - num / den) / x
}

/// Evaluates `erfc(ax)` for `ax > 0.46875` using split-exponent multiplication `exp(-z^2) * exp(z^2 - ax^2)`.
///
/// # Arguments
/// * `ax` - Positive magnitude `> 0.46875`.
///
/// # Returns
/// `erfc(ax)`.
#[must_use]
fn erfc_positive_tail(ax: f64) -> f64 {
    if !ax.is_finite() {
        return 0.0;
    }
    if ax > 27.0 {
        return 0.0;
    }
    let z = (ax * 16.0).trunc() / 16.0;
    let del = (ax - z) * (ax + z);
    (-z * z).exp() * (-del).exp() * erfcx_fn(ax)
}

/// Evaluates Bessel function of the first kind `J_nu(x)` for `x >= 0` (`NaN` for `x < 0`).
///
/// # Arguments
/// * `x` - Non-negative real argument.
/// * `nu` - Real order.
///
/// # Returns
/// `J_nu(x)`.
#[must_use]
pub fn bessel_j(x: f64, nu: f64) -> f64 {
    if invalid_bessel_args(x, nu) {
        return f64::NAN;
    }
    if !x.is_finite() {
        return 0.0;
    }
    if nu < 0.0 && nu.fract() == 0.0 {
        let n_abs = -nu;
        let odd = (n_abs * 0.5).fract() != 0.0;
        let sign = if odd { -1.0 } else { 1.0 };
        return sign * bessel_j(x, n_abs);
    }
    if x == 0.0 {
        if nu == 0.0 {
            return 1.0;
        }
        if nu > 0.0 {
            return 0.0;
        }
        return gamma_fn(nu + 1.0).signum() * f64::INFINITY;
    }
    if x > 24.0 && x > (1.5 * nu.abs()).mul_add(nu.abs(), 10.0) {
        return bessel_jy_hankel(x, nu).0;
    }
    if x <= 24.0 {
        return bessel_j_dd_series(x, nu);
    }
    bessel_j_miller_backward(x, nu)
}

/// Evaluates `J_nu(x)` for `0 < x <= 24` using a 106-bit [`DoubleDouble`] power series.
///
/// # Arguments
/// * `x` - Positive argument `<= 24`.
/// * `nu` - Real order (not a negative integer).
///
/// # Returns
/// `J_nu(x)`.
#[must_use]
fn bessel_j_dd_series(x: f64, nu: f64) -> f64 {
    let half_x = 0.5 * x;
    let neg_quarter_x2 = -(half_x * half_x);
    let pre = if nu >= 0.0 {
        nu.mul_add(half_x.ln(), -lgamma_fn(nu + 1.0)).exp()
    } else {
        half_x.powf(nu) / gamma_fn(nu + 1.0)
    };
    let mut term = DoubleDouble::from_f64(1.0);
    let mut sum = term;
    for k in 1_u32..=140 {
        let kf = f64::from(k);
        let denom = kf * (nu + kf);
        term = term.mul_f64(neg_quarter_x2 / denom);
        sum = sum.add(term);
        if term.hi.abs() <= sum.hi.abs() * 1e-30 {
            break;
        }
    }
    pre * sum.to_f64()
}

/// Evaluates `J_nu(x)` for moderate/large `x` and large `nu >= 0` via Miller's downward recurrence.
///
/// # Arguments
/// * `x` - Positive argument `> 24`.
/// * `nu` - Real order.
///
/// # Returns
/// `J_nu(x)`.
#[must_use]
fn bessel_j_miller_backward(x: f64, nu: f64) -> f64 {
    if nu < 0.0 {
        let steps = format!("{:.0}", (-nu).floor())
            .parse::<usize>()
            .unwrap_or(0);
        let nu_zero = nu + u64_to_f64_exact_53(u64::try_from(steps).unwrap_or(0));
        let mut j_plus = bessel_jy_hankel(x, nu_zero + 1.0).0;
        let mut j_cur = bessel_jy_hankel(x, nu_zero).0;
        for step in 0..steps {
            let order = nu_zero - u64_to_f64_exact_53(u64::try_from(step).unwrap_or(0));
            let j_prev = (2.0 * order / x).mul_add(j_cur, -j_plus);
            j_plus = j_cur;
            j_cur = j_prev;
        }
        return j_cur;
    }
    let n_target = format!("{:.0}", nu.floor()).parse::<usize>().unwrap_or(0);
    let frac = nu - nu.floor();
    let start_n = n_target
        .max(format!("{:.0}", x.ceil()).parse::<usize>().unwrap_or(30))
        .saturating_add(50);
    let mut j_next = 0.0_f64;
    let mut j_cur = 1.0_f64;
    let mut target_val = 0.0_f64;
    for k in (1..=start_n).rev() {
        let order = u64_to_f64_exact_53(u64::try_from(k).unwrap_or(1)) + frac;
        let j_prev = (2.0 * order / x).mul_add(j_cur, -j_next);
        j_next = j_cur;
        j_cur = j_prev;
        if k.saturating_sub(1) == n_target {
            target_val = j_cur;
        }
        if j_cur.abs() > 1e40 {
            j_cur *= 1e-40;
            j_next *= 1e-40;
            target_val *= 1e-40;
        }
    }
    let ref_j = bessel_jy_hankel(x, frac).0;
    target_val * (ref_j / j_cur)
}

/// Evaluates Bessel function of the second kind (Neumann / Weber) `Y_nu(x)` for `x >= 0`.
///
/// # Arguments
/// * `x` - Non-negative real argument (`x < 0` -> `NaN`, `x == 0` -> `-Inf`).
/// * `nu` - Real order.
///
/// # Returns
/// `Y_nu(x)`.
#[must_use]
pub fn bessel_y(x: f64, nu: f64) -> f64 {
    if invalid_bessel_args(x, nu) {
        return f64::NAN;
    }
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    if !x.is_finite() {
        return 0.0;
    }
    if x > 24.0 && x > (1.5 * nu.abs()).mul_add(nu.abs(), 10.0) {
        return bessel_jy_hankel(x, nu).1;
    }
    if nu.fract() != 0.0 {
        let c = cospi_fn(nu);
        let s = sinpi_fn(nu);
        return (bessel_j(x, nu).mul_add(c, -bessel_j(x, -nu))) / s;
    }
    if nu < 0.0 {
        let n_abs = -nu;
        let odd = (n_abs * 0.5).fract() != 0.0;
        let sign = if odd { -1.0 } else { 1.0 };
        return sign * bessel_y(x, n_abs);
    }
    let n = format!("{nu:.0}").parse::<usize>().unwrap_or(0);
    let y0 = if x <= 24.0 {
        bessel_y0_dd_series(x)
    } else {
        bessel_jy_hankel(x, 0.0).1
    };
    if n == 0 {
        return y0;
    }
    let y1 = if x <= 24.0 {
        let j0 = bessel_j_dd_series(x, 0.0);
        let j1 = bessel_j_dd_series(x, 1.0);
        j1.mul_add(y0, -(2.0 / (core::f64::consts::PI * x))) / j0
    } else {
        bessel_jy_hankel(x, 1.0).1
    };
    let mut prev = y0;
    let mut cur = y1;
    for k in 1..n {
        let kf = u64_to_f64_exact_53(u64::try_from(k).unwrap_or(1));
        let next = (2.0 * kf / x).mul_add(cur, -prev);
        prev = cur;
        cur = next;
    }
    cur
}

/// Evaluates `Y_0(x)` for `0 < x <= 24` via `DLMF` 10.8.1 harmonic series in 106-bit [`DoubleDouble`].
///
/// # Arguments
/// * `x` - Positive argument `<= 24`.
///
/// # Returns
/// `Y_0(x)`.
#[must_use]
fn bessel_y0_dd_series(x: f64) -> f64 {
    let j0 = bessel_j_dd_series(x, 0.0);
    let half_x = 0.5 * x;
    let neg_q = -(half_x * half_x);
    let mut term = DoubleDouble::from_f64(1.0);
    let mut harmonic = 0.0_f64;
    let mut sum = DoubleDouble::ZERO;
    for k in 1_u32..=140 {
        let kf = f64::from(k);
        harmonic += 1.0 / kf;
        term = term.mul_f64(neg_q / (kf * kf));
        sum = sum.add(term.mul_f64(-harmonic));
        if term.hi.abs() * harmonic <= 1e-30 {
            break;
        }
    }
    let two_over_pi = 2.0 / core::f64::consts::PI;
    two_over_pi * ((half_x.ln() + core::f64::consts::EULER_GAMMA).mul_add(j0, sum.to_f64()))
}

/// Evaluates modified Bessel function of the first kind `I_nu(x)` for `x >= 0`.
///
/// Returns `exp(-x) * I_nu(x)` when `expon_scaled` is `true`.
///
/// # Arguments
/// * `x` - Non-negative real argument (`x < 0` -> `NaN`).
/// * `nu` - Real order.
/// * `expon_scaled` - If `true`, returns `exp(-x) * I_nu(x)` avoiding overflow at large `x`.
///
/// # Returns
/// `I_nu(x)` or `exp(-x) * I_nu(x)`.
#[must_use]
pub fn bessel_i(x: f64, nu: f64, expon_scaled: bool) -> f64 {
    if invalid_bessel_args(x, nu) {
        return f64::NAN;
    }
    if x == 0.0 {
        if nu == 0.0 {
            return 1.0;
        }
        if nu > 0.0 || nu.fract() == 0.0 {
            return 0.0;
        }
        return gamma_fn(nu + 1.0).signum() * f64::INFINITY;
    }
    if !x.is_finite() {
        return if expon_scaled { 0.0 } else { f64::INFINITY };
    }
    if nu < 0.0 {
        let mu = -nu;
        if mu.fract() == 0.0 {
            return bessel_i(x, mu, expon_scaled);
        }
        let pos_i = bessel_i(x, mu, expon_scaled);
        let k_term = if expon_scaled {
            (-2.0 * x).exp() * bessel_k(x, mu, true)
        } else {
            bessel_k(x, mu, false)
        };
        return (2.0 / core::f64::consts::PI * sinpi_fn(mu)).mul_add(k_term, pos_i);
    }
    if x > 40.0 && x > (2.0 * nu).mul_add(nu, 20.0) {
        let mu = 4.0 * nu * nu;
        let eight_x = 8.0 * x;
        let mut sum = 1.0_f64;
        let mut term = 1.0_f64;
        for k in 1_u32..=25 {
            let two_k_m1 = f64::from(k.saturating_mul(2).saturating_sub(1));
            term *= -two_k_m1.mul_add(-two_k_m1, mu) / (f64::from(k) * eight_x);
            sum += term;
            if term.abs() < 1e-16 {
                break;
            }
        }
        let scaled = sum / (core::f64::consts::TAU * x).sqrt();
        return if expon_scaled {
            scaled
        } else {
            x.exp() * scaled
        };
    }
    let quarter_x2 = 0.25 * x * x;
    let mut term = 1.0_f64;
    let mut sum = 1.0_f64;
    for k in 1_u32..=300 {
        let kf = f64::from(k);
        term *= quarter_x2 / (kf * (nu + kf));
        sum += term;
        if term <= sum * 1e-16 {
            break;
        }
    }
    let log_pre =
        nu.mul_add((0.5 * x).ln(), -lgamma_fn(nu + 1.0)) - if expon_scaled { x } else { 0.0 };
    log_pre.exp() * sum
}

/// Evaluates modified Bessel function of the second kind (Macdonald) `K_nu(x)` for `x >= 0`.
///
/// Returns `exp(x) * K_nu(x)` when `expon_scaled` is `true`.
///
/// # Arguments
/// * `x` - Non-negative real argument (`x < 0` -> `NaN`, `x == 0` -> `+Inf`).
/// * `nu` - Real order (`K_{-nu}(x) == K_nu(x)`).
/// * `expon_scaled` - If `true`, returns `exp(x) * K_nu(x)` avoiding underflow at large `x`.
///
/// # Returns
/// `K_nu(x)` or `exp(x) * K_nu(x)`.
#[must_use]
pub fn bessel_k(x: f64, nu: f64, expon_scaled: bool) -> f64 {
    if invalid_bessel_args(x, nu) {
        return f64::NAN;
    }
    if x == 0.0 {
        return f64::INFINITY;
    }
    if !x.is_finite() {
        return 0.0;
    }
    let abs_nu = nu.abs();
    let n_steps = format!("{:.0}", (abs_nu + 0.5).floor())
        .parse::<usize>()
        .unwrap_or(0);
    let mu = abs_nu - u64_to_f64_exact_53(u64::try_from(n_steps).unwrap_or(0));
    let (mut k_mu, mut k_mup1) = if x <= 2.0 {
        let (raw0, raw1) = bessel_k_temme_small(x, mu);
        let ex = if expon_scaled { x.exp() } else { 1.0 };
        (raw0 * ex, raw1 * ex)
    } else if x <= 25.0 {
        let (sc0, sc1) = bessel_k_steed_scaled(x, mu);
        let scale = if expon_scaled { 1.0 } else { (-x).exp() };
        (sc0 * scale, sc1 * scale)
    } else {
        let sc0 = bessel_k_hankel_scaled(x, mu);
        let sc1 = bessel_k_hankel_scaled(x, mu + 1.0);
        let scale = if expon_scaled { 1.0 } else { (-x).exp() };
        (sc0 * scale, sc1 * scale)
    };
    if n_steps == 0 {
        return k_mu;
    }
    for j in 1..n_steps {
        let order = mu + u64_to_f64_exact_53(u64::try_from(j).unwrap_or(1));
        let next = (2.0 * order / x).mul_add(k_mup1, k_mu);
        k_mu = k_mup1;
        k_mup1 = next;
    }
    k_mup1
}

/// Evaluates `(K_mu(x), K_{mu+1}(x))` for `0 < x <= 2` and `mu` in `[-0.5, 0.5]` via Temme's series.
///
/// # Arguments
/// * `x` - Small positive argument `<= 2.0`.
/// * `mu` - Reduced order in `[-0.5, 0.5]`.
///
/// # Returns
/// Unscaled `(K_mu(x), K_{mu+1}(x))`.
#[must_use]
fn bessel_k_temme_small(x: f64, mu: f64) -> (f64, f64) {
    let lx = (2.0 / x).ln();
    let xmu = mu * lx;
    let fact = if mu.abs() < 1e-12 {
        1.0
    } else {
        (core::f64::consts::PI * mu) / sinpi_fn(mu)
    };
    let sinh_over = if xmu.abs() < 1e-8 {
        (xmu * xmu).mul_add(1.0 / 6.0, 1.0)
    } else {
        xmu.sinh() / xmu
    };
    let g1 = if mu.abs() < 1e-7 {
        -core::f64::consts::EULER_GAMMA
    } else {
        (1.0 / gamma_fn(1.0 - mu) - 1.0 / gamma_fn(1.0 + mu)) / (2.0 * mu)
    };
    let g2 = f64::midpoint(1.0 / gamma_fn(1.0 - mu), 1.0 / gamma_fn(1.0 + mu));
    let mut fk = fact * (xmu.cosh().mul_add(g1, g2 * lx * sinh_over));
    let mut pk = 0.5 * (xmu.exp() * gamma_fn(1.0 + mu));
    let mut qk = 0.5 * ((-xmu).exp() * gamma_fn(1.0 - mu));
    let mut ck = 1.0_f64;
    let h_x2 = 0.25 * x * x;
    let mut sum0 = fk;
    let mut sum1 = pk;
    for k in 1_u32..=100 {
        let kf = f64::from(k);
        fk = kf.mul_add(fk, pk + qk) / mu.mul_add(-mu, kf * kf);
        ck *= h_x2 / kf;
        pk /= kf - mu;
        qk /= kf + mu;
        let del0 = ck * fk;
        let del1 = ck * kf.mul_add(-fk, pk);
        sum0 += del0;
        sum1 += del1;
        if del0.abs() <= sum0.abs() * 1e-15 && del1.abs() <= sum1.abs() * 1e-15 {
            break;
        }
    }
    (sum0, sum1 * (2.0 / x))
}

/// Evaluates exponentially scaled `(exp(x) * K_mu(x), exp(x) * K_{mu+1}(x))` for `2 < x <= 25`.
///
/// Uses Thompson-Barnett / Steed continued fraction for `mu` in `[-0.5, 0.5]`.
///
/// # Arguments
/// * `x` - Argument in `(2.0, 25.0]`.
/// * `mu` - Reduced order in `[-0.5, 0.5]`.
///
/// # Returns
/// Exponentially scaled `(exp(x) * K_mu(x), exp(x) * K_{mu+1}(x))`.
#[must_use]
fn bessel_k_steed_scaled(x: f64, mu: f64) -> (f64, f64) {
    let quarter_minus_mu2 = mu.mul_add(-mu, 0.25);
    let mut bi = 2.0 * (1.0 + x);
    let mut di = 1.0 / bi;
    let mut delhi = di;
    let mut hi = delhi;
    let mut qi = 0.0_f64;
    let mut qip1 = 1.0_f64;
    let mut ai = -quarter_minus_mu2;
    let mut ci = quarter_minus_mu2;
    let mut q_acc = ci;
    let mut s = q_acc.mul_add(delhi, 1.0);
    for k in 2_u32..=400 {
        let kf = f64::from(k);
        ai = 2.0_f64.mul_add(-(kf - 1.0), ai);
        ci = -ai * ci / kf;
        let qnew = bi.mul_add(-qip1, qi) / ai;
        qi = qip1;
        qip1 = qnew;
        q_acc = ci.mul_add(qnew, q_acc);
        bi += 2.0;
        di = 1.0 / ai.mul_add(di, bi);
        delhi *= bi.mul_add(di, -1.0);
        hi += delhi;
        let del_s = q_acc * delhi;
        s += del_s;
        let max_err = (del_s.abs() / s.abs().max(1e-300)).max(delhi.abs() / hi.abs().max(1e-300));
        if max_err <= 1e-15 {
            break;
        }
    }
    let k_mu_scaled = (core::f64::consts::FRAC_PI_2 / x).sqrt() / s;
    let ratio = quarter_minus_mu2.mul_add(hi, 0.5 + mu + x) / x;
    (k_mu_scaled, k_mu_scaled * ratio)
}

/// Evaluates `exp(x) * K_nu(x)` for large `x > 25` and small `|nu| <= 1.5` via Hankel's series.
///
/// # Arguments
/// * `x` - Large positive argument `> 25.0`.
/// * `nu` - Order in `[-0.5, 1.5]`.
///
/// # Returns
/// `exp(x) * K_nu(x)`.
#[must_use]
fn bessel_k_hankel_scaled(x: f64, nu: f64) -> f64 {
    let four_nu2 = 4.0 * nu * nu;
    let eight_x = 8.0 * x;
    let mut sum = 1.0_f64;
    let mut term = 1.0_f64;
    for k in 1_u32..=24 {
        let two_k_m1 = f64::from(k.saturating_mul(2).saturating_sub(1));
        term *= two_k_m1.mul_add(-two_k_m1, four_nu2) / (f64::from(k) * eight_x);
        sum += term;
        if term.abs() <= 1e-16 {
            break;
        }
    }
    (core::f64::consts::FRAC_PI_2 / x).sqrt() * sum
}
