// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Base `barplot()` and `pie()` categorical chart builtins (`rook-eval-graphics`).

use super::axes_legend_text::{eval_base_axis, eval_base_title};
use super::plotmath_legend_text::{
    LabelStyle, PlotLabel, build_label_primitive, parse_labels_rval,
};
use super::scene_helpers::{
    active_par_snapshot, begin_auto_base_plot, push_prim_open, setup_auto_linear_window_and_vp,
};
use super::{
    arg_by_tag, as_r_dbl_vec, colors_or_default, non_null_arg_ref, opt_bool, opt_f64, opt_range2,
    slice_cycle, slice_get,
};
use rook_core::{RDouble, RInteger};
use rook_error::RookResult;
use rook_eval_core::value::{AtomicStorage, EvalOutput, RAttrs, RVal, VecBox, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_graphics::{
    ColorRgba8, FontFace, LineEnd, LineJoin, LineType, ScenePrimitive, ViewportTransform,
    generate_hcl_colors, usize_to_pt_f64,
};
use std::rc::Rc;

/// Bar rectangles and axis midpoints produced by [`layout_barplot_rects`].
struct BarplotGeometry {
    /// `(cat_0, cat_1, val_0, val_1, color_idx)` rectangles.
    bar_rects: Vec<(f64, f64, f64, f64, usize)>,
    /// Individual bar midpoints.
    mids: Vec<f64>,
    /// Per-column group centers for category labels.
    group_centers: Vec<f64>,
    /// Final category axis cursor extent.
    cursor: f64,
    /// Minimum numeric bar endpoint.
    val_min: f64,
    /// Maximum numeric bar endpoint.
    val_max: f64,
}

/// Evaluates `graphics::barplot(height, width = 1, space = NULL, names.arg = NULL, beside = FALSE, horiz = FALSE, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible numeric vector or matrix of bar midpoint coordinates.
///
/// # Errors
/// Propagates empty `height` or device errors.
pub(super) fn eval_base_barplot(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let h_arg = Vm::arg_by_tag_or_pos(args, "height", 0).unwrap_or(&RVal::Null);
    let vals: Vec<f64> = as_r_dbl_vec(h_arg, warns)
        .into_iter()
        .map(|d| {
            let v = d.to_f64();
            if v.is_finite() { v } else { 0.0 }
        })
        .collect();
    if vals.is_empty() {
        return Err(rt_err(
            "'height' must be a non-empty vector or matrix in barplot()",
        ));
    }
    let is_mat = h_arg
        .attrs()
        .and_then(|a| a.dim.as_ref())
        .is_some_and(|d| d.len() == 2);
    let (nr, nc) = if let Some(dims) = h_arg.attrs().and_then(|a| a.dim.as_ref())
        && dims.len() == 2
    {
        (slice_get(dims, 0, 1).max(1), slice_get(dims, 1, 1).max(1))
    } else {
        (1, vals.len())
    };
    let beside = opt_bool(Vm::arg_by_tag_or_pos(args, "beside", 4), false, "beside");
    let bar_w = opt_f64(Vm::arg_by_tag_or_pos(args, "width", 1), 1.0, warns).max(0.05);
    let space = opt_f64(Vm::arg_by_tag_or_pos(args, "space", 2), 0.2, warns).max(0.0);
    let geom = layout_barplot_rects(&vals, (nr, nc, is_mat), beside, (bar_w, space));

    if opt_bool(arg_by_tag(args, "plot"), true, "plot") {
        draw_barplot_scene(vm, args, (h_arg, nr, is_mat), (bar_w, space), &geom, warns);
    }

    let mids_dbl: Vec<RDouble> = geom.mids.into_iter().map(RDouble::from_f64).collect();
    let dim = if is_mat && beside {
        vec![nr, nc]
    } else {
        vec![nc, 1]
    };
    Ok(EvalOutput::invis(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(mids_dbl),
        RAttrs {
            dim: Some(dim),
            ..RAttrs::default()
        },
    )))))
}

/// Computes stacked or juxtaposed bar coordinates for [`eval_base_barplot`].
///
/// # Arguments
/// * `vals` - Sanitized finite bar height values.
/// * `shape` - `(nr, nc, is_mat)` dimensions.
/// * `beside` - Whether matrix bars are juxtaposed rather than stacked.
/// * `spacing` - `(bar_w, space)` bar width and inter-bar gap factor.
///
/// # Returns
/// [`BarplotGeometry`].
fn layout_barplot_rects(
    vals: &[f64],
    shape: (usize, usize, bool),
    beside: bool,
    spacing: (f64, f64),
) -> BarplotGeometry {
    let (nr, nc, is_mat) = shape;
    let (bar_w, space) = spacing;
    let mut bar_rects = Vec::new();
    let mut mids = Vec::new();
    let mut group_centers = Vec::with_capacity(nc);
    let mut cursor = 0.0_f64;
    let mut val_min = 0.0_f64;
    let mut val_max = 0.0_f64;

    if !is_mat || !beside {
        for c in 0..nc {
            cursor = space.mul_add(bar_w, cursor);
            let left = cursor;
            let right = left + bar_w;
            let mid = f64::midpoint(left, right);
            mids.push(mid);
            group_centers.push(mid);
            cursor = right;
            let mut pos_acc = 0.0_f64;
            let mut neg_acc = 0.0_f64;
            for r in 0..nr {
                let h_val = if is_mat {
                    slice_get(vals, r.saturating_add(c.saturating_mul(nr)), 0.0)
                } else {
                    slice_get(vals, c, 0.0)
                };
                let col_idx = if is_mat { r } else { c };
                if h_val >= 0.0 {
                    let y0 = pos_acc;
                    pos_acc += h_val;
                    val_max = val_max.max(pos_acc);
                    bar_rects.push((left, right, y0, pos_acc, col_idx));
                } else {
                    let y0 = neg_acc;
                    neg_acc += h_val;
                    val_min = val_min.min(neg_acc);
                    bar_rects.push((left, right, neg_acc, y0, col_idx));
                }
            }
        }
    } else {
        for c in 0..nc {
            cursor += bar_w;
            let grp_start = cursor;
            for r in 0..nr {
                let left = cursor;
                let right = left + bar_w;
                mids.push(f64::midpoint(left, right));
                cursor = right;
                let h_val = slice_get(vals, r.saturating_add(c.saturating_mul(nr)), 0.0);
                val_min = val_min.min(h_val);
                val_max = val_max.max(h_val);
                bar_rects.push((left, right, h_val.min(0.0), h_val.max(0.0), r));
            }
            group_centers.push(f64::midpoint(grp_start, cursor));
        }
    }
    BarplotGeometry {
        bar_rects,
        mids,
        group_centers,
        cursor,
        val_min,
        val_max,
    }
}

/// Renders bar rectangles, category names, numeric axis, and titles for `barplot()`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `src_meta` - `(h_arg, nr, is_mat)` source object and shape metadata.
/// * `spacing` - `(bar_w, space)` bar width and gap factor.
/// * `geom` - Precomputed [`BarplotGeometry`].
/// * `warns` - Coercion warning collector.
fn draw_barplot_scene(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    src_meta: (&RVal, usize, bool),
    spacing: (f64, f64),
    geom: &BarplotGeometry,
    warns: &mut Vec<&'static str>,
) {
    let (h_arg, nr, is_mat) = src_meta;
    let (bar_w, space) = spacing;
    let horiz = opt_bool(Vm::arg_by_tag_or_pos(args, "horiz", 5), false, "horiz");
    begin_auto_base_plot(vm);
    let mut val_max = geom.val_max;
    if (val_max - geom.val_min).abs() <= 1e-12 {
        val_max = geom.val_min + 1.0;
    }
    let cat_lim = [0.0, space.mul_add(bar_w, geom.cursor)];
    let num_lim = [geom.val_min, val_max * 1.04];
    let (auto_horiz_lim, auto_vert_lim) = if horiz {
        (num_lim, cat_lim)
    } else {
        (cat_lim, num_lim)
    };
    let x_lim = opt_range2(arg_by_tag(args, "xlim"), auto_horiz_lim, warns);
    let y_lim = opt_range2(arg_by_tag(args, "ylim"), auto_vert_lim, warns);
    let vp = setup_auto_linear_window_and_vp(vm, x_lim, y_lim, None, false);

    let pal = vm.graphics_mgr.palette.clone();
    let def_cols: Vec<ColorRgba8> = (0..nr.max(1))
        .map(|i| {
            let lvl = if nr <= 1 {
                0.75
            } else {
                0.6_f64.mul_add(
                    usize_to_pt_f64(i) / usize_to_pt_f64(nr.saturating_sub(1)),
                    0.3,
                )
            };
            ColorRgba8::from_gray_unit(lvl, None).unwrap_or(ColorRgba8::rgb(190, 190, 190))
        })
        .collect();
    let fills = arg_by_tag(args, "col")
        .and_then(non_null_arg_ref)
        .map_or(def_cols, |cv| {
            colors_or_default(Some(cv), &pal, ColorRgba8::rgb(190, 190, 190), warns)
        });
    let border = slice_get(
        &colors_or_default(arg_by_tag(args, "border"), &pal, ColorRgba8::BLACK, warns),
        0,
        ColorRgba8::BLACK,
    );

    for &(c0, c1, v0, v1, col_idx) in &geom.bar_rects {
        let (px0, py0, px1, py1) = if horiz {
            (
                vp.native_x_to_pt(v0),
                vp.native_y_to_pt(c0),
                vp.native_x_to_pt(v1),
                vp.native_y_to_pt(c1),
            )
        } else {
            (
                vp.native_x_to_pt(c0),
                vp.native_y_to_pt(v0),
                vp.native_x_to_pt(c1),
                vp.native_y_to_pt(v1),
            )
        };
        let fc = slice_cycle(&fills, col_idx, ColorRgba8::rgb(190, 190, 190));
        push_prim_open(
            vm,
            ScenePrimitive::Rect {
                x: px0.min(px1),
                y: py0.min(py1),
                width: (px1 - px0).abs(),
                height: (py1 - py0).abs(),
                fill: (!fc.is_transparent()).then_some(fc),
                stroke: (!border.is_transparent()).then_some(border),
                lwd: 1.0,
                lty: LineType::Solid,
            },
        );
    }

    decorate_barplot_axes(vm, args, (h_arg, is_mat, horiz), &geom.group_centers, warns);
}

/// Emits category labels, numeric axis, and titles for [`draw_barplot_scene`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `flags` - `(h_arg, is_mat, horiz)` source object and orientation flags.
/// * `group_centers` - Category center positions.
/// * `warns` - Coercion warning collector.
fn decorate_barplot_axes(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    flags: (&RVal, bool, bool),
    group_centers: &[f64],
    warns: &mut Vec<&'static str>,
) {
    let (h_arg, is_mat, horiz) = flags;
    let names_arg = Vm::arg_by_tag_or_pos(args, "names.arg", 3)
        .cloned()
        .or_else(|| {
            h_arg.attrs().and_then(|a| {
                if is_mat {
                    a.dimnames
                        .as_ref()
                        .and_then(|dn| dn.get(1))
                        .and_then(Clone::clone)
                        .map(RVal::chr_vec)
                } else {
                    a.names.clone().map(RVal::chr_vec)
                }
            })
        });
    if let Some(nv) = names_arg {
        let cat_side = if horiz { 2 } else { 1 };
        let _ = eval_base_axis(
            vm,
            &[
                (
                    Some("side".to_owned()),
                    RVal::scalar_int(RInteger::from_raw_abi(cat_side)),
                ),
                (
                    Some("at".to_owned()),
                    RVal::dbl_vec(
                        group_centers
                            .iter()
                            .copied()
                            .map(RDouble::from_f64)
                            .collect(),
                    ),
                ),
                (Some("labels".to_owned()), nv),
                (Some("tick".to_owned()), RVal::scalar_bool(false)),
            ],
            warns,
        );
    }
    if opt_bool(arg_by_tag(args, "axes"), true, "axes") {
        let num_side = if horiz { 1 } else { 2 };
        let _ = eval_base_axis(
            vm,
            &[(
                Some("side".to_owned()),
                RVal::scalar_int(RInteger::from_raw_abi(num_side)),
            )],
            warns,
        );
    }
    let mut t_args = Vec::new();
    for k in ["main", "xlab", "ylab"] {
        if let Some(v) = arg_by_tag(args, k) {
            t_args.push((Some(k.to_owned()), v.clone()));
        }
    }
    if !t_args.is_empty() {
        let _ = eval_base_title(vm, &t_args, warns);
    }
}

/// Evaluates `graphics::pie(x, labels = names(x), edges = 200, radius = 0.8, clockwise = FALSE, ...)`.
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
/// Returns [`rook_error::RookError::Runtime`] if `x` values are non-positive.
pub(super) fn eval_base_pie(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let x_arg = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let vals: Vec<f64> = as_r_dbl_vec(x_arg, warns)
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    if vals.is_empty() || vals.iter().any(|&v| !v.is_finite() || v <= 0.0) {
        return Err(rt_err("'x' values must be positive in pie()"));
    }
    let mut labels = parse_labels_rval(Vm::arg_by_tag_or_pos(args, "labels", 1));
    if labels.is_empty() {
        labels = x_arg.attrs().and_then(|a| a.names.as_ref()).map_or_else(
            || {
                (1..=vals.len())
                    .map(|i| PlotLabel::Text(i.to_string()))
                    .collect()
            },
            |nms| {
                nms.iter()
                    .enumerate()
                    .map(|(i, opt)| {
                        let def_lbl = i.saturating_add(1).to_string();
                        PlotLabel::Text(opt.clone().unwrap_or(def_lbl))
                    })
                    .collect()
            },
        );
    }
    let radius = opt_f64(Vm::arg_by_tag_or_pos(args, "radius", 3), 0.8, warns).clamp(0.1, 1.0);
    let clockwise = opt_bool(
        Vm::arg_by_tag_or_pos(args, "clockwise", 4),
        false,
        "clockwise",
    );
    let def_init = if clockwise { 90.0 } else { 0.0 };
    let init_deg = opt_f64(
        Vm::arg_by_tag_or_pos(args, "init.angle", 5),
        def_init,
        warns,
    );

    begin_auto_base_plot(vm);
    let vp = setup_auto_linear_window_and_vp(vm, [-1.0, 1.0], [-1.0, 1.0], Some(1.0), true);

    let pal = vm.graphics_mgr.palette.clone();
    let fb_pie = vec![ColorRgba8::WHITE];
    let def_pie_cols =
        generate_hcl_colors(vals.len().max(1), "Spectral", None, false).unwrap_or(fb_pie);
    let fills = arg_by_tag(args, "col")
        .and_then(non_null_arg_ref)
        .map_or(def_pie_cols, |cv| {
            colors_or_default(Some(cv), &pal, ColorRgba8::WHITE, warns)
        });
    let border = slice_get(
        &colors_or_default(arg_by_tag(args, "border"), &pal, ColorRgba8::BLACK, warns),
        0,
        ColorRgba8::BLACK,
    );

    draw_pie_slices(
        vm,
        &vp,
        &vals,
        &labels,
        (&fills, border),
        (radius, clockwise, init_deg),
    );
    if let Some(mv) = arg_by_tag(args, "main") {
        let _ = eval_base_title(vm, &[(Some("main".to_owned()), mv.clone())], warns);
    }
    Ok(EvalOutput::invis(RVal::Null))
}

/// Emits wedge polygons, radial ticks, and outer labels for [`eval_base_pie`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `vp` - Active [`ViewportTransform`].
/// * `vals` - Positive numeric slice weights.
/// * `labels` - Slice labels.
/// * `colors` - `(fills, border)` slice fill vector and stroke color.
/// * `polar` - `(radius, clockwise, init_deg)` polar geometry parameters.
fn draw_pie_slices(
    vm: &mut Vm,
    vp: &ViewportTransform,
    vals: &[f64],
    labels: &[PlotLabel],
    colors: (&[ColorRgba8], ColorRgba8),
    polar: (f64, bool, f64),
) {
    let (fills, border) = colors;
    let (radius, clockwise, init_deg) = polar;
    let total: f64 = vals.iter().copied().sum();
    let ps_snap = active_par_snapshot(vm);
    let center_horiz_pt = vp.native_x_to_pt(0.0);
    let center_vert_pt = vp.native_y_to_pt(0.0);
    let dir = if clockwise { -1.0 } else { 1.0 };
    let mut cur_rad = init_deg.to_radians();

    for (idx, &v) in vals.iter().enumerate() {
        let sweep = dir * 2.0 * core::f64::consts::PI * (v / total);
        let next_rad = cur_rad + sweep;
        let n_arc = ((sweep.abs() / (2.0 * core::f64::consts::PI)) * 96.0)
            .ceil()
            .max(4.0);
        let n_steps = (4_usize..=128)
            .find(|&u| usize_to_pt_f64(u) >= n_arc)
            .unwrap_or(128);
        let mut ring = Vec::with_capacity(n_steps.saturating_add(2));
        ring.push((center_horiz_pt, center_vert_pt));
        for s in 0..=n_steps {
            let t = usize_to_pt_f64(s) / usize_to_pt_f64(n_steps);
            let ang = t.mul_add(sweep, cur_rad);
            ring.push((
                vp.native_x_to_pt(radius * ang.cos()),
                vp.native_y_to_pt(radius * ang.sin()),
            ));
        }
        let fc = slice_cycle(fills, idx, ColorRgba8::WHITE);
        push_prim_open(
            vm,
            ScenePrimitive::Polygon {
                rings: vec![ring],
                fill: Some(fc),
                stroke: (!border.is_transparent()).then_some(border),
                lwd: 1.0,
                lty: LineType::Solid,
                even_odd: false,
            },
        );

        let mid_ang = 0.5_f64.mul_add(sweep, cur_rad);
        let t0 = (
            vp.native_x_to_pt(radius * mid_ang.cos()),
            vp.native_y_to_pt(radius * mid_ang.sin()),
        );
        let t1 = (
            vp.native_x_to_pt(1.05 * radius * mid_ang.cos()),
            vp.native_y_to_pt(1.05 * radius * mid_ang.sin()),
        );
        push_prim_open(
            vm,
            ScenePrimitive::Polyline {
                points: vec![t0, t1],
                stroke: ColorRgba8::BLACK,
                lwd: 0.8,
                lty: LineType::Solid,
                lend: LineEnd::Round,
                ljoin: LineJoin::Round,
            },
        );
        if let Some(lbl) = labels.get(idx) {
            let lx = vp.native_x_to_pt(1.13 * radius * mid_ang.cos());
            let ly = vp.native_y_to_pt(1.13 * radius * mid_ang.sin());
            let h_adj = if mid_ang.cos() >= 0.0 { 0.0 } else { 1.0 };
            push_prim_open(
                vm,
                build_label_primitive(
                    lx,
                    ly,
                    lbl,
                    LabelStyle {
                        col: ColorRgba8::BLACK,
                        font_size_pt: ps_snap.ps * ps_snap.cex,
                        face: FontFace::Plain,
                        family: &ps_snap.family,
                        h_adj,
                        v_adj: 0.5,
                        rot_deg: 0.0,
                    },
                ),
            );
        }
        cur_rad = next_rad;
    }
}
