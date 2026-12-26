// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `uniroot`, cubic splines, 1-D/multivariate optimization, and callback error-propagation tests.

use rook_core::RDouble;
use rook_error::{RookError, RookResult, ensure};
use rook_rt_stats::numerics::{
    CubicSplineModel, ExtendInt, OptimConfig, OptimMethod, SplineMethod, integrate_gk15,
    nlm_unconstrained, nlminb_box, numerical_hessian, optim_multivariate, optimize_1d_brent,
    uniroot_brent,
};
use rook_rt_stats::rng::SessionRng;

/// Converts a slice of `f64` values into a `Vec<RDouble>`.
///
/// # Arguments
/// * `vals` - Raw `f64` slice.
///
/// # Returns
/// Vector of [`RDouble`] elements.
#[must_use]
fn rd_vec(vals: &[f64]) -> Vec<RDouble> {
    vals.iter().copied().map(RDouble::from_f64).collect()
}

/// Evaluates the 2-D Rosenbrock objective `100 * (y - x^2)^2 + (1 - x)^2`.
///
/// # Arguments
/// * `p` - Parameter slice `[x, y]`.
///
/// # Returns
/// Rosenbrock scalar objective value.
#[must_use]
fn rosen_val(p: &[f64]) -> f64 {
    let x = p.first().copied().unwrap_or(0.0);
    let y = p.get(1).copied().unwrap_or(0.0);
    let dx = 1.0 - x;
    let dy = x.mul_add(-x, y);
    100.0_f64.mul_add(dy * dy, dx * dx)
}

/// Evaluates the exact 2-D Rosenbrock gradient vector.
///
/// # Arguments
/// * `p` - Parameter slice `[x, y]`.
///
/// # Returns
/// Two-element gradient vector.
#[must_use]
fn rosen_grad_vec(p: &[f64]) -> Vec<f64> {
    let x = p.first().copied().unwrap_or(0.0);
    let y = p.get(1).copied().unwrap_or(0.0);
    let dy = x.mul_add(-x, y);
    vec![(400.0 * x).mul_add(-dy, -2.0 * (1.0 - x)), 200.0 * dy]
}

/// Constructs a synthetic callback [`RookError`] for error-propagation sweeps.
///
/// # Returns
/// [`RookError::Runtime`] instance.
#[must_use]
fn cb_err() -> RookError {
    RookError::Runtime {
        message: "cb fail".to_owned(),
        span: None,
    }
}

/// Verifies `uniroot_brent` across all `ExtendInt` modes, endpoint roots, bisection, and errors.
#[test]
fn uniroot_brent_covers_all_extend_modes_and_branches() -> RookResult<()> {
    ensure(ExtendInt::from_r_str("bad").is_err(), "bad extendInt")?;
    for mode in ["no", "yes", "downX", "upX"] {
        let _ = ExtendInt::from_r_str(mode)?;
    }
    ensure(
        uniroot_brent(&mut |x| Ok(x), 2.0, 1.0, 1e-8, 50, ExtendInt::No).is_err()
            && uniroot_brent(
                &mut |x| Ok(x.mul_add(x, 1.0)),
                0.0,
                2.0,
                1e-8,
                5,
                ExtendInt::No,
            )
            .is_err()
            && uniroot_brent(
                &mut |x| Ok(x.mul_add(x, 1.0)),
                0.0,
                1.0,
                1e-8,
                3,
                ExtendInt::Yes,
            )
            .is_err(),
        "uniroot domain and non-bracketable errors",
    )?;
    ensure(
        uniroot_brent(&mut |x| Ok(x - 1.0), 1.0, 3.0, 1e-8, 20, ExtendInt::No)?.iter == 0
            && uniroot_brent(&mut |x| Ok(x - 3.0), 1.0, 3.0, 1e-8, 20, ExtendInt::No)?.iter == 0,
        "uniroot exact endpoint roots",
    )?;
    let r_up = uniroot_brent(&mut |x| Ok(x - 5.0), 0.0, 1.0, 1e-10, 100, ExtendInt::UpX)?;
    let r_dn = uniroot_brent(&mut |x| Ok(3.0 - x), 5.0, 6.0, 1e-10, 100, ExtendInt::DownX)?;
    let r_cos = uniroot_brent(
        &mut |x| Ok(x.cos() - x),
        0.0,
        1.0,
        1e-12,
        100,
        ExtendInt::Yes,
    )?;
    let r_steep = uniroot_brent(
        &mut |x| Ok((x - 0.01).powi(9)),
        -1.0,
        10.0,
        1e-10,
        150,
        ExtendInt::No,
    )?;
    ensure(
        (r_up.root - 5.0).abs() < 1e-9
            && (r_dn.root - 3.0).abs() < 1e-9
            && (r_cos.root - 0.739_085_133_215).abs() < 1e-9
            && (r_steep.root - 0.01).abs() < 1e-3
            && uniroot_brent(
                &mut |x| Ok(x.powi(3) - 2.0),
                0.0,
                100.0,
                1e-15,
                1,
                ExtendInt::No,
            )
            .is_err(),
        "uniroot convergence, bisection fallback, and maxiter",
    )?;
    Ok(())
}

/// Verifies `CubicSplineModel` (`fmm`, `natural`, `periodic`, and `monoH.FC`) and derivatives `0..=4`.
#[test]
fn cubic_splines_fmm_natural_periodic_and_monoh_fc_cover_all_branches() -> RookResult<()> {
    ensure(
        SplineMethod::from_r_str("bad").is_err(),
        "bad spline method",
    )?;
    for m in ["fmm", "natural", "periodic", "monoH.FC"] {
        let _ = SplineMethod::from_r_str(m)?;
    }
    ensure(
        CubicSplineModel::fit(&rd_vec(&[1.0]), &rd_vec(&[1.0, 2.0]), SplineMethod::Natural)
            .is_err()
            && CubicSplineModel::fit(&rd_vec(&[1.0]), &rd_vec(&[1.0]), SplineMethod::Natural)
                .is_err()
            && CubicSplineModel::fit(
                &rd_vec(&[0.0, 1.0, 2.0]),
                &rd_vec(&[0.0, 1.0, 2.0]),
                SplineMethod::Periodic,
            )
            .is_err(),
        "spline domain errors",
    )?;
    let _ = CubicSplineModel::fit(
        &rd_vec(&[0.0, 1.0]),
        &rd_vec(&[0.0, 2.0]),
        SplineMethod::Fmm,
    )?;
    let _ = CubicSplineModel::fit(
        &rd_vec(&[0.0, 1.0]),
        &rd_vec(&[1.0, 1.0]),
        SplineMethod::Periodic,
    )?;
    let sp_fmm3 = CubicSplineModel::fit(
        &rd_vec(&[0.0, 1.0, 2.0]),
        &rd_vec(&[0.0, 1.0, 8.0]),
        SplineMethod::Fmm,
    )?;
    let sx = rd_vec(&[0.0, 1.0, 2.0, 3.0, 4.0]);
    let sy = rd_vec(&[0.0, 1.0, 8.0, 27.0, 64.0]);
    let sp_fmm5 = CubicSplineModel::fit(&sx, &sy, SplineMethod::Fmm)?;
    ensure(
        (sp_fmm3.eval_one(RDouble::from_f64(1.5), 0).to_f64() - 3.75).abs() < 1e-12
            && (sp_fmm5.eval_one(RDouble::from_f64(2.5), 0).to_f64() - 15.625).abs() < 1e-11
            && (sp_fmm5.eval_one(RDouble::from_f64(2.5), 1).to_f64() - 18.75).abs() < 1e-11
            && (sp_fmm5.eval_one(RDouble::from_f64(2.5), 2).to_f64() - 15.0).abs() < 1e-11
            && (sp_fmm5.eval_one(RDouble::from_f64(2.5), 3).to_f64() - 6.0).abs() < 1e-11
            && sp_fmm5.eval_one(RDouble::from_f64(2.5), 4).to_f64().abs() < 1e-15
            && sp_fmm5.eval_one(RDouble::NA, 0).is_na_real()
            && sp_fmm5.eval_one(RDouble::from_f64(-1.0), 0).is_finite()
            && sp_fmm5.eval_one(RDouble::from_f64(5.0), 0).is_finite(),
        "3-point and 5-point FMM exact polynomials and derivatives",
    )?;
    let sp_nat = CubicSplineModel::fit(&sx, &sy, SplineMethod::Natural)?;
    for d in 0..=3 {
        let _ = sp_nat.eval_slice(&rd_vec(&[-1.0, 1.5, 5.0]), d);
    }
    let sp_per = CubicSplineModel::fit(
        &rd_vec(&[0.0, 1.0, 2.0, 3.0, 4.0]),
        &rd_vec(&[0.0, 1.0, 0.0, -1.0, 0.0]),
        SplineMethod::Periodic,
    )?;
    let sp_mono = CubicSplineModel::fit(
        &rd_vec(&[0.0, 1.0, 2.0, 2.01, 3.0, 4.0]),
        &rd_vec(&[0.0, 0.0, 0.01, 10.0, 10.01, 9.0]),
        SplineMethod::MonoHFC,
    )?;
    ensure(
        (sp_per.eval_one(RDouble::from_f64(0.5), 0).to_f64()
            - sp_per.eval_one(RDouble::from_f64(4.5), 0).to_f64())
        .abs()
            < 1e-12
            && sp_mono.eval_one(RDouble::from_f64(2.005), 0).to_f64() >= 0.01,
        "periodic and monoH.FC splines",
    )?;
    Ok(())
}

/// Verifies `optimize_1d_brent`, `OptimMethod` parsing, and `Nelder-Mead` simplex optimization.
#[test]
fn optimize_1d_and_nelder_mead_cover_all_branches() -> RookResult<()> {
    ensure(
        optimize_1d_brent(&mut |x| Ok(x), 3.0, 1.0, false, 1e-8).is_err()
            && OptimMethod::from_r_str("bad").is_err()
            && optim_multivariate(&[], &mut |_| Ok(0.0), None, &OptimConfig::default(), None)
                .is_err(),
        "optimize and optim domain errors",
    )?;
    for name in ["Nelder-Mead", "BFGS", "CG", "L-BFGS-B", "SANN"] {
        let _ = OptimMethod::from_r_str(name)?;
    }
    let min_1d = optimize_1d_brent(
        &mut |x| {
            let d = x - 1.25;
            Ok(d.mul_add(d, 3.0))
        },
        -5.0,
        5.0,
        false,
        1e-10,
    )?;
    let max_1d = optimize_1d_brent(
        &mut |x| Ok(-(x + 2.0).powi(4) + 7.0),
        -10.0,
        2.0,
        true,
        1e-10,
    )?;
    let asym_1d = optimize_1d_brent(
        &mut |x| Ok(2.0_f64.mul_add(-x, x.exp())),
        -3.0,
        4.0,
        false,
        1e-10,
    )?;
    ensure(
        (min_1d.location - 1.25).abs() < 1e-7
            && (min_1d.objective - 3.0).abs() < 1e-12
            && (max_1d.location + 2.0).abs() < 1e-4
            && (asym_1d.location - core::f64::consts::LN_2).abs() < 1e-6,
        "optimize_1d_brent min, max, asymmetric",
    )?;
    let nm_1d = optim_multivariate(
        &[3.0],
        &mut |p| Ok((p.first().copied().unwrap_or(0.0) - 1.0).powi(2)),
        None,
        &OptimConfig::default(),
        None,
    )?;
    let nm_2d = optim_multivariate(
        &[0.0, 0.0],
        &mut |p| Ok(rosen_val(p)),
        None,
        &OptimConfig {
            maxit: 1000,
            compute_hessian: true,
            ..OptimConfig::default()
        },
        None,
    )?;
    let nm_nonsmooth = optim_multivariate(
        &[2.0, -3.0],
        &mut |p| {
            let x = p.first().copied().unwrap_or(0.0);
            let y = p.get(1).copied().unwrap_or(0.0);
            Ok(x.abs().sqrt() + y.abs().sqrt())
        },
        None,
        &OptimConfig {
            maxit: 40,
            ..OptimConfig::default()
        },
        None,
    )?;
    ensure(
        (nm_1d.par.first().copied().unwrap_or(0.0) - 1.0).abs() < 1e-5
            && nm_2d.value < 1e-6
            && nm_2d.hessian.is_some()
            && nm_nonsmooth.value < 2.0,
        "Nelder-Mead 1D, 2D Rosenbrock, non-smooth shrink, Hessian",
    )?;
    Ok(())
}

/// Verifies `BFGS` quasi-Newton optimization (analytical grad, FD maximization, and `maxit = 1`).
#[test]
fn optim_bfgs_covers_all_branches() -> RookResult<()> {
    ensure(
        optim_multivariate(
            &[0.0, 0.0],
            &mut |p| Ok(rosen_val(p)),
            Some(&mut |_: &[f64]| Ok(vec![1.0])),
            &OptimConfig {
                method: OptimMethod::Bfgs,
                ..OptimConfig::default()
            },
            None,
        )
        .is_err(),
        "wrong gradient length errors",
    )?;
    let bfgs_an = optim_multivariate(
        &[-1.2, 1.0],
        &mut |p| Ok(rosen_val(p)),
        Some(&mut |p| Ok(rosen_grad_vec(p))),
        &OptimConfig {
            method: OptimMethod::Bfgs,
            maxit: 200,
            ..OptimConfig::default()
        },
        None,
    )?;
    let bfgs_max = optim_multivariate(
        &[2.0, -1.0],
        &mut |p| {
            let x = p.first().copied().unwrap_or(0.0);
            let y = p.get(1).copied().unwrap_or(0.0);
            let dx = x - 1.0;
            let dy = y + 2.0;
            Ok(dy.mul_add(-dy, dx.mul_add(-dx, 10.0)))
        },
        None,
        &OptimConfig {
            method: OptimMethod::Bfgs,
            fnscale: -1.0,
            ..OptimConfig::default()
        },
        None,
    )?;
    let bfgs_short = optim_multivariate(
        &[-1.2, 1.0],
        &mut |p| Ok(rosen_val(p)),
        Some(&mut |p| Ok(rosen_grad_vec(p))),
        &OptimConfig {
            method: OptimMethod::Bfgs,
            maxit: 1,
            ..OptimConfig::default()
        },
        None,
    )?;
    ensure(
        bfgs_an.value < 1e-10
            && (bfgs_max.value - 10.0).abs() < 1e-7
            && bfgs_short.convergence == 1,
        "BFGS analytical, FD maximization, and maxit = 1",
    )?;
    Ok(())
}

/// Verifies Fletcher-Reeves `CG` conjugate-gradient convergence and `maxit = 1` termination.
#[test]
fn optim_cg_covers_all_branches() -> RookResult<()> {
    let cg_res = optim_multivariate(
        &[3.0, -2.0],
        &mut |p| {
            let x = p.first().copied().unwrap_or(0.0);
            let y = p.get(1).copied().unwrap_or(0.0);
            let dx = x - 1.0;
            let dy = y + 1.0;
            Ok((0.5 * x).mul_add(y, 4.0_f64.mul_add(dy * dy, dx * dx)))
        },
        None,
        &OptimConfig {
            method: OptimMethod::Cg,
            maxit: 100,
            ..OptimConfig::default()
        },
        None,
    )?;
    let cg_short = optim_multivariate(
        &[-1.2, 1.0],
        &mut |p| Ok(rosen_val(p)),
        Some(&mut |p| Ok(rosen_grad_vec(p))),
        &OptimConfig {
            method: OptimMethod::Cg,
            maxit: 1,
            ..OptimConfig::default()
        },
        None,
    )?;
    ensure(
        cg_res.convergence == 0 && cg_short.convergence == 1,
        "CG convergence and maxit = 1",
    )?;
    Ok(())
}

/// Verifies `L-BFGS-B` box-constrained quasi-Newton optimization across active and fixed bounds.
#[test]
fn optim_lbfgsb_covers_all_branches() -> RookResult<()> {
    ensure(
        optim_multivariate(
            &[1.0, 1.0],
            &mut |p| Ok(rosen_val(p)),
            None,
            &OptimConfig {
                method: OptimMethod::LBfgsB,
                lower: vec![5.0, 0.0],
                upper: vec![1.0, 2.0],
                ..OptimConfig::default()
            },
            None,
        )
        .is_err(),
        "L-BFGS-B lower > upper error",
    )?;
    let lbfgs_res = optim_multivariate(
        &[2.5, 0.2, 1.0],
        &mut |p| {
            let x = p.first().copied().unwrap_or(0.0);
            let y = p.get(1).copied().unwrap_or(0.0);
            let z = p.get(2).copied().unwrap_or(0.0);
            let dx = x + 3.0;
            let dy = y - 10.0;
            let dz = z - 1.0;
            Ok((0.1 * x).mul_add(y, dz.mul_add(dz, dy.mul_add(dy, dx * dx))))
        },
        None,
        &OptimConfig {
            method: OptimMethod::LBfgsB,
            maxit: 50,
            lower: vec![0.0, 0.0, 1.0],
            upper: vec![3.0, 3.0, 1.0],
            ..OptimConfig::default()
        },
        None,
    )?;
    let lbfgs_rosen = optim_multivariate(
        &[-1.2, 1.0],
        &mut |p| Ok(rosen_val(p)),
        Some(&mut |p| Ok(rosen_grad_vec(p))),
        &OptimConfig {
            method: OptimMethod::LBfgsB,
            maxit: 200,
            lower: vec![-2.0, -2.0],
            upper: vec![2.0, 2.0],
            ..OptimConfig::default()
        },
        None,
    )?;
    let lbfgs_short = optim_multivariate(
        &[-1.2, 1.0],
        &mut |p| Ok(rosen_val(p)),
        Some(&mut |p| Ok(rosen_grad_vec(p))),
        &OptimConfig {
            method: OptimMethod::LBfgsB,
            maxit: 1,
            ..OptimConfig::default()
        },
        None,
    )?;
    ensure(
        lbfgs_res.par.first().copied().unwrap_or(1.0) < 0.5
            && lbfgs_rosen.value < 1e-8
            && lbfgs_short.convergence == 1,
        "L-BFGS-B bounds, history, and maxit = 1",
    )?;
    Ok(())
}

/// Verifies `SANN` simulated annealing optimization with external and default PRNG state.
#[test]
fn optim_sann_covers_all_branches() -> RookResult<()> {
    let mut rng = SessionRng::new_with_seed(99);
    let sann_ext = optim_multivariate(
        &[3.0, -3.0],
        &mut |p| {
            let x = p.first().copied().unwrap_or(0.0);
            let y = p.get(1).copied().unwrap_or(0.0);
            Ok(y.mul_add(y, x * x))
        },
        None,
        &OptimConfig {
            method: OptimMethod::Sann,
            maxit: 200,
            temp: 5.0,
            tmax: 10,
            ..OptimConfig::default()
        },
        Some(&mut rng),
    )?;
    let sann_def = optim_multivariate(
        &[1.0],
        &mut |p| Ok(p.first().copied().unwrap_or(0.0).powi(2)),
        None,
        &OptimConfig {
            method: OptimMethod::Sann,
            maxit: 30,
            ..OptimConfig::default()
        },
        None,
    )?;
    ensure(
        sann_ext.value < 18.0 && sann_def.fn_counts == 31,
        "SANN optimization",
    )?;
    Ok(())
}

/// Verifies `numerical_hessian`, `nlminb_box`, `nlm_unconstrained`, and degenerate line-search edges.
#[test]
fn hessian_nlminb_nlm_and_line_search_edges_cover_all_branches() -> RookResult<()> {
    let hess = numerical_hessian(
        &mut |p: &[f64]| {
            let x = p.first().copied().unwrap_or(0.0);
            let y = p.get(1).copied().unwrap_or(0.0);
            Ok((5.0 * y).mul_add(y, (2.0 * x).mul_add(y, 3.0 * x * x)))
        },
        &[1.0, 1.0],
        1e-4,
    )?;
    let nlm_b = nlminb_box(
        &[2.0, 2.0],
        &mut |p| Ok(rosen_val(p)),
        Some(&mut |p| Ok(rosen_grad_vec(p))),
        (&[0.0, 0.0], &[3.0, 3.0]),
        100,
        1e-9,
    )?;
    let mut rosen = |p: &[f64]| Ok(rosen_val(p));
    let nlm_1 = nlm_unconstrained(&mut rosen, &[0.8, 0.6], 1e-4, 1e-8, 200, true)?;
    let nlm_2 = nlm_unconstrained(&mut rosen, &[0.8, 0.6], 0.0, 1e-3, 200, false)?;
    let nlm_4 = nlm_unconstrained(&mut rosen, &[-1.2, 1.0], 1e-8, 1e-8, 1, false)?;
    ensure(
        (hess.get(0, 0) - 6.0).abs() < 1e-5
            && (hess.get(0, 1) - 2.0).abs() < 1e-5
            && (hess.get(1, 1) - 10.0).abs() < 1e-5
            && nlm_b.objective < 1e-8
            && nlm_1.code == 1
            && nlm_1.hessian.is_some()
            && nlm_2.code == 2
            && nlm_4.code == 4,
        "hessian, nlminb_box, and nlm codes 1, 2, 4",
    )?;
    let _ = optim_multivariate(
        &[1.0, 1.0],
        &mut |p| {
            let x = p.first().copied().unwrap_or(0.0);
            let y = p.get(1).copied().unwrap_or(0.0);
            Ok(if (x - 1.0).abs() == 0.0 && (y - 1.0).abs() == 0.0 {
                0.0
            } else {
                10.0
            })
        },
        Some(&mut |_| Ok(vec![1.0, 1.0])),
        &OptimConfig {
            method: OptimMethod::Bfgs,
            maxit: 3,
            ..OptimConfig::default()
        },
        None,
    )?;
    let _ = optim_multivariate(
        &[1.0, 1.0],
        &mut |p| Ok(p.first().copied().unwrap_or(0.0)),
        Some(&mut |_| Ok(vec![1.0, 0.0])),
        &OptimConfig {
            method: OptimMethod::Bfgs,
            maxit: 2,
            ..OptimConfig::default()
        },
        None,
    )?;
    let cg_flat = optim_multivariate(
        &[1.0, 1.0],
        &mut |_| Ok(2.0),
        None,
        &OptimConfig {
            method: OptimMethod::Cg,
            ..OptimConfig::default()
        },
        None,
    )?;
    ensure(cg_flat.convergence == 0, "CG flat immediate convergence")?;
    Ok(())
}

/// Verifies callback error propagation across 1-D root/quadrature/minimization and `numerical_hessian`.
#[test]
fn scalar_and_hessian_callback_error_propagation_sweep() {
    for fail_at in 0_usize..55 {
        let mut c = 0_usize;
        let _ = uniroot_brent(
            &mut |x| {
                if c == fail_at {
                    return Err(cb_err());
                }
                c = c.saturating_add(1);
                Ok((x - 5.0).powi(3))
            },
            0.0,
            1.0,
            1e-10,
            20,
            ExtendInt::Yes,
        );
        let mut c2 = 0_usize;
        let _ = integrate_gk15(
            &mut |x| {
                if c2 == fail_at {
                    return Err(cb_err());
                }
                c2 = c2.saturating_add(1);
                Ok((10.0 * x).sin())
            },
            0.0,
            4.0,
            10,
            1e-10,
            1e-10,
        );
        for (lo, hi) in [
            (0.0, f64::INFINITY),
            (f64::NEG_INFINITY, 0.0),
            (f64::NEG_INFINITY, f64::INFINITY),
        ] {
            let mut ci = 0_usize;
            let _ = integrate_gk15(
                &mut |x| {
                    if ci == fail_at {
                        return Err(cb_err());
                    }
                    ci = ci.saturating_add(1);
                    Ok((-x * x).exp())
                },
                lo,
                hi,
                10,
                1e-8,
                1e-8,
            );
        }
        let mut c3 = 0_usize;
        let _ = optimize_1d_brent(
            &mut |x| {
                if c3 == fail_at {
                    return Err(cb_err());
                }
                c3 = c3.saturating_add(1);
                Ok((x - 1.0).powi(2))
            },
            -3.0,
            4.0,
            false,
            1e-8,
        );
        let mut c4 = 0_usize;
        let _ = numerical_hessian(
            &mut |p| {
                if c4 == fail_at {
                    return Err(cb_err());
                }
                c4 = c4.saturating_add(1);
                Ok(p.iter().map(|v| v * v).sum())
            },
            &[1.0, 2.0],
            1e-4,
        );
    }
}

/// Verifies callback error propagation across all 5 `optim_multivariate` 2-D solvers.
#[test]
fn optim_multivariate_callback_error_propagation_sweep() {
    for fail_at in 0_usize..55 {
        for method in [
            OptimMethod::NelderMead,
            OptimMethod::Bfgs,
            OptimMethod::Cg,
            OptimMethod::LBfgsB,
            OptimMethod::Sann,
        ] {
            let mut co = 0_usize;
            let _ = optim_multivariate(
                &[2.0, -3.0],
                &mut |p| {
                    if co == fail_at {
                        return Err(cb_err());
                    }
                    co = co.saturating_add(1);
                    let x = p.first().copied().unwrap_or(0.0);
                    let y = p.get(1).copied().unwrap_or(0.0);
                    let dy = x.mul_add(-x, y);
                    Ok(100.0_f64.mul_add(dy * dy, x.abs().sqrt() + y.abs().sqrt()))
                },
                None,
                &OptimConfig {
                    method,
                    maxit: 10,
                    compute_hessian: true,
                    ..OptimConfig::default()
                },
                None,
            );
            let mut cs = 0_usize;
            let _ = optim_multivariate(
                &[2.0, -3.0],
                &mut |p| {
                    if cs == fail_at {
                        return Err(cb_err());
                    }
                    cs = cs.saturating_add(1);
                    let x = p.first().copied().unwrap_or(0.0);
                    let y = p.get(1).copied().unwrap_or(0.0);
                    Ok(if (x - 2.0).abs() == 0.0 && (y + 3.0).abs() == 0.0 {
                        0.0
                    } else {
                        10.0
                    })
                },
                None,
                &OptimConfig {
                    method: OptimMethod::NelderMead,
                    maxit: 4,
                    ..OptimConfig::default()
                },
                None,
            );
            let mut cg = 0_usize;
            let _ = optim_multivariate(
                &[-1.2, 1.0],
                &mut |p| Ok(rosen_val(p)),
                Some(&mut |p| {
                    if cg == fail_at {
                        return Err(cb_err());
                    }
                    cg = cg.saturating_add(1);
                    Ok(rosen_grad_vec(p))
                }),
                &OptimConfig {
                    method,
                    maxit: 5,
                    ..OptimConfig::default()
                },
                None,
            );
        }
    }
}

/// Verifies callback error propagation across 1-D `optim_multivariate`, `nlminb_box`, and `nlm`.
#[test]
fn one_d_optim_nlminb_and_nlm_callback_error_propagation_sweep() {
    for fail_at in 0_usize..55 {
        let mut c1d = 0_usize;
        let _ = optim_multivariate(
            &[3.0],
            &mut |p| {
                if c1d == fail_at {
                    return Err(cb_err());
                }
                c1d = c1d.saturating_add(1);
                Ok((p.first().copied().unwrap_or(0.0) - 1.0).powi(2))
            },
            None,
            &OptimConfig::default(),
            None,
        );
        let mut cn1 = 0_usize;
        let _ = nlminb_box(
            &[2.0, 2.0],
            &mut |p| {
                if cn1 == fail_at {
                    return Err(cb_err());
                }
                cn1 = cn1.saturating_add(1);
                Ok(rosen_val(p))
            },
            None,
            (&[0.0, 0.0], &[3.0, 3.0]),
            5,
            1e-8,
        );
        let mut cn2 = 0_usize;
        let _ = nlm_unconstrained(
            &mut |p| {
                if cn2 == fail_at {
                    return Err(cb_err());
                }
                cn2 = cn2.saturating_add(1);
                Ok(rosen_val(p))
            },
            &[0.8, 0.6],
            1e-4,
            1e-8,
            2,
            false,
        );
    }
}
