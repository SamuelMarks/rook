// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `plotmath` AST lowering, `text()`, `legend()`, `strwidth()`, and `strheight()`.

use super::par_layout::prepare_base_viewport_and_clip;
use super::scene_helpers::{
    PchSymbolSpec, active_par_snapshot, emit_pch_symbol, ensure_open_graphics_device,
    push_prim_open, record_prims_on_open_page,
};
use super::{
    arg_by_tag, as_r_dbl_vec, build_classed_list, colors_or_default, extract_xy_coords,
    ltys_or_default, non_null_arg_ref, opt_f64, opt_str, parse_pchs_rval, scalar_f64, slice_cycle,
    slice_get,
};
use rook_core::{RDouble, RInteger};
use rook_error::RookResult;
use rook_eval_core::coerce::{to_chr_vec, to_int_vec};
use rook_eval_core::value::{EvalOutput, LangCall, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_graphics::{
    ColorRgba8, FontFace, LineEnd, LineJoin, LineType, MathExpr, PT_PER_INCH, ScenePrimitive,
    ViewportTransform, layout_math_expr, lookup_plotmath_symbol, measure_text_width_pt,
    usize_to_pt_f64,
};

/// Text or `plotmath` annotation label extracted from an [`RVal`].
#[derive(Debug, Clone)]
pub(super) enum PlotLabel {
    /// Plain UTF-8 text.
    Text(
        /// UTF-8 label string.
        String,
    ),
    /// Mathematical `expression(...)` / quoted call AST.
    Math(
        /// Lowered plotmath expression AST.
        MathExpr,
    ),
}

/// Typography, color, alignment, and rotation parameters for [`build_label_primitive`].
#[derive(Debug, Clone, Copy)]
pub(super) struct LabelStyle<'a> {
    /// Text foreground color.
    pub(super) col: ColorRgba8,
    /// Font size in `PostScript` points.
    pub(super) font_size_pt: f64,
    /// Font face style.
    pub(super) face: FontFace,
    /// Font family name.
    pub(super) family: &'a str,
    /// Horizontal justification in `[0.0, 1.0]`.
    pub(super) h_adj: f64,
    /// Vertical justification in `[0.0, 1.0]`.
    pub(super) v_adj: f64,
    /// Counter-clockwise rotation angle in degrees.
    pub(super) rot_deg: f64,
}

/// Layout geometry and resolved styling for [`emit_legend_rows`].
struct LegendBoxSpec {
    /// Left X coordinate of legend box in points.
    left_pt: f64,
    /// Top Y coordinate of legend box in points.
    top_pt: f64,
    /// Font size in points.
    font_sz: f64,
    /// Row height in points.
    row_h: f64,
    /// Swatch width in points.
    swatch_w: f64,
    /// Box padding in points.
    pad: f64,
    /// Foreground border color.
    fg: ColorRgba8,
    /// Box background fill color.
    box_bg: ColorRgba8,
    /// Line width in points.
    lwd: f64,
    /// Font family name.
    family: String,
    /// Line cap style.
    lend: LineEnd,
    /// Line join style.
    ljoin: LineJoin,
}

/// Returns `true` when `name` is `text`, `legend`, `strwidth`, or `strheight`.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` if `name` is handled by `plotmath_legend_text`.
#[inline]
pub(super) fn is_plotmath_text_builtin(name: &str) -> bool {
    matches!(name, "text" | "legend" | "strwidth" | "strheight")
}

/// Dispatches `text`, `legend`, `strwidth`, and `strheight`.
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
/// Propagates `E1501`, missing `legend`, or invalid `units` errors.
pub(super) fn eval_plotmath_text_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    match name {
        "text" => eval_base_text(vm, args, warns),
        "legend" => eval_base_legend(vm, args, warns),
        _ => eval_base_str_measure(vm, name == "strwidth", args, warns),
    }
}

/// Extracts optional [`PlotLabel`] vector from an [`RVal`] (`expression`, `call`, or `character`).
///
/// # Arguments
/// * `val_opt` - Optional label argument (`character`, `expression`, or `call`).
///
/// # Returns
/// Vector of [`PlotLabel`] entries.
pub(super) fn parse_labels_rval(val_opt: Option<&RVal>) -> Vec<PlotLabel> {
    let Some(v) = val_opt.and_then(non_null_arg_ref) else {
        return Vec::new();
    };
    if let RVal::List(lb) = v
        && lb.is_expr_vec
    {
        return lb
            .elems
            .iter()
            .map(lang_rval_to_math_expr)
            .map(PlotLabel::Math)
            .collect();
    }
    if matches!(v, RVal::Call(_)) {
        return vec![PlotLabel::Math(lang_rval_to_math_expr(v))];
    }
    to_chr_vec(v)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|opt| opt.map(PlotLabel::Text))
        .collect()
}

/// Recursively lowers an R language object (`Call` / `Symbol` / literal `RVal`) into a [`MathExpr`].
///
/// # Arguments
/// * `val` - Language or atomic R value.
///
/// # Returns
/// Lowered [`MathExpr`] AST node.
fn lang_rval_to_math_expr(val: &RVal) -> MathExpr {
    match val {
        RVal::Symbol(s) => lookup_plotmath_symbol(s).map_or_else(
            || MathExpr::Italic(s.clone()),
            |sym| MathExpr::Symbol(sym.to_owned()),
        ),
        RVal::Call(lc) => lower_math_call(lc),
        RVal::Null
        | RVal::MissingArg
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => {
            let txt = to_chr_vec(val)
                .ok()
                .and_then(|v| v.first().cloned().flatten())
                .unwrap_or_default();
            MathExpr::Plain(txt)
        }
    }
}

/// Lowers an R [`LangCall`] node into a structured [`MathExpr`].
///
/// # Arguments
/// * `lc` - Lowered language call.
///
/// # Returns
/// [`MathExpr`] representing scripts, fractions, radicals, accents, or operators.
fn lower_math_call(lc: &LangCall) -> MathExpr {
    let head = match &lc.head {
        RVal::Symbol(s) | RVal::Builtin(s) => s.as_str(),
        RVal::Null
        | RVal::MissingArg
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => "",
    };
    let arg_at = |idx: usize| -> MathExpr {
        lc.args
            .get(idx)
            .map_or(MathExpr::Plain(String::new()), |(_, a)| {
                lang_rval_to_math_expr(a)
            })
    };
    match head {
        "^" => MathExpr::Sup(Box::new(arg_at(0)), Box::new(arg_at(1))),
        "[" => MathExpr::Sub(Box::new(arg_at(0)), Box::new(arg_at(1))),
        "frac" | "over" => MathExpr::Frac(Box::new(arg_at(0)), Box::new(arg_at(1))),
        "sqrt" => MathExpr::Sqrt(Box::new(arg_at(0))),
        "hat" => MathExpr::Accent {
            accent: "^".to_owned(),
            body: Box::new(arg_at(0)),
        },
        "bar" => MathExpr::Accent {
            accent: "\u{00AF}".to_owned(),
            body: Box::new(arg_at(0)),
        },
        "tilde" => MathExpr::Accent {
            accent: "~".to_owned(),
            body: Box::new(arg_at(0)),
        },
        "bold" => MathExpr::Bold(flatten_math_plain(&arg_at(0))),
        "italic" => MathExpr::Italic(flatten_math_plain(&arg_at(0))),
        "plain" => MathExpr::Plain(flatten_math_plain(&arg_at(0))),
        "paste" | "paste0" => MathExpr::Row(
            lc.args
                .iter()
                .map(|(_, a)| lang_rval_to_math_expr(a))
                .collect(),
        ),
        "(" => MathExpr::Row(vec![
            MathExpr::Plain("(".to_owned()),
            arg_at(0),
            MathExpr::Plain(")".to_owned()),
        ]),
        "+" | "-" | "*" | "/" | "==" | "!=" | "<=" | ">=" | "%+-%" | "%*%" => {
            lower_math_operator(head, lc)
        }
        other => lower_math_function_call(other, lc),
    }
}

/// Lowers unary or binary `plotmath` operator calls into [`MathExpr::Row`].
///
/// # Arguments
/// * `head` - Operator spelling.
/// * `lc` - Enclosing [`LangCall`].
///
/// # Returns
/// [`MathExpr::Row`] node.
fn lower_math_operator(head: &str, lc: &LangCall) -> MathExpr {
    let a0 = lc
        .args
        .first()
        .map_or(MathExpr::Plain(String::new()), |(_, a)| {
            lang_rval_to_math_expr(a)
        });
    if lc.args.len() == 1 {
        return MathExpr::Row(vec![MathExpr::Plain(head.to_owned()), a0]);
    }
    let a1 = lc
        .args
        .get(1)
        .map_or(MathExpr::Plain(String::new()), |(_, a)| {
            lang_rval_to_math_expr(a)
        });
    let op_node = match head {
        "*" => MathExpr::Plain(String::new()),
        "==" => MathExpr::Plain(" = ".to_owned()),
        "%+-%" => MathExpr::Symbol(" \u{00B1} ".to_owned()),
        "%*%" => MathExpr::Symbol(" \u{00D7} ".to_owned()),
        "!=" => MathExpr::Symbol(" \u{2260} ".to_owned()),
        "<=" => MathExpr::Symbol(" \u{2264} ".to_owned()),
        ">=" => MathExpr::Symbol(" \u{2265} ".to_owned()),
        other => MathExpr::Plain(format!(" {other} ")),
    };
    MathExpr::Row(vec![a0, op_node, a1])
}

/// Lowers a general `f(a, b, ...)` `plotmath` function call into [`MathExpr::Row`].
///
/// # Arguments
/// * `head` - Function symbol name.
/// * `lc` - Enclosing [`LangCall`].
///
/// # Returns
/// [`MathExpr::Row`] node.
fn lower_math_function_call(head: &str, lc: &LangCall) -> MathExpr {
    let head_node = lookup_plotmath_symbol(head).map_or_else(
        || MathExpr::Plain(head.to_owned()),
        |s| MathExpr::Symbol(s.to_owned()),
    );
    let mut row = vec![head_node, MathExpr::Plain("(".to_owned())];
    for (idx, (_, a)) in lc.args.iter().enumerate() {
        if idx > 0 {
            row.push(MathExpr::Plain(", ".to_owned()));
        }
        row.push(lang_rval_to_math_expr(a));
    }
    row.push(MathExpr::Plain(")".to_owned()));
    MathExpr::Row(row)
}

/// Extracts raw text when `bold(...)` / `italic(...)` / `plain(...)` wraps an expression.
///
/// # Arguments
/// * `expr` - Plotmath expression node.
///
/// # Returns
/// Flattened string representation.
fn flatten_math_plain(expr: &MathExpr) -> String {
    match expr {
        MathExpr::Plain(s) | MathExpr::Italic(s) | MathExpr::Bold(s) | MathExpr::Symbol(s) => {
            s.clone()
        }
        MathExpr::Row(items) => items.iter().map(flatten_math_plain).collect(),
        MathExpr::Sup(a, b) => format!("{}^{}", flatten_math_plain(a), flatten_math_plain(b)),
        MathExpr::Sub(a, b) => format!("{}_{}", flatten_math_plain(a), flatten_math_plain(b)),
        MathExpr::Frac(a, b) => format!("{}/{}", flatten_math_plain(a), flatten_math_plain(b)),
        MathExpr::Sqrt(a) => flatten_math_plain(a),
        MathExpr::Accent { body, .. } => flatten_math_plain(body),
    }
}

/// Builds a [`ScenePrimitive::TextSpan`] or [`ScenePrimitive::MathText`] for a [`PlotLabel`].
///
/// # Arguments
/// * `x` - Anchor X coordinate in points.
/// * `y` - Anchor Y coordinate in points.
/// * `label` - Plain text or plotmath [`PlotLabel`].
/// * `style` - [`LabelStyle`] typography, alignment, and rotation.
///
/// # Returns
/// [`ScenePrimitive`] text or math node.
pub(super) fn build_label_primitive(
    x: f64,
    y: f64,
    label: &PlotLabel,
    style: LabelStyle<'_>,
) -> ScenePrimitive {
    match label {
        PlotLabel::Text(s) => ScenePrimitive::TextSpan {
            x,
            y,
            text: s.clone(),
            col: style.col,
            font_size_pt: style.font_size_pt,
            font_face: style.face,
            family: style.family.to_owned(),
            hadj: style.h_adj,
            vadj: style.v_adj,
            rot_deg: style.rot_deg,
        },
        PlotLabel::Math(expr) => ScenePrimitive::MathText {
            x,
            y,
            expr: expr.clone(),
            col: style.col,
            font_size_pt: style.font_size_pt,
            hadj: style.h_adj,
            vadj: style.v_adj,
            rot_deg: style.rot_deg,
        },
    }
}

/// Evaluates `graphics::text(x, y = NULL, labels = seq_along(x$x), adj = NULL, pos = NULL, ...)`.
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
pub(super) fn eval_base_text(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let vp = prepare_base_viewport_and_clip(vm, "text", false)?;
    let x_arg = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let y_opt = Vm::arg_by_tag_or_pos(args, "y", 1);
    let (xs, ys) = extract_xy_coords(x_arg, y_opt, warns);
    let mut labels = parse_labels_rval(Vm::arg_by_tag_or_pos(args, "labels", 2));
    if labels.is_empty() {
        labels = (1..=xs.len())
            .map(|i| PlotLabel::Text(i.to_string()))
            .collect();
    }
    let ps_snap = active_par_snapshot(vm);
    let pal = vm.graphics_mgr.palette.clone();
    let cols = colors_or_default(arg_by_tag(args, "col"), &pal, ps_snap.col, warns);
    let cex = opt_f64(arg_by_tag(args, "cex"), 1.0, warns).max(0.05) * ps_snap.cex;
    let face = arg_by_tag(args, "font")
        .and_then(|v| to_int_vec(v, warns).ok())
        .and_then(|iv| iv.first().copied())
        .and_then(RInteger::to_finite_i32)
        .map_or(ps_snap.font, FontFace::from_code);
    let srt = opt_f64(arg_by_tag(args, "srt"), ps_snap.srt, warns);
    let offset_em = opt_f64(Vm::arg_by_tag_or_pos(args, "offset", 5), 0.5, warns);
    let pos_opt = Vm::arg_by_tag_or_pos(args, "pos", 4)
        .and_then(non_null_arg_ref)
        .and_then(|v| to_int_vec(v, warns).ok())
        .and_then(|iv| iv.first().copied())
        .and_then(RInteger::to_finite_i32);

    let (mut h_adj, mut v_adj) = (ps_snap.adj, 0.5_f64);
    if let Some(av) = Vm::arg_by_tag_or_pos(args, "adj", 3).and_then(non_null_arg_ref) {
        let ad = as_r_dbl_vec(av, warns);
        if let Some(h) = ad.first() {
            h_adj = h.to_f64().clamp(0.0, 1.0);
        }
        if let Some(v) = ad.get(1) {
            v_adj = v.to_f64().clamp(0.0, 1.0);
        }
    }

    let font_sz = ps_snap.ps * cex;
    let off_pt = offset_em * font_sz;
    let fallback_lbl = PlotLabel::Text(String::new());
    let n = xs.len().min(ys.len());
    for i in 0..n {
        let px = vp.native_x_to_pt(slice_get(&xs, i, f64::NAN));
        let py = vp.native_y_to_pt(slice_get(&ys, i, f64::NAN));
        if ![px, py].into_iter().all(f64::is_finite) {
            continue;
        }
        let (ax, ay, eh, ev) = apply_text_pos_offset((px, py), pos_opt, off_pt, (h_adj, v_adj));
        let lbl = labels
            .get(i.checked_rem(labels.len()).unwrap_or(0))
            .unwrap_or(&fallback_lbl);
        push_prim_open(
            vm,
            build_label_primitive(
                ax,
                ay,
                lbl,
                LabelStyle {
                    col: slice_cycle(&cols, i, ps_snap.col),
                    font_size_pt: font_sz,
                    face,
                    family: &ps_snap.family,
                    h_adj: eh,
                    v_adj: ev,
                    rot_deg: srt,
                },
            ),
        );
    }
    Ok(EvalOutput::invis(RVal::Null))
}

/// Applies `pos = 1..4` offset and justification override for `text()`.
///
/// # Arguments
/// * `pt` - `(px, py)` base point coordinates.
/// * `pos_opt` - Optional `pos` code (`1` below, `2` left, `3` above, `4` right).
/// * `off_pt` - Offset distance in points.
/// * `default_adj` - Default `(h_adj, v_adj)` pair.
///
/// # Returns
/// `(x_pt, y_pt, h_adj, v_adj)` tuple.
fn apply_text_pos_offset(
    pt: (f64, f64),
    pos_opt: Option<i32>,
    off_pt: f64,
    default_adj: (f64, f64),
) -> (f64, f64, f64, f64) {
    let (px, py) = pt;
    match pos_opt {
        Some(1) => (px, py + off_pt, 0.5, 1.0),
        Some(2) => (px - off_pt, py, 1.0, 0.5),
        Some(3) => (px, py - off_pt, 0.5, 0.0),
        Some(4) => (px + off_pt, py, 0.0, 0.5),
        _ => (px, py, default_adj.0, default_adj.1),
    }
}

/// Evaluates `graphics::legend(x, y = NULL, legend, fill = NULL, col, border = "black", ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible `list(rect = list(w, h, left, top), text = list(x, y))`.
///
/// # Errors
/// Propagates `E1501` or missing `legend` errors.
fn eval_base_legend(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let vp = prepare_base_viewport_and_clip(vm, "legend", false)?;
    let x_arg = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument 'x' is missing in legend()"))?;
    let y_opt = Vm::arg_by_tag_or_pos(args, "y", 1).and_then(non_null_arg_ref);
    let legend_arg = arg_by_tag(args, "legend").or_else(|| {
        if x_arg.typeof_str() == "character" && y_opt.is_some() {
            y_opt
        } else {
            Vm::arg_by_tag_or_pos(args, "legend", 2)
        }
    });
    let labels = parse_labels_rval(legend_arg);
    if labels.is_empty() {
        return Err(rt_err("'legend' is missing with no default"));
    }

    let ps_snap = active_par_snapshot(vm);
    let cex = opt_f64(arg_by_tag(args, "cex"), 1.0, warns).max(0.1) * ps_snap.cex;
    let font_sz = ps_snap.ps * cex;
    let row_h = 1.35 * font_sz;
    let swatch_w = 1.8 * font_sz;
    let pad = 0.6 * font_sz;
    let max_txt_w = labels
        .iter()
        .map(|l| match l {
            PlotLabel::Text(s) => {
                measure_text_width_pt(s, font_sz, FontFace::Plain, &ps_snap.family)
            }
            PlotLabel::Math(m) => layout_math_expr(m, font_sz).width_pt,
        })
        .fold(font_sz, f64::max);
    let box_width_pt = 2.0_f64.mul_add(pad, 0.5_f64.mul_add(font_sz, swatch_w + max_txt_w));
    let box_height_pt = 2.0_f64.mul_add(pad, usize_to_pt_f64(labels.len()) * row_h);
    let inset = opt_f64(arg_by_tag(args, "inset"), 0.02, warns).clamp(0.0, 0.45);
    let (left_pt, top_pt) = compute_legend_origin(
        &vp,
        x_arg,
        y_opt,
        (box_width_pt, box_height_pt),
        inset,
        warns,
    );

    let pal = vm.graphics_mgr.palette.clone();
    let bty = opt_str(arg_by_tag(args, "bty"), "o");
    let def_box_bg = if ps_snap.bg.is_transparent() {
        ColorRgba8::WHITE
    } else {
        ps_snap.bg
    };
    let box_bg = slice_get(
        &colors_or_default(arg_by_tag(args, "bg"), &pal, def_box_bg, warns),
        0,
        ColorRgba8::WHITE,
    );

    let mut prims = Vec::new();
    if !bty.eq_ignore_ascii_case("n") {
        prims.push(ScenePrimitive::Rect {
            x: left_pt,
            y: top_pt,
            width: box_width_pt,
            height: box_height_pt,
            fill: (!box_bg.is_transparent()).then_some(box_bg),
            stroke: Some(ps_snap.fg),
            lwd: 1.0,
            lty: LineType::Solid,
        });
    }

    let box_spec = LegendBoxSpec {
        left_pt,
        top_pt,
        font_sz,
        row_h,
        swatch_w,
        pad,
        fg: ps_snap.fg,
        box_bg,
        lwd: opt_f64(arg_by_tag(args, "lwd"), 1.0, warns).max(0.1),
        family: ps_snap.family,
        lend: ps_snap.lend,
        ljoin: ps_snap.ljoin,
    };
    let (label_horiz, label_vert) =
        emit_legend_rows(&mut prims, &vp, &labels, &box_spec, (args, &pal), warns);
    record_prims_on_open_page(vm, prims);

    Ok(EvalOutput::invis(build_legend_return_list(
        &vp,
        (left_pt, top_pt, box_width_pt, box_height_pt),
        label_horiz,
        label_vert,
    )))
}

/// Resolves `(left_pt, top_pt)` of the legend box from a keyword (`"topright"`) or `(x, y)` coordinates.
///
/// # Arguments
/// * `vp` - Active [`ViewportTransform`].
/// * `x_arg` - Keyword string or X coordinate [`RVal`].
/// * `y_opt` - Optional Y coordinate [`RVal`].
/// * `box_size` - `(box_width_pt, box_height_pt)` dimensions in points.
/// * `inset` - Fractional inset from viewport edges.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `(left_pt, top_pt)` top-left anchor in points.
fn compute_legend_origin(
    vp: &ViewportTransform,
    x_arg: &RVal,
    y_opt: Option<&RVal>,
    box_size: (f64, f64),
    inset: f64,
    warns: &mut Vec<&'static str>,
) -> (f64, f64) {
    let (box_width_pt, box_height_pt) = box_size;
    if x_arg.typeof_str() == "character" {
        let kw = opt_str(Some(x_arg), "topright").to_ascii_lowercase();
        let ix = inset * vp.width_pt;
        let iy = inset * vp.height_pt;
        let lx = if kw.contains("left") {
            vp.left_pt + ix
        } else if kw.contains("right") {
            (vp.left_pt + vp.width_pt - ix - box_width_pt).max(vp.left_pt)
        } else {
            0.5_f64.mul_add(vp.width_pt - box_width_pt, vp.left_pt)
        };
        let ty = if kw.contains("top") {
            vp.top_pt + iy
        } else if kw.contains("bottom") {
            (vp.top_pt + vp.height_pt - iy - box_height_pt).max(vp.top_pt)
        } else {
            0.5_f64.mul_add(vp.height_pt - box_height_pt, vp.top_pt)
        };
        (lx, ty)
    } else {
        let (xs, ys) = extract_xy_coords(x_arg, y_opt, warns);
        (
            vp.native_x_to_pt(slice_get(&xs, 0, vp.xscale[0])),
            vp.native_y_to_pt(slice_get(&ys, 0, vp.yscale[1])),
        )
    }
}

/// Emits fill swatches, line samples, `pch` symbols, and text spans for each legend entry.
///
/// # Arguments
/// * `prims` - Destination scene primitive buffer.
/// * `vp` - Active [`ViewportTransform`].
/// * `labels` - Parsed legend entry labels.
/// * `spec` - [`LegendBoxSpec`] layout metrics.
/// * `call_ctx` - `(args, palette)` tuple of call arguments and session palette.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `(text_xs, text_ys)` user-coordinate vectors for `legend()$text`.
fn emit_legend_rows(
    prims: &mut Vec<ScenePrimitive>,
    vp: &ViewportTransform,
    labels: &[PlotLabel],
    spec: &LegendBoxSpec,
    call_ctx: (&[(Option<String>, RVal)], &[ColorRgba8]),
    warns: &mut Vec<&'static str>,
) -> (Vec<RDouble>, Vec<RDouble>) {
    let (args, pal) = call_ctx;
    let cols = colors_or_default(arg_by_tag(args, "col"), pal, spec.fg, warns);
    let text_cols = colors_or_default(arg_by_tag(args, "text.col"), pal, spec.fg, warns);
    let fills_opt = arg_by_tag(args, "fill")
        .and_then(non_null_arg_ref)
        .map(|fv| colors_or_default(Some(fv), pal, spec.fg, warns));
    let ltys_opt = arg_by_tag(args, "lty")
        .and_then(non_null_arg_ref)
        .map(|lv| ltys_or_default(Some(lv), LineType::Solid, warns));
    let pchs_opt = arg_by_tag(args, "pch")
        .and_then(non_null_arg_ref)
        .map(|pv| parse_pchs_rval(Some(pv), 1, warns));

    let mut label_horiz = Vec::with_capacity(labels.len());
    let mut label_vert = Vec::with_capacity(labels.len());
    for (i, lbl) in labels.iter().enumerate() {
        let cy = (usize_to_pt_f64(i) + 0.5).mul_add(spec.row_h, spec.top_pt + spec.pad);
        let c = slice_cycle(&cols, i, spec.fg);
        if let Some(ref fvec) = fills_opt {
            let fc = slice_cycle(fvec.as_slice(), i, c);
            prims.push(ScenePrimitive::Rect {
                x: spec.left_pt + spec.pad,
                y: (-0.35_f64).mul_add(spec.font_sz, cy),
                width: 0.9 * spec.font_sz,
                height: 0.7 * spec.font_sz,
                fill: Some(fc),
                stroke: Some(spec.fg),
                lwd: 0.8,
                lty: LineType::Solid,
            });
        }
        if let Some(ref lvec) = ltys_opt {
            let lt = slice_cycle(lvec.as_slice(), i, LineType::Solid);
            if lt != LineType::Blank {
                prims.push(ScenePrimitive::Polyline {
                    points: vec![
                        (spec.left_pt + spec.pad, cy),
                        (spec.left_pt + spec.pad + spec.swatch_w, cy),
                    ],
                    stroke: c,
                    lwd: spec.lwd,
                    lty: lt,
                    lend: spec.lend,
                    ljoin: spec.ljoin,
                });
            }
        }
        if let Some(ref pvec) = pchs_opt {
            emit_pch_symbol(
                prims,
                PchSymbolSpec {
                    cx: 0.5_f64.mul_add(spec.swatch_w, spec.left_pt + spec.pad),
                    cy,
                    pch: slice_cycle(pvec.as_slice(), i, 1),
                    radius_pt: 0.28 * spec.font_sz,
                    col: c,
                    bg: spec.box_bg,
                    lwd: spec.lwd,
                },
            );
        }
        let tx_pt = 0.45_f64.mul_add(spec.font_sz, spec.left_pt + spec.pad + spec.swatch_w);
        prims.push(build_label_primitive(
            tx_pt,
            cy,
            lbl,
            LabelStyle {
                col: slice_cycle(&text_cols, i, spec.fg),
                font_size_pt: spec.font_sz,
                face: FontFace::Plain,
                family: &spec.family,
                h_adj: 0.0,
                v_adj: 0.5,
                rot_deg: 0.0,
            },
        ));
        let ux = ((tx_pt - vp.left_pt) / vp.width_pt.max(1.0))
            .mul_add(vp.xscale[1] - vp.xscale[0], vp.xscale[0]);
        let uy = (-((cy - vp.top_pt) / vp.height_pt.max(1.0)))
            .mul_add(vp.yscale[1] - vp.yscale[0], vp.yscale[1]);
        label_horiz.push(RDouble::from_f64(ux));
        label_vert.push(RDouble::from_f64(uy));
    }
    (label_horiz, label_vert)
}

/// Builds the `list(rect = list(w, h, left, top), text = list(x, y))` return object for `legend()`.
///
/// # Arguments
/// * `vp` - Active [`ViewportTransform`].
/// * `rect_pt` - `(left_pt, top_pt, box_width_pt, box_height_pt)` box metrics in points.
/// * `label_horiz` - Entry label X coordinates in user space.
/// * `label_vert` - Entry label Y coordinates in user space.
///
/// # Returns
/// Nested [`RVal::List`].
fn build_legend_return_list(
    vp: &ViewportTransform,
    rect_pt: (f64, f64, f64, f64),
    label_horiz: Vec<RDouble>,
    label_vert: Vec<RDouble>,
) -> RVal {
    let (left_pt, top_pt, box_width_pt, box_height_pt) = rect_pt;
    let ux_left = ((left_pt - vp.left_pt) / vp.width_pt.max(1.0))
        .mul_add(vp.xscale[1] - vp.xscale[0], vp.xscale[0]);
    let uy_top = (-((top_pt - vp.top_pt) / vp.height_pt.max(1.0)))
        .mul_add(vp.yscale[1] - vp.yscale[0], vp.yscale[1]);
    let uw = (box_width_pt / vp.width_pt.max(1.0)) * (vp.xscale[1] - vp.xscale[0]).abs();
    let uh = (box_height_pt / vp.height_pt.max(1.0)) * (vp.yscale[1] - vp.yscale[0]).abs();

    let rect_list = build_classed_list(
        vec![
            ("w", scalar_f64(uw)),
            ("h", scalar_f64(uh)),
            ("left", scalar_f64(ux_left)),
            ("top", scalar_f64(uy_top)),
        ],
        &[],
    );
    let text_list = build_classed_list(
        vec![
            ("x", RVal::dbl_vec(label_horiz)),
            ("y", RVal::dbl_vec(label_vert)),
        ],
        &[],
    );
    build_classed_list(vec![("rect", rect_list), ("text", text_list)], &[])
}

/// Evaluates `graphics::strwidth(s, units = "user", cex = NULL, font = NULL)` and `strheight(...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `is_width` - `true` for `strwidth`, `false` for `strheight`.
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Numeric vector of measured string widths or heights.
///
/// # Errors
/// Propagates `E1502` or invalid `units` errors.
fn eval_base_str_measure(
    vm: &mut Vm,
    is_width: bool,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    ensure_open_graphics_device(vm);
    let labels = parse_labels_rval(Vm::arg_by_tag_or_pos(args, "s", 0));
    let units = opt_str(Vm::arg_by_tag_or_pos(args, "units", 1), "user");
    let (dev_w, dev_h) = vm.graphics_mgr.dev_size_pt();
    let ps_snap = active_par_snapshot(vm);
    let vp = ViewportTransform::from_base_par(dev_w, dev_h, &ps_snap)?;
    let cex = opt_f64(Vm::arg_by_tag_or_pos(args, "cex", 2), 1.0, warns).max(0.05) * ps_snap.cex;
    let face = Vm::arg_by_tag_or_pos(args, "font", 3)
        .and_then(|v| to_int_vec(v, warns).ok())
        .and_then(|iv| iv.first().copied())
        .and_then(RInteger::to_finite_i32)
        .map_or(ps_snap.font, FontFace::from_code);
    let font_sz = ps_snap.ps * cex;
    let family = ps_snap.family;

    let mut out = Vec::with_capacity(labels.len());
    for lbl in &labels {
        let pt_val = if is_width {
            match lbl {
                PlotLabel::Text(s) => measure_text_width_pt(s, font_sz, face, &family),
                PlotLabel::Math(m) => layout_math_expr(m, font_sz).width_pt,
            }
        } else {
            match lbl {
                PlotLabel::Text(_) => 0.85 * font_sz,
                PlotLabel::Math(m) => {
                    let b = layout_math_expr(m, font_sz);
                    b.ascent_pt + b.descent_pt
                }
            }
        };
        let converted = match units.trim().to_ascii_lowercase().as_str() {
            "inches" | "in" => pt_val / PT_PER_INCH,
            "figure" => {
                if is_width {
                    pt_val / dev_w.max(1.0)
                } else {
                    pt_val / dev_h.max(1.0)
                }
            }
            "user" => {
                if is_width {
                    (pt_val / vp.width_pt.max(1.0)) * (vp.xscale[1] - vp.xscale[0]).abs()
                } else {
                    (pt_val / vp.height_pt.max(1.0)) * (vp.yscale[1] - vp.yscale[0]).abs()
                }
            }
            other => {
                return Err(rt_err(format!(
                    "invalid 'units' ('{other}') in strwidth/strheight"
                )));
            }
        };
        out.push(RDouble::from_f64(converted));
    }
    Ok(EvalOutput::vis(RVal::dbl_vec(out)))
}
