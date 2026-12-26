// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `fft`, `mvfft`, `convolve`, `filter`, `acf`/`ccf`/`pacf`, `approx*`, `spline*`, and `polyroot`.

use super::{extract_numeric_table, make_linear_grid};
use crate::stats_builtins::{
    arg_opt, opt_bool_arg, opt_dbl_arg, opt_str_arg_or, req_arg, req_dbl_arg,
};
use rook_core::{RDouble, RInteger};
use rook_error::RookResult;
use rook_eval_core::coerce::{to_cplx_vec, to_dbl_vec, to_int_vec};
use rook_eval_core::format::format_rval_for_print;
use rook_eval_core::value::{
    AtomicStorage, ClosureVal, EvalOutput, FlowResult, FormalSpec, ListBox, RAttrs, RVal, VecBox,
    rt_err,
};
use rook_eval_core::vm::Vm;
use rook_rt_stats::{
    AcfType, ApproxInterpolant, ApproxMethod, ApproxRule, ConvolveType, CubicSplineModel,
    FilterMethod, SplineMethod, acf_1d, ccf_1d, convolve_1d, fft_1d, mvfft_cols, polyroot_aberth,
    time_series_filter,
};
use std::rc::Rc;

/// Extracts `(x_vec, y_vec)` coordinate vectors from `(x, y = NULL)`, 2-column matrix, or `list(x, y)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `(xs, ys)` [`RDouble`] vectors.
///
/// # Errors
/// Propagates missing `x` or numeric coercion errors.
fn extract_xy_coords(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<(Vec<RDouble>, Vec<RDouble>)> {
    let x_val = req_arg(args, "x", 0)?;
    let y_opt = arg_opt(args, "y", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    if let Some(yv) = y_opt {
        return Ok((to_dbl_vec(x_val, warns)?, to_dbl_vec(yv, warns)?));
    }
    if let RVal::List(lb) = x_val {
        let (x_el, y_el) = if let Some(nms) = &lb.attrs.names
            && let Some(xi) = nms.iter().position(|n| n.as_deref() == Some("x"))
            && let Some(yi) = nms.iter().position(|n| n.as_deref() == Some("y"))
        {
            (lb.elems.get(xi), lb.elems.get(yi))
        } else {
            (lb.elems.first(), lb.elems.get(1))
        };
        let xv = x_el.ok_or_else(|| rt_err("invalid 'x' list in xy.coords"))?;
        let yv = y_el.ok_or_else(|| rt_err("invalid 'y' list in xy.coords"))?;
        return Ok((to_dbl_vec(xv, warns)?, to_dbl_vec(yv, warns)?));
    }
    if let Some(dims) = x_val.attrs().and_then(|a| a.dim.as_ref())
        && dims.len() == 2
        && dims.get(1).copied().unwrap_or(0) >= 2
    {
        let nr = dims.first().copied().unwrap_or(0);
        let dbls = to_dbl_vec(x_val, warns)?;
        let xs = dbls.get(0..nr).unwrap_or_default().to_vec();
        let ys = dbls
            .get(nr..nr.saturating_mul(2))
            .unwrap_or_default()
            .to_vec();
        return Ok((xs, ys));
    }
    let ys = to_dbl_vec(x_val, warns)?;
    let xs = (1..=ys.len())
        .map(|i| RDouble::from_f64(f64::from(u32::try_from(i).unwrap_or(u32::MAX))))
        .collect();
    Ok((xs, ys))
}

/// Parses an [`ApproxRule`] from integer code `1` or `2`.
///
/// # Arguments
/// * `code` - Rule integer (`1` = `NA`, `2` = clamp).
///
/// # Returns
/// [`ApproxRule`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `code` is not `1` or `2`.
fn parse_approx_rule(code: i32) -> RookResult<ApproxRule> {
    match code {
        1 => Ok(ApproxRule::NaOutside),
        2 => Ok(ApproxRule::ClampOutside),
        other => Err(rt_err(format!(
            "approx(): 'rule' must be 1 or 2, got {other}"
        ))),
    }
}

/// Evaluates `filter(x, filter, method = c("convolution", "recursive"), sides = 2, circular = FALSE, init)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Filtered series or matrix [`RVal`].
///
/// # Errors
/// Propagates filter method, length, or coercion errors.
fn eval_filter_call(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let x_raw = req_arg(args, "x", 0)?;
    let filt: Vec<f64> = req_dbl_arg(args, "filter", 1, warns)?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    let m_str = opt_str_arg_or(args, "method", 2, "convolution")?;
    let method = match m_str.as_str() {
        "convolution" => FilterMethod::Convolution,
        "recursive" => FilterMethod::Recursive,
        other => return Err(rt_err(format!("invalid filter method '{other}'")).into()),
    };
    let sides = opt_dbl_arg(args, "sides", 3, 2.0, warns)?
        .first()
        .copied()
        .map_or(2.0, RDouble::to_f64);
    let two_sided = (sides - 2.0).abs() <= 1e-9;
    let circular = opt_bool_arg(vm, args, "circular", 4, false)?;
    let init_opt: Option<Vec<f64>> =
        match arg_opt(args, "init", 5).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) {
            Some(iv) => Some(
                to_dbl_vec(iv, warns)?
                    .into_iter()
                    .map(RDouble::to_f64)
                    .collect(),
            ),
            None => None,
        };
    let xt = extract_numeric_table(x_raw, warns)?;
    let mut out_cols = Vec::with_capacity(xt.nrows.saturating_mul(xt.ncols));
    for c in 0..xt.ncols {
        let slice = xt
            .data
            .get(c.saturating_mul(xt.nrows)..c.saturating_add(1).saturating_mul(xt.nrows))
            .unwrap_or_default();
        let col_res = time_series_filter(
            slice,
            &filt,
            method,
            two_sided,
            circular,
            init_opt.as_deref(),
        )?;
        out_cols.extend(col_res);
    }
    if xt.was_2d {
        Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Double(out_cols),
            RAttrs {
                dim: Some(vec![xt.nrows, xt.ncols]),
                dimnames: xt.colnames.map(|c| vec![None, Some(c)]),
                ..RAttrs::default()
            },
        ))))
    } else {
        Ok(RVal::dbl_vec(out_cols))
    }
}

/// Evaluates `acf`, `pacf`, and `ccf` returning an S3 `"acf"` list.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"acf"`, `"pacf"`, or `"ccf"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// S3 `"acf"` list [`RVal`].
///
/// # Errors
/// Propagates lag or series domain errors.
fn eval_acf_family_call(
    vm: &Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let xs: Vec<f64> = req_dbl_arg(args, "x", 0, warns)?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    let lag_pos = if name == "ccf" { 2 } else { 1 };
    let lag_opt = match arg_opt(args, "lag.max", lag_pos)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        Some(lv) => {
            let li = to_int_vec(lv, warns)?
                .first()
                .and_then(|ri| ri.to_finite_i32())
                .ok_or_else(|| rt_err("invalid 'lag.max'"))?;
            Some(usize::try_from(li).map_err(|_| rt_err("invalid 'lag.max'"))?)
        }
        None => None,
    };
    let (lags, vals, type_label) = if name == "ccf" {
        let ys: Vec<f64> = req_dbl_arg(args, "y", 1, warns)?
            .into_iter()
            .map(RDouble::to_f64)
            .collect();
        let t_str = opt_str_arg_or(args, "type", 3, "correlation")?;
        let is_cor = match t_str.as_str() {
            "correlation" => true,
            "covariance" => false,
            other => return Err(rt_err(format!("invalid ccf type '{other}'")).into()),
        };
        let (l, v) = ccf_1d(&xs, &ys, lag_opt, is_cor)?;
        (l, v, t_str)
    } else {
        let (acf_ty, label) = if name == "pacf" {
            (AcfType::Partial, "partial".to_owned())
        } else {
            let t_str = opt_str_arg_or(args, "type", 2, "correlation")?;
            let ty = match t_str.as_str() {
                "correlation" => AcfType::Correlation,
                "covariance" => AcfType::Covariance,
                "partial" => AcfType::Partial,
                other => return Err(rt_err(format!("invalid acf type '{other}'")).into()),
            };
            (ty, t_str)
        };
        let demean = opt_bool_arg(vm, args, "demean", 5, true)?;
        let (l, v) = acf_1d(&xs, lag_opt, acf_ty, demean)?;
        (l, v, label)
    };
    let nl = vals.len();
    let acf_arr = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(vals.into_iter().map(RDouble::from_f64).collect()),
        RAttrs {
            dim: Some(vec![nl, 1, 1]),
            ..RAttrs::default()
        },
    )));
    let lag_arr = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(lags.into_iter().map(RDouble::from_f64).collect()),
        RAttrs {
            dim: Some(vec![nl, 1, 1]),
            ..RAttrs::default()
        },
    )));
    let n_used = RVal::scalar_int(RInteger::from_raw_abi(i32::try_from(xs.len()).unwrap_or(0)));
    Ok(RVal::List(Rc::new(ListBox {
        elems: vec![acf_arr, RVal::scalar_str(type_label), n_used, lag_arr],
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(vec![
                Some("acf".to_owned()),
                Some("type".to_owned()),
                Some("n.used".to_owned()),
                Some("lag".to_owned()),
            ]),
            class: Some(vec!["acf".to_owned()]),
            ..RAttrs::default()
        },
    })))
}

/// Evaluates `fft`, `mvfft`, `convolve`, `filter`, `acf`, `pacf`, `ccf`, and `print.acf`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Signal/FFT builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates length, domain, or coercion errors.
pub fn eval_signal_fft_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let res = match name {
        "fft" => {
            let z_raw = req_arg(args, "z", 0)?;
            let zs = to_cplx_vec(z_raw, warns)?;
            let inverse = opt_bool_arg(vm, args, "inverse", 1, false)?;
            let out = if zs.is_empty() {
                Vec::new()
            } else {
                fft_1d(&zs, inverse)?
            };
            let dim = z_raw.attrs().and_then(|a| a.dim.clone());
            RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Complex(out),
                RAttrs {
                    dim,
                    ..RAttrs::default()
                },
            )))
        }
        "mvfft" => {
            let z_raw = req_arg(args, "z", 0)?;
            let zs = to_cplx_vec(z_raw, warns)?;
            let inverse = opt_bool_arg(vm, args, "inverse", 1, false)?;
            let (nr, nc) = if let Some(dims) = z_raw.attrs().and_then(|a| a.dim.as_ref()) {
                if dims.len() != 2 {
                    return Err(rt_err("'mvfft' requires a matrix or vector").into());
                }
                (
                    dims.first().copied().unwrap_or(0),
                    dims.get(1).copied().unwrap_or(0),
                )
            } else {
                (zs.len(), 1)
            };
            let out = mvfft_cols(&zs, nr, nc, inverse)?;
            RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Complex(out),
                RAttrs {
                    dim: Some(vec![nr, nc]),
                    ..RAttrs::default()
                },
            )))
        }
        "convolve" => {
            let xs: Vec<f64> = req_dbl_arg(args, "x", 0, warns)?
                .into_iter()
                .map(RDouble::to_f64)
                .collect();
            let ys: Vec<f64> = req_dbl_arg(args, "y", 1, warns)?
                .into_iter()
                .map(RDouble::to_f64)
                .collect();
            let conj = opt_bool_arg(vm, args, "conj", 2, true)?;
            let t_str = opt_str_arg_or(args, "type", 3, "circular")?;
            let ctype = ConvolveType::from_r_str(&t_str)?;
            let out = convolve_1d(&xs, &ys, conj, ctype)?;
            RVal::dbl_vec(out.into_iter().map(RDouble::from_f64).collect())
        }
        "filter" => eval_filter_call(vm, args, warns)?,
        "acf" | "pacf" | "ccf" => eval_acf_family_call(vm, name, args, warns)?,
        _ => {
            let obj = args.first().map_or(RVal::Null, |(_, v)| v.clone());
            let text = format_rval_for_print(&obj);
            vm.emit_stdout_str(&format!("{text}\n"));
            return Ok(EvalOutput::invis(obj));
        }
    };
    Ok(EvalOutput::vis(res))
}

/// Evaluates `polyroot`, `approx`/`approxfun`, `spline`/`splinefun`, and closure evaluators.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates polynomial root, interpolation knot, or handle validation errors.
pub fn eval_interp_or_polyroot_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    match name {
        "polyroot" => {
            let z_raw = req_arg(args, "z", 0)?;
            let coeffs = to_cplx_vec(z_raw, warns)?;
            let roots = polyroot_aberth(&coeffs)?;
            Ok(EvalOutput::vis(RVal::cplx_vec(roots)))
        }
        "approx" | "approxfun" => eval_approx_call(vm, name == "approxfun", args, warns),
        ".rook_approxfun_eval" => {
            let id_i = to_int_vec(args.first().map_or(&RVal::Null, |(_, v)| v), warns)?
                .first()
                .and_then(|ri| ri.to_finite_i32())
                .unwrap_or(0);
            let idx = usize::try_from(id_i).unwrap_or(usize::MAX);
            let model = vm
                .approxfun_models
                .get(idx)
                .ok_or_else(|| rt_err("invalid approxfun handle"))?
                .clone();
            let xout = to_dbl_vec(args.get(1).map_or(&RVal::Null, |(_, v)| v), warns)?;
            Ok(EvalOutput::vis(RVal::dbl_vec(model.eval_slice(&xout))))
        }
        "spline" | "splinefun" => eval_spline_call(vm, name == "splinefun", args, warns),
        _ => {
            let id_i = to_int_vec(args.first().map_or(&RVal::Null, |(_, v)| v), warns)?
                .first()
                .and_then(|ri| ri.to_finite_i32())
                .unwrap_or(0);
            let idx = usize::try_from(id_i).unwrap_or(usize::MAX);
            let model = vm
                .splinefun_models
                .get(idx)
                .ok_or_else(|| rt_err("invalid splinefun handle"))?
                .clone();
            let xout = to_dbl_vec(args.get(1).map_or(&RVal::Null, |(_, v)| v), warns)?;
            let zero_int = RVal::scalar_int(RInteger::ZERO);
            let deriv_arg = args.get(2).map_or(&zero_int, |(_, v)| v);
            let deriv_i = to_int_vec(deriv_arg, warns)?
                .first()
                .and_then(|ri| ri.to_finite_i32())
                .unwrap_or(0);
            if !(0..=3).contains(&deriv_i) {
                return Err(rt_err("'deriv' must be between 0 and 3").into());
            }
            let deriv = usize::try_from(deriv_i).unwrap_or(0);
            Ok(EvalOutput::vis(RVal::dbl_vec(
                model.eval_slice(&xout, deriv),
            )))
        }
    }
}

/// Evaluates `approx` (`as_fun = false`) and `approxfun` (`as_fun = true`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `as_fun` - `true` to return a callable closure, `false` to return `list(x, y)`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `list(x, y)` or [`RVal::Closure`] [`EvalOutput`].
///
/// # Errors
/// Propagates knot or option validation errors.
fn eval_approx_call(
    vm: &mut Vm,
    as_fun: bool,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let (xs, ys) = extract_xy_coords(args, warns)?;
    let m_pos = if as_fun { 2 } else { 3 };
    let m_str = opt_str_arg_or(args, "method", m_pos, "linear")?;
    let method = match m_str.as_str() {
        "linear" => ApproxMethod::Linear,
        "constant" => ApproxMethod::Constant,
        other => return Err(rt_err(format!("unknown approx method '{other}'")).into()),
    };
    let rule_pos = if as_fun { 5 } else { 7 };
    let rules = match arg_opt(args, "rule", rule_pos)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        Some(rv) => to_int_vec(rv, warns)?,
        None => vec![RInteger::ONE],
    };
    let r_left = parse_approx_rule(rules.first().and_then(|ri| ri.to_finite_i32()).unwrap_or(0))?;
    let r_right = parse_approx_rule(
        rules
            .get(1)
            .or_else(|| rules.first())
            .and_then(|ri| ri.to_finite_i32())
            .unwrap_or(0),
    )?;
    let f_pos = if as_fun { 6 } else { 8 };
    let f_w = opt_dbl_arg(args, "f", f_pos, 0.0, warns)?
        .first()
        .copied()
        .unwrap_or(RDouble::ZERO)
        .to_f64();
    let model = ApproxInterpolant::fit(&xs, &ys, method, r_left, r_right, f_w)?;
    if as_fun {
        let mid = i32::try_from(vm.approxfun_models.len()).unwrap_or(0);
        vm.approxfun_models.push(model);
        let cid = vm.next_id;
        vm.next_id = vm.next_id.saturating_add(1);
        let params = vec![FormalSpec {
            name: "v".to_owned(),
            default_expr: None,
            is_dots: false,
        }];
        let body = RVal::make_call(
            RVal::Symbol(".rook_approxfun_eval".to_owned()),
            vec![
                (None, RVal::scalar_int(RInteger::from_raw_abi(mid))),
                (None, RVal::Symbol("v".to_owned())),
            ],
        );
        return Ok(EvalOutput::vis(RVal::Closure(Rc::new(ClosureVal::new(
            cid,
            params,
            body,
            Vm::BASE_ENV,
            vm.base_guard_epoch,
        )))));
    }
    let xout = if let Some(xv) =
        arg_opt(args, "xout", 2).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        to_dbl_vec(xv, warns)?
    } else {
        let n_f = opt_dbl_arg(args, "n", 4, 50.0, warns)?
            .first()
            .copied()
            .map_or(50.0, RDouble::to_f64);
        let n_pts = format!("{n_f:.0}").parse::<usize>().unwrap_or(50);
        let lo = model.knots_x.first().copied().unwrap_or(0.0);
        let hi = model.knots_x.last().copied().unwrap_or(0.0);
        make_linear_grid(lo, hi, n_pts)
    };
    let yout = model.eval_slice(&xout);
    Ok(EvalOutput::vis(RVal::list_with_names(
        vec![RVal::dbl_vec(xout), RVal::dbl_vec(yout)],
        Some(vec![Some("x".to_owned()), Some("y".to_owned())]),
    )))
}

/// Evaluates `spline` (`as_fun = false`) and `splinefun` (`as_fun = true`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `as_fun` - `true` to return `function(x, deriv = 0L)`, `false` to return `list(x, y)`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `list(x, y)` or [`RVal::Closure`] [`EvalOutput`].
///
/// # Errors
/// Propagates spline fitting errors.
fn eval_spline_call(
    vm: &mut Vm,
    as_fun: bool,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let (xs, ys) = extract_xy_coords(args, warns)?;
    let m_pos = if as_fun { 2 } else { 3 };
    let m_str = opt_str_arg_or(args, "method", m_pos, "fmm")?;
    let method = SplineMethod::from_r_str(&m_str)?;
    let model = CubicSplineModel::fit(&xs, &ys, method)?;
    if as_fun {
        let mid = i32::try_from(vm.splinefun_models.len()).unwrap_or(0);
        vm.splinefun_models.push(model);
        let cid = vm.next_id;
        vm.next_id = vm.next_id.saturating_add(1);
        let params = vec![
            FormalSpec {
                name: "x".to_owned(),
                default_expr: None,
                is_dots: false,
            },
            FormalSpec {
                name: "deriv".to_owned(),
                default_expr: Some(RVal::scalar_int(RInteger::ZERO)),
                is_dots: false,
            },
        ];
        let body = RVal::make_call(
            RVal::Symbol(".rook_splinefun_eval".to_owned()),
            vec![
                (None, RVal::scalar_int(RInteger::from_raw_abi(mid))),
                (None, RVal::Symbol("x".to_owned())),
                (None, RVal::Symbol("deriv".to_owned())),
            ],
        );
        return Ok(EvalOutput::vis(RVal::Closure(Rc::new(ClosureVal::new(
            cid,
            params,
            body,
            Vm::BASE_ENV,
            vm.base_guard_epoch,
        )))));
    }
    let xout = if let Some(xv) =
        arg_opt(args, "xout", 6).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        to_dbl_vec(xv, warns)?
    } else {
        let def_n = f64::from(u32::try_from(xs.len().saturating_mul(3)).unwrap_or(3));
        let n_f = opt_dbl_arg(args, "n", 2, def_n, warns)?
            .first()
            .copied()
            .map_or(def_n, RDouble::to_f64);
        let n_pts = format!("{n_f:.0}").parse::<usize>().unwrap_or(10);
        let lo_def = model.knots_x.first().copied().unwrap_or(0.0);
        let hi_def = model.knots_x.last().copied().unwrap_or(0.0);
        let xmin = opt_dbl_arg(args, "xmin", 4, lo_def, warns)?
            .first()
            .copied()
            .map_or(lo_def, RDouble::to_f64);
        let xmax = opt_dbl_arg(args, "xmax", 5, hi_def, warns)?
            .first()
            .copied()
            .map_or(hi_def, RDouble::to_f64);
        make_linear_grid(xmin, xmax, n_pts)
    };
    let yout = model.eval_slice(&xout, 0);
    Ok(EvalOutput::vis(RVal::list_with_names(
        vec![RVal::dbl_vec(xout), RVal::dbl_vec(yout)],
        Some(vec![Some("x".to_owned()), Some("y".to_owned())]),
    )))
}
