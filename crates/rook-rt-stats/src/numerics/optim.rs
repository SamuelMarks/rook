// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Multivariate optimization (`Nelder-Mead`, `BFGS`, `CG`, `L-BFGS-B`, `SANN`), `nlminb`, and `nlm`.

use super::{
    MultivariateGrad, MultivariateObj, NlmResult, OptimConfig, OptimMethod, OptimResult, f64_at,
    numerical_hessian, optimize_1d_brent, set_at, usize_to_f64,
};
use crate::rng::SessionRng;
use rook_error::{RookError, RookResult};
use rook_rt_linalg::linalg::DenseMatrix;

/// Mutable evaluation counter pair `(fn_counts, gr_counts)` shared across optimizer steps.
struct EvalCounters {
    /// Objective evaluation count.
    fn_counts: usize,
    /// Gradient evaluation count.
    gr_counts: usize,
}

/// Evaluates analytical or central finite-difference gradient of `func` at `x`.
///
/// # Arguments
/// * `x` - Current parameter vector.
/// * `cfg` - Active [`OptimConfig`] (`fnscale`, `ndeps`).
/// * `bounds` - Optional `(lower, upper)` box bounds.
/// * `func` - Mutable objective callback.
/// * `grad_fn` - Optional analytical gradient callback.
/// * `counts` - Mutable `EvalCounters`.
///
/// # Returns
/// Scaled gradient vector of length `x.len()`.
///
/// # Errors
/// Propagates callback errors or [`RookError::DistributionDomainError`] if `grad_fn` returns wrong length.
fn eval_grad_or_fd(
    x: &[f64],
    cfg: &OptimConfig,
    bounds: Option<(&[f64], &[f64])>,
    func: MultivariateObj<'_>,
    grad_fn: &mut Option<MultivariateGrad<'_>>,
    counts: &mut EvalCounters,
) -> RookResult<Vec<f64>> {
    counts.gr_counts = counts.gr_counts.saturating_add(1);
    if let Some(g_cb) = grad_fn.as_deref_mut() {
        let raw_g = g_cb(x)?;
        if raw_g.len() != x.len() {
            return Err(RookError::DistributionDomainError {
                distribution: "optim",
                detail: format!(
                    "gradient in optim evaluated to length {}, expected {}",
                    raw_g.len(),
                    x.len()
                ),
            });
        }
        return Ok(raw_g.into_iter().map(|v| v / cfg.fnscale).collect());
    }
    let n = x.len();
    let mut grad = Vec::with_capacity(n);
    let mut probe = x.to_vec();
    let eps_base = cfg.ndeps.max(1e-8);
    for i in 0..n {
        let xi = f64_at(x, i);
        let h = eps_base * xi.abs().max(1.0);
        let (xp, xm) = if let Some((lo_s, hi_s)) = bounds {
            let lo = lo_s.get(i).copied().unwrap_or(f64::NEG_INFINITY);
            let hi = hi_s.get(i).copied().unwrap_or(f64::INFINITY);
            ((xi + h).min(hi), (xi - h).max(lo))
        } else {
            (xi + h, xi - h)
        };
        let span = xp - xm;
        if span <= 0.0 {
            grad.push(0.0);
            continue;
        }
        set_at(&mut probe, i, xp);
        counts.fn_counts = counts.fn_counts.saturating_add(1);
        let fp = func(&probe)? / cfg.fnscale;
        set_at(&mut probe, i, xm);
        counts.fn_counts = counts.fn_counts.saturating_add(1);
        let fm = func(&probe)? / cfg.fnscale;
        set_at(&mut probe, i, xi);
        grad.push((fp - fm) / span);
    }
    Ok(grad)
}

/// Runs multivariate optimization (`optim`) across all 5 standard R methods.
///
/// # Arguments
/// * `init_par` - Initial parameter vector (`len >= 1`, finite).
/// * `func` - Objective callback `fn(x)`.
/// * `grad_fn` - Optional analytical gradient callback `gr(x)`.
/// * `cfg` - [`OptimConfig`] control parameters.
/// * `rng_opt` - Optional [`SessionRng`] (used by [`OptimMethod::Sann`]).
///
/// # Returns
/// [`OptimResult`] containing `$par`, `$value`, `$counts`, `$convergence`, `$message`, and `$hessian`.
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] on empty/non-finite `init_par`, `fnscale == 0`,
/// or invalid `L-BFGS-B` bounds (`lower > upper`), and propagates objective/gradient callback errors.
pub fn optim_multivariate(
    init_par: &[f64],
    func: MultivariateObj<'_>,
    mut grad_fn: Option<MultivariateGrad<'_>>,
    cfg: &OptimConfig,
    rng_opt: Option<&mut SessionRng>,
) -> RookResult<OptimResult> {
    let bad_par = [init_par.is_empty(), init_par.iter().any(|v| !v.is_finite())].contains(&true);
    if [bad_par, !cfg.fnscale.is_finite(), cfg.fnscale == 0.0].contains(&true) {
        return Err(RookError::DistributionDomainError {
            distribution: "optim",
            detail: "initial parameters and fnscale must be non-empty and finite (fnscale != 0)"
                .to_owned(),
        });
    }
    let mut res = match cfg.method {
        OptimMethod::NelderMead => optim_nelder_mead(init_par, func, cfg)?,
        OptimMethod::Bfgs => optim_bfgs(init_par, func, &mut grad_fn, cfg)?,
        OptimMethod::Cg => optim_cg(init_par, func, &mut grad_fn, cfg)?,
        OptimMethod::LBfgsB => optim_lbfgsb(init_par, func, &mut grad_fn, cfg)?,
        OptimMethod::Sann => optim_sann(init_par, func, cfg, rng_opt)?,
    };
    if cfg.compute_hessian {
        res.hessian = Some(numerical_hessian(func, &res.par, cfg.ndeps)?);
    }
    Ok(res)
}

/// Downhill simplex Nelder-Mead optimizer (`alpha = 1`, `gamma = 2`, `beta = 0.5`, `sigma = 0.5`).
///
/// # Arguments
/// * `init_par` - Initial parameter slice.
/// * `func` - Mutable objective callback.
/// * `cfg` - [`OptimConfig`].
///
/// # Returns
/// [`OptimResult`].
///
/// # Errors
/// Propagates objective callback errors.
fn optim_nelder_mead(
    init_par: &[f64],
    func: MultivariateObj<'_>,
    cfg: &OptimConfig,
) -> RookResult<OptimResult> {
    let n = init_par.len();
    if n == 1 {
        let x0 = init_par.first().copied().unwrap_or(0.0);
        let span = x0.abs().max(1.0) * 10.0;
        let mut fn_counts = 0_usize;
        let brent = optimize_1d_brent(
            &mut |x| {
                fn_counts = fn_counts.saturating_add(1);
                Ok(func(&[x])? / cfg.fnscale)
            },
            x0 - span,
            x0 + span,
            false,
            cfg.reltol.max(1e-10),
        )?;
        return Ok(OptimResult {
            par: vec![brent.location],
            value: brent.objective * cfg.fnscale,
            fn_counts,
            gr_counts: None,
            convergence: 0,
            message: "CONVERGED".to_owned(),
            hessian: None,
        });
    }
    let mut simplex: Vec<(Vec<f64>, f64)> = Vec::with_capacity(n.saturating_add(1));
    let mut fn_counts = 1_usize;
    let f0 = func(init_par)? / cfg.fnscale;
    simplex.push((init_par.to_vec(), f0));
    let max_abs = init_par.iter().fold(0.0_f64, |a, &v| a.max(v.abs()));
    let step = if max_abs == 0.0 { 0.1 } else { 0.1 * max_abs };
    for i in 0..n {
        let mut vert = init_par.to_vec();
        set_at(&mut vert, i, f64_at(init_par, i) + step);
        fn_counts = fn_counts.saturating_add(1);
        let fv = func(&vert)? / cfg.fnscale;
        simplex.push((vert, fv));
    }
    let mut converged = false;
    for _ in 0..cfg.maxit {
        simplex.sort_by(|a, b| a.1.total_cmp(&b.1));
        let f_best = simplex.first().map_or(0.0, |v| v.1);
        let f_worst = simplex.last().map_or(0.0, |v| v.1);
        if [
            f_best <= cfg.abstol,
            (f_worst - f_best).abs() <= cfg.reltol * (f_best.abs() + cfg.reltol),
        ]
        .into_iter()
        .any(|b| b)
        {
            converged = true;
            break;
        }
        nelder_mead_simplex_step(&mut simplex, n, cfg.fnscale, func, &mut fn_counts)?;
    }
    simplex.sort_by(|a, b| a.1.total_cmp(&b.1));
    let (best_par, best_f) = simplex.into_iter().next().unwrap_or_default();
    Ok(OptimResult {
        par: best_par,
        value: best_f * cfg.fnscale,
        fn_counts,
        gr_counts: None,
        convergence: i32::from(!converged),
        message: if converged {
            "CONVERGED".to_owned()
        } else {
            "MAXIT_REACHED".to_owned()
        },
        hessian: None,
    })
}

/// Shrinks all non-best vertices of `simplex` halfway toward `simplex[0]`.
///
/// # Arguments
/// * `simplex` - Sorted simplex vertices `(par, f_val)`.
/// * `n` - Parameter dimension (`>= 2`).
/// * `fnscale` - Objective scale factor.
/// * `func` - Mutable objective callback.
/// * `fn_counts` - Mutable evaluation counter.
///
/// # Returns
/// `Ok(())` after updating `simplex[1..=n]`.
///
/// # Errors
/// Propagates objective callback errors.
fn shrink_simplex_toward_best(
    simplex: &mut [(Vec<f64>, f64)],
    n: usize,
    fnscale: f64,
    func: MultivariateObj<'_>,
    fn_counts: &mut usize,
) -> RookResult<()> {
    let best_pt = simplex.first().map_or_else(Vec::new, |v| v.0.clone());
    for idx in 1..=n {
        let shrunk: Vec<f64> = best_pt
            .iter()
            .zip(simplex.get(idx).map_or(&[][..], |v| v.0.as_slice()).iter())
            .map(|(&b, &v)| f64::midpoint(b, v))
            .collect();
        *fn_counts = fn_counts.saturating_add(1);
        let fs = func(&shrunk)? / fnscale;
        set_at(simplex, idx, (shrunk, fs));
    }
    Ok(())
}

/// Executes one reflection / expansion / contraction / shrink step on a sorted `(n + 1)` simplex.
///
/// # Arguments
/// * `simplex` - Sorted simplex vertices `(par, f_val)`.
/// * `n` - Parameter dimension (`>= 2`).
/// * `fnscale` - Objective scale factor.
/// * `func` - Mutable objective callback.
/// * `fn_counts` - Mutable evaluation counter.
///
/// # Returns
/// `Ok(())` after updating `simplex`.
///
/// # Errors
/// Propagates objective callback errors.
fn nelder_mead_simplex_step(
    simplex: &mut [(Vec<f64>, f64)],
    n: usize,
    fnscale: f64,
    func: MultivariateObj<'_>,
    fn_counts: &mut usize,
) -> RookResult<()> {
    let n_f = usize_to_f64(n);
    let f_best = simplex.first().map_or(0.0, |v| v.1);
    let f_worst = simplex.last().map_or(0.0, |v| v.1);
    let f_second_worst = simplex.get(n.saturating_sub(1)).map_or(f_worst, |v| v.1);
    let mut centroid = vec![0.0_f64; n];
    for (v, _) in simplex.iter().take(n) {
        for (c_slot, &vj) in centroid.iter_mut().zip(v.iter()) {
            *c_slot += vj / n_f;
        }
    }
    let worst_pt = simplex.last().map_or_else(Vec::new, |v| v.0.clone());
    let reflected: Vec<f64> = centroid
        .iter()
        .zip(worst_pt.iter())
        .map(|(&c, &w)| 2.0_f64.mul_add(c, -w))
        .collect();
    *fn_counts = fn_counts.saturating_add(1);
    let f_refl = func(&reflected)? / fnscale;
    if f_refl < f_best {
        let expanded: Vec<f64> = centroid
            .iter()
            .zip(reflected.iter())
            .map(|(&c, &r)| 2.0_f64.mul_add(r - c, c))
            .collect();
        *fn_counts = fn_counts.saturating_add(1);
        let f_exp = func(&expanded)? / fnscale;
        let chosen = if f_exp < f_refl {
            (expanded, f_exp)
        } else {
            (reflected, f_refl)
        };
        set_at(simplex, n, chosen);
    } else if f_refl < f_second_worst {
        set_at(simplex, n, (reflected, f_refl));
    } else {
        let base_pt = if f_refl < f_worst {
            &reflected
        } else {
            &worst_pt
        };
        let contracted: Vec<f64> = centroid
            .iter()
            .zip(base_pt.iter())
            .map(|(&c, &w)| f64::midpoint(c, w))
            .collect();
        *fn_counts = fn_counts.saturating_add(1);
        let f_cont = func(&contracted)? / fnscale;
        if f_cont < f_worst.min(f_refl) {
            set_at(simplex, n, (contracted, f_cont));
        } else {
            shrink_simplex_toward_best(simplex, n, fnscale, func, fn_counts)?;
        }
    }
    Ok(())
}

/// Armijo backtracking line search along descent direction (with optional box projection).
///
/// # Arguments
/// * `x` - Current iterate slice.
/// * `fx` - Current scaled objective value.
/// * `grad` - Current scaled gradient slice.
/// * `dir` - Search direction slice.
/// * `bounds` - Optional `(lower, upper)` box bounds.
/// * `fnscale` - Objective scale factor.
/// * `func` - Mutable objective callback.
/// * `counts` - Mutable evaluation counters.
///
/// # Returns
/// `(x_next, f_next)` satisfying sufficient decrease (or `(x, fx)` if step underflows).
///
/// # Errors
/// Propagates objective callback errors.
fn armijo_backtrack(
    (x, fx, grad, dir): (&[f64], f64, &[f64], &[f64]),
    bounds: Option<(&[f64], &[f64])>,
    fnscale: f64,
    func: MultivariateObj<'_>,
    counts: &mut EvalCounters,
) -> RookResult<(Vec<f64>, f64)> {
    let mut alpha = 1.0_f64;
    let c1 = 1e-4_f64;
    for _ in 0..28 {
        let cand: Vec<f64> = x
            .iter()
            .zip(dir.iter())
            .enumerate()
            .map(|(i, (&xi, &di))| {
                let raw = alpha.mul_add(di, xi);
                if let Some((lo_s, hi_s)) = bounds {
                    let lo = lo_s.get(i).copied().unwrap_or(f64::NEG_INFINITY);
                    let hi = hi_s.get(i).copied().unwrap_or(f64::INFINITY);
                    raw.clamp(lo, hi)
                } else {
                    raw
                }
            })
            .collect();
        let pred_drop: f64 = grad
            .iter()
            .zip(cand.iter().zip(x.iter()))
            .map(|(&gi, (&ci, &xi))| gi * (ci - xi))
            .sum();
        counts.fn_counts = counts.fn_counts.saturating_add(1);
        let f_cand = func(&cand)? / fnscale;
        if [f_cand.is_finite(), f_cand <= c1.mul_add(pred_drop, fx)]
            .into_iter()
            .all(|b| b)
        {
            return Ok((cand, f_cand));
        }
        alpha *= 0.5;
    }
    Ok((x.to_vec(), fx))
}

/// Applies the rank-2 `BFGS` inverse-Hessian update `H <- (I - rho s y^T) H (I - rho y s^T) + rho s s^T`.
///
/// # Arguments
/// * `inv_h` - Mutable `n x n` inverse-Hessian approximation.
/// * `s_vec` - Parameter step `x_{k+1} - x_k`.
/// * `y_vec` - Gradient difference `g_{k+1} - g_k`.
fn update_bfgs_inv_hessian(inv_h: &mut DenseMatrix, s_vec: &[f64], y_vec: &[f64]) {
    let sty: f64 = s_vec.iter().zip(y_vec.iter()).map(|(&s, &y)| s * y).sum();
    if sty <= 1e-14 {
        return;
    }
    let n = s_vec.len();
    let rho = 1.0 / sty;
    let mut hy = vec![0.0_f64; n];
    for i in 0..n {
        let mut acc = 0.0_f64;
        for j in 0..n {
            acc = inv_h.get(i, j).mul_add(f64_at(y_vec, j), acc);
        }
        set_at(&mut hy, i, acc);
    }
    let ythy: f64 = y_vec.iter().zip(hy.iter()).map(|(&y, &h)| y * h).sum();
    let scale_ss = rho * rho.mul_add(ythy, 1.0);
    for i in 0..n {
        let si = f64_at(s_vec, i);
        let hyi = f64_at(&hy, i);
        for j in 0..n {
            let sj = f64_at(s_vec, j);
            let hyj = f64_at(&hy, j);
            let cross = si.mul_add(hyj, hyi * sj);
            let base = rho.mul_add(-cross, inv_h.get(i, j));
            inv_h.set(i, j, (scale_ss * si).mul_add(sj, base));
        }
    }
}

/// Inverse-Hessian `BFGS` quasi-Newton optimizer.
///
/// # Arguments
/// * `init_par` - Initial parameter vector.
/// * `func` - Mutable objective callback.
/// * `grad_fn` - Optional gradient callback.
/// * `cfg` - [`OptimConfig`].
///
/// # Returns
/// [`OptimResult`].
///
/// # Errors
/// Propagates objective and gradient callback errors.
fn optim_bfgs(
    init_par: &[f64],
    func: MultivariateObj<'_>,
    grad_fn: &mut Option<MultivariateGrad<'_>>,
    cfg: &OptimConfig,
) -> RookResult<OptimResult> {
    let n = init_par.len();
    let mut x = init_par.to_vec();
    let mut counts = EvalCounters {
        fn_counts: 1,
        gr_counts: 0,
    };
    let mut fx = func(&x)? / cfg.fnscale;
    let mut grad = eval_grad_or_fd(&x, cfg, None, func, grad_fn, &mut counts)?;
    let mut inv_h = DenseMatrix::identity(n);
    let mut converged = false;

    for _ in 0..cfg.maxit {
        let g_norm = grad.iter().map(|&g| g * g).sum::<f64>().sqrt();
        if [fx <= cfg.abstol, g_norm <= cfg.reltol.max(1e-10)]
            .into_iter()
            .any(|b| b)
        {
            converged = true;
            break;
        }
        let mut dir = vec![0.0_f64; n];
        for i in 0..n {
            let mut acc = 0.0_f64;
            for j in 0..n {
                acc = inv_h.get(i, j).mul_add(f64_at(&grad, j), acc);
            }
            set_at(&mut dir, i, -acc);
        }
        let (x_next, f_next) =
            armijo_backtrack((&x, fx, &grad, &dir), None, cfg.fnscale, func, &mut counts)?;
        let s_vec: Vec<f64> = x_next
            .iter()
            .zip(x.iter())
            .map(|(&xn, &xc)| xn - xc)
            .collect();
        let s_norm = s_vec.iter().map(|&s| s * s).sum::<f64>().sqrt();
        let small_f_and_g = [
            (fx - f_next).abs() <= cfg.reltol * (fx.abs() + cfg.reltol),
            g_norm <= cfg.reltol.sqrt(),
        ]
        .into_iter()
        .all(|b| b);
        if [small_f_and_g, s_norm <= 1e-14].into_iter().any(|b| b) {
            x = x_next;
            fx = f_next;
            converged = true;
            break;
        }
        let grad_next = eval_grad_or_fd(&x_next, cfg, None, func, grad_fn, &mut counts)?;
        let y_vec: Vec<f64> = grad_next
            .iter()
            .zip(grad.iter())
            .map(|(&gn, &gc)| gn - gc)
            .collect();
        update_bfgs_inv_hessian(&mut inv_h, &s_vec, &y_vec);
        x = x_next;
        fx = f_next;
        grad = grad_next;
    }
    Ok(OptimResult {
        par: x,
        value: fx * cfg.fnscale,
        fn_counts: counts.fn_counts,
        gr_counts: Some(counts.gr_counts),
        convergence: i32::from(!converged),
        message: if converged {
            "CONVERGED".to_owned()
        } else {
            "MAXIT_REACHED".to_owned()
        },
        hessian: None,
    })
}

/// Polak-Ribiere+ nonlinear Conjugate Gradient (`CG`) optimizer.
///
/// # Arguments
/// * `init_par` - Initial parameter vector.
/// * `func` - Mutable objective callback.
/// * `grad_fn` - Optional gradient callback.
/// * `cfg` - [`OptimConfig`].
///
/// # Returns
/// [`OptimResult`].
///
/// # Errors
/// Propagates objective and gradient callback errors.
fn optim_cg(
    init_par: &[f64],
    func: MultivariateObj<'_>,
    grad_fn: &mut Option<MultivariateGrad<'_>>,
    cfg: &OptimConfig,
) -> RookResult<OptimResult> {
    let n = init_par.len();
    let mut x = init_par.to_vec();
    let mut counts = EvalCounters {
        fn_counts: 1,
        gr_counts: 0,
    };
    let mut fx = func(&x)? / cfg.fnscale;
    let mut grad = eval_grad_or_fd(&x, cfg, None, func, grad_fn, &mut counts)?;
    let mut dir: Vec<f64> = grad.iter().map(|&g| -g).collect();
    let mut converged = false;

    for iter in 0..cfg.maxit {
        let g_sq: f64 = grad.iter().map(|&g| g * g).sum();
        if [fx <= cfg.abstol, g_sq.sqrt() <= cfg.reltol.max(1e-10)]
            .into_iter()
            .any(|b| b)
        {
            converged = true;
            break;
        }
        let slope: f64 = grad.iter().zip(dir.iter()).map(|(&g, &d)| g * d).sum();
        if slope >= 0.0 {
            dir = grad.iter().map(|&g| -g).collect();
        }
        let (x_next, f_next) =
            armijo_backtrack((&x, fx, &grad, &dir), None, cfg.fnscale, func, &mut counts)?;
        if [
            (fx - f_next).abs() <= cfg.reltol * (fx.abs() + cfg.reltol),
            g_sq.sqrt() <= cfg.reltol.sqrt(),
        ]
        .into_iter()
        .all(|b| b)
        {
            x = x_next;
            fx = f_next;
            converged = true;
            break;
        }
        let grad_next = eval_grad_or_fd(&x_next, cfg, None, func, grad_fn, &mut counts)?;
        let pr_num: f64 = grad_next
            .iter()
            .zip(grad.iter())
            .map(|(&gn, &gc)| gn * (gn - gc))
            .sum();
        let beta = if iter.saturating_add(1).checked_rem(n.max(1)) == Some(0) {
            0.0
        } else {
            (pr_num / g_sq.max(1e-30)).max(0.0)
        };
        dir = grad_next
            .iter()
            .zip(dir.iter())
            .map(|(&gn, &d)| beta.mul_add(d, -gn))
            .collect();
        x = x_next;
        fx = f_next;
        grad = grad_next;
    }
    Ok(OptimResult {
        par: x,
        value: fx * cfg.fnscale,
        fn_counts: counts.fn_counts,
        gr_counts: Some(counts.gr_counts),
        convergence: i32::from(!converged),
        message: if converged {
            "CONVERGED".to_owned()
        } else {
            "MAXIT_REACHED".to_owned()
        },
        hessian: None,
    })
}

/// Computes the masked two-loop `L-BFGS-B` quasi-Newton search direction.
///
/// # Arguments
/// * `x` - Current feasible iterate.
/// * `grad` - Current scaled gradient.
/// * `lower` - Lower box bounds.
/// * `upper` - Upper box bounds.
/// * `history` - Stored `(s_k, y_k, rho_k)` curvature pairs.
///
/// # Returns
/// Descent direction vector masking active bound coordinates.
#[must_use]
fn lbfgsb_search_direction(
    x: &[f64],
    grad: &[f64],
    lower: &[f64],
    upper: &[f64],
    history: &[(Vec<f64>, Vec<f64>, f64)],
) -> Vec<f64> {
    let active_mask: Vec<bool> = x
        .iter()
        .zip(grad.iter())
        .enumerate()
        .map(|(i, (&xi, &gi))| {
            let lo = lower.get(i).copied().unwrap_or(f64::NEG_INFINITY);
            let hi = upper.get(i).copied().unwrap_or(f64::INFINITY);
            let stuck_lo = [(xi - lo).abs() <= 1e-14, gi >= 0.0].into_iter().all(|b| b);
            let stuck_hi = [(hi - xi).abs() <= 1e-14, gi <= 0.0].into_iter().all(|b| b);
            [stuck_lo, stuck_hi].into_iter().any(|b| b)
        })
        .collect();

    let mut q_vec: Vec<f64> = grad
        .iter()
        .zip(active_mask.iter())
        .map(|(&g, &act)| if act { 0.0 } else { g })
        .collect();
    let q_norm = q_vec.iter().map(|&q| q * q).sum::<f64>().sqrt();
    let mut alphas = vec![0.0_f64; history.len()];
    for (idx, (s_h, y_h, rho)) in history.iter().enumerate().rev() {
        let sq: f64 = s_h
            .iter()
            .zip(q_vec.iter())
            .zip(active_mask.iter())
            .map(|((&s, &qv), &act)| if act { 0.0 } else { s * qv })
            .sum();
        let a_i = rho * sq;
        set_at(&mut alphas, idx, a_i);
        for ((qv, &yv), &act) in q_vec.iter_mut().zip(y_h.iter()).zip(active_mask.iter()) {
            if !act {
                *qv = a_i.mul_add(-yv, *qv);
            }
        }
    }
    let gamma_scale = history.last().map_or_else(
        || 1.0 / q_norm.max(1.0),
        |(s_last, y_last, _)| {
            let sy: f64 = s_last.iter().zip(y_last.iter()).map(|(&s, &y)| s * y).sum();
            let yy: f64 = y_last.iter().map(|&y| y * y).sum();
            (sy / yy.max(1e-30)).max(1e-6)
        },
    );
    for qv in &mut q_vec {
        *qv *= gamma_scale;
    }
    for (idx, (s_h, y_h, rho)) in history.iter().enumerate() {
        let yq: f64 = y_h
            .iter()
            .zip(q_vec.iter())
            .zip(active_mask.iter())
            .map(|((&y, &qv), &act)| if act { 0.0 } else { y * qv })
            .sum();
        let beta = rho * yq;
        let a_i = alphas.get(idx).copied().unwrap_or(0.0);
        for ((qv, &sv), &act) in q_vec.iter_mut().zip(s_h.iter()).zip(active_mask.iter()) {
            if !act {
                *qv = (a_i - beta).mul_add(sv, *qv);
            }
        }
    }
    q_vec
        .into_iter()
        .zip(active_mask.iter())
        .map(|(qv, &act)| if act { 0.0 } else { -qv })
        .collect()
}

/// Expands and validates per-coordinate `(lower, upper)` box bounds of length `n`.
///
/// # Arguments
/// * `n` - Parameter dimension.
/// * `cfg` - [`OptimConfig`] carrying `lower` and `upper` bound vectors.
///
/// # Returns
/// `(lower, upper)` validated bound vectors of length `n`.
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] if any bound is `NaN` or `lower[i] > upper[i]`.
fn expand_box_bounds(n: usize, cfg: &OptimConfig) -> RookResult<(Vec<f64>, Vec<f64>)> {
    let lower: Vec<f64> = (0..n)
        .map(|i| {
            cfg.lower
                .get(i)
                .or_else(|| cfg.lower.first())
                .copied()
                .unwrap_or(f64::NEG_INFINITY)
        })
        .collect();
    let upper: Vec<f64> = (0..n)
        .map(|i| {
            cfg.upper
                .get(i)
                .or_else(|| cfg.upper.first())
                .copied()
                .unwrap_or(f64::INFINITY)
        })
        .collect();
    for (&lo, &hi) in lower.iter().zip(upper.iter()) {
        if [lo.is_nan(), hi.is_nan(), lo > hi].into_iter().any(|b| b) {
            return Err(RookError::DistributionDomainError {
                distribution: "optim",
                detail: "'lower' cannot exceed 'upper' in L-BFGS-B".to_owned(),
            });
        }
    }
    Ok((lower, upper))
}

/// Computes the infinity norm `||P(x - g) - x||_inf` of the box-projected gradient.
///
/// # Arguments
/// * `x` - Current feasible iterate.
/// * `grad` - Current scaled gradient.
/// * `lower` - Lower box bounds.
/// * `upper` - Upper box bounds.
///
/// # Returns
/// Non-negative projected-gradient infinity norm.
#[must_use]
fn projected_grad_inf_norm(x: &[f64], grad: &[f64], lower: &[f64], upper: &[f64]) -> f64 {
    x.iter()
        .zip(grad.iter())
        .enumerate()
        .fold(0.0_f64, |acc, (i, (&xi, &gi))| {
            let lo = lower.get(i).copied().unwrap_or(f64::NEG_INFINITY);
            let hi = upper.get(i).copied().unwrap_or(f64::INFINITY);
            acc.max(((xi - gi).clamp(lo, hi) - xi).abs())
        })
}

/// Appends a curvature pair `(s_vec, y_vec, 1 / (s^T y))` to bounded 5-slot `L-BFGS-B` history.
///
/// # Arguments
/// * `history` - Mutable bounded curvature buffer.
/// * `s_vec` - Accepted step vector.
/// * `y_vec` - Gradient difference vector.
fn push_lbfgsb_curvature(
    history: &mut Vec<(Vec<f64>, Vec<f64>, f64)>,
    s_vec: Vec<f64>,
    y_vec: Vec<f64>,
) {
    let sty: f64 = s_vec.iter().zip(y_vec.iter()).map(|(&s, &y)| s * y).sum();
    if sty > 1e-14 {
        if history.len() >= 5 {
            let _ = history.remove(0);
        }
        history.push((s_vec, y_vec, 1.0 / sty));
    }
}

/// Box-constrained two-loop `L-BFGS-B` optimizer (`lower <= x <= upper`).
///
/// # Arguments
/// * `init_par` - Initial parameter vector.
/// * `func` - Mutable objective callback.
/// * `grad_fn` - Optional gradient callback.
/// * `cfg` - [`OptimConfig`] (`lower`, `upper`, `maxit`, `reltol`).
///
/// # Returns
/// [`OptimResult`].
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] if `lower > upper`, and propagates callback errors.
fn optim_lbfgsb(
    init_par: &[f64],
    func: MultivariateObj<'_>,
    grad_fn: &mut Option<MultivariateGrad<'_>>,
    cfg: &OptimConfig,
) -> RookResult<OptimResult> {
    let n = init_par.len();
    let (lower, upper) = expand_box_bounds(n, cfg)?;
    let bnds = Some((lower.as_slice(), upper.as_slice()));
    let mut x: Vec<f64> = init_par
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let lo = lower.get(i).copied().unwrap_or(f64::NEG_INFINITY);
            v.clamp(lo, upper.get(i).copied().unwrap_or(f64::INFINITY))
        })
        .collect();
    let mut counts = EvalCounters {
        fn_counts: 1,
        gr_counts: 0,
    };
    let mut fx = func(&x)? / cfg.fnscale;
    let mut grad = eval_grad_or_fd(&x, cfg, bnds, func, grad_fn, &mut counts)?;
    let mut history: Vec<(Vec<f64>, Vec<f64>, f64)> = Vec::with_capacity(5);
    let mut converged = false;

    for _ in 0..cfg.maxit {
        let pg_inf = projected_grad_inf_norm(&x, &grad, &lower, &upper);
        if [fx <= cfg.abstol, pg_inf <= cfg.reltol.max(1e-10)].contains(&true) {
            converged = true;
            break;
        }
        let dir = lbfgsb_search_direction(&x, &grad, &lower, &upper, &history);
        let (x_next, f_next) =
            armijo_backtrack((&x, fx, &grad, &dir), bnds, cfg.fnscale, func, &mut counts)?;
        let s_vec: Vec<f64> = x_next.iter().zip(&x).map(|(&xn, &xc)| xn - xc).collect();
        let s_norm = s_vec.iter().map(|&s| s * s).sum::<f64>().sqrt();
        let small_f_and_pg = ![
            (fx - f_next).abs() <= cfg.reltol * (fx.abs() + cfg.reltol),
            pg_inf <= cfg.reltol.sqrt(),
        ]
        .contains(&false);
        if [small_f_and_pg, s_norm <= 1e-14].contains(&true) {
            x = x_next;
            fx = f_next;
            converged = true;
            break;
        }
        let grad_next = eval_grad_or_fd(&x_next, cfg, bnds, func, grad_fn, &mut counts)?;
        let y_vec: Vec<f64> = grad_next
            .iter()
            .zip(&grad)
            .map(|(&gn, &gc)| gn - gc)
            .collect();
        push_lbfgsb_curvature(&mut history, s_vec, y_vec);
        x = x_next;
        fx = f_next;
        grad = grad_next;
    }
    Ok(OptimResult {
        par: x,
        value: fx * cfg.fnscale,
        fn_counts: counts.fn_counts,
        gr_counts: Some(counts.gr_counts),
        convergence: i32::from(!converged),
        message: if converged {
            "CONVERGED: REL_REDUCTION_OF_F <= FACTR*EPSMCH".to_owned()
        } else {
            "ERROR: TOTAL NO. of ITERATIONS REACHED LIMIT".to_owned()
        },
        hessian: None,
    })
}

/// Belisle (1992) Simulated Annealing (`SANN`) optimizer with logarithmic cooling schedule.
///
/// # Arguments
/// * `init_par` - Initial parameter vector.
/// * `func` - Mutable objective callback.
/// * `cfg` - [`OptimConfig`] (`temp`, `tmax`, `maxit`).
/// * `rng_opt` - Optional external [`SessionRng`].
///
/// # Returns
/// [`OptimResult`].
///
/// # Errors
/// Propagates objective callback errors.
fn optim_sann(
    init_par: &[f64],
    func: MultivariateObj<'_>,
    cfg: &OptimConfig,
    rng_opt: Option<&mut SessionRng>,
) -> RookResult<OptimResult> {
    let mut local_rng = SessionRng::new_with_seed(12345);
    let rng = rng_opt.unwrap_or(&mut local_rng);
    let mut cur_x = init_par.to_vec();
    let mut cur_f = func(&cur_x)? / cfg.fnscale;
    let mut best_x = cur_x.clone();
    let mut best_f = cur_f;
    let mut fn_counts = 1_usize;
    let tmax = cfg.tmax.max(1);
    let temp0 = cfg.temp.max(1e-6);

    for step in 0..cfg.maxit {
        let plateau = step.checked_div(tmax).unwrap_or(0).saturating_mul(tmax);
        let t_cur = temp0 / (usize_to_f64(plateau) + core::f64::consts::E).ln();
        let scale = t_cur.sqrt().max(1e-3);
        let cand: Vec<f64> = cur_x
            .iter()
            .map(|&xi| scale.mul_add(rng.next_standard_normal(), xi))
            .collect();
        fn_counts = fn_counts.saturating_add(1);
        let f_cand = func(&cand)? / cfg.fnscale;
        let diff = f_cand - cur_f;
        let accept = if diff <= 0.0 {
            true
        } else {
            rng.next_unit_open_f64() < (-diff / t_cur).exp()
        };
        if accept {
            cur_x = cand;
            cur_f = f_cand;
            if cur_f < best_f {
                best_x.clone_from(&cur_x);
                best_f = cur_f;
            }
        }
    }
    Ok(OptimResult {
        par: best_x,
        value: best_f * cfg.fnscale,
        fn_counts,
        gr_counts: None,
        convergence: 0,
        message: "SANN completed".to_owned(),
        hessian: None,
    })
}

/// Unconstrained quasi-Newton minimizer `nlm(f, p, hessian, gradtol, steptol, iterlim)`.
///
/// # Arguments
/// * `func` - Objective callback.
/// * `start` - Initial parameter estimate `p`.
/// * `gradtol` - Gradient norm tolerance (`default: 1e-6`).
/// * `steptol` - Step tolerance (`default: 1e-6`).
/// * `iterlim` - Iteration limit (`default: 100`).
/// * `compute_hessian` - Whether to compute `$hessian` at `$estimate`.
///
/// # Returns
/// [`NlmResult`].
///
/// # Errors
/// Propagates domain or callback errors.
pub fn nlm_unconstrained(
    func: MultivariateObj<'_>,
    start: &[f64],
    gradtol: f64,
    steptol: f64,
    iterlim: usize,
    compute_hessian: bool,
) -> RookResult<NlmResult> {
    let cfg = OptimConfig {
        method: OptimMethod::Bfgs,
        maxit: iterlim,
        reltol: gradtol.min(steptol).max(1e-12),
        ndeps: 1e-4,
        compute_hessian,
        ..OptimConfig::default()
    };
    let opt = optim_multivariate(start, func, None, &cfg, None)?;
    let mut counts = EvalCounters {
        fn_counts: 0,
        gr_counts: 0,
    };
    let mut no_g: Option<MultivariateGrad<'_>> = None;
    let final_grad = eval_grad_or_fd(&opt.par, &cfg, None, func, &mut no_g, &mut counts)?;
    let g_max = final_grad.iter().fold(0.0_f64, |a, &g| a.max(g.abs()));
    let code = if opt.convergence != 0 {
        4
    } else if g_max <= gradtol {
        1
    } else {
        2
    };
    Ok(NlmResult {
        minimum: opt.value,
        estimate: opt.par,
        gradient: final_grad,
        hessian: opt.hessian,
        code,
        iterations: opt.gr_counts.unwrap_or(1).saturating_sub(1),
    })
}
