// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Shared `pch` symbol emitter, `(x, y)` series renderer, and active-device [`Vm`] helpers.

use super::par_layout::{apply_plot_window, prepare_base_viewport_and_clip};
use super::{slice_cycle, slice_get};
use rook_error::RookResult;
use rook_eval_core::vm::Vm;
use rook_rt_graphics::{
    ColorRgba8, DeviceBackendSpec, FontFace, GraphicalParams, LineEnd, LineJoin, LineType,
    PT_PER_INCH, PdfColorModel, ScenePrimitive, ViewportTransform,
};

/// Geometry and stroke/fill styling for [`emit_pch_symbol`].
#[derive(Debug, Clone, Copy)]
pub(super) struct PchSymbolSpec {
    /// Symbol center X coordinate in points.
    pub(super) cx: f64,
    /// Symbol center Y coordinate in points.
    pub(super) cy: f64,
    /// R `pch` symbol code (`0..=25` or ASCII `32..=126`).
    pub(super) pch: i32,
    /// Symbol half-size radius in points.
    pub(super) radius_pt: f64,
    /// Foreground / stroke color.
    pub(super) col: ColorRgba8,
    /// Interior fill color for `pch` codes `21..=25`.
    pub(super) bg: ColorRgba8,
    /// Stroke line width in points.
    pub(super) lwd: f64,
}

/// Visual styling slices and plot type for [`draw_xy_series`].
#[derive(Debug, Clone, Copy)]
pub(super) struct XySeriesStyle<'a> {
    /// R plot `type` character (`'p'`, `'l'`, `'b'`, `'o'`, `'c'`, `'h'`, `'s'`, `'S'`, `'n'`).
    pub(super) plot_type: char,
    /// Point and stroke colors.
    pub(super) cols: &'a [ColorRgba8],
    /// Point background fill colors (`pch = 21..=25`).
    pub(super) bgs: &'a [ColorRgba8],
    /// Plotting symbol codes.
    pub(super) pchs: &'a [i32],
    /// Character/symbol expansion factors.
    pub(super) cexs: &'a [f64],
    /// Stroke widths in points.
    pub(super) lwds: &'a [f64],
    /// Stroke dash patterns.
    pub(super) ltys: &'a [LineType],
}

/// Emits a `pch` plotting symbol (`0..=25` or ASCII `>= 32`) onto `prims`.
///
/// # Arguments
/// * `prims` - Destination primitive buffer.
/// * `spec` - [`PchSymbolSpec`] coordinates, symbol code, and stroke/fill colors.
pub(super) fn emit_pch_symbol(prims: &mut Vec<ScenePrimitive>, spec: PchSymbolSpec) {
    if ![spec.cx, spec.cy].into_iter().all(f64::is_finite) || spec.pch < 0 {
        return;
    }
    let r = spec.radius_pt.max(0.8);
    if (32..=126).contains(&spec.pch) {
        let ch = char::from(u8::try_from(spec.pch).unwrap_or(b'*'));
        prims.push(ScenePrimitive::TextSpan {
            x: spec.cx,
            y: spec.cy,
            text: ch.to_string(),
            col: spec.col,
            font_size_pt: r * 2.6,
            font_face: FontFace::Plain,
            family: String::new(),
            hadj: 0.5,
            vadj: 0.5,
            rot_deg: 0.0,
        });
        return;
    }
    match spec.pch {
        0 | 15 | 22 | 2 | 17 | 24 | 6 | 25 | 5 | 18 | 23 => {
            emit_pch_polygon(prims, spec, r);
        }
        3 | 4 | 8 => {
            emit_pch_cross(prims, spec, r);
        }
        16 | 19 | 20 | 21 => {
            let rad = if spec.pch == 20 { 0.66 * r } else { r };
            let (fill, stroke) = if spec.pch == 21 {
                (Some(spec.bg), Some(spec.col))
            } else {
                (Some(spec.col), None)
            };
            prims.push(ScenePrimitive::Circle {
                cx: spec.cx,
                cy: spec.cy,
                r: rad,
                fill,
                stroke,
                lwd: spec.lwd,
                lty: LineType::Solid,
            });
        }
        _ => {
            prims.push(ScenePrimitive::Circle {
                cx: spec.cx,
                cy: spec.cy,
                r,
                fill: None,
                stroke: Some(spec.col),
                lwd: spec.lwd,
                lty: LineType::Solid,
            });
        }
    }
}

/// Emits square, triangle, or diamond `pch` polygon symbols onto `prims`.
///
/// # Arguments
/// * `prims` - Destination primitive buffer.
/// * `spec` - [`PchSymbolSpec`] styling and center coordinates.
/// * `r` - Clamped symbol radius in points.
fn emit_pch_polygon(prims: &mut Vec<ScenePrimitive>, spec: PchSymbolSpec, r: f64) {
    match spec.pch {
        0 | 15 | 22 => {
            let (fill, stroke) = match spec.pch {
                0 => (None, Some(spec.col)),
                15 => (Some(spec.col), None),
                _ => (Some(spec.bg), Some(spec.col)),
            };
            prims.push(ScenePrimitive::Rect {
                x: spec.cx - r,
                y: spec.cy - r,
                width: 2.0 * r,
                height: 2.0 * r,
                fill,
                stroke,
                lwd: spec.lwd,
                lty: LineType::Solid,
            });
        }
        2 | 17 | 24 => {
            let (fill, stroke) = match spec.pch {
                2 => (None, Some(spec.col)),
                17 => (Some(spec.col), None),
                _ => (Some(spec.bg), Some(spec.col)),
            };
            let h = 1.15 * r;
            let y_base = 0.85_f64.mul_add(h, spec.cy);
            prims.push(ScenePrimitive::Polygon {
                rings: vec![vec![
                    (spec.cx, spec.cy - h),
                    (spec.cx + h, y_base),
                    (spec.cx - h, y_base),
                ]],
                fill,
                stroke,
                lwd: spec.lwd,
                lty: LineType::Solid,
                even_odd: false,
            });
        }
        6 | 25 => {
            let fill = (spec.pch == 25).then_some(spec.bg);
            let h = 1.15 * r;
            let y_base = (-0.85_f64).mul_add(h, spec.cy);
            prims.push(ScenePrimitive::Polygon {
                rings: vec![vec![
                    (spec.cx, spec.cy + h),
                    (spec.cx + h, y_base),
                    (spec.cx - h, y_base),
                ]],
                fill,
                stroke: Some(spec.col),
                lwd: spec.lwd,
                lty: LineType::Solid,
                even_odd: false,
            });
        }
        _ => {
            let (fill, stroke) = match spec.pch {
                5 => (None, Some(spec.col)),
                18 => (Some(spec.col), None),
                _ => (Some(spec.bg), Some(spec.col)),
            };
            let d = 1.25 * r;
            prims.push(ScenePrimitive::Polygon {
                rings: vec![vec![
                    (spec.cx, spec.cy - d),
                    (spec.cx + d, spec.cy),
                    (spec.cx, spec.cy + d),
                    (spec.cx - d, spec.cy),
                ]],
                fill,
                stroke,
                lwd: spec.lwd,
                lty: LineType::Solid,
                even_odd: false,
            });
        }
    }
}

/// Emits `+` (`3`), `x` (`4`), or `*` (`8`) cross-hair `pch` symbols onto `prims`.
///
/// # Arguments
/// * `prims` - Destination primitive buffer.
/// * `spec` - [`PchSymbolSpec`] styling and center coordinates.
/// * `r` - Clamped symbol radius in points.
fn emit_pch_cross(prims: &mut Vec<ScenePrimitive>, spec: PchSymbolSpec, r: f64) {
    if spec.pch == 3 || spec.pch == 8 {
        let d = 1.2 * r;
        prims.push(ScenePrimitive::Polyline {
            points: vec![(spec.cx - d, spec.cy), (spec.cx + d, spec.cy)],
            stroke: spec.col,
            lwd: spec.lwd,
            lty: LineType::Solid,
            lend: LineEnd::Round,
            ljoin: LineJoin::Round,
        });
        prims.push(ScenePrimitive::Polyline {
            points: vec![(spec.cx, spec.cy - d), (spec.cx, spec.cy + d)],
            stroke: spec.col,
            lwd: spec.lwd,
            lty: LineType::Solid,
            lend: LineEnd::Round,
            ljoin: LineJoin::Round,
        });
    }
    if spec.pch == 4 || spec.pch == 8 {
        let d = 0.95 * r;
        prims.push(ScenePrimitive::Polyline {
            points: vec![(spec.cx - d, spec.cy - d), (spec.cx + d, spec.cy + d)],
            stroke: spec.col,
            lwd: spec.lwd,
            lty: LineType::Solid,
            lend: LineEnd::Round,
            ljoin: LineJoin::Round,
        });
        prims.push(ScenePrimitive::Polyline {
            points: vec![(spec.cx - d, spec.cy + d), (spec.cx + d, spec.cy - d)],
            stroke: spec.col,
            lwd: spec.lwd,
            lty: LineType::Solid,
            lend: LineEnd::Round,
            ljoin: LineJoin::Round,
        });
    }
}

/// Emits `type = "p" | "l" | "b" | "o" | "c" | "h" | "s" | "S" | "n"` geometry onto the active page.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `xs` - Data X coordinates.
/// * `ys` - Data Y coordinates.
/// * `style` - [`XySeriesStyle`] colors, symbols, widths, and dash patterns.
/// * `op` - Builtin name for `E1501` diagnostics.
///
/// # Returns
/// `Ok(())` on drawing completion.
///
/// # Errors
/// Propagates `E1501` or `E1502` errors.
pub(super) fn draw_xy_series(
    vm: &mut Vm,
    xs: &[f64],
    ys: &[f64],
    style: &XySeriesStyle<'_>,
    op: &'static str,
) -> RookResult<()> {
    if style.plot_type == 'n' {
        return Ok(());
    }
    let vp = prepare_base_viewport_and_clip(vm, op, false)?;
    let n = xs.len().min(ys.len());
    let mut prims: Vec<ScenePrimitive> = Vec::new();
    let base_lwd = slice_get(style.lwds, 0, 1.0).max(0.1);
    let base_lty = slice_get(style.ltys, 0, LineType::Solid);
    let base_col = slice_get(style.cols, 0, ColorRgba8::BLACK);
    let (lend, ljoin, ps) = vm
        .graphics_mgr
        .active_id
        .and_then(|id| vm.graphics_mgr.devices.get(&id))
        .map_or((LineEnd::Round, LineJoin::Round, 12.0), |d| {
            (d.par.lend, d.par.ljoin, d.par.ps)
        });

    if matches!(style.plot_type, 'l' | 'b' | 'o' | 'c' | 's' | 'S') && base_lty != LineType::Blank {
        emit_connected_xy_lines(&mut prims, &vp, xs, ys, style, (lend, ljoin));
    } else if style.plot_type == 'h' && base_lty != LineType::Blank {
        let y0_data = if vp.ylog {
            10.0_f64.powf(vp.yscale[0])
        } else {
            0.0
        };
        let y0_pt = vp.native_y_to_pt(y0_data);
        for i in 0..n {
            let px = vp.native_x_to_pt(slice_get(xs, i, f64::NAN));
            let py = vp.native_y_to_pt(slice_get(ys, i, f64::NAN));
            if px.is_finite() && py.is_finite() {
                prims.push(ScenePrimitive::Polyline {
                    points: vec![(px, y0_pt), (px, py)],
                    stroke: slice_cycle(style.cols, i, base_col),
                    lwd: slice_cycle(style.lwds, i, base_lwd),
                    lty: slice_cycle(style.ltys, i, base_lty),
                    lend,
                    ljoin,
                });
            }
        }
    }

    if matches!(style.plot_type, 'p' | 'b' | 'o') {
        for i in 0..n {
            let px = vp.native_x_to_pt(slice_get(xs, i, f64::NAN));
            let py = vp.native_y_to_pt(slice_get(ys, i, f64::NAN));
            let rad = 0.28 * ps * slice_cycle(style.cexs, i, 1.0);
            emit_pch_symbol(
                &mut prims,
                PchSymbolSpec {
                    cx: px,
                    cy: py,
                    pch: slice_cycle(style.pchs, i, 1),
                    radius_pt: rad,
                    col: slice_cycle(style.cols, i, base_col),
                    bg: slice_cycle(style.bgs, i, ColorRgba8::TRANSPARENT),
                    lwd: slice_cycle(style.lwds, i, base_lwd),
                },
            );
        }
    }

    record_prims_on_open_page(vm, prims);
    Ok(())
}

/// Emits connected or stepped polylines (`'l'`, `'b'`, `'o'`, `'c'`, `'s'`, `'S'`) splitting on `NA`/`NaN`.
///
/// # Arguments
/// * `prims` - Destination scene primitive buffer.
/// * `vp` - Active [`ViewportTransform`].
/// * `xs` - Data X coordinates.
/// * `ys` - Data Y coordinates.
/// * `style` - [`XySeriesStyle`] styling parameters.
/// * `caps` - `(LineEnd, LineJoin)` cap and join styles.
fn emit_connected_xy_lines(
    prims: &mut Vec<ScenePrimitive>,
    vp: &ViewportTransform,
    xs: &[f64],
    ys: &[f64],
    style: &XySeriesStyle<'_>,
    caps: (LineEnd, LineJoin),
) {
    let (lend, ljoin) = caps;
    let base_lwd = slice_get(style.lwds, 0, 1.0).max(0.1);
    let base_lty = slice_get(style.ltys, 0, LineType::Solid);
    let base_col = slice_get(style.cols, 0, ColorRgba8::BLACK);
    let n = xs.len().min(ys.len());
    let mut cur_poly: Vec<(f64, f64)> = Vec::new();

    for i in 0..n {
        let px = vp.native_x_to_pt(slice_get(xs, i, f64::NAN));
        let py = vp.native_y_to_pt(slice_get(ys, i, f64::NAN));
        if px.is_finite() && py.is_finite() {
            if let Some(&(prev_x, prev_y)) = cur_poly.last() {
                if style.plot_type == 's' {
                    cur_poly.push((px, prev_y));
                } else if style.plot_type == 'S' {
                    cur_poly.push((prev_x, py));
                }
            }
            cur_poly.push((px, py));
        } else if cur_poly.len() >= 2 {
            prims.push(ScenePrimitive::Polyline {
                points: core::mem::take(&mut cur_poly),
                stroke: base_col,
                lwd: base_lwd,
                lty: base_lty,
                lend,
                ljoin,
            });
        } else {
            cur_poly.clear();
        }
    }
    if cur_poly.len() >= 2 {
        prims.push(ScenePrimitive::Polyline {
            points: cur_poly,
            stroke: base_col,
            lwd: base_lwd,
            lty: base_lty,
            lend,
            ljoin,
        });
    }
}

/// Ensures at least one graphics device is open (auto-opening default `"Rplots.pdf"`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
pub(super) fn ensure_open_graphics_device(vm: &mut Vm) {
    if vm.graphics_mgr.active_id.is_none() {
        let _ = vm.graphics_mgr.open_device(
            DeviceBackendSpec::Pdf {
                filename: "Rplots.pdf".to_owned(),
                onefile: true,
                title: "R Graphics Output".to_owned(),
                paper: "special".to_owned(),
                colormodel: PdfColorModel::Srgb,
                compress: true,
            },
            7.0 * PT_PER_INCH,
            7.0 * PT_PER_INCH,
            12.0,
            ColorRgba8::TRANSPARENT,
        );
    }
}

/// Auto-opens a default device if needed and advances to a new base-graphics plot frame (`plot.new()`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
pub(super) fn begin_auto_base_plot(vm: &mut Vm) {
    ensure_open_graphics_device(vm);
    let active = vm.graphics_mgr.active_id;
    for (&id, dev) in &mut vm.graphics_mgr.devices {
        if Some(id) == active {
            dev.begin_base_plot_frame();
        }
    }
}

/// Appends `prims` onto an already-validated open device page.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `prims` - Scene primitives to record on the active page.
pub(super) fn record_prims_on_open_page(vm: &mut Vm, prims: Vec<ScenePrimitive>) {
    let active = vm.graphics_mgr.active_id;
    for (&id, dev) in &mut vm.graphics_mgr.devices {
        if Some(id) == active {
            for p in prims {
                let _ = dev.push_primitive(p, "graphics");
            }
            break;
        }
    }
}

/// Appends one [`ScenePrimitive`] onto an already-validated open device page.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `prim` - Scene primitive to record.
#[inline]
pub(super) fn push_prim_open(vm: &mut Vm, prim: ScenePrimitive) {
    record_prims_on_open_page(vm, vec![prim]);
}

/// Snapshots [`GraphicalParams`] from the active device (or defaults when no device is open).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
///
/// # Returns
/// Cloned [`GraphicalParams`].
pub(super) fn active_par_snapshot(vm: &Vm) -> GraphicalParams {
    let mut out = GraphicalParams::with_defaults(12.0, ColorRgba8::TRANSPARENT);
    let active = vm.graphics_mgr.active_id;
    for (&id, dev) in &vm.graphics_mgr.devices {
        if Some(id) == active {
            out = dev.par.clone();
        }
    }
    out
}

/// Snapshots the active `grid` [`ViewportTransform`] after ensuring an open device.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `ensure_page` - When `true`, starts a fresh page if `current_page` is `None`.
///
/// # Returns
/// Active [`ViewportTransform`].
pub(super) fn active_grid_transform_ensured(vm: &mut Vm, ensure_page: bool) -> ViewportTransform {
    ensure_open_graphics_device(vm);
    let active = vm.graphics_mgr.active_id;
    let mut out = ViewportTransform {
        left_pt: 0.0,
        top_pt: 0.0,
        width_pt: 504.0,
        height_pt: 504.0,
        xscale: [0.0, 1.0],
        yscale: [0.0, 1.0],
        xlog: false,
        ylog: false,
        font_size_pt: 12.0,
        line_height_pt: 14.4,
    };
    for (&id, dev) in &mut vm.graphics_mgr.devices {
        if Some(id) == active {
            if ensure_page && dev.current_page.is_none() {
                dev.start_fresh_page();
            }
            out = dev.current_grid_transform();
        }
    }
    out
}

/// Configures a linear `[x_lim, y_lim]` plot window on an open auto-plot and returns its [`ViewportTransform`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x_lim` - Finite X range.
/// * `y_lim` - Finite Y range.
/// * `asp_opt` - Optional aspect ratio.
/// * `full_clip` - Whether to clip to full device page.
///
/// # Returns
/// Configured [`ViewportTransform`].
pub(super) fn setup_auto_linear_window_and_vp(
    vm: &mut Vm,
    x_lim: [f64; 2],
    y_lim: [f64; 2],
    asp_opt: Option<f64>,
    full_clip: bool,
) -> ViewportTransform {
    let _ = apply_plot_window(vm, x_lim, y_lim, "", asp_opt);
    prepare_base_viewport_and_clip(vm, "plot", full_clip).unwrap_or(ViewportTransform {
        left_pt: 0.0,
        top_pt: 0.0,
        width_pt: 504.0,
        height_pt: 504.0,
        xscale: x_lim,
        yscale: y_lim,
        xlog: false,
        ylog: false,
        font_size_pt: 12.0,
        line_height_pt: 14.4,
    })
}
