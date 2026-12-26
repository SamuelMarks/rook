// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Low-level base annotations (`points`, `lines`, `segments`, `arrows`, `rect`, `polygon*`, `abline`, `curve`).

use super::base_highlevel::eval_base_plot_default;
use super::par_layout::prepare_base_viewport_and_clip;
use super::scene_helpers::{XySeriesStyle, active_par_snapshot, draw_xy_series, push_prim_open};
use super::{
    arg_by_tag, as_f64_vec, as_r_dbl_vec, build_classed_list, colors_or_default, extract_xy_coords,
    ltys_or_default, non_null_arg_ref, opt_bool, opt_clamped_f64_vec, opt_f64, opt_str,
    parse_pchs_rval, slice_cycle, slice_get,
};
use rook_core::{RDouble, RInteger};
use rook_error::RookResult;
use rook_eval_core::coerce::to_int_vec;
use rook_eval_core::value::{EvalFlow, EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_graphics::{
    ColorRgba8, LineEnd, LineJoin, LineType, PT_PER_INCH, ScenePrimitive, ViewportTransform,
    usize_to_pt_f64,
};

/// Arrowhead geometry and stroke parameters for [`emit_arrow_heads`].
struct ArrowHeadSpec {
    /// Head length in points.
    head_len_pt: f64,
    /// Half-angle in radians.
    angle_rad: f64,
    /// Arrow code (`1` start, `2` end, `3` both).
    code: i32,
    /// Stroke color.
    stroke: ColorRgba8,
    /// Stroke width in points.
    lwd: f64,
    /// Line cap style.
    lend: LineEnd,
    /// Line join style.
    ljoin: LineJoin,
}

/// Returns `true` when `name` is a low-level base annotation or `curve` builtin.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` if `name` is handled by `base_annotations`.
#[inline]
pub(super) fn is_annotation_builtin(name: &str) -> bool {
    matches!(
        name,
        "points"
            | "lines"
            | "segments"
            | "arrows"
            | "rect"
            | "polygon"
            | "polypath"
            | "abline"
            | "curve"
    )
}

/// Dispatches `points`, `lines`, `segments`, `arrows`, `rect`, `polygon`, `polypath`, `abline`, and `curve`.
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
/// Propagates `E1501`, `E1502`, invalid `polypath` rule, or `curve` evaluation errors.
pub(super) fn eval_annotation_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    match name {
        "points" | "lines" => {
            eval_base_points_or_lines(vm, name == "lines", args, warns).map_err(EvalFlow::from)
        }
        "segments" | "arrows" => {
            eval_base_segments_or_arrows(vm, name == "arrows", args, warns).map_err(EvalFlow::from)
        }
        "rect" => eval_base_rect(vm, args, warns).map_err(EvalFlow::from),
        "polygon" | "polypath" => {
            eval_base_polygon(vm, name == "polypath", args, warns).map_err(EvalFlow::from)
        }
        "abline" => eval_base_abline(vm, args, warns).map_err(EvalFlow::from),
        _ => eval_base_curve_evaluated(vm, args, env_id, warns),
    }
}

/// Evaluates `graphics::points(...)` and `graphics::lines(...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `is_lines` - `true` for `lines` (`default type = "l"`), `false` for `points` (`default type = "p"`).
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible `NULL`.
///
/// # Errors
/// Propagates `E1501`, `E1502`, or coercion errors.
pub(super) fn eval_base_points_or_lines(
    vm: &mut Vm,
    is_lines: bool,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let op = if is_lines { "lines" } else { "points" };
    let x_arg = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let y_opt = Vm::arg_by_tag_or_pos(args, "y", 1);
    let (xs, ys) = extract_xy_coords(x_arg, y_opt, warns);
    let def_type = if is_lines { "l" } else { "p" };
    let t_str = opt_str(Vm::arg_by_tag_or_pos(args, "type", 2), def_type);
    let plot_type = t_str
        .chars()
        .next()
        .unwrap_or(if is_lines { 'l' } else { 'p' });

    let dev = vm.graphics_mgr.active_device_mut(op)?;
    let (def_col, def_bg, def_pch, def_cex, def_lwd, def_lty) = (
        dev.par.col,
        dev.par.bg,
        dev.par.pch,
        dev.par.cex,
        dev.par.lwd,
        dev.par.lty,
    );
    let pal = vm.graphics_mgr.palette.clone();
    let cols = colors_or_default(arg_by_tag(args, "col"), &pal, def_col, warns);
    let bgs = colors_or_default(arg_by_tag(args, "bg"), &pal, def_bg, warns);
    let pchs = parse_pchs_rval(Vm::arg_by_tag_or_pos(args, "pch", 3), def_pch, warns);
    let cexs = opt_clamped_f64_vec(arg_by_tag(args, "cex"), def_cex, 0.05, warns);
    let lwds = opt_clamped_f64_vec(arg_by_tag(args, "lwd"), def_lwd, 0.1, warns);
    let ltys = ltys_or_default(arg_by_tag(args, "lty"), def_lty, warns);
    draw_xy_series(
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
        op,
    )?;
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `graphics::segments(...)` and `graphics::arrows(...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `is_arrows` - `true` for `arrows()`, `false` for `segments()`.
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible `NULL`.
///
/// # Errors
/// Propagates `E1501` or coercion errors.
fn eval_base_segments_or_arrows(
    vm: &mut Vm,
    is_arrows: bool,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let op = if is_arrows { "arrows" } else { "segments" };
    let vp = prepare_base_viewport_and_clip(vm, op, false)?;
    let from_horiz = as_f64_vec(
        Vm::arg_by_tag_or_pos(args, "x0", 0).unwrap_or(&RVal::Null),
        warns,
    );
    let from_vert = as_f64_vec(
        Vm::arg_by_tag_or_pos(args, "y0", 1).unwrap_or(&RVal::Null),
        warns,
    );
    let to_horiz: Vec<f64> = Vm::arg_by_tag_or_pos(args, "x1", 2)
        .and_then(non_null_arg_ref)
        .map_or_else(|| from_horiz.clone(), |v| as_f64_vec(v, warns));
    let to_vert: Vec<f64> = Vm::arg_by_tag_or_pos(args, "y1", 3)
        .and_then(non_null_arg_ref)
        .map_or_else(|| from_vert.clone(), |v| as_f64_vec(v, warns));
    if from_horiz.is_empty() || from_vert.is_empty() || to_horiz.is_empty() || to_vert.is_empty() {
        return Ok(EvalOutput::invis(RVal::Null));
    }

    let head_len_pt = if is_arrows {
        opt_f64(Vm::arg_by_tag_or_pos(args, "length", 4), 0.25, warns).max(0.0) * PT_PER_INCH
    } else {
        0.0
    };
    let angle_rad = if is_arrows {
        opt_f64(Vm::arg_by_tag_or_pos(args, "angle", 5), 30.0, warns).to_radians()
    } else {
        0.0
    };
    let code = if is_arrows {
        Vm::arg_by_tag_or_pos(args, "code", 6)
            .and_then(|v| to_int_vec(v, warns).ok())
            .and_then(|iv| iv.first().copied())
            .and_then(RInteger::to_finite_i32)
            .unwrap_or(2)
    } else {
        0
    };

    let ps_snap = active_par_snapshot(vm);
    let pal = vm.graphics_mgr.palette.clone();
    let cols = colors_or_default(arg_by_tag(args, "col"), &pal, ps_snap.col, warns);
    let ltys = ltys_or_default(arg_by_tag(args, "lty"), ps_snap.lty, warns);
    let lwds = opt_clamped_f64_vec(arg_by_tag(args, "lwd"), ps_snap.lwd, 0.1, warns);

    let n = from_horiz
        .len()
        .max(from_vert.len())
        .max(to_horiz.len())
        .max(to_vert.len());
    for i in 0..n {
        let px0 = vp.native_x_to_pt(slice_cycle(&from_horiz, i, f64::NAN));
        let py0 = vp.native_y_to_pt(slice_cycle(&from_vert, i, f64::NAN));
        let px1 = vp.native_x_to_pt(slice_cycle(&to_horiz, i, f64::NAN));
        let py1 = vp.native_y_to_pt(slice_cycle(&to_vert, i, f64::NAN));
        if ![px0, py0, px1, py1].into_iter().all(f64::is_finite) {
            continue;
        }
        let lt = slice_cycle(&ltys, i, ps_snap.lty);
        if lt == LineType::Blank {
            continue;
        }
        let c = slice_cycle(&cols, i, ps_snap.col);
        let w = slice_cycle(&lwds, i, ps_snap.lwd);
        push_prim_open(
            vm,
            ScenePrimitive::Polyline {
                points: vec![(px0, py0), (px1, py1)],
                stroke: c,
                lwd: w,
                lty: lt,
                lend: ps_snap.lend,
                ljoin: ps_snap.ljoin,
            },
        );
        if is_arrows && head_len_pt > 0.5 {
            emit_arrow_heads(
                vm,
                (px0, py0),
                (px1, py1),
                &ArrowHeadSpec {
                    head_len_pt,
                    angle_rad,
                    code,
                    stroke: c,
                    lwd: w,
                    lend: ps_snap.lend,
                    ljoin: ps_snap.ljoin,
                },
            );
        }
    }
    Ok(EvalOutput::invis(RVal::Null))
}

/// Emits start and/or end arrowhead chevrons for `arrows()`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `p0` - `(px0, py0)` start point in points.
/// * `p1` - `(px1, py1)` end point in points.
/// * `spec` - [`ArrowHeadSpec`] geometry and stroke parameters.
fn emit_arrow_heads(vm: &mut Vm, p0: (f64, f64), p1: (f64, f64), spec: &ArrowHeadSpec) {
    let dx = p1.0 - p0.0;
    let dy = p1.1 - p0.1;
    if dx.hypot(dy) <= 1e-6 {
        return;
    }
    let theta = dy.atan2(dx);
    let len = spec.head_len_pt;
    if spec.code == 2 || spec.code == 3 {
        let a1 = theta + core::f64::consts::PI - spec.angle_rad;
        let a2 = theta + core::f64::consts::PI + spec.angle_rad;
        push_prim_open(
            vm,
            ScenePrimitive::Polyline {
                points: vec![
                    (len.mul_add(a1.cos(), p1.0), len.mul_add(a1.sin(), p1.1)),
                    p1,
                    (len.mul_add(a2.cos(), p1.0), len.mul_add(a2.sin(), p1.1)),
                ],
                stroke: spec.stroke,
                lwd: spec.lwd,
                lty: LineType::Solid,
                lend: spec.lend,
                ljoin: spec.ljoin,
            },
        );
    }
    if spec.code == 1 || spec.code == 3 {
        let a1 = theta - spec.angle_rad;
        let a2 = theta + spec.angle_rad;
        push_prim_open(
            vm,
            ScenePrimitive::Polyline {
                points: vec![
                    (len.mul_add(a1.cos(), p0.0), len.mul_add(a1.sin(), p0.1)),
                    p0,
                    (len.mul_add(a2.cos(), p0.0), len.mul_add(a2.sin(), p0.1)),
                ],
                stroke: spec.stroke,
                lwd: spec.lwd,
                lty: LineType::Solid,
                lend: spec.lend,
                ljoin: spec.ljoin,
            },
        );
    }
}

/// Evaluates `graphics::rect(xleft, ybottom, xright, ytop, density = NULL, angle = 45, col = NA, border = NULL, ...)`.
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
/// Propagates `E1501` or coercion errors.
fn eval_base_rect(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let vp = prepare_base_viewport_and_clip(vm, "rect", false)?;
    let left_xs = as_f64_vec(
        Vm::arg_by_tag_or_pos(args, "xleft", 0).unwrap_or(&RVal::Null),
        warns,
    );
    let bottom_ys = as_f64_vec(
        Vm::arg_by_tag_or_pos(args, "ybottom", 1).unwrap_or(&RVal::Null),
        warns,
    );
    let right_xs = as_f64_vec(
        Vm::arg_by_tag_or_pos(args, "xright", 2).unwrap_or(&RVal::Null),
        warns,
    );
    let top_ys = as_f64_vec(
        Vm::arg_by_tag_or_pos(args, "ytop", 3).unwrap_or(&RVal::Null),
        warns,
    );
    if left_xs.is_empty() || bottom_ys.is_empty() || right_xs.is_empty() || top_ys.is_empty() {
        return Ok(EvalOutput::invis(RVal::Null));
    }
    let ps_snap = active_par_snapshot(vm);
    let pal = vm.graphics_mgr.palette.clone();
    let fills = colors_or_default(
        Vm::arg_by_tag_or_pos(args, "col", 6),
        &pal,
        ColorRgba8::TRANSPARENT,
        warns,
    );
    let borders = colors_or_default(
        Vm::arg_by_tag_or_pos(args, "border", 7),
        &pal,
        ps_snap.fg,
        warns,
    );
    let ltys = ltys_or_default(Vm::arg_by_tag_or_pos(args, "lty", 8), ps_snap.lty, warns);
    let lwds = opt_clamped_f64_vec(
        Vm::arg_by_tag_or_pos(args, "lwd", 9),
        ps_snap.lwd,
        0.1,
        warns,
    );

    let n = left_xs
        .len()
        .max(bottom_ys.len())
        .max(right_xs.len())
        .max(top_ys.len());
    for i in 0..n {
        let x0 = vp.native_x_to_pt(slice_cycle(&left_xs, i, f64::NAN));
        let x1 = vp.native_x_to_pt(slice_cycle(&right_xs, i, f64::NAN));
        let y0 = vp.native_y_to_pt(slice_cycle(&bottom_ys, i, f64::NAN));
        let y1 = vp.native_y_to_pt(slice_cycle(&top_ys, i, f64::NAN));
        if ![x0, x1, y0, y1].into_iter().all(f64::is_finite) {
            continue;
        }
        let fc = slice_cycle(&fills, i, ColorRgba8::TRANSPARENT);
        let bc = slice_cycle(&borders, i, ps_snap.fg);
        push_prim_open(
            vm,
            ScenePrimitive::Rect {
                x: x0.min(x1),
                y: y0.min(y1),
                width: (x1 - x0).abs(),
                height: (y1 - y0).abs(),
                fill: (!fc.is_transparent()).then_some(fc),
                stroke: (!bc.is_transparent()).then_some(bc),
                lwd: slice_cycle(&lwds, i, ps_snap.lwd),
                lty: slice_cycle(&ltys, i, ps_snap.lty),
            },
        );
    }
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `graphics::polygon(...)` and `graphics::polypath(..., rule = "winding" | "evenodd")`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `is_polypath` - `true` for `polypath`, `false` for `polygon`.
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible `NULL`.
///
/// # Errors
/// Propagates `E1501` or invalid `polypath` `rule` errors.
fn eval_base_polygon(
    vm: &mut Vm,
    is_polypath: bool,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let op = if is_polypath { "polypath" } else { "polygon" };
    let vp = prepare_base_viewport_and_clip(vm, op, false)?;
    let x_arg = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let y_opt = Vm::arg_by_tag_or_pos(args, "y", 1);
    let (xs, ys) = extract_xy_coords(x_arg, y_opt, warns);
    let even_odd = if is_polypath {
        let rule = opt_str(Vm::arg_by_tag_or_pos(args, "rule", 6), "winding");
        match rule.trim().to_ascii_lowercase().as_str() {
            "evenodd" => true,
            "winding" => false,
            other => return Err(rt_err(format!("invalid polypath 'rule' ('{other}')"))),
        }
    } else {
        false
    };

    let ps_snap = active_par_snapshot(vm);
    let pal = vm.graphics_mgr.palette.clone();
    let col_pos = if is_polypath { 3 } else { 5 };
    let border_pos = if is_polypath { 2 } else { 4 };
    let fills = colors_or_default(
        Vm::arg_by_tag_or_pos(args, "col", col_pos),
        &pal,
        ColorRgba8::TRANSPARENT,
        warns,
    );
    let borders = colors_or_default(
        Vm::arg_by_tag_or_pos(args, "border", border_pos),
        &pal,
        ps_snap.fg,
        warns,
    );
    let ltys = ltys_or_default(arg_by_tag(args, "lty"), ps_snap.lty, warns);
    let lwd = opt_f64(arg_by_tag(args, "lwd"), ps_snap.lwd, warns).max(0.1);

    let rings = split_xy_into_rings(&vp, &xs, &ys);
    if rings.is_empty() {
        return Ok(EvalOutput::invis(RVal::Null));
    }

    if is_polypath {
        let fc = slice_get(&fills, 0, ColorRgba8::TRANSPARENT);
        let bc = slice_get(&borders, 0, ps_snap.fg);
        push_prim_open(
            vm,
            ScenePrimitive::Polygon {
                rings,
                fill: (!fc.is_transparent()).then_some(fc),
                stroke: (!bc.is_transparent()).then_some(bc),
                lwd,
                lty: slice_get(&ltys, 0, ps_snap.lty),
                even_odd,
            },
        );
    } else {
        for (idx, ring) in rings.into_iter().enumerate() {
            let fc = slice_cycle(&fills, idx, ColorRgba8::TRANSPARENT);
            let bc = slice_cycle(&borders, idx, ps_snap.fg);
            push_prim_open(
                vm,
                ScenePrimitive::Polygon {
                    rings: vec![ring],
                    fill: (!fc.is_transparent()).then_some(fc),
                    stroke: (!bc.is_transparent()).then_some(bc),
                    lwd,
                    lty: slice_cycle(&ltys, idx, ps_snap.lty),
                    even_odd: false,
                },
            );
        }
    }
    Ok(EvalOutput::invis(RVal::Null))
}

/// Splits `(xs, ys)` at `NA`/`NaN` boundaries into closed rings of `>= 3` projected points.
///
/// # Arguments
/// * `vp` - Active [`ViewportTransform`].
/// * `xs` - Data X coordinates.
/// * `ys` - Data Y coordinates.
///
/// # Returns
/// Vector of projected polygon rings.
fn split_xy_into_rings(vp: &ViewportTransform, xs: &[f64], ys: &[f64]) -> Vec<Vec<(f64, f64)>> {
    let mut rings: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut cur_ring: Vec<(f64, f64)> = Vec::new();
    for (&xv, &yv) in xs.iter().zip(ys.iter()) {
        let px = vp.native_x_to_pt(xv);
        let py = vp.native_y_to_pt(yv);
        if px.is_finite() && py.is_finite() {
            cur_ring.push((px, py));
        } else if cur_ring.len() >= 3 {
            rings.push(core::mem::take(&mut cur_ring));
        } else {
            cur_ring.clear();
        }
    }
    if cur_ring.len() >= 3 {
        rings.push(cur_ring);
    }
    rings
}

/// Evaluates `graphics::abline(a = NULL, b = NULL, h = NULL, v = NULL, reg = NULL, coef = NULL, ...)`.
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
/// Propagates `E1501` or coercion errors.
pub(super) fn eval_base_abline(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let vp = prepare_base_viewport_and_clip(vm, "abline", false)?;
    let ps_snap = active_par_snapshot(vm);
    let pal = vm.graphics_mgr.palette.clone();
    let cols = colors_or_default(arg_by_tag(args, "col"), &pal, ps_snap.col, warns);
    let ltys = ltys_or_default(arg_by_tag(args, "lty"), ps_snap.lty, warns);
    let lwds = opt_clamped_f64_vec(arg_by_tag(args, "lwd"), ps_snap.lwd, 0.1, warns);

    let mut segs: Vec<((f64, f64), (f64, f64))> = Vec::new();
    if let Some(hv) = Vm::arg_by_tag_or_pos(args, "h", 2).and_then(non_null_arg_ref) {
        for y_val in as_r_dbl_vec(hv, warns).into_iter().map(RDouble::to_f64) {
            let py = vp.native_y_to_pt(y_val);
            if py.is_finite() {
                segs.push(((vp.left_pt, py), (vp.left_pt + vp.width_pt, py)));
            }
        }
    }
    if let Some(vv) = Vm::arg_by_tag_or_pos(args, "v", 3).and_then(non_null_arg_ref) {
        for x_val in as_r_dbl_vec(vv, warns).into_iter().map(RDouble::to_f64) {
            let px = vp.native_x_to_pt(x_val);
            if px.is_finite() {
                segs.push(((px, vp.top_pt), (px, vp.top_pt + vp.height_pt)));
            }
        }
    }

    if let Some((a_val, b_val)) = resolve_abline_intercept_slope(args, warns)
        && a_val.is_finite()
        && b_val.is_finite()
    {
        let usr = ps_snap.usr;
        let x0 = if vp.xlog {
            10.0_f64.powf(usr[0])
        } else {
            usr[0]
        };
        let x1 = if vp.xlog {
            10.0_f64.powf(usr[1])
        } else {
            usr[1]
        };
        let y0 = b_val.mul_add(usr[0], a_val);
        let y1 = b_val.mul_add(usr[1], a_val);
        let py0 = if vp.ylog {
            vp.native_y_to_pt(10.0_f64.powf(y0))
        } else {
            vp.native_y_to_pt(y0)
        };
        let py1 = if vp.ylog {
            vp.native_y_to_pt(10.0_f64.powf(y1))
        } else {
            vp.native_y_to_pt(y1)
        };
        segs.push(((vp.native_x_to_pt(x0), py0), (vp.native_x_to_pt(x1), py1)));
    }

    for (idx, (p0, p1)) in segs.into_iter().enumerate() {
        let lt = slice_cycle(&ltys, idx, ps_snap.lty);
        if lt != LineType::Blank {
            push_prim_open(
                vm,
                ScenePrimitive::Polyline {
                    points: vec![p0, p1],
                    stroke: slice_cycle(&cols, idx, ps_snap.col),
                    lwd: slice_cycle(&lwds, idx, ps_snap.lwd),
                    lty: lt,
                    lend: ps_snap.lend,
                    ljoin: ps_snap.ljoin,
                },
            );
        }
    }
    Ok(EvalOutput::invis(RVal::Null))
}

/// Extracts `(intercept, slope)` from `reg`, `coef`, or `(a, b)` arguments to `abline()`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `Some((a, b))` when an intercept-slope specification is present.
fn resolve_abline_intercept_slope(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> Option<(f64, f64)> {
    let extract_reg_coefs = |rv: &RVal, w: &mut Vec<&'static str>| -> Option<(f64, f64)> {
        if let RVal::List(lb) = rv
            && let Some(ref names) = lb.attrs.names
            && let Some(cv) = names
                .iter()
                .zip(&lb.elems)
                .find_map(|(n, elem)| (n.as_deref() == Some("coefficients")).then_some(elem))
        {
            let d = as_r_dbl_vec(cv, w);
            if d.len() >= 2 {
                return Some((
                    slice_get(&d, 0, RDouble::ZERO).to_f64(),
                    slice_get(&d, 1, RDouble::ZERO).to_f64(),
                ));
            }
        }
        None
    };

    if let Some(pair) = Vm::arg_by_tag_or_pos(args, "reg", 4)
        .and_then(non_null_arg_ref)
        .and_then(|reg_v| extract_reg_coefs(reg_v, warns))
    {
        return Some(pair);
    }
    if let Some(coef_v) = Vm::arg_by_tag_or_pos(args, "coef", 5).and_then(non_null_arg_ref) {
        let d = as_r_dbl_vec(coef_v, warns);
        if d.len() >= 2 {
            return Some((
                slice_get(&d, 0, RDouble::ZERO).to_f64(),
                slice_get(&d, 1, RDouble::ZERO).to_f64(),
            ));
        }
    }
    let a_arg = Vm::arg_by_tag_or_pos(args, "a", 0).and_then(non_null_arg_ref)?;
    if let Some(pair) = extract_reg_coefs(a_arg, warns) {
        return Some(pair);
    }
    let a_vec = as_r_dbl_vec(a_arg, warns);
    if let Some(b_arg) = Vm::arg_by_tag_or_pos(args, "b", 1).and_then(non_null_arg_ref) {
        return Some((
            slice_get(&a_vec, 0, RDouble::ZERO).to_f64(),
            opt_f64(Some(b_arg), 0.0, warns),
        ));
    }
    (a_vec.len() >= 2).then(|| {
        (
            slice_get(&a_vec, 0, RDouble::ZERO).to_f64(),
            slice_get(&a_vec, 1, RDouble::ZERO).to_f64(),
        )
    })
}

/// NSE entry point invoked for `curve(expr, from = 0, to = 1, n = 101, ...)` capturing `expr` unevaluated.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `raw_args` - Unevaluated `(optional_tag, RVal)` call arguments.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// Invisible `list(x = ..., y = ...)`.
///
/// # Errors
/// Propagates expression evaluation or plotting errors.
pub fn eval_curve_nse_special(
    vm: &mut Vm,
    raw_args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let mut eval_args: Vec<(Option<String>, RVal)> = Vec::with_capacity(raw_args.len());
    let expr_pos = raw_args
        .iter()
        .position(|(t, _)| t.as_deref() == Some("expr"))
        .or_else(|| raw_args.iter().position(|(t, _)| t.is_none()))
        .unwrap_or(0);
    for (idx, (t_opt, a_expr)) in raw_args.iter().enumerate() {
        if idx == expr_pos {
            let captured = if let RVal::Symbol(sym) = a_expr
                && sym != "x"
                && let Ok(v) = vm.lookup_var(env_id, sym, false)
                && matches!(v, RVal::Closure(_) | RVal::Builtin(_))
            {
                v
            } else {
                a_expr.clone()
            };
            eval_args.push((Some("expr".to_owned()), captured));
        } else {
            eval_args.push((t_opt.clone(), vm.eval_expr(a_expr, env_id)?.value));
        }
    }
    let mut warns = Vec::new();
    let out = eval_base_curve_evaluated(vm, &eval_args, env_id, &mut warns)?;
    vm.flush_warnings(warns, env_id)?;
    Ok(out)
}

/// Evaluates `graphics::curve(expr, from = 0, to = 1, n = 101, add = FALSE, type = "l", xname = "x", ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Prepared `(optional_tag, RVal)` pairs.
/// * `env_id` - Caller lexical environment ID.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible `list(x = ..., y = ...)`.
///
/// # Errors
/// Propagates evaluation or length mismatch errors.
fn eval_base_curve_evaluated(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let expr_val = Vm::arg_by_tag_or_pos(args, "expr", 0)
        .cloned()
        .ok_or_else(|| rt_err("argument 'expr' is missing in curve()"))?;
    let add = opt_bool(Vm::arg_by_tag_or_pos(args, "add", 4), false, "add");
    let def_lims = if add {
        vm.graphics_mgr
            .active_id
            .and_then(|id| vm.graphics_mgr.devices.get(&id))
            .map_or([0.0, 1.0], |d| [d.par.usr[0], d.par.usr[1]])
    } else {
        [0.0, 1.0]
    };
    let from = opt_f64(Vm::arg_by_tag_or_pos(args, "from", 1), def_lims[0], warns);
    let to = opt_f64(Vm::arg_by_tag_or_pos(args, "to", 2), def_lims[1], warns);
    let n = Vm::arg_by_tag_or_pos(args, "n", 3)
        .and_then(|v| to_int_vec(v, warns).ok())
        .and_then(|iv| iv.first().copied())
        .and_then(RInteger::to_finite_i32)
        .and_then(|i| usize::try_from(i).ok())
        .unwrap_or(101)
        .max(2);
    let xname = opt_str(arg_by_tag(args, "xname"), "x");

    let xs_dbl: Vec<RDouble> = (0..n)
        .map(|i| {
            let t = usize_to_pt_f64(i) / usize_to_pt_f64(n.saturating_sub(1));
            RDouble::from_f64(t.mul_add(to - from, from))
        })
        .collect();
    let x_rval = RVal::dbl_vec(xs_dbl.clone());

    let y_rval = if matches!(expr_val, RVal::Closure(_) | RVal::Builtin(_)) {
        let call = RVal::make_call(expr_val, vec![(None, x_rval.clone())]);
        vm.eval_expr(&call, env_id)?.value
    } else {
        let eval_eid = vm.alloc_env(Some(env_id));
        vm.set_var(eval_eid, xname.clone(), x_rval.clone());
        vm.eval_expr(&expr_val, eval_eid)?.value
    };
    let ys_dbl = as_r_dbl_vec(&y_rval, warns);
    if ys_dbl.len() != xs_dbl.len() {
        return Err(rt_err("'expr' did not evaluate to an object of length 'n' in curve()").into());
    }
    let plot_type = opt_str(Vm::arg_by_tag_or_pos(args, "type", 5), "l");
    let mut fwd = vec![
        (Some("x".to_owned()), x_rval.clone()),
        (Some("y".to_owned()), RVal::dbl_vec(ys_dbl.clone())),
        (Some("type".to_owned()), RVal::scalar_str(plot_type)),
    ];
    for (t_opt, v) in args {
        if let Some(t) = t_opt
            && !matches!(
                t.as_str(),
                "expr" | "from" | "to" | "n" | "add" | "xname" | "type"
            )
        {
            fwd.push((Some(t.clone()), v.clone()));
        }
    }
    if add {
        let _ = eval_base_points_or_lines(vm, true, &fwd, warns)?;
    } else {
        if arg_by_tag(args, "xlab").is_none() {
            fwd.push((Some("xlab".to_owned()), RVal::scalar_str(xname)));
        }
        let _ = eval_base_plot_default(vm, &fwd, warns)?;
    }
    Ok(EvalOutput::invis(build_classed_list(
        vec![("x", x_rval), ("y", RVal::dbl_vec(ys_dbl))],
        &[],
    )))
}
