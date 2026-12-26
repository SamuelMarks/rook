// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `grid::` grob constructors (`grob`, `gTree`, `gList`, `*Grob`, `grid.*`) and `grid.draw` renderer.

use super::axes_legend_text::{compute_pretty_ticks, format_tick_num};
use super::colors_palettes::decode_rval_to_rgba_grid;
use super::grid_units_gpar::{
    ResolvedGpar, grob_units, parse_grid_just, resolve_gpar_rval, unit_cycle,
};
use super::grid_viewports::{pop_grid_viewports, push_single_grid_viewport};
use super::plotmath_legend_text::{
    LabelStyle, PlotLabel, build_label_primitive, parse_labels_rval,
};
use super::scene_helpers::{
    PchSymbolSpec, active_grid_transform_ensured, emit_pch_symbol, record_prims_on_open_page,
};
use super::{
    arg_by_tag, as_chr_vec, as_r_dbl_vec, as_r_int_vec, list_field, non_null_arg_ref, opt_bool,
    opt_f64, opt_str, parse_pchs_rval, slice_cycle, slice_get,
};
use rook_core::RDouble;
use rook_error::RookResult;
use rook_eval_core::value::{EvalOutput, ListBox, RAttrs, RVal};
use rook_eval_core::vm::Vm;
use rook_rt_graphics::{
    ColorRgba8, CoordUnit, LineType, ScenePrimitive, UnitExpr, ViewportTransform,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Dispatches `gList`, `grob`, `gTree`, `grid.draw`, `*Grob`, and `grid.*` drawing builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `grid::` builtin function name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Builtin [`EvalOutput`].
///
/// # Errors
/// Propagates `E1501`, `E1502`, or grob rendering errors.
pub(super) fn eval_grid_grob_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    match name {
        "gList" => {
            let elems: Vec<RVal> = args
                .iter()
                .filter_map(|(_, v)| non_null_arg_ref(v).cloned())
                .collect();
            Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
                elems,
                is_pairlist: false,
                is_expr_vec: false,
                attrs: RAttrs {
                    class: Some(vec!["gList".to_owned()]),
                    ..RAttrs::default()
                },
            }))))
        }
        "grob" | "gTree" => Ok(eval_generic_grob_or_gtree(name == "gTree", args)),
        "grid.draw" => {
            let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
            render_grob_tree(vm, x, warns)?;
            Ok(EvalOutput::invis(RVal::Null))
        }
        _ => eval_typed_grob_or_draw(vm, name, args, warns),
    }
}

/// Evaluates `grid::grob(...)` and `grid::gTree(...)`.
///
/// # Arguments
/// * `is_tree` - `true` for `gTree`, `false` for `grob`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// S3 `"grob"` / `"gTree"` list [`EvalOutput`].
fn eval_generic_grob_or_gtree(is_tree: bool, args: &[(Option<String>, RVal)]) -> EvalOutput {
    let mut names = Vec::new();
    let mut elems = Vec::new();
    for (t_opt, v) in args {
        if let Some(t) = t_opt {
            names.push(Some(t.clone()));
            elems.push(v.clone());
        }
    }
    let mut classes = Vec::new();
    if let Some(cl_v) = arg_by_tag(args, "cl")
        && let Some(cl_s) = as_chr_vec(cl_v).first().cloned().flatten()
    {
        classes.push(cl_s);
    }
    if is_tree {
        classes.push("gTree".to_owned());
    }
    classes.push("grob".to_owned());
    classes.push("gDesc".to_owned());
    EvalOutput::vis(RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(names),
            class: Some(classes),
            ..RAttrs::default()
        },
    })))
}

/// Constructs a `<kind>Grob` object and optionally draws it immediately for `grid.<kind>()`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin name (`pointsGrob`..`grid.yaxis`).
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Grob [`EvalOutput`] (invisible when drawn, visible otherwise).
///
/// # Errors
/// Propagates `render_grob_tree` errors when `draw = TRUE`.
fn eval_typed_grob_or_draw(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let (kind, draw_default) = match name {
        "pointsGrob" => ("points", false),
        "grid.points" => ("points", true),
        "linesGrob" => ("lines", false),
        "grid.lines" => ("lines", true),
        "segmentsGrob" => ("segments", false),
        "grid.segments" => ("segments", true),
        "rectGrob" => ("rect", false),
        "grid.rect" => ("rect", true),
        "circleGrob" => ("circle", false),
        "grid.circle" => ("circle", true),
        "polygonGrob" => ("polygon", false),
        "grid.polygon" => ("polygon", true),
        "textGrob" => ("text", false),
        "grid.text" => ("text", true),
        "rasterGrob" => ("raster", false),
        "grid.raster" => ("raster", true),
        "xaxisGrob" => ("xaxis", false),
        "grid.xaxis" => ("xaxis", true),
        "yaxisGrob" => ("yaxis", false),
        _ => ("yaxis", true),
    };
    let pos_order = grob_positional_formals(kind);
    let mut names = vec![Some("grob_kind".to_owned())];
    let mut elems = vec![RVal::scalar_str(kind.to_owned())];
    for (idx, &p_name) in pos_order.iter().enumerate() {
        if let Some(val) = Vm::arg_by_tag_or_pos(args, p_name, idx) {
            names.push(Some(p_name.to_owned()));
            elems.push(val.clone());
        }
    }
    for (t_opt, val) in args {
        if let Some(t) = t_opt
            && t != "draw"
            && !names.iter().any(|n| n.as_deref() == Some(t.as_str()))
        {
            names.push(Some(t.clone()));
            elems.push(val.clone());
        }
    }
    let grob_obj = RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(names),
            class: Some(vec![
                format!("{kind}Grob"),
                "grob".to_owned(),
                "gDesc".to_owned(),
            ]),
            ..RAttrs::default()
        },
    }));
    let should_draw = draw_default && opt_bool(arg_by_tag(args, "draw"), true, "draw");
    if should_draw {
        render_grob_tree(vm, &grob_obj, warns)?;
        Ok(EvalOutput::invis(grob_obj))
    } else {
        Ok(EvalOutput::vis(grob_obj))
    }
}

/// Returns the canonical positional formal parameter order for `<kind>Grob`.
///
/// # Arguments
/// * `kind` - Grob kind identifier.
///
/// # Returns
/// Static slice of formal parameter names.
fn grob_positional_formals(kind: &str) -> &'static [&'static str] {
    match kind {
        "points" => &["x", "y", "pch", "size", "default.units", "name", "gp", "vp"],
        "lines" => &["x", "y", "default.units", "arrow", "name", "gp", "vp"],
        "segments" => &[
            "x0",
            "y0",
            "x1",
            "y1",
            "default.units",
            "arrow",
            "name",
            "gp",
            "vp",
        ],
        "rect" => &[
            "x",
            "y",
            "width",
            "height",
            "just",
            "hjust",
            "vjust",
            "default.units",
            "name",
            "gp",
            "vp",
        ],
        "circle" => &["x", "y", "r", "default.units", "name", "gp", "vp"],
        "polygon" => &[
            "x",
            "y",
            "id",
            "id.lengths",
            "default.units",
            "name",
            "gp",
            "vp",
        ],
        "text" => &[
            "label",
            "x",
            "y",
            "just",
            "hjust",
            "vjust",
            "rot",
            "check.overlap",
            "default.units",
            "name",
            "gp",
            "vp",
        ],
        "raster" => &[
            "image",
            "x",
            "y",
            "width",
            "height",
            "just",
            "hjust",
            "vjust",
            "interpolate",
            "default.units",
            "name",
            "gp",
            "vp",
        ],
        _ => &["at", "label", "main", "edits", "name", "gp", "vp"],
    }
}

/// Recursively renders an S3 `"grob"`, `"gTree"`, or `"gList"` onto the active `grid` page.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `grob_val` - Grob, `gTree`, or `gList` [`RVal`].
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `Ok(())` on completion.
///
/// # Errors
/// Propagates `E1501`, `E1502`, or grob attribute errors.
fn render_grob_tree(vm: &mut Vm, grob_val: &RVal, warns: &mut Vec<&'static str>) -> RookResult<()> {
    if matches!(grob_val, RVal::Null | RVal::MissingArg) {
        return Ok(());
    }
    let _ = active_grid_transform_ensured(vm, true);
    let classes = grob_val
        .attrs()
        .and_then(|a| a.class.clone())
        .unwrap_or_default();
    if classes.iter().any(|c| c == "gList") {
        if let RVal::List(lb) = grob_val {
            for child in &lb.elems {
                render_grob_tree(vm, child, warns)?;
            }
        }
        return Ok(());
    }

    let has_vp =
        list_field(grob_val, "vp").is_some_and(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    if let Some(vp_v) = list_field(grob_val, "vp").and_then(non_null_arg_ref) {
        push_single_grid_viewport(vm, vp_v, warns)?;
    }

    if classes.iter().any(|c| c == "gTree") {
        if let Some(ch_v) = list_field(grob_val, "children") {
            render_grob_tree(vm, ch_v, warns)?;
        }
        if has_vp {
            let _ = pop_grid_viewports(vm, 1);
        }
        return Ok(());
    }

    let vp = active_grid_transform_ensured(vm, false);
    let gp = resolve_gpar_rval(vm, list_field(grob_val, "gp"), vp.font_size_pt, warns)?;
    let kind = opt_str(list_field(grob_val, "grob_kind"), "custom");
    let def_u = opt_str(list_field(grob_val, "default.units"), "npc");

    let mut prims: Vec<ScenePrimitive> = Vec::new();
    match kind.as_str() {
        "points" => render_points_grob(&mut prims, grob_val, &vp, &gp, warns),
        "lines" => render_lines_grob(&mut prims, grob_val, &vp, &gp, &def_u, warns),
        "segments" => render_segments_grob(&mut prims, grob_val, &vp, &gp, &def_u, warns),
        "rect" => render_rect_grob(&mut prims, grob_val, &vp, &gp, &def_u, warns),
        "circle" => render_circle_grob(&mut prims, grob_val, &vp, &gp, &def_u, warns),
        "polygon" => render_polygon_grob(&mut prims, grob_val, &vp, &gp, &def_u, warns),
        "text" => render_text_grob(&mut prims, grob_val, &vp, &gp, &def_u, warns),
        "raster" => render_raster_grob(vm, &mut prims, grob_val, &vp, &def_u, warns)?,
        "xaxis" | "yaxis" => {
            render_axis_grob(&mut prims, grob_val, &vp, &gp, kind == "xaxis", warns);
        }
        _ => {}
    }

    record_prims_on_open_page(vm, prims);
    if has_vp {
        let _ = pop_grid_viewports(vm, 1);
    }
    Ok(())
}

/// Renders a `pointsGrob` into `prims`.
///
/// # Arguments
/// * `prims` - Destination scene primitive buffer.
/// * `grob_val` - `pointsGrob` list [`RVal`].
/// * `vp` - Active [`ViewportTransform`].
/// * `gp` - Resolved [`ResolvedGpar`].
/// * `warns` - Coercion warning collector.
fn render_points_grob(
    prims: &mut Vec<ScenePrimitive>,
    grob_val: &RVal,
    vp: &ViewportTransform,
    gp: &ResolvedGpar,
    warns: &mut Vec<&'static str>,
) {
    let xs = grob_units(grob_val, "x", &[0.5], "native", warns);
    let ys = grob_units(grob_val, "y", &[0.5], "native", warns);
    let pchs = parse_pchs_rval(list_field(grob_val, "pch"), 1, warns);
    let szs = grob_units(grob_val, "size", &[1.0], "char", warns);
    let n = xs.len().max(ys.len());
    for i in 0..n {
        let px = vp.resolve_pos_x_pt(&unit_cycle(&xs, i));
        let py = vp.resolve_pos_y_pt(&unit_cycle(&ys, i));
        let r = 0.35 * vp.resolve_extent_pt(&unit_cycle(&szs, i), true);
        let fill_c = gp.fills.as_ref().map_or(ColorRgba8::TRANSPARENT, |fs| {
            slice_cycle(fs, i, ColorRgba8::TRANSPARENT)
        });
        emit_pch_symbol(
            prims,
            PchSymbolSpec {
                cx: px,
                cy: py,
                pch: slice_cycle(&pchs, i, 1),
                radius_pt: r,
                col: slice_cycle(&gp.cols, i, ColorRgba8::BLACK),
                bg: fill_c,
                lwd: gp.lwd,
            },
        );
    }
}

/// Renders a `linesGrob` into `prims`.
///
/// # Arguments
/// * `prims` - Destination scene primitive buffer.
/// * `grob_val` - `linesGrob` list [`RVal`].
/// * `vp` - Active [`ViewportTransform`].
/// * `gp` - Resolved [`ResolvedGpar`].
/// * `def_u` - Default coordinate unit name.
/// * `warns` - Coercion warning collector.
fn render_lines_grob(
    prims: &mut Vec<ScenePrimitive>,
    grob_val: &RVal,
    vp: &ViewportTransform,
    gp: &ResolvedGpar,
    def_u: &str,
    warns: &mut Vec<&'static str>,
) {
    let xs = grob_units(grob_val, "x", &[0.0, 1.0], def_u, warns);
    let ys = grob_units(grob_val, "y", &[0.0, 1.0], def_u, warns);
    let n = xs.len().max(ys.len());
    let mut pts = Vec::with_capacity(n);
    for i in 0..n {
        let px = vp.resolve_pos_x_pt(&unit_cycle(&xs, i));
        let py = vp.resolve_pos_y_pt(&unit_cycle(&ys, i));
        if px.is_finite() && py.is_finite() {
            pts.push((px, py));
        }
    }
    if pts.len() >= 2 && gp.lty != LineType::Blank {
        prims.push(ScenePrimitive::Polyline {
            points: pts,
            stroke: slice_get(&gp.cols, 0, ColorRgba8::BLACK),
            lwd: gp.lwd,
            lty: gp.lty,
            lend: gp.lend,
            ljoin: gp.ljoin,
        });
    }
}

/// Renders a `segmentsGrob` into `prims`.
///
/// # Arguments
/// * `prims` - Destination scene primitive buffer.
/// * `grob_val` - `segmentsGrob` list [`RVal`].
/// * `vp` - Active [`ViewportTransform`].
/// * `gp` - Resolved [`ResolvedGpar`].
/// * `def_u` - Default coordinate unit name.
/// * `warns` - Coercion warning collector.
fn render_segments_grob(
    prims: &mut Vec<ScenePrimitive>,
    grob_val: &RVal,
    vp: &ViewportTransform,
    gp: &ResolvedGpar,
    def_u: &str,
    warns: &mut Vec<&'static str>,
) {
    let from_horiz = grob_units(grob_val, "x0", &[0.0], def_u, warns);
    let from_vert = grob_units(grob_val, "y0", &[0.0], def_u, warns);
    let to_horiz = grob_units(grob_val, "x1", &[1.0], def_u, warns);
    let to_vert = grob_units(grob_val, "y1", &[1.0], def_u, warns);
    let n = from_horiz
        .len()
        .max(from_vert.len())
        .max(to_horiz.len())
        .max(to_vert.len());
    for i in 0..n {
        if gp.lty != LineType::Blank {
            prims.push(ScenePrimitive::Polyline {
                points: vec![
                    (
                        vp.resolve_pos_x_pt(&unit_cycle(&from_horiz, i)),
                        vp.resolve_pos_y_pt(&unit_cycle(&from_vert, i)),
                    ),
                    (
                        vp.resolve_pos_x_pt(&unit_cycle(&to_horiz, i)),
                        vp.resolve_pos_y_pt(&unit_cycle(&to_vert, i)),
                    ),
                ],
                stroke: slice_cycle(&gp.cols, i, ColorRgba8::BLACK),
                lwd: gp.lwd,
                lty: gp.lty,
                lend: gp.lend,
                ljoin: gp.ljoin,
            });
        }
    }
}

/// Renders a `rectGrob` into `prims`.
///
/// # Arguments
/// * `prims` - Destination scene primitive buffer.
/// * `grob_val` - `rectGrob` list [`RVal`].
/// * `vp` - Active [`ViewportTransform`].
/// * `gp` - Resolved [`ResolvedGpar`].
/// * `def_u` - Default coordinate unit name.
/// * `warns` - Coercion warning collector.
fn render_rect_grob(
    prims: &mut Vec<ScenePrimitive>,
    grob_val: &RVal,
    vp: &ViewportTransform,
    gp: &ResolvedGpar,
    def_u: &str,
    warns: &mut Vec<&'static str>,
) {
    let xs = grob_units(grob_val, "x", &[0.5], def_u, warns);
    let ys = grob_units(grob_val, "y", &[0.5], def_u, warns);
    let ws = grob_units(grob_val, "width", &[1.0], def_u, warns);
    let hs = grob_units(grob_val, "height", &[1.0], def_u, warns);
    let (jh, jv) = parse_grid_just(
        list_field(grob_val, "just"),
        list_field(grob_val, "hjust"),
        list_field(grob_val, "vjust"),
        warns,
    );
    let n = xs.len().max(ys.len()).max(ws.len()).max(hs.len());
    for i in 0..n {
        let cx = vp.resolve_pos_x_pt(&unit_cycle(&xs, i));
        let cy = vp.resolve_pos_y_pt(&unit_cycle(&ys, i));
        let w = vp.resolve_extent_pt(&unit_cycle(&ws, i), true).abs();
        let h = vp.resolve_extent_pt(&unit_cycle(&hs, i), false).abs();
        let fill_opt = gp
            .fills
            .as_ref()
            .map(|fs| slice_cycle(fs, i, ColorRgba8::TRANSPARENT))
            .filter(|c| !c.is_transparent());
        let sc = slice_cycle(&gp.cols, i, ColorRgba8::BLACK);
        prims.push(ScenePrimitive::Rect {
            x: (-jh).mul_add(w, cx),
            y: (-(1.0 - jv)).mul_add(h, cy),
            width: w,
            height: h,
            fill: fill_opt,
            stroke: (!sc.is_transparent()).then_some(sc),
            lwd: gp.lwd,
            lty: gp.lty,
        });
    }
}

/// Renders a `circleGrob` into `prims`.
///
/// # Arguments
/// * `prims` - Destination scene primitive buffer.
/// * `grob_val` - `circleGrob` list [`RVal`].
/// * `vp` - Active [`ViewportTransform`].
/// * `gp` - Resolved [`ResolvedGpar`].
/// * `def_u` - Default coordinate unit name.
/// * `warns` - Coercion warning collector.
fn render_circle_grob(
    prims: &mut Vec<ScenePrimitive>,
    grob_val: &RVal,
    vp: &ViewportTransform,
    gp: &ResolvedGpar,
    def_u: &str,
    warns: &mut Vec<&'static str>,
) {
    let xs = grob_units(grob_val, "x", &[0.5], def_u, warns);
    let ys = grob_units(grob_val, "y", &[0.5], def_u, warns);
    let rs = grob_units(grob_val, "r", &[0.5], def_u, warns);
    let n = xs.len().max(ys.len()).max(rs.len());
    for i in 0..n {
        let fill_opt = gp
            .fills
            .as_ref()
            .map(|fs| slice_cycle(fs, i, ColorRgba8::TRANSPARENT))
            .filter(|c| !c.is_transparent());
        let sc = slice_cycle(&gp.cols, i, ColorRgba8::BLACK);
        prims.push(ScenePrimitive::Circle {
            cx: vp.resolve_pos_x_pt(&unit_cycle(&xs, i)),
            cy: vp.resolve_pos_y_pt(&unit_cycle(&ys, i)),
            r: vp.resolve_extent_pt(&unit_cycle(&rs, i), true).abs(),
            fill: fill_opt,
            stroke: (!sc.is_transparent()).then_some(sc),
            lwd: gp.lwd,
            lty: gp.lty,
        });
    }
}

/// Renders a `polygonGrob` into `prims`.
///
/// # Arguments
/// * `prims` - Destination scene primitive buffer.
/// * `grob_val` - `polygonGrob` list [`RVal`].
/// * `vp` - Active [`ViewportTransform`].
/// * `gp` - Resolved [`ResolvedGpar`].
/// * `def_u` - Default coordinate unit name.
/// * `warns` - Coercion warning collector.
fn render_polygon_grob(
    prims: &mut Vec<ScenePrimitive>,
    grob_val: &RVal,
    vp: &ViewportTransform,
    gp: &ResolvedGpar,
    def_u: &str,
    warns: &mut Vec<&'static str>,
) {
    let xs = grob_units(grob_val, "x", &[0.0, 0.5, 1.0], def_u, warns);
    let ys = grob_units(grob_val, "y", &[0.0, 1.0, 0.0], def_u, warns);
    let ids: Vec<i32> = list_field(grob_val, "id")
        .and_then(non_null_arg_ref)
        .map_or_else(
            || vec![1; xs.len().max(ys.len())],
            |idv| {
                as_r_int_vec(idv, warns)
                    .into_iter()
                    .map(|ri| ri.to_finite_i32().unwrap_or(1))
                    .collect()
            },
        );
    let mut grouped: BTreeMap<i32, Vec<(f64, f64)>> = BTreeMap::new();
    for (i, &gid) in ids.iter().enumerate() {
        if let (Some(ex), Some(ey)) = (xs.get(i), ys.get(i)) {
            grouped
                .entry(gid)
                .or_default()
                .push((vp.resolve_pos_x_pt(ex), vp.resolve_pos_y_pt(ey)));
        }
    }
    for (poly_idx, (_, ring)) in grouped.into_iter().enumerate() {
        if ring.len() >= 3 {
            let fill_opt = gp
                .fills
                .as_ref()
                .map(|fs| slice_cycle(fs, poly_idx, ColorRgba8::TRANSPARENT))
                .filter(|c| !c.is_transparent());
            let sc = slice_cycle(&gp.cols, poly_idx, ColorRgba8::BLACK);
            prims.push(ScenePrimitive::Polygon {
                rings: vec![ring],
                fill: fill_opt,
                stroke: (!sc.is_transparent()).then_some(sc),
                lwd: gp.lwd,
                lty: gp.lty,
                even_odd: false,
            });
        }
    }
}

/// Renders a `textGrob` into `prims`.
///
/// # Arguments
/// * `prims` - Destination scene primitive buffer.
/// * `grob_val` - `textGrob` list [`RVal`].
/// * `vp` - Active [`ViewportTransform`].
/// * `gp` - Resolved [`ResolvedGpar`].
/// * `def_u` - Default coordinate unit name.
/// * `warns` - Coercion warning collector.
fn render_text_grob(
    prims: &mut Vec<ScenePrimitive>,
    grob_val: &RVal,
    vp: &ViewportTransform,
    gp: &ResolvedGpar,
    def_u: &str,
    warns: &mut Vec<&'static str>,
) {
    let labels = parse_labels_rval(list_field(grob_val, "label"));
    let xs = grob_units(grob_val, "x", &[0.5], def_u, warns);
    let ys = grob_units(grob_val, "y", &[0.5], def_u, warns);
    let rot = opt_f64(list_field(grob_val, "rot"), 0.0, warns);
    let (jh, jv) = parse_grid_just(
        list_field(grob_val, "just"),
        list_field(grob_val, "hjust"),
        list_field(grob_val, "vjust"),
        warns,
    );
    let n = labels.len().max(xs.len()).max(ys.len());
    for i in 0..n {
        if let Some(lbl) = labels.get(i.checked_rem(labels.len()).unwrap_or(0)) {
            prims.push(build_label_primitive(
                vp.resolve_pos_x_pt(&unit_cycle(&xs, i)),
                vp.resolve_pos_y_pt(&unit_cycle(&ys, i)),
                lbl,
                LabelStyle {
                    col: slice_cycle(&gp.cols, i, ColorRgba8::BLACK),
                    font_size_pt: gp.fontsize_pt,
                    face: gp.fontface,
                    family: &gp.fontfamily,
                    h_adj: jh,
                    v_adj: jv,
                    rot_deg: rot,
                },
            ));
        }
    }
}

/// Renders a `rasterGrob` into `prims`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `prims` - Destination scene primitive buffer.
/// * `grob_val` - `rasterGrob` list [`RVal`].
/// * `vp` - Active [`ViewportTransform`].
/// * `def_u` - Default coordinate unit name.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `Ok(())` on decoding and primitive push.
///
/// # Errors
/// Propagates raster decoding errors.
fn render_raster_grob(
    vm: &Vm,
    prims: &mut Vec<ScenePrimitive>,
    grob_val: &RVal,
    vp: &ViewportTransform,
    def_u: &str,
    warns: &mut Vec<&'static str>,
) -> RookResult<()> {
    let img = list_field(grob_val, "image").unwrap_or(&RVal::Null);
    let (rows, cols, rgba) = decode_rval_to_rgba_grid(vm, img, warns)?;
    let xs = grob_units(grob_val, "x", &[0.5], def_u, warns);
    let ys = grob_units(grob_val, "y", &[0.5], def_u, warns);
    let ws = grob_units(grob_val, "width", &[1.0], def_u, warns);
    let hs = grob_units(grob_val, "height", &[1.0], def_u, warns);
    let interp = opt_bool(list_field(grob_val, "interpolate"), true, "interpolate");
    let (jh, jv) = parse_grid_just(
        list_field(grob_val, "just"),
        list_field(grob_val, "hjust"),
        list_field(grob_val, "vjust"),
        warns,
    );
    let half_npc = UnitExpr::scalar(0.5, CoordUnit::Npc);
    let full_npc = UnitExpr::scalar(1.0, CoordUnit::Npc);
    let cx = vp.resolve_pos_x_pt(xs.first().unwrap_or(&half_npc));
    let cy = vp.resolve_pos_y_pt(ys.first().unwrap_or(&half_npc));
    let w = vp
        .resolve_extent_pt(ws.first().unwrap_or(&full_npc), true)
        .abs();
    let h = vp
        .resolve_extent_pt(hs.first().unwrap_or(&full_npc), false)
        .abs();
    prims.push(ScenePrimitive::RasterRgba {
        x: (-jh).mul_add(w, cx),
        y: (-(1.0 - jv)).mul_add(h, cy),
        width: w,
        height: h,
        cols,
        rows,
        rgba,
        interpolate: interp,
    });
    Ok(())
}

/// Renders an `xaxisGrob` or `yaxisGrob` into `prims`.
///
/// # Arguments
/// * `prims` - Destination scene primitive buffer.
/// * `grob_val` - Axis grob list [`RVal`].
/// * `vp` - Active [`ViewportTransform`].
/// * `gp` - Resolved [`ResolvedGpar`].
/// * `is_x` - `true` for `xaxisGrob`, `false` for `yaxisGrob`.
/// * `warns` - Coercion warning collector.
fn render_axis_grob(
    prims: &mut Vec<ScenePrimitive>,
    grob_val: &RVal,
    vp: &ViewportTransform,
    gp: &ResolvedGpar,
    is_x: bool,
    warns: &mut Vec<&'static str>,
) {
    let main_side = opt_bool(list_field(grob_val, "main"), true, "main");
    let ticks: Vec<f64> = list_field(grob_val, "at")
        .and_then(non_null_arg_ref)
        .map_or_else(
            || {
                let scale = if is_x { vp.xscale } else { vp.yscale };
                compute_pretty_ticks(scale[0], scale[1], 5)
            },
            |av| {
                as_r_dbl_vec(av, warns)
                    .into_iter()
                    .map(RDouble::to_f64)
                    .filter(|v| v.is_finite())
                    .collect()
            },
        );
    let draw_lbl = match list_field(grob_val, "label") {
        Some(lv) if lv.typeof_str() == "logical" => opt_bool(Some(lv), true, "label"),
        _ => true,
    };
    let custom_lbls = match list_field(grob_val, "label") {
        Some(lv) if lv.typeof_str() != "logical" => parse_labels_rval(Some(lv)),
        _ => Vec::new(),
    };
    let sc = slice_get(&gp.cols, 0, ColorRgba8::BLACK);
    let tick_len = 0.45 * vp.line_height_pt;
    if is_x {
        emit_xaxis_grob_prims(
            prims,
            vp,
            gp,
            (main_side, draw_lbl, sc, tick_len),
            (&ticks, &custom_lbls),
        );
    } else {
        emit_yaxis_grob_prims(
            prims,
            vp,
            gp,
            (main_side, draw_lbl, sc, tick_len),
            (&ticks, &custom_lbls),
        );
    }
}

/// Emits baseline, tick segments, and tick labels for a `grid::xaxisGrob`.
///
/// # Arguments
/// * `prims` - Destination scene primitive buffer.
/// * `vp` - Active [`ViewportTransform`].
/// * `gp` - Resolved [`ResolvedGpar`].
/// * `style` - `(main_side, draw_lbl, stroke_col, tick_len_pt)` tuple.
/// * `data` - `(ticks, custom_lbls)` slices.
fn emit_xaxis_grob_prims(
    prims: &mut Vec<ScenePrimitive>,
    vp: &ViewportTransform,
    gp: &ResolvedGpar,
    style: (bool, bool, ColorRgba8, f64),
    data: (&[f64], &[PlotLabel]),
) {
    let (main_side, draw_lbl, sc, tick_len) = style;
    let (ticks, custom_lbls) = data;
    let y_line = if main_side {
        vp.top_pt + vp.height_pt
    } else {
        vp.top_pt
    };
    let dir: f64 = if main_side { 1.0 } else { -1.0 };
    prims.push(ScenePrimitive::Polyline {
        points: vec![(vp.left_pt, y_line), (vp.left_pt + vp.width_pt, y_line)],
        stroke: sc,
        lwd: gp.lwd,
        lty: gp.lty,
        lend: gp.lend,
        ljoin: gp.ljoin,
    });
    for (idx, &tv) in ticks.iter().enumerate() {
        let px = vp.native_x_to_pt(tv);
        prims.push(ScenePrimitive::Polyline {
            points: vec![(px, y_line), (px, dir.mul_add(tick_len, y_line))],
            stroke: sc,
            lwd: gp.lwd,
            lty: LineType::Solid,
            lend: gp.lend,
            ljoin: gp.ljoin,
        });
        if draw_lbl {
            let lbl = custom_lbls
                .get(idx)
                .cloned()
                .unwrap_or_else(|| PlotLabel::Text(format_tick_num(tv)));
            prims.push(build_label_primitive(
                px,
                dir.mul_add(0.65_f64.mul_add(gp.fontsize_pt, tick_len), y_line),
                &lbl,
                LabelStyle {
                    col: sc,
                    font_size_pt: gp.fontsize_pt,
                    face: gp.fontface,
                    family: &gp.fontfamily,
                    h_adj: 0.5,
                    v_adj: 0.5,
                    rot_deg: 0.0,
                },
            ));
        }
    }
}

/// Emits baseline, tick segments, and tick labels for a `grid::yaxisGrob`.
///
/// # Arguments
/// * `prims` - Destination scene primitive buffer.
/// * `vp` - Active [`ViewportTransform`].
/// * `gp` - Resolved [`ResolvedGpar`].
/// * `style` - `(main_side, draw_lbl, stroke_col, tick_len_pt)` tuple.
/// * `data` - `(ticks, custom_lbls)` slices.
fn emit_yaxis_grob_prims(
    prims: &mut Vec<ScenePrimitive>,
    vp: &ViewportTransform,
    gp: &ResolvedGpar,
    style: (bool, bool, ColorRgba8, f64),
    data: (&[f64], &[PlotLabel]),
) {
    let (main_side, draw_lbl, sc, tick_len) = style;
    let (ticks, custom_lbls) = data;
    let x_line = if main_side {
        vp.left_pt
    } else {
        vp.left_pt + vp.width_pt
    };
    let dir: f64 = if main_side { -1.0 } else { 1.0 };
    prims.push(ScenePrimitive::Polyline {
        points: vec![(x_line, vp.top_pt), (x_line, vp.top_pt + vp.height_pt)],
        stroke: sc,
        lwd: gp.lwd,
        lty: gp.lty,
        lend: gp.lend,
        ljoin: gp.ljoin,
    });
    for (idx, &tv) in ticks.iter().enumerate() {
        let py = vp.native_y_to_pt(tv);
        prims.push(ScenePrimitive::Polyline {
            points: vec![(x_line, py), (dir.mul_add(tick_len, x_line), py)],
            stroke: sc,
            lwd: gp.lwd,
            lty: LineType::Solid,
            lend: gp.lend,
            ljoin: gp.ljoin,
        });
        if draw_lbl {
            let lbl = custom_lbls
                .get(idx)
                .cloned()
                .unwrap_or_else(|| PlotLabel::Text(format_tick_num(tv)));
            prims.push(build_label_primitive(
                dir.mul_add(0.35_f64.mul_add(gp.fontsize_pt, tick_len), x_line),
                py,
                &lbl,
                LabelStyle {
                    col: sc,
                    font_size_pt: gp.fontsize_pt,
                    face: gp.fontface,
                    family: &gp.fontfamily,
                    h_adj: if main_side { 1.0 } else { 0.0 },
                    v_adj: 0.5,
                    rot_deg: 0.0,
                },
            ));
        }
    }
}
