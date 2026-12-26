// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 2D surface and matrix plots (`image`, `contour`, `filled.contour`, `pairs`, `matplot*`).

use super::axes_legend_text::{
    compute_pretty_ticks, eval_base_axis, eval_base_box, eval_base_title,
};
use super::base_highlevel::eval_base_plot_default;
use super::par_layout::{apply_plot_window, prepare_base_viewport_and_clip};
use super::plotmath_legend_text::eval_base_text;
use super::scene_helpers::{
    XySeriesStyle, active_par_snapshot, begin_auto_base_plot, draw_xy_series,
    ensure_open_graphics_device, push_prim_open,
};
use super::{
    arg_by_tag, as_chr_vec, as_f64_vec, as_r_dbl_vec, auto_data_limits, colors_or_default,
    ltys_or_default, non_null_arg_ref, opt_bool, opt_f64, opt_range2, opt_str, parse_finite_range2,
    parse_pchs_rval, scalar_f64, slice_cycle, slice_get,
};
use rook_core::{RDouble, RInteger};
use rook_error::RookResult;
use rook_eval_core::coerce::to_int_vec;
use rook_eval_core::value::{EvalOutput, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_graphics::{
    ColorRgba8, LineEnd, LineJoin, LineType, ScenePrimitive, ViewportTransform,
    generate_hcl_colors, usize_to_pt_f64,
};

/// Unpacked `(x_coords, y_coords, z_col_major, nx, ny)` surface grid for `image()` and `contour()`.
type SurfaceGrid = (Vec<f64>, Vec<f64>, Vec<f64>, usize, usize);

/// Isoline segment endpoint pair `((x0, y0), (x1, y1))` in Marching Squares.
type EdgeSegment = ((f64, f64), (f64, f64));

/// Flattened `(nrows, ncols, col_major_values)` matrix view for `matplot*`.
type MatplotMatrix = (usize, usize, Vec<f64>);

/// Returns `true` when `name` is `image`, `contour`, `filled.contour`, `pairs`, or `matplot*`.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` if `name` is handled by `base_2d_surfaces`.
#[inline]
pub(super) fn is_surface_builtin(name: &str) -> bool {
    matches!(
        name,
        "image" | "contour" | "filled.contour" | "pairs" | "matplot" | "matlines" | "matpoints"
    )
}

/// Dispatches `image`, `contour`, `filled.contour`, `pairs`, `matplot`, `matlines`, and `matpoints`.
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
/// Propagates surface dimension, column count, or device errors.
pub(super) fn eval_surface_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    match name {
        "image" => eval_base_image(vm, args, warns),
        "contour" => eval_base_contour(vm, args, warns),
        "filled.contour" => eval_base_filled_contour(vm, args, warns),
        "pairs" => eval_base_pairs(vm, args, warns),
        _ => eval_base_matplot(vm, name, args, warns),
    }
}

/// Unpacks `(x_grid, y_grid, z_col_major, nx, ny)` for `image(...)` and `contour(...)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// [`SurfaceGrid`] coordinates and `nx x ny` column-major `z` matrix.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] when `z` is not a non-empty 2D matrix.
fn unpack_xyz_surface(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<SurfaceGrid> {
    let z_explicit = arg_by_tag(args, "z");
    let x_first = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let y_second = Vm::arg_by_tag_or_pos(args, "y", 1).and_then(non_null_arg_ref);
    let z_third =
        z_explicit.or_else(|| Vm::arg_by_tag_or_pos(args, "z", 2).and_then(non_null_arg_ref));

    let (z_mat, x_opt, y_opt) =
        z_third.map_or((x_first, None, None), |zv| (zv, Some(x_first), y_second));
    let dims = z_mat
        .attrs()
        .and_then(|a| a.dim.as_ref())
        .filter(|d| d.len() == 2)
        .ok_or_else(|| rt_err("'z' must be a 2D numeric matrix"))?;
    let nx = slice_get(dims, 0, 0);
    let ny = slice_get(dims, 1, 0);
    if nx == 0 || ny == 0 {
        return Err(rt_err("'z' matrix must be non-empty"));
    }
    let zs = as_f64_vec(z_mat, warns);
    let xs: Vec<f64> = x_opt.and_then(non_null_arg_ref).map_or_else(
        || {
            (0..nx)
                .map(|i| {
                    if nx <= 1 {
                        0.0
                    } else {
                        usize_to_pt_f64(i) / usize_to_pt_f64(nx.saturating_sub(1))
                    }
                })
                .collect()
        },
        |xv| as_f64_vec(xv, warns),
    );
    let ys: Vec<f64> = y_opt.and_then(non_null_arg_ref).map_or_else(
        || {
            (0..ny)
                .map(|j| {
                    if ny <= 1 {
                        0.0
                    } else {
                        usize_to_pt_f64(j) / usize_to_pt_f64(ny.saturating_sub(1))
                    }
                })
                .collect()
        },
        |yv| as_f64_vec(yv, warns),
    );
    Ok((xs, ys, zs, nx, ny))
}

/// Expands `m` cell centers into `m + 1` cell boundary coordinates for `image()`.
///
/// # Arguments
/// * `centers` - Cell center coordinates.
///
/// # Returns
/// Vector of `centers.len() + 1` cell edge coordinates.
fn compute_image_cell_edges(centers: &[f64]) -> Vec<f64> {
    let m = centers.len();
    if m == 1 {
        let c = slice_get(centers, 0, 0.0);
        return vec![c - 0.5, c + 0.5];
    }
    let mut edges = Vec::with_capacity(m.saturating_add(1));
    let c0 = slice_get(centers, 0, 0.0);
    let c1 = slice_get(centers, 1, c0 + 1.0);
    edges.push((-0.5_f64).mul_add(c1 - c0, c0));
    for i in 0..m.saturating_sub(1) {
        edges.push(f64::midpoint(
            slice_get(centers, i, 0.0),
            slice_get(centers, i.saturating_add(1), 0.0),
        ));
    }
    let cm2 = slice_get(centers, m.saturating_sub(2), 0.0);
    let cm1 = slice_get(centers, m.saturating_sub(1), cm2 + 1.0);
    edges.push(0.5_f64.mul_add(cm1 - cm2, cm1));
    edges
}

/// Evaluates `graphics::image(x, y, z, zlim, xlim, ylim, col = hcl.colors(12, "YlOrRd", rev = TRUE), ...)`.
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
/// Propagates matrix shape, `zlim`, or device errors.
fn eval_base_image(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let (xs, ys, zs, nx, ny) = unpack_xyz_surface(args, warns)?;
    let x_edges = if xs.len() == nx.saturating_add(1) {
        xs
    } else {
        compute_image_cell_edges(&xs)
    };
    let y_edges = if ys.len() == ny.saturating_add(1) {
        ys
    } else {
        compute_image_cell_edges(&ys)
    };

    let z_lim = match arg_by_tag(args, "zlim").and_then(non_null_arg_ref) {
        Some(zlv) => parse_finite_range2(zlv, "zlim", warns)?,
        None => auto_data_limits(&zs, false),
    };
    let pal = vm.graphics_mgr.palette.clone();
    let fb_heat = vec![ColorRgba8::BLACK, ColorRgba8::WHITE];
    let def_heat = generate_hcl_colors(12, "YlOrRd", None, true).unwrap_or(fb_heat);
    let cols = arg_by_tag(args, "col")
        .and_then(non_null_arg_ref)
        .map_or(def_heat, |cv| {
            colors_or_default(Some(cv), &pal, ColorRgba8::WHITE, warns)
        });

    let add = opt_bool(arg_by_tag(args, "add"), false, "add");
    if !add {
        setup_tight_image_window(vm, &x_edges, &y_edges);
    }
    let vp = prepare_base_viewport_and_clip(vm, "image", false)?;
    emit_image_cells(vm, &vp, (&x_edges, &y_edges, &zs), (nx, ny), z_lim, &cols);
    emit_surface_axes_and_titles(vm, args, add, warns);
    Ok(EvalOutput::invis(RVal::Null))
}

/// Initializes a tight (`xaxs = "i"`, `yaxs = "i"`) base plot window spanning `(x_edges, y_edges)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x_edges` - Horizontal cell boundary coordinates.
/// * `y_edges` - Vertical cell boundary coordinates.
fn setup_tight_image_window(vm: &mut Vm, x_edges: &[f64], y_edges: &[f64]) {
    ensure_open_graphics_device(vm);
    let active = vm.graphics_mgr.active_id;
    for (&id, dev) in &mut vm.graphics_mgr.devices {
        if Some(id) == active {
            dev.begin_base_plot_frame();
            dev.par.xaxs = 'i';
            dev.par.yaxs = 'i';
        }
    }
    let x_lim = [
        slice_get(x_edges, 0, 0.0),
        slice_get(x_edges, x_edges.len().saturating_sub(1), 1.0),
    ];
    let y_lim = [
        slice_get(y_edges, 0, 0.0),
        slice_get(y_edges, y_edges.len().saturating_sub(1), 1.0),
    ];
    let _ = apply_plot_window(vm, x_lim, y_lim, "", None);
    let active = vm.graphics_mgr.active_id;
    for (&id, dev) in &mut vm.graphics_mgr.devices {
        if Some(id) == active {
            dev.par.xaxs = 'r';
            dev.par.yaxs = 'r';
        }
    }
}

/// Emits filled heatmap rectangles for every finite in-range `(ix, iy)` cell of `image()`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `vp` - Active [`ViewportTransform`].
/// * `grid_data` - `(x_edges, y_edges, zs)` slices.
/// * `dims` - `(nx, ny)` cell counts.
/// * `z_lim` - `[z_min, z_max]` intensity range.
/// * `cols` - Color ramp slice.
fn emit_image_cells(
    vm: &mut Vm,
    vp: &ViewportTransform,
    grid_data: (&[f64], &[f64], &[f64]),
    dims: (usize, usize),
    z_lim: [f64; 2],
    cols: &[ColorRgba8],
) {
    let (x_edges, y_edges, zs) = grid_data;
    let (nx, ny) = dims;
    let z_span = (z_lim[1] - z_lim[0]).max(1e-12);
    let n_cols = cols.len().max(1);
    for ix in 0..nx {
        let px0 = vp.native_x_to_pt(slice_get(x_edges, ix, 0.0));
        let px1 = vp.native_x_to_pt(slice_get(x_edges, ix.saturating_add(1), 1.0));
        for iy in 0..ny {
            let zv = slice_get(zs, ix.saturating_add(iy.saturating_mul(nx)), f64::NAN);
            if !zv.is_finite() || zv < z_lim[0] || zv > z_lim[1] {
                continue;
            }
            let py0 = vp.native_y_to_pt(slice_get(y_edges, iy, 0.0));
            let py1 = vp.native_y_to_pt(slice_get(y_edges, iy.saturating_add(1), 1.0));
            let t = ((zv - z_lim[0]) / z_span).clamp(0.0, 0.999_999);
            let pos_f = (t * usize_to_pt_f64(n_cols)).floor();
            let c_idx = (0..n_cols)
                .rfind(|&k| usize_to_pt_f64(k) <= pos_f)
                .unwrap_or(0);
            let fc = slice_get(cols, c_idx, ColorRgba8::WHITE);
            push_prim_open(
                vm,
                ScenePrimitive::Rect {
                    x: px0.min(px1),
                    y: py0.min(py1),
                    width: (px1 - px0).abs(),
                    height: (py1 - py0).abs(),
                    fill: Some(fc),
                    stroke: None,
                    lwd: 0.0,
                    lty: LineType::Blank,
                },
            );
        }
    }
}

/// Emits default axes, frame box, and titles when `!add` for `image()` and `contour()`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `add` - Whether overlaying onto an existing plot.
/// * `warns` - Coercion warning collector.
fn emit_surface_axes_and_titles(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    add: bool,
    warns: &mut Vec<&'static str>,
) {
    if add {
        return;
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
        let _ = eval_base_box(vm, &[], warns);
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

/// Evaluates `graphics::contour(x, y, z, nlevels = 10, levels = NULL, col, lty, lwd, add = FALSE, ...)`
/// using clean-room Marching Squares isoline extraction.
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
/// Propagates surface dimension (`nx < 2 || ny < 2`) or device errors.
fn eval_base_contour(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let grid = unpack_xyz_surface(args, warns)?;
    let (ref xs, ref ys, ref zs, nx, ny) = grid;
    if nx < 2 || ny < 2 {
        return Err(rt_err("'z' must be at least a 2x2 matrix in contour()"));
    }
    let nlevels = arg_by_tag(args, "nlevels")
        .and_then(|v| to_int_vec(v, warns).ok())
        .and_then(|iv| iv.first().copied())
        .and_then(RInteger::to_finite_i32)
        .and_then(|i| usize::try_from(i).ok())
        .unwrap_or(10)
        .max(1);
    let levels: Vec<f64> = arg_by_tag(args, "levels")
        .and_then(non_null_arg_ref)
        .map_or_else(
            || {
                let z_lim = auto_data_limits(zs, false);
                compute_pretty_ticks(z_lim[0], z_lim[1], nlevels)
            },
            |lv| {
                as_r_dbl_vec(lv, warns)
                    .into_iter()
                    .map(RDouble::to_f64)
                    .filter(|v| v.is_finite())
                    .collect()
            },
        );

    let add = opt_bool(arg_by_tag(args, "add"), false, "add");
    if !add {
        begin_auto_base_plot(vm);
        let _ = apply_plot_window(
            vm,
            auto_data_limits(xs, false),
            auto_data_limits(ys, false),
            "",
            None,
        );
    }
    let vp = prepare_base_viewport_and_clip(vm, "contour", false)?;
    let ps_snap = active_par_snapshot(vm);
    let pal = vm.graphics_mgr.palette.clone();
    let cols = colors_or_default(arg_by_tag(args, "col"), &pal, ps_snap.fg, warns);
    let ltys = ltys_or_default(arg_by_tag(args, "lty"), ps_snap.lty, warns);
    let lwd = opt_f64(arg_by_tag(args, "lwd"), ps_snap.lwd, warns).max(0.1);

    for (lvl_idx, &lvl) in levels.iter().enumerate() {
        let stroke = slice_cycle(&cols, lvl_idx, ps_snap.fg);
        let lty = slice_cycle(&ltys, lvl_idx, ps_snap.lty);
        if lty != LineType::Blank {
            trace_contour_level(
                vm,
                &vp,
                &grid,
                lvl,
                (stroke, lwd, lty),
                (ps_snap.lend, ps_snap.ljoin),
            );
        }
    }
    emit_surface_axes_and_titles(vm, args, add, warns);
    Ok(EvalOutput::invis(RVal::Null))
}

/// Traces Marching Squares isoline segments across `grid` at threshold `lvl`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `vp` - Active [`ViewportTransform`].
/// * `grid` - Unpacked [`SurfaceGrid`].
/// * `lvl` - Isoline elevation value.
/// * `stroke_spec` - `(stroke, lwd, lty)` line styling.
/// * `caps` - `(LineEnd, LineJoin)` cap and join style.
fn trace_contour_level(
    vm: &mut Vm,
    vp: &ViewportTransform,
    grid: &SurfaceGrid,
    lvl: f64,
    stroke_spec: (ColorRgba8, f64, LineType),
    caps: (LineEnd, LineJoin),
) {
    let (xs, ys, zs, nx, ny) = grid;
    let (stroke, lwd, lty) = stroke_spec;
    let (lend, ljoin) = caps;
    let interp_edge = |p_a: (f64, f64), z_a: f64, p_b: (f64, f64), z_b: f64| -> (f64, f64) {
        let dz = z_b - z_a;
        let t = if dz.abs() <= 1e-12 {
            0.5
        } else {
            ((lvl - z_a) / dz).clamp(0.0, 1.0)
        };
        (
            t.mul_add(p_b.0 - p_a.0, p_a.0),
            t.mul_add(p_b.1 - p_a.1, p_a.1),
        )
    };

    for i in 0..nx.saturating_sub(1) {
        let x0 = slice_get(xs, i, 0.0);
        let x1 = slice_get(xs, i.saturating_add(1), 1.0);
        for j in 0..ny.saturating_sub(1) {
            let y0 = slice_get(ys, j, 0.0);
            let y1 = slice_get(ys, j.saturating_add(1), 1.0);
            let z00 = slice_get(zs, i.saturating_add(j.saturating_mul(*nx)), f64::NAN);
            let z10 = slice_get(
                zs,
                i.saturating_add(1).saturating_add(j.saturating_mul(*nx)),
                f64::NAN,
            );
            let z11 = slice_get(
                zs,
                i.saturating_add(1)
                    .saturating_add(j.saturating_add(1).saturating_mul(*nx)),
                f64::NAN,
            );
            let z01 = slice_get(
                zs,
                i.saturating_add(j.saturating_add(1).saturating_mul(*nx)),
                f64::NAN,
            );
            if ![z00, z10, z11, z01].into_iter().all(f64::is_finite) {
                continue;
            }
            let mut mask = 0_u8;
            if z00 >= lvl {
                mask |= 1;
            }
            if z10 >= lvl {
                mask |= 2;
            }
            if z11 >= lvl {
                mask |= 4;
            }
            if z01 >= lvl {
                mask |= 8;
            }

            let e_bot = interp_edge((x0, y0), z00, (x1, y0), z10);
            let e_rgt = interp_edge((x1, y0), z10, (x1, y1), z11);
            let e_top = interp_edge((x0, y1), z01, (x1, y1), z11);
            let e_lft = interp_edge((x0, y0), z00, (x0, y1), z01);
            let pairs: &[EdgeSegment] = match mask {
                1 | 14 => &[(e_lft, e_bot)],
                2 | 13 => &[(e_bot, e_rgt)],
                3 | 12 => &[(e_lft, e_rgt)],
                4 | 11 => &[(e_rgt, e_top)],
                5 => &[(e_lft, e_top), (e_bot, e_rgt)],
                6 | 9 => &[(e_bot, e_top)],
                7 | 8 => &[(e_lft, e_top)],
                10 => &[(e_lft, e_bot), (e_rgt, e_top)],
                _ => &[],
            };
            for &(pa, pb) in pairs {
                push_prim_open(
                    vm,
                    ScenePrimitive::Polyline {
                        points: vec![
                            (vp.native_x_to_pt(pa.0), vp.native_y_to_pt(pa.1)),
                            (vp.native_x_to_pt(pb.0), vp.native_y_to_pt(pb.1)),
                        ],
                        stroke,
                        lwd,
                        lty,
                        lend,
                        ljoin,
                    },
                );
            }
        }
    }
}

/// Evaluates `graphics::filled.contour(x, y, z, nlevels = 20, col, main, xlab, ylab, ...)`.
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
/// Propagates `image` or `contour` errors.
fn eval_base_filled_contour(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let nlevels = arg_by_tag(args, "nlevels")
        .and_then(|v| to_int_vec(v, warns).ok())
        .and_then(|iv| iv.first().copied())
        .and_then(RInteger::to_finite_i32)
        .and_then(|i| usize::try_from(i).ok())
        .unwrap_or(20)
        .max(2);
    let mut img_args = args.to_vec();
    if arg_by_tag(args, "col").is_none() {
        let cols = generate_hcl_colors(nlevels, "YlOrRd", None, true).unwrap_or_default();
        img_args.push((
            Some("col".to_owned()),
            RVal::chr_vec(cols.into_iter().map(|c| Some(c.to_hex_string())).collect()),
        ));
    }
    let _ = eval_base_image(vm, &img_args, warns)?;
    let mut cnt_args: Vec<(Option<String>, RVal)> = args
        .iter()
        .filter(|(t, _)| t.as_deref() != Some("col"))
        .cloned()
        .collect();
    cnt_args.push((Some("add".to_owned()), RVal::scalar_bool(true)));
    let _ = eval_base_contour(vm, &cnt_args, warns)?;
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `graphics::pairs(x, labels, main = NULL, ...)` scatterplot matrix.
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
/// Propagates `< 2` column or plotting errors.
fn eval_base_pairs(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let (cols_data, labels) = extract_pairs_columns(args, warns)?;
    ensure_open_graphics_device(vm);
    let k = cols_data.len();
    let mut prev_par = (
        [1, 1],
        rook_rt_graphics::MultiFigureOrder::RowMajor,
        [5.1, 4.1, 4.1, 2.1],
    );
    let active = vm.graphics_mgr.active_id;
    for (&id, dev) in &mut vm.graphics_mgr.devices {
        if Some(id) == active {
            prev_par = (dev.par.mfgrid, dev.par.mf_order, dev.par.mar);
            dev.par.mfgrid = [k, k];
            dev.par.mf_order = rook_rt_graphics::MultiFigureOrder::RowMajor;
            dev.par.mf_next_cell = 0;
            dev.par.mar = [2.0, 2.0, 2.0, 2.0];
            dev.par
                .recompute_plt_from_margins(dev.width_pt, dev.height_pt);
        }
    }

    for r in 0..k {
        for c in 0..k {
            if r == c {
                begin_auto_base_plot(vm);
                let _ = apply_plot_window(vm, [0.0, 1.0], [0.0, 1.0], "", None);
                let _ = eval_base_box(vm, &[], warns);
                let lbl = labels.get(r).cloned().unwrap_or_default();
                let _ = eval_base_text(
                    vm,
                    &[
                        (Some("x".to_owned()), scalar_f64(0.5)),
                        (Some("y".to_owned()), scalar_f64(0.5)),
                        (Some("labels".to_owned()), RVal::scalar_str(lbl)),
                        (Some("cex".to_owned()), scalar_f64(1.2)),
                    ],
                    warns,
                );
            } else {
                let xv = cols_data.get(c).cloned().unwrap_or(RVal::Null);
                let yv = cols_data.get(r).cloned().unwrap_or(RVal::Null);
                let _ = eval_base_plot_default(
                    vm,
                    &[
                        (Some("x".to_owned()), xv),
                        (Some("y".to_owned()), yv),
                        (Some("xlab".to_owned()), RVal::scalar_str(String::new())),
                        (Some("ylab".to_owned()), RVal::scalar_str(String::new())),
                    ],
                    warns,
                );
            }
        }
    }

    let active = vm.graphics_mgr.active_id;
    for (&id, dev) in &mut vm.graphics_mgr.devices {
        if Some(id) == active {
            dev.par.mfgrid = prev_par.0;
            dev.par.mf_order = prev_par.1;
            dev.par.mf_next_cell = 0;
            dev.par.mar = prev_par.2;
            dev.par.fig = [0.0, 1.0, 0.0, 1.0];
            dev.par
                .recompute_plt_from_margins(dev.width_pt, dev.height_pt);
        }
    }
    Ok(EvalOutput::invis(RVal::Null))
}

/// Extracts `(cols_data, labels)` from a data.frame/list or 2D matrix for `pairs()`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `(cols_data, labels)` pair with `>= 2` columns.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] when fewer than 2 columns are present.
fn extract_pairs_columns(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<(Vec<RVal>, Vec<String>)> {
    let x_arg = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let mut cols_data: Vec<RVal> = Vec::new();
    let mut labels: Vec<String> = Vec::new();
    if let RVal::List(lb) = x_arg {
        for (idx, elem) in lb.elems.iter().enumerate() {
            cols_data.push(RVal::dbl_vec(as_r_dbl_vec(elem, warns)));
            let def_nm = format!("Var {}", idx.saturating_add(1));
            let nm = lb
                .attrs
                .names
                .as_ref()
                .and_then(|ns| ns.get(idx))
                .and_then(Clone::clone)
                .unwrap_or(def_nm);
            labels.push(nm);
        }
    } else if let Some(dims) = x_arg.attrs().and_then(|a| a.dim.as_ref())
        && dims.len() == 2
    {
        let nr = slice_get(dims, 0, 0);
        let nc = slice_get(dims, 1, 0);
        let flat = as_r_dbl_vec(x_arg, warns);
        let col_names = x_arg
            .attrs()
            .and_then(|a| a.dimnames.as_ref())
            .and_then(|dn| dn.get(1))
            .and_then(Clone::clone)
            .unwrap_or_default();
        for c in 0..nc {
            let col_slice: Vec<RDouble> = flat
                .iter()
                .skip(c.saturating_mul(nr))
                .take(nr)
                .copied()
                .collect();
            cols_data.push(RVal::dbl_vec(col_slice));
            let def_nm = format!("Var {}", c.saturating_add(1));
            labels.push(col_names.get(c).cloned().flatten().unwrap_or(def_nm));
        }
    }
    if cols_data.len() < 2 {
        return Err(rt_err("'x' must have at least 2 columns in pairs()"));
    }
    if let Some(lv) = Vm::arg_by_tag_or_pos(args, "labels", 1).and_then(non_null_arg_ref) {
        for (idx, opt_s) in as_chr_vec(lv).into_iter().enumerate() {
            if let Some(dst) = labels.get_mut(idx)
                && let Some(s) = opt_s
            {
                *dst = s;
            }
        }
    }
    Ok((cols_data, labels))
}

/// Evaluates `graphics::matplot`, `matlines`, and `matpoints`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"matplot"`, `"matlines"`, or `"matpoints"`.
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible `NULL`.
///
/// # Errors
/// Propagates row-count mismatch or plotting errors.
fn eval_base_matplot(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let ((rows_x, cols_x, flat_x), (rows_y, cols_y, flat_y)) = coerce_matplot_inputs(args, warns)?;
    let def_type = if name == "matlines" { "l" } else { "p" };
    let type_str = opt_str(Vm::arg_by_tag_or_pos(args, "type", 2), def_type);
    let type_chars: Vec<char> = type_str.chars().collect();
    let add = name != "matplot" || opt_bool(arg_by_tag(args, "add"), false, "add");
    if !add {
        begin_auto_base_plot(vm);
        let x_lim = opt_range2(
            arg_by_tag(args, "xlim"),
            auto_data_limits(&flat_x, false),
            warns,
        );
        let y_lim = opt_range2(
            arg_by_tag(args, "ylim"),
            auto_data_limits(&flat_y, false),
            warns,
        );
        let _ = apply_plot_window(vm, x_lim, y_lim, "", None);
    }

    let pal = vm.graphics_mgr.palette.clone();
    let def_cols: Vec<ColorRgba8> = (1..=6)
        .map(|idx| ColorRgba8::from_palette_index(idx, &pal))
        .collect();
    let cols = arg_by_tag(args, "col")
        .and_then(non_null_arg_ref)
        .map_or(def_cols, |cv| {
            colors_or_default(Some(cv), &pal, ColorRgba8::BLACK, warns)
        });
    let def_ltys: Vec<LineType> = (1..=5).map(LineType::from_code).collect();
    let ltys = arg_by_tag(args, "lty")
        .and_then(non_null_arg_ref)
        .map_or(def_ltys, |lv| {
            ltys_or_default(Some(lv), LineType::Solid, warns)
        });
    let pchs = parse_pchs_rval(arg_by_tag(args, "pch"), 1, warns);
    let lwd = opt_f64(arg_by_tag(args, "lwd"), 1.0, warns).max(0.1);

    let n_series = cols_x.max(cols_y);
    for s in 0..n_series {
        let horiz_col = s.checked_rem(cols_x.max(1)).unwrap_or(0);
        let vert_col = s.checked_rem(cols_y.max(1)).unwrap_or(0);
        let xs: Vec<f64> = flat_x
            .iter()
            .skip(horiz_col.saturating_mul(rows_x))
            .take(rows_x)
            .copied()
            .collect();
        let ys: Vec<f64> = flat_y
            .iter()
            .skip(vert_col.saturating_mul(rows_y))
            .take(rows_y)
            .copied()
            .collect();
        draw_xy_series(
            vm,
            &xs,
            &ys,
            &XySeriesStyle {
                plot_type: slice_cycle(&type_chars, s, 'p'),
                cols: &[slice_cycle(&cols, s, ColorRgba8::BLACK)],
                bgs: &[ColorRgba8::TRANSPARENT],
                pchs: &[slice_cycle(&pchs, s, i32::from(b'1'))],
                cexs: &[1.0],
                lwds: &[lwd],
                ltys: &[slice_cycle(&ltys, s, LineType::Solid)],
            },
            "matplot",
        )?;
    }

    emit_surface_axes_and_titles(vm, args, add, warns);
    Ok(EvalOutput::invis(RVal::Null))
}

/// Coerces `(x, optional_y)` arguments into matching-row `(MatplotMatrix, MatplotMatrix)` pairs.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `(x_matrix, y_matrix)` tuple.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] when row counts are zero or mismatched.
fn coerce_matplot_inputs(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<(MatplotMatrix, MatplotMatrix)> {
    let to_mat_cols = |v: &RVal, w: &mut Vec<&'static str>| -> MatplotMatrix {
        let dbls = as_f64_vec(v, w);
        if let Some(dims) = v.attrs().and_then(|a| a.dim.as_ref())
            && dims.len() == 2
        {
            (slice_get(dims, 0, 0), slice_get(dims, 1, 0), dbls)
        } else {
            (dbls.len(), 1, dbls)
        }
    };
    let x_arg = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let y_opt = Vm::arg_by_tag_or_pos(args, "y", 1).and_then(non_null_arg_ref);
    let (mat_x, mat_y) = if let Some(yv) = y_opt {
        (to_mat_cols(x_arg, warns), to_mat_cols(yv, warns))
    } else {
        let (nr, nc, fy) = to_mat_cols(x_arg, warns);
        let fx: Vec<f64> = (1..=nr).map(usize_to_pt_f64).collect();
        ((nr, 1, fx), (nr, nc, fy))
    };
    if mat_x.0 != mat_y.0 || mat_x.0 == 0 {
        return Err(rt_err(
            "'x' and 'y' must have matching positive row counts in matplot()",
        ));
    }
    Ok((mat_x, mat_y))
}
