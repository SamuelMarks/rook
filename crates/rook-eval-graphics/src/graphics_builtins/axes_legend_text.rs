// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Base `axis()`, `Axis()`, `box()`, `grid()`, `title()`, `mtext()`, and tick formatters.

pub(super) use super::plotmath_legend_text::{
    LabelStyle, PlotLabel, build_label_primitive, parse_labels_rval,
};
pub(super) use super::titles_margins::{eval_base_mtext, eval_base_title};

use super::par_layout::prepare_base_viewport_and_clip;
use super::scene_helpers::{active_par_snapshot, push_prim_open};
use super::{
    arg_by_tag, as_r_dbl_vec, as_r_int_vec, colors_or_default, ltys_or_default, non_null_arg_ref,
    opt_bool, opt_f64, opt_str, slice_get,
};
use rook_core::{RDouble, RInteger};
use rook_error::RookResult;
use rook_eval_core::coerce::to_int_vec;
use rook_eval_core::value::{EvalFlow, EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::{S3ActiveContext, Vm};
use rook_rt_graphics::{
    ColorRgba8, FontFace, LineEnd, LineJoin, LineType, ScenePrimitive, ViewportTransform,
    usize_to_pt_f64,
};

/// Resolved styling and layout parameters for [`eval_base_axis`].
struct AxisRenderSpec {
    /// Side index in `1..=4`.
    side: i32,
    /// Whether tick marks and spine are drawn.
    draw_tick: bool,
    /// Whether tick labels are drawn.
    draw_labels: bool,
    /// Spine color.
    line_col: ColorRgba8,
    /// Tick mark color.
    tick_col: ColorRgba8,
    /// Label text color.
    lbl_col: ColorRgba8,
    /// Stroke width in points.
    lwd: f64,
    /// Tick length in points.
    tick_len_pt: f64,
    /// Tick-label offset in points.
    lbl_gap_pt: f64,
    /// Effective label font size in points.
    font_size_pt: f64,
    /// Axis label font face.
    font_axis: FontFace,
    /// Font family name.
    family: String,
    /// `par("las")` orientation mode (`0..=3`).
    las: i32,
    /// Line cap style.
    lend: LineEnd,
    /// Line join style.
    ljoin: LineJoin,
}

/// Returns `true` when `name` is an axis, box, grid, title, or mtext builtin.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` if `name` is handled by `axes_legend_text`.
#[inline]
pub(super) fn is_axes_text_builtin(name: &str) -> bool {
    matches!(name, "axis" | "Axis" | "box" | "grid" | "title" | "mtext")
}

/// Dispatches `axis`, `Axis`, `box`, `grid`, `title`, and `mtext`.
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
/// Propagates `E1501`, invalid `side`/`which`, or S3 dispatch errors.
pub(super) fn eval_axes_text_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    match name {
        "axis" => eval_base_axis(vm, args, warns).map_err(EvalFlow::from),
        "Axis" => eval_base_axis_generic(vm, args, env_id, warns),
        "box" => eval_base_box(vm, args, warns).map_err(EvalFlow::from),
        "grid" => eval_base_grid_lines(vm, args, warns).map_err(EvalFlow::from),
        "title" => eval_base_title(vm, args, warns).map_err(EvalFlow::from),
        _ => eval_base_mtext(vm, args, warns).map_err(EvalFlow::from),
    }
}

/// Computes Wilkinson/Heckbert nice axis tick locations (`pretty(lo..hi, n = target_n)`).
///
/// # Arguments
/// * `lo` - Axis lower bound.
/// * `hi` - Axis upper bound.
/// * `target_n` - Desired approximate tick count.
///
/// # Returns
/// Sorted nice tick coordinates inside `[min(lo, hi), max(lo, hi)]`.
pub(super) fn compute_pretty_ticks(lo: f64, hi: f64, target_n: usize) -> Vec<f64> {
    let min_v = lo.min(hi);
    let max_v = lo.max(hi);
    let span = max_v - min_v;
    if !(1e-15..f64::INFINITY).contains(&span) {
        return vec![min_v];
    }
    let raw_step = span / usize_to_pt_f64(target_n.max(2));
    let mag = 10.0_f64.powf(raw_step.log10().floor());
    let norm = raw_step / mag;
    let nice_mult = if norm < 1.5 {
        1.0
    } else if norm < 3.5 {
        2.0
    } else if norm < 7.5 {
        5.0
    } else {
        10.0
    };
    let step = nice_mult * mag;
    let first_k = (min_v / step).ceil();
    let last_k = (max_v / step).floor();
    let mut ticks = Vec::new();
    let mut k = first_k;
    for _ in 0..64 {
        if k > last_k + 1e-9 {
            break;
        }
        let mut val = k * step;
        if val.abs() < 1e-12 * step {
            val = 0.0;
        }
        ticks.push(val);
        k += 1.0;
    }
    ticks
}

/// Formats a numeric tick label compactly without trailing `.0000`.
///
/// # Arguments
/// * `val` - Tick coordinate value.
///
/// # Returns
/// Formatted tick string.
pub(super) fn format_tick_num(val: f64) -> String {
    if val == 0.0 {
        return "0".to_owned();
    }
    let abs_v = val.abs();
    if !(1e-4..1e6).contains(&abs_v) {
        return format!("{val:.2e}");
    }
    let rounded = (val * 1e6).round() / 1e6;
    let s = format!("{rounded:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Evaluates S3 generic `graphics::Axis(x = NULL, at = NULL, ..., side, labels = NULL)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `env_id` - Caller lexical environment ID.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible numeric vector of tick positions.
///
/// # Errors
/// Propagates S3 method or `axis()` errors.
fn eval_base_axis_generic(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    if let Some(xv) = Vm::arg_by_tag_or_pos(args, "x", 0).and_then(non_null_arg_ref)
        && xv.is_object()
        && let Some((mname, mfn, rem)) = vm.find_s3_op_or_group("Axis", None, xv, env_id)
    {
        let ctx = S3ActiveContext {
            generic: "Axis".to_owned(),
            method_name: mname,
            remaining_classes: rem,
            forwarded_args: args.to_vec(),
            search_env: env_id,
        };
        return vm.invoke_s3_method_with_ctx(mfn, ctx);
    }
    let mut fwd = Vec::new();
    if let Some(sv) = Vm::arg_by_tag_or_pos(args, "side", 2) {
        fwd.push((Some("side".to_owned()), sv.clone()));
    }
    if let Some(av) = Vm::arg_by_tag_or_pos(args, "at", 1) {
        fwd.push((Some("at".to_owned()), av.clone()));
    }
    if let Some(lv) = Vm::arg_by_tag_or_pos(args, "labels", 3) {
        fwd.push((Some("labels".to_owned()), lv.clone()));
    }
    eval_base_axis(vm, &fwd, warns).map_err(EvalFlow::from)
}

/// Evaluates `graphics::axis(side, at = NULL, labels = TRUE, tick = TRUE, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible numeric vector of tick positions `at`.
///
/// # Errors
/// Propagates `E1501` or invalid `side` errors.
pub(super) fn eval_base_axis(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let side = Vm::arg_by_tag_or_pos(args, "side", 0)
        .and_then(|v| to_int_vec(v, warns).ok())
        .and_then(|iv| iv.first().copied())
        .and_then(RInteger::to_finite_i32)
        .ok_or_else(|| rt_err("invalid 'side' in axis()"))?;
    if !(1..=4).contains(&side) {
        return Err(rt_err(format!(
            "'side' must be in 1:4 in axis() (got {side})"
        )));
    }
    let vp = prepare_base_viewport_and_clip(vm, "axis", true)?;
    let ticks = resolve_axis_ticks(args, &vp, side == 1 || side == 3, warns);

    let mut draw_labels = true;
    let mut custom_labels: Vec<PlotLabel> = Vec::new();
    if let Some(lv) = Vm::arg_by_tag_or_pos(args, "labels", 2).and_then(non_null_arg_ref) {
        if lv.typeof_str() == "logical" {
            draw_labels = opt_bool(Some(lv), true, "labels");
        } else {
            custom_labels = parse_labels_rval(Some(lv));
        }
    }
    let spec = build_axis_render_spec(vm, args, side, draw_labels, warns);
    emit_axis_primitives(vm, &vp, &ticks, &custom_labels, &spec);

    Ok(EvalOutput::invis(RVal::dbl_vec(
        ticks.into_iter().map(RDouble::from_f64).collect(),
    )))
}

/// Resolves automatic or user-supplied finite tick positions for `axis()`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `vp` - Active [`ViewportTransform`].
/// * `is_horiz` - `true` for bottom/top axes (`1`/`3`), `false` for left/right (`2`/`4`).
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Finite tick coordinates in user data space.
fn resolve_axis_ticks(
    args: &[(Option<String>, RVal)],
    vp: &ViewportTransform,
    is_horiz: bool,
    warns: &mut Vec<&'static str>,
) -> Vec<f64> {
    Vm::arg_by_tag_or_pos(args, "at", 1)
        .and_then(non_null_arg_ref)
        .map_or_else(
            || {
                let (scale, is_log) = if is_horiz {
                    (vp.xscale, vp.xlog)
                } else {
                    (vp.yscale, vp.ylog)
                };
                let raw = compute_pretty_ticks(scale[0], scale[1], 5);
                if is_log {
                    raw.into_iter().map(|p| 10.0_f64.powf(p)).collect()
                } else {
                    raw
                }
            },
            |av| {
                as_r_dbl_vec(av, warns)
                    .into_iter()
                    .map(RDouble::to_f64)
                    .filter(|v| v.is_finite())
                    .collect()
            },
        )
}

/// Collects `par()` defaults and argument overrides into an [`AxisRenderSpec`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `side` - Axis side (`1..=4`).
/// * `draw_labels` - Whether tick labels are enabled.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Populated [`AxisRenderSpec`].
fn build_axis_render_spec(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    side: i32,
    draw_labels: bool,
    warns: &mut Vec<&'static str>,
) -> AxisRenderSpec {
    let ps_snap = active_par_snapshot(vm);
    let pal = &vm.graphics_mgr.palette;
    let line_col = slice_get(
        &colors_or_default(arg_by_tag(args, "col"), pal, ps_snap.fg, warns),
        0,
        ps_snap.fg,
    );
    let tick_col = slice_get(
        &colors_or_default(arg_by_tag(args, "col.ticks"), pal, line_col, warns),
        0,
        line_col,
    );
    let lbl_col = slice_get(
        &colors_or_default(arg_by_tag(args, "col.axis"), pal, ps_snap.col_axis, warns),
        0,
        ps_snap.col_axis,
    );
    let lwd = opt_f64(arg_by_tag(args, "lwd"), 1.0, warns).max(0.1);
    let cex_axis = opt_f64(arg_by_tag(args, "cex.axis"), ps_snap.cex_axis, warns).max(0.05);
    let las = arg_by_tag(args, "las")
        .and_then(|v| to_int_vec(v, warns).ok())
        .and_then(|iv| iv.first().copied())
        .and_then(RInteger::to_finite_i32)
        .unwrap_or(ps_snap.las);
    let lh = 1.2 * ps_snap.ps * ps_snap.cex;
    let tick_len_pt = (-ps_snap.tcl * lh).max(2.0);
    let lbl_gap_pt = (ps_snap.mgp[1] * lh).max(tick_len_pt + 3.0);
    AxisRenderSpec {
        side,
        draw_tick: opt_bool(Vm::arg_by_tag_or_pos(args, "tick", 3), true, "tick"),
        draw_labels,
        line_col,
        tick_col,
        lbl_col,
        lwd,
        tick_len_pt,
        lbl_gap_pt,
        font_size_pt: ps_snap.ps * ps_snap.cex * cex_axis,
        font_axis: ps_snap.font_axis,
        family: ps_snap.family,
        las,
        lend: ps_snap.lend,
        ljoin: ps_snap.ljoin,
    }
}

/// Emits spine, tick marks, and tick labels for `axis()` onto the active page.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `vp` - Active [`ViewportTransform`].
/// * `ticks` - Finite tick coordinates.
/// * `custom_labels` - Optional custom label slice.
/// * `spec` - [`AxisRenderSpec`] styling parameters.
fn emit_axis_primitives(
    vm: &mut Vm,
    vp: &ViewportTransform,
    ticks: &[f64],
    custom_labels: &[PlotLabel],
    spec: &AxisRenderSpec,
) {
    if spec.draw_tick && !ticks.is_empty() {
        let first_t = slice_get(ticks, 0, 0.0);
        let last_t = slice_get(ticks, ticks.len().saturating_sub(1), first_t);
        let spine = match spec.side {
            1 => vec![
                (vp.native_x_to_pt(first_t), vp.top_pt + vp.height_pt),
                (vp.native_x_to_pt(last_t), vp.top_pt + vp.height_pt),
            ],
            3 => vec![
                (vp.native_x_to_pt(first_t), vp.top_pt),
                (vp.native_x_to_pt(last_t), vp.top_pt),
            ],
            2 => vec![
                (vp.left_pt, vp.native_y_to_pt(first_t)),
                (vp.left_pt, vp.native_y_to_pt(last_t)),
            ],
            _ => vec![
                (vp.left_pt + vp.width_pt, vp.native_y_to_pt(first_t)),
                (vp.left_pt + vp.width_pt, vp.native_y_to_pt(last_t)),
            ],
        };
        push_prim_open(
            vm,
            ScenePrimitive::Polyline {
                points: spine,
                stroke: spec.line_col,
                lwd: spec.lwd,
                lty: LineType::Solid,
                lend: spec.lend,
                ljoin: spec.ljoin,
            },
        );
    }

    for (idx, &tv) in ticks.iter().enumerate() {
        let lbl = custom_labels
            .get(idx)
            .cloned()
            .unwrap_or_else(|| PlotLabel::Text(format_tick_num(tv)));
        emit_single_axis_tick(vm, vp, tv, &lbl, spec);
    }
}

/// Resolved `(tick_start, tick_end, label_x, label_y, h_adj, rot_deg)` geometry for an axis tick.
type AxisTickGeom = ((f64, f64), (f64, f64), f64, f64, f64, f64);

/// Computes the tick segment and label anchor geometry for `tv` on `spec.side`.
///
/// # Arguments
/// * `vp` - Active [`ViewportTransform`].
/// * `tv` - Tick coordinate in user space.
/// * `spec` - [`AxisRenderSpec`] styling parameters.
///
/// # Returns
/// `Some(AxisTickGeom)` when the mapped screen coordinate is finite, else `None`.
fn compute_axis_tick_geom(
    vp: &ViewportTransform,
    tv: f64,
    spec: &AxisRenderSpec,
) -> Option<AxisTickGeom> {
    match spec.side {
        1 => {
            let px = vp.native_x_to_pt(tv);
            if !px.is_finite() {
                return None;
            }
            let py = vp.top_pt + vp.height_pt;
            let rot = if spec.las == 2 || spec.las == 3 {
                90.0
            } else {
                0.0
            };
            let h_adj = if rot > 0.0 { 1.0 } else { 0.5 };
            Some((
                (px, py),
                (px, py + spec.tick_len_pt),
                px,
                py + spec.lbl_gap_pt,
                h_adj,
                rot,
            ))
        }
        3 => {
            let px = vp.native_x_to_pt(tv);
            if !px.is_finite() {
                return None;
            }
            let py = vp.top_pt;
            let rot = if spec.las == 2 || spec.las == 3 {
                90.0
            } else {
                0.0
            };
            let h_adj = if rot > 0.0 { 0.0 } else { 0.5 };
            Some((
                (px, py),
                (px, py - spec.tick_len_pt),
                px,
                (py - spec.lbl_gap_pt).max(4.0),
                h_adj,
                rot,
            ))
        }
        2 => {
            let py = vp.native_y_to_pt(tv);
            if !py.is_finite() {
                return None;
            }
            let px = vp.left_pt;
            let rot = if spec.las == 1 || spec.las == 2 {
                0.0
            } else {
                90.0
            };
            let h_adj = if rot == 0.0 { 1.0 } else { 0.5 };
            Some((
                (px, py),
                (px - spec.tick_len_pt, py),
                (px - spec.lbl_gap_pt).max(4.0),
                py,
                h_adj,
                rot,
            ))
        }
        _ => {
            let py = vp.native_y_to_pt(tv);
            if !py.is_finite() {
                return None;
            }
            let px = vp.left_pt + vp.width_pt;
            let rot = if spec.las == 1 || spec.las == 2 {
                0.0
            } else {
                90.0
            };
            let h_adj = if rot == 0.0 { 0.0 } else { 0.5 };
            Some((
                (px, py),
                (px + spec.tick_len_pt, py),
                px + spec.lbl_gap_pt,
                py,
                h_adj,
                rot,
            ))
        }
    }
}

/// Emits one tick mark and optional label on `spec.side`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `vp` - Active [`ViewportTransform`].
/// * `tv` - Tick coordinate in user space.
/// * `lbl` - Resolved [`PlotLabel`].
/// * `spec` - [`AxisRenderSpec`] styling parameters.
fn emit_single_axis_tick(
    vm: &mut Vm,
    vp: &ViewportTransform,
    tv: f64,
    lbl: &PlotLabel,
    spec: &AxisRenderSpec,
) {
    let Some((p0, p1, lx, ly, h_adj, rot)) = compute_axis_tick_geom(vp, tv, spec) else {
        return;
    };
    if spec.draw_tick {
        push_prim_open(
            vm,
            ScenePrimitive::Polyline {
                points: vec![p0, p1],
                stroke: spec.tick_col,
                lwd: spec.lwd,
                lty: LineType::Solid,
                lend: spec.lend,
                ljoin: spec.ljoin,
            },
        );
    }
    if spec.draw_labels {
        push_prim_open(
            vm,
            build_label_primitive(
                lx,
                ly,
                lbl,
                LabelStyle {
                    col: spec.lbl_col,
                    font_size_pt: spec.font_size_pt,
                    face: spec.font_axis,
                    family: &spec.family,
                    h_adj,
                    v_adj: 0.5,
                    rot_deg: rot,
                },
            ),
        );
    }
}

/// Evaluates `graphics::box(which = "plot", lty = "solid", col, lwd, bty)`.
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
/// Propagates `E1501` or invalid `which` errors.
pub(super) fn eval_base_box(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let which = opt_str(Vm::arg_by_tag_or_pos(args, "which", 0), "plot");
    let vp = prepare_base_viewport_and_clip(vm, "box", true)?;
    let (w_pt, h_pt) = vm.graphics_mgr.dev_size_pt();
    let ps_snap = active_par_snapshot(vm);
    let bty = arg_by_tag(args, "bty")
        .and_then(non_null_arg_ref)
        .map_or(ps_snap.bty, |bv| {
            opt_str(Some(bv), "o").chars().next().unwrap_or(ps_snap.bty)
        });
    if bty == 'n' || bty == 'N' {
        return Ok(EvalOutput::invis(RVal::Null));
    }
    let pal = vm.graphics_mgr.palette.clone();
    let col = slice_get(
        &colors_or_default(arg_by_tag(args, "col"), &pal, ps_snap.fg, warns),
        0,
        ps_snap.fg,
    );
    let lty = slice_get(
        &ltys_or_default(
            Vm::arg_by_tag_or_pos(args, "lty", 1),
            LineType::Solid,
            warns,
        ),
        0,
        LineType::Solid,
    );
    let lwd = opt_f64(arg_by_tag(args, "lwd"), ps_snap.lwd, warns).max(0.1);
    let fig = ps_snap.fig;
    let rect_bounds = match which.trim().to_ascii_lowercase().as_str() {
        "plot" => [vp.left_pt, vp.top_pt, vp.width_pt, vp.height_pt],
        "figure" => [
            fig[0] * w_pt,
            (1.0 - fig[3]) * h_pt,
            (fig[1] - fig[0]) * w_pt,
            (fig[3] - fig[2]) * h_pt,
        ],
        "inner" | "outer" => [0.0, 0.0, w_pt, h_pt],
        other => return Err(rt_err(format!("invalid 'which' ('{other}') in box()"))),
    };
    let prim = build_bty_box_primitive(
        rect_bounds,
        bty,
        col,
        lwd,
        lty,
        (ps_snap.lend, ps_snap.ljoin),
    );
    push_prim_open(vm, prim);
    Ok(EvalOutput::invis(RVal::Null))
}

/// Builds a `bty` border polyline or closed rectangle for [`eval_base_box`].
///
/// # Arguments
/// * `bounds` - `[x, y, width, height]` in points.
/// * `bty` - Box type character (`'o'`, `'l'`, `'7'`, `'c'`, `'u'`, `']'`).
/// * `col` - Stroke color.
/// * `lwd` - Stroke width in points.
/// * `lty` - Line dash pattern.
/// * `caps` - `(LineEnd, LineJoin)` cap and join style.
///
/// # Returns
/// [`ScenePrimitive`] representing the requested frame border.
fn build_bty_box_primitive(
    bounds: [f64; 4],
    bty: char,
    col: ColorRgba8,
    lwd: f64,
    lty: LineType,
    caps: (LineEnd, LineJoin),
) -> ScenePrimitive {
    let [bx, by, bw, bh] = bounds;
    let (lend, ljoin) = caps;
    let tl = (bx, by);
    let tr = (bx + bw, by);
    let br = (bx + bw, by + bh);
    let bl = (bx, by + bh);
    match bty {
        'l' | 'L' => ScenePrimitive::Polyline {
            points: vec![tl, bl, br],
            stroke: col,
            lwd,
            lty,
            lend,
            ljoin,
        },
        '7' => ScenePrimitive::Polyline {
            points: vec![tl, tr, br],
            stroke: col,
            lwd,
            lty,
            lend,
            ljoin,
        },
        'c' | 'C' => ScenePrimitive::Polyline {
            points: vec![tr, tl, bl, br],
            stroke: col,
            lwd,
            lty,
            lend,
            ljoin,
        },
        'u' | 'U' => ScenePrimitive::Polyline {
            points: vec![tl, bl, br, tr],
            stroke: col,
            lwd,
            lty,
            lend,
            ljoin,
        },
        ']' => ScenePrimitive::Polyline {
            points: vec![tl, tr, br, bl],
            stroke: col,
            lwd,
            lty,
            lend,
            ljoin,
        },
        _ => ScenePrimitive::Rect {
            x: bx,
            y: by,
            width: bw,
            height: bh,
            fill: None,
            stroke: Some(col),
            lwd,
            lty,
        },
    }
}

/// Evaluates `graphics::grid(nx = NULL, ny = nx, col = "lightgray", lty = "dotted", lwd = 1)`.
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
/// Propagates `E1501` or color errors.
fn eval_base_grid_lines(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let vp = prepare_base_viewport_and_clip(vm, "grid", false)?;
    let pal = vm.graphics_mgr.palette.clone();
    let def_gray = ColorRgba8::rgb(211, 211, 211);
    let col = slice_get(
        &colors_or_default(Vm::arg_by_tag_or_pos(args, "col", 2), &pal, def_gray, warns),
        0,
        def_gray,
    );
    let lty = slice_get(
        &ltys_or_default(
            Vm::arg_by_tag_or_pos(args, "lty", 3),
            LineType::Dotted,
            warns,
        ),
        0,
        LineType::Dotted,
    );
    let lwd = opt_f64(Vm::arg_by_tag_or_pos(args, "lwd", 4), 1.0, warns).max(0.1);

    let grid_cols_arg = Vm::arg_by_tag_or_pos(args, "nx", 0);
    let grid_rows_arg = Vm::arg_by_tag_or_pos(args, "ny", 1).or(grid_cols_arg);
    let xs = resolve_grid_positions(grid_cols_arg, vp.xscale, vp.xlog, warns);
    let ys = resolve_grid_positions(grid_rows_arg, vp.yscale, vp.ylog, warns);

    let ps_snap = active_par_snapshot(vm);
    let (lend, ljoin) = (ps_snap.lend, ps_snap.ljoin);
    for xv in xs {
        let px = vp.native_x_to_pt(xv);
        if px.is_finite() {
            push_prim_open(
                vm,
                ScenePrimitive::Polyline {
                    points: vec![(px, vp.top_pt), (px, vp.top_pt + vp.height_pt)],
                    stroke: col,
                    lwd,
                    lty,
                    lend,
                    ljoin,
                },
            );
        }
    }
    for yv in ys {
        let py = vp.native_y_to_pt(yv);
        if py.is_finite() {
            push_prim_open(
                vm,
                ScenePrimitive::Polyline {
                    points: vec![(vp.left_pt, py), (vp.left_pt + vp.width_pt, py)],
                    stroke: col,
                    lwd,
                    lty,
                    lend,
                    ljoin,
                },
            );
        }
    }
    Ok(EvalOutput::invis(RVal::Null))
}

/// Resolves grid-line positions along one axis (`NULL` = pretty ticks, `NA` = none, `k` = `k` cells).
///
/// # Arguments
/// * `arg_opt` - Optional `nx` or `ny` R value.
/// * `scale` - Viewport `[lo, hi]` scale.
/// * `is_log` - Whether the axis is logarithmic.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Vector of data-space grid positions.
fn resolve_grid_positions(
    arg_opt: Option<&RVal>,
    scale: [f64; 2],
    is_log: bool,
    warns: &mut Vec<&'static str>,
) -> Vec<f64> {
    let Some(v) = arg_opt.and_then(non_null_arg_ref) else {
        let ticks = compute_pretty_ticks(scale[0], scale[1], 5);
        return if is_log {
            ticks.into_iter().map(|t| 10.0_f64.powf(t)).collect()
        } else {
            ticks
        };
    };
    if v.typeof_str() == "logical" {
        return Vec::new();
    }
    let n_opt = as_r_int_vec(v, warns)
        .first()
        .copied()
        .and_then(RInteger::to_finite_i32);
    let Some(n_cells) = n_opt.filter(|&k| k > 0) else {
        return Vec::new();
    };
    let nf = f64::from(n_cells);
    let mut out = Vec::new();
    for k in 1..n_cells {
        let t = (f64::from(k) / nf).mul_add(scale[1] - scale[0], scale[0]);
        out.push(if is_log { 10.0_f64.powf(t) } else { t });
    }
    out
}
