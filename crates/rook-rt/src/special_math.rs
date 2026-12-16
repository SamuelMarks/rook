// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room high-accuracy Special Mathematical Functions (`rook-rt::special_math`).
//!
//! Implements `gamma`, `lgamma`, `digamma`, `trigamma`, `psigamma`, `factorial`, `lfactorial`,
//! `beta`, `lbeta`, `choose`, `lchoose`, `erf`, `erfc`, `erfcx`, `atan2`, hyperbolic and
//! `pi`-scaled trigonometric functions (`cospi`, `sinpi`, `tanpi`), regularized incomplete gamma
//! (`pgamma_reg`, `qgamma_reg`), regularized incomplete beta (`pbeta_reg`, `qbeta_reg`), and
//! cylindrical/modified Bessel functions (`besselJ`, `besselY`, `besselI`, `besselK`).

use crate::rng::{inv_std_normal_wichura, u64_to_f64_exact_53};
use rook_core::{ProbScale, TailSide};

/// Half of `ln(2 * pi)`.
const HALF_LN_2PI: f64 = 0.918_938_533_204_672_7;

/// Natural logarithm of `pi`.
const LN_PI: f64 = 1.144_729_885_849_400_2;

/// Square root of `2 * pi`.
const SQRT_2PI: f64 = 2.506_628_274_631_000_7;

/// `1 / sqrt(pi)`.
const INV_SQRT_PI: f64 = 0.564_189_583_547_756_3;

/// Godfrey (2001) Lanczos tuning parameter `g = 607 / 128`.
const LANCZOS_G: f64 = 4.742_187_5;

/// Godfrey (2001) 15-term Lanczos rational series coefficients for `g = 607 / 128`.
#[allow(clippy::excessive_precision)]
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
#[allow(clippy::excessive_precision)]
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

/// Evaluates Gauss error function `erf(x)` to `< 1 ULP` using W. J. Cody's (1969) rational approximations.
///
/// # Arguments
/// * `x` - Real input.
///
/// # Returns
/// `erf(x)` in `[-1, 1]`.
#[must_use]
#[allow(clippy::excessive_precision)]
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
#[allow(clippy::excessive_precision)]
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

/// Evaluates `psi^(m)(x)` for `x > 0` via upward recurrence to `x >= 10` + Bernoulli asymptotic series.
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

/// Evaluates `d^m/dx^m [ -pi * cot(pi * x) ]` for non-integer `x < 0` using exact polynomial
/// differentiation in `c = cot(pi * x)` (`d/dx c = -pi * (1 + c^2)`).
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
    // Represent P_k(c) = sum_j poly[j] * c^j where P_0(c) = -pi * c.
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

/// Evaluates natural log Beta function `lbeta(a, b) = ln B(a, b)` (`NaN` when `a < 0` or `b < 0`,
/// `+Inf` when `a == 0` or `b == 0`).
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

/// Evaluates generalized binomial coefficient `choose(n, k)`, rounding near-integer or non-integer `k`
/// per R 4.6 rules and returning `(result, emitted_non_integer_k_warning)`.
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

/// Evaluates `lchoose(n, k) = ln |choose(n, k)|`, returning `(result, emitted_non_integer_k_warning)`.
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

/// Computes `(ln |choose(n, k_int)|, sign)` for positive integer-valued float `k_int >= 1`
/// and `n` not an integer in `0..k_int`.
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

/// Validates a `q*` probability input `p` under `(tail, scale)` and returns `(lower_p, upper_p)`
/// avoiding `1 - p` cancellation via `expm1`, or `None` when `p` lies outside `[0, 1]` (`Linear`)
/// or `(-Inf, 0]` (`Log`).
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
    // Initial Wilson-Hilferty cube-root normal seed (or small-shape power law when shape < 0.3).
    let u_norm = if lower_p <= upper_p {
        lower_p.clamp(1e-300, 0.5)
    } else {
        (1.0 - upper_p.clamp(1e-300, 0.5)).clamp(0.5, 1.0 - 1e-16)
    };
    let z = inv_std_normal_wichura(u_norm);
    let mut x = if shape > 0.25 {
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
    };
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
    // Initial normal/mean approximation clamped strictly inside `(0, 1)`.
    let u_norm = lower_p.clamp(1e-300, 1.0 - 1e-16);
    let z_norm = inv_std_normal_wichura(u_norm);
    let mut x_est = if [a, b].into_iter().all(|v| v >= 1.0) {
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
    .clamp(1e-300, 1.0 - 1e-16);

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

/// Dekker/Knuth double-double (`~106`-bit) accumulator avoiding series cancellation in `besselJ`/`besselY`.
#[derive(Debug, Clone, Copy)]
struct DoubleDouble {
    /// High-order IEEE-754 word.
    hi: f64,
    /// Low-order rounding error residual.
    lo: f64,
}

impl DoubleDouble {
    /// Zero constant in double-double precision.
    const ZERO: Self = Self { hi: 0.0, lo: 0.0 };

    /// Wraps a scalar `f64`.
    ///
    /// # Arguments
    /// * `v` - Scalar value.
    ///
    /// # Returns
    /// Exact [`DoubleDouble`].
    const fn from_f64(v: f64) -> Self {
        Self { hi: v, lo: 0.0 }
    }

    /// Error-free Knuth `TwoSum` addition of `self + other`.
    ///
    /// # Arguments
    /// * `other` - Addend [`DoubleDouble`].
    ///
    /// # Returns
    /// Normalized sum [`DoubleDouble`].
    fn add(self, other: Self) -> Self {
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
    #[allow(clippy::suboptimal_flops)]
    fn mul_f64(self, factor: f64) -> Self {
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
    fn to_f64(self) -> f64 {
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
fn invalid_bessel_args(x: f64, nu: f64) -> bool {
    [x.is_nan(), x < 0.0, !nu.is_finite()]
        .into_iter()
        .any(|b| b)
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

/// Evaluates Hankel's asymptotic expansion `(J_nu(x), Y_nu(x))` for large `x > 24`.
///
/// # Arguments
/// * `x` - Large positive argument.
/// * `nu` - Real order.
///
/// # Returns
/// `(J_nu(x), Y_nu(x))`.
#[must_use]
fn bessel_jy_hankel(x: f64, nu: f64) -> (f64, f64) {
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

/// Evaluates `Y_0(x)` for `0 < x <= 24` via DLMF 10.8.1 harmonic series in 106-bit [`DoubleDouble`].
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

/// Evaluates modified Bessel function of the first kind `I_nu(x)` (or `exp(-x) * I_nu(x)` when
/// `expon_scaled` is `true`) for `x >= 0`.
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

/// Evaluates modified Bessel function of the second kind (Macdonald) `K_nu(x)` (or `exp(x) * K_nu(x)`
/// when `expon_scaled` is `true`) for `x >= 0`.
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

/// Evaluates `(K_mu(x), K_{mu+1}(x))` for `0 < x <= 2` and `mu` in `[-0.5, 0.5]` via Temme's (1975) series.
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

/// Evaluates exponentially scaled `(exp(x) * K_mu(x), exp(x) * K_{mu+1}(x))` for `2 < x <= 25`
/// and `mu` in `[-0.5, 0.5]` via Thompson-Barnett / Steed continued fraction.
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

/// Evaluates `exp(x) * K_nu(x)` for large `x > 25` and small `|nu| <= 1.5` via Hankel's asymptotic series.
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
