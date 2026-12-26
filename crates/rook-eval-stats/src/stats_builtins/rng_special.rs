// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic `PRNG` seeding, discrete sampling, special math, `Tukey`, and `p.adjust`.

use super::{
    arg_opt, eval_n_ary_dbl, opt_bool_arg, opt_dbl_arg, opt_str_arg, opt_str_arg_or,
    parse_rng_count, prob_scale, req_arg, req_dbl_arg, tail_side,
};
use rook_core::{RDouble, RInteger};
use rook_eval_core::coerce::{propagate_binary_attrs, to_dbl_vec, to_int_vec};
use rook_eval_core::subset::eval_subset_single;
use rook_eval_core::value::{AtomicStorage, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_stats::{
    NormalKind, PAdjustMethod, RngAlgorithm, SampleKind, atan2_fn, bessel_i, bessel_j, bessel_k,
    bessel_y, beta_fn, choose_fn, dmultinom, lbeta_fn, lchoose_fn, p_adjust, psigamma_fn, ptukey,
    qtukey, rmultinom,
};
use std::rc::Rc;

/// Warning message emitted by `choose` / `lchoose` when `k` is not an integer.
const CHOOSE_NON_INT_WARNING: &str = "'k' is not an integer";

/// Evaluates `set.seed`, `RNGkind`, `RNGversion`, `sample`, and `sample.int`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `PRNG` builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates seed, kind, or sampling domain errors.
pub fn eval_rng_sample_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    match name {
        "set.seed" => {
            let seed_val = req_arg(args, "seed", 0)?;
            let raw_seed = if matches!(seed_val, RVal::Null) {
                None
            } else {
                let ints = to_int_vec(seed_val, warns)?;
                let s = ints
                    .first()
                    .and_then(|ri| ri.to_finite_i32())
                    .ok_or_else(|| rt_err("supplied seed is not a valid integer"))?;
                Some(s)
            };
            let kind = opt_str_arg(args, "kind", 1)?
                .as_deref()
                .map(RngAlgorithm::from_r_str)
                .transpose()?;
            let nkind = opt_str_arg(args, "normal.kind", 2)?
                .as_deref()
                .map(NormalKind::from_r_str)
                .transpose()?;
            let skind = opt_str_arg(args, "sample.kind", 3)?
                .as_deref()
                .map(SampleKind::from_r_str)
                .transpose()?;
            vm.rng.set_seed(raw_seed, kind, nkind, skind);
            vm.mc_stream_seed = None;
            vm.publish_rng_to_global_seed();
            Ok(EvalOutput::invis(RVal::Null))
        }
        "RNGkind" => {
            vm.sync_rng_from_global_seed()?;
            let kind = opt_str_arg(args, "kind", 0)?
                .as_deref()
                .map(RngAlgorithm::from_r_str)
                .transpose()?;
            let nkind = opt_str_arg(args, "normal.kind", 1)?
                .as_deref()
                .map(NormalKind::from_r_str)
                .transpose()?;
            let skind = opt_str_arg(args, "sample.kind", 2)?
                .as_deref()
                .map(SampleKind::from_r_str)
                .transpose()?;
            let mutated = [kind.is_some(), nkind.is_some(), skind.is_some()]
                .into_iter()
                .any(|b| b);
            let prev = vm.rng.set_kinds(kind, nkind, skind);
            if mutated {
                vm.publish_rng_to_global_seed();
            }
            let out = RVal::chr_vec(prev.into_iter().map(|s| Some(s.to_owned())).collect());
            Ok(EvalOutput::vis(out))
        }
        "RNGversion" => {
            vm.sync_rng_from_global_seed()?;
            let vstr = opt_str_arg(args, "vstr", 0)?
                .ok_or_else(|| rt_err("argument \"vstr\" is missing, with no default"))?;
            let prev = vm.rng.apply_rng_version(&vstr)?;
            vm.publish_rng_to_global_seed();
            let out = RVal::chr_vec(prev.into_iter().map(|s| Some(s.to_owned())).collect());
            Ok(EvalOutput::invis(out))
        }
        "sample.int" => eval_sample_int_call(vm, args, warns),
        _ => eval_sample_call(vm, args, warns),
    }
}

/// Evaluates `sample.int(n, size = n, replace = FALSE, prob = NULL, useHash = ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// 1-based `integer` sample [`EvalOutput`].
///
/// # Errors
/// Propagates invalid `n`, `size`, or `prob` errors.
fn eval_sample_int_call(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    vm.sync_rng_from_global_seed()?;
    let n_dbls = req_dbl_arg(args, "n", 0, warns)?;
    let n_f = n_dbls
        .first()
        .copied()
        .filter(|d| !d.is_na_or_nan())
        .map(RDouble::to_f64)
        .filter(|&f| f.is_finite() && f >= 0.0)
        .ok_or_else(|| rt_err("invalid first argument"))?;
    let n = format!("{:.0}", n_f.floor())
        .parse::<usize>()
        .map_err(|_| rt_err("invalid first argument"))?;
    let size =
        match arg_opt(args, "size", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) {
            Some(sv) => {
                let s_ints = to_int_vec(sv, warns)?;
                let s_i = s_ints
                    .first()
                    .and_then(|ri| ri.to_finite_i32())
                    .ok_or_else(|| rt_err("invalid 'size' argument"))?;
                usize::try_from(s_i).map_err(|_| rt_err("invalid 'size' argument"))?
            }
            None => n,
        };
    let replace = opt_bool_arg(vm, args, "replace", 2, false)?;
    let prob_opt: Option<Vec<f64>> =
        match arg_opt(args, "prob", 3).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) {
            Some(pv) => {
                let pd = to_dbl_vec(pv, warns)?;
                Some(
                    pd.into_iter()
                        .map(|d| {
                            if d.is_na_or_nan() {
                                f64::NAN
                            } else {
                                d.to_f64()
                            }
                        })
                        .collect(),
                )
            }
            None => None,
        };
    let use_hash: Option<bool> =
        match arg_opt(args, "useHash", 4).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) {
            Some(hv) => Some(vm.eval_scalar_cond(hv)?),
            None => None,
        };
    let indices = vm
        .rng
        .sample_int_1based(n, size, replace, prob_opt.as_deref(), use_hash)?;
    vm.publish_rng_to_global_seed();
    let ints = indices
        .into_iter()
        .map(|idx1| RInteger::from_raw_abi(i32::try_from(idx1).unwrap_or(i32::MAX)))
        .collect();
    Ok(EvalOutput::vis(RVal::int_vec(ints)))
}

/// Evaluates `sample(x, size, replace = FALSE, prob = NULL)` including R's `length(x) == 1` rule.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Sampled vector/list [`EvalOutput`].
///
/// # Errors
/// Propagates sampling or subsetting errors.
fn eval_sample_call(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let x = req_arg(args, "x", 0)?;
    let is_len1_numeric =
        x.r_len_u64() == 1 && matches!(x.typeof_str(), "integer" | "double") && !x.is_object();
    if is_len1_numeric {
        let d0 = to_dbl_vec(x, warns)
            .ok()
            .and_then(|v| v.first().copied())
            .unwrap_or(RDouble::NA);
        if !d0.is_na_or_nan() && d0.to_f64().is_finite() && d0.to_f64() >= 1.0 {
            let mut forwarded = Vec::with_capacity(args.len());
            for (tag, val) in args {
                let mapped_tag = if tag.as_deref() == Some("x") {
                    Some("n".to_owned())
                } else {
                    tag.clone()
                };
                forwarded.push((mapped_tag, val.clone()));
            }
            return eval_sample_int_call(vm, &forwarded, warns);
        }
    }
    let n_pop = usize::try_from(x.r_len_u64()).unwrap_or(0);
    let n_rval = RVal::scalar_int(RInteger::from_raw_abi(
        i32::try_from(n_pop).unwrap_or(i32::MAX),
    ));
    let mut int_args = vec![(Some("n".to_owned()), n_rval)];
    if let Some(sv) = arg_opt(args, "size", 1).filter(|v| !matches!(v, RVal::MissingArg)) {
        int_args.push((Some("size".to_owned()), sv.clone()));
    }
    if let Some(rv) = arg_opt(args, "replace", 2).filter(|v| !matches!(v, RVal::MissingArg)) {
        int_args.push((Some("replace".to_owned()), rv.clone()));
    }
    if let Some(pv) = arg_opt(args, "prob", 3).filter(|v| !matches!(v, RVal::MissingArg)) {
        int_args.push((Some("prob".to_owned()), pv.clone()));
    }
    let idx_val = eval_sample_int_call(vm, &int_args, warns)?.value;
    let sampled = eval_subset_single(x, &[idx_val], true, warns)?;
    Ok(EvalOutput::vis(sampled))
}

/// Evaluates binary special math builtins (`beta`, `lbeta`, `choose`, `lchoose`, `atan2`, `besselJ/Y`).
///
/// # Arguments
/// * `name` - Binary special math builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Vectorized `double` [`RVal`].
///
/// # Errors
/// Propagates missing-argument, coercion, or binary conformability errors.
fn eval_binary_special_math(
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let (t0, t1) = match name {
        "beta" | "lbeta" => ("a", "b"),
        "choose" | "lchoose" => ("n", "k"),
        "atan2" => ("y", "x"),
        _ => ("x", "nu"),
    };
    let v0 = req_arg(args, t0, 0)?;
    let v1 = req_arg(args, t1, 1)?;
    let a_vec = to_dbl_vec(v0, warns)?;
    let b_vec = to_dbl_vec(v1, warns)?;
    let mut out = eval_n_ary_dbl(&[&a_vec, &b_vec], None, warns, &mut |vals| {
        let a = vals.first().copied().unwrap_or(f64::NAN);
        let b = vals.get(1).copied().unwrap_or(f64::NAN);
        match name {
            "beta" => (beta_fn(a, b), None),
            "lbeta" => (lbeta_fn(a, b), None),
            "choose" => {
                let (y, non_int) = choose_fn(a, b);
                (y, non_int.then_some(CHOOSE_NON_INT_WARNING))
            }
            "lchoose" => {
                let (y, non_int) = lchoose_fn(a, b);
                (y, non_int.then_some(CHOOSE_NON_INT_WARNING))
            }
            "atan2" => (atan2_fn(a, b), None),
            "besselJ" => (bessel_j(a, b), None),
            _ => (bessel_y(a, b), None),
        }
    });
    let out_len = usize::try_from(out.r_len_u64()).unwrap_or(0);
    if out_len > 0 {
        let mut bin_attrs = propagate_binary_attrs(v0, v1, out_len)?;
        bin_attrs.class = None;
        if !bin_attrs.is_completely_empty() {
            let mut dummy = 0_u64;
            let _ = out.attrs_mut(&mut dummy).map(|at| *at = bin_attrs);
        }
    }
    Ok(out)
}

/// Evaluates special mathematical builtins (`psigamma`, `beta`/`lbeta`, `choose`/`lchoose`, `atan2`, `bessel*`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Special math builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Vectorized `double` [`EvalOutput`].
///
/// # Errors
/// Propagates missing-argument, coercion, or binary conformability errors.
pub fn eval_special_math_builtin(
    vm: &Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let res = match name {
        "psigamma" => {
            let x_raw = req_arg(args, "x", 0)?;
            let xs = to_dbl_vec(x_raw, warns)?;
            let derivs = opt_dbl_arg(args, "deriv", 1, 0.0, warns)?;
            eval_n_ary_dbl(&[&xs, &derivs], x_raw.attrs(), warns, &mut |vals| {
                let xv = vals.first().copied().unwrap_or(f64::NAN);
                let dv = vals.get(1).copied().unwrap_or(0.0).round();
                let res = format!("{dv:.0}")
                    .parse::<i32>()
                    .map_or(f64::NAN, |d_i| psigamma_fn(xv, d_i));
                (res, None)
            })
        }
        "besselI" | "besselK" => {
            let x_raw = req_arg(args, "x", 0)?;
            let xs = to_dbl_vec(x_raw, warns)?;
            let nus = req_dbl_arg(args, "nu", 1, warns)?;
            let scaled = opt_bool_arg(vm, args, "expon.scaled", 2, false)?;
            let is_i = name == "besselI";
            eval_n_ary_dbl(&[&xs, &nus], x_raw.attrs(), warns, &mut |vals| {
                let xv = vals.first().copied().unwrap_or(f64::NAN);
                let nv = vals.get(1).copied().unwrap_or(f64::NAN);
                let y = if is_i {
                    bessel_i(xv, nv, scaled)
                } else {
                    bessel_k(xv, nv, scaled)
                };
                (y, None)
            })
        }
        _ => eval_binary_special_math(name, args, warns)?,
    };
    Ok(EvalOutput::vis(res))
}

/// Evaluates `dmultinom(x, size = NULL, prob, log = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Scalar density or log-density [`EvalOutput`].
///
/// # Errors
/// Propagates multinomial domain errors.
pub fn eval_dmultinom_builtin(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let x_vec = req_dbl_arg(args, "x", 0, warns)?;
    let mut size_is_na_real = false;
    let mut size_is_nan = false;
    let size_opt =
        match arg_opt(args, "size", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) {
            Some(sv) => {
                let sd = to_dbl_vec(sv, warns)?;
                let s0 = sd.first().copied().unwrap_or(RDouble::NA);
                if s0.is_na_real() {
                    size_is_na_real = true;
                    None
                } else if s0.is_nan_not_na() {
                    size_is_nan = true;
                    None
                } else {
                    Some(s0.to_f64())
                }
            }
            None => None,
        };
    let p_vec = req_dbl_arg(args, "prob", 2, warns)?;
    let log_flag = opt_bool_arg(vm, args, "log", 3, false)?;
    if size_is_na_real || x_vec.iter().chain(p_vec.iter()).any(|d| d.is_na_real()) {
        return Ok(EvalOutput::vis(RVal::scalar_dbl(RDouble::NA)));
    }
    if size_is_nan || x_vec.iter().chain(p_vec.iter()).any(|d| d.is_nan_not_na()) {
        return Ok(EvalOutput::vis(RVal::scalar_dbl(RDouble::NAN)));
    }
    let counts: Vec<f64> = x_vec.into_iter().map(RDouble::to_f64).collect();
    let probs: Vec<f64> = p_vec.into_iter().map(RDouble::to_f64).collect();
    let val = dmultinom(&counts, size_opt, &probs, prob_scale(log_flag))?;
    Ok(EvalOutput::vis(RVal::scalar_dbl(RDouble::from_f64(val))))
}

/// Evaluates `rmultinom(n, size, prob)` returning a `K x n` integer matrix.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `K x n` integer matrix [`EvalOutput`].
///
/// # Errors
/// Propagates multinomial domain or RNG state errors.
pub fn eval_rmultinom_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let n_val = req_arg(args, "n", 0)?;
    let n_draws = parse_rng_count(n_val, warns)?;
    let size_val = req_arg(args, "size", 1)?;
    let size_ints = to_int_vec(size_val, warns)?;
    let size_i = size_ints
        .first()
        .and_then(|ri| ri.to_finite_i32())
        .ok_or_else(|| rt_err("invalid 'size' argument"))?;
    let size = usize::try_from(size_i).map_err(|_| rt_err("invalid 'size' argument"))?;
    let prob_val = req_arg(args, "prob", 2)?;
    let p_vec = to_dbl_vec(prob_val, warns)?;
    let probs: Vec<f64> = p_vec
        .into_iter()
        .map(|d| {
            if d.is_na_or_nan() {
                f64::NAN
            } else {
                d.to_f64()
            }
        })
        .collect();
    vm.sync_rng_from_global_seed()?;
    let draws = rmultinom(&mut vm.rng, n_draws, size, &probs)?;
    vm.publish_rng_to_global_seed();
    let row_nms = prob_val.attrs().and_then(|a| a.names.clone());
    let dimnames = row_nms.map(|rn| vec![Some(rn), None]);
    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(draws),
        RAttrs {
            dim: Some(vec![probs.len(), n_draws]),
            dimnames,
            ..RAttrs::default()
        },
    )))))
}

/// Evaluates `ptukey(q, nmeans, df, nranges = 1, lower.tail = TRUE, log.p = FALSE)` and `qtukey`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"ptukey"` or `"qtukey"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Vectorized `double` [`EvalOutput`].
///
/// # Errors
/// Propagates missing-argument or coercion errors.
pub fn eval_tukey_builtin(
    vm: &Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let is_p = name == "ptukey";
    let first_tag = if is_p { "q" } else { "p" };
    let qp = req_dbl_arg(args, first_tag, 0, warns)?;
    let nmeans = req_dbl_arg(args, "nmeans", 1, warns)?;
    let df = req_dbl_arg(args, "df", 2, warns)?;
    let nranges = opt_dbl_arg(args, "nranges", 3, 1.0, warns)?;
    let tail = tail_side(opt_bool_arg(vm, args, "lower.tail", 4, true)?);
    let scale = prob_scale(opt_bool_arg(vm, args, "log.p", 5, false)?);
    let res = eval_n_ary_dbl(&[&qp, &nmeans, &df, &nranges], None, warns, &mut |v| {
        let x0 = v.first().copied().unwrap_or(f64::NAN);
        let nm = v.get(1).copied().unwrap_or(f64::NAN);
        let d0 = v.get(2).copied().unwrap_or(f64::NAN);
        let nr = v.get(3).copied().unwrap_or(1.0);
        let y = if is_p {
            ptukey(x0, nm, d0, nr, tail, scale)
        } else {
            qtukey(x0, nm, d0, nr, tail, scale)
        };
        (y, None)
    });
    Ok(EvalOutput::vis(res))
}

/// Evaluates `p.adjust(p, method = p.adjust.methods, n = length(p))`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Adjusted `double` vector [`EvalOutput`] preserving `names(p)`.
///
/// # Errors
/// Propagates invalid `method` or `n < non_na_count` errors.
pub fn eval_p_adjust_builtin(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let p_raw = req_arg(args, "p", 0)?;
    let p_vals = to_dbl_vec(p_raw, warns)?;
    let method_str = opt_str_arg_or(args, "method", 1, "holm")?;
    let method = PAdjustMethod::from_r_str(&method_str)?;
    let n_total =
        match arg_opt(args, "n", 2).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) {
            Some(nv) => {
                let n_ints = to_int_vec(nv, warns)?;
                let ni = n_ints
                    .first()
                    .and_then(|ri| ri.to_finite_i32())
                    .ok_or_else(|| rt_err("invalid 'n' argument"))?;
                usize::try_from(ni).map_err(|_| rt_err("invalid 'n' argument"))?
            }
            None => p_vals.len(),
        };
    let adjusted = p_adjust(&p_vals, method, n_total)?;
    let names = p_raw.attrs().and_then(|a| a.names.clone());
    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(adjusted),
        RAttrs {
            names,
            ..RAttrs::default()
        },
    )))))
}
