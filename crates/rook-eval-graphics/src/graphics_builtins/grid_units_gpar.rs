// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `grid::` coordinate unit constructors, unit converters, `gpar()`, `get.gpar()`, and `grid.layout()`.

use super::scene_helpers::active_grid_transform_ensured;
use super::{
    as_chr_vec, as_f64_vec, as_r_dbl_vec, as_r_int_vec, build_classed_list, colors_or_default,
    list_field, ltys_or_default, non_null_arg_ref, opt_bool, opt_f64, opt_str, scalar_f64,
    slice_cycle, slice_get,
};
use rook_core::{RDouble, RInteger};
use rook_error::{RookError, RookResult};
use rook_eval_core::coerce::to_int_vec;
use rook_eval_core::value::{AtomicStorage, EvalOutput, ListBox, RAttrs, RVal, VecBox};
use rook_eval_core::vm::Vm;
use rook_rt_graphics::{
    CM_PER_INCH, ColorRgba8, CoordUnit, FontFace, LineEnd, LineJoin, LineType, MM_PER_INCH,
    PT_PER_INCH, UnitExpr, ViewportTransform, f64_channel_to_u8, measure_text_width_pt,
    usize_to_pt_f64,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Resolved `grid::gpar(...)` styling applied during grob rendering.
#[derive(Debug, Clone)]
pub(super) struct ResolvedGpar {
    /// Stroke / text colors.
    pub(super) cols: Vec<ColorRgba8>,
    /// Fill colors (`None` if no `fill` specified in `gpar`).
    pub(super) fills: Option<Vec<ColorRgba8>>,
    /// Stroke line width (`lwd * lex`).
    pub(super) lwd: f64,
    /// Stroke dash pattern.
    pub(super) lty: LineType,
    /// Line cap style.
    pub(super) lend: LineEnd,
    /// Line join style.
    pub(super) ljoin: LineJoin,
    /// Effective font size in points (`fontsize * cex`).
    pub(super) fontsize_pt: f64,
    /// Font face.
    pub(super) fontface: FontFace,
    /// Font family string.
    pub(super) fontfamily: String,
}

/// Returns `true` when `name` is a `grid::` unit, conversion, `gpar`, or `grid.layout` builtin.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` if `name` is handled by `grid_units_gpar`.
#[inline]
pub(super) fn is_grid_unit_gpar_builtin(name: &str) -> bool {
    matches!(
        name,
        "unit"
            | "unit.c"
            | "convertX"
            | "convertY"
            | "convertWidth"
            | "convertHeight"
            | "gpar"
            | "get.gpar"
            | "grid.layout"
    )
}

/// Dispatches `unit`, `unit.c`, `convertX`..`convertHeight`, `gpar`, `get.gpar`, and `grid.layout`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `grid::` builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Builtin [`EvalOutput`].
///
/// # Errors
/// Propagates `E1502` invalid unit errors.
pub(super) fn eval_grid_unit_gpar_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    match name {
        "unit" => eval_grid_unit(args, warns),
        "unit.c" => {
            let mut items: Vec<(f64, CoordUnit, Option<String>)> = Vec::new();
            for (_, v) in args {
                items.extend(parse_unit_triples_rval(Some(v), &[], CoordUnit::Npc, warns));
            }
            Ok(EvalOutput::vis(make_grid_unit_rval(&items)))
        }
        "convertX" | "convertY" | "convertWidth" | "convertHeight" => {
            eval_grid_convert_unit(vm, name, args, warns)
        }
        "gpar" => Ok(eval_grid_gpar(args)),
        "get.gpar" => Ok(eval_grid_get_gpar(vm, args)),
        _ => Ok(eval_grid_layout(args, warns)),
    }
}

/// Cyclic [`UnitExpr`] lookup returning `slice[idx % slice.len()]` or `0.5 npc`.
///
/// # Arguments
/// * `slice` - Unit expression slice.
/// * `idx` - Zero-based index.
///
/// # Returns
/// Cloned [`UnitExpr`].
#[inline]
pub(super) fn unit_cycle(slice: &[UnitExpr], idx: usize) -> UnitExpr {
    let center_npc = UnitExpr::scalar(0.5, CoordUnit::Npc);
    slice
        .get(idx.checked_rem(slice.len()).unwrap_or(0))
        .cloned()
        .unwrap_or(center_npc)
}

/// Resolves a grob field into `Vec<UnitExpr>`, falling back to `fallback` in `def_u`.
///
/// # Arguments
/// * `grob_val` - Grob list [`RVal`].
/// * `field` - Field name (`"x"`, `"y"`, `"width"`, `"height"`, `"r"`, `"size"`).
/// * `fallback` - Default numeric coordinates when omitted.
/// * `def_u` - Default coordinate unit name.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Non-empty [`UnitExpr`] vector.
pub(super) fn grob_units(
    grob_val: &RVal,
    field: &str,
    fallback: &[f64],
    def_u: &str,
    warns: &mut Vec<&'static str>,
) -> Vec<UnitExpr> {
    let cu = CoordUnit::from_unit_str(def_u).unwrap_or(CoordUnit::Npc);
    parse_unit_triples_rval(list_field(grob_val, field), fallback, cu, warns)
        .into_iter()
        .map(|(value, unit, data_str)| UnitExpr::Scalar {
            value,
            unit,
            data_str,
        })
        .collect()
}

/// Constructs an S3 `"unit"` [`RVal`] from parallel `(value, CoordUnit, Option<String>)` triples.
///
/// # Arguments
/// * `items` - Sequence of `(numeric_value, CoordUnit, optional_str_data)` entries.
///
/// # Returns
/// S3 `c("simpleUnit", "unit", "unit_v2")` [`RVal`].
pub(super) fn make_grid_unit_rval(items: &[(f64, CoordUnit, Option<String>)]) -> RVal {
    let vals: Vec<RDouble> = items
        .iter()
        .map(|&(v, _, _)| RDouble::from_f64(v))
        .collect();
    let unit_names: Vec<Option<String>> = items
        .iter()
        .map(|&(_, u, _)| Some(u.as_str().to_owned()))
        .collect();
    let unit_data: Vec<Option<String>> = items.iter().map(|(_, _, d)| d.clone()).collect();
    let mut custom = BTreeMap::new();
    custom.insert("unit_names".to_owned(), RVal::chr_vec(unit_names));
    custom.insert("unit_data".to_owned(), RVal::chr_vec(unit_data));
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(vals),
        RAttrs {
            class: Some(vec![
                "simpleUnit".to_owned(),
                "unit".to_owned(),
                "unit_v2".to_owned(),
            ]),
            custom,
            ..RAttrs::default()
        },
    )))
}

/// Extracts `(value, CoordUnit, Option<String>)` items from an S3 `"unit"` or numeric [`RVal`].
///
/// # Arguments
/// * `val_opt` - Optional R coordinate argument.
/// * `fallback_vals` - Default numeric values when `val_opt` is absent/`NULL`.
/// * `def_u` - Default [`CoordUnit`].
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Vector of `(value, CoordUnit, Option<String>)` triples.
pub(super) fn parse_unit_triples_rval(
    val_opt: Option<&RVal>,
    fallback_vals: &[f64],
    def_u: CoordUnit,
    warns: &mut Vec<&'static str>,
) -> Vec<(f64, CoordUnit, Option<String>)> {
    let Some(v) = val_opt.and_then(non_null_arg_ref) else {
        return fallback_vals.iter().map(|&x| (x, def_u, None)).collect();
    };
    let nums: Vec<f64> = as_r_dbl_vec(v, warns)
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    if let Some((attrs, un_val)) = v
        .attrs()
        .and_then(|a| a.custom.get("unit_names").map(|u| (a, u)))
    {
        let u_strs = as_chr_vec(un_val);
        let d_strs = attrs
            .custom
            .get("unit_data")
            .map_or_else(Vec::new, as_chr_vec);
        let mut out = Vec::with_capacity(nums.len());
        for (idx, &num) in nums.iter().enumerate() {
            let cu = u_strs
                .get(idx)
                .and_then(|o| o.as_deref())
                .and_then(|s| CoordUnit::from_unit_str(s).ok())
                .unwrap_or(def_u);
            let d_opt = d_strs.get(idx).cloned().flatten();
            out.push((num, cu, d_opt));
        }
        return out;
    }
    nums.into_iter().map(|x| (x, def_u, None)).collect()
}

/// Converts a point extent/coordinate into a target [`CoordUnit`] within `vp`.
///
/// # Arguments
/// * `pt_val` - Length or relative position in `PostScript` points.
/// * `target` - Destination [`CoordUnit`].
/// * `vp` - Active [`ViewportTransform`].
/// * `is_x` - `true` for horizontal axis, `false` for vertical axis.
/// * `is_pos` - `true` for position (`convertX`/`convertY`), `false` for extent (`convertWidth`/`convertHeight`).
///
/// # Returns
/// Converted numeric scalar in `target` units.
fn points_to_coord_unit(
    pt_val: f64,
    target: CoordUnit,
    vp: &ViewportTransform,
    is_x: bool,
    is_pos: bool,
) -> f64 {
    let span_pt = if is_x { vp.width_pt } else { vp.height_pt }.max(1e-9);
    let [scale_0, scale_1] = if is_x { vp.xscale } else { vp.yscale };
    let rel_pt = if !is_pos {
        pt_val
    } else if is_x {
        pt_val - vp.left_pt
    } else {
        (vp.top_pt + vp.height_pt) - pt_val
    };
    match target {
        CoordUnit::Npc => rel_pt / span_pt,
        CoordUnit::Native => {
            if is_pos {
                (rel_pt / span_pt).mul_add(scale_1 - scale_0, scale_0)
            } else {
                (rel_pt / span_pt) * (scale_1 - scale_0)
            }
        }
        CoordUnit::Inches => rel_pt / PT_PER_INCH,
        CoordUnit::Cm => (rel_pt / PT_PER_INCH) * CM_PER_INCH,
        CoordUnit::Mm => (rel_pt / PT_PER_INCH) * MM_PER_INCH,
        CoordUnit::Pt => rel_pt,
        CoordUnit::Lines => rel_pt / vp.line_height_pt.max(1e-9),
        CoordUnit::Snpc => rel_pt / vp.width_pt.min(vp.height_pt).max(1e-9),
        CoordUnit::Char | CoordUnit::StrHeight => rel_pt / vp.font_size_pt.max(1e-9),
        CoordUnit::StrWidth => {
            let em_w = measure_text_width_pt("M", vp.font_size_pt, FontFace::Plain, "").max(1e-9);
            rel_pt / em_w
        }
    }
}

/// Parses `grid` justification (`just`, `hjust`, `vjust`) into `(h_adj, v_adj)` in `[0.0, 1.0]`.
///
/// # Arguments
/// * `just_opt` - Optional `just` character or numeric vector.
/// * `h_just_opt` - Optional numeric `hjust` override.
/// * `v_just_opt` - Optional numeric `vjust` override.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `(h_adj, v_adj)` pair (`(0.5, 0.5)` by default).
pub(super) fn parse_grid_just(
    just_opt: Option<&RVal>,
    h_just_opt: Option<&RVal>,
    v_just_opt: Option<&RVal>,
    warns: &mut Vec<&'static str>,
) -> (f64, f64) {
    let (mut h, mut v) = (0.5_f64, 0.5_f64);
    if let Some(jv) = just_opt.and_then(non_null_arg_ref) {
        if jv.typeof_str() == "character" {
            for s in as_chr_vec(jv).into_iter().flatten() {
                match s.trim().to_ascii_lowercase().as_str() {
                    "left" => h = 0.0,
                    "right" => h = 1.0,
                    "bottom" => v = 0.0,
                    "top" => v = 1.0,
                    _ => {}
                }
            }
        } else {
            let d = as_r_dbl_vec(jv, warns);
            if let Some(dh) = d.first() {
                h = dh.to_f64().clamp(0.0, 1.0);
            }
            if let Some(dv) = d.get(1) {
                v = dv.to_f64().clamp(0.0, 1.0);
            }
        }
    }
    if let Some(hv) = h_just_opt.and_then(non_null_arg_ref) {
        let hd = opt_f64(Some(hv), h, warns);
        if hd.is_finite() {
            h = hd.clamp(0.0, 1.0);
        }
    }
    if let Some(vv) = v_just_opt.and_then(non_null_arg_ref) {
        let vd = opt_f64(Some(vv), v, warns);
        if vd.is_finite() {
            v = vd.clamp(0.0, 1.0);
        }
    }
    (h, v)
}

/// Resolves an optional `gp = gpar(...)` list into [`ResolvedGpar`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `gp_opt` - Optional `gpar` list [`RVal`].
/// * `default_ps` - Device default `pointsize`.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// [`ResolvedGpar`] styling values.
///
/// # Errors
/// Propagates color, `lty`, `lineend`, or `linejoin` parsing errors.
pub(super) fn resolve_gpar_rval(
    vm: &Vm,
    gp_opt: Option<&RVal>,
    default_ps: f64,
    warns: &mut Vec<&'static str>,
) -> RookResult<ResolvedGpar> {
    let pal = &vm.graphics_mgr.palette;
    let Some(gp) = gp_opt.and_then(non_null_arg_ref) else {
        return Ok(ResolvedGpar {
            cols: vec![ColorRgba8::BLACK],
            fills: None,
            lwd: 1.0,
            lty: LineType::Solid,
            lend: LineEnd::Round,
            ljoin: LineJoin::Round,
            fontsize_pt: default_ps,
            fontface: FontFace::Plain,
            fontfamily: String::new(),
        });
    };
    let alpha_mult = opt_f64(list_field(gp, "alpha"), 1.0, warns).clamp(0.0, 1.0);
    let scale_alpha = |mut c: ColorRgba8| -> ColorRgba8 {
        c.a = f64_channel_to_u8(f64::from(c.a) * alpha_mult);
        c
    };
    let cols: Vec<ColorRgba8> =
        colors_or_default(list_field(gp, "col"), pal, ColorRgba8::BLACK, warns)
            .into_iter()
            .map(scale_alpha)
            .collect();
    let fills = list_field(gp, "fill").and_then(non_null_arg_ref).map(|fv| {
        colors_or_default(Some(fv), pal, ColorRgba8::TRANSPARENT, warns)
            .into_iter()
            .map(scale_alpha)
            .collect()
    });
    let lwd = opt_f64(list_field(gp, "lwd"), 1.0, warns).max(0.1)
        * opt_f64(list_field(gp, "lex"), 1.0, warns).max(0.1);
    let lty = slice_get(
        &ltys_or_default(list_field(gp, "lty"), LineType::Solid, warns),
        0,
        LineType::Solid,
    );
    let (lend, ljoin) = resolve_gpar_line_caps(gp, warns)?;
    let fontsize = opt_f64(list_field(gp, "fontsize"), default_ps, warns).max(1.0);
    let cex = opt_f64(list_field(gp, "cex"), 1.0, warns).max(0.05);
    let fontface = resolve_gpar_fontface(gp, warns);
    let fontfamily = opt_str(list_field(gp, "fontfamily"), "");
    Ok(ResolvedGpar {
        cols,
        fills,
        lwd,
        lty,
        lend,
        ljoin,
        fontsize_pt: fontsize * cex,
        fontface,
        fontfamily,
    })
}

/// Parses `lineend` and `linejoin` fields from a `gpar` list.
///
/// # Arguments
/// * `gp` - `gpar` list [`RVal`].
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `(LineEnd, LineJoin)` pair.
///
/// # Errors
/// Propagates unrecognized `lineend` or `linejoin` name errors.
fn resolve_gpar_line_caps(
    gp: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<(LineEnd, LineJoin)> {
    let lend = match list_field(gp, "lineend").and_then(non_null_arg_ref) {
        Some(ev) if ev.typeof_str() == "character" => {
            LineEnd::from_name(&opt_str(Some(ev), "round"))?
        }
        Some(ev) => {
            let code = as_r_int_vec(ev, warns)
                .first()
                .and_then(|r| r.to_finite_i32())
                .unwrap_or(0);
            LineEnd::from_code(code)
        }
        None => LineEnd::Round,
    };
    let ljoin = match list_field(gp, "linejoin").and_then(non_null_arg_ref) {
        Some(jv) if jv.typeof_str() == "character" => {
            LineJoin::from_name(&opt_str(Some(jv), "round"))?
        }
        Some(jv) => {
            let code = as_r_int_vec(jv, warns)
                .first()
                .and_then(|r| r.to_finite_i32())
                .unwrap_or(0);
            LineJoin::from_code(code)
        }
        None => LineJoin::Round,
    };
    Ok((lend, ljoin))
}

/// Parses `fontface` or `font` from a `gpar` list into a [`FontFace`].
///
/// # Arguments
/// * `gp` - `gpar` list [`RVal`].
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Resolved [`FontFace`].
fn resolve_gpar_fontface(gp: &RVal, warns: &mut Vec<&'static str>) -> FontFace {
    match list_field(gp, "fontface")
        .or_else(|| list_field(gp, "font"))
        .and_then(non_null_arg_ref)
    {
        Some(fv) if fv.typeof_str() == "character" => {
            match opt_str(Some(fv), "plain").to_ascii_lowercase().as_str() {
                "bold" => FontFace::Bold,
                "italic" | "oblique" => FontFace::Italic,
                "bold.italic" | "bolditalic" => FontFace::BoldItalic,
                "symbol" => FontFace::Symbol,
                _ => FontFace::Plain,
            }
        }
        Some(fv) => {
            let code = as_r_int_vec(fv, warns)
                .first()
                .and_then(|r| r.to_finite_i32())
                .unwrap_or(1);
            FontFace::from_code(code)
        }
        None => FontFace::Plain,
    }
}

/// Evaluates `grid::unit(x, units, data = NULL)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// S3 `"unit"` [`EvalOutput`].
///
/// # Errors
/// Returns [`RookError::GraphicsViewportInvalid`] (`E1502`) on empty inputs or unknown unit name.
fn eval_grid_unit(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let xs = as_f64_vec(
        Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null),
        warns,
    );
    let u_strs = as_chr_vec(Vm::arg_by_tag_or_pos(args, "units", 1).unwrap_or(&RVal::Null));
    if xs.is_empty() || u_strs.is_empty() {
        return Err(RookError::GraphicsViewportInvalid {
            detail: "'x' and 'units' must have length > 0 in unit()".to_owned(),
        });
    }
    let data_strs = Vm::arg_by_tag_or_pos(args, "data", 2)
        .and_then(non_null_arg_ref)
        .map_or_else(Vec::new, as_chr_vec);
    let n = xs.len().max(u_strs.len());
    let mut items = Vec::with_capacity(n);
    for i in 0..n {
        let u_raw = u_strs
            .get(i.checked_rem(u_strs.len()).unwrap_or(0))
            .and_then(|o| o.as_deref())
            .unwrap_or("npc");
        let cu = CoordUnit::from_unit_str(u_raw)?;
        let d_opt = if data_strs.is_empty() {
            None
        } else {
            data_strs
                .get(i.checked_rem(data_strs.len()).unwrap_or(0))
                .cloned()
                .flatten()
        };
        items.push((slice_cycle(&xs, i, 0.0), cu, d_opt));
    }
    Ok(EvalOutput::vis(make_grid_unit_rval(&items)))
}

/// Evaluates `grid::convertX`, `convertY`, `convertWidth`, and `convertHeight`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Converter builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Converted `"unit"` object (or numeric vector when `valueOnly = TRUE`).
///
/// # Errors
/// Propagates `E1502` on unknown `unitTo`.
fn eval_grid_convert_unit(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let vp = active_grid_transform_ensured(vm, false);
    let exprs: Vec<UnitExpr> = parse_unit_triples_rval(
        Vm::arg_by_tag_or_pos(args, "x", 0),
        &[0.0],
        CoordUnit::Npc,
        warns,
    )
    .into_iter()
    .map(|(value, unit, data_str)| UnitExpr::Scalar {
        value,
        unit,
        data_str,
    })
    .collect();
    let to_str = opt_str(Vm::arg_by_tag_or_pos(args, "unitTo", 1), "npc");
    let target_u = CoordUnit::from_unit_str(&to_str)?;
    let val_only = opt_bool(
        Vm::arg_by_tag_or_pos(args, "valueOnly", 2),
        false,
        "valueOnly",
    );
    let is_x = matches!(name, "convertX" | "convertWidth");
    let is_pos = matches!(name, "convertX" | "convertY");
    let mut conv_vals = Vec::with_capacity(exprs.len());
    for e in &exprs {
        let pt = if is_pos {
            if is_x {
                vp.resolve_pos_x_pt(e)
            } else {
                vp.resolve_pos_y_pt(e)
            }
        } else {
            vp.resolve_extent_pt(e, is_x)
        };
        conv_vals.push(points_to_coord_unit(pt, target_u, &vp, is_x, is_pos));
    }
    if val_only {
        Ok(EvalOutput::vis(RVal::dbl_vec(
            conv_vals.into_iter().map(RDouble::from_f64).collect(),
        )))
    } else {
        let items: Vec<(f64, CoordUnit, Option<String>)> =
            conv_vals.into_iter().map(|v| (v, target_u, None)).collect();
        Ok(EvalOutput::vis(make_grid_unit_rval(&items)))
    }
}

/// Evaluates `grid::gpar(...)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
///
/// # Returns
/// S3 `"gpar"` list [`EvalOutput`].
fn eval_grid_gpar(args: &[(Option<String>, RVal)]) -> EvalOutput {
    let mut names = Vec::with_capacity(args.len());
    let mut elems = Vec::with_capacity(args.len());
    for (tag_opt, val) in args {
        if let Some(tag) = tag_opt {
            names.push(Some(tag.clone()));
            elems.push(val.clone());
        }
    }
    EvalOutput::vis(RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(names),
            class: Some(vec!["gpar".to_owned()]),
            ..RAttrs::default()
        },
    })))
}

/// Evaluates `grid::get.gpar(names = NULL)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
///
/// # Returns
/// S3 `"gpar"` list of active/default `grid` graphical parameters.
fn eval_grid_get_gpar(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> EvalOutput {
    let vp = active_grid_transform_ensured(vm, false);
    let all = [
        ("col", RVal::scalar_str("#000000".to_owned())),
        ("fill", RVal::scalar_str("transparent".to_owned())),
        ("alpha", scalar_f64(1.0)),
        ("lty", RVal::scalar_str("solid".to_owned())),
        ("lwd", scalar_f64(1.0)),
        ("lex", scalar_f64(1.0)),
        ("fontsize", scalar_f64(vp.font_size_pt)),
        ("cex", scalar_f64(1.0)),
        ("fontfamily", RVal::scalar_str(String::new())),
        ("fontface", RVal::scalar_int(RInteger::ONE)),
    ];
    let filter_opt = Vm::arg_by_tag_or_pos(args, "names", 0).and_then(non_null_arg_ref);
    let selected: Vec<(&str, RVal)> = filter_opt.map_or_else(
        || all.to_vec(),
        |fv| {
            as_chr_vec(fv)
                .into_iter()
                .flatten()
                .filter_map(|qn| {
                    all.iter()
                        .find(|(k, _)| *k == qn.as_str())
                        .map(|(k, v)| (*k, v.clone()))
                })
                .collect()
        },
    );
    EvalOutput::vis(build_classed_list(selected, &["gpar"]))
}

/// Evaluates `grid::grid.layout(nrow = 1, ncol = 1, widths = ..., heights = ..., respect = FALSE)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// S3 `"layout"` list [`EvalOutput`].
fn eval_grid_layout(args: &[(Option<String>, RVal)], warns: &mut Vec<&'static str>) -> EvalOutput {
    let n_rows = Vm::arg_by_tag_or_pos(args, "nrow", 0)
        .and_then(|v| to_int_vec(v, warns).ok())
        .and_then(|iv| iv.first().copied())
        .and_then(RInteger::to_finite_i32)
        .unwrap_or(1)
        .max(1);
    let n_cols = Vm::arg_by_tag_or_pos(args, "ncol", 1)
        .and_then(|v| to_int_vec(v, warns).ok())
        .and_then(|iv| iv.first().copied())
        .and_then(RInteger::to_finite_i32)
        .unwrap_or(1)
        .max(1);
    let widths = Vm::arg_by_tag_or_pos(args, "widths", 2)
        .cloned()
        .unwrap_or_else(|| {
            let cnt = usize::try_from(n_cols).unwrap_or(1);
            make_grid_unit_rval(&vec![
                (1.0 / usize_to_pt_f64(cnt), CoordUnit::Npc, None);
                cnt
            ])
        });
    let heights = Vm::arg_by_tag_or_pos(args, "heights", 3)
        .cloned()
        .unwrap_or_else(|| {
            let cnt = usize::try_from(n_rows).unwrap_or(1);
            make_grid_unit_rval(&vec![
                (1.0 / usize_to_pt_f64(cnt), CoordUnit::Npc, None);
                cnt
            ])
        });
    let respect = opt_bool(Vm::arg_by_tag_or_pos(args, "respect", 4), false, "respect");
    EvalOutput::vis(build_classed_list(
        vec![
            ("nrow", RVal::scalar_int(RInteger::from_raw_abi(n_rows))),
            ("ncol", RVal::scalar_int(RInteger::from_raw_abi(n_cols))),
            ("widths", widths),
            ("heights", heights),
            ("respect", RVal::scalar_bool(respect)),
        ],
        &["layout"],
    ))
}
