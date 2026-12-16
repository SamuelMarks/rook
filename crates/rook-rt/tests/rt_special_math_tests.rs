// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive accuracy and branch-coverage unit tests for `rook-rt::special_math`.
//!
//! Verifies `cospi`/`sinpi`/`tanpi`, hyperbolic and inverse hyperbolic functions, `atan2`,
//! `erf`/`erfc`/`erfcx`, `gamma`/`lgamma`/`factorial`/`lfactorial`, `digamma`/`trigamma`/`psigamma`,
//! `beta`/`lbeta`/`choose`/`lchoose`, `pgamma_reg`/`qgamma_reg`, `pbeta_reg`/`qbeta_reg`, and
//! `besselJ`/`besselY`/`besselI`/`besselK` across normal, asymptotic, reflection, pole, and `NaN` domains.
#![allow(clippy::too_many_lines)]

use rook_core::{ProbScale, TailSide};
use rook_error::{RookResult, ensure};
use rook_rt::{
    acosh_fn, asinh_fn, atan2_fn, atanh_fn, bessel_i, bessel_j, bessel_k, bessel_y, beta_fn,
    choose_fn, cosh_fn, cospi_fn, digamma_fn, erf_fn, erfc_fn, erfcx_fn, extract_target_prob,
    factorial_fn, gamma_fn, lbeta_fn, lchoose_fn, lfactorial_fn, lgamma_fn, pbeta_reg, pgamma_reg,
    project_tail_prob, psigamma_fn, qbeta_reg, qgamma_reg, sinh_fn, sinpi_fn, tanh_fn, tanpi_fn,
    trigamma_fn,
};

/// Verifies `cospi`, `sinpi`, `tanpi`, `atan2`, hyperbolic functions, and `erf`/`erfc`/`erfcx`.
///
/// # Returns
/// `Ok(())` when all numerical and boundary checks pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn trig_pi_hyperbolic_and_error_functions_cover_all_branches() -> RookResult<()> {
    ensure(
        cospi_fn(f64::NAN).is_nan() && cospi_fn(f64::INFINITY).is_nan(),
        "cospi non-finite",
    )?;
    ensure(
        cospi_fn(0.0).to_bits() == 1.0_f64.to_bits()
            && cospi_fn(0.5).to_bits() == 0.0_f64.to_bits()
            && cospi_fn(1.5).to_bits() == 0.0_f64.to_bits()
            && cospi_fn(1.0).to_bits() == (-1.0_f64).to_bits()
            && (cospi_fn(1.0 / 3.0) - 0.5).abs() < 1e-15,
        "cospi exactness",
    )?;
    ensure(
        sinpi_fn(f64::NAN).is_nan() && sinpi_fn(f64::NEG_INFINITY).is_nan(),
        "sinpi non-finite",
    )?;
    ensure(
        sinpi_fn(0.0).abs() < 1e-16
            && sinpi_fn(1.0).abs() < 1e-16
            && sinpi_fn(-2.0).abs() < 1e-16
            && (sinpi_fn(0.5) - 1.0).abs() < 1e-16
            && (sinpi_fn(1.5) + 1.0).abs() < 1e-16
            && (sinpi_fn(-0.5) + 1.0).abs() < 1e-16
            && (sinpi_fn(1.0 / 6.0) - 0.5).abs() < 1e-15,
        "sinpi exactness",
    )?;
    ensure(
        tanpi_fn(f64::NAN).is_nan()
            && tanpi_fn(0.5).is_nan()
            && tanpi_fn(-1.5).is_nan()
            && tanpi_fn(0.0).abs() < 1e-16
            && tanpi_fn(-1.0).abs() < 1e-16
            && (tanpi_fn(0.25) - 1.0).abs() < 1e-15
            && (tanpi_fn(-0.25) + 1.0).abs() < 1e-15,
        "tanpi exactness",
    )?;
    ensure(
        (atan2_fn(1.0, 1.0) - core::f64::consts::FRAC_PI_4).abs() < 1e-15,
        "atan2",
    )?;
    ensure(
        (cosh_fn(0.0) - 1.0).abs() < 1e-15
            && sinh_fn(0.0).abs() < 1e-15
            && tanh_fn(0.0).abs() < 1e-15
            && acosh_fn(1.0).abs() < 1e-15
            && acosh_fn(0.5).is_nan()
            && asinh_fn(0.0).abs() < 1e-15
            && atanh_fn(0.0).abs() < 1e-15
            && atanh_fn(1.0).is_infinite()
            && atanh_fn(2.0).is_nan(),
        "hyperbolic suite",
    )?;

    // erf, erfc, erfcx across tiny, small (<=0.46875), medium (<=4.0), large (>4.0, >27.0, >1e8), +-Inf, NaN.
    ensure(
        erf_fn(f64::NAN).is_nan() && erfc_fn(f64::NAN).is_nan() && erfcx_fn(f64::NAN).is_nan(),
        "erf NaN propagation",
    )?;
    ensure(
        (erf_fn(1e-20) - 1.128_379_167_095_512_6e-20).abs() < 1e-34,
        "erf tiny",
    )?;
    ensure(
        (erf_fn(0.25) + erf_fn(-0.25)).abs() < 1e-15,
        "erf odd small",
    )?;
    ensure(
        (erf_fn(1.0) - 0.842_700_792_949_714_9).abs() < 1e-15,
        "erf(1.0)",
    )?;
    ensure((erf_fn(-2.0) + erf_fn(2.0)).abs() < 1e-15, "erf(-2.0)")?;
    ensure(
        (erfc_fn(0.2) - (1.0 - erf_fn(0.2))).abs() < 1e-15,
        "erfc small",
    )?;
    ensure(
        (erfc_fn(2.0) - 0.004_677_734_981_047_266).abs() < 1e-16,
        "erfc(2.0)",
    )?;
    ensure(
        (erfc_fn(-2.0) - (2.0 - erfc_fn(2.0))).abs() < 1e-15,
        "erfc(-2.0)",
    )?;
    ensure(
        (erfc_fn(5.0) - 1.537_459_794_428_035e-12).abs() < 1e-25,
        "erfc(5.0)",
    )?;
    ensure(
        erfc_fn(30.0).abs() < 1e-300 && erfc_fn(f64::INFINITY).abs() < 1e-300,
        "erfc huge/Inf",
    )?;
    ensure(
        (0.04_f64).exp().mul_add(-erfc_fn(0.2), erfcx_fn(0.2)).abs() < 1e-15,
        "erfcx small",
    )?;
    ensure(erfcx_fn(f64::INFINITY).abs() < 1e-300, "erfcx Inf")?;
    ensure(
        (erfcx_fn(1e9) - 0.564_189_583_547_756_3e-9).abs() < 1e-22,
        "erfcx > 1e8",
    )?;
    Ok(())
}

/// Verifies `gamma`, `lgamma`, `factorial`, `lfactorial`, `digamma`, `trigamma`, `psigamma`,
/// `beta`, `lbeta`, `choose`, and `lchoose`.
///
/// # Returns
/// `Ok(())` when all gamma/polygamma/combinatorial checks pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn gamma_polygamma_beta_and_choose_cover_all_branches() -> RookResult<()> {
    ensure(
        gamma_fn(f64::NAN).is_nan() && lgamma_fn(f64::NAN).is_nan(),
        "gamma NaN",
    )?;
    ensure(
        gamma_fn(f64::INFINITY) == f64::INFINITY
            && gamma_fn(f64::NEG_INFINITY).is_nan()
            && lgamma_fn(f64::INFINITY) == f64::INFINITY
            && lgamma_fn(f64::NEG_INFINITY) == f64::INFINITY,
        "gamma/lgamma +-Inf",
    )?;
    ensure(
        gamma_fn(0.0).is_nan()
            && gamma_fn(-3.0).is_nan()
            && lgamma_fn(0.0) == f64::INFINITY
            && lgamma_fn(-2.0) == f64::INFINITY,
        "gamma/lgamma poles",
    )?;
    let refl_expected = core::f64::consts::PI / (core::f64::consts::FRAC_PI_4).sin();
    ensure(
        (gamma_fn(0.5) - core::f64::consts::PI.sqrt()).abs() < 1e-15
            && gamma_fn(0.25).mul_add(gamma_fn(0.75), -refl_expected).abs() < 1e-14
            && 2.0_f64
                .mul_add(core::f64::consts::PI.sqrt(), gamma_fn(-0.5))
                .abs()
                < 1e-14
            && gamma_fn(5.0).to_bits() == 24.0_f64.to_bits()
            && gamma_fn(25.5).is_finite()
            && gamma_fn(180.0) == f64::INFINITY,
        "gamma reflection, sub-half, exact int, Lanczos, overflow",
    )?;
    ensure(
        (lgamma_fn(0.25) - gamma_fn(0.25).ln()).abs() < 1e-14
            && (lgamma_fn(-1.5) - gamma_fn(-1.5).abs().ln()).abs() < 1e-14
            && (lgamma_fn(1.001) - gamma_fn(1.001).ln()).abs() < 1e-15
            && (lgamma_fn(2.001) - gamma_fn(2.001).ln()).abs() < 1e-15
            && (lgamma_fn(10.0) - factorial_fn(9.0).ln()).abs() < 1e-13
            && (lfactorial_fn(5.0) - 120.0_f64.ln()).abs() < 1e-14,
        "lgamma/lfactorial accuracy across near-1, near-2, negative, small, and large",
    )?;

    // digamma, trigamma, psigamma
    ensure(
        psigamma_fn(f64::NAN, 0).is_nan()
            && psigamma_fn(1.0, -1).is_nan()
            && psigamma_fn(f64::INFINITY, 0) == f64::INFINITY
            && psigamma_fn(f64::INFINITY, 1).abs() < 1e-16
            && psigamma_fn(f64::NEG_INFINITY, 0).is_nan()
            && digamma_fn(0.0).is_nan()
            && trigamma_fn(0.0) == f64::INFINITY
            && psigamma_fn(-1.0, 2).is_nan(),
        "psigamma poles and infinities",
    )?;
    ensure(
        (digamma_fn(1.0) + core::f64::consts::EULER_GAMMA).abs() < 1e-14
            && (digamma_fn(12.0) - (digamma_fn(11.0) + 1.0 / 11.0)).abs() < 1e-14
            && (digamma_fn(-0.5) - digamma_fn(1.5)).abs() < 1e-13
            && (trigamma_fn(1.0) - core::f64::consts::PI * core::f64::consts::PI / 6.0).abs()
                < 1e-14
            && (trigamma_fn(12.0) - (trigamma_fn(11.0) - 1.0 / 121.0)).abs() < 1e-14
            && trigamma_fn(-0.5).is_finite()
            && (psigamma_fn(2.5, 2) - psigamma_fn(1.5, 2) - 2.0 / (1.5_f64.powi(3))).abs() < 1e-13
            && psigamma_fn(-0.5, 2).is_finite()
            && psigamma_fn(15.0, 3).is_finite(),
        "psigamma recurrence and reflection",
    )?;

    // beta, lbeta, choose, lchoose
    ensure(
        lbeta_fn(f64::NAN, 1.0).is_nan()
            && lbeta_fn(-1.0, 1.0).is_nan()
            && beta_fn(-1.0, 1.0).is_nan()
            && lbeta_fn(0.0, 2.0) == f64::INFINITY
            && lbeta_fn(2.0, f64::INFINITY) == f64::NEG_INFINITY
            && (beta_fn(2.0, 3.0) - 1.0 / 12.0).abs() < 1e-15
            && (beta_fn(3.0, 2.0) - 1.0 / 12.0).abs() < 1e-15
            && lbeta_fn(2.0, 1e16).is_finite(),
        "beta and lbeta",
    )?;
    ensure(
        choose_fn(f64::NAN, 2.0).0.is_nan()
            && lchoose_fn(f64::NAN, 2.0).0.is_nan()
            && choose_fn(5.0, -1.0) == (0.0, false)
            && lchoose_fn(5.0, -1.0) == (f64::NEG_INFINITY, false)
            && choose_fn(5.0, 0.0) == (1.0, false)
            && lchoose_fn(5.0, 0.0) == (0.0, false)
            && choose_fn(5.0, 7.0) == (0.0, false)
            && lchoose_fn(5.0, 7.0) == (f64::NEG_INFINITY, false)
            && choose_fn(10.0, 8.0) == (45.0, false)
            && choose_fn(5.0, 2.3).1
            && lchoose_fn(5.0, 2.3).1
            && choose_fn(f64::INFINITY, 2.0).0 == f64::INFINITY
            && (choose_fn(0.5, 2.0).0 + 0.125).abs() < 1e-15
            && (choose_fn(-2.0, 3.0).0 + 4.0).abs() < 1e-15
            && choose_fn(100.0, 40.0).0 > 1e28
            && choose_fn(70.0, 35.0).0 > 1e20
            && (choose_fn(70.5, 35.0).0 - lchoose_fn(70.5, 35.0).0.exp()).abs()
                <= choose_fn(70.5, 35.0).0 * 1e-12
            && (lchoose_fn(-5.0, 4.0).0 - (70.0_f64).ln()).abs() < 1e-12
            && (lchoose_fn(-5.0, 3.0).0 - (35.0_f64).ln()).abs() < 1e-12
            && (lchoose_fn(2.5, 4.0).0 - choose_fn(2.5, 4.0).0.abs().ln()).abs() < 1e-12
            && (lchoose_fn(1.5, 4.0).0 - choose_fn(1.5, 4.0).0.abs().ln()).abs() < 1e-12
            && choose_fn(-2.0, 31.0) == (-32.0, false),
        "choose and lchoose across integer, fractional, negative, and large k > 30",
    )?;
    Ok(())
}

/// Verifies `project_tail_prob`, `extract_target_prob`, `pgamma_reg`/`qgamma_reg`,
/// `pbeta_reg`/`qbeta_reg`, and cylindrical/modified Bessel functions `bessel_j`/`y`/`i`/`k`.
///
/// # Returns
/// `Ok(())` when all incomplete integral and Bessel tests pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn incomplete_gamma_beta_and_bessel_suite_cover_all_branches() -> RookResult<()> {
    ensure(
        project_tail_prob(
            0.25,
            0.75,
            -1.386,
            -0.287,
            TailSide::Lower,
            ProbScale::Linear,
        )
        .to_bits()
            == 0.25_f64.to_bits()
            && project_tail_prob(
                0.25,
                0.75,
                -1.386,
                -0.287,
                TailSide::Upper,
                ProbScale::Linear,
            )
            .to_bits()
                == 0.75_f64.to_bits()
            && project_tail_prob(0.25, 0.75, -1.386, -0.287, TailSide::Lower, ProbScale::Log)
                .to_bits()
                == (-1.386_f64).to_bits()
            && project_tail_prob(0.25, 0.75, -1.386, -0.287, TailSide::Upper, ProbScale::Log)
                .to_bits()
                == (-0.287_f64).to_bits(),
        "project_tail_prob",
    )?;
    ensure(
        extract_target_prob(f64::NAN, TailSide::Lower, ProbScale::Linear).is_none()
            && extract_target_prob(-0.1, TailSide::Lower, ProbScale::Linear).is_none()
            && extract_target_prob(1.1, TailSide::Lower, ProbScale::Linear).is_none()
            && extract_target_prob(0.1, TailSide::Lower, ProbScale::Log).is_none()
            && extract_target_prob(-1.0, TailSide::Upper, ProbScale::Log).is_some(),
        "extract_target_prob validation",
    )?;

    // pgamma_reg & qgamma_reg across shape == 0, small shape < 0.25, cube <= 0.05, series & CF, lower/upper, linear/log.
    ensure(
        pgamma_reg(f64::NAN, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && pgamma_reg(1.0, -1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && pgamma_reg(-1.0, 0.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (pgamma_reg(0.0, 0.0, TailSide::Lower, ProbScale::Linear) - 1.0).abs() < 1e-16
            && pgamma_reg(-1.0, 2.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (pgamma_reg(f64::INFINITY, 2.0, TailSide::Lower, ProbScale::Linear) - 1.0).abs()
                < 1e-16,
        "pgamma_reg boundary cases",
    )?;
    for &(shape, x) in &[
        (0.1, 0.02),
        (0.5, 0.1),
        (0.5, 4.0),
        (3.5, 1.2),
        (3.5, 8.0),
        (20.0, 25.0),
    ] {
        let pl = pgamma_reg(x, shape, TailSide::Lower, ProbScale::Linear);
        let pu = pgamma_reg(x, shape, TailSide::Upper, ProbScale::Linear);
        let lpl = pgamma_reg(x, shape, TailSide::Lower, ProbScale::Log);
        let lpu = pgamma_reg(x, shape, TailSide::Upper, ProbScale::Log);
        ensure(
            (pl + pu - 1.0).abs() < 1e-14
                && (lpl.exp() - pl).abs() < 1e-14
                && (lpu.exp() - pu).abs() < 1e-14,
            "pgamma_reg tail/log consistency",
        )?;
        let q1 = qgamma_reg(pl, shape, TailSide::Lower, ProbScale::Linear);
        let q2 = qgamma_reg(lpu, shape, TailSide::Upper, ProbScale::Log);
        ensure(
            (q1 - x).abs() <= 1e-11 * x.max(1.0) && (q2 - x).abs() <= 1e-11 * x.max(1.0),
            "qgamma_reg roundtrip",
        )?;
    }
    // Extreme small quantile with shape = 0.3 (hitting cube <= 0.05 branch) and boundary 0/1/NaN.
    ensure(
        qgamma_reg(1e-20, 0.3, TailSide::Lower, ProbScale::Linear) > 0.0
            && qgamma_reg(0.0, 2.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && qgamma_reg(1.0, 2.0, TailSide::Lower, ProbScale::Linear) == f64::INFINITY
            && qgamma_reg(f64::NAN, 2.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qgamma_reg(0.5, -1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qgamma_reg(1.5, 2.0, TailSide::Lower, ProbScale::Linear).is_nan(),
        "qgamma_reg edge cases",
    )?;

    // pbeta_reg & qbeta_reg across a < 1, b < 1, a >= 1, b >= 1, both sides of split.
    ensure(
        pbeta_reg(f64::NAN, 1.0, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && pbeta_reg(0.5, f64::NAN, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && pbeta_reg(0.5, 0.0, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && pbeta_reg(-0.1, 2.0, 3.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (pbeta_reg(1.2, 2.0, 3.0, TailSide::Lower, ProbScale::Linear) - 1.0).abs() < 1e-16,
        "pbeta_reg boundaries",
    )?;
    for &(a, b, x) in &[
        (0.4, 0.6, 0.15),
        (0.4, 0.6, 0.85),
        (2.5, 5.0, 0.2),
        (2.5, 5.0, 0.8),
        (10.0, 3.0, 0.75),
    ] {
        let pl = pbeta_reg(x, a, b, TailSide::Lower, ProbScale::Linear);
        let pu = pbeta_reg(x, a, b, TailSide::Upper, ProbScale::Linear);
        let lpl = pbeta_reg(x, a, b, TailSide::Lower, ProbScale::Log);
        let lpu = pbeta_reg(x, a, b, TailSide::Upper, ProbScale::Log);
        ensure(
            (pl + pu - 1.0).abs() < 1e-14
                && (lpl.exp() - pl).abs() < 1e-14
                && (lpu.exp() - pu).abs() < 1e-14,
            "pbeta_reg consistency",
        )?;
        let q1 = qbeta_reg(pl, a, b, TailSide::Lower, ProbScale::Linear);
        let q2 = qbeta_reg(lpu, a, b, TailSide::Upper, ProbScale::Log);
        ensure(
            (q1 - x).abs() < 1e-12 && (q2 - x).abs() < 1e-12,
            "qbeta_reg roundtrip",
        )?;
    }
    ensure(
        qbeta_reg(0.0, 2.0, 2.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (qbeta_reg(1.0, 2.0, 2.0, TailSide::Lower, ProbScale::Linear) - 1.0).abs() < 1e-16
            && qbeta_reg(f64::NAN, 2.0, 2.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qbeta_reg(0.5, f64::NAN, 2.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qbeta_reg(0.5, -1.0, 2.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qbeta_reg(2.0, 2.0, 2.0, TailSide::Lower, ProbScale::Linear).is_nan(),
        "qbeta_reg boundaries",
    )?;

    // Bessel J, Y, I, K across x=0, x<=2, x<=24, x>24 (Hankel and Miller backward), negative & fractional orders, expon.scaled.
    ensure(
        bessel_j(-1.0, 0.0).is_nan()
            && bessel_j(1.0, f64::INFINITY).is_nan()
            && bessel_j(f64::INFINITY, 0.0).abs() < 1e-16
            && (bessel_j(0.0, 0.0) - 1.0).abs() < 1e-16
            && bessel_j(0.0, 2.0).abs() < 1e-16
            && bessel_j(0.0, -0.5) == f64::INFINITY
            && (bessel_j(2.0, -1.0) + bessel_j(2.0, 1.0)).abs() < 1e-14
            && (bessel_j(2.0, -2.0) - bessel_j(2.0, 2.0)).abs() < 1e-14
            && (bessel_j(1.0, 0.0) - 0.765_197_686_557_966_6).abs() < 1e-14
            && bessel_j(1.5, -0.5).is_finite()
            && bessel_j(50.0, 0.5).is_finite()
            && bessel_j(30.0, 25.0).is_finite()
            && bessel_j(30.0, -20.5).is_finite()
            && bessel_j(30.0, 120.0).is_finite(),
        "bessel_j across all regimes",
    )?;

    ensure(
        bessel_y(-1.0, 0.0).is_nan()
            && bessel_y(0.0, 0.0) == f64::NEG_INFINITY
            && bessel_y(f64::INFINITY, 0.0).abs() < 1e-16
            && (bessel_y(1.0, 0.0) - 0.088_256_964_215_676_96).abs() < 1e-13
            && (bessel_y(2.0, -1.0) + bessel_y(2.0, 1.0)).abs() < 1e-13
            && (bessel_y(2.0, -2.0) - bessel_y(2.0, 2.0)).abs() < 1e-13
            && bessel_y(2.0, 3.0).is_finite()
            && bessel_y(2.0, 0.5).is_finite()
            && bessel_y(50.0, 1.0).is_finite()
            && bessel_y(30.0, 15.0).is_finite(),
        "bessel_y across all regimes",
    )?;

    ensure(
        bessel_i(-1.0, 0.0, false).is_nan()
            && (bessel_i(0.0, 0.0, false) - 1.0).abs() < 1e-16
            && bessel_i(0.0, 2.0, false).abs() < 1e-16
            && bessel_i(0.0, -2.0, false).abs() < 1e-16
            && bessel_i(0.0, -0.5, false) == f64::INFINITY
            && bessel_i(f64::INFINITY, 0.0, false) == f64::INFINITY
            && bessel_i(f64::INFINITY, 0.0, true).abs() < 1e-16
            && (bessel_i(1.5, -2.0, false) - bessel_i(1.5, 2.0, false)).abs() < 1e-14
            && bessel_i(1.5, -0.5, false).is_finite()
            && bessel_i(1.5, -0.5, true).is_finite()
            && (-2.0_f64)
                .exp()
                .mul_add(-bessel_i(2.0, 0.0, false), bessel_i(2.0, 0.0, true))
                .abs()
                < 1e-14
            && bessel_i(60.0, 1.0, false).is_finite()
            && bessel_i(45.0, 10.0, true).is_finite()
            && bessel_i(500.0, 1.0, true) > 0.0,
        "bessel_i across all regimes",
    )?;

    ensure(
        bessel_k(-1.0, 0.0, false).is_nan()
            && bessel_k(0.0, 0.0, false) == f64::INFINITY
            && bessel_k(f64::INFINITY, 0.0, false).abs() < 1e-16
            && (bessel_k(1.0, 0.0, false) - 0.421_024_438_240_708_33).abs() < 1e-13
            && 1.0_f64
                .exp()
                .mul_add(-bessel_k(1.0, 0.0, false), bessel_k(1.0, 0.0, true))
                .abs()
                < 1e-13
            && (bessel_k(1.2, 0.3, false) - bessel_k(1.2, -0.3, false)).abs() < 1e-14
            && bessel_k(1.2, 1e-9, false).is_finite()
            && bessel_k(1.2, 3.0, false).is_finite()
            && 5.0_f64
                .exp()
                .mul_add(-bessel_k(5.0, 2.5, false), bessel_k(5.0, 2.5, true))
                .abs()
                < 1e-13
            && bessel_k(30.0, 1.0, false) > 0.0
            && bessel_k(500.0, 2.0, true) > 0.0,
        "bessel_k across Temme, Steed, and upward recurrence",
    )?;
    Ok(())
}
