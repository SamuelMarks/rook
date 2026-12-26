// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! High-level base S3 generics and histograms (`plot`, `plot.default`, `plot.formula`, `plot.lm`, `hist`).

use super::axes_legend_text::{eval_base_axis, eval_base_box, eval_base_title};
use super::base_annotations::eval_base_abline;
use super::base_categorical::eval_base_boxplot_formula;
use super::base_charts_qq::{eval_base_qqline, eval_base_qqnorm};
use super::par_layout::apply_plot_window;
use super::scene_helpers::{
    XySeriesStyle, begin_auto_base_plot, draw_xy_series, ensure_open_graphics_device,
    push_prim_open, setup_auto_linear_window_and_vp,
};
use super::{
    arg_by_tag, as_r_dbl_vec, as_r_int_vec, auto_data_limits, build_classed_list,
    colors_or_default, extract_xy_coords, list_field, ltys_or_default, non_null_arg_ref, opt_bool,
    opt_clamped_f64_vec, opt_f64, opt_range2, opt_str, parse_finite_range2, parse_pchs_rval,
    scalar_f64, slice_cycle, slice_get,
};
use rook_core::{RDouble, RInteger};
use rook_error::RookResult;
use rook_eval_core::value::{EvalFlow, EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::{S3ActiveContext, Vm};
use rook_eval_data::dataframe::as_data_frame_list;
use rook_eval_stats::stats_models::{build_model_frame_and_spec, coerce_to_formula};
use rook_rt_graphics::{ColorRgba8, LineType, ScenePrimitive, usize_to_pt_f64};

/// Returns `true` when `name` is `plot`, `plot.default`, `plot.formula`, `plot.lm`, or `hist`.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` if `name` is handled by `base_highlevel`.
#[inline]
pub(super) fn is_highlevel_builtin(name: &str) -> bool {
    matches!(
        name,
        "plot" | "plot.default" | "plot.formula" | "plot.lm" | "hist"
    )
}

/// Dispatches `plot`, `plot.default`, `plot.formula`, `plot.lm`, and `hist`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin function name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Caller lexical environment ID.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Builtin [`FlowResult`].
///
/// # Errors
/// Propagates S3 method, formula parsing, `E1501`/`E1502`, or histogram break errors.
pub(super) fn eval_highlevel_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    match name {
        "plot" => eval_base_plot_generic(vm, args, env_id, warns),
        "plot.default" => eval_base_plot_default(vm, args, warns).map_err(EvalFlow::from),
        "plot.formula" => eval_base_plot_formula(vm, args, env_id, warns),
        "plot.lm" => eval_base_plot_lm(vm, args, warns).map_err(EvalFlow::from),
        _ => eval_base_hist(vm, args, warns).map_err(EvalFlow::from),
    }
}

/// Computes linear-interpolated empirical quantile `prob` (`0.0..=1.0`) on an ascending slice.
///
/// # Arguments
/// * `sorted` - Ascending finite `f64` slice.
/// * `prob` - Probability in `[0.0, 1.0]`.
///
/// # Returns
/// Interpolated quantile value.
pub(super) fn sorted_quantile(sorted: &[f64], prob: f64) -> f64 {
    if sorted.len() <= 1 {
        return slice_get(sorted, 0, 0.0);
    }
    let p = prob.clamp(0.0, 1.0);
    let max_i = sorted.len().saturating_sub(1);
    let pos = p * usize_to_pt_f64(max_i);
    let lo_f = pos.floor();
    let frac = pos - lo_f;
    let lo_idx = (0..=max_i)
        .rfind(|&k| usize_to_pt_f64(k) <= lo_f)
        .unwrap_or(0);
    let hi_idx = lo_idx.saturating_add(1).min(max_i);
    let a = slice_get(sorted, lo_idx, 0.0);
    let b = slice_get(sorted, hi_idx, a);
    frac.mul_add(b - a, a)
}

/// Evaluates S3 generic `graphics::plot(x, y, ...)`, dispatching to `plot.<class>` or `plot.default`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `env_id` - Caller lexical environment ID.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// [`FlowResult`].
///
/// # Errors
/// Propagates S3 method or `plot.default` errors.
fn eval_base_plot_generic(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let first = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    if first.is_object()
        && let Some((mname, mfn, rem)) = vm.find_s3_op_or_group("plot", None, first, env_id)
    {
        let ctx = S3ActiveContext {
            generic: "plot".to_owned(),
            method_name: mname,
            remaining_classes: rem,
            forwarded_args: args.to_vec(),
            search_env: env_id,
        };
        return vm.invoke_s3_method_with_ctx(mfn, ctx);
    }
    eval_base_plot_default(vm, args, warns).map_err(EvalFlow::from)
}

/// Evaluates `graphics::plot.default(x, y = NULL, type = "p", xlim = NULL, ylim = NULL, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible `NULL`.
///
/// # Errors
/// Propagates coordinate, viewport (`E1502`), or device (`E1501`) errors.
pub(super) fn eval_base_plot_default(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    ensure_open_graphics_device(vm);
    let x_arg = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let y_opt = Vm::arg_by_tag_or_pos(args, "y", 1).and_then(non_null_arg_ref);
    let has_explicit_y = y_opt.is_some();
    let (xs, ys) = extract_xy_coords(x_arg, y_opt, warns);

    let type_str = opt_str(Vm::arg_by_tag_or_pos(args, "type", 2), "p");
    let plot_type = type_str.chars().next().unwrap_or('p');
    let log_spec = opt_str(Vm::arg_by_tag_or_pos(args, "log", 5), "");
    let x_log = log_spec.contains('x');
    let y_log = log_spec.contains('y');

    let x_lim = match Vm::arg_by_tag_or_pos(args, "xlim", 3).and_then(non_null_arg_ref) {
        Some(xl) => parse_finite_range2(xl, "xlim", warns)?,
        None => auto_data_limits(&xs, x_log),
    };
    let y_lim = match Vm::arg_by_tag_or_pos(args, "ylim", 4).and_then(non_null_arg_ref) {
        Some(yl) => parse_finite_range2(yl, "ylim", warns)?,
        None => auto_data_limits(&ys, y_log),
    };
    let asp_val = opt_f64(Vm::arg_by_tag_or_pos(args, "asp", 13), f64::NAN, warns);
    let asp_opt = asp_val.is_finite().then_some(asp_val);

    begin_auto_base_plot(vm);
    apply_plot_window(vm, x_lim, y_lim, &log_spec, asp_opt)?;

    let (def_col, def_bg, def_pch, def_cex, def_lwd, def_lty, def_ann) = vm
        .graphics_mgr
        .active_id
        .and_then(|id| vm.graphics_mgr.devices.get(&id))
        .map_or(
            (
                ColorRgba8::BLACK,
                ColorRgba8::TRANSPARENT,
                1,
                1.0,
                1.0,
                LineType::Solid,
                true,
            ),
            |d| {
                (
                    d.par.col, d.par.bg, d.par.pch, d.par.cex, d.par.lwd, d.par.lty, d.par.ann,
                )
            },
        );
    let pal = vm.graphics_mgr.palette.clone();
    let cols = colors_or_default(arg_by_tag(args, "col"), &pal, def_col, warns);
    let bgs = colors_or_default(arg_by_tag(args, "bg"), &pal, def_bg, warns);
    let pchs = parse_pchs_rval(arg_by_tag(args, "pch"), def_pch, warns);
    let cexs = opt_clamped_f64_vec(arg_by_tag(args, "cex"), def_cex, 0.05, warns);
    let lwds = opt_clamped_f64_vec(arg_by_tag(args, "lwd"), def_lwd, 0.1, warns);
    let ltys = ltys_or_default(arg_by_tag(args, "lty"), def_lty, warns);

    let _ = draw_xy_series(
        vm,
        &xs,
        &ys,
        &XySeriesStyle {
            plot_type,
            cols: &cols,
            bgs: &bgs,
            pchs: &pchs,
            cexs: &cexs,
            lwds: &lwds,
            ltys: &ltys,
        },
        "plot.default",
    );
    emit_plot_default_decorations(vm, args, has_explicit_y, def_ann, warns);
    Ok(EvalOutput::invis(RVal::Null))
}

/// Emits axes, box frame, and main/axis titles for [`eval_base_plot_default`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `has_explicit_y` - Whether `y` was supplied separately from `x`.
/// * `def_ann` - Default `par("ann")` flag.
/// * `warns` - Coercion warning collector.
fn emit_plot_default_decorations(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    has_explicit_y: bool,
    def_ann: bool,
    warns: &mut Vec<&'static str>,
) {
    let axes = opt_bool(Vm::arg_by_tag_or_pos(args, "axes", 11), true, "axes");
    let frame_plot = opt_bool(
        Vm::arg_by_tag_or_pos(args, "frame.plot", 12),
        axes,
        "frame.plot",
    );
    if axes {
        let _ = eval_base_axis(
            vm,
            &[(Some("side".to_owned()), RVal::scalar_int(RInteger::ONE))],
            warns,
        );
        let _ = eval_base_axis(
            vm,
            &[(
                Some("side".to_owned()),
                RVal::scalar_int(RInteger::from_raw_abi(2)),
            )],
            warns,
        );
    }
    if frame_plot {
        let _ = eval_base_box(vm, &[], warns);
    }
    if opt_bool(Vm::arg_by_tag_or_pos(args, "ann", 10), def_ann, "ann") {
        let mut title_args: Vec<(Option<String>, RVal)> = Vec::new();
        if let Some(m) = Vm::arg_by_tag_or_pos(args, "main", 6) {
            title_args.push((Some("main".to_owned()), m.clone()));
        }
        if let Some(s) = Vm::arg_by_tag_or_pos(args, "sub", 7) {
            title_args.push((Some("sub".to_owned()), s.clone()));
        }
        let x_lab = Vm::arg_by_tag_or_pos(args, "xlab", 8)
            .cloned()
            .unwrap_or_else(|| {
                RVal::scalar_str(if has_explicit_y { "x" } else { "Index" }.to_owned())
            });
        let y_lab = Vm::arg_by_tag_or_pos(args, "ylab", 9)
            .cloned()
            .unwrap_or_else(|| RVal::scalar_str(if has_explicit_y { "y" } else { "x" }.to_owned()));
        title_args.push((Some("xlab".to_owned()), x_lab));
        title_args.push((Some("ylab".to_owned()), y_lab));
        for extra in ["col.main", "cex.main", "font.main", "col.lab", "cex.lab"] {
            if let Some(ev) = arg_by_tag(args, extra) {
                title_args.push((Some(extra.to_owned()), ev.clone()));
            }
        }
        let _ = eval_base_title(vm, &title_args, warns);
    }
}

/// Evaluates `graphics::plot.formula(formula, data = NULL, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `env_id` - Caller lexical environment ID.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible `NULL` (or boxplot summary when `x` is categorical).
///
/// # Errors
/// Propagates formula evaluation or plotting errors.
fn eval_base_plot_formula(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let f_arg = Vm::arg_by_tag_or_pos(args, "formula", 0)
        .or_else(|| arg_by_tag(args, "x"))
        .ok_or_else(|| rt_err("'formula' is missing in plot.formula()"))?;
    let f_val = coerce_to_formula(f_arg, env_id)?;
    let mut mf_args = vec![(Some("formula".to_owned()), f_val)];
    if let Some(dv) = Vm::arg_by_tag_or_pos(args, "data", 1).and_then(non_null_arg_ref) {
        mf_args.push((Some("data".to_owned()), dv.clone()));
    }
    let (mf, spec) = build_model_frame_and_spec(vm, &mf_args, env_id)?;
    if spec.response_expr.is_none() || spec.rhs_var_exprs.is_empty() {
        return Err(rt_err("plot.formula requires 'y ~ x' formula").into());
    }
    let (cols, col_names) = as_data_frame_list(&mf).map_or((&[][..], Vec::new()), |lb| {
        let nms = lb.attrs.names.clone().unwrap_or_default();
        (lb.elems.as_slice(), nms)
    });
    let y_col = cols.first().cloned().unwrap_or(RVal::Null);
    let x_col = cols.get(1).cloned().unwrap_or(RVal::Null);
    let y_lab_def = col_names.first().cloned().flatten().unwrap_or_default();
    let x_lab_def = col_names.get(1).cloned().flatten().unwrap_or_default();

    let is_cat = x_col.typeof_str() == "character"
        || x_col
            .attrs()
            .and_then(|a| a.class.as_ref())
            .is_some_and(|cl| cl.iter().any(|c| c == "factor"));
    if is_cat {
        return eval_base_boxplot_formula(vm, args, env_id, warns);
    }
    let mut fwd = vec![(Some("x".to_owned()), x_col), (Some("y".to_owned()), y_col)];
    if arg_by_tag(args, "xlab").is_none() {
        fwd.push((Some("xlab".to_owned()), RVal::scalar_str(x_lab_def)));
    }
    if arg_by_tag(args, "ylab").is_none() {
        fwd.push((Some("ylab".to_owned()), RVal::scalar_str(y_lab_def)));
    }
    for (t_opt, v) in args {
        if let Some(t) = t_opt
            && !matches!(t.as_str(), "formula" | "data" | "x" | "y")
        {
            fwd.push((Some(t.clone()), v.clone()));
        }
    }
    eval_base_plot_default(vm, &fwd, warns).map_err(EvalFlow::from)
}

/// Evaluates `graphics::plot.lm(x, which = c(1, 2), ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible `NULL`.
///
/// # Errors
/// Propagates invalid `"lm"` object or plotting errors.
fn eval_base_plot_lm(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let lm_obj = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let fitted = list_field(lm_obj, "fitted.values")
        .cloned()
        .ok_or_else(|| rt_err("argument is not a valid 'lm' object (missing 'fitted.values')"))?;
    let resids = list_field(lm_obj, "residuals")
        .cloned()
        .ok_or_else(|| rt_err("argument is not a valid 'lm' object (missing 'residuals')"))?;
    let which_vec: Vec<i32> = Vm::arg_by_tag_or_pos(args, "which", 1)
        .and_then(non_null_arg_ref)
        .map_or_else(
            || vec![1],
            |wv| {
                as_r_int_vec(wv, warns)
                    .into_iter()
                    .filter_map(RInteger::to_finite_i32)
                    .collect()
            },
        );
    for w_code in which_vec {
        if w_code == 2 {
            let _ = eval_base_qqnorm(
                vm,
                &[
                    (Some("y".to_owned()), resids.clone()),
                    (
                        Some("main".to_owned()),
                        RVal::scalar_str("Normal Q-Q".to_owned()),
                    ),
                ],
                warns,
            )?;
            let _ = eval_base_qqline(vm, &[(Some("y".to_owned()), resids.clone())], warns)?;
        } else {
            let _ = eval_base_plot_default(
                vm,
                &[
                    (Some("x".to_owned()), fitted.clone()),
                    (Some("y".to_owned()), resids.clone()),
                    (
                        Some("xlab".to_owned()),
                        RVal::scalar_str("Fitted values".to_owned()),
                    ),
                    (
                        Some("ylab".to_owned()),
                        RVal::scalar_str("Residuals".to_owned()),
                    ),
                    (
                        Some("main".to_owned()),
                        RVal::scalar_str("Residuals vs Fitted".to_owned()),
                    ),
                ],
                warns,
            );
            let _ = eval_base_abline(
                vm,
                &[
                    (Some("h".to_owned()), scalar_f64(0.0)),
                    (
                        Some("lty".to_owned()),
                        RVal::scalar_int(RInteger::from_raw_abi(3)),
                    ),
                ],
                warns,
            );
        }
    }
    Ok(EvalOutput::invis(RVal::Null))
}

/// Computes nice evenly spaced histogram break boundaries covering `[min_v, max_v]`.
///
/// # Arguments
/// * `min_v` - Minimum sample value.
/// * `max_v` - Maximum sample value.
/// * `target_bins` - Target bin count (`>= 1`).
///
/// # Returns
/// Strictly increasing vector of `>= 2` break points covering `[min_v, max_v]`.
fn compute_hist_breaks(min_v: f64, max_v: f64, target_bins: usize) -> Vec<f64> {
    if (max_v - min_v).abs() <= 1e-12 {
        return vec![min_v - 0.5, max_v + 0.5];
    }
    let span = max_v - min_v;
    let raw_step = span / usize_to_pt_f64(target_bins.max(1));
    let mag = 10.0_f64.powf(raw_step.log10().floor());
    let norm = raw_step / mag;
    let nice_mult = if norm <= 1.4 {
        1.0
    } else if norm <= 2.8 {
        2.0
    } else if norm <= 7.0 {
        5.0
    } else {
        10.0
    };
    let step = nice_mult * mag;
    let k_start = (min_v / step).floor();
    let mut out = Vec::new();
    let mut k = k_start;
    for _ in 0..256 {
        let mut b = k * step;
        if b.abs() < 1e-12 * step {
            b = 0.0;
        }
        out.push(b);
        if b >= (-1e-12_f64).mul_add(step, max_v) {
            break;
        }
        k += 1.0;
    }
    out
}

/// Evaluates `graphics::hist(x, breaks = "Sturges", freq = NULL, probability = !freq, right = TRUE, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// S3 `"histogram"` list (invisible when `plot = TRUE`, visible when `plot = FALSE`).
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on empty `x` or invalid `breaks`.
fn eval_base_hist(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let x_val = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let mut xs: Vec<f64> = as_r_dbl_vec(x_val, warns)
        .into_iter()
        .map(RDouble::to_f64)
        .filter(|v| v.is_finite())
        .collect();
    if xs.is_empty() {
        return Err(rt_err("invalid number of 'x' observations in hist()"));
    }
    xs.sort_by(f64::total_cmp);
    let breaks = resolve_hist_breaks(&xs, Vm::arg_by_tag_or_pos(args, "breaks", 1), warns)?;

    let right = opt_bool(Vm::arg_by_tag_or_pos(args, "right", 4), true, "right");
    let n_bins = breaks.len().saturating_sub(1);
    let mut counts = vec![0_i32; n_bins];
    for &v in &xs {
        for (b_idx, c_slot) in counts.iter_mut().enumerate() {
            let hi = slice_get(&breaks, b_idx.saturating_add(1), f64::INFINITY);
            let is_last = b_idx.saturating_add(1) == n_bins;
            if is_last || if right { v <= hi } else { v < hi } {
                *c_slot = c_slot.saturating_add(1);
                break;
            }
        }
    }

    let n_f = usize_to_pt_f64(xs.len());
    let mut widths = Vec::with_capacity(n_bins);
    let mut mids = Vec::with_capacity(n_bins);
    let mut density = Vec::with_capacity(n_bins);
    for b_idx in 0..n_bins {
        let lo = slice_get(&breaks, b_idx, 0.0);
        let hi = slice_get(&breaks, b_idx.saturating_add(1), lo + 1.0);
        let w = (hi - lo).max(1e-12);
        widths.push(w);
        mids.push(f64::midpoint(lo, hi));
        density.push(f64::from(slice_get(&counts, b_idx, 0)) / (n_f * w));
    }
    let first_w = slice_get(&widths, 0, 1.0);
    let equidist = widths
        .iter()
        .all(|&w| (w - first_w).abs() <= 1e-6 * first_w);
    let freq = resolve_hist_freq_flag(args, equidist);

    let do_plot = opt_bool(arg_by_tag(args, "plot"), true, "plot");
    if do_plot {
        let heights: Vec<f64> = if freq {
            counts.iter().map(|&c| f64::from(c)).collect()
        } else {
            density.clone()
        };
        draw_hist_bars(vm, args, &breaks, &heights, freq, warns);
    }

    let hist_obj = build_classed_list(
        vec![
            (
                "breaks",
                RVal::dbl_vec(breaks.into_iter().map(RDouble::from_f64).collect()),
            ),
            (
                "counts",
                RVal::int_vec(counts.into_iter().map(RInteger::from_raw_abi).collect()),
            ),
            (
                "density",
                RVal::dbl_vec(density.into_iter().map(RDouble::from_f64).collect()),
            ),
            (
                "mids",
                RVal::dbl_vec(mids.into_iter().map(RDouble::from_f64).collect()),
            ),
            ("xname", RVal::scalar_str("x".to_owned())),
            ("equidist", RVal::scalar_bool(equidist)),
        ],
        &["histogram"],
    );
    Ok(if do_plot {
        EvalOutput::invis(hist_obj)
    } else {
        EvalOutput::vis(hist_obj)
    })
}

/// Resolves automatic (`Sturges`, `FD`, `Scott`), count, or explicit vector `breaks` for `hist()`.
///
/// # Arguments
/// * `xs` - Sorted finite sample values.
/// * `breaks_arg` - Optional `breaks` argument.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Strictly increasing break vector spanning `xs`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on unknown algorithm or invalid explicit `breaks`.
fn resolve_hist_breaks(
    xs: &[f64],
    breaks_arg: Option<&RVal>,
    warns: &mut Vec<&'static str>,
) -> RookResult<Vec<f64>> {
    let min_x = slice_get(xs, 0, 0.0);
    let max_x = slice_get(xs, xs.len().saturating_sub(1), min_x);
    let n_f = usize_to_pt_f64(xs.len());
    match breaks_arg.and_then(non_null_arg_ref) {
        None => {
            let k = (n_f.log2().ceil() + 1.0).max(1.0);
            let kb = (1_usize..=128)
                .find(|&u| usize_to_pt_f64(u) >= k)
                .unwrap_or(128);
            Ok(compute_hist_breaks(min_x, max_x, kb))
        }
        Some(bv) if bv.typeof_str() == "character" => {
            let alg = opt_str(Some(bv), "Sturges").to_ascii_lowercase();
            let k_est = match alg.as_str() {
                "sturges" => (n_f.log2().ceil() + 1.0).max(1.0),
                "fd" | "freedman-diaconis" => {
                    let iqr = (sorted_quantile(xs, 0.75) - sorted_quantile(xs, 0.25)).max(1e-9);
                    let h = 2.0 * iqr / n_f.cbrt();
                    ((max_x - min_x) / h).ceil().max(1.0)
                }
                "scott" => {
                    let mean = xs.iter().copied().sum::<f64>() / n_f;
                    let var =
                        xs.iter().map(|&v| (v - mean).powi(2)).sum::<f64>() / (n_f - 1.0).max(1.0);
                    let h = (3.49 * var.sqrt().max(1e-9)) / n_f.cbrt();
                    ((max_x - min_x) / h).ceil().max(1.0)
                }
                other => return Err(rt_err(format!("unknown hist() breaks algorithm '{other}'"))),
            };
            let kb = (1_usize..=128)
                .find(|&u| usize_to_pt_f64(u) >= k_est)
                .unwrap_or(128);
            Ok(compute_hist_breaks(min_x, max_x, kb))
        }
        Some(bv) => {
            let dbls: Vec<f64> = as_r_dbl_vec(bv, warns)
                .into_iter()
                .map(RDouble::to_f64)
                .collect();
            if dbls.len() == 1 {
                let k_req = slice_get(&dbls, 0, 5.0).round().max(1.0);
                let kb = (1_usize..=256)
                    .find(|&u| usize_to_pt_f64(u) >= k_req)
                    .unwrap_or(256);
                return Ok(compute_hist_breaks(min_x, max_x, kb));
            }
            if dbls.len() < 2
                || dbls
                    .windows(2)
                    .any(|w| slice_get(w, 1, 0.0) <= slice_get(w, 0, 0.0))
            {
                return Err(rt_err("'breaks' must be strictly increasing in hist()"));
            }
            if slice_get(&dbls, 0, f64::INFINITY) > min_x
                || slice_get(&dbls, dbls.len().saturating_sub(1), f64::NEG_INFINITY) < max_x
            {
                return Err(rt_err(
                    "some 'x' not counted; maybe 'breaks' do not span range of 'x'",
                ));
            }
            Ok(dbls)
        }
    }
}

/// Resolves the `freq` vs `probability` mode for `hist()`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `equidist` - Whether histogram bins are equidistant.
///
/// # Returns
/// `true` when plotting raw frequencies, `false` for density.
fn resolve_hist_freq_flag(args: &[(Option<String>, RVal)], equidist: bool) -> bool {
    Vm::arg_by_tag_or_pos(args, "freq", 2)
        .and_then(non_null_arg_ref)
        .map_or_else(
            || {
                Vm::arg_by_tag_or_pos(args, "probability", 3)
                    .and_then(non_null_arg_ref)
                    .map_or(equidist, |pv| !opt_bool(Some(pv), !equidist, "probability"))
            },
            |fv| opt_bool(Some(fv), equidist, "freq"),
        )
}

/// Renders histogram bars, axes, and titles onto the active page.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `breaks` - Bin boundary vector.
/// * `heights` - Per-bin bar heights (counts or density).
/// * `freq` - `true` for `"Frequency"`, `false` for `"Density"` Y label.
/// * `warns` - Coercion warning collector.
fn draw_hist_bars(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    breaks: &[f64],
    heights: &[f64],
    freq: bool,
    warns: &mut Vec<&'static str>,
) {
    begin_auto_base_plot(vm);
    let n_bins = heights.len();
    let max_h = heights.iter().copied().fold(1.0_f64, f64::max);
    let x_lim = opt_range2(
        arg_by_tag(args, "xlim"),
        [slice_get(breaks, 0, 0.0), slice_get(breaks, n_bins, 1.0)],
        warns,
    );
    let y_lim = opt_range2(arg_by_tag(args, "ylim"), [0.0, max_h * 1.05], warns);
    let vp = setup_auto_linear_window_and_vp(vm, x_lim, y_lim, None, false);
    let pal = vm.graphics_mgr.palette.clone();
    let def_fill = ColorRgba8::rgb(211, 211, 211);
    let fills = colors_or_default(arg_by_tag(args, "col"), &pal, def_fill, warns);
    let borders = colors_or_default(arg_by_tag(args, "border"), &pal, ColorRgba8::BLACK, warns);

    for b_idx in 0..n_bins {
        let x0 = vp.native_x_to_pt(slice_get(breaks, b_idx, 0.0));
        let x1 = vp.native_x_to_pt(slice_get(breaks, b_idx.saturating_add(1), 1.0));
        let y0 = vp.native_y_to_pt(0.0);
        let y1 = vp.native_y_to_pt(slice_get(heights, b_idx, 0.0));
        let fc = slice_cycle(&fills, b_idx, def_fill);
        let bc = slice_cycle(&borders, b_idx, ColorRgba8::BLACK);
        push_prim_open(
            vm,
            ScenePrimitive::Rect {
                x: x0.min(x1),
                y: y0.min(y1),
                width: (x1 - x0).abs(),
                height: (y1 - y0).abs(),
                fill: (!fc.is_transparent()).then_some(fc),
                stroke: (!bc.is_transparent()).then_some(bc),
                lwd: 1.0,
                lty: LineType::Solid,
            },
        );
    }
    if opt_bool(arg_by_tag(args, "axes"), true, "axes") {
        let _ = eval_base_axis(
            vm,
            &[(Some("side".to_owned()), RVal::scalar_int(RInteger::ONE))],
            warns,
        );
        let _ = eval_base_axis(
            vm,
            &[(
                Some("side".to_owned()),
                RVal::scalar_int(RInteger::from_raw_abi(2)),
            )],
            warns,
        );
    }
    let main_val = arg_by_tag(args, "main")
        .cloned()
        .unwrap_or_else(|| RVal::scalar_str("Histogram of x".to_owned()));
    let x_lab_val = arg_by_tag(args, "xlab")
        .cloned()
        .unwrap_or_else(|| RVal::scalar_str("x".to_owned()));
    let y_lab_val = arg_by_tag(args, "ylab")
        .cloned()
        .unwrap_or_else(|| RVal::scalar_str(if freq { "Frequency" } else { "Density" }.to_owned()));
    let _ = eval_base_title(
        vm,
        &[
            (Some("main".to_owned()), main_val),
            (Some("xlab".to_owned()), x_lab_val),
            (Some("ylab".to_owned()), y_lab_val),
        ],
        warns,
    );
}
