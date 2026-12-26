// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Euler `gamma`, `lgamma`, `psigamma`, `factorial`, `beta`, `lbeta`, `choose`, and `lchoose`.

use super::{cospi_fn, sinpi_fn};
use crate::rng::u64_to_f64_exact_53;

/// Half of `ln(2 * pi)`.
const HALF_LN_2PI: f64 = 0.918_938_533_204_672_7;

/// Natural logarithm of `pi`.
const LN_PI: f64 = 1.144_729_885_849_400_2;

/// Square root of `2 * pi`.
const SQRT_2PI: f64 = 2.506_628_274_631_000_7;

/// Godfrey (2001) Lanczos tuning parameter `g = 607 / 128`.
const LANCZOS_G: f64 = 4.742_187_5;

/// Godfrey (2001) 15-term Lanczos rational series coefficients for `g = 607 / 128`.
#[allow(
    clippy::excessive_precision,
    reason = "Godfrey 15-term Lanczos published coefficient table"
)]
const LANCZOS_COEFFS: [f64; 15] = [
    0.999_999_999_999_997_091_82,
    57.156_235_665_862_923_517,
    -59.597_960_355_475_491_248,
    14.136_097_974_741_747_174,
    -0.491_913_816_097_620_199_78,
    0.339_946_499_848_118_886_99e-4,
    0.465_236_289_270_485_756_65e-4,
    -0.983_744_753_048_795_646_77e-4,
    0.158_088_703_224_912_488_84e-3,
    -0.210_264_441_724_104_883_19e-3,
    0.217_439_618_115_212_643_20e-3,
    -0.164_318_106_536_763_890_22e-3,
    0.844_182_239_838_527_432_93e-4,
    -0.261_908_384_015_814_086_70e-4,
    0.368_991_826_595_316_227_04e-5,
];

/// Exact IEEE-754 `f64` factorials `0! ..= 22!`.
const EXACT_FACTORIALS: [f64; 23] = [
    1.0,
    1.0,
    2.0,
    6.0,
    24.0,
    120.0,
    720.0,
    5_040.0,
    40_320.0,
    362_880.0,
    3_628_800.0,
    39_916_800.0,
    479_001_600.0,
    6_227_020_800.0,
    87_178_291_200.0,
    1_307_674_368_000.0,
    20_922_789_888_000.0,
    355_687_428_096_000.0,
    6_402_373_705_728_000.0,
    121_645_100_408_832_000.0,
    2_432_902_008_176_640_000.0,
    51_090_942_171_709_440_000.0,
    1_124_000_727_777_607_680_000.0,
];

/// Bernoulli numbers `[B_2, B_4, B_6, B_8, B_10, B_12, B_14]` for asymptotic polygamma series.
const BERNOULLI_EVEN: [f64; 7] = [
    1.0 / 6.0,
    -1.0 / 30.0,
    1.0 / 42.0,
    -1.0 / 30.0,
    5.0 / 66.0,
    -691.0 / 2_730.0,
    7.0 / 6.0,
];

/// Alternating `(-1)^k * zeta(k) / k` coefficients for `k = 2..=15` in `ln Gamma(1 + u)`.
#[allow(
    clippy::excessive_precision,
    reason = "Riemann zeta Maclaurin coefficients published to full decimal precision"
)]
const ZETA_OVER_K_ALT: [f64; 14] = [
    0.822_467_033_424_113_2,
    -0.400_685_634_386_531_4,
    0.270_580_808_427_784_5,
    -0.207_385_551_028_673_98,
    0.169_557_176_997_408_19,
    -0.144_049_896_768_846_1,
    0.125_509_669_524_743_04,
    -0.111_334_265_869_564_69,
    0.100_099_457_512_781_81,
    -0.090_954_017_145_829_05,
    0.083_353_840_546_109,
    -0.076_932_516_411_352_2,
    0.071_432_946_295_361_33,
    -0.066_668_705_882_420_47,
];

/// Evaluates Euler's Gamma function `Gamma(x)` (`NaN` at non-positive integer poles `0, -1, -2, ...`).
///
/// # Arguments
/// * `x` - Real argument.
///
/// # Returns
/// `Gamma(x)`.
#[must_use]
pub fn gamma_fn(x: f64) -> f64 {
    if x.is_nan() {
        return f64::NAN;
    }
    if !x.is_finite() {
        return if x > 0.0 { f64::INFINITY } else { f64::NAN };
    }
    if x <= 0.0 {
        if x.fract() == 0.0 {
            return f64::NAN;
        }
        let s = sinpi_fn(x);
        return core::f64::consts::PI / (s * gamma_fn(1.0 - x));
    }
    if x.fract() == 0.0 && (1.0..=23.0).contains(&x) {
        let n_minus_1 = format!("{:.0}", x - 1.0).parse::<usize>().unwrap_or(0);
        return EXACT_FACTORIALS.get(n_minus_1).copied().unwrap_or(1.0);
    }
    if x < 0.5 {
        return gamma_fn(x + 1.0) / x;
    }
    if x > 171.624_376_956_302_7 {
        return f64::INFINITY;
    }
    let zm1 = x - 1.0;
    let sum = lanczos_sum(zm1);
    let t = zm1 + LANCZOS_G + 0.5;
    SQRT_2PI * sum * t.powf(zm1 + 0.5) * (-t).exp()
}

/// Evaluates `ln |Gamma(x)|` (`+Inf` at non-positive integer poles `0, -1, -2, ...`).
///
/// # Arguments
/// * `x` - Real argument.
///
/// # Returns
/// `ln |Gamma(x)|`.
#[must_use]
pub fn lgamma_fn(x: f64) -> f64 {
    if x.is_nan() {
        return f64::NAN;
    }
    if !x.is_finite() {
        return f64::INFINITY;
    }
    if x <= 0.0 {
        if x.fract() == 0.0 {
            return f64::INFINITY;
        }
        let abs_sin = sinpi_fn(x).abs();
        return LN_PI - abs_sin.ln() - lgamma_fn(1.0 - x);
    }
    if x < 0.5 {
        return lgamma_fn(x + 1.0) - x.ln();
    }
    let u1 = x - 1.0;
    if u1.abs() < 0.05 {
        return lgamma_one_plus_small(u1);
    }
    let u2 = x - 2.0;
    if u2.abs() < 0.05 {
        return u2.ln_1p() + lgamma_one_plus_small(u2);
    }
    let sum = lanczos_sum(u1);
    let t = u1 + LANCZOS_G + 0.5;
    (u1 + 0.5).mul_add(t.ln(), HALF_LN_2PI - t + sum.ln())
}

/// Evaluates `ln Gamma(1 + u)` for `|u| < 0.05` via the cancellation-free Riemann zeta Maclaurin series.
///
/// # Arguments
/// * `u` - Small offset from `1.0` (`|u| < 0.05`).
///
/// # Returns
/// `ln Gamma(1 + u)`.
#[must_use]
fn lgamma_one_plus_small(u: f64) -> f64 {
    let mut acc = 0.0_f64;
    for &c in ZETA_OVER_K_ALT.iter().rev() {
        acc = (acc + c) * u;
    }
    u * (acc - core::f64::consts::EULER_GAMMA)
}

/// Evaluates Godfrey's 15-term Lanczos partial-fraction sum `A_g(z)`.
///
/// # Arguments
/// * `z` - Shifted argument `x - 1 >= -0.5`.
///
/// # Returns
/// Positive Lanczos rational sum.
#[must_use]
fn lanczos_sum(z: f64) -> f64 {
    let mut sum = LANCZOS_COEFFS.first().copied().unwrap_or(1.0);
    for (idx, &coeff) in LANCZOS_COEFFS.iter().enumerate().skip(1) {
        let k = u64_to_f64_exact_53(u64::try_from(idx).unwrap_or(1));
        sum += coeff / (z + k);
    }
    sum
}

/// Evaluates `factorial(x) = Gamma(x + 1)`.
///
/// # Arguments
/// * `x` - Real argument.
///
/// # Returns
/// `Gamma(x + 1)`.
#[must_use]
pub fn factorial_fn(x: f64) -> f64 {
    gamma_fn(x + 1.0)
}

/// Evaluates `lfactorial(x) = ln |Gamma(x + 1)|`.
///
/// # Arguments
/// * `x` - Real argument.
///
/// # Returns
/// `ln |Gamma(x + 1)|`.
#[must_use]
pub fn lfactorial_fn(x: f64) -> f64 {
    lgamma_fn(x + 1.0)
}

/// Evaluates digamma `psi(x) = d/dx ln Gamma(x)`.
///
/// # Arguments
/// * `x` - Real argument.
///
/// # Returns
/// `psi(x)`.
#[must_use]
pub fn digamma_fn(x: f64) -> f64 {
    psigamma_fn(x, 0)
}

/// Evaluates trigamma `psi_1(x) = d^2/dx^2 ln Gamma(x)`.
///
/// # Arguments
/// * `x` - Real argument.
///
/// # Returns
/// `psi_1(x)`.
#[must_use]
pub fn trigamma_fn(x: f64) -> f64 {
    psigamma_fn(x, 1)
}

/// Evaluates the `deriv`-th polygamma function `psi^(deriv)(x)` for `deriv >= 0`.
///
/// # Arguments
/// * `x` - Real evaluation point.
/// * `deriv` - Derivative order (`>= 0`; negative orders return `NaN`).
///
/// # Returns
/// `psi^(deriv)(x)`.
#[must_use]
pub fn psigamma_fn(x: f64, deriv: i32) -> f64 {
    if x.is_nan() || deriv < 0 {
        return f64::NAN;
    }
    let m = usize::try_from(deriv).unwrap_or(0);
    if !x.is_finite() {
        return if x > 0.0 {
            if m == 0 { f64::INFINITY } else { 0.0 }
        } else {
            f64::NAN
        };
    }
    if x <= 0.0 {
        if x.fract() == 0.0 {
            return if m > 0 && m.checked_rem(2) == Some(1) {
                f64::INFINITY
            } else {
                f64::NAN
            };
        }
        let refl = psigamma_positive(1.0 - x, m);
        let sign: f64 = if m.checked_rem(2) == Some(0) {
            1.0
        } else {
            -1.0
        };
        return sign.mul_add(refl, cot_pi_derivative(x, m));
    }
    psigamma_positive(x, m)
}

/// Evaluates `psi^(m)(x)` for `x > 0` via upward recurrence to `x >= 10` and Bernoulli series.
///
/// # Arguments
/// * `x` - Strictly positive real argument.
/// * `m` - Non-negative derivative order.
///
/// # Returns
/// `psi^(m)(x)`.
#[must_use]
fn psigamma_positive(mut x: f64, m: usize) -> f64 {
    let m_i32 = i32::try_from(m).unwrap_or(i32::MAX);
    let m_plus_1 = m_i32.saturating_add(1);
    let m_fact = gamma_fn(u64_to_f64_exact_53(
        u64::try_from(m.saturating_add(1)).unwrap_or(1),
    ));
    let step_sign = if m.checked_rem(2) == Some(0) {
        -1.0
    } else {
        1.0
    };
    let mut shift_acc = 0.0_f64;
    for _ in 0..10 {
        if x >= 10.0 {
            break;
        }
        shift_acc += step_sign * m_fact / x.powi(m_plus_1);
        x += 1.0;
    }
    let inv_x = 1.0 / x;
    let inv_x2 = inv_x * inv_x;
    if m == 0 {
        let mut bern = 0.0_f64;
        let mut pow = inv_x2;
        for (idx, &b2k) in BERNOULLI_EVEN.iter().enumerate() {
            let two_k = u64_to_f64_exact_53(
                u64::try_from(idx.saturating_add(1).saturating_mul(2)).unwrap_or(2),
            );
            bern = (b2k / two_k).mul_add(pow, bern);
            pow *= inv_x2;
        }
        return 0.5_f64.mul_add(-inv_x, shift_acc + x.ln()) - bern;
    }
    let m_minus_1_fact = gamma_fn(u64_to_f64_exact_53(u64::try_from(m).unwrap_or(1)));
    let xm = x.powi(m_i32);
    let mut series = m_minus_1_fact / xm + 0.5 * m_fact / (xm * x);
    let mut pow = inv_x2 / xm;
    for (idx, &b2k) in BERNOULLI_EVEN.iter().enumerate() {
        let two_k = idx.saturating_add(1).saturating_mul(2);
        let rising = rising_factorial_ratio(two_k, m);
        series = (b2k * rising).mul_add(pow, series);
        pow *= inv_x2;
    }
    let asymp_sign: f64 = if m.checked_rem(2) == Some(1) {
        1.0
    } else {
        -1.0
    };
    asymp_sign.mul_add(series, shift_acc)
}

/// Computes `(2k + m - 1)! / (2k)!` in `f64` for polygamma Bernoulli terms.
///
/// # Arguments
/// * `two_k` - Even index `2k >= 2`.
/// * `m` - Derivative order `m >= 1`.
///
/// # Returns
/// Ratio `(2k + m - 1)! / (2k)!`.
#[must_use]
fn rising_factorial_ratio(two_k: usize, m: usize) -> f64 {
    if m == 1 {
        return 1.0;
    }
    let mut prod = 1.0_f64;
    for j in 1..m {
        prod *= u64_to_f64_exact_53(u64::try_from(two_k.saturating_add(j)).unwrap_or(1));
    }
    prod
}

/// Evaluates `d^m/dx^m [ -pi * cot(pi * x) ]` for non-integer `x < 0`.
///
/// Uses exact polynomial differentiation in `c = cot(pi * x)` (`d/dx c = -pi * (1 + c^2)`).
///
/// # Arguments
/// * `x` - Non-integer negative point.
/// * `m` - Derivative order `>= 0`.
///
/// # Returns
/// Reflection cotangent derivative term.
#[must_use]
fn cot_pi_derivative(x: f64, m: usize) -> f64 {
    let s = sinpi_fn(x);
    let c = cospi_fn(x) / s;
    let mut poly = vec![0.0, -core::f64::consts::PI];
    for _ in 0..m {
        let mut next = vec![0.0_f64; poly.len().saturating_add(1)];
        for (deg, &coeff) in poly.iter().enumerate().skip(1) {
            let d_f = u64_to_f64_exact_53(u64::try_from(deg).unwrap_or(1));
            let factor = -core::f64::consts::PI * d_f * coeff;
            let low = deg.saturating_sub(1);
            let high = deg.saturating_add(1);
            let prev_lo = next.get(low).copied().unwrap_or(0.0);
            let _ = next
                .get_mut(low)
                .map(|slot| core::mem::replace(slot, prev_lo + factor));
            let prev_hi = next.get(high).copied().unwrap_or(0.0);
            let _ = next
                .get_mut(high)
                .map(|slot| core::mem::replace(slot, prev_hi + factor));
        }
        poly = next;
    }
    let mut val = 0.0_f64;
    for &coeff in poly.iter().rev() {
        val = val.mul_add(c, coeff);
    }
    val
}

/// Evaluates natural log Beta function `lbeta(a, b) = ln B(a, b)`.
///
/// Returns `NaN` when `a < 0` or `b < 0`, and `+Inf` when `a == 0` or `b == 0`.
///
/// # Arguments
/// * `a` - First non-negative shape parameter.
/// * `b` - Second non-negative shape parameter.
///
/// # Returns
/// `ln B(a, b)`.
#[must_use]
pub fn lbeta_fn(a: f64, b: f64) -> f64 {
    if [a, b].into_iter().any(|v| v.is_nan() || v < 0.0) {
        return f64::NAN;
    }
    if [a, b].contains(&0.0) {
        return f64::INFINITY;
    }
    if [a, b].into_iter().any(|v| !v.is_finite()) {
        return f64::NEG_INFINITY;
    }
    let (small, large) = if a <= b { (a, b) } else { (b, a) };
    if large > 1e15 {
        return small.mul_add(-large.ln(), lgamma_fn(small));
    }
    lgamma_fn(small) + lgamma_fn(large) - lgamma_fn(small + large)
}

/// Evaluates Euler's Beta function `B(a, b)`.
///
/// # Arguments
/// * `a` - First non-negative shape parameter.
/// * `b` - Second non-negative shape parameter.
///
/// # Returns
/// `B(a, b)`.
#[must_use]
pub fn beta_fn(a: f64, b: f64) -> f64 {
    let lb = lbeta_fn(a, b);
    if lb.is_nan() {
        return f64::NAN;
    }
    lb.exp()
}

/// Evaluates generalized binomial coefficient `choose(n, k)` per R 4.6 rounding rules.
///
/// Rounds near-integer or non-integer `k` via `.round()` and returns `(result, emitted_warning)`.
///
/// # Arguments
/// * `n` - Real upper binomial parameter.
/// * `k` - Lower integer parameter (rounded via `.round()`).
///
/// # Returns
/// `(choose(n, round(k)), non_integer_k_warning)`.
#[must_use]
pub fn choose_fn(n: f64, k: f64) -> (f64, bool) {
    if [n, k].into_iter().any(f64::is_nan) {
        return (f64::NAN, false);
    }
    let k_round = k.round();
    let warn_non_int = (k - k_round).abs() > 1e-7;
    if k_round < 0.0 {
        return (0.0, warn_non_int);
    }
    if k_round == 0.0 {
        return (1.0, warn_non_int);
    }
    if [n, k_round].into_iter().any(|v| !v.is_finite()) {
        return (n + k_round, warn_non_int);
    }
    let n_non_neg_int = n.fract() == 0.0 && n >= 0.0;
    if n_non_neg_int && k_round > n {
        return (0.0, warn_non_int);
    }
    let eff_k = if n_non_neg_int && k_round > 0.5 * n {
        n - k_round
    } else {
        k_round
    };
    if eff_k <= 30.0 {
        let steps = format!("{eff_k:.0}").parse::<usize>().unwrap_or(0);
        let mut prod = 1.0_f64;
        for j in 1..=steps {
            let jf = u64_to_f64_exact_53(u64::try_from(j).unwrap_or(1));
            prod *= (n - eff_k + jf) / jf;
        }
        return (
            if n.fract() == 0.0 { prod.round() } else { prod },
            warn_non_int,
        );
    }
    let (lc, sign) = lchoose_signed(n, eff_k);
    let mag = lc.exp();
    let val = if n.fract() == 0.0 && mag < 9_007_199_254_740_992.0 {
        (sign * mag).round()
    } else {
        sign * mag
    };
    (val, warn_non_int)
}

/// Evaluates `lchoose(n, k) = ln |choose(n, k)|`, returning `(result, non_integer_k_warning)`.
///
/// # Arguments
/// * `n` - Real upper binomial parameter.
/// * `k` - Lower integer parameter (rounded via `.round()`).
///
/// # Returns
/// `(ln |choose(n, round(k))|, non_integer_k_warning)`.
#[must_use]
pub fn lchoose_fn(n: f64, k: f64) -> (f64, bool) {
    if [n, k].into_iter().any(f64::is_nan) {
        return (f64::NAN, false);
    }
    let k_round = k.round();
    let warn_non_int = (k - k_round).abs() > 1e-7;
    if k_round < 0.0 {
        return (f64::NEG_INFINITY, warn_non_int);
    }
    if k_round == 0.0 {
        return (0.0, warn_non_int);
    }
    let n_non_neg_int = n.fract() == 0.0 && n >= 0.0;
    if n_non_neg_int && k_round > n {
        return (f64::NEG_INFINITY, warn_non_int);
    }
    let (lc, _) = lchoose_signed(n, k_round);
    (lc, warn_non_int)
}

/// Computes `(ln |choose(n, k_int)|, sign)` for positive integer-valued float `k_int >= 1`.
///
/// Assumes `n` is not an integer in `0..k_int`.
///
/// # Arguments
/// * `n` - Real upper parameter.
/// * `k_int` - Positive integer-valued `f64`.
///
/// # Returns
/// `(log_abs_choose, sign_f64)`.
#[must_use]
fn lchoose_signed(n: f64, k_int: f64) -> (f64, f64) {
    if [n < 0.0, n.fract() == 0.0].into_iter().all(|b| b) {
        let odd = (k_int * 0.5).fract() != 0.0;
        let sign = if odd { -1.0 } else { 1.0 };
        let upper = -n + k_int - 1.0;
        let lc = lgamma_fn(upper + 1.0) - lgamma_fn(k_int + 1.0) - lgamma_fn(-n);
        return (lc, sign);
    }
    let diff = n - k_int + 1.0;
    let sign = if diff > 0.0 {
        1.0
    } else {
        let neg_floor = (-diff).floor();
        if (neg_floor * 0.5).fract() == 0.0 {
            -1.0
        } else {
            1.0
        }
    };
    let lc = lgamma_fn(n + 1.0) - lgamma_fn(k_int + 1.0) - lgamma_fn(diff);
    (lc, sign)
}
