// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R callback bridges, `uniroot`, `integrate`, `optimize`, `optim`, `nlm`, and `nlminb`.

use crate::stats_builtins::{
    arg_opt, opt_bool_arg, opt_dbl_arg, opt_str_arg_or, req_arg, req_dbl_arg,
};
use core::fmt::Write as _;
use rook_core::{RDouble, RInteger};
use rook_error::RookResult;
use rook_eval_core::arrays::dense_to_rval;
use rook_eval_core::coerce::to_dbl_vec;
use rook_eval_core::value::{
    AtomicStorage, EvalFlow, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err,
};
use rook_eval_core::vm::Vm;
use rook_rt_stats::{
    ExtendInt, OptimConfig, OptimMethod, OptimResult, integrate_gk15, nlm_unconstrained,
    nlminb_box, optim_multivariate, optimize_1d_brent, uniroot_brent,
};
use std::rc::Rc;

/// Borrowed R callable and extra `...` invocation context for numerical solvers.
struct RCallbackCtx<'a> {
    /// Resolved R function or builtin callable.
    fun: &'a RVal,
    /// Forwarded `...` `(optional_tag, RVal)` arguments.
    extra: &'a [(Option<String>, RVal)],
    /// Caller lexical environment id.
    env_id: u32,
    /// Expected gradient vector dimension (ignored for scalar objectives).
    dim: usize,
}

/// Extracts an optional scalar `f64` argument, returning `default` when omitted.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `tag` - Parameter name.
/// * `default` - Default scalar `f64`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Scalar `f64`.
///
/// # Errors
/// Propagates numeric coercion errors.
fn opt_scalar_f64(
    args: &[(Option<String>, RVal)],
    tag: &str,
    default: f64,
    warns: &mut Vec<&'static str>,
) -> RookResult<f64> {
    Ok(opt_dbl_arg(args, tag, usize::MAX, default, warns)?
        .first()
        .copied()
        .map_or(default, RDouble::to_f64))
}

/// Collects forwarded `...` arguments excluding `reserved` named parameters and unnamed `< pos_start`.
///
/// # Arguments
/// * `args` - Full argument slice.
/// * `pos_start` - Minimum index for unnamed positional `...` arguments.
/// * `reserved` - Formal parameter names belonging to the solver itself.
///
/// # Returns
/// Forwarded `(optional_tag, RVal)` vector.
#[must_use]
fn collect_dots_args(
    args: &[(Option<String>, RVal)],
    pos_start: usize,
    reserved: &[&str],
) -> Vec<(Option<String>, RVal)> {
    args.iter()
        .enumerate()
        .filter(|(idx, (tag, _))| {
            tag.as_deref()
                .map_or(*idx >= pos_start, |t| !reserved.contains(&t))
        })
        .map(|(_, pair)| pair.clone())
        .collect()
}

/// Evaluates an R callable `f(x_rval, extra...)` and extracts a finite/non-`NA` scalar `f64`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `ctx` - [`RCallbackCtx`] carrying callable, `...` arguments, and `env_id`.
/// * `x_rval` - Primary argument [`RVal`].
/// * `pending_flow` - Slot capturing non-error control transfers.
///
/// # Returns
/// Scalar `f64` objective result.
///
/// # Errors
/// Propagates runtime errors or non-scalar objective return values.
fn invoke_scalar_r_obj(
    vm: &mut Vm,
    ctx: &RCallbackCtx<'_>,
    x_rval: RVal,
    pending_flow: &mut Option<EvalFlow>,
) -> RookResult<f64> {
    let mut call_args = Vec::with_capacity(ctx.extra.len().saturating_add(1));
    call_args.push((None, x_rval));
    call_args.extend(ctx.extra.iter().cloned());
    let out = match vm.invoke_evaluated_callable(ctx.fun.clone(), call_args, ctx.env_id) {
        Ok(o) => o.value,
        Err(EvalFlow::Error(err)) => return Err(err),
        Err(flow) => {
            *pending_flow = Some(flow);
            return Err(rt_err("non-local control transfer inside callback"));
        }
    };
    let dbls = to_dbl_vec(&out, &mut Vec::new())?;
    let [only] = dbls.as_slice() else {
        return Err(rt_err(
            "objective function must return a scalar numeric value",
        ));
    };
    if only.is_na_real() {
        return Err(rt_err("NA/NaN replaced by maximum positive value"));
    }
    Ok(only.to_f64())
}

/// Evaluates an R gradient callable `gr(par_rval, extra...)` into `Vec<f64>` of length `ctx.dim`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `ctx` - [`RCallbackCtx`] carrying gradient callable, `...` arguments, `env_id`, and `dim`.
/// * `par_rval` - Parameter vector [`RVal`].
/// * `pending_flow` - Slot capturing non-error control transfers.
///
/// # Returns
/// Gradient `Vec<f64>`.
///
/// # Errors
/// Propagates callback errors or gradient length mismatches.
fn invoke_vec_r_grad(
    vm: &mut Vm,
    ctx: &RCallbackCtx<'_>,
    par_rval: RVal,
    pending_flow: &mut Option<EvalFlow>,
) -> RookResult<Vec<f64>> {
    let mut call_args = Vec::with_capacity(ctx.extra.len().saturating_add(1));
    call_args.push((None, par_rval));
    call_args.extend(ctx.extra.iter().cloned());
    let out = match vm.invoke_evaluated_callable(ctx.fun.clone(), call_args, ctx.env_id) {
        Ok(o) => o.value,
        Err(EvalFlow::Error(err)) => return Err(err),
        Err(flow) => {
            *pending_flow = Some(flow);
            return Err(rt_err("non-local control transfer inside gradient"));
        }
    };
    let dbls = to_dbl_vec(&out, &mut Vec::new())?;
    if dbls.len() != ctx.dim {
        return Err(rt_err(format!(
            "gradient in optim evaluated to length {}; expected {}",
            dbls.len(),
            ctx.dim
        )));
    }
    Ok(dbls.into_iter().map(RDouble::to_f64).collect())
}

/// Extracts a named scalar `f64` option from an R `control = list(...)` [`RVal`].
///
/// # Arguments
/// * `ctrl` - Optional `control` [`RVal`].
/// * `key` - Control field name.
///
/// # Returns
/// `Some(f64)` when `key` is present and finite.
#[must_use]
fn control_f64(ctrl: Option<&RVal>, key: &str) -> Option<f64> {
    let RVal::List(lb) = ctrl? else {
        return None;
    };
    let elem = lb
        .attrs
        .names
        .as_ref()?
        .iter()
        .zip(lb.elems.iter())
        .find_map(|(n, el)| (n.as_deref() == Some(key)).then_some(el))?;
    let d0 = to_dbl_vec(elem, &mut Vec::new()).ok()?.first().copied()?;
    (!d0.is_na_or_nan()).then(|| d0.to_f64())
}

/// Extracts `(lower, upper)` scalar `f64` endpoints from `interval` or explicit `lower` / `upper`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `interval_pos` - Positional index of `interval`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `(lower, upper)` pair.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if neither `interval` nor `(lower, upper)` are valid.
fn extract_interval_bounds(
    args: &[(Option<String>, RVal)],
    interval_pos: usize,
    warns: &mut Vec<&'static str>,
) -> RookResult<(f64, f64)> {
    let lo_exp =
        arg_opt(args, "lower", usize::MAX).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let hi_exp =
        arg_opt(args, "upper", usize::MAX).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    if let (Some(lv), Some(hv)) = (lo_exp, hi_exp) {
        let lo = to_dbl_vec(lv, warns)?
            .first()
            .copied()
            .unwrap_or(RDouble::NAN)
            .to_f64();
        let hi = to_dbl_vec(hv, warns)?
            .first()
            .copied()
            .unwrap_or(RDouble::NAN)
            .to_f64();
        return Ok((lo, hi));
    }
    let dbls = to_dbl_vec(req_arg(args, "interval", interval_pos)?, warns)?;
    if dbls.len() < 2 {
        return Err(rt_err("'interval' must be a vector of length 2"));
    }
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for d in dbls {
        if d.is_na_or_nan() {
            return Err(rt_err("'interval' contains missing values"));
        }
        lo = lo.min(d.to_f64());
        hi = hi.max(d.to_f64());
    }
    Ok((lo, hi))
}

/// Evaluates `uniroot(f, interval, ..., lower, upper, extendInt, tol, maxiter)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Named `uniroot` result list [`EvalOutput`].
///
/// # Errors
/// Propagates bracket, convergence, or callback errors.
fn eval_uniroot_call(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let fun = vm.resolve_fun_arg(req_arg(args, "f", 0)?.clone(), env_id)?;
    let (lo, hi) = extract_interval_bounds(args, 1, warns)?;
    let tol = opt_scalar_f64(args, "tol", 1.220_703_125e-4, warns)?;
    let maxiter = format!("{:.0}", opt_scalar_f64(args, "maxiter", 1000.0, warns)?)
        .parse::<u32>()
        .unwrap_or(1000);
    let ext = ExtendInt::from_r_str(&opt_str_arg_or(args, "extendInt", usize::MAX, "no")?)?;
    let extra = collect_dots_args(
        args,
        2,
        &[
            "f",
            "interval",
            "lower",
            "upper",
            "f.lower",
            "f.upper",
            "extendInt",
            "check.conv",
            "tol",
            "maxiter",
            "trace",
        ],
    );
    let ctx = RCallbackCtx {
        fun: &fun,
        extra: &extra,
        env_id,
        dim: 1,
    };
    let mut pending: Option<EvalFlow> = None;
    let res = uniroot_brent(
        &mut |x| {
            invoke_scalar_r_obj(
                vm,
                &ctx,
                RVal::scalar_dbl(RDouble::from_f64(x)),
                &mut pending,
            )
        },
        lo,
        hi,
        tol,
        maxiter,
        ext,
    );
    if let Some(flow) = pending {
        return Err(flow);
    }
    let u = res?;
    let names = ["root", "f.root", "iter", "init.it", "estim.prec"]
        .into_iter()
        .map(|s| Some(s.to_owned()))
        .collect();
    let it_i = RInteger::from_raw_abi(i32::try_from(u.iter).unwrap_or(i32::MAX));
    let elems = vec![
        RVal::scalar_dbl(RDouble::from_f64(u.root)),
        RVal::scalar_dbl(RDouble::from_f64(u.f_root)),
        RVal::scalar_int(it_i),
        RVal::scalar_int(RInteger::NA),
        RVal::scalar_dbl(RDouble::from_f64(u.estim_prec)),
    ];
    Ok(EvalOutput::vis(RVal::list_with_names(elems, Some(names))))
}

/// Evaluates `integrate(f, lower, upper, ..., subdivisions = 100L, rel.tol, abs.tol)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// S3 `"integrate"` list [`EvalOutput`].
///
/// # Errors
/// Propagates quadrature or callback errors.
fn eval_integrate_call(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let fun = vm.resolve_fun_arg(req_arg(args, "f", 0)?.clone(), env_id)?;
    let lo = req_dbl_arg(args, "lower", 1, warns)?
        .first()
        .copied()
        .unwrap_or(RDouble::NAN)
        .to_f64();
    let hi = req_dbl_arg(args, "upper", 2, warns)?
        .first()
        .copied()
        .unwrap_or(RDouble::NAN)
        .to_f64();
    let subdiv = format!("{:.0}", opt_scalar_f64(args, "subdivisions", 100.0, warns)?)
        .parse::<usize>()
        .unwrap_or(100);
    let rel_tol = opt_scalar_f64(args, "rel.tol", 1.220_703_125e-4, warns)?;
    let abs_tol = opt_scalar_f64(args, "abs.tol", rel_tol, warns)?;
    let extra = collect_dots_args(
        args,
        3,
        &[
            "f",
            "lower",
            "upper",
            "subdivisions",
            "rel.tol",
            "abs.tol",
            "stop.on.error",
            "keep.xy",
            "aux",
        ],
    );
    let ctx = RCallbackCtx {
        fun: &fun,
        extra: &extra,
        env_id,
        dim: 1,
    };
    let mut pending: Option<EvalFlow> = None;
    let res = integrate_gk15(
        &mut |x| {
            invoke_scalar_r_obj(
                vm,
                &ctx,
                RVal::scalar_dbl(RDouble::from_f64(x)),
                &mut pending,
            )
        },
        lo,
        hi,
        subdiv,
        rel_tol,
        abs_tol,
    );
    if let Some(flow) = pending {
        return Err(flow);
    }
    let q = res?;
    let names = ["value", "abs.error", "subdivisions", "message", "call"]
        .into_iter()
        .map(|s| Some(s.to_owned()))
        .collect();
    let sub_i = RInteger::from_raw_abi(i32::try_from(q.subdivisions).unwrap_or(i32::MAX));
    Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
        elems: vec![
            RVal::scalar_dbl(RDouble::from_f64(q.value)),
            RVal::scalar_dbl(RDouble::from_f64(q.abs_error)),
            RVal::scalar_int(sub_i),
            RVal::scalar_str("OK"),
            RVal::Null,
        ],
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(names),
            class: Some(vec!["integrate".to_owned()]),
            ..RAttrs::default()
        },
    }))))
}

/// Evaluates `uniroot`, `integrate`, and `print.integrate`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates convergence, domain, or callback errors.
pub fn eval_integrate_or_root_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    match name {
        "uniroot" => eval_uniroot_call(vm, args, env_id, warns),
        "integrate" => eval_integrate_call(vm, args, env_id, warns),
        _ => {
            let obj = args.first().map_or(RVal::Null, |(_, v)| v.clone());
            if let RVal::List(lb) = &obj
                && let (Some(v), Some(e)) = (lb.elems.first(), lb.elems.get(1))
            {
                let vf = to_dbl_vec(v, warns)
                    .ok()
                    .and_then(|d| d.first().copied())
                    .map_or(0.0, RDouble::to_f64);
                let ef = to_dbl_vec(e, warns)
                    .ok()
                    .and_then(|d| d.first().copied())
                    .map_or(0.0, RDouble::to_f64);
                let _ = writeln!(vm.stdout, "{vf} with absolute error < {ef:.2e}");
            }
            Ok(EvalOutput::invis(obj))
        }
    }
}

/// Evaluates `optimize` / `optimise`, `optim`, `nlminb`, and `nlm`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Optimizer builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Named optimizer result list [`EvalOutput`].
///
/// # Errors
/// Propagates objective/gradient callback or domain errors.
pub fn eval_optim_family_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    match name {
        "optimize" | "optimise" => eval_optimize_1d_call(vm, args, env_id, warns),
        "optim" => eval_optim_multivariate_call(vm, args, env_id, warns),
        "nlminb" => eval_nlminb_call(vm, args, env_id, warns),
        _ => eval_nlm_call(vm, args, env_id, warns),
    }
}

/// Evaluates 1-D Brent `optimize` / `optimise`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Named `list(minimum|maximum, objective)` [`EvalOutput`].
///
/// # Errors
/// Propagates interval or callback errors.
fn eval_optimize_1d_call(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let fun = vm.resolve_fun_arg(req_arg(args, "f", 0)?.clone(), env_id)?;
    let (lo, hi) = extract_interval_bounds(args, 1, warns)?;
    let maximum = opt_bool_arg(vm, args, "maximum", usize::MAX, false)?;
    let tol = opt_scalar_f64(args, "tol", 1.220_703_125e-4, warns)?;
    let extra = collect_dots_args(
        args,
        2,
        &["f", "interval", "lower", "upper", "maximum", "tol"],
    );
    let ctx = RCallbackCtx {
        fun: &fun,
        extra: &extra,
        env_id,
        dim: 1,
    };
    let mut pending: Option<EvalFlow> = None;
    let res = optimize_1d_brent(
        &mut |x| {
            invoke_scalar_r_obj(
                vm,
                &ctx,
                RVal::scalar_dbl(RDouble::from_f64(x)),
                &mut pending,
            )
        },
        lo,
        hi,
        maximum,
        tol,
    );
    if let Some(flow) = pending {
        return Err(flow);
    }
    let opt = res?;
    let loc_key = if maximum { "maximum" } else { "minimum" };
    Ok(EvalOutput::vis(RVal::list_with_names(
        vec![
            RVal::scalar_dbl(RDouble::from_f64(opt.location)),
            RVal::scalar_dbl(RDouble::from_f64(opt.objective)),
        ],
        Some(vec![Some(loc_key.to_owned()), Some("objective".to_owned())]),
    )))
}

/// Parses an [`OptimConfig`] from `optim` arguments.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Parsed [`OptimConfig`].
///
/// # Errors
/// Propagates unknown `method`, bound coercion, or boolean flag errors.
fn parse_optim_config(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult<OptimConfig> {
    let method =
        OptimMethod::from_r_str(&opt_str_arg_or(args, "method", usize::MAX, "Nelder-Mead")?)?;
    let lower: Vec<f64> = opt_dbl_arg(args, "lower", usize::MAX, f64::NEG_INFINITY, warns)?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    let upper: Vec<f64> = opt_dbl_arg(args, "upper", usize::MAX, f64::INFINITY, warns)?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    let ctrl = arg_opt(args, "control", usize::MAX);
    let compute_hessian = opt_bool_arg(vm, args, "hessian", usize::MAX, false)?;
    let def_maxit = match method {
        OptimMethod::NelderMead => 500.0,
        OptimMethod::Sann => 10_000.0,
        OptimMethod::Bfgs | OptimMethod::Cg | OptimMethod::LBfgsB => 100.0,
    };
    Ok(OptimConfig {
        method,
        maxit: format!("{:.0}", control_f64(ctrl, "maxit").unwrap_or(def_maxit))
            .parse::<usize>()
            .unwrap_or(100),
        reltol: control_f64(ctrl, "reltol").unwrap_or(1e-8),
        abstol: control_f64(ctrl, "abstol").unwrap_or(f64::NEG_INFINITY),
        fnscale: control_f64(ctrl, "fnscale").unwrap_or(1.0),
        ndeps: control_f64(ctrl, "ndeps").unwrap_or(1e-3),
        lower,
        upper,
        temp: control_f64(ctrl, "temp").unwrap_or(10.0),
        tmax: format!("{:.0}", control_f64(ctrl, "tmax").unwrap_or(10.0))
            .parse::<usize>()
            .unwrap_or(10),
        compute_hessian,
    })
}

/// Formats an [`OptimResult`] into R's named `optim` output list.
///
/// # Arguments
/// * `opt` - Converged or terminated [`OptimResult`].
/// * `par_names` - Optional parameter names copied from `par`.
///
/// # Returns
/// Named `optim` `list` [`RVal`].
#[must_use]
fn format_optim_output(opt: OptimResult, par_names: Option<Vec<Option<String>>>) -> RVal {
    let par_val = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(opt.par.into_iter().map(RDouble::from_f64).collect()),
        RAttrs {
            names: par_names.clone(),
            ..RAttrs::default()
        },
    )));
    let fn_c = RInteger::from_raw_abi(i32::try_from(opt.fn_counts).unwrap_or(i32::MAX));
    let gr_c = opt.gr_counts.map_or(RInteger::NA, |g| {
        RInteger::from_raw_abi(i32::try_from(g).unwrap_or(i32::MAX))
    });
    let counts_val = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(vec![fn_c, gr_c]),
        RAttrs {
            names: Some(vec![
                Some("function".to_owned()),
                Some("gradient".to_owned()),
            ]),
            ..RAttrs::default()
        },
    )));
    let mut elems = vec![
        par_val,
        RVal::scalar_dbl(RDouble::from_f64(opt.value)),
        counts_val,
        RVal::scalar_int(RInteger::from_raw_abi(opt.convergence)),
        RVal::scalar_str(opt.message),
    ];
    let mut names: Vec<Option<String>> = ["par", "value", "counts", "convergence", "message"]
        .into_iter()
        .map(|s| Some(s.to_owned()))
        .collect();
    if let Some(hess) = opt.hessian {
        elems.push(dense_to_rval(
            &hess,
            par_names.map(|n| vec![Some(n.clone()), Some(n)]),
        ));
        names.push(Some("hessian".to_owned()));
    }
    RVal::list_with_names(elems, Some(names))
}

/// Evaluates `optim(par, fn, gr = NULL, ..., method, lower, upper, control, hessian)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Named `optim` list [`EvalOutput`].
///
/// # Errors
/// Propagates method, bound, or callback errors.
fn eval_optim_multivariate_call(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let par_raw = req_arg(args, "par", 0)?;
    let par_names = par_raw.attrs().and_then(|a| a.names.clone());
    let init_par: Vec<f64> = to_dbl_vec(par_raw, warns)?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    let fun = vm.resolve_fun_arg(req_arg(args, "fn", 1)?.clone(), env_id)?;
    let gr_opt =
        match arg_opt(args, "gr", 2).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) {
            Some(gv) => Some(vm.resolve_fun_arg(gv.clone(), env_id)?),
            None => None,
        };
    let cfg = parse_optim_config(vm, args, warns)?;
    let extra = collect_dots_args(
        args,
        3,
        &[
            "par", "fn", "gr", "method", "lower", "upper", "control", "hessian",
        ],
    );

    if cfg.method == OptimMethod::Sann {
        vm.sync_rng_from_global_seed()?;
    }
    let mut sann_rng = vm.rng.clone();
    let dim = init_par.len();
    let make_par = |xs: &[f64]| -> RVal {
        let storage = AtomicStorage::Double(xs.iter().copied().map(RDouble::from_f64).collect());
        RVal::Atomic(Rc::new(VecBox::new(
            storage,
            RAttrs {
                names: par_names.clone(),
                ..RAttrs::default()
            },
        )))
    };
    let obj_ctx = RCallbackCtx {
        fun: &fun,
        extra: &extra,
        env_id,
        dim,
    };
    let (mut pending_fn, mut pending_gr) = (None, None);
    let vm_ptr = core::ptr::from_mut::<Vm>(vm);
    let mut obj_cb = |xs: &[f64]| -> RookResult<f64> {
        // SAFETY: `obj_cb` and `grad_cb` are invoked sequentially, never concurrently.
        invoke_scalar_r_obj(
            unsafe { &mut *vm_ptr },
            &obj_ctx,
            make_par(xs),
            &mut pending_fn,
        )
    };
    let sann_opt = (cfg.method == OptimMethod::Sann).then_some(&mut sann_rng);
    let res = if let Some(gfun) = gr_opt {
        let gr_ctx = RCallbackCtx {
            fun: &gfun,
            extra: &extra,
            env_id,
            dim,
        };
        let mut grad_cb = |xs: &[f64]| -> RookResult<Vec<f64>> {
            // SAFETY: Sequential callback invocation inside `optim_multivariate`; no aliasing `&mut Vm` exists.
            invoke_vec_r_grad(
                unsafe { &mut *vm_ptr },
                &gr_ctx,
                make_par(xs),
                &mut pending_gr,
            )
        };
        optim_multivariate(&init_par, &mut obj_cb, Some(&mut grad_cb), &cfg, sann_opt)
    } else {
        optim_multivariate(&init_par, &mut obj_cb, None, &cfg, sann_opt)
    };
    if let Some(flow) = pending_fn.or(pending_gr) {
        return Err(flow);
    }
    let opt = res?;
    if cfg.method == OptimMethod::Sann {
        vm.rng = sann_rng;
        vm.publish_rng_to_global_seed();
    }
    Ok(EvalOutput::vis(format_optim_output(opt, par_names)))
}

/// Evaluates `nlminb(start, objective, gradient = NULL, ..., control = list(), lower, upper)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Named `nlminb` result list [`EvalOutput`].
///
/// # Errors
/// Propagates bound or callback errors.
fn eval_nlminb_call(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let start_raw = req_arg(args, "start", 0)?;
    let par_names = start_raw.attrs().and_then(|a| a.names.clone());
    let start: Vec<f64> = to_dbl_vec(start_raw, warns)?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    let fun = vm.resolve_fun_arg(req_arg(args, "objective", 1)?.clone(), env_id)?;
    let gr_opt = match arg_opt(args, "gradient", 2)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        Some(gv) => Some(vm.resolve_fun_arg(gv.clone(), env_id)?),
        None => None,
    };
    let lower: Vec<f64> = opt_dbl_arg(args, "lower", usize::MAX, f64::NEG_INFINITY, warns)?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    let upper: Vec<f64> = opt_dbl_arg(args, "upper", usize::MAX, f64::INFINITY, warns)?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    let ctrl = arg_opt(args, "control", usize::MAX);
    let max_iter = format!("{:.0}", control_f64(ctrl, "iter.max").unwrap_or(150.0))
        .parse::<usize>()
        .unwrap_or(150);
    let rel_tol = control_f64(ctrl, "rel.tol").unwrap_or(1e-10);
    let dim = start.len();
    let make_par = |xs: &[f64]| -> RVal {
        let storage = AtomicStorage::Double(xs.iter().copied().map(RDouble::from_f64).collect());
        RVal::Atomic(Rc::new(VecBox::new(
            storage,
            RAttrs {
                names: par_names.clone(),
                ..RAttrs::default()
            },
        )))
    };
    let obj_ctx = RCallbackCtx {
        fun: &fun,
        extra: &[],
        env_id,
        dim,
    };
    let (mut pending_fn, mut pending_gr) = (None, None);
    let vm_ptr = core::ptr::from_mut::<Vm>(vm);
    let mut obj_cb = |xs: &[f64]| -> RookResult<f64> {
        // SAFETY: Sequential callback invocation inside `nlminb_box`; no aliasing `&mut Vm` exists.
        invoke_scalar_r_obj(
            unsafe { &mut *vm_ptr },
            &obj_ctx,
            make_par(xs),
            &mut pending_fn,
        )
    };
    let res = if let Some(gfun) = gr_opt {
        let gr_ctx = RCallbackCtx {
            fun: &gfun,
            extra: &[],
            env_id,
            dim,
        };
        let mut grad_cb = |xs: &[f64]| -> RookResult<Vec<f64>> {
            // SAFETY: Sequential callback invocation inside `nlminb_box`; no aliasing `&mut Vm` exists.
            invoke_vec_r_grad(
                unsafe { &mut *vm_ptr },
                &gr_ctx,
                make_par(xs),
                &mut pending_gr,
            )
        };
        nlminb_box(
            &start,
            &mut obj_cb,
            Some(&mut grad_cb),
            (&lower, &upper),
            max_iter,
            rel_tol,
        )
    } else {
        nlminb_box(
            &start,
            &mut obj_cb,
            None,
            (&lower, &upper),
            max_iter,
            rel_tol,
        )
    };
    if let Some(flow) = pending_fn.or(pending_gr) {
        return Err(flow);
    }
    let out = res?;
    let par_val = make_par(&out.par);
    Ok(EvalOutput::vis(pack_nlminb_result_rval(
        par_val,
        out.objective,
        out.convergence,
        (out.iterations, out.evaluations.0, out.evaluations.1),
        out.message,
    )))
}

/// Packs `nlminb` solver outputs into R's named result list.
///
/// # Arguments
/// * `par_val` - Minimizer vector [`RVal`] with preserved parameter names.
/// * `objective` - Objective value at `par_val`.
/// * `convergence` - Integer convergence status (`0` on success).
/// * `counts` - `(iterations, fn_evals, gr_evals)` evaluation counters.
/// * `message` - Human-readable termination message.
///
/// # Returns
/// Named `nlminb` list [`RVal`].
fn pack_nlminb_result_rval(
    par_val: RVal,
    objective: f64,
    convergence: i32,
    counts: (usize, usize, usize),
    message: String,
) -> RVal {
    let (iterations, fn_evals, gr_evals) = counts;
    let fn_ev = RInteger::from_raw_abi(i32::try_from(fn_evals).unwrap_or(i32::MAX));
    let gr_ev = RInteger::from_raw_abi(i32::try_from(gr_evals).unwrap_or(i32::MAX));
    let evals_val = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(vec![fn_ev, gr_ev]),
        RAttrs {
            names: Some(vec![
                Some("function".to_owned()),
                Some("gradient".to_owned()),
            ]),
            ..RAttrs::default()
        },
    )));
    let names = [
        "par",
        "objective",
        "convergence",
        "iterations",
        "evaluations",
        "message",
    ]
    .into_iter()
    .map(|s| Some(s.to_owned()))
    .collect();
    let it_i = RInteger::from_raw_abi(i32::try_from(iterations).unwrap_or(i32::MAX));
    let elems = vec![
        par_val,
        RVal::scalar_dbl(RDouble::from_f64(objective)),
        RVal::scalar_int(RInteger::from_raw_abi(convergence)),
        RVal::scalar_int(it_i),
        evals_val,
        RVal::scalar_str(message),
    ];
    RVal::list_with_names(elems, Some(names))
}

/// Evaluates `nlm(f, p, ..., hessian = FALSE, gradtol = 1e-6, steptol = 1e-6, iterlim = 100)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Named `nlm` result list [`EvalOutput`].
///
/// # Errors
/// Propagates objective callback or domain errors.
fn eval_nlm_call(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let fun = vm.resolve_fun_arg(req_arg(args, "f", 0)?.clone(), env_id)?;
    let start: Vec<f64> = req_dbl_arg(args, "p", 1, warns)?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    let hessian = opt_bool_arg(vm, args, "hessian", usize::MAX, false)?;
    let gradtol = opt_scalar_f64(args, "gradtol", 1e-6, warns)?;
    let steptol = opt_scalar_f64(args, "steptol", 1e-6, warns)?;
    let iterlim = format!("{:.0}", opt_scalar_f64(args, "iterlim", 100.0, warns)?)
        .parse::<usize>()
        .unwrap_or(100);
    let extra = collect_dots_args(
        args,
        2,
        &[
            "f",
            "p",
            "hessian",
            "typsize",
            "fscale",
            "print.level",
            "ndigit",
            "gradtol",
            "stepmax",
            "steptol",
            "iterlim",
            "check.analyticals",
        ],
    );
    let ctx = RCallbackCtx {
        fun: &fun,
        extra: &extra,
        env_id,
        dim: start.len(),
    };
    let mut pending: Option<EvalFlow> = None;
    let res = nlm_unconstrained(
        &mut |xs| {
            invoke_scalar_r_obj(
                vm,
                &ctx,
                RVal::dbl_vec(xs.iter().copied().map(RDouble::from_f64).collect()),
                &mut pending,
            )
        },
        &start,
        gradtol,
        steptol,
        iterlim,
        hessian,
    );
    if let Some(flow) = pending {
        return Err(flow);
    }
    let r = res?;
    let mut elems = vec![
        RVal::scalar_dbl(RDouble::from_f64(r.minimum)),
        RVal::dbl_vec(r.estimate.into_iter().map(RDouble::from_f64).collect()),
        RVal::dbl_vec(r.gradient.into_iter().map(RDouble::from_f64).collect()),
        RVal::scalar_int(RInteger::from_raw_abi(r.code)),
        RVal::scalar_int(RInteger::from_raw_abi(
            i32::try_from(r.iterations).unwrap_or(i32::MAX),
        )),
    ];
    let mut names: Vec<Option<String>> = ["minimum", "estimate", "gradient", "code", "iterations"]
        .into_iter()
        .map(|s| Some(s.to_owned()))
        .collect();
    if let Some(hess) = r.hessian {
        elems.insert(3, dense_to_rval(&hess, None));
        names.insert(3, Some("hessian".to_owned()));
    }
    Ok(EvalOutput::vis(RVal::list_with_names(elems, Some(names))))
}
