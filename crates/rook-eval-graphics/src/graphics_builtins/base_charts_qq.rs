// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 1D comparison and Q-Q diagnostic charts (`dotchart`, `stripchart`, `qqnorm`, `qqline`, `qqplot`).

use super::axes_legend_text::{eval_base_axis, eval_base_box, eval_base_title};
use super::base_annotations::eval_base_abline;
use super::base_highlevel::{eval_base_plot_default, sorted_quantile};
use super::par_layout::apply_plot_window;
use super::scene_helpers::{
    XySeriesStyle, begin_auto_base_plot, draw_xy_series, push_prim_open,
    setup_auto_linear_window_and_vp,
};
use super::{
    arg_by_tag, as_r_dbl_vec, auto_data_limits, build_classed_list, colors_or_default, opt_bool,
    opt_f64, opt_str, parse_pchs_rval, scalar_f64, slice_get,
};
use rook_core::{ProbScale, RDouble, RInteger, TailSide};
use rook_error::RookResult;
use rook_eval_core::value::{EvalOutput, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_graphics::{ColorRgba8, LineEnd, LineJoin, LineType, ScenePrimitive, usize_to_pt_f64};
use rook_rt_stats::qnorm;

/// Returns `true` when `name` is `dotchart`, `stripchart`, `qqnorm`, `qqline`, or `qqplot`.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` if `name` is handled by `base_charts_qq`.
#[inline]
pub(super) fn is_chart_qq_builtin(name: &str) -> bool {
    matches!(
        name,
        "dotchart" | "stripchart" | "qqnorm" | "qqline" | "qqplot"
    )
}

/// Dispatches `dotchart`, `stripchart`, `qqnorm`, `qqline`, and `qqplot`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin function name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Builtin [`EvalOutput`].
///
/// # Errors
/// Propagates empty observation vector or plotting errors.
pub(super) fn eval_chart_qq_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    match name {
        "dotchart" => eval_base_dotchart(vm, args, warns),
        "stripchart" => Ok(eval_base_stripchart(vm, args, warns)),
        "qqnorm" => eval_base_qqnorm(vm, args, warns),
        "qqline" => eval_base_qqline(vm, args, warns),
        _ => eval_base_qqplot(vm, args, warns),
    }
}

/// Computes R's `ppoints(n, a)` Blom/uniform plotting positions in `(0, 1)`.
///
/// # Arguments
/// * `n` - Sample size (`>= 1`).
///
/// # Returns
/// Vector of `n` theoretical probability positions.
fn compute_ppoints(n: usize) -> Vec<f64> {
    let a = if n <= 10 { 0.375 } else { 0.5 };
    let nf = usize_to_pt_f64(n);
    let denom = (-2.0_f64).mul_add(a, nf + 1.0);
    (1..=n)
        .map(|i| ((usize_to_pt_f64(i) - a) / denom).clamp(1e-9, 1.0 - 1e-9))
        .collect()
}

/// Evaluates `qqnorm(y, ylim, main = "Normal Q-Q Plot", xlab = "Theoretical Quantiles", ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `list(x = theoretical_q, y = sample_y)` (invisible when `plot.it = TRUE`).
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] when `y` has no finite observations.
pub(super) fn eval_base_qqnorm(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let y_arg = Vm::arg_by_tag_or_pos(args, "y", 0).unwrap_or(&RVal::Null);
    let raw_y: Vec<f64> = as_r_dbl_vec(y_arg, warns)
        .into_iter()
        .map(RDouble::to_f64)
        .filter(|v| v.is_finite())
        .collect();
    if raw_y.is_empty() {
        return Err(rt_err("'y' is empty or has only NAs in qqnorm()"));
    }
    let mut idx_pairs: Vec<(usize, f64)> = raw_y.iter().copied().enumerate().collect();
    idx_pairs.sort_by(|a, b| a.1.total_cmp(&b.1));
    let ppts = compute_ppoints(idx_pairs.len());
    let mut orig_qs: Vec<(usize, f64)> = idx_pairs
        .iter()
        .enumerate()
        .map(|(rank_i, &(orig_i, _))| {
            let p = slice_get(&ppts, rank_i, 0.5);
            (
                orig_i,
                qnorm(p, 0.0, 1.0, TailSide::Lower, ProbScale::Linear),
            )
        })
        .collect();
    orig_qs.sort_by_key(|&(orig_i, _)| orig_i);

    let plot_it = opt_bool(arg_by_tag(args, "plot.it"), true, "plot.it");
    let x_rv = RVal::dbl_vec(
        orig_qs
            .into_iter()
            .map(|(_, q)| RDouble::from_f64(q))
            .collect(),
    );
    let y_rv = RVal::dbl_vec(raw_y.into_iter().map(RDouble::from_f64).collect());
    if plot_it {
        let main_v = arg_by_tag(args, "main")
            .cloned()
            .unwrap_or_else(|| RVal::scalar_str("Normal Q-Q Plot".to_owned()));
        let x_lab_v = arg_by_tag(args, "xlab")
            .cloned()
            .unwrap_or_else(|| RVal::scalar_str("Theoretical Quantiles".to_owned()));
        let y_lab_v = arg_by_tag(args, "ylab")
            .cloned()
            .unwrap_or_else(|| RVal::scalar_str("Sample Quantiles".to_owned()));
        let mut fwd = vec![
            (Some("x".to_owned()), x_rv.clone()),
            (Some("y".to_owned()), y_rv.clone()),
            (Some("main".to_owned()), main_v),
            (Some("xlab".to_owned()), x_lab_v),
            (Some("ylab".to_owned()), y_lab_v),
        ];
        for k in ["col", "pch", "cex", "ylim", "xlim"] {
            if let Some(v) = arg_by_tag(args, k) {
                fwd.push((Some(k.to_owned()), v.clone()));
            }
        }
        let _ = eval_base_plot_default(vm, &fwd, warns);
    }
    let res = build_classed_list(vec![("x", x_rv), ("y", y_rv)], &[]);
    Ok(if plot_it {
        EvalOutput::invis(res)
    } else {
        EvalOutput::vis(res)
    })
}

/// Evaluates `qqline(y, probs = c(0.25, 0.75), ...)`.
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
/// Propagates `< 2` observation or `abline` errors.
pub(super) fn eval_base_qqline(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let y_arg = Vm::arg_by_tag_or_pos(args, "y", 0).unwrap_or(&RVal::Null);
    let mut ys: Vec<f64> = as_r_dbl_vec(y_arg, warns)
        .into_iter()
        .map(RDouble::to_f64)
        .filter(|v| v.is_finite())
        .collect();
    if ys.len() < 2 {
        return Err(rt_err("'y' must have at least 2 finite values in qqline()"));
    }
    ys.sort_by(f64::total_cmp);
    let y_q1 = sorted_quantile(&ys, 0.25);
    let y_q3 = sorted_quantile(&ys, 0.75);
    let x_q1 = qnorm(0.25, 0.0, 1.0, TailSide::Lower, ProbScale::Linear);
    let x_q3 = qnorm(0.75, 0.0, 1.0, TailSide::Lower, ProbScale::Linear);
    let slope = (y_q3 - y_q1) / (x_q3 - x_q1);
    let intercept = (-slope).mul_add(x_q1, y_q1);
    let mut fwd = vec![
        (Some("a".to_owned()), scalar_f64(intercept)),
        (Some("b".to_owned()), scalar_f64(slope)),
    ];
    for k in ["col", "lty", "lwd"] {
        if let Some(v) = arg_by_tag(args, k) {
            fwd.push((Some(k.to_owned()), v.clone()));
        }
    }
    eval_base_abline(vm, &fwd, warns)
}

/// Evaluates `qqplot(x, y, plot.it = TRUE, xlab = "x", ylab = "y", ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `list(x = sx, y = sy)` (invisible when `plot.it = TRUE`).
///
/// # Errors
/// Propagates empty vector or plotting errors.
fn eval_base_qqplot(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let mut sx: Vec<f64> = as_r_dbl_vec(
        Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null),
        warns,
    )
    .into_iter()
    .map(RDouble::to_f64)
    .filter(|v| v.is_finite())
    .collect();
    let mut sy: Vec<f64> = as_r_dbl_vec(
        Vm::arg_by_tag_or_pos(args, "y", 1).unwrap_or(&RVal::Null),
        warns,
    )
    .into_iter()
    .map(RDouble::to_f64)
    .filter(|v| v.is_finite())
    .collect();
    if sx.is_empty() || sy.is_empty() {
        return Err(rt_err("'x' and 'y' must be non-empty in qqplot()"));
    }
    sx.sort_by(f64::total_cmp);
    sy.sort_by(f64::total_cmp);
    let n = sx.len().min(sy.len());
    let qx: Vec<RDouble> = (0..n)
        .map(|i| {
            let p = if n <= 1 {
                0.5
            } else {
                usize_to_pt_f64(i) / usize_to_pt_f64(n.saturating_sub(1))
            };
            RDouble::from_f64(sorted_quantile(&sx, p))
        })
        .collect();
    let qy: Vec<RDouble> = (0..n)
        .map(|i| {
            let p = if n <= 1 {
                0.5
            } else {
                usize_to_pt_f64(i) / usize_to_pt_f64(n.saturating_sub(1))
            };
            RDouble::from_f64(sorted_quantile(&sy, p))
        })
        .collect();
    let plot_it = opt_bool(arg_by_tag(args, "plot.it"), true, "plot.it");
    let x_rv = RVal::dbl_vec(qx);
    let y_rv = RVal::dbl_vec(qy);
    if plot_it {
        let _ = eval_base_plot_default(
            vm,
            &[
                (Some("x".to_owned()), x_rv.clone()),
                (Some("y".to_owned()), y_rv.clone()),
                (
                    Some("xlab".to_owned()),
                    arg_by_tag(args, "xlab")
                        .cloned()
                        .unwrap_or_else(|| RVal::scalar_str("x".to_owned())),
                ),
                (
                    Some("ylab".to_owned()),
                    arg_by_tag(args, "ylab")
                        .cloned()
                        .unwrap_or_else(|| RVal::scalar_str("y".to_owned())),
                ),
            ],
            warns,
        );
    }
    let res = build_classed_list(vec![("x", x_rv), ("y", y_rv)], &[]);
    Ok(if plot_it {
        EvalOutput::invis(res)
    } else {
        EvalOutput::vis(res)
    })
}

/// Evaluates `graphics::dotchart(x, labels = NULL, main = NULL, xlab = NULL, pch = 21, col, ...)`.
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
/// Propagates empty `x` or plotting errors.
fn eval_base_dotchart(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let x_arg = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let xs: Vec<f64> = as_r_dbl_vec(x_arg, warns)
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    if xs.is_empty() {
        return Err(rt_err(
            "'x' must be a non-empty numeric vector in dotchart()",
        ));
    }
    let n = xs.len();
    let ys: Vec<f64> = (1..=n).map(usize_to_pt_f64).collect();
    let labels_opt = Vm::arg_by_tag_or_pos(args, "labels", 1)
        .cloned()
        .or_else(|| {
            x_arg
                .attrs()
                .and_then(|a| a.names.clone())
                .map(RVal::chr_vec)
        });

    begin_auto_base_plot(vm);
    let x_lim = auto_data_limits(&xs, false);
    let y_lim = [0.5, usize_to_pt_f64(n) + 0.5];
    let vp = setup_auto_linear_window_and_vp(vm, x_lim, y_lim, None, false);
    for &yv in &ys {
        let py = vp.native_y_to_pt(yv);
        push_prim_open(
            vm,
            ScenePrimitive::Polyline {
                points: vec![(vp.left_pt, py), (vp.left_pt + vp.width_pt, py)],
                stroke: ColorRgba8::rgb(190, 190, 190),
                lwd: 0.8,
                lty: LineType::Dotted,
                lend: LineEnd::Round,
                ljoin: LineJoin::Round,
            },
        );
    }
    let pal = vm.graphics_mgr.palette.clone();
    let cols = colors_or_default(arg_by_tag(args, "col"), &pal, ColorRgba8::BLACK, warns);
    let pchs = parse_pchs_rval(arg_by_tag(args, "pch"), 21, warns);
    let _ = draw_xy_series(
        vm,
        &xs,
        &ys,
        &XySeriesStyle {
            plot_type: 'p',
            cols: &cols,
            bgs: &[ColorRgba8::WHITE],
            pchs: &pchs,
            cexs: &[1.0],
            lwds: &[1.0],
            ltys: &[LineType::Solid],
        },
        "dotchart",
    );
    let _ = eval_base_axis(
        vm,
        &[(Some("side".to_owned()), RVal::scalar_int(RInteger::ONE))],
        warns,
    );
    if let Some(lv) = labels_opt {
        let _ = eval_base_axis(
            vm,
            &[
                (
                    Some("side".to_owned()),
                    RVal::scalar_int(RInteger::from_raw_abi(2)),
                ),
                (
                    Some("at".to_owned()),
                    RVal::dbl_vec(ys.into_iter().map(RDouble::from_f64).collect()),
                ),
                (Some("labels".to_owned()), lv),
                (
                    Some("las".to_owned()),
                    RVal::scalar_int(RInteger::from_raw_abi(2)),
                ),
            ],
            warns,
        );
    }
    let _ = eval_base_box(vm, &[], warns);
    let mut t_args = Vec::new();
    for k in ["main", "xlab"] {
        if let Some(v) = arg_by_tag(args, k) {
            t_args.push((Some(k.to_owned()), v.clone()));
        }
    }
    if !t_args.is_empty() {
        let _ = eval_base_title(vm, &t_args, warns);
    }
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `graphics::stripchart(x, method = "overplot", jitter = 0.1, vertical = FALSE, pch = 0, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible `NULL`.
fn eval_base_stripchart(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> EvalOutput {
    let x_arg = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let groups: Vec<Vec<f64>> = if let RVal::List(lb) = x_arg {
        lb.elems
            .iter()
            .map(|elem| {
                as_r_dbl_vec(elem, warns)
                    .into_iter()
                    .map(RDouble::to_f64)
                    .filter(|v| v.is_finite())
                    .collect()
            })
            .collect()
    } else {
        vec![
            as_r_dbl_vec(x_arg, warns)
                .into_iter()
                .map(RDouble::to_f64)
                .filter(|v| v.is_finite())
                .collect(),
        ]
    };
    let vertical = opt_bool(arg_by_tag(args, "vertical"), false, "vertical");
    let (all_vals, pts_x, pts_y) = compute_stripchart_points(vm, &groups, args, vertical, warns);

    begin_auto_base_plot(vm);
    let val_lim = auto_data_limits(&all_vals, false);
    let grp_lim = [0.5, usize_to_pt_f64(groups.len().max(1)) + 0.5];
    let (x_lim, y_lim) = if vertical {
        (grp_lim, val_lim)
    } else {
        (val_lim, grp_lim)
    };
    let _ = apply_plot_window(vm, x_lim, y_lim, "", None);
    let pal = vm.graphics_mgr.palette.clone();
    let cols = colors_or_default(arg_by_tag(args, "col"), &pal, ColorRgba8::BLACK, warns);
    let pchs = parse_pchs_rval(arg_by_tag(args, "pch"), 0, warns);
    let _ = draw_xy_series(
        vm,
        &pts_x,
        &pts_y,
        &XySeriesStyle {
            plot_type: 'p',
            cols: &cols,
            bgs: &[ColorRgba8::TRANSPARENT],
            pchs: &pchs,
            cexs: &[1.0],
            lwds: &[1.0],
            ltys: &[LineType::Solid],
        },
        "stripchart",
    );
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
    let _ = eval_base_box(vm, &[], warns);
    EvalOutput::invis(RVal::Null)
}

/// Computes `(all_vals, pts_x, pts_y)` applying `"overplot"`, `"jitter"`, or `"stack"` offsets.
///
/// # Arguments
/// * `vm` - Active [`Vm`] (used for deterministic RNG draws when `method == "jitter"`).
/// * `groups` - Per-group finite observation vectors.
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `vertical` - Whether groups are arranged horizontally (`vertical = TRUE`).
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `(all_vals, pts_x, pts_y)` vectors.
fn compute_stripchart_points(
    vm: &mut Vm,
    groups: &[Vec<f64>],
    args: &[(Option<String>, RVal)],
    vertical: bool,
    warns: &mut Vec<&'static str>,
) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    let method = opt_str(Vm::arg_by_tag_or_pos(args, "method", 1), "overplot").to_ascii_lowercase();
    let jitter = opt_f64(Vm::arg_by_tag_or_pos(args, "jitter", 2), 0.1, warns);
    let mut all_vals = Vec::new();
    let mut pts_x = Vec::new();
    let mut pts_y = Vec::new();
    for (gi, grp) in groups.iter().enumerate() {
        let base_g = usize_to_pt_f64(gi.saturating_add(1));
        for (vi, &val) in grp.iter().enumerate() {
            all_vals.push(val);
            let delta = match method.as_str() {
                "jitter" => vm.rng.next_unit_open_f64().mul_add(2.0, -1.0) * jitter,
                "stack" => {
                    let dup_cnt = grp
                        .iter()
                        .take(vi)
                        .filter(|&&prev| (prev - val).abs() <= 1e-9)
                        .count();
                    usize_to_pt_f64(dup_cnt) * 0.08
                }
                _ => 0.0,
            };
            if vertical {
                pts_x.push(base_g + delta);
                pts_y.push(val);
            } else {
                pts_x.push(val);
                pts_y.push(base_g + delta);
            }
        }
    }
    (all_vals, pts_x, pts_y)
}
