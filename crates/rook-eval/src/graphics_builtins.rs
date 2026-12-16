// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.6 `grDevices::`, Base `graphics::`, and `grid::` Builtin Engine (`rook-eval::graphics_builtins`).
//!
//! Connects R plotting, color-space, device-lifecycle, and viewport/grob calls to
//! [`rook_rt::graphics_ir`] and [`rook_rt::graphics_devices`].
#![allow(
    clippy::suboptimal_flops,
    clippy::similar_names,
    clippy::too_many_lines
)]

use crate::coerce::{to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec};
use crate::value::{
    AtomicStorage, EvalFlow, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err,
};
use crate::vm::Vm;
use rook_core::{ProbScale, RDouble, RInteger, RLogical, TailSide};
use rook_error::{RookError, RookResult};
use rook_rt::{
    CM_PER_INCH, ClosedDeviceOutput, ColorRgba8, CoordUnit, DeviceBackendSpec, FontFace,
    GraphicalParams, GridViewportEntry, LayoutGridSpec, LineEnd, LineJoin, LineType, MM_PER_INCH,
    MathExpr, PT_PER_INCH, PdfColorModel, ScenePrimitive, UnitExpr, ViewportTransform,
    encode_scene_canvas_binary, f64_channel_to_u8, generate_hcl_colors, generate_palette_colors,
    lookup_plotmath_symbol, measure_text_width_pt, r_named_colors, render_pages_pdf,
    render_scene_png, render_scene_svg, usize_to_pt_f64,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Constructs a scalar double [`RVal`] from an `f64`.
///
/// # Arguments
/// * `val` - Floating-point scalar.
///
/// # Returns
/// Scalar double [`RVal`].
#[inline]
fn scalar_f64(val: f64) -> RVal {
    RVal::scalar_dbl(RDouble::from_f64(val))
}

/// Returns the `usize` element count of an [`RVal`].
///
/// # Arguments
/// * `val` - R value.
///
/// # Returns
/// Element count clamped to `usize::MAX`.
#[inline]
fn rval_len(val: &RVal) -> usize {
    usize::try_from(val.r_len_u64()).unwrap_or(usize::MAX)
}

/// Safe slice lookup returning a copy of `slice[idx]` or `fallback`.
///
/// # Arguments
/// * `slice` - Source slice.
/// * `idx` - Zero-based index.
/// * `fallback` - Default value returned when `idx >= slice.len()`.
///
/// # Returns
/// Element at `idx` or `fallback`.
#[inline]
fn slice_get<T: Copy>(slice: &[T], idx: usize, fallback: T) -> T {
    slice.get(idx).copied().unwrap_or(fallback)
}

/// Safe cyclic slice lookup returning `slice[idx % slice.len()]` or `fallback` when empty.
///
/// # Arguments
/// * `slice` - Source slice to cycle.
/// * `idx` - Zero-based logical index.
/// * `fallback` - Default value when `slice` is empty.
///
/// # Returns
/// Cycled element or `fallback`.
#[inline]
fn slice_cycle<T: Copy>(slice: &[T], idx: usize, fallback: T) -> T {
    slice
        .get(idx.checked_rem(slice.len()).unwrap_or(0))
        .copied()
        .unwrap_or(fallback)
}

/// Builtins exported by `grDevices::`.
pub const GRDEVICES_BUILTIN_NAMES: &[&str] = &[
    "colors",
    "colours",
    "rgb",
    "gray",
    "grey",
    "hsv",
    "hcl",
    "hcl.colors",
    "palette.colors",
    "palette",
    "col2rgb",
    "adjustcolor",
    "as.raster",
    "is.raster",
    "svg",
    "pdf",
    "png",
    "wasmCanvasDevice",
    "dev.cur",
    "dev.list",
    "dev.next",
    "dev.prev",
    "dev.set",
    "dev.off",
    "graphics.off",
    "dev.size",
    "dev.control",
    "recordPlot",
    "replayPlot",
];

/// Builtins exported by `graphics::`.
pub const GRAPHICS_PKG_BUILTIN_NAMES: &[&str] = &[
    "plot",
    "plot.new",
    "plot.window",
    "par",
    "plot.default",
    "plot.formula",
    "plot.lm",
    "points",
    "lines",
    "segments",
    "arrows",
    "abline",
    "rect",
    "polygon",
    "polypath",
    "text",
    "mtext",
    "title",
    "axis",
    "Axis",
    "box",
    "grid",
    "legend",
    "rasterImage",
    "strwidth",
    "strheight",
    "hist",
    "boxplot",
    "boxplot.default",
    "boxplot.formula",
    "barplot",
    "pie",
    "dotchart",
    "stripchart",
    "image",
    "contour",
    "filled.contour",
    "pairs",
    "matplot",
    "matlines",
    "matpoints",
    "curve",
    "qqnorm",
    "qqline",
    "qqplot",
    "layout",
    "layout.show",
    "split.screen",
    "screen",
    "erase.screen",
    "close.screen",
];

/// Builtins exported by `grid::`.
pub const GRID_BUILTIN_NAMES: &[&str] = &[
    "unit",
    "unit.c",
    "convertX",
    "convertY",
    "convertWidth",
    "convertHeight",
    "gpar",
    "get.gpar",
    "grid.layout",
    "viewport",
    "grid.newpage",
    "pushViewport",
    "popViewport",
    "upViewport",
    "downViewport",
    "seekViewport",
    "current.viewport",
    "current.vpTree",
    "grob",
    "gTree",
    "gList",
    "grid.draw",
    "pointsGrob",
    "grid.points",
    "linesGrob",
    "grid.lines",
    "segmentsGrob",
    "grid.segments",
    "rectGrob",
    "grid.rect",
    "circleGrob",
    "grid.circle",
    "polygonGrob",
    "grid.polygon",
    "textGrob",
    "grid.text",
    "rasterGrob",
    "grid.raster",
    "xaxisGrob",
    "grid.xaxis",
    "yaxisGrob",
    "grid.yaxis",
];

/// All `grDevices::`, `graphics::`, and `grid::` builtin names dispatched by [`Vm::eval_graphics_builtin`].
pub const GRAPHICS_BUILTIN_NAMES: &[&str] = &[
    // grDevices::
    "colors",
    "colours",
    "rgb",
    "gray",
    "grey",
    "hsv",
    "hcl",
    "hcl.colors",
    "palette.colors",
    "palette",
    "col2rgb",
    "adjustcolor",
    "as.raster",
    "is.raster",
    "svg",
    "pdf",
    "png",
    "wasmCanvasDevice",
    "dev.cur",
    "dev.list",
    "dev.next",
    "dev.prev",
    "dev.set",
    "dev.off",
    "graphics.off",
    "dev.size",
    "dev.control",
    "recordPlot",
    "replayPlot",
    // graphics::
    "plot",
    "plot.new",
    "plot.window",
    "par",
    "plot.default",
    "plot.formula",
    "plot.lm",
    "points",
    "lines",
    "segments",
    "arrows",
    "abline",
    "rect",
    "polygon",
    "polypath",
    "text",
    "mtext",
    "title",
    "axis",
    "Axis",
    "box",
    "grid",
    "legend",
    "rasterImage",
    "strwidth",
    "strheight",
    "hist",
    "boxplot",
    "boxplot.default",
    "boxplot.formula",
    "barplot",
    "pie",
    "dotchart",
    "stripchart",
    "image",
    "contour",
    "filled.contour",
    "pairs",
    "matplot",
    "matlines",
    "matpoints",
    "curve",
    "qqnorm",
    "qqline",
    "qqplot",
    "layout",
    "layout.show",
    "split.screen",
    "screen",
    "erase.screen",
    "close.screen",
    // grid::
    "unit",
    "unit.c",
    "convertX",
    "convertY",
    "convertWidth",
    "convertHeight",
    "gpar",
    "get.gpar",
    "grid.layout",
    "viewport",
    "grid.newpage",
    "pushViewport",
    "popViewport",
    "upViewport",
    "downViewport",
    "seekViewport",
    "current.viewport",
    "current.vpTree",
    "grob",
    "gTree",
    "gList",
    "grid.draw",
    "pointsGrob",
    "grid.points",
    "linesGrob",
    "grid.lines",
    "segmentsGrob",
    "grid.segments",
    "rectGrob",
    "grid.rect",
    "circleGrob",
    "grid.circle",
    "polygonGrob",
    "grid.polygon",
    "textGrob",
    "grid.text",
    "rasterGrob",
    "grid.raster",
    "xaxisGrob",
    "grid.xaxis",
    "yaxisGrob",
    "grid.yaxis",
];

/// Returns `true` when `name` is handled by [`Vm::eval_graphics_builtin`].
///
/// # Arguments
/// * `name` - Builtin function name.
///
/// # Returns
/// `true` if `name` is in [`GRAPHICS_BUILTIN_NAMES`].
#[inline]
#[must_use]
pub fn is_graphics_builtin_name(name: &str) -> bool {
    GRAPHICS_BUILTIN_NAMES.contains(&name)
}

// =============================================================================
// 1. Argument Parsing, `plotmath` AST Lowering, & Pretty Tick Generation
// =============================================================================

/// Filters out `RVal::Null` and `RVal::MissingArg` without allocating per-call-site closures.
///
/// # Arguments
/// * `val` - Borrowed argument [`RVal`].
///
/// # Returns
/// `None` for `Null` or `MissingArg`, otherwise `Some(val)`.
#[inline]
const fn non_null_arg_ref(val: &RVal) -> Option<&RVal> {
    if matches!(val, RVal::Null | RVal::MissingArg) {
        None
    } else {
        Some(val)
    }
}

/// Coerces an already-validated [`RVal`] into `Vec<RDouble>`.
///
/// # Arguments
/// * `val` - Vector-coercible R value.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Vector of [`RDouble`] elements.
#[inline]
fn as_r_dbl_vec(val: &RVal, warns: &mut Vec<&'static str>) -> Vec<RDouble> {
    to_dbl_vec(val, warns).unwrap_or_default()
}

/// Coerces an already-validated [`RVal`] into `Vec<f64>`.
///
/// # Arguments
/// * `val` - Vector-coercible R value.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Vector of `f64` elements.
#[inline]
fn as_f64_vec(val: &RVal, warns: &mut Vec<&'static str>) -> Vec<f64> {
    as_r_dbl_vec(val, warns)
        .into_iter()
        .map(RDouble::to_f64)
        .collect()
}

/// Coerces an already-validated [`RVal`] into `Vec<RInteger>`.
///
/// # Arguments
/// * `val` - Vector-coercible R value.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Vector of [`RInteger`] elements.
#[inline]
fn as_r_int_vec(val: &RVal, warns: &mut Vec<&'static str>) -> Vec<RInteger> {
    to_int_vec(val, warns).unwrap_or_default()
}

/// Coerces an already-validated [`RVal`] into `Vec<Option<String>>`.
///
/// # Arguments
/// * `val` - Vector-coercible R value.
///
/// # Returns
/// Vector of optional strings.
#[inline]
fn as_chr_vec(val: &RVal) -> Vec<Option<String>> {
    to_chr_vec(val).unwrap_or_default()
}

/// Extracts an optional `Vec<f64>` clamped below at `min_val` (e.g. `cex`, `lwd`).
///
/// # Arguments
/// * `arg_opt` - Optional R vector argument.
/// * `default` - Default scalar when omitted or `NULL`.
/// * `min_val` - Lower bound applied to each element.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Clamped `f64` vector.
fn opt_clamped_f64_vec(
    arg_opt: Option<&RVal>,
    default: f64,
    min_val: f64,
    warns: &mut Vec<&'static str>,
) -> Vec<f64> {
    arg_opt.and_then(non_null_arg_ref).map_or_else(
        || vec![default],
        |v| {
            as_r_dbl_vec(v, warns)
                .into_iter()
                .map(|d| d.to_f64().max(min_val))
                .collect()
        },
    )
}

/// Resolves an already-validated optional color argument or returns `vec![default]`.
///
/// # Arguments
/// * `val_opt` - Optional color specification.
/// * `palette` - Active session palette.
/// * `default` - Fallback [`ColorRgba8`].
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Resolved [`ColorRgba8`] vector.
#[inline]
fn colors_or_default(
    val_opt: Option<&RVal>,
    palette: &[ColorRgba8],
    default: ColorRgba8,
    warns: &mut Vec<&'static str>,
) -> Vec<ColorRgba8> {
    let fallback = vec![default];
    parse_colors_rval(val_opt, palette, default, warns).unwrap_or(fallback)
}

/// Resolves an already-validated optional `lty` argument or returns `vec![default]`.
///
/// # Arguments
/// * `val_opt` - Optional line-type specification.
/// * `default` - Fallback [`LineType`].
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Resolved [`LineType`] vector.
#[inline]
fn ltys_or_default(
    val_opt: Option<&RVal>,
    default: LineType,
    warns: &mut Vec<&'static str>,
) -> Vec<LineType> {
    let fallback = vec![default];
    parse_ltys_rval(val_opt, default, warns).unwrap_or(fallback)
}

/// Resolves an already-validated optional `[lo, hi]` range argument or returns `fallback`.
///
/// # Arguments
/// * `val_opt` - Optional 2-element numeric vector.
/// * `fallback` - Default `[lo, hi]` bounds.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Finite `[lo, hi]` pair.
#[inline]
fn opt_range2(
    val_opt: Option<&RVal>,
    fallback: [f64; 2],
    warns: &mut Vec<&'static str>,
) -> [f64; 2] {
    val_opt.and_then(non_null_arg_ref).map_or(fallback, |v| {
        parse_finite_range2(v, "lim", warns).unwrap_or(fallback)
    })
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
fn unit_cycle(slice: &[UnitExpr], idx: usize) -> UnitExpr {
    slice
        .get(idx.checked_rem(slice.len()).unwrap_or(0))
        .cloned()
        .unwrap_or(UnitExpr::scalar(0.5, CoordUnit::Npc))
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
fn grob_units(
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

/// Snapshots the active [`GridViewportEntry`] on `dev`.
///
/// # Arguments
/// * `dev` - Active [`rook_rt::GraphicsDeviceState`].
///
/// # Returns
/// Current [`GridViewportEntry`].
fn current_grid_entry(dev: &rook_rt::GraphicsDeviceState) -> GridViewportEntry {
    let idx = dev.grid_nav_idx.min(dev.grid_stack.len().saturating_sub(1));
    let root_fb = GridViewportEntry {
        name: "ROOT".to_owned(),
        transform: dev.current_grid_transform(),
        clip: false,
        remembered_children: Vec::new(),
    };
    dev.grid_stack.get(idx).cloned().unwrap_or(root_fb)
}

/// Pre-validates non-vector argument types and tagged `col`/`bg`/`fg`/`border`/`fill`/`lty`/`xlim`/`ylim`
/// arguments across all graphics builtins so downstream helpers remain infallible.
///
/// # Arguments
/// * `name` - Graphics builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `palette` - Active session color palette.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `Ok(())` when all common argument invariants hold.
///
/// # Errors
/// Propagates non-vector coercion, invalid color, invalid `lty`, or non-finite `xlim`/`ylim` errors.
fn validate_graphics_call_args(
    name: &str,
    args: &[(Option<String>, RVal)],
    palette: &[ColorRgba8],
    warns: &mut Vec<&'static str>,
) -> RookResult<()> {
    if name == "is.raster" {
        return Ok(());
    }
    for (idx, (tag_opt, val)) in args.iter().enumerate() {
        let tag_str = tag_opt.as_deref().unwrap_or("");
        let allow_obj = (idx == 0 && matches!(name, "plot" | "Axis" | "boxplot"))
            || (name == "curve" && (idx == 0 || tag_str == "expr"))
            || (matches!(name, "plot.formula" | "boxplot.formula")
                && (idx == 1 || tag_str == "data"));
        if !allow_obj
            && matches!(
                val,
                RVal::Closure(_)
                    | RVal::Builtin(_)
                    | RVal::Env(_)
                    | RVal::S4(_)
                    | RVal::ExternalPtr(_)
                    | RVal::WeakRef(_)
            )
        {
            return Err(rt_err(format!(
                "cannot coerce type '{}' to vector in {name}()",
                val.typeof_str()
            )));
        }
        if non_null_arg_ref(val).is_some() {
            if matches!(
                tag_str,
                "col"
                    | "bg"
                    | "fg"
                    | "border"
                    | "fill"
                    | "col.axis"
                    | "col.lab"
                    | "col.main"
                    | "col.sub"
                    | "col.ticks"
                    | "text.col"
            ) {
                let _ = parse_colors_rval(Some(val), palette, ColorRgba8::BLACK, warns)?;
            } else if tag_str == "lty" {
                let _ = parse_ltys_rval(Some(val), LineType::Solid, warns)?;
            } else if matches!(tag_str, "xlim" | "ylim") {
                let _ = parse_finite_range2(val, tag_str, warns)?;
            }
        }
    }
    Ok(())
}

/// Extracts a strict scalar boolean from `arg_opt`, raising an error on `NA` or empty logicals.
///
/// # Arguments
/// * `arg_opt` - Optional R argument value.
/// * `default` - Fallback boolean when omitted.
/// * `name` - Formal parameter label for error messages.
///
/// # Returns
/// Coerced boolean flag.
///
/// # Errors
/// Returns [`RookError::Runtime`] when coerced logical is `NA`, empty, or non-coercible.
fn opt_bool_strict(arg_opt: Option<&RVal>, default: bool, name: &str) -> RookResult<bool> {
    let Some(v) = arg_opt.and_then(non_null_arg_ref) else {
        return Ok(default);
    };
    match to_lgl_vec(v).unwrap_or_default().first().copied() {
        Some(RLogical::True) => Ok(true),
        Some(RLogical::False) => Ok(false),
        Some(RLogical::Na) | None => Err(rt_err(format!("invalid '{name}' argument"))),
    }
}

/// Extracts an optional scalar boolean from `arg_opt`, returning `default` when absent/`NULL`/`NA`.
///
/// # Arguments
/// * `arg_opt` - Optional R argument value.
/// * `default` - Fallback boolean when omitted or `NA`.
/// * `_name` - Formal parameter label.
///
/// # Returns
/// Coerced boolean flag.
fn opt_bool(arg_opt: Option<&RVal>, default: bool, _name: &str) -> bool {
    let Some(v) = arg_opt.and_then(non_null_arg_ref) else {
        return default;
    };
    match to_lgl_vec(v).ok().and_then(|lv| lv.first().copied()) {
        Some(RLogical::True) => true,
        Some(RLogical::False) => false,
        Some(RLogical::Na) | None => default,
    }
}

/// Extracts a scalar `f64` from `arg_opt`, returning `default` when absent/`NULL`/`MissingArg`
/// and `f64::NAN` when non-numeric.
///
/// # Arguments
/// * `arg_opt` - Optional R argument value.
/// * `default` - Fallback `f64` when omitted or empty.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Coerced `f64` scalar.
fn opt_f64(arg_opt: Option<&RVal>, default: f64, warns: &mut Vec<&'static str>) -> f64 {
    let Some(v) = arg_opt.and_then(non_null_arg_ref) else {
        return default;
    };
    to_dbl_vec(v, warns).map_or(f64::NAN, |dv| {
        dv.first().copied().map_or(default, RDouble::to_f64)
    })
}

/// Extracts a scalar `String` from `arg_opt`, returning `default` when absent/`NULL`/`MissingArg`/`NA`.
///
/// # Arguments
/// * `arg_opt` - Optional R argument value.
/// * `default` - Fallback string when omitted or `NA`.
///
/// # Returns
/// Coerced `String`.
fn opt_str(arg_opt: Option<&RVal>, default: &str) -> String {
    let Some(v) = arg_opt.and_then(non_null_arg_ref) else {
        return default.to_owned();
    };
    to_chr_vec(v)
        .ok()
        .and_then(|cv| cv.first().cloned().flatten())
        .unwrap_or_else(|| default.to_owned())
}

/// Resolves an [`RVal`] (character vector, numeric palette indices, or `NA`/`NULL`) into `Vec<ColorRgba8>`.
///
/// # Arguments
/// * `val_opt` - Optional color specification argument.
/// * `palette` - Active session palette.
/// * `default` - Fallback color when omitted or empty.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Vector of resolved [`ColorRgba8`] values.
///
/// # Errors
/// Propagates invalid color name or hex specification errors.
fn parse_colors_rval(
    val_opt: Option<&RVal>,
    palette: &[ColorRgba8],
    default: ColorRgba8,
    warns: &mut Vec<&'static str>,
) -> RookResult<Vec<ColorRgba8>> {
    let Some(v) = val_opt.and_then(non_null_arg_ref) else {
        return Ok(vec![default]);
    };
    if v.typeof_str() == "logical" {
        let lgls = to_lgl_vec(v).unwrap_or_default();
        return Ok(lgls
            .into_iter()
            .map(|l| match l {
                RLogical::Na | RLogical::False => ColorRgba8::TRANSPARENT,
                RLogical::True => ColorRgba8::from_palette_index(1, palette),
            })
            .collect());
    }
    if v.typeof_str() == "character" {
        let chrs = to_chr_vec(v).unwrap_or_default();
        if chrs.is_empty() {
            return Ok(vec![default]);
        }
        let mut out = Vec::with_capacity(chrs.len());
        for s_opt in chrs {
            match s_opt {
                Some(s) => out.push(ColorRgba8::parse_color_spec(&s, palette)?),
                None => out.push(ColorRgba8::TRANSPARENT),
            }
        }
        return Ok(out);
    }
    let ints = as_r_int_vec(v, warns);
    if ints.is_empty() {
        return Ok(vec![default]);
    }
    Ok(ints
        .into_iter()
        .map(|ri| {
            ri.to_finite_i32().map_or(ColorRgba8::TRANSPARENT, |idx| {
                ColorRgba8::from_palette_index(idx, palette)
            })
        })
        .collect())
}

/// Resolves an [`RVal`] into a vector of [`LineType`]s.
///
/// # Arguments
/// * `val_opt` - Optional `lty` argument.
/// * `default` - Fallback [`LineType`].
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Vector of [`LineType`] values.
///
/// # Errors
/// Propagates unrecognized `lty` string errors.
fn parse_ltys_rval(
    val_opt: Option<&RVal>,
    default: LineType,
    warns: &mut Vec<&'static str>,
) -> RookResult<Vec<LineType>> {
    let Some(v) = val_opt.and_then(non_null_arg_ref) else {
        return Ok(vec![default]);
    };
    if v.typeof_str() == "character" {
        let chrs = to_chr_vec(v).unwrap_or_default();
        if chrs.is_empty() {
            return Ok(vec![default]);
        }
        let mut out = Vec::with_capacity(chrs.len());
        for s_opt in chrs {
            match s_opt {
                Some(s) => out.push(LineType::from_name(&s)?),
                None => out.push(LineType::Blank),
            }
        }
        return Ok(out);
    }
    let ints = as_r_int_vec(v, warns);
    if ints.is_empty() {
        return Ok(vec![default]);
    }
    Ok(ints
        .into_iter()
        .map(|ri| {
            ri.to_finite_i32()
                .map_or(LineType::Blank, LineType::from_code)
        })
        .collect())
}

/// Resolves an [`RVal`] into `pch` symbol codes (`0..=25` or ASCII char code `32..=126`).
///
/// # Arguments
/// * `val_opt` - Optional `pch` argument.
/// * `default` - Fallback `pch` integer code.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Vector of integer `pch` codes.
fn parse_pchs_rval(
    val_opt: Option<&RVal>,
    default: i32,
    warns: &mut Vec<&'static str>,
) -> Vec<i32> {
    let Some(v) = val_opt.and_then(non_null_arg_ref) else {
        return vec![default];
    };
    if v.typeof_str() == "character" {
        let chrs = to_chr_vec(v).unwrap_or_default();
        return chrs
            .into_iter()
            .map(|opt| {
                opt.and_then(|s| s.chars().next())
                    .and_then(|c| i32::try_from(u32::from(c)).ok())
                    .unwrap_or(default)
            })
            .collect();
    }
    let ints = to_int_vec(v, warns).unwrap_or_default();
    if ints.is_empty() {
        return vec![default];
    }
    ints.into_iter()
        .map(|ri| ri.to_finite_i32().unwrap_or(-1))
        .collect()
}

/// Text or `plotmath` annotation label extracted from an [`RVal`].
#[derive(Debug, Clone)]
enum PlotLabel {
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

/// Extracts optional [`PlotLabel`] vector from an [`RVal`] (`expression(...)`, `call`, or coerced character vector).
///
/// # Arguments
/// * `val_opt` - Optional label argument (`character`, `expression`, or `call`).
///
/// # Returns
/// Vector of [`PlotLabel`] entries.
fn parse_labels_rval(val_opt: Option<&RVal>) -> Vec<PlotLabel> {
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
        RVal::Call(lc) => {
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
                    if lc.args.len() == 1 {
                        MathExpr::Row(vec![MathExpr::Plain(head.to_owned()), arg_at(0)])
                    } else {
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
                        MathExpr::Row(vec![arg_at(0), op_node, arg_at(1)])
                    }
                }
                other => {
                    let head_node = lookup_plotmath_symbol(other).map_or_else(
                        || MathExpr::Plain(other.to_owned()),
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
            }
        }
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

/// Extracts raw text when `bold(...)` / `italic(...)` / `plain(...)` wraps a leaf.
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
/// * `col` - Text color.
/// * `font_size_pt` - Font size in points.
/// * `face` - Font face.
/// * `family` - Font family name.
/// * `hadj` - Horizontal justification in `[0, 1]`.
/// * `vadj` - Vertical justification in `[0, 1]`.
/// * `rot_deg` - Counter-clockwise rotation angle in degrees.
///
/// # Returns
/// [`ScenePrimitive`] text or math node.
#[allow(clippy::too_many_arguments)]
fn build_label_primitive(
    x: f64,
    y: f64,
    label: &PlotLabel,
    col: ColorRgba8,
    font_size_pt: f64,
    face: FontFace,
    family: &str,
    hadj: f64,
    vadj: f64,
    rot_deg: f64,
) -> ScenePrimitive {
    match label {
        PlotLabel::Text(s) => ScenePrimitive::TextSpan {
            x,
            y,
            text: s.clone(),
            col,
            font_size_pt,
            font_face: face,
            family: family.to_owned(),
            hadj,
            vadj,
            rot_deg,
        },
        PlotLabel::Math(expr) => ScenePrimitive::MathText {
            x,
            y,
            expr: expr.clone(),
            col,
            font_size_pt,
            hadj,
            vadj,
            rot_deg,
        },
    }
}

/// Computes Wilkinson/Heckbert nice axis tick locations (`pretty(lo..hi, n = 5)`).
///
/// # Arguments
/// * `lo` - Axis lower bound.
/// * `hi` - Axis upper bound.
/// * `target_n` - Desired approximate tick count.
///
/// # Returns
/// Sorted nice tick coordinates inside `[min(lo, hi), max(lo, hi)]`.
fn compute_pretty_ticks(lo: f64, hi: f64, target_n: usize) -> Vec<f64> {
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
fn format_tick_num(val: f64) -> String {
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

/// Extracts `(x_vec, y_vec)` per R's `xy.coords(x, y)`.
///
/// # Arguments
/// * `x_val` - Primary `x` vector, 2-column matrix, or `list(x, y)`.
/// * `y_opt` - Optional `y` coordinate vector.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `(x_coords, y_coords)` pair of `f64` vectors.
fn extract_xy_coords(
    x_val: &RVal,
    y_opt: Option<&RVal>,
    warns: &mut Vec<&'static str>,
) -> (Vec<f64>, Vec<f64>) {
    if let Some(yv) = y_opt.and_then(non_null_arg_ref) {
        return (as_f64_vec(x_val, warns), as_f64_vec(yv, warns));
    }
    if let RVal::List(lb) = x_val
        && lb.elems.len() >= 2
    {
        let e0 = lb.elems.first().unwrap_or(&RVal::Null);
        let e1 = lb.elems.get(1).unwrap_or(&RVal::Null);
        return (as_f64_vec(e0, warns), as_f64_vec(e1, warns));
    }
    if let Some(dims) = x_val.attrs().and_then(|a| a.dim.as_ref())
        && dims.len() == 2
        && slice_get(dims, 1, 0) >= 2
    {
        let nr = slice_get(dims, 0, 0);
        let raw = as_f64_vec(x_val, warns);
        let xs = raw.iter().take(nr).copied().collect();
        let ys = raw.iter().skip(nr).take(nr).copied().collect();
        return (xs, ys);
    }
    let ys = as_f64_vec(x_val, warns);
    let xs: Vec<f64> = (1..=ys.len()).map(usize_to_pt_f64).collect();
    (xs, ys)
}

/// Emits a `pch` plotting symbol (`0..=25` or ASCII `>= 32`) onto `prims`.
///
/// # Arguments
/// * `prims` - Destination primitive buffer.
/// * `cx` - Symbol center X in points.
/// * `cy` - Symbol center Y in points.
/// * `pch` - R `pch` symbol code.
/// * `radius_pt` - Symbol half-size in points.
/// * `col` - Stroke / foreground color.
/// * `bg` - Interior fill color for `pch = 21..=25`.
/// * `lwd` - Stroke width in points.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn emit_pch_symbol(
    prims: &mut Vec<ScenePrimitive>,
    cx: f64,
    cy: f64,
    pch: i32,
    radius_pt: f64,
    col: ColorRgba8,
    bg: ColorRgba8,
    lwd: f64,
) {
    if ![cx, cy].into_iter().all(f64::is_finite) || pch < 0 {
        return;
    }
    let r = radius_pt.max(0.8);
    if (32..=126).contains(&pch) {
        let ch = char::from(u8::try_from(pch).unwrap_or(b'*'));
        prims.push(ScenePrimitive::TextSpan {
            x: cx,
            y: cy,
            text: ch.to_string(),
            col,
            font_size_pt: r * 2.6,
            font_face: FontFace::Plain,
            family: String::new(),
            hadj: 0.5,
            vadj: 0.5,
            rot_deg: 0.0,
        });
        return;
    }
    match pch {
        0 | 15 | 22 => {
            let (fill, stroke) = match pch {
                0 => (None, Some(col)),
                15 => (Some(col), None),
                _ => (Some(bg), Some(col)),
            };
            prims.push(ScenePrimitive::Rect {
                x: cx - r,
                y: cy - r,
                width: 2.0 * r,
                height: 2.0 * r,
                fill,
                stroke,
                lwd,
                lty: LineType::Solid,
            });
        }
        2 | 17 | 24 => {
            let (fill, stroke) = match pch {
                2 => (None, Some(col)),
                17 => (Some(col), None),
                _ => (Some(bg), Some(col)),
            };
            let h = 1.15 * r;
            prims.push(ScenePrimitive::Polygon {
                rings: vec![vec![
                    (cx, cy - h),
                    (cx + h, cy + 0.85 * h),
                    (cx - h, cy + 0.85 * h),
                ]],
                fill,
                stroke,
                lwd,
                lty: LineType::Solid,
                even_odd: false,
            });
        }
        6 | 25 => {
            let fill = if pch == 25 { Some(bg) } else { None };
            let h = 1.15 * r;
            prims.push(ScenePrimitive::Polygon {
                rings: vec![vec![
                    (cx, cy + h),
                    (cx + h, cy - 0.85 * h),
                    (cx - h, cy - 0.85 * h),
                ]],
                fill,
                stroke: Some(col),
                lwd,
                lty: LineType::Solid,
                even_odd: false,
            });
        }
        5 | 18 | 23 => {
            let (fill, stroke) = match pch {
                5 => (None, Some(col)),
                18 => (Some(col), None),
                _ => (Some(bg), Some(col)),
            };
            let d = 1.25 * r;
            prims.push(ScenePrimitive::Polygon {
                rings: vec![vec![(cx, cy - d), (cx + d, cy), (cx, cy + d), (cx - d, cy)]],
                fill,
                stroke,
                lwd,
                lty: LineType::Solid,
                even_odd: false,
            });
        }
        3 => {
            let d = 1.2 * r;
            prims.push(ScenePrimitive::Polyline {
                points: vec![(cx - d, cy), (cx + d, cy)],
                stroke: col,
                lwd,
                lty: LineType::Solid,
                lend: LineEnd::Round,
                ljoin: LineJoin::Round,
            });
            prims.push(ScenePrimitive::Polyline {
                points: vec![(cx, cy - d), (cx, cy + d)],
                stroke: col,
                lwd,
                lty: LineType::Solid,
                lend: LineEnd::Round,
                ljoin: LineJoin::Round,
            });
        }
        4 => {
            let d = 0.95 * r;
            prims.push(ScenePrimitive::Polyline {
                points: vec![(cx - d, cy - d), (cx + d, cy + d)],
                stroke: col,
                lwd,
                lty: LineType::Solid,
                lend: LineEnd::Round,
                ljoin: LineJoin::Round,
            });
            prims.push(ScenePrimitive::Polyline {
                points: vec![(cx - d, cy + d), (cx + d, cy - d)],
                stroke: col,
                lwd,
                lty: LineType::Solid,
                lend: LineEnd::Round,
                ljoin: LineJoin::Round,
            });
        }
        8 => {
            emit_pch_symbol(prims, cx, cy, 3, r, col, bg, lwd);
            emit_pch_symbol(prims, cx, cy, 4, r, col, bg, lwd);
        }
        16 | 19 | 20 | 21 => {
            let rad = if pch == 20 { 0.66 * r } else { r };
            let (fill, stroke) = if pch == 21 {
                (Some(bg), Some(col))
            } else {
                (Some(col), None)
            };
            prims.push(ScenePrimitive::Circle {
                cx,
                cy,
                r: rad,
                fill,
                stroke,
                lwd,
                lty: LineType::Solid,
            });
        }
        _ => {
            // Default `pch = 1` open circle (plus `7, 9..14` cross-hair variants)
            prims.push(ScenePrimitive::Circle {
                cx,
                cy,
                r,
                fill: None,
                stroke: Some(col),
                lwd,
                lty: LineType::Solid,
            });
        }
    }
}

// =============================================================================
// 2. `Vm` Graphics Builtin Dispatcher (`grDevices::`, `graphics::`, `grid::`)
// =============================================================================

impl Vm {
    /// Looks up a named argument `tag` inside `args` without positional fallback.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` argument slice.
    /// * `tag` - Exact formal parameter name.
    ///
    /// # Returns
    /// `Some(&RVal)` when an argument is tagged with `tag`, otherwise `None`.
    #[inline]
    fn arg_by_tag<'a>(args: &'a [(Option<String>, RVal)], tag: &str) -> Option<&'a RVal> {
        args.iter()
            .find(|(t, _)| t.as_deref() == Some(tag))
            .map(|(_, v)| v)
    }

    /// Ensures at least one graphics device is open (auto-opening default `"Rplots.pdf"` per R `plot.new()` / `grid.newpage()`).
    fn ensure_open_graphics_device(&mut self) {
        if self.graphics_mgr.active_id.is_none() {
            let _ = self.graphics_mgr.open_device(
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
    fn begin_auto_base_plot(&mut self) {
        self.ensure_open_graphics_device();
        let active = self.graphics_mgr.active_id;
        for (&id, dev) in &mut self.graphics_mgr.devices {
            if Some(id) == active {
                dev.begin_base_plot_frame();
            }
        }
    }

    /// Appends `prims` onto an already-validated open device page without redundant error branches.
    ///
    /// # Arguments
    /// * `prims` - Scene primitives to record on the active page.
    fn record_prims_on_open_page(&mut self, prims: Vec<ScenePrimitive>) {
        let active = self.graphics_mgr.active_id;
        for (&id, dev) in &mut self.graphics_mgr.devices {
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
    /// * `prim` - Scene primitive to record.
    #[inline]
    fn push_prim_open(&mut self, prim: ScenePrimitive) {
        self.record_prims_on_open_page(vec![prim]);
    }

    /// Snapshots [`GraphicalParams`] from the active device (or defaults when no device is open).
    ///
    /// # Returns
    /// Cloned [`GraphicalParams`].
    fn active_par_snapshot(&self) -> GraphicalParams {
        let mut out = GraphicalParams::with_defaults(12.0, ColorRgba8::TRANSPARENT);
        let active = self.graphics_mgr.active_id;
        for (&id, dev) in &self.graphics_mgr.devices {
            if Some(id) == active {
                out = dev.par.clone();
            }
        }
        out
    }

    /// Snapshots the active `grid` [`ViewportTransform`] after ensuring an open device (and page when `ensure_page` is `true`).
    ///
    /// # Arguments
    /// * `ensure_page` - When `true`, starts a fresh page if `current_page` is `None`.
    ///
    /// # Returns
    /// Active [`ViewportTransform`].
    fn active_grid_transform_ensured(&mut self, ensure_page: bool) -> ViewportTransform {
        self.ensure_open_graphics_device();
        let active = self.graphics_mgr.active_id;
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
        for (&id, dev) in &mut self.graphics_mgr.devices {
            if Some(id) == active {
                if ensure_page && dev.current_page.is_none() {
                    dev.start_fresh_page();
                }
                out = dev.current_grid_transform();
            }
        }
        out
    }

    /// Configures a linear `[xlim, ylim]` plot window on an already-opened auto-plot and returns its [`ViewportTransform`].
    ///
    /// # Arguments
    /// * `xlim` - Finite X range.
    /// * `ylim` - Finite Y range.
    /// * `asp_opt` - Optional aspect ratio.
    /// * `full_clip` - Whether to clip to full device page.
    ///
    /// # Returns
    /// Configured [`ViewportTransform`].
    fn setup_auto_linear_window_and_vp(
        &mut self,
        xlim: [f64; 2],
        ylim: [f64; 2],
        asp_opt: Option<f64>,
        full_clip: bool,
    ) -> ViewportTransform {
        let _ = self.apply_plot_window(xlim, ylim, "", asp_opt);
        self.prepare_base_viewport_and_clip("plot", full_clip)
            .unwrap_or(ViewportTransform {
                left_pt: 0.0,
                top_pt: 0.0,
                width_pt: 504.0,
                height_pt: 504.0,
                xscale: xlim,
                yscale: ylim,
                xlog: false,
                ylog: false,
                font_size_pt: 12.0,
                line_height_pt: 14.4,
            })
    }

    /// Writes finalized SVG / PDF / PNG files into `self.io_host.vfs` (or appends `RKCV` packets for `wasmCanvasDevice`)
    /// when a device closes via `dev.off()` or `graphics.off()`.
    ///
    /// # Arguments
    /// * `closed` - Finalized [`ClosedDeviceOutput`] from [`rook_rt::GraphicsDeviceManager`].
    ///
    /// # Returns
    /// `Ok(())` on write completion.
    ///
    /// # Errors
    /// Propagates virtual/OS filesystem write errors.
    fn flush_closed_device(&mut self, closed: ClosedDeviceOutput) -> RookResult<()> {
        let expand_page_path = |pattern: &str, page_num: usize| -> String {
            if pattern.contains("%03d") {
                pattern.replace("%03d", &format!("{page_num:03}"))
            } else if pattern.contains("%d") {
                pattern.replace("%d", &page_num.to_string())
            } else {
                pattern.to_owned()
            }
        };

        let mut files_to_write: Vec<(String, Vec<u8>)> = Vec::new();
        match closed.backend {
            DeviceBackendSpec::Svg { filename } => {
                for (idx, page) in closed.pages.iter().enumerate() {
                    let path_str = expand_page_path(&filename, idx.saturating_add(1));
                    files_to_write.push((path_str, render_scene_svg(page).into_bytes()));
                }
            }
            DeviceBackendSpec::Pdf {
                filename,
                onefile,
                title,
                colormodel,
                compress,
                ..
            } => {
                if onefile {
                    files_to_write.push((
                        filename,
                        render_pages_pdf(&closed.pages, &title, colormodel, compress),
                    ));
                } else {
                    for (idx, page) in closed.pages.iter().enumerate() {
                        let path_str = expand_page_path(&filename, idx.saturating_add(1));
                        files_to_write.push((
                            path_str,
                            render_pages_pdf(
                                core::slice::from_ref(page),
                                &title,
                                colormodel,
                                compress,
                            ),
                        ));
                    }
                }
            }
            DeviceBackendSpec::Png {
                filename,
                width_px,
                height_px,
                ..
            } => {
                for (idx, page) in closed.pages.iter().enumerate() {
                    let path_str = expand_page_path(&filename, idx.saturating_add(1));
                    files_to_write.push((path_str, render_scene_png(page, width_px, height_px)));
                }
            }
            DeviceBackendSpec::WasmCanvas => {
                for page in &closed.pages {
                    self.graphics_mgr
                        .wasm_canvas_packets
                        .push(encode_scene_canvas_binary(page));
                }
            }
        }
        for (path_str, payload) in files_to_write {
            self.io_host.vfs.write_file(&path_str, &payload, false)?;
        }
        Ok(())
    }

    /// Formats a `(GraphicsDeviceId, &'static str)` pair as R's named 1-element integer vector (`c(pdf = 2L)`).
    ///
    /// # Arguments
    /// * `id` - Graphics device identifier.
    /// * `dev_name` - Backend device label.
    ///
    /// # Returns
    /// Named 1-element integer [`RVal`].
    fn format_dev_id_rval(id: rook_rt::GraphicsDeviceId, dev_name: &str) -> RVal {
        let ri = RInteger::from_finite_i32(i32::try_from(id.raw()).unwrap_or(1))
            .unwrap_or(RInteger::ONE);
        RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Integer(vec![ri]),
            RAttrs {
                names: Some(vec![Some(dev_name.to_owned())]),
                ..RAttrs::default()
            },
        )))
    }

    /// Drains all binary `RKCV\x01` frames produced by `wasmCanvasDevice` (including any live open `WasmCanvas` page!).
    ///
    /// # Returns
    /// Concatenated or per-frame binary packets (`empty` when no canvas frames exist).
    pub fn take_wasm_canvas_stream(&mut self) -> Vec<u8> {
        // Also snapshot any active in-progress WasmCanvas page without closing the device
        let active = self.graphics_mgr.active_id;
        for (&id, dev) in &self.graphics_mgr.devices {
            if Some(id) == active
                && matches!(dev.backend, DeviceBackendSpec::WasmCanvas)
                && let Some(ref page) = dev.current_page
            {
                self.graphics_mgr
                    .wasm_canvas_packets
                    .push(encode_scene_canvas_binary(page));
            }
        }
        if self.graphics_mgr.wasm_canvas_packets.is_empty() {
            return Vec::new();
        }
        let packets = core::mem::take(&mut self.graphics_mgr.wasm_canvas_packets);
        packets.into_iter().last().unwrap_or_default()
    }

    /// Dispatches all `grDevices::`, `graphics::`, and `grid::` builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Caller lexical environment ID.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates `E1501` `NoActiveGraphicsDevice`, `E1502` `GraphicsViewportInvalid`, I/O, or argument errors.
    #[allow(clippy::too_many_lines)]
    pub fn eval_graphics_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let mut warns = Vec::new();
        validate_graphics_call_args(name, args, &self.graphics_mgr.palette, &mut warns)?;
        let res: FlowResult = match name {
            "colors" | "colours" => opt_bool_strict(
                Self::arg_by_tag_or_pos(args, "distinct", 0),
                false,
                "distinct",
            )
            .map(|distinct| {
                let cols: Vec<Option<String>> = r_named_colors(distinct)
                    .into_iter()
                    .map(|(nm, _)| Some(nm))
                    .collect();
                EvalOutput::vis(RVal::chr_vec(cols))
            })
            .map_err(EvalFlow::from),
            "rgb" => self
                .eval_grdevices_rgb(args, &mut warns)
                .map_err(EvalFlow::from),
            "gray" | "grey" => self
                .eval_grdevices_gray(args, &mut warns)
                .map_err(EvalFlow::from),
            "hsv" => self
                .eval_grdevices_hsv(args, &mut warns)
                .map_err(EvalFlow::from),
            "hcl" => self
                .eval_grdevices_hcl(args, &mut warns)
                .map_err(EvalFlow::from),
            "hcl.colors" => {
                let n_val = Self::arg_by_tag_or_pos(args, "n", 0).unwrap_or(&RVal::Null);
                let n_opt = as_r_int_vec(n_val, &mut warns)
                    .first()
                    .copied()
                    .and_then(RInteger::to_finite_i32)
                    .and_then(|v| usize::try_from(v).ok());
                n_opt.map_or_else(
                    || Err(rt_err("'n' must be a non-negative integer in hcl.colors()").into()),
                    |n_i| {
                        let pal = opt_str(Self::arg_by_tag_or_pos(args, "palette", 1), "Viridis");
                        let alpha = Self::arg_by_tag_or_pos(args, "alpha", 2)
                            .and_then(non_null_arg_ref)
                            .map(|av| opt_f64(Some(av), 1.0, &mut warns));
                        let rev = opt_bool(Self::arg_by_tag_or_pos(args, "rev", 3), false, "rev");
                        generate_hcl_colors(n_i, &pal, alpha, rev)
                            .map(|cols| {
                                EvalOutput::vis(RVal::chr_vec(
                                    cols.into_iter().map(|c| Some(c.to_hex_string())).collect(),
                                ))
                            })
                            .map_err(EvalFlow::from)
                    },
                )
            }
            "palette.colors" => {
                let n_res: RookResult<Option<usize>> = Self::arg_by_tag_or_pos(args, "n", 0)
                    .and_then(non_null_arg_ref)
                    .map_or(Ok(None), |nv| {
                        as_r_int_vec(nv, &mut warns)
                            .first()
                            .copied()
                            .and_then(RInteger::to_finite_i32)
                            .and_then(|v| usize::try_from(v).ok())
                            .map(Some)
                            .ok_or_else(|| rt_err("'n' must be non-negative in palette.colors()"))
                    });
                let pal = opt_str(Self::arg_by_tag_or_pos(args, "palette", 1), "Okabe-Ito");
                let alpha = Self::arg_by_tag_or_pos(args, "alpha", 2)
                    .and_then(non_null_arg_ref)
                    .map(|av| opt_f64(Some(av), 1.0, &mut warns));
                let recycle = opt_bool(
                    Self::arg_by_tag_or_pos(args, "recycle", 3),
                    false,
                    "recycle",
                );
                n_res
                    .and_then(|n_opt| generate_palette_colors(n_opt, &pal, alpha, recycle))
                    .map(|cols| {
                        EvalOutput::vis(RVal::chr_vec(
                            cols.into_iter().map(|c| Some(c.to_hex_string())).collect(),
                        ))
                    })
                    .map_err(EvalFlow::from)
            }
            "palette" => {
                let prev: Vec<Option<String>> = self
                    .graphics_mgr
                    .palette
                    .iter()
                    .map(|c| Some(c.to_hex_string()))
                    .collect();
                if let Some(val) =
                    Self::arg_by_tag_or_pos(args, "value", 0).and_then(non_null_arg_ref)
                {
                    let chrs = as_chr_vec(val);
                    if chrs.len() == 1
                        && let Some(Some(s)) = chrs.first()
                        && let Ok(named_pal) = generate_palette_colors(None, s, None, false)
                    {
                        self.graphics_mgr.palette = named_pal;
                        Ok(EvalOutput::invis(RVal::chr_vec(prev)))
                    } else {
                        parse_colors_rval(
                            Some(val),
                            &self.graphics_mgr.palette,
                            ColorRgba8::BLACK,
                            &mut warns,
                        )
                        .map(|parsed| {
                            self.graphics_mgr.palette = parsed;
                            EvalOutput::invis(RVal::chr_vec(prev))
                        })
                        .map_err(EvalFlow::from)
                    }
                } else {
                    Ok(EvalOutput::vis(RVal::chr_vec(prev)))
                }
            }
            "col2rgb" => {
                let col_val = Self::arg_by_tag_or_pos(args, "col", 0).unwrap_or(&RVal::Null);
                let alpha = opt_bool(Self::arg_by_tag_or_pos(args, "alpha", 1), false, "alpha");
                parse_colors_rval(
                    Some(col_val),
                    &self.graphics_mgr.palette,
                    ColorRgba8::TRANSPARENT,
                    &mut warns,
                )
                .map(|cols| {
                    let nr = if alpha { 4_usize } else { 3_usize };
                    let nc = cols.len();
                    let mut data = Vec::with_capacity(nr.saturating_mul(nc));
                    for c in &cols {
                        data.push(RInteger::from_raw_abi(i32::from(c.r)));
                        data.push(RInteger::from_raw_abi(i32::from(c.g)));
                        data.push(RInteger::from_raw_abi(i32::from(c.b)));
                        if alpha {
                            data.push(RInteger::from_raw_abi(i32::from(c.a)));
                        }
                    }
                    let mut rnames = vec![
                        Some("red".to_owned()),
                        Some("green".to_owned()),
                        Some("blue".to_owned()),
                    ];
                    if alpha {
                        rnames.push(Some("alpha".to_owned()));
                    }
                    EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
                        AtomicStorage::Integer(data),
                        RAttrs {
                            dim: Some(vec![nr, nc]),
                            dimnames: Some(vec![Some(rnames), None]),
                            ..RAttrs::default()
                        },
                    ))))
                })
                .map_err(EvalFlow::from)
            }
            "adjustcolor" => self
                .eval_grdevices_adjustcolor(args, &mut warns)
                .map_err(EvalFlow::from),
            "as.raster" => self
                .eval_grdevices_as_raster(args, &mut warns)
                .map_err(EvalFlow::from),
            "is.raster" => {
                let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                let ok = x
                    .attrs()
                    .and_then(|a| a.class.as_ref())
                    .is_some_and(|cl| cl.iter().any(|c| c == "raster"));
                Ok(EvalOutput::vis(RVal::scalar_bool(ok)))
            }
            "svg" | "pdf" | "png" | "wasmCanvasDevice" => self
                .eval_open_device_builtin(name, args, &mut warns)
                .map_err(EvalFlow::from),
            "dev.cur" => {
                let (id, nm) = self.graphics_mgr.dev_cur();
                Ok(EvalOutput::vis(Self::format_dev_id_rval(id, nm)))
            }
            "dev.list" => {
                let list = self.graphics_mgr.dev_list();
                if list.is_empty() {
                    Ok(EvalOutput::vis(RVal::Null))
                } else {
                    let ints: Vec<RInteger> = list
                        .iter()
                        .map(|(id, _)| RInteger::from_raw_abi(i32::try_from(id.raw()).unwrap_or(2)))
                        .collect();
                    let names: Vec<Option<String>> = list
                        .into_iter()
                        .map(|(_, nm)| Some(nm.to_owned()))
                        .collect();
                    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
                        AtomicStorage::Integer(ints),
                        RAttrs {
                            names: Some(names),
                            ..RAttrs::default()
                        },
                    )))))
                }
            }
            "dev.next" | "dev.prev" => {
                let which_opt = Self::arg_by_tag_or_pos(args, "which", 0)
                    .and_then(non_null_arg_ref)
                    .and_then(|wv| {
                        as_r_int_vec(wv, &mut warns)
                            .first()
                            .copied()
                            .and_then(RInteger::to_finite_i32)
                            .and_then(|i| u32::try_from(i).ok())
                    });
                let (id, nm) = if name == "dev.next" {
                    self.graphics_mgr.dev_next(which_opt)
                } else {
                    self.graphics_mgr.dev_prev(which_opt)
                };
                Ok(EvalOutput::vis(Self::format_dev_id_rval(id, nm)))
            }
            "dev.set" => {
                let which_u32 =
                    match Self::arg_by_tag_or_pos(args, "which", 0).and_then(non_null_arg_ref) {
                        Some(wv) => as_r_int_vec(wv, &mut warns)
                            .first()
                            .copied()
                            .and_then(RInteger::to_finite_i32)
                            .and_then(|i| u32::try_from(i).ok())
                            .unwrap_or(0),
                        None => self.graphics_mgr.dev_next(None).0.raw(),
                    };
                let (id, nm) = self.graphics_mgr.dev_set(which_u32);
                Ok(EvalOutput::vis(Self::format_dev_id_rval(id, nm)))
            }
            "dev.off" => {
                let which_opt = Self::arg_by_tag_or_pos(args, "which", 0)
                    .and_then(non_null_arg_ref)
                    .and_then(|wv| {
                        as_r_int_vec(wv, &mut warns)
                            .first()
                            .copied()
                            .and_then(RInteger::to_finite_i32)
                            .and_then(|i| u32::try_from(i).ok())
                    });
                self.graphics_mgr
                    .dev_off(which_opt)
                    .and_then(|(closed, (next_id, next_nm))| {
                        self.flush_closed_device(closed)
                            .map(|()| EvalOutput::vis(Self::format_dev_id_rval(next_id, next_nm)))
                    })
                    .map_err(EvalFlow::from)
            }
            "graphics.off" => {
                let all_closed = self.graphics_mgr.graphics_off();
                all_closed
                    .into_iter()
                    .try_for_each(|c| self.flush_closed_device(c))
                    .map(|()| EvalOutput::invis(RVal::Null))
                    .map_err(EvalFlow::from)
            }
            "dev.size" => {
                let units = opt_str(Self::arg_by_tag_or_pos(args, "units", 0), "in");
                let (w_pt, h_pt) = self.graphics_mgr.dev_size_pt();
                let res_dpi = self
                    .graphics_mgr
                    .active_id
                    .and_then(|id| self.graphics_mgr.devices.get(&id))
                    .map_or(PT_PER_INCH, |d| match d.backend {
                        DeviceBackendSpec::Png { res_dpi, .. } => res_dpi,
                        DeviceBackendSpec::Svg { .. }
                        | DeviceBackendSpec::Pdf { .. }
                        | DeviceBackendSpec::WasmCanvas => PT_PER_INCH,
                    });
                match units.trim().to_ascii_lowercase().as_str() {
                    "in" | "inches" => Ok(EvalOutput::vis(RVal::dbl_vec(vec![
                        RDouble::from_f64(w_pt / PT_PER_INCH),
                        RDouble::from_f64(h_pt / PT_PER_INCH),
                    ]))),
                    "cm" => Ok(EvalOutput::vis(RVal::dbl_vec(vec![
                        RDouble::from_f64((w_pt / PT_PER_INCH) * CM_PER_INCH),
                        RDouble::from_f64((h_pt / PT_PER_INCH) * CM_PER_INCH),
                    ]))),
                    "px" => Ok(EvalOutput::vis(RVal::dbl_vec(vec![
                        RDouble::from_f64((w_pt / PT_PER_INCH) * res_dpi),
                        RDouble::from_f64((h_pt / PT_PER_INCH) * res_dpi),
                    ]))),
                    other => {
                        Err(rt_err(format!("invalid 'units' ('{other}') in dev.size()")).into())
                    }
                }
            }
            "dev.control" => {
                let dl = opt_str(Self::arg_by_tag_or_pos(args, "displaylist", 0), "enable");
                let enable_res = match dl.trim().to_ascii_lowercase().as_str() {
                    "enable" => Ok(true),
                    "inhibit" => Ok(false),
                    other => Err(rt_err(format!("invalid 'displaylist' argument '{other}'"))),
                };
                enable_res
                    .and_then(|en| self.graphics_mgr.dev_control(en))
                    .map(|()| EvalOutput::invis(RVal::Null))
                    .map_err(EvalFlow::from)
            }
            "recordPlot" => self
                .graphics_mgr
                .record_plot()
                .map(|snap| {
                    let slot_idx = self.recorded_plots.len();
                    self.recorded_plots.push(snap);
                    let ri = RInteger::from_finite_i32(i32::try_from(slot_idx).unwrap_or(0))
                        .unwrap_or(RInteger::ZERO);
                    let mut custom = BTreeMap::new();
                    custom.insert("recorded_plot_id".to_owned(), RVal::scalar_int(ri));
                    EvalOutput::vis(RVal::List(Rc::new(ListBox {
                        elems: vec![RVal::scalar_int(ri)],
                        is_pairlist: false,
                        is_expr_vec: false,
                        attrs: RAttrs {
                            class: Some(vec!["recordedplot".to_owned()]),
                            custom,
                            ..RAttrs::default()
                        },
                    })))
                })
                .map_err(EvalFlow::from),
            "replayPlot" => {
                let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                let snap_opt = x
                    .attrs()
                    .and_then(|a| a.custom.get("recorded_plot_id"))
                    .and_then(|id_val| {
                        as_r_int_vec(id_val, &mut warns)
                            .first()
                            .copied()
                            .and_then(RInteger::to_finite_i32)
                            .and_then(|i| usize::try_from(i).ok())
                    })
                    .and_then(|idx| self.recorded_plots.get(idx).cloned());
                match snap_opt {
                    Some(snap) => self
                        .graphics_mgr
                        .replay_plot(&snap)
                        .map(|()| EvalOutput::invis(RVal::Null))
                        .map_err(EvalFlow::from),
                    None => Err(rt_err("argument is not a valid \"recordedplot\"").into()),
                }
            }
            "plot.new" => {
                self.begin_auto_base_plot();
                Ok(EvalOutput::invis(RVal::Null))
            }
            "plot" => self.eval_base_plot_generic(args, env_id),
            "plot.window" => self
                .eval_base_plot_window(args, &mut warns)
                .map_err(EvalFlow::from),
            "par" => self.eval_base_par(args, &mut warns).map_err(EvalFlow::from),
            "plot.default" => self
                .eval_base_plot_default(args, &mut warns)
                .map_err(EvalFlow::from),
            "plot.formula" => self.eval_base_plot_formula(args, env_id, &mut warns),
            "plot.lm" => self
                .eval_base_plot_lm(args, &mut warns)
                .map_err(EvalFlow::from),
            "points" | "lines" => self
                .eval_base_points_or_lines(name == "lines", args, &mut warns)
                .map_err(EvalFlow::from),
            "segments" | "arrows" => self
                .eval_base_segments_or_arrows(name == "arrows", args, &mut warns)
                .map_err(EvalFlow::from),
            "abline" => self
                .eval_base_abline(args, &mut warns)
                .map_err(EvalFlow::from),
            "rect" => self
                .eval_base_rect(args, &mut warns)
                .map_err(EvalFlow::from),
            "polygon" | "polypath" => self
                .eval_base_polygon(name == "polypath", args, &mut warns)
                .map_err(EvalFlow::from),
            "text" => self
                .eval_base_text(args, &mut warns)
                .map_err(EvalFlow::from),
            "mtext" => self
                .eval_base_mtext(args, &mut warns)
                .map_err(EvalFlow::from),
            "title" => self
                .eval_base_title(args, &mut warns)
                .map_err(EvalFlow::from),
            "axis" => self
                .eval_base_axis(args, &mut warns)
                .map_err(EvalFlow::from),
            "Axis" => self.eval_base_axis_generic(args, env_id, &mut warns),
            "box" => self.eval_base_box(args, &mut warns).map_err(EvalFlow::from),
            "grid" => self
                .eval_base_grid_lines(args, &mut warns)
                .map_err(EvalFlow::from),
            "legend" => self
                .eval_base_legend(args, &mut warns)
                .map_err(EvalFlow::from),
            "rasterImage" => self
                .eval_base_raster_image(args, &mut warns)
                .map_err(EvalFlow::from),
            "strwidth" | "strheight" => self
                .eval_base_str_measure(name == "strwidth", args, &mut warns)
                .map_err(EvalFlow::from),
            "hist" => self
                .eval_base_hist(args, &mut warns)
                .map_err(EvalFlow::from),
            "boxplot" => self.eval_base_boxplot_generic(args, env_id, &mut warns),
            "boxplot.default" => Ok(self.eval_base_boxplot(args, &mut warns)),
            "boxplot.formula" => self.eval_base_boxplot_formula(args, env_id, &mut warns),
            "barplot" => self
                .eval_base_barplot(args, &mut warns)
                .map_err(EvalFlow::from),
            "pie" => self.eval_base_pie(args, &mut warns).map_err(EvalFlow::from),
            "dotchart" => self
                .eval_base_dotchart(args, &mut warns)
                .map_err(EvalFlow::from),
            "stripchart" => Ok(self.eval_base_stripchart(args, &mut warns)),
            "image" => self
                .eval_base_image(args, &mut warns)
                .map_err(EvalFlow::from),
            "contour" => self
                .eval_base_contour(args, &mut warns)
                .map_err(EvalFlow::from),
            "filled.contour" => self
                .eval_base_filled_contour(args, &mut warns)
                .map_err(EvalFlow::from),
            "pairs" => self
                .eval_base_pairs(args, &mut warns)
                .map_err(EvalFlow::from),
            "matplot" | "matlines" | "matpoints" => self
                .eval_base_matplot(name, args, &mut warns)
                .map_err(EvalFlow::from),
            "curve" => self.eval_base_curve_evaluated(args, env_id, &mut warns),
            "qqnorm" => self
                .eval_base_qqnorm(args, &mut warns)
                .map_err(EvalFlow::from),
            "qqline" => self
                .eval_base_qqline(args, &mut warns)
                .map_err(EvalFlow::from),
            "qqplot" => self
                .eval_base_qqplot(args, &mut warns)
                .map_err(EvalFlow::from),
            "layout" => self
                .eval_base_layout(args, &mut warns)
                .map_err(EvalFlow::from),
            "layout.show" => Ok(self.eval_base_layout_show(args, &mut warns)),
            "split.screen" | "screen" | "erase.screen" | "close.screen" => self
                .eval_base_split_screen(name, args, &mut warns)
                .map_err(EvalFlow::from),
            _ => self
                .eval_grid_builtin(name, args, &mut warns)
                .map_err(EvalFlow::from),
        };
        let out = res?;
        self.flush_warnings(warns, env_id)?;
        Ok(out)
    }
}

// =============================================================================
// 3. `grDevices::` Color Constructors, `as.raster`, & Device Openers
// =============================================================================

impl Vm {
    /// Evaluates `grDevices::rgb(red, green = NULL, blue = NULL, alpha, names = NULL, maxColorValue = 1)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Character vector of `#RRGGBB` / `#RRGGBBAA` hex color strings.
    ///
    /// # Errors
    /// Propagates invalid intensity or `maxColorValue` errors.
    fn eval_grdevices_rgb(
        &self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let _ = self;
        let max_v = opt_f64(
            Self::arg_by_tag_or_pos(args, "maxColorValue", 5),
            1.0,
            warns,
        );
        let red_arg = Self::arg_by_tag_or_pos(args, "red", 0).unwrap_or(&RVal::Null);
        let green_opt = Self::arg_by_tag_or_pos(args, "green", 1).and_then(non_null_arg_ref);
        let blue_opt = Self::arg_by_tag_or_pos(args, "blue", 2).and_then(non_null_arg_ref);
        let alpha_opt = Self::arg_by_tag_or_pos(args, "alpha", 3).and_then(non_null_arg_ref);

        let (reds, greens, blues, alphas_opt): (Vec<f64>, Vec<f64>, Vec<f64>, Option<Vec<f64>>) =
            if green_opt.is_none()
                && blue_opt.is_none()
                && let Some(dims) = red_arg.attrs().and_then(|a| a.dim.as_ref())
                && dims.len() == 2
                && slice_get(dims, 1, 0) >= 3
            {
                let nr = slice_get(dims, 0, 0);
                let nc = slice_get(dims, 1, 0);
                let flat: Vec<f64> = as_r_dbl_vec(red_arg, warns)
                    .into_iter()
                    .map(RDouble::to_f64)
                    .collect();
                let r_col: Vec<f64> = flat.iter().take(nr).copied().collect();
                let g_col: Vec<f64> = flat.iter().skip(nr).take(nr).copied().collect();
                let b_col: Vec<f64> = flat
                    .iter()
                    .skip(nr.saturating_mul(2))
                    .take(nr)
                    .copied()
                    .collect();
                let a_col = alpha_opt.map_or_else(
                    || {
                        (nc >= 4).then(|| {
                            flat.iter()
                                .skip(nr.saturating_mul(3))
                                .take(nr)
                                .copied()
                                .collect()
                        })
                    },
                    |av| {
                        Some(
                            as_r_dbl_vec(av, warns)
                                .into_iter()
                                .map(RDouble::to_f64)
                                .collect(),
                        )
                    },
                );
                (r_col, g_col, b_col, a_col)
            } else {
                let r_col: Vec<f64> = as_r_dbl_vec(red_arg, warns)
                    .into_iter()
                    .map(RDouble::to_f64)
                    .collect();
                let g_col: Vec<f64> = as_r_dbl_vec(green_opt.unwrap_or(&RVal::Null), warns)
                    .into_iter()
                    .map(RDouble::to_f64)
                    .collect();
                let b_col: Vec<f64> = as_r_dbl_vec(blue_opt.unwrap_or(&RVal::Null), warns)
                    .into_iter()
                    .map(RDouble::to_f64)
                    .collect();
                let a_col = alpha_opt.map(|av| {
                    as_r_dbl_vec(av, warns)
                        .into_iter()
                        .map(RDouble::to_f64)
                        .collect()
                });
                (r_col, g_col, b_col, a_col)
            };

        if reds.is_empty()
            || greens.is_empty()
            || blues.is_empty()
            || alphas_opt.as_ref().is_some_and(Vec::is_empty)
        {
            return Ok(EvalOutput::vis(RVal::chr_vec(Vec::new())));
        }
        let n = reds
            .len()
            .max(greens.len())
            .max(blues.len())
            .max(alphas_opt.as_ref().map_or(0, Vec::len));
        let mut hexes = Vec::with_capacity(n);
        for i in 0..n {
            let rv = slice_cycle(&reds, i, 0.0);
            let gv = slice_cycle(&greens, i, 0.0);
            let bv = slice_cycle(&blues, i, 0.0);
            let av = alphas_opt
                .as_ref()
                .map(|av_vec| slice_cycle(av_vec, i, max_v));
            let c = ColorRgba8::from_rgb_scaled(rv, gv, bv, av, max_v)?;
            hexes.push(Some(c.to_hex_string()));
        }
        let mut attrs = RAttrs::default();
        if let Some(nv) = Self::arg_by_tag_or_pos(args, "names", 4).and_then(non_null_arg_ref) {
            let nm = as_chr_vec(nv);
            if nm.len() == hexes.len() {
                attrs.names = Some(nm);
            } else {
                return Err(rt_err("'names' length must match result length in rgb()"));
            }
        }
        Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Character(hexes),
            attrs,
        )))))
    }

    /// Evaluates `grDevices::gray(level, alpha = NULL)` / `grey(level, alpha = NULL)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Character vector of grayscale hex color strings.
    ///
    /// # Errors
    /// Propagates out-of-range `[0, 1]` level or alpha errors.
    fn eval_grdevices_gray(
        &self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let _ = self;
        let lvls = as_f64_vec(
            Self::arg_by_tag_or_pos(args, "level", 0).unwrap_or(&RVal::Null),
            warns,
        );
        let alphas_opt = Self::arg_by_tag_or_pos(args, "alpha", 1)
            .and_then(non_null_arg_ref)
            .map(|av| {
                as_r_dbl_vec(av, warns)
                    .into_iter()
                    .map(RDouble::to_f64)
                    .collect::<Vec<_>>()
            });
        if lvls.is_empty() || alphas_opt.as_ref().is_some_and(Vec::is_empty) {
            return Ok(EvalOutput::vis(RVal::chr_vec(Vec::new())));
        }
        let n = lvls.len().max(alphas_opt.as_ref().map_or(0, Vec::len));
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let lv = slice_cycle(&lvls, i, 0.0);
            let av = alphas_opt.as_ref().map(|a| slice_cycle(a, i, 1.0));
            let c = ColorRgba8::from_gray_unit(lv, av)?;
            out.push(Some(c.to_hex_string()));
        }
        Ok(EvalOutput::vis(RVal::chr_vec(out)))
    }

    /// Evaluates `grDevices::hsv(h = 1, s = 1, v = 1, alpha)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Character vector of `#RRGGBB` / `#RRGGBBAA` hex color strings.
    ///
    /// # Errors
    /// Propagates out-of-range `[0, 1]` HSV errors.
    fn eval_grdevices_hsv(
        &self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let _ = self;
        let parse_chan = |tag: &str, pos: usize, w: &mut Vec<&'static str>| -> Vec<f64> {
            Self::arg_by_tag_or_pos(args, tag, pos)
                .and_then(non_null_arg_ref)
                .map_or_else(|| vec![1.0], |v| as_f64_vec(v, w))
        };
        let hs = parse_chan("h", 0, warns);
        let ss = parse_chan("s", 1, warns);
        let vs = parse_chan("v", 2, warns);
        let alphas_opt = Self::arg_by_tag_or_pos(args, "alpha", 3)
            .and_then(non_null_arg_ref)
            .map(|av| {
                as_r_dbl_vec(av, warns)
                    .into_iter()
                    .map(RDouble::to_f64)
                    .collect::<Vec<_>>()
            });
        if hs.is_empty()
            || ss.is_empty()
            || vs.is_empty()
            || alphas_opt.as_ref().is_some_and(Vec::is_empty)
        {
            return Ok(EvalOutput::vis(RVal::chr_vec(Vec::new())));
        }
        let n = hs
            .len()
            .max(ss.len())
            .max(vs.len())
            .max(alphas_opt.as_ref().map_or(0, Vec::len));
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let c = ColorRgba8::from_hsv(
                slice_cycle(&hs, i, 1.0),
                slice_cycle(&ss, i, 1.0),
                slice_cycle(&vs, i, 1.0),
                alphas_opt.as_ref().map(|a| slice_cycle(a, i, 1.0)),
            )?;
            out.push(Some(c.to_hex_string()));
        }
        Ok(EvalOutput::vis(RVal::chr_vec(out)))
    }

    /// Evaluates `grDevices::hcl(h = 0, c = 35, l = 85, alpha, fixup = TRUE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Character vector of `#RRGGBB` / `#RRGGBBAA` (or `NA_character_` when `!fixup` and out-of-gamut).
    ///
    /// # Errors
    /// Propagates non-finite or invalid alpha errors.
    fn eval_grdevices_hcl(
        &self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let _ = self;
        let parse_def = |tag: &str, pos: usize, def: f64, w: &mut Vec<&'static str>| -> Vec<f64> {
            Self::arg_by_tag_or_pos(args, tag, pos)
                .and_then(non_null_arg_ref)
                .map_or_else(|| vec![def], |v| as_f64_vec(v, w))
        };
        let hs = parse_def("h", 0, 0.0, warns);
        let cs = parse_def("c", 1, 35.0, warns);
        let ls = parse_def("l", 2, 85.0, warns);
        let alphas_opt = Self::arg_by_tag_or_pos(args, "alpha", 3)
            .and_then(non_null_arg_ref)
            .map(|av| {
                as_r_dbl_vec(av, warns)
                    .into_iter()
                    .map(RDouble::to_f64)
                    .collect::<Vec<_>>()
            });
        let fixup = opt_bool(Self::arg_by_tag_or_pos(args, "fixup", 4), true, "fixup");
        if hs.is_empty()
            || cs.is_empty()
            || ls.is_empty()
            || alphas_opt.as_ref().is_some_and(Vec::is_empty)
        {
            return Ok(EvalOutput::vis(RVal::chr_vec(Vec::new())));
        }
        let n = hs
            .len()
            .max(cs.len())
            .max(ls.len())
            .max(alphas_opt.as_ref().map_or(0, Vec::len));
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let col_opt = ColorRgba8::from_hcl(
                slice_cycle(&hs, i, 0.0),
                slice_cycle(&cs, i, 35.0),
                slice_cycle(&ls, i, 85.0),
                alphas_opt.as_ref().map(|a| slice_cycle(a, i, 1.0)),
                fixup,
            )?;
            out.push(col_opt.map(ColorRgba8::to_hex_string));
        }
        Ok(EvalOutput::vis(RVal::chr_vec(out)))
    }

    /// Evaluates `grDevices::adjustcolor(col, alpha.f = 1, red.f = 1, green.f = 1, blue.f = 1, offset = c(0, 0, 0, 0), transform = ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Character vector of adjusted `#RRGGBB` / `#RRGGBBAA` hex color strings.
    ///
    /// # Errors
    /// Propagates color parsing or invalid `transform` matrix shape errors.
    fn eval_grdevices_adjustcolor(
        &self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let col_arg = Self::arg_by_tag_or_pos(args, "col", 0).unwrap_or(&RVal::Null);
        let cols = parse_colors_rval(
            Some(col_arg),
            &self.graphics_mgr.palette,
            ColorRgba8::TRANSPARENT,
            warns,
        )?;
        let alpha_f = opt_f64(Self::arg_by_tag_or_pos(args, "alpha.f", 1), 1.0, warns);
        let red_f = opt_f64(Self::arg_by_tag_or_pos(args, "red.f", 2), 1.0, warns);
        let green_f = opt_f64(Self::arg_by_tag_or_pos(args, "green.f", 3), 1.0, warns);
        let blue_f = opt_f64(Self::arg_by_tag_or_pos(args, "blue.f", 4), 1.0, warns);
        let mut offset = [0.0_f64; 4];
        if let Some(ov) = Self::arg_by_tag_or_pos(args, "offset", 5).and_then(non_null_arg_ref) {
            let ov_vec: Vec<f64> = as_r_dbl_vec(ov, warns)
                .into_iter()
                .map(RDouble::to_f64)
                .collect();
            for (idx, dst) in offset.iter_mut().enumerate() {
                *dst = slice_cycle(&ov_vec, idx, 0.0);
            }
        }
        let (factors, transform) = if let Some(tv) =
            Self::arg_by_tag_or_pos(args, "transform", 6).and_then(non_null_arg_ref)
        {
            let tv_vec: Vec<f64> = as_r_dbl_vec(tv, warns)
                .into_iter()
                .map(RDouble::to_f64)
                .collect();
            if tv_vec.len() != 16 {
                return Err(rt_err(
                    "'transform' must be a 4x4 numeric matrix in adjustcolor()",
                ));
            }
            let mut mat = [[0.0_f64; 4]; 4];
            for (col_i, col_arr) in mat.iter_mut().enumerate() {
                for (row_i, cell) in col_arr.iter_mut().enumerate() {
                    *cell = slice_get(&tv_vec, col_i.saturating_mul(4).saturating_add(row_i), 0.0);
                }
            }
            ([1.0, 1.0, 1.0, 1.0], mat)
        } else {
            (
                [red_f, green_f, blue_f, alpha_f],
                [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                    [0.0, 0.0, 0.0, 1.0],
                ],
            )
        };
        let out: Vec<Option<String>> = cols
            .into_iter()
            .map(|c| Some(c.adjust(factors, offset, transform).to_hex_string()))
            .collect();
        Ok(EvalOutput::vis(RVal::chr_vec(out)))
    }

    /// Evaluates `grDevices::as.raster(x, max = 1)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// S3 `"raster"` row-major character matrix of `#RRGGBB` / `#RRGGBBAA` colors.
    ///
    /// # Errors
    /// Propagates invalid color or channel range errors.
    fn eval_grdevices_as_raster(
        &self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        if x.attrs()
            .and_then(|a| a.class.as_ref())
            .is_some_and(|cl| cl.iter().any(|c| c == "raster"))
        {
            return Ok(EvalOutput::vis(x.clone()));
        }
        let max_v = opt_f64(Self::arg_by_tag_or_pos(args, "max", 1), 1.0, warns);
        let fb_dims = vec![1, rval_len(x)];
        let dims = x.attrs().and_then(|a| a.dim.clone()).unwrap_or(fb_dims);
        let nr = slice_get(&dims, 0, 1).max(1);
        let nc = slice_get(&dims, 1, 1).max(1);
        let n_planes = if dims.len() >= 3 {
            slice_get(&dims, 2, 1)
        } else {
            1
        };

        let mut row_major_hex = Vec::with_capacity(nr.saturating_mul(nc));
        if x.typeof_str() == "character" {
            let cols = parse_colors_rval(
                Some(x),
                &self.graphics_mgr.palette,
                ColorRgba8::TRANSPARENT,
                warns,
            )?;
            // R matrices are column-major `(r + c * nr)`, whereas `"raster"` stores row-major `(r * nc + c)`!
            for r in 0..nr {
                for c in 0..nc {
                    let col = slice_get(
                        &cols,
                        r.saturating_add(c.saturating_mul(nr)),
                        ColorRgba8::TRANSPARENT,
                    );
                    row_major_hex.push(Some(col.to_hex_string()));
                }
            }
        } else {
            let vals: Vec<f64> = as_r_dbl_vec(x, warns)
                .into_iter()
                .map(RDouble::to_f64)
                .collect();
            let plane_stride = nr.saturating_mul(nc);
            for r in 0..nr {
                for c in 0..nc {
                    let idx = r.saturating_add(c.saturating_mul(nr));
                    let rgba = if n_planes >= 3 {
                        let rv = slice_get(&vals, idx, 0.0);
                        let gv = slice_get(&vals, idx.saturating_add(plane_stride), 0.0);
                        let bv = slice_get(
                            &vals,
                            idx.saturating_add(plane_stride.saturating_mul(2)),
                            0.0,
                        );
                        let av = if n_planes >= 4 {
                            Some(slice_get(
                                &vals,
                                idx.saturating_add(plane_stride.saturating_mul(3)),
                                max_v,
                            ))
                        } else {
                            None
                        };
                        ColorRgba8::from_rgb_scaled(rv, gv, bv, av, max_v)?
                    } else {
                        let lv = slice_get(&vals, idx, 0.0) / max_v.max(1e-12);
                        ColorRgba8::from_gray_unit(lv, None)?
                    };
                    row_major_hex.push(Some(rgba.to_hex_string()));
                }
            }
        }

        Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Character(row_major_hex),
            RAttrs {
                dim: Some(vec![nr, nc]),
                class: Some(vec!["raster".to_owned()]),
                ..RAttrs::default()
            },
        )))))
    }

    /// Opens `svg(...)`, `pdf(...)`, `png(...)`, or `wasmCanvasDevice(...)`.
    ///
    /// # Arguments
    /// * `name` - Device opener name.
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates invalid dimension (`E1502`), `paper`, `units`, `colormodel`, or color parsing errors.
    #[allow(clippy::too_many_lines)]
    fn eval_open_device_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        match name {
            "svg" => {
                let filename = opt_str(Self::arg_by_tag_or_pos(args, "filename", 0), "Rplots.svg");
                let w_in = opt_f64(Self::arg_by_tag_or_pos(args, "width", 1), 7.0, warns);
                let h_in = opt_f64(Self::arg_by_tag_or_pos(args, "height", 2), 7.0, warns);
                let ps = opt_f64(Self::arg_by_tag_or_pos(args, "pointsize", 3), 12.0, warns);
                let bg_spec = opt_str(Self::arg_by_tag_or_pos(args, "bg", 4), "white");
                let bg = ColorRgba8::parse_color_spec(&bg_spec, &self.graphics_mgr.palette)?;
                let _ = self.graphics_mgr.open_device(
                    DeviceBackendSpec::Svg { filename },
                    w_in * PT_PER_INCH,
                    h_in * PT_PER_INCH,
                    ps,
                    bg,
                )?;
            }
            "pdf" => {
                let filename = opt_str(Self::arg_by_tag_or_pos(args, "file", 0), "Rplots.pdf");
                let mut w_in = opt_f64(Self::arg_by_tag_or_pos(args, "width", 1), 7.0, warns);
                let mut h_in = opt_f64(Self::arg_by_tag_or_pos(args, "height", 2), 7.0, warns);
                let onefile =
                    opt_bool(Self::arg_by_tag_or_pos(args, "onefile", 3), true, "onefile");
                let title = opt_str(
                    Self::arg_by_tag_or_pos(args, "title", 5),
                    "R Graphics Output",
                );
                let paper = opt_str(Self::arg_by_tag_or_pos(args, "paper", 6), "special");
                match paper.trim().to_ascii_lowercase().as_str() {
                    "special" | "default" => {}
                    "a4" => {
                        w_in = 8.27;
                        h_in = 11.69;
                    }
                    "a4r" => {
                        w_in = 11.69;
                        h_in = 8.27;
                    }
                    "letter" => {
                        w_in = 8.5;
                        h_in = 11.0;
                    }
                    "legal" => {
                        w_in = 8.5;
                        h_in = 14.0;
                    }
                    other => {
                        return Err(rt_err(format!(
                            "invalid 'paper' argument '{other}' in pdf()"
                        )));
                    }
                }
                let bg_spec = opt_str(Self::arg_by_tag_or_pos(args, "bg", 8), "transparent");
                let bg = ColorRgba8::parse_color_spec(&bg_spec, &self.graphics_mgr.palette)?;
                let cm_str = opt_str(Self::arg_by_tag_or_pos(args, "colormodel", 11), "srgb");
                let colormodel = PdfColorModel::from_name(&cm_str)?;
                let ps = opt_f64(Self::arg_by_tag_or_pos(args, "pointsize", 10), 12.0, warns);
                let compress = opt_bool(
                    Self::arg_by_tag_or_pos(args, "compress", 13),
                    true,
                    "compress",
                );
                let _ = self.graphics_mgr.open_device(
                    DeviceBackendSpec::Pdf {
                        filename,
                        onefile,
                        title,
                        paper,
                        colormodel,
                        compress,
                    },
                    w_in * PT_PER_INCH,
                    h_in * PT_PER_INCH,
                    ps,
                    bg,
                )?;
            }
            "png" => {
                let filename = opt_str(
                    Self::arg_by_tag_or_pos(args, "filename", 0),
                    "Rplot%03d.png",
                );
                let w_raw = opt_f64(Self::arg_by_tag_or_pos(args, "width", 1), 480.0, warns);
                let h_raw = opt_f64(Self::arg_by_tag_or_pos(args, "height", 2), 480.0, warns);
                let units = opt_str(Self::arg_by_tag_or_pos(args, "units", 3), "px");
                let ps = opt_f64(Self::arg_by_tag_or_pos(args, "pointsize", 4), 12.0, warns);
                let bg_spec = opt_str(Self::arg_by_tag_or_pos(args, "bg", 5), "white");
                let bg = ColorRgba8::parse_color_spec(&bg_spec, &self.graphics_mgr.palette)?;
                let res_raw = opt_f64(Self::arg_by_tag_or_pos(args, "res", 6), 72.0, warns);
                let res_dpi = if res_raw.is_finite() && res_raw > 0.0 {
                    res_raw
                } else {
                    72.0
                };
                let (w_in, h_in) = match units.trim().to_ascii_lowercase().as_str() {
                    "px" => (w_raw / res_dpi, h_raw / res_dpi),
                    "in" | "inches" => (w_raw, h_raw),
                    "cm" => (w_raw / CM_PER_INCH, h_raw / CM_PER_INCH),
                    "mm" => (w_raw / MM_PER_INCH, h_raw / MM_PER_INCH),
                    other => {
                        return Err(rt_err(format!("invalid 'units' ('{other}') in png()")));
                    }
                };
                let to_px = |inches: f64| -> RookResult<u32> {
                    let px_f = (inches * res_dpi).round();
                    if !px_f.is_finite() || px_f < 1.0 || px_f > 32768.0 {
                        return Err(RookError::GraphicsViewportInvalid {
                            detail: format!("invalid PNG pixel dimension ({px_f})"),
                        });
                    }
                    Ok((1_u32..=32768_u32)
                        .find(|&u| f64::from(u) >= px_f)
                        .unwrap_or(32768))
                };
                let width_px = to_px(w_in)?;
                let height_px = to_px(h_in)?;
                let _ = self.graphics_mgr.open_device(
                    DeviceBackendSpec::Png {
                        filename,
                        width_px,
                        height_px,
                        res_dpi,
                    },
                    w_in * PT_PER_INCH,
                    h_in * PT_PER_INCH,
                    ps,
                    bg,
                );
            }
            _ => {
                let w_in = opt_f64(Self::arg_by_tag_or_pos(args, "width", 0), 7.0, warns);
                let h_in = opt_f64(Self::arg_by_tag_or_pos(args, "height", 1), 7.0, warns);
                let ps = opt_f64(Self::arg_by_tag_or_pos(args, "pointsize", 2), 12.0, warns);
                let bg_spec = opt_str(Self::arg_by_tag_or_pos(args, "bg", 3), "white");
                let bg = ColorRgba8::parse_color_spec(&bg_spec, &self.graphics_mgr.palette)?;
                let _ = self.graphics_mgr.open_device(
                    DeviceBackendSpec::WasmCanvas,
                    w_in * PT_PER_INCH,
                    h_in * PT_PER_INCH,
                    ps,
                    bg,
                )?;
            }
        }
        Ok(EvalOutput::invis(RVal::Null))
    }
}

// =============================================================================
// 4. Base `graphics::` Core Primitives (`plot.window`, `par`, `plot.default`, etc.)
// =============================================================================

/// Extracts a `[lo, hi]` finite pair from an [`RVal`] of length `>= 2`.
///
/// # Arguments
/// * `val` - R numeric vector of length `>= 2`.
/// * `label` - Parameter name (`"xlim"` / `"ylim"` / `"xscale"` / `"yscale"`).
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `[lo, hi]` finite bounds.
///
/// # Errors
/// Returns [`RookError::GraphicsViewportInvalid`] (`E1502`) when fewer than 2 finite elements exist.
fn parse_finite_range2(
    val: &RVal,
    label: &str,
    warns: &mut Vec<&'static str>,
) -> RookResult<[f64; 2]> {
    let dbls: Vec<f64> = as_r_dbl_vec(val, warns)
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    let a = slice_get(&dbls, 0, f64::NAN);
    let b = slice_get(&dbls, 1, f64::NAN);
    if dbls.len() < 2 || ![a, b].into_iter().all(f64::is_finite) {
        return Err(RookError::GraphicsViewportInvalid {
            detail: format!("need finite '{label}' values"),
        });
    }
    Ok([a, b])
}

/// Computes automatic finite `[min, max]` range for a coordinate vector (respecting `is_log`).
///
/// # Arguments
/// * `vals` - Data values.
/// * `is_log` - When `true`, filters for strictly positive finite values (`> 0`).
///
/// # Returns
/// Non-degenerate `[lo, hi]` data limits.
fn auto_data_limits(vals: &[f64], is_log: bool) -> [f64; 2] {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for &v in vals {
        if v.is_finite() && (!is_log || v > 0.0) {
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    if !lo.is_finite() {
        return if is_log { [0.1, 10.0] } else { [0.0, 1.0] };
    }
    if (hi - lo).abs() <= 1e-12 {
        if is_log {
            [lo * 0.5, hi * 2.0]
        } else if lo == 0.0 {
            [-1.0, 1.0]
        } else {
            let pad = 0.2 * lo.abs();
            [lo - pad, hi + pad]
        }
    } else {
        [lo, hi]
    }
}

/// Reads a single `par` field by R parameter name into an [`RVal`].
///
/// # Arguments
/// * `par` - Active [`rook_rt::GraphicalParams`].
/// * `key` - R `par()` parameter name.
///
/// # Returns
/// `Some(RVal)` when `key` is a recognized `par()` query key, otherwise `None`.
fn read_single_par_field(par: &rook_rt::GraphicalParams, key: &str) -> Option<RVal> {
    let dbl_slice =
        |s: &[f64]| -> RVal { RVal::dbl_vec(s.iter().copied().map(RDouble::from_f64).collect()) };
    let int2 = |pair: [usize; 2]| -> RVal {
        let a = RInteger::from_raw_abi(i32::try_from(pair[0]).unwrap_or(1));
        let b = RInteger::from_raw_abi(i32::try_from(pair[1]).unwrap_or(1));
        RVal::int_vec(vec![a, b])
    };
    match key {
        "bg" => Some(RVal::scalar_str(par.bg.to_hex_string())),
        "fg" => Some(RVal::scalar_str(par.fg.to_hex_string())),
        "col" => Some(RVal::scalar_str(par.col.to_hex_string())),
        "col.axis" => Some(RVal::scalar_str(par.col_axis.to_hex_string())),
        "col.lab" => Some(RVal::scalar_str(par.col_lab.to_hex_string())),
        "col.main" => Some(RVal::scalar_str(par.col_main.to_hex_string())),
        "col.sub" => Some(RVal::scalar_str(par.col_sub.to_hex_string())),
        "cex" => Some(scalar_f64(par.cex)),
        "cex.axis" => Some(scalar_f64(par.cex_axis)),
        "cex.lab" => Some(scalar_f64(par.cex_lab)),
        "cex.main" => Some(scalar_f64(par.cex_main)),
        "cex.sub" => Some(scalar_f64(par.cex_sub)),
        "lwd" => Some(scalar_f64(par.lwd)),
        "lty" => Some(RVal::scalar_int(RInteger::from_raw_abi(par.lty.code()))),
        "pch" => Some(RVal::scalar_int(RInteger::from_raw_abi(par.pch))),
        "font" => Some(RVal::scalar_int(RInteger::from_raw_abi(par.font.code()))),
        "font.axis" => Some(RVal::scalar_int(RInteger::from_raw_abi(
            par.font_axis.code(),
        ))),
        "font.lab" => Some(RVal::scalar_int(RInteger::from_raw_abi(
            par.font_lab.code(),
        ))),
        "font.main" => Some(RVal::scalar_int(RInteger::from_raw_abi(
            par.font_main.code(),
        ))),
        "font.sub" => Some(RVal::scalar_int(RInteger::from_raw_abi(
            par.font_sub.code(),
        ))),
        "ps" => Some(scalar_f64(par.ps)),
        "family" => Some(RVal::scalar_str(par.family.clone())),
        "mar" => Some(dbl_slice(&par.mar)),
        "oma" => Some(dbl_slice(&par.oma)),
        "mfrow" | "mfcol" => Some(int2(par.mfgrid)),
        "fig" => Some(dbl_slice(&par.fig)),
        "plt" => Some(dbl_slice(&par.plt)),
        "usr" => Some(dbl_slice(&par.usr)),
        "xlog" => Some(RVal::scalar_bool(par.xlog)),
        "ylog" => Some(RVal::scalar_bool(par.ylog)),
        "las" => Some(RVal::scalar_int(RInteger::from_raw_abi(par.las))),
        "adj" => Some(scalar_f64(par.adj)),
        "srt" => Some(scalar_f64(par.srt)),
        "xpd" => Some(RVal::lgl_vec(vec![match par.xpd {
            Some(true) => RLogical::True,
            Some(false) => RLogical::False,
            None => RLogical::Na,
        }])),
        "pty" => Some(RVal::scalar_str(par.pty.to_string())),
        "bty" => Some(RVal::scalar_str(par.bty.to_string())),
        "tcl" => Some(scalar_f64(par.tcl)),
        "mgp" => Some(dbl_slice(&par.mgp)),
        "ann" => Some(RVal::scalar_bool(par.ann)),
        "xaxs" => Some(RVal::scalar_str(par.xaxs.to_string())),
        "yaxs" => Some(RVal::scalar_str(par.yaxs.to_string())),
        "new" => Some(RVal::scalar_bool(par.new_overlay)),
        _ => None,
    }
}

/// Canonical list of all queryable `par()` parameter names.
const ALL_PAR_KEYS: &[&str] = &[
    "bg",
    "fg",
    "col",
    "col.axis",
    "col.lab",
    "col.main",
    "col.sub",
    "cex",
    "cex.axis",
    "cex.lab",
    "cex.main",
    "cex.sub",
    "lwd",
    "lty",
    "pch",
    "font",
    "font.axis",
    "font.lab",
    "font.main",
    "font.sub",
    "ps",
    "family",
    "mar",
    "oma",
    "mfrow",
    "fig",
    "plt",
    "usr",
    "xlog",
    "ylog",
    "las",
    "adj",
    "srt",
    "xpd",
    "pty",
    "bty",
    "tcl",
    "mgp",
    "ann",
    "xaxs",
    "yaxs",
    "new",
];

impl Vm {
    /// Computes the active base-plot [`ViewportTransform`] and emits the `par("xpd")` clip rectangle.
    ///
    /// # Arguments
    /// * `op` - Calling builtin name for `E1501` diagnostics.
    /// * `full_device_clip` - When `true`, clips to the full device page rather than `par("xpd")`.
    ///
    /// # Returns
    /// Active base [`ViewportTransform`].
    ///
    /// # Errors
    /// Propagates `E1501` `NoActiveGraphicsDevice` or `E1502` `GraphicsViewportInvalid`.
    fn prepare_base_viewport_and_clip(
        &mut self,
        op: &'static str,
        full_device_clip: bool,
    ) -> RookResult<ViewportTransform> {
        let dev = self.graphics_mgr.active_device_mut(op)?;
        let vp = ViewportTransform::from_base_par(dev.width_pt, dev.height_pt, &dev.par)?;
        let eff_xpd = if full_device_clip { None } else { dev.par.xpd };
        let (cx, cy, cw, ch) = match eff_xpd {
            Some(false) => (vp.left_pt, vp.top_pt, vp.width_pt, vp.height_pt),
            Some(true) => {
                let lx = dev.par.fig[0] * dev.width_pt;
                let rx = dev.par.fig[1] * dev.width_pt;
                let ty = (1.0 - dev.par.fig[3]) * dev.height_pt;
                let by = (1.0 - dev.par.fig[2]) * dev.height_pt;
                (lx, ty, (rx - lx).max(1.0), (by - ty).max(1.0))
            }
            None => (0.0, 0.0, dev.width_pt, dev.height_pt),
        };
        dev.push_primitive(
            ScenePrimitive::ClipRect {
                x: cx,
                y: cy,
                width: cw,
                height: ch,
            },
            op,
        )?;
        Ok(vp)
    }

    /// Configures `dev.par.usr`, `dev.par.xlog`, and `dev.par.ylog` from raw `[x0, x1]` and `[y0, y1]`.
    ///
    /// # Arguments
    /// * `xlim` - Data X range `[x0, x1]`.
    /// * `ylim` - Data Y range `[y0, y1]`.
    /// * `log_spec` - Log axis string (`""`, `"x"`, `"y"`, `"xy"`, `"yx"`).
    /// * `asp_opt` - Optional aspect ratio `y / x`.
    ///
    /// # Returns
    /// `Ok(())` on update.
    ///
    /// # Errors
    /// Propagates `E1501` if no device is open or `E1502` on non-positive log limits.
    fn apply_plot_window(
        &mut self,
        xlim: [f64; 2],
        ylim: [f64; 2],
        log_spec: &str,
        asp_opt: Option<f64>,
    ) -> RookResult<()> {
        let xlog = log_spec.contains('x');
        let ylog = log_spec.contains('y');
        if xlog && xlim.into_iter().any(|v| v <= 0.0) {
            return Err(RookError::GraphicsViewportInvalid {
                detail: format!("logarithmic 'xlim' must be strictly positive (got {xlim:?})"),
            });
        }
        if ylog && ylim.into_iter().any(|v| v <= 0.0) {
            return Err(RookError::GraphicsViewportInvalid {
                detail: format!("logarithmic 'ylim' must be strictly positive (got {ylim:?})"),
            });
        }
        let dev = self.graphics_mgr.active_device_mut("plot.window")?;
        let mut ux0 = if xlog { xlim[0].log10() } else { xlim[0] };
        let mut ux1 = if xlog { xlim[1].log10() } else { xlim[1] };
        let mut uy0 = if ylog { ylim[0].log10() } else { ylim[0] };
        let mut uy1 = if ylog { ylim[1].log10() } else { ylim[1] };

        if (ux1 - ux0).abs() <= 1e-12 {
            ux0 -= 0.5;
            ux1 += 0.5;
        }
        if (uy1 - uy0).abs() <= 1e-12 {
            uy0 -= 0.5;
            uy1 += 0.5;
        }
        if dev.par.xaxs == 'r' {
            let dx = 0.04 * (ux1 - ux0);
            ux0 -= dx;
            ux1 += dx;
        }
        if dev.par.yaxs == 'r' {
            let dy = 0.04 * (uy1 - uy0);
            uy0 -= dy;
            uy1 += dy;
        }
        if !xlog
            && !ylog
            && let Some(asp) = asp_opt
            && asp > 0.0
        {
            let pw = ((dev.par.plt[1] - dev.par.plt[0]) * dev.width_pt).max(1.0);
            let ph = ((dev.par.plt[3] - dev.par.plt[2]) * dev.height_pt).max(1.0);
            let x_per_pt = (ux1 - ux0).abs() / pw;
            let y_per_pt = ((uy1 - uy0).abs() * asp) / ph;
            if x_per_pt < y_per_pt {
                let target_dx = y_per_pt * pw;
                let mid = f64::midpoint(ux0, ux1);
                let sign = if ux1 >= ux0 { 0.5 } else { -0.5 };
                ux0 = mid - sign * target_dx;
                ux1 = mid + sign * target_dx;
            } else {
                let target_dy = (x_per_pt * ph) / asp;
                let mid = f64::midpoint(uy0, uy1);
                let sign = if uy1 >= uy0 { 0.5 } else { -0.5 };
                uy0 = mid - sign * target_dy;
                uy1 = mid + sign * target_dy;
            }
        }
        dev.par.usr = [ux0, ux1, uy0, uy1];
        dev.par.xlog = xlog;
        dev.par.ylog = ylog;
        Ok(())
    }

    /// Evaluates `graphics::plot.window(xlim, ylim, log = "", asp = NA)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates `E1501` or `E1502` errors.
    fn eval_base_plot_window(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let xlim = parse_finite_range2(
            Self::arg_by_tag_or_pos(args, "xlim", 0).unwrap_or(&RVal::Null),
            "xlim",
            warns,
        )?;
        let ylim = parse_finite_range2(
            Self::arg_by_tag_or_pos(args, "ylim", 1).unwrap_or(&RVal::Null),
            "ylim",
            warns,
        )?;
        let log_spec = opt_str(Self::arg_by_tag_or_pos(args, "log", 2), "");
        let asp_val = opt_f64(Self::arg_by_tag_or_pos(args, "asp", 3), f64::NAN, warns);
        let asp_opt = asp_val.is_finite().then_some(asp_val);
        self.apply_plot_window(xlim, ylim, &log_spec, asp_opt)?;
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `graphics::par(...)` (query and mutation).
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Named list (or unwrapped scalar/vector when querying a single unnamed parameter); invisible on mutation.
    ///
    /// # Errors
    /// Propagates invalid parameter value or color errors.
    #[allow(clippy::too_many_lines)]
    fn eval_base_par(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        self.ensure_open_graphics_device();
        let pal_snapshot = self.graphics_mgr.palette.clone();
        let mut par = self.active_par_snapshot();

        let snapshot_all_par = |p: &GraphicalParams| -> RVal {
            let elems: Vec<RVal> = ALL_PAR_KEYS
                .iter()
                .map(|&k| read_single_par_field(p, k).unwrap_or(RVal::Null))
                .collect();
            let names: Vec<Option<String>> =
                ALL_PAR_KEYS.iter().map(|&k| Some(k.to_owned())).collect();
            RVal::List(Rc::new(ListBox {
                elems,
                is_pairlist: false,
                is_expr_vec: false,
                attrs: RAttrs {
                    names: Some(names),
                    ..RAttrs::default()
                },
            }))
        };
        if args.is_empty() {
            return Ok(EvalOutput::vis(snapshot_all_par(&par)));
        }

        // Unpack `par(old_par_list)` when a single unnamed named-list is passed
        let mut expanded_updates: Vec<(String, RVal)> = Vec::new();
        let mut query_keys: Vec<String> = Vec::new();
        for (tag_opt, val) in args {
            if let Some(tag) = tag_opt {
                if tag == "no.readonly" {
                    continue;
                }
                expanded_updates.push((tag.clone(), val.clone()));
            } else if let RVal::List(lb) = val
                && let Some(ref lnames) = lb.attrs.names
            {
                for (k_opt, elem) in lnames.iter().zip(lb.elems.iter()) {
                    if let Some(k) = k_opt {
                        expanded_updates.push((k.clone(), elem.clone()));
                    }
                }
            } else {
                for s in as_chr_vec(val).into_iter().flatten() {
                    query_keys.push(s);
                }
            }
        }

        // 2. Pure query: `par("usr")` or `par(c("mar", "col"))`
        if expanded_updates.is_empty() {
            if query_keys.is_empty() {
                return Ok(EvalOutput::vis(snapshot_all_par(&par)));
            }
            if let [first_k] = query_keys.as_slice() {
                return Ok(EvalOutput::vis(
                    read_single_par_field(&par, first_k).unwrap_or(RVal::Null),
                ));
            }
            let mut elems = Vec::with_capacity(query_keys.len());
            let mut names = Vec::with_capacity(query_keys.len());
            for k in query_keys {
                elems.push(read_single_par_field(&par, &k).unwrap_or(RVal::Null));
                names.push(Some(k));
            }
            return Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
                elems,
                is_pairlist: false,
                is_expr_vec: false,
                attrs: RAttrs {
                    names: Some(names),
                    ..RAttrs::default()
                },
            }))));
        }

        // 3. Mutation: snapshot old values, mutate `par`, recompute `plt`, return old invisibly
        let mut old_elems = Vec::with_capacity(expanded_updates.len());
        let mut old_names = Vec::with_capacity(expanded_updates.len());
        let mut needs_plt_recompute = false;
        let mut clear_layout_grid = false;

        for (key, val) in &expanded_updates {
            old_elems.push(read_single_par_field(&par, key).unwrap_or(RVal::Null));
            old_names.push(Some(key.clone()));
            match key.as_str() {
                "bg" | "fg" | "col" | "col.axis" | "col.lab" | "col.main" | "col.sub" => {
                    let parsed = slice_get(
                        &parse_colors_rval(Some(val), &pal_snapshot, ColorRgba8::BLACK, warns)?,
                        0,
                        ColorRgba8::BLACK,
                    );
                    match key.as_str() {
                        "bg" => par.bg = parsed,
                        "fg" => par.fg = parsed,
                        "col" => par.col = parsed,
                        "col.axis" => par.col_axis = parsed,
                        "col.lab" => par.col_lab = parsed,
                        "col.main" => par.col_main = parsed,
                        _ => par.col_sub = parsed,
                    }
                }
                "cex" => {
                    par.cex = opt_f64(Some(val), par.cex, warns).max(0.05);
                    needs_plt_recompute = true;
                }
                "cex.axis" => {
                    par.cex_axis = opt_f64(Some(val), par.cex_axis, warns).max(0.05);
                }
                "cex.lab" => {
                    par.cex_lab = opt_f64(Some(val), par.cex_lab, warns).max(0.05);
                }
                "cex.main" => {
                    par.cex_main = opt_f64(Some(val), par.cex_main, warns).max(0.05);
                }
                "cex.sub" => {
                    par.cex_sub = opt_f64(Some(val), par.cex_sub, warns).max(0.05);
                }
                "lwd" => par.lwd = opt_f64(Some(val), par.lwd, warns).max(0.1),
                "lty" => {
                    par.lty = slice_get(&parse_ltys_rval(Some(val), par.lty, warns)?, 0, par.lty);
                }
                "pch" => {
                    par.pch = slice_get(&parse_pchs_rval(Some(val), par.pch, warns), 0, par.pch);
                }
                "font" | "font.axis" | "font.lab" | "font.main" | "font.sub" => {
                    let fi = as_r_int_vec(val, warns)
                        .first()
                        .and_then(|r| r.to_finite_i32())
                        .unwrap_or(1);
                    let face = FontFace::from_code(fi);
                    match key.as_str() {
                        "font" => par.font = face,
                        "font.axis" => par.font_axis = face,
                        "font.lab" => par.font_lab = face,
                        "font.main" => par.font_main = face,
                        _ => par.font_sub = face,
                    }
                }
                "ps" => {
                    par.ps = opt_f64(Some(val), par.ps, warns).max(1.0);
                    needs_plt_recompute = true;
                }
                "family" => par.family = opt_str(Some(val), ""),
                "mar" | "oma" | "fig" | "plt" | "usr" => {
                    let v = as_f64_vec(val, warns);
                    if v.len() != 4 {
                        return Err(rt_err(format!(
                            "graphical parameter '{key}' has the wrong length"
                        )));
                    }
                    let arr = [
                        slice_get(&v, 0, 0.0),
                        slice_get(&v, 1, 0.0),
                        slice_get(&v, 2, 0.0),
                        slice_get(&v, 3, 0.0),
                    ];
                    match key.as_str() {
                        "mar" => {
                            par.mar = arr;
                            needs_plt_recompute = true;
                        }
                        "oma" => {
                            par.oma = arr;
                            needs_plt_recompute = true;
                        }
                        "fig" => {
                            par.fig = arr;
                            needs_plt_recompute = true;
                        }
                        "plt" => par.plt = arr,
                        _ => par.usr = arr,
                    }
                }
                "mfrow" | "mfcol" => {
                    let ints = as_r_int_vec(val, warns);
                    let nr = ints
                        .first()
                        .and_then(|i| i.to_finite_i32())
                        .and_then(|i| usize::try_from(i).ok())
                        .unwrap_or(1)
                        .max(1);
                    let nc = ints
                        .get(1)
                        .and_then(|i| i.to_finite_i32())
                        .and_then(|i| usize::try_from(i).ok())
                        .unwrap_or(1)
                        .max(1);
                    clear_layout_grid = true;
                    par.mfgrid = [nr, nc];
                    par.mf_by_row = key == "mfrow";
                    par.mf_next_cell = 0;
                    needs_plt_recompute = true;
                }
                "las" => {
                    par.las = as_r_int_vec(val, warns)
                        .first()
                        .and_then(|r| r.to_finite_i32())
                        .unwrap_or(par.las)
                        .clamp(0, 3);
                }
                "adj" => par.adj = opt_f64(Some(val), par.adj, warns).clamp(0.0, 1.0),
                "srt" => par.srt = opt_f64(Some(val), par.srt, warns),
                "xpd" => {
                    let lgl = to_lgl_vec(val)
                        .unwrap_or_default()
                        .first()
                        .copied()
                        .unwrap_or(RLogical::False);
                    par.xpd = match lgl {
                        RLogical::True => Some(true),
                        RLogical::False => Some(false),
                        RLogical::Na => None,
                    };
                }
                "pty" => {
                    par.pty = opt_str(Some(val), "m").chars().next().unwrap_or('m');
                    needs_plt_recompute = true;
                }
                "bty" => {
                    par.bty = opt_str(Some(val), "o").chars().next().unwrap_or('o');
                }
                "tcl" => par.tcl = opt_f64(Some(val), par.tcl, warns),
                "mgp" => {
                    let v = as_f64_vec(val, warns);
                    if v.len() != 3 {
                        return Err(rt_err("graphical parameter 'mgp' has the wrong length"));
                    }
                    par.mgp = [
                        slice_get(&v, 0, 3.0),
                        slice_get(&v, 1, 1.0),
                        slice_get(&v, 2, 0.0),
                    ];
                }
                "ann" => par.ann = opt_bool(Some(val), par.ann, "ann"),
                "xaxs" => {
                    par.xaxs = opt_str(Some(val), "r").chars().next().unwrap_or('r');
                }
                "yaxs" => {
                    par.yaxs = opt_str(Some(val), "r").chars().next().unwrap_or('r');
                }
                "new" => par.new_overlay = opt_bool(Some(val), false, "new"),
                _ => {}
            }
        }
        let active = self.graphics_mgr.active_id;
        for (&id, dev) in &mut self.graphics_mgr.devices {
            if Some(id) == active {
                if clear_layout_grid {
                    dev.layout_grid = None;
                }
                if needs_plt_recompute {
                    par.recompute_plt_from_margins(dev.width_pt, dev.height_pt);
                }
                dev.par = par.clone();
            }
        }
        Ok(EvalOutput::invis(RVal::List(Rc::new(ListBox {
            elems: old_elems,
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(old_names),
                ..RAttrs::default()
            },
        }))))
    }

    /// Emits `type = "p" | "l" | "b" | "o" | "c" | "h" | "s" | "S" | "n"` geometry for `(xs, ys)` onto the active page.
    ///
    /// # Arguments
    /// * `xs` - Data X coordinates.
    /// * `ys` - Data Y coordinates.
    /// * `plot_type` - R plot `type` character (`'p'`, `'l'`, `'b'`, `'o'`, `'c'`, `'h'`, `'s'`, `'S'`, `'n'`).
    /// * `cols` - Point/stroke color vector.
    /// * `bgs` - Point fill background vector.
    /// * `pchs` - Plotting symbol vector.
    /// * `cexs` - Character/symbol expansion vector.
    /// * `lwds` - Stroke width vector.
    /// * `ltys` - Stroke dash type vector.
    /// * `op` - Builtin name for `E1501` diagnostics.
    ///
    /// # Returns
    /// `Ok(())` on drawing completion.
    ///
    /// # Errors
    /// Propagates `E1501` or `E1502` errors.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn draw_xy_series(
        &mut self,
        xs: &[f64],
        ys: &[f64],
        plot_type: char,
        cols: &[ColorRgba8],
        bgs: &[ColorRgba8],
        pchs: &[i32],
        cexs: &[f64],
        lwds: &[f64],
        ltys: &[LineType],
        op: &'static str,
    ) -> RookResult<()> {
        if plot_type == 'n' {
            return Ok(());
        }
        let vp = self.prepare_base_viewport_and_clip(op, false)?;
        let n = xs.len().min(ys.len());
        let mut prims: Vec<ScenePrimitive> = Vec::new();
        let base_lwd = slice_get(lwds, 0, 1.0).max(0.1);
        let base_lty = slice_get(ltys, 0, LineType::Solid);
        let base_col = slice_get(cols, 0, ColorRgba8::BLACK);
        let (lend, ljoin, ps) = self
            .graphics_mgr
            .active_id
            .and_then(|id| self.graphics_mgr.devices.get(&id))
            .map_or((LineEnd::Round, LineJoin::Round, 12.0), |d| {
                (d.par.lend, d.par.ljoin, d.par.ps)
            });

        // Line / step / vertical-spike pass
        if matches!(plot_type, 'l' | 'b' | 'o' | 'c' | 's' | 'S') && base_lty != LineType::Blank {
            let mut cur_poly: Vec<(f64, f64)> = Vec::new();
            for i in 0..n {
                let px = vp.native_x_to_pt(slice_get(xs, i, f64::NAN));
                let py = vp.native_y_to_pt(slice_get(ys, i, f64::NAN));
                if px.is_finite() && py.is_finite() {
                    if let Some(&(prev_x, prev_y)) = cur_poly.last() {
                        if plot_type == 's' {
                            cur_poly.push((px, prev_y));
                        } else if plot_type == 'S' {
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
        } else if plot_type == 'h' && base_lty != LineType::Blank {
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
                        stroke: slice_cycle(cols, i, base_col),
                        lwd: slice_cycle(lwds, i, base_lwd),
                        lty: slice_cycle(ltys, i, base_lty),
                        lend,
                        ljoin,
                    });
                }
            }
        }

        // Point symbol pass
        if matches!(plot_type, 'p' | 'b' | 'o') {
            for i in 0..n {
                let px = vp.native_x_to_pt(slice_get(xs, i, f64::NAN));
                let py = vp.native_y_to_pt(slice_get(ys, i, f64::NAN));
                let rad = 0.28 * ps * slice_cycle(cexs, i, 1.0);
                emit_pch_symbol(
                    &mut prims,
                    px,
                    py,
                    slice_cycle(pchs, i, 1),
                    rad,
                    slice_cycle(cols, i, base_col),
                    slice_cycle(bgs, i, ColorRgba8::TRANSPARENT),
                    slice_cycle(lwds, i, base_lwd),
                );
            }
        }

        self.record_prims_on_open_page(prims);
        Ok(())
    }

    /// Evaluates `graphics::plot.default(x, y = NULL, type = "p", xlim = NULL, ylim = NULL, log = "", main = NULL, sub = NULL, xlab = NULL, ylab = NULL, ann = par("ann"), axes = TRUE, frame.plot = axes, asp = NA, ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates coordinate, viewport (`E1502`), or device (`E1501`) errors.
    #[allow(clippy::too_many_lines)]
    fn eval_base_plot_default(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        self.ensure_open_graphics_device();
        let x_arg = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let y_opt = Self::arg_by_tag_or_pos(args, "y", 1).and_then(non_null_arg_ref);
        let has_explicit_y = y_opt.is_some();
        let (xs, ys) = extract_xy_coords(x_arg, y_opt, warns);

        let type_str = opt_str(Self::arg_by_tag_or_pos(args, "type", 2), "p");
        let plot_type = type_str.chars().next().unwrap_or('p');
        let log_spec = opt_str(Self::arg_by_tag_or_pos(args, "log", 5), "");
        let xlog = log_spec.contains('x');
        let ylog = log_spec.contains('y');

        let xlim = match Self::arg_by_tag_or_pos(args, "xlim", 3).and_then(non_null_arg_ref) {
            Some(xl) => parse_finite_range2(xl, "xlim", warns)?,
            None => auto_data_limits(&xs, xlog),
        };
        let ylim = match Self::arg_by_tag_or_pos(args, "ylim", 4).and_then(non_null_arg_ref) {
            Some(yl) => parse_finite_range2(yl, "ylim", warns)?,
            None => auto_data_limits(&ys, ylog),
        };
        let asp_val = opt_f64(Self::arg_by_tag_or_pos(args, "asp", 13), f64::NAN, warns);
        let asp_opt = asp_val.is_finite().then_some(asp_val);

        self.begin_auto_base_plot();
        self.apply_plot_window(xlim, ylim, &log_spec, asp_opt)?;

        let (def_col, def_bg, def_pch, def_cex, def_lwd, def_lty, def_ann) = self
            .graphics_mgr
            .active_id
            .and_then(|id| self.graphics_mgr.devices.get(&id))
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
        let pal = self.graphics_mgr.palette.clone();
        let cols = colors_or_default(Self::arg_by_tag(args, "col"), &pal, def_col, warns);
        let bgs = colors_or_default(Self::arg_by_tag(args, "bg"), &pal, def_bg, warns);
        let pchs = parse_pchs_rval(Self::arg_by_tag(args, "pch"), def_pch, warns);
        let cexs = opt_clamped_f64_vec(Self::arg_by_tag(args, "cex"), def_cex, 0.05, warns);
        let lwds = opt_clamped_f64_vec(Self::arg_by_tag(args, "lwd"), def_lwd, 0.1, warns);
        let ltys = ltys_or_default(Self::arg_by_tag(args, "lty"), def_lty, warns);

        let _ = self.draw_xy_series(
            &xs,
            &ys,
            plot_type,
            &cols,
            &bgs,
            &pchs,
            &cexs,
            &lwds,
            &ltys,
            "plot.default",
        );

        let axes = opt_bool(Self::arg_by_tag_or_pos(args, "axes", 11), true, "axes");
        let frame_plot = opt_bool(
            Self::arg_by_tag_or_pos(args, "frame.plot", 12),
            axes,
            "frame.plot",
        );
        if axes {
            let _ = self.eval_base_axis(
                &[(Some("side".to_owned()), RVal::scalar_int(RInteger::ONE))],
                warns,
            );
            let _ = self.eval_base_axis(
                &[(
                    Some("side".to_owned()),
                    RVal::scalar_int(RInteger::from_raw_abi(2)),
                )],
                warns,
            );
        }
        if frame_plot {
            let _ = self.eval_base_box(&[], warns);
        }
        let ann = opt_bool(Self::arg_by_tag_or_pos(args, "ann", 10), def_ann, "ann");
        if ann {
            let mut title_args: Vec<(Option<String>, RVal)> = Vec::new();
            if let Some(m) = Self::arg_by_tag_or_pos(args, "main", 6) {
                title_args.push((Some("main".to_owned()), m.clone()));
            }
            if let Some(s) = Self::arg_by_tag_or_pos(args, "sub", 7) {
                title_args.push((Some("sub".to_owned()), s.clone()));
            }
            let xlab = Self::arg_by_tag_or_pos(args, "xlab", 8)
                .cloned()
                .unwrap_or_else(|| {
                    RVal::scalar_str(if has_explicit_y { "x" } else { "Index" }.to_owned())
                });
            let ylab = Self::arg_by_tag_or_pos(args, "ylab", 9)
                .cloned()
                .unwrap_or_else(|| {
                    RVal::scalar_str(if has_explicit_y { "y" } else { "x" }.to_owned())
                });
            title_args.push((Some("xlab".to_owned()), xlab));
            title_args.push((Some("ylab".to_owned()), ylab));
            for extra in ["col.main", "cex.main", "font.main", "col.lab", "cex.lab"] {
                if let Some(ev) = Self::arg_by_tag(args, extra) {
                    title_args.push((Some(extra.to_owned()), ev.clone()));
                }
            }
            let _ = self.eval_base_title(&title_args, warns);
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `graphics::points(...)` and `graphics::lines(...)`.
    ///
    /// # Arguments
    /// * `is_lines` - `true` for `lines` (`default type = "l"`), `false` for `points` (`default type = "p"`).
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates `E1501`, `E1502`, or coercion errors.
    fn eval_base_points_or_lines(
        &mut self,
        is_lines: bool,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let op = if is_lines { "lines" } else { "points" };
        let x_arg = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let y_opt = Self::arg_by_tag_or_pos(args, "y", 1);
        let (xs, ys) = extract_xy_coords(x_arg, y_opt, warns);
        let def_type = if is_lines { "l" } else { "p" };
        let t_str = opt_str(Self::arg_by_tag_or_pos(args, "type", 2), def_type);
        let plot_type = t_str
            .chars()
            .next()
            .unwrap_or(if is_lines { 'l' } else { 'p' });

        let dev = self.graphics_mgr.active_device_mut(op)?;
        let (def_col, def_bg, def_pch, def_cex, def_lwd, def_lty) = (
            dev.par.col,
            dev.par.bg,
            dev.par.pch,
            dev.par.cex,
            dev.par.lwd,
            dev.par.lty,
        );
        let pal = self.graphics_mgr.palette.clone();
        let cols = colors_or_default(Self::arg_by_tag(args, "col"), &pal, def_col, warns);
        let bgs = colors_or_default(Self::arg_by_tag(args, "bg"), &pal, def_bg, warns);
        let pchs = parse_pchs_rval(Self::arg_by_tag_or_pos(args, "pch", 3), def_pch, warns);
        let cexs = opt_clamped_f64_vec(Self::arg_by_tag(args, "cex"), def_cex, 0.05, warns);
        let lwds = opt_clamped_f64_vec(Self::arg_by_tag(args, "lwd"), def_lwd, 0.1, warns);
        let ltys = ltys_or_default(Self::arg_by_tag(args, "lty"), def_lty, warns);
        self.draw_xy_series(
            &xs, &ys, plot_type, &cols, &bgs, &pchs, &cexs, &lwds, &ltys, op,
        )?;
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `graphics::segments(...)` and `graphics::arrows(...)`.
    ///
    /// # Arguments
    /// * `is_arrows` - `true` for `arrows()`, `false` for `segments()`.
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates `E1501` or coercion errors.
    #[allow(clippy::too_many_lines)]
    fn eval_base_segments_or_arrows(
        &mut self,
        is_arrows: bool,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let op = if is_arrows { "arrows" } else { "segments" };
        let vp = self.prepare_base_viewport_and_clip(op, false)?;
        let x0s = as_f64_vec(
            Self::arg_by_tag_or_pos(args, "x0", 0).unwrap_or(&RVal::Null),
            warns,
        );
        let y0s = as_f64_vec(
            Self::arg_by_tag_or_pos(args, "y0", 1).unwrap_or(&RVal::Null),
            warns,
        );
        let x1s: Vec<f64> = Self::arg_by_tag_or_pos(args, "x1", 2)
            .and_then(non_null_arg_ref)
            .map_or_else(|| x0s.clone(), |v| as_f64_vec(v, warns));
        let y1s: Vec<f64> = Self::arg_by_tag_or_pos(args, "y1", 3)
            .and_then(non_null_arg_ref)
            .map_or_else(|| y0s.clone(), |v| as_f64_vec(v, warns));
        let head_len_pt = if is_arrows {
            opt_f64(Self::arg_by_tag_or_pos(args, "length", 4), 0.25, warns).max(0.0) * PT_PER_INCH
        } else {
            0.0
        };
        let angle_rad = if is_arrows {
            opt_f64(Self::arg_by_tag_or_pos(args, "angle", 5), 30.0, warns).to_radians()
        } else {
            0.0
        };
        let code = if is_arrows {
            Self::arg_by_tag_or_pos(args, "code", 6)
                .and_then(|v| to_int_vec(v, warns).ok())
                .and_then(|iv| iv.first().copied())
                .and_then(RInteger::to_finite_i32)
                .unwrap_or(2)
        } else {
            0
        };

        let (def_col, def_lwd, def_lty, lend, ljoin) = {
            let ps_snap = self.active_par_snapshot();
            (
                ps_snap.col,
                ps_snap.lwd,
                ps_snap.lty,
                ps_snap.lend,
                ps_snap.ljoin,
            )
        };
        let pal = self.graphics_mgr.palette.clone();
        let cols = colors_or_default(Self::arg_by_tag(args, "col"), &pal, def_col, warns);
        let ltys = ltys_or_default(Self::arg_by_tag(args, "lty"), def_lty, warns);
        let lwds: Vec<f64> =
            opt_clamped_f64_vec(Self::arg_by_tag(args, "lwd"), def_lwd, 0.1, warns);

        let n = x0s.len().max(y0s.len()).max(x1s.len()).max(y1s.len());
        if x0s.is_empty() || y0s.is_empty() || x1s.is_empty() || y1s.is_empty() {
            return Ok(EvalOutput::invis(RVal::Null));
        }
        for i in 0..n {
            let px0 = vp.native_x_to_pt(slice_cycle(&x0s, i, f64::NAN));
            let py0 = vp.native_y_to_pt(slice_cycle(&y0s, i, f64::NAN));
            let px1 = vp.native_x_to_pt(slice_cycle(&x1s, i, f64::NAN));
            let py1 = vp.native_y_to_pt(slice_cycle(&y1s, i, f64::NAN));
            if ![px0, py0, px1, py1].into_iter().all(f64::is_finite) {
                continue;
            }
            let c = slice_cycle(&cols, i, def_col);
            let w = slice_cycle(&lwds, i, def_lwd);
            let lt = slice_cycle(&ltys, i, def_lty);
            if lt == LineType::Blank {
                continue;
            }
            self.push_prim_open(ScenePrimitive::Polyline {
                points: vec![(px0, py0), (px1, py1)],
                stroke: c,
                lwd: w,
                lty: lt,
                lend,
                ljoin,
            });
            if is_arrows && head_len_pt > 0.5 {
                let dx = px1 - px0;
                let dy = py1 - py0;
                let dist = dx.hypot(dy);
                if dist > 1e-6 {
                    let theta = dy.atan2(dx);
                    if code == 2 || code == 3 {
                        let a1 = theta + core::f64::consts::PI - angle_rad;
                        let a2 = theta + core::f64::consts::PI + angle_rad;
                        self.push_prim_open(ScenePrimitive::Polyline {
                            points: vec![
                                (px1 + head_len_pt * a1.cos(), py1 + head_len_pt * a1.sin()),
                                (px1, py1),
                                (px1 + head_len_pt * a2.cos(), py1 + head_len_pt * a2.sin()),
                            ],
                            stroke: c,
                            lwd: w,
                            lty: LineType::Solid,
                            lend,
                            ljoin,
                        });
                    }
                    if code == 1 || code == 3 {
                        let a1 = theta - angle_rad;
                        let a2 = theta + angle_rad;
                        self.push_prim_open(ScenePrimitive::Polyline {
                            points: vec![
                                (px0 + head_len_pt * a1.cos(), py0 + head_len_pt * a1.sin()),
                                (px0, py0),
                                (px0 + head_len_pt * a2.cos(), py0 + head_len_pt * a2.sin()),
                            ],
                            stroke: c,
                            lwd: w,
                            lty: LineType::Solid,
                            lend,
                            ljoin,
                        });
                    }
                }
            }
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `graphics::abline(a = NULL, b = NULL, h = NULL, v = NULL, reg = NULL, coef = NULL, ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates `E1501` or coercion errors.
    #[allow(clippy::too_many_lines)]
    fn eval_base_abline(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let vp = self.prepare_base_viewport_and_clip("abline", false)?;
        let (def_col, def_lwd, def_lty, lend, ljoin, usr) = {
            let ps_snap = self.active_par_snapshot();
            (
                ps_snap.col,
                ps_snap.lwd,
                ps_snap.lty,
                ps_snap.lend,
                ps_snap.ljoin,
                ps_snap.usr,
            )
        };
        let pal = self.graphics_mgr.palette.clone();
        let cols = colors_or_default(Self::arg_by_tag(args, "col"), &pal, def_col, warns);
        let ltys = ltys_or_default(Self::arg_by_tag(args, "lty"), def_lty, warns);
        let lwds: Vec<f64> =
            opt_clamped_f64_vec(Self::arg_by_tag(args, "lwd"), def_lwd, 0.1, warns);

        let mut segs: Vec<((f64, f64), (f64, f64))> = Vec::new();
        // Horizontal lines `h = ...`
        if let Some(hv) = Self::arg_by_tag_or_pos(args, "h", 2).and_then(non_null_arg_ref) {
            for y_val in as_r_dbl_vec(hv, warns).into_iter().map(RDouble::to_f64) {
                let py = vp.native_y_to_pt(y_val);
                if py.is_finite() {
                    segs.push(((vp.left_pt, py), (vp.left_pt + vp.width_pt, py)));
                }
            }
        }
        // Vertical lines `v = ...`
        if let Some(vv) = Self::arg_by_tag_or_pos(args, "v", 3).and_then(non_null_arg_ref) {
            for x_val in as_r_dbl_vec(vv, warns).into_iter().map(RDouble::to_f64) {
                let px = vp.native_x_to_pt(x_val);
                if px.is_finite() {
                    segs.push(((px, vp.top_pt), (px, vp.top_pt + vp.height_pt)));
                }
            }
        }

        // Intercept + slope `(a, b)`, `coef = c(a, b)`, or `reg = lm_obj` (`$coefficients`)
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

        let mut ab_pair = Self::arg_by_tag_or_pos(args, "reg", 4)
            .and_then(non_null_arg_ref)
            .and_then(|reg_v| extract_reg_coefs(reg_v, warns));
        if ab_pair.is_none()
            && let Some(coef_v) =
                Self::arg_by_tag_or_pos(args, "coef", 5).and_then(non_null_arg_ref)
        {
            let d = as_r_dbl_vec(coef_v, warns);
            if d.len() >= 2 {
                ab_pair = Some((
                    slice_get(&d, 0, RDouble::ZERO).to_f64(),
                    slice_get(&d, 1, RDouble::ZERO).to_f64(),
                ));
            }
        }
        if ab_pair.is_none()
            && let Some(a_arg) = Self::arg_by_tag_or_pos(args, "a", 0).and_then(non_null_arg_ref)
        {
            if let Some(pair) = extract_reg_coefs(a_arg, warns) {
                ab_pair = Some(pair);
            } else {
                let a_vec = as_r_dbl_vec(a_arg, warns);
                if let Some(b_arg) =
                    Self::arg_by_tag_or_pos(args, "b", 1).and_then(non_null_arg_ref)
                {
                    let a_val = slice_get(&a_vec, 0, RDouble::ZERO).to_f64();
                    let b_val = opt_f64(Some(b_arg), 0.0, warns);
                    ab_pair = Some((a_val, b_val));
                } else if a_vec.len() >= 2 {
                    ab_pair = Some((
                        slice_get(&a_vec, 0, RDouble::ZERO).to_f64(),
                        slice_get(&a_vec, 1, RDouble::ZERO).to_f64(),
                    ));
                }
            }
        }

        if let Some((a_val, b_val)) = ab_pair
            && a_val.is_finite()
            && b_val.is_finite()
        {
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
            let y0 = a_val + b_val * usr[0];
            let y1 = a_val + b_val * usr[1];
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
            let lt = slice_cycle(&ltys, idx, def_lty);
            if lt != LineType::Blank {
                self.push_prim_open(ScenePrimitive::Polyline {
                    points: vec![p0, p1],
                    stroke: slice_cycle(&cols, idx, def_col),
                    lwd: slice_cycle(&lwds, idx, def_lwd),
                    lty: lt,
                    lend,
                    ljoin,
                });
            }
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `graphics::rect(xleft, ybottom, xright, ytop, density = NULL, angle = 45, col = NA, border = NULL, lty, lwd)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates `E1501` or coercion errors.
    fn eval_base_rect(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let vp = self.prepare_base_viewport_and_clip("rect", false)?;
        let xls = as_f64_vec(
            Self::arg_by_tag_or_pos(args, "xleft", 0).unwrap_or(&RVal::Null),
            warns,
        );
        let ybs = as_f64_vec(
            Self::arg_by_tag_or_pos(args, "ybottom", 1).unwrap_or(&RVal::Null),
            warns,
        );
        let xrs = as_f64_vec(
            Self::arg_by_tag_or_pos(args, "xright", 2).unwrap_or(&RVal::Null),
            warns,
        );
        let yts = as_f64_vec(
            Self::arg_by_tag_or_pos(args, "ytop", 3).unwrap_or(&RVal::Null),
            warns,
        );
        if xls.is_empty() || ybs.is_empty() || xrs.is_empty() || yts.is_empty() {
            return Ok(EvalOutput::invis(RVal::Null));
        }
        let (def_fg, def_lwd, def_lty) = {
            let ps_snap = self.active_par_snapshot();
            (ps_snap.fg, ps_snap.lwd, ps_snap.lty)
        };
        let pal = self.graphics_mgr.palette.clone();
        let fills = colors_or_default(
            Self::arg_by_tag_or_pos(args, "col", 6),
            &pal,
            ColorRgba8::TRANSPARENT,
            warns,
        );
        let borders = colors_or_default(
            Self::arg_by_tag_or_pos(args, "border", 7),
            &pal,
            def_fg,
            warns,
        );
        let ltys = ltys_or_default(Self::arg_by_tag_or_pos(args, "lty", 8), def_lty, warns);
        let lwds: Vec<f64> =
            opt_clamped_f64_vec(Self::arg_by_tag_or_pos(args, "lwd", 9), def_lwd, 0.1, warns);

        let n = xls.len().max(ybs.len()).max(xrs.len()).max(yts.len());
        for i in 0..n {
            let x0 = vp.native_x_to_pt(slice_cycle(&xls, i, f64::NAN));
            let x1 = vp.native_x_to_pt(slice_cycle(&xrs, i, f64::NAN));
            let y0 = vp.native_y_to_pt(slice_cycle(&ybs, i, f64::NAN));
            let y1 = vp.native_y_to_pt(slice_cycle(&yts, i, f64::NAN));
            if ![x0, x1, y0, y1].into_iter().all(f64::is_finite) {
                continue;
            }
            let fc = slice_cycle(&fills, i, ColorRgba8::TRANSPARENT);
            let bc = slice_cycle(&borders, i, def_fg);
            self.push_prim_open(ScenePrimitive::Rect {
                x: x0.min(x1),
                y: y0.min(y1),
                width: (x1 - x0).abs(),
                height: (y1 - y0).abs(),
                fill: (!fc.is_transparent()).then_some(fc),
                stroke: (!bc.is_transparent()).then_some(bc),
                lwd: slice_cycle(&lwds, i, def_lwd),
                lty: slice_cycle(&ltys, i, def_lty),
            });
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `graphics::polygon(...)` and `graphics::polypath(..., rule = "winding" | "evenodd")`.
    ///
    /// # Arguments
    /// * `is_polypath` - `true` for `polypath`, `false` for `polygon`.
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates `E1501` or invalid `rule` errors.
    fn eval_base_polygon(
        &mut self,
        is_polypath: bool,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let op = if is_polypath { "polypath" } else { "polygon" };
        let vp = self.prepare_base_viewport_and_clip(op, false)?;
        let x_arg = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let y_opt = Self::arg_by_tag_or_pos(args, "y", 1);
        let (xs, ys) = extract_xy_coords(x_arg, y_opt, warns);
        let even_odd = if is_polypath {
            let rule = opt_str(Self::arg_by_tag_or_pos(args, "rule", 6), "winding");
            match rule.trim().to_ascii_lowercase().as_str() {
                "evenodd" => true,
                "winding" => false,
                other => {
                    return Err(rt_err(format!("invalid polypath 'rule' ('{other}')")));
                }
            }
        } else {
            false
        };

        let (def_fg, def_lwd, def_lty) = {
            let ps_snap = self.active_par_snapshot();
            (ps_snap.fg, ps_snap.lwd, ps_snap.lty)
        };
        let pal = self.graphics_mgr.palette.clone();
        let col_pos = if is_polypath { 3 } else { 5 };
        let border_pos = if is_polypath { 2 } else { 4 };
        let fills = colors_or_default(
            Self::arg_by_tag_or_pos(args, "col", col_pos),
            &pal,
            ColorRgba8::TRANSPARENT,
            warns,
        );
        let borders = colors_or_default(
            Self::arg_by_tag_or_pos(args, "border", border_pos),
            &pal,
            def_fg,
            warns,
        );
        let ltys = ltys_or_default(Self::arg_by_tag(args, "lty"), def_lty, warns);
        let lwd = opt_f64(Self::arg_by_tag(args, "lwd"), def_lwd, warns).max(0.1);

        // Split `(xs, ys)` at `NA`/`NaN` boundaries into closed rings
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
        if rings.is_empty() {
            return Ok(EvalOutput::invis(RVal::Null));
        }

        if is_polypath {
            let fc = slice_get(&fills, 0, ColorRgba8::TRANSPARENT);
            let bc = slice_get(&borders, 0, def_fg);
            self.push_prim_open(ScenePrimitive::Polygon {
                rings,
                fill: (!fc.is_transparent()).then_some(fc),
                stroke: (!bc.is_transparent()).then_some(bc),
                lwd,
                lty: slice_get(&ltys, 0, def_lty),
                even_odd,
            });
        } else {
            for (idx, ring) in rings.into_iter().enumerate() {
                let fc = slice_cycle(&fills, idx, ColorRgba8::TRANSPARENT);
                let bc = slice_cycle(&borders, idx, def_fg);
                self.push_prim_open(ScenePrimitive::Polygon {
                    rings: vec![ring],
                    fill: (!fc.is_transparent()).then_some(fc),
                    stroke: (!bc.is_transparent()).then_some(bc),
                    lwd,
                    lty: slice_cycle(&ltys, idx, def_lty),
                    even_odd: false,
                });
            }
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `graphics::text(x, y = NULL, labels = seq_along(x$x), adj = NULL, pos = NULL, offset = 0.5, cex = 1, col = NULL, font = NULL, srt = NULL)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates `E1501` or coercion errors.
    #[allow(clippy::too_many_lines)]
    fn eval_base_text(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let vp = self.prepare_base_viewport_and_clip("text", false)?;
        let x_arg = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let y_opt = Self::arg_by_tag_or_pos(args, "y", 1);
        let (xs, ys) = extract_xy_coords(x_arg, y_opt, warns);
        let mut labels = parse_labels_rval(Self::arg_by_tag_or_pos(args, "labels", 2));
        if labels.is_empty() {
            labels = (1..=xs.len())
                .map(|i| PlotLabel::Text(i.to_string()))
                .collect();
        }
        let (def_col, def_cex, def_font, def_adj, def_srt, ps, family) = {
            let ps_snap = self.active_par_snapshot();
            (
                ps_snap.col,
                ps_snap.cex,
                ps_snap.font,
                ps_snap.adj,
                ps_snap.srt,
                ps_snap.ps,
                ps_snap.family,
            )
        };
        let pal = self.graphics_mgr.palette.clone();
        let cols = colors_or_default(Self::arg_by_tag(args, "col"), &pal, def_col, warns);
        let cex = opt_f64(Self::arg_by_tag(args, "cex"), 1.0, warns).max(0.05) * def_cex;
        let face = Self::arg_by_tag(args, "font")
            .and_then(|v| to_int_vec(v, warns).ok())
            .and_then(|iv| iv.first().copied())
            .and_then(RInteger::to_finite_i32)
            .map_or(def_font, FontFace::from_code);
        let srt = opt_f64(Self::arg_by_tag(args, "srt"), def_srt, warns);
        let offset_em = opt_f64(Self::arg_by_tag_or_pos(args, "offset", 5), 0.5, warns);
        let pos_opt = Self::arg_by_tag_or_pos(args, "pos", 4)
            .and_then(non_null_arg_ref)
            .and_then(|v| to_int_vec(v, warns).ok())
            .and_then(|iv| iv.first().copied())
            .and_then(RInteger::to_finite_i32);

        let (mut hadj, mut vadj) = (def_adj, 0.5_f64);
        if let Some(av) = Self::arg_by_tag_or_pos(args, "adj", 3).and_then(non_null_arg_ref) {
            let ad = as_r_dbl_vec(av, warns);
            if let Some(h) = ad.first() {
                hadj = h.to_f64().clamp(0.0, 1.0);
            }
            if let Some(v) = ad.get(1) {
                vadj = v.to_f64().clamp(0.0, 1.0);
            }
        }

        let font_sz = ps * cex;
        let off_pt = offset_em * font_sz;
        let n = xs.len().min(ys.len());
        for i in 0..n {
            let mut px = vp.native_x_to_pt(slice_get(&xs, i, f64::NAN));
            let mut py = vp.native_y_to_pt(slice_get(&ys, i, f64::NAN));
            if ![px, py].into_iter().all(f64::is_finite) {
                continue;
            }
            let (eh, ev) = match pos_opt {
                Some(1) => {
                    py += off_pt;
                    (0.5, 1.0)
                }
                Some(2) => {
                    px -= off_pt;
                    (1.0, 0.5)
                }
                Some(3) => {
                    py -= off_pt;
                    (0.5, 0.0)
                }
                Some(4) => {
                    px += off_pt;
                    (0.0, 0.5)
                }
                _ => (hadj, vadj),
            };
            let fallback_lbl = PlotLabel::Text(String::new());
            let lbl = labels
                .get(i.checked_rem(labels.len()).unwrap_or(0))
                .unwrap_or(&fallback_lbl);
            self.push_prim_open(build_label_primitive(
                px,
                py,
                lbl,
                slice_cycle(&cols, i, def_col),
                font_sz,
                face,
                &family,
                eh,
                ev,
                srt,
            ));
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `graphics::mtext(text, side = 3, line = 0, outer = FALSE, at = NA, adj = NA, cex = NA, col = NA, font = NA)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates `E1501` or coercion errors.
    #[allow(clippy::too_many_lines)]
    fn eval_base_mtext(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let labels = parse_labels_rval(Self::arg_by_tag_or_pos(args, "text", 0));
        if labels.is_empty() {
            return Ok(EvalOutput::invis(RVal::Null));
        }
        let side = Self::arg_by_tag_or_pos(args, "side", 1)
            .and_then(|v| to_int_vec(v, warns).ok())
            .and_then(|iv| iv.first().copied())
            .and_then(RInteger::to_finite_i32)
            .unwrap_or(3)
            .clamp(1, 4);
        let line = opt_f64(Self::arg_by_tag_or_pos(args, "line", 2), 0.0, warns);
        let outer = opt_bool(Self::arg_by_tag_or_pos(args, "outer", 3), false, "outer");
        let vp = self.prepare_base_viewport_and_clip("mtext", true)?;
        let (w_pt, h_pt, def_col, def_cex, def_font, def_adj, ps, lh, family) = {
            let (w_d, h_d) = self.graphics_mgr.dev_size_pt();
            let ps_snap = self.active_par_snapshot();
            let line_h = ps_snap.line_height_pt();
            (
                w_d,
                h_d,
                ps_snap.col,
                ps_snap.cex,
                ps_snap.font,
                ps_snap.adj,
                ps_snap.ps,
                line_h,
                ps_snap.family,
            )
        };
        let pal = self.graphics_mgr.palette.clone();
        let col = slice_get(
            &colors_or_default(Self::arg_by_tag(args, "col"), &pal, def_col, warns),
            0,
            def_col,
        );
        let cex_raw = opt_f64(Self::arg_by_tag(args, "cex"), f64::NAN, warns);
        let cex = if cex_raw.is_finite() {
            cex_raw.max(0.05) * def_cex
        } else {
            def_cex
        };
        let adj_raw = opt_f64(Self::arg_by_tag(args, "adj"), f64::NAN, warns);
        let hadj = if adj_raw.is_finite() {
            adj_raw.clamp(0.0, 1.0)
        } else {
            def_adj
        };
        let face = Self::arg_by_tag(args, "font")
            .and_then(|v| to_int_vec(v, warns).ok())
            .and_then(|iv| iv.first().copied())
            .and_then(RInteger::to_finite_i32)
            .map_or(def_font, FontFace::from_code);

        let at_raw = opt_f64(Self::arg_by_tag_or_pos(args, "at", 4), f64::NAN, warns);
        let dist_pt = (line + 0.5) * lh;
        let (box_l, box_t, box_w, box_h) = if outer {
            (0.0, 0.0, w_pt, h_pt)
        } else {
            (vp.left_pt, vp.top_pt, vp.width_pt, vp.height_pt)
        };
        let (x_pt, y_pt, rot) = match side {
            1 => {
                let x = if at_raw.is_finite() {
                    if outer {
                        at_raw * w_pt
                    } else {
                        vp.native_x_to_pt(at_raw)
                    }
                } else {
                    box_l + hadj * box_w
                };
                (x, box_t + box_h + dist_pt, 0.0)
            }
            2 => {
                let y = if at_raw.is_finite() {
                    if outer {
                        (1.0 - at_raw) * h_pt
                    } else {
                        vp.native_y_to_pt(at_raw)
                    }
                } else {
                    box_t + (1.0 - hadj) * box_h
                };
                (box_l - dist_pt, y, 90.0)
            }
            4 => {
                let y = if at_raw.is_finite() {
                    if outer {
                        (1.0 - at_raw) * h_pt
                    } else {
                        vp.native_y_to_pt(at_raw)
                    }
                } else {
                    box_t + (1.0 - hadj) * box_h
                };
                (box_l + box_w + dist_pt, y, 90.0)
            }
            _ => {
                let x = if at_raw.is_finite() {
                    if outer {
                        at_raw * w_pt
                    } else {
                        vp.native_x_to_pt(at_raw)
                    }
                } else {
                    box_l + hadj * box_w
                };
                (x, (box_t - dist_pt).max(4.0), 0.0)
            }
        };

        for lbl in &labels {
            self.push_prim_open(build_label_primitive(
                x_pt,
                y_pt,
                lbl,
                col,
                ps * cex,
                face,
                &family,
                hadj,
                0.5,
                rot,
            ));
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `graphics::title(main = NULL, sub = NULL, xlab = NULL, ylab = NULL, ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates `E1501` or coercion errors.
    fn eval_base_title(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let vp = self.prepare_base_viewport_and_clip("title", true)?;
        let main_lbls = parse_labels_rval(Self::arg_by_tag_or_pos(args, "main", 0));
        let sub_lbls = parse_labels_rval(Self::arg_by_tag_or_pos(args, "sub", 1));
        let xlab_lbls = parse_labels_rval(Self::arg_by_tag_or_pos(args, "xlab", 2));
        let ylab_lbls = parse_labels_rval(Self::arg_by_tag_or_pos(args, "ylab", 3));

        let (
            ps,
            cex,
            cex_main_def,
            cex_sub,
            cex_lab_def,
            col_main_def,
            col_sub,
            col_lab_def,
            font_main_def,
            font_sub,
            font_lab,
            lh,
            mgp0,
            family,
        ) = {
            let ps_snap = self.active_par_snapshot();
            let line_h = ps_snap.line_height_pt();
            (
                ps_snap.ps,
                ps_snap.cex,
                ps_snap.cex_main,
                ps_snap.cex_sub,
                ps_snap.cex_lab,
                ps_snap.col_main,
                ps_snap.col_sub,
                ps_snap.col_lab,
                ps_snap.font_main,
                ps_snap.font_sub,
                ps_snap.font_lab,
                line_h,
                ps_snap.mgp[0],
                ps_snap.family,
            )
        };
        let pal = self.graphics_mgr.palette.clone();
        let col_main = slice_get(
            &colors_or_default(
                Self::arg_by_tag(args, "col.main"),
                &pal,
                col_main_def,
                warns,
            ),
            0,
            col_main_def,
        );
        let col_lab = slice_get(
            &colors_or_default(Self::arg_by_tag(args, "col.lab"), &pal, col_lab_def, warns),
            0,
            col_lab_def,
        );
        let cex_main = opt_f64(Self::arg_by_tag(args, "cex.main"), cex_main_def, warns).max(0.05);
        let cex_lab = opt_f64(Self::arg_by_tag(args, "cex.lab"), cex_lab_def, warns).max(0.05);
        let font_main = Self::arg_by_tag(args, "font.main")
            .and_then(|v| to_int_vec(v, warns).ok())
            .and_then(|iv| iv.first().copied())
            .and_then(RInteger::to_finite_i32)
            .map_or(font_main_def, FontFace::from_code);

        let mid_x = vp.left_pt + 0.5 * vp.width_pt;
        let mid_y = vp.top_pt + 0.5 * vp.height_pt;
        if let Some(m) = main_lbls.first() {
            self.push_prim_open(build_label_primitive(
                mid_x,
                (vp.top_pt - 1.5 * lh).max(8.0),
                m,
                col_main,
                ps * cex * cex_main,
                font_main,
                &family,
                0.5,
                0.0,
                0.0,
            ));
        }
        if let Some(s) = sub_lbls.first() {
            self.push_prim_open(build_label_primitive(
                mid_x,
                vp.top_pt + vp.height_pt + (mgp0 + 1.0) * lh,
                s,
                col_sub,
                ps * cex * cex_sub,
                font_sub,
                &family,
                0.5,
                0.0,
                0.0,
            ));
        }
        if let Some(xl) = xlab_lbls.first() {
            self.push_prim_open(build_label_primitive(
                mid_x,
                vp.top_pt + vp.height_pt + mgp0 * lh,
                xl,
                col_lab,
                ps * cex * cex_lab,
                font_lab,
                &family,
                0.5,
                0.0,
                0.0,
            ));
        }
        if let Some(yl) = ylab_lbls.first() {
            self.push_prim_open(build_label_primitive(
                (vp.left_pt - mgp0 * lh).max(8.0),
                mid_y,
                yl,
                col_lab,
                ps * cex * cex_lab,
                font_lab,
                &family,
                0.5,
                0.0,
                90.0,
            ));
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `graphics::axis(side, at = NULL, labels = TRUE, tick = TRUE, ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible numeric vector of tick positions `at`.
    ///
    /// # Errors
    /// Propagates `E1501` or invalid `side` errors.
    #[allow(clippy::too_many_lines)]
    fn eval_base_axis(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let side = Self::arg_by_tag_or_pos(args, "side", 0)
            .and_then(|v| to_int_vec(v, warns).ok())
            .and_then(|iv| iv.first().copied())
            .and_then(RInteger::to_finite_i32)
            .ok_or_else(|| rt_err("invalid 'side' in axis()"))?;
        if !(1..=4).contains(&side) {
            return Err(rt_err(format!(
                "'side' must be in 1:4 in axis() (got {side})"
            )));
        }
        let vp = self.prepare_base_viewport_and_clip("axis", true)?;
        let is_horiz = side == 1 || side == 3;
        let ticks: Vec<f64> = Self::arg_by_tag_or_pos(args, "at", 1)
            .and_then(non_null_arg_ref)
            .map_or_else(
                || {
                    if is_horiz {
                        let raw = compute_pretty_ticks(vp.xscale[0], vp.xscale[1], 5);
                        if vp.xlog {
                            raw.into_iter().map(|p| 10.0_f64.powf(p)).collect()
                        } else {
                            raw
                        }
                    } else {
                        let raw = compute_pretty_ticks(vp.yscale[0], vp.yscale[1], 5);
                        if vp.ylog {
                            raw.into_iter().map(|p| 10.0_f64.powf(p)).collect()
                        } else {
                            raw
                        }
                    }
                },
                |av| {
                    as_r_dbl_vec(av, warns)
                        .into_iter()
                        .map(RDouble::to_f64)
                        .filter(|v| v.is_finite())
                        .collect()
                },
            );

        let mut draw_labels = true;
        let mut custom_labels: Vec<PlotLabel> = Vec::new();
        if let Some(lv) = Self::arg_by_tag_or_pos(args, "labels", 2).and_then(non_null_arg_ref) {
            if lv.typeof_str() == "logical" {
                draw_labels = opt_bool(Some(lv), true, "labels");
            } else {
                custom_labels = parse_labels_rval(Some(lv));
            }
        }
        let draw_tick = opt_bool(Self::arg_by_tag_or_pos(args, "tick", 3), true, "tick");

        let (
            fg,
            col_axis_def,
            cex,
            cex_axis_def,
            font_axis,
            ps,
            tcl,
            mgp1,
            las_def,
            lend,
            ljoin,
            family,
        ) = {
            let ps_snap = self.active_par_snapshot();
            (
                ps_snap.fg,
                ps_snap.col_axis,
                ps_snap.cex,
                ps_snap.cex_axis,
                ps_snap.font_axis,
                ps_snap.ps,
                ps_snap.tcl,
                ps_snap.mgp[1],
                ps_snap.las,
                ps_snap.lend,
                ps_snap.ljoin,
                ps_snap.family,
            )
        };
        let pal = self.graphics_mgr.palette.clone();
        let line_col = slice_get(
            &colors_or_default(Self::arg_by_tag(args, "col"), &pal, fg, warns),
            0,
            fg,
        );
        let tick_col = slice_get(
            &colors_or_default(Self::arg_by_tag(args, "col.ticks"), &pal, line_col, warns),
            0,
            line_col,
        );
        let lbl_col = slice_get(
            &colors_or_default(
                Self::arg_by_tag(args, "col.axis"),
                &pal,
                col_axis_def,
                warns,
            ),
            0,
            col_axis_def,
        );
        let lwd = opt_f64(Self::arg_by_tag(args, "lwd"), 1.0, warns).max(0.1);
        let cex_axis = opt_f64(Self::arg_by_tag(args, "cex.axis"), cex_axis_def, warns).max(0.05);
        let las = Self::arg_by_tag(args, "las")
            .and_then(|v| to_int_vec(v, warns).ok())
            .and_then(|iv| iv.first().copied())
            .and_then(RInteger::to_finite_i32)
            .unwrap_or(las_def);

        let lh = 1.2 * ps * cex;
        let tick_len_pt = (-tcl * lh).max(2.0);
        let lbl_gap_pt = (mgp1 * lh).max(tick_len_pt + 3.0);

        if draw_tick && !ticks.is_empty() {
            let first_t = slice_get(&ticks, 0, 0.0);
            let last_t = slice_get(&ticks, ticks.len().saturating_sub(1), first_t);
            let spine = match side {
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
            self.push_prim_open(ScenePrimitive::Polyline {
                points: spine,
                stroke: line_col,
                lwd,
                lty: LineType::Solid,
                lend,
                ljoin,
            });
        }

        for (idx, &tv) in ticks.iter().enumerate() {
            let lbl = custom_labels
                .get(idx)
                .cloned()
                .unwrap_or_else(|| PlotLabel::Text(format_tick_num(tv)));
            match side {
                1 => {
                    let px = vp.native_x_to_pt(tv);
                    let py = vp.top_pt + vp.height_pt;
                    if !px.is_finite() {
                        continue;
                    }
                    if draw_tick {
                        self.push_prim_open(ScenePrimitive::Polyline {
                            points: vec![(px, py), (px, py + tick_len_pt)],
                            stroke: tick_col,
                            lwd,
                            lty: LineType::Solid,
                            lend,
                            ljoin,
                        });
                    }
                    if draw_labels {
                        let rot = if las == 2 || las == 3 { 90.0 } else { 0.0 };
                        let hadj = if rot > 0.0 { 1.0 } else { 0.5 };
                        self.push_prim_open(build_label_primitive(
                            px,
                            py + lbl_gap_pt,
                            &lbl,
                            lbl_col,
                            ps * cex * cex_axis,
                            font_axis,
                            &family,
                            hadj,
                            0.5,
                            rot,
                        ));
                    }
                }
                3 => {
                    let px = vp.native_x_to_pt(tv);
                    let py = vp.top_pt;
                    if !px.is_finite() {
                        continue;
                    }
                    if draw_tick {
                        self.push_prim_open(ScenePrimitive::Polyline {
                            points: vec![(px, py), (px, py - tick_len_pt)],
                            stroke: tick_col,
                            lwd,
                            lty: LineType::Solid,
                            lend,
                            ljoin,
                        });
                    }
                    if draw_labels {
                        let rot = if las == 2 || las == 3 { 90.0 } else { 0.0 };
                        let hadj = if rot > 0.0 { 0.0 } else { 0.5 };
                        self.push_prim_open(build_label_primitive(
                            px,
                            (py - lbl_gap_pt).max(4.0),
                            &lbl,
                            lbl_col,
                            ps * cex * cex_axis,
                            font_axis,
                            &family,
                            hadj,
                            0.5,
                            rot,
                        ));
                    }
                }
                2 => {
                    let px = vp.left_pt;
                    let py = vp.native_y_to_pt(tv);
                    if !py.is_finite() {
                        continue;
                    }
                    if draw_tick {
                        self.push_prim_open(ScenePrimitive::Polyline {
                            points: vec![(px, py), (px - tick_len_pt, py)],
                            stroke: tick_col,
                            lwd,
                            lty: LineType::Solid,
                            lend,
                            ljoin,
                        });
                    }
                    if draw_labels {
                        let rot = if las == 1 || las == 2 { 0.0 } else { 90.0 };
                        let hadj = if rot == 0.0 { 1.0 } else { 0.5 };
                        self.push_prim_open(build_label_primitive(
                            (px - lbl_gap_pt).max(4.0),
                            py,
                            &lbl,
                            lbl_col,
                            ps * cex * cex_axis,
                            font_axis,
                            &family,
                            hadj,
                            0.5,
                            rot,
                        ));
                    }
                }
                _ => {
                    let px = vp.left_pt + vp.width_pt;
                    let py = vp.native_y_to_pt(tv);
                    if !py.is_finite() {
                        continue;
                    }
                    if draw_tick {
                        self.push_prim_open(ScenePrimitive::Polyline {
                            points: vec![(px, py), (px + tick_len_pt, py)],
                            stroke: tick_col,
                            lwd,
                            lty: LineType::Solid,
                            lend,
                            ljoin,
                        });
                    }
                    if draw_labels {
                        let rot = if las == 1 || las == 2 { 0.0 } else { 90.0 };
                        let hadj = if rot == 0.0 { 0.0 } else { 0.5 };
                        self.push_prim_open(build_label_primitive(
                            px + lbl_gap_pt,
                            py,
                            &lbl,
                            lbl_col,
                            ps * cex * cex_axis,
                            font_axis,
                            &family,
                            hadj,
                            0.5,
                            rot,
                        ));
                    }
                }
            }
        }

        Ok(EvalOutput::invis(RVal::dbl_vec(
            ticks.into_iter().map(RDouble::from_f64).collect(),
        )))
    }

    /// Evaluates `graphics::box(which = "plot", lty = "solid", col, lwd, bty)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates `E1501` or invalid `which` errors.
    fn eval_base_box(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let which = opt_str(Self::arg_by_tag_or_pos(args, "which", 0), "plot");
        let vp = self.prepare_base_viewport_and_clip("box", true)?;
        let (w_pt, h_pt, fig, fg, def_lwd, def_bty, lend, ljoin) = {
            let (w_d, h_d) = self.graphics_mgr.dev_size_pt();
            let ps_snap = self.active_par_snapshot();
            (
                w_d,
                h_d,
                ps_snap.fig,
                ps_snap.fg,
                ps_snap.lwd,
                ps_snap.bty,
                ps_snap.lend,
                ps_snap.ljoin,
            )
        };
        let bty = Self::arg_by_tag(args, "bty")
            .and_then(non_null_arg_ref)
            .map_or(def_bty, |bv| {
                opt_str(Some(bv), "o").chars().next().unwrap_or(def_bty)
            });
        if bty == 'n' || bty == 'N' {
            return Ok(EvalOutput::invis(RVal::Null));
        }
        let pal = self.graphics_mgr.palette.clone();
        let col = slice_get(
            &colors_or_default(Self::arg_by_tag(args, "col"), &pal, fg, warns),
            0,
            fg,
        );
        let lty = slice_get(
            &ltys_or_default(
                Self::arg_by_tag_or_pos(args, "lty", 1),
                LineType::Solid,
                warns,
            ),
            0,
            LineType::Solid,
        );
        let lwd = opt_f64(Self::arg_by_tag(args, "lwd"), def_lwd, warns).max(0.1);
        let (bx, by, bw, bh) = match which.trim().to_ascii_lowercase().as_str() {
            "plot" => (vp.left_pt, vp.top_pt, vp.width_pt, vp.height_pt),
            "figure" => (
                fig[0] * w_pt,
                (1.0 - fig[3]) * h_pt,
                (fig[1] - fig[0]) * w_pt,
                (fig[3] - fig[2]) * h_pt,
            ),
            "inner" | "outer" => (0.0, 0.0, w_pt, h_pt),
            other => {
                return Err(rt_err(format!("invalid 'which' ('{other}') in box()")));
            }
        };

        let tl = (bx, by);
        let tr = (bx + bw, by);
        let br = (bx + bw, by + bh);
        let bl = (bx, by + bh);
        let prim = match bty {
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
        };
        self.push_prim_open(prim);
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `graphics::grid(nx = NULL, ny = nx, col = "lightgray", lty = "dotted", lwd = 1)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates `E1501` or color errors.
    fn eval_base_grid_lines(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let vp = self.prepare_base_viewport_and_clip("grid", false)?;
        let pal = self.graphics_mgr.palette.clone();
        let def_gray = ColorRgba8::rgb(211, 211, 211);
        let col = slice_get(
            &colors_or_default(
                Self::arg_by_tag_or_pos(args, "col", 2),
                &pal,
                def_gray,
                warns,
            ),
            0,
            def_gray,
        );
        let lty = slice_get(
            &ltys_or_default(
                Self::arg_by_tag_or_pos(args, "lty", 3),
                LineType::Dotted,
                warns,
            ),
            0,
            LineType::Dotted,
        );
        let lwd = opt_f64(Self::arg_by_tag_or_pos(args, "lwd", 4), 1.0, warns).max(0.1);

        let resolve_grid_positions = |arg_opt: Option<&RVal>,
                                      scale: [f64; 2],
                                      is_log: bool,
                                      w: &mut Vec<&'static str>|
         -> Vec<f64> {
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
            let n_opt = as_r_int_vec(v, w)
                .first()
                .copied()
                .and_then(RInteger::to_finite_i32);
            let Some(n_cells) = n_opt.filter(|&k| k > 0) else {
                return Vec::new();
            };
            let nf = f64::from(n_cells);
            let mut out = Vec::new();
            for k in 1..n_cells {
                let t = scale[0] + (f64::from(k) / nf) * (scale[1] - scale[0]);
                out.push(if is_log { 10.0_f64.powf(t) } else { t });
            }
            out
        };

        let nx_arg = Self::arg_by_tag_or_pos(args, "nx", 0);
        let ny_arg = Self::arg_by_tag_or_pos(args, "ny", 1).or(nx_arg);
        let xs = resolve_grid_positions(nx_arg, vp.xscale, vp.xlog, warns);
        let ys = resolve_grid_positions(ny_arg, vp.yscale, vp.ylog, warns);

        let ps_snap = self.active_par_snapshot();
        let (lend, ljoin) = (ps_snap.lend, ps_snap.ljoin);
        for xv in xs {
            let px = vp.native_x_to_pt(xv);
            if px.is_finite() {
                self.push_prim_open(ScenePrimitive::Polyline {
                    points: vec![(px, vp.top_pt), (px, vp.top_pt + vp.height_pt)],
                    stroke: col,
                    lwd,
                    lty,
                    lend,
                    ljoin,
                });
            }
        }
        for yv in ys {
            let py = vp.native_y_to_pt(yv);
            if py.is_finite() {
                self.push_prim_open(ScenePrimitive::Polyline {
                    points: vec![(vp.left_pt, py), (vp.left_pt + vp.width_pt, py)],
                    stroke: col,
                    lwd,
                    lty,
                    lend,
                    ljoin,
                });
            }
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `graphics::legend(x, y = NULL, legend, fill = NULL, col, border = "black", lty, lwd, pch, bty = "o", ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `list(rect = list(w, h, left, top), text = list(x, y))`.
    ///
    /// # Errors
    /// Propagates `E1501` or missing `legend` errors.
    #[allow(clippy::too_many_lines)]
    fn eval_base_legend(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let vp = self.prepare_base_viewport_and_clip("legend", false)?;
        let x_arg = Self::arg_by_tag_or_pos(args, "x", 0)
            .ok_or_else(|| rt_err("argument 'x' is missing in legend()"))?;
        let y_opt = Self::arg_by_tag_or_pos(args, "y", 1).and_then(non_null_arg_ref);
        let legend_arg = Self::arg_by_tag(args, "legend").or_else(|| {
            if x_arg.typeof_str() == "character" && y_opt.is_some() {
                y_opt
            } else {
                Self::arg_by_tag_or_pos(args, "legend", 2)
            }
        });
        let labels = parse_labels_rval(legend_arg);
        if labels.is_empty() {
            return Err(rt_err("'legend' is missing with no default"));
        }

        let (ps, def_cex, fg, def_bg, family, lend, ljoin) = {
            let ps_snap = self.active_par_snapshot();
            (
                ps_snap.ps,
                ps_snap.cex,
                ps_snap.fg,
                ps_snap.bg,
                ps_snap.family.clone(),
                ps_snap.lend,
                ps_snap.ljoin,
            )
        };
        let cex = opt_f64(Self::arg_by_tag(args, "cex"), 1.0, warns).max(0.1) * def_cex;
        let font_sz = ps * cex;
        let row_h = 1.35 * font_sz;
        let swatch_w = 1.8 * font_sz;
        let pad = 0.6 * font_sz;
        let max_txt_w = labels
            .iter()
            .map(|l| match l {
                PlotLabel::Text(s) => measure_text_width_pt(s, font_sz, FontFace::Plain, &family),
                PlotLabel::Math(m) => rook_rt::layout_math_expr(m, font_sz).width_pt,
            })
            .fold(font_sz, f64::max);
        let box_w_pt = 2.0 * pad + swatch_w + 0.5 * font_sz + max_txt_w;
        let box_h_pt = 2.0 * pad + usize_to_pt_f64(labels.len()) * row_h;
        let inset = opt_f64(Self::arg_by_tag(args, "inset"), 0.02, warns).clamp(0.0, 0.45);

        let (left_pt, top_pt) = if x_arg.typeof_str() == "character" {
            let kw = opt_str(Some(x_arg), "topright").to_ascii_lowercase();
            let ix = inset * vp.width_pt;
            let iy = inset * vp.height_pt;
            let lx = if kw.contains("left") {
                vp.left_pt + ix
            } else if kw.contains("right") {
                (vp.left_pt + vp.width_pt - ix - box_w_pt).max(vp.left_pt)
            } else {
                vp.left_pt + 0.5 * (vp.width_pt - box_w_pt)
            };
            let ty = if kw.contains("top") {
                vp.top_pt + iy
            } else if kw.contains("bottom") {
                (vp.top_pt + vp.height_pt - iy - box_h_pt).max(vp.top_pt)
            } else {
                vp.top_pt + 0.5 * (vp.height_pt - box_h_pt)
            };
            (lx, ty)
        } else {
            let (xs, ys) = extract_xy_coords(x_arg, y_opt, warns);
            (
                vp.native_x_to_pt(slice_get(&xs, 0, vp.xscale[0])),
                vp.native_y_to_pt(slice_get(&ys, 0, vp.yscale[1])),
            )
        };

        let pal = self.graphics_mgr.palette.clone();
        let bty = opt_str(Self::arg_by_tag(args, "bty"), "o");
        let box_bg = slice_get(
            &colors_or_default(
                Self::arg_by_tag(args, "bg"),
                &pal,
                if def_bg.is_transparent() {
                    ColorRgba8::WHITE
                } else {
                    def_bg
                },
                warns,
            ),
            0,
            ColorRgba8::WHITE,
        );
        let cols = colors_or_default(Self::arg_by_tag(args, "col"), &pal, fg, warns);
        let text_cols = colors_or_default(Self::arg_by_tag(args, "text.col"), &pal, fg, warns);
        let fills_opt = Self::arg_by_tag(args, "fill")
            .and_then(non_null_arg_ref)
            .map(|fv| colors_or_default(Some(fv), &pal, fg, warns));
        let ltys_opt = Self::arg_by_tag(args, "lty")
            .and_then(non_null_arg_ref)
            .map(|lv| ltys_or_default(Some(lv), LineType::Solid, warns));
        let pchs_opt = Self::arg_by_tag(args, "pch")
            .and_then(non_null_arg_ref)
            .map(|pv| parse_pchs_rval(Some(pv), 1, warns));
        let lwd = opt_f64(Self::arg_by_tag(args, "lwd"), 1.0, warns).max(0.1);

        let mut prims = Vec::new();
        if !bty.eq_ignore_ascii_case("n") {
            prims.push(ScenePrimitive::Rect {
                x: left_pt,
                y: top_pt,
                width: box_w_pt,
                height: box_h_pt,
                fill: (!box_bg.is_transparent()).then_some(box_bg),
                stroke: Some(fg),
                lwd: 1.0,
                lty: LineType::Solid,
            });
        }

        let mut text_xs = Vec::with_capacity(labels.len());
        let mut text_ys = Vec::with_capacity(labels.len());
        for (i, lbl) in labels.iter().enumerate() {
            let cy = top_pt + pad + (usize_to_pt_f64(i) + 0.5) * row_h;
            let c = slice_cycle(&cols, i, fg);
            if let Some(ref fvec) = fills_opt {
                let fc = slice_cycle(fvec.as_slice(), i, c);
                prims.push(ScenePrimitive::Rect {
                    x: left_pt + pad,
                    y: cy - 0.35 * font_sz,
                    width: 0.9 * font_sz,
                    height: 0.7 * font_sz,
                    fill: Some(fc),
                    stroke: Some(fg),
                    lwd: 0.8,
                    lty: LineType::Solid,
                });
            }
            if let Some(ref lvec) = ltys_opt {
                let lt = slice_cycle(lvec.as_slice(), i, LineType::Solid);
                if lt != LineType::Blank {
                    prims.push(ScenePrimitive::Polyline {
                        points: vec![(left_pt + pad, cy), (left_pt + pad + swatch_w, cy)],
                        stroke: c,
                        lwd,
                        lty: lt,
                        lend,
                        ljoin,
                    });
                }
            }
            if let Some(ref pvec) = pchs_opt {
                emit_pch_symbol(
                    &mut prims,
                    left_pt + pad + 0.5 * swatch_w,
                    cy,
                    slice_cycle(pvec.as_slice(), i, 1),
                    0.28 * font_sz,
                    c,
                    box_bg,
                    lwd,
                );
            }
            let tx_pt = left_pt + pad + swatch_w + 0.45 * font_sz;
            prims.push(build_label_primitive(
                tx_pt,
                cy,
                lbl,
                slice_cycle(&text_cols, i, fg),
                font_sz,
                FontFace::Plain,
                &family,
                0.0,
                0.5,
                0.0,
            ));
            let ux = vp.xscale[0]
                + ((tx_pt - vp.left_pt) / vp.width_pt.max(1.0)) * (vp.xscale[1] - vp.xscale[0]);
            let uy = vp.yscale[1]
                - ((cy - vp.top_pt) / vp.height_pt.max(1.0)) * (vp.yscale[1] - vp.yscale[0]);
            text_xs.push(RDouble::from_f64(ux));
            text_ys.push(RDouble::from_f64(uy));
        }

        self.record_prims_on_open_page(prims);

        let ux_left = vp.xscale[0]
            + ((left_pt - vp.left_pt) / vp.width_pt.max(1.0)) * (vp.xscale[1] - vp.xscale[0]);
        let uy_top = vp.yscale[1]
            - ((top_pt - vp.top_pt) / vp.height_pt.max(1.0)) * (vp.yscale[1] - vp.yscale[0]);
        let uw = (box_w_pt / vp.width_pt.max(1.0)) * (vp.xscale[1] - vp.xscale[0]).abs();
        let uh = (box_h_pt / vp.height_pt.max(1.0)) * (vp.yscale[1] - vp.yscale[0]).abs();

        let rect_list = RVal::List(Rc::new(ListBox {
            elems: vec![
                scalar_f64(uw),
                scalar_f64(uh),
                scalar_f64(ux_left),
                scalar_f64(uy_top),
            ],
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(vec![
                    Some("w".to_owned()),
                    Some("h".to_owned()),
                    Some("left".to_owned()),
                    Some("top".to_owned()),
                ]),
                ..RAttrs::default()
            },
        }));
        let text_list = RVal::List(Rc::new(ListBox {
            elems: vec![RVal::dbl_vec(text_xs), RVal::dbl_vec(text_ys)],
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(vec![Some("x".to_owned()), Some("y".to_owned())]),
                ..RAttrs::default()
            },
        }));
        Ok(EvalOutput::invis(RVal::List(Rc::new(ListBox {
            elems: vec![rect_list, text_list],
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(vec![Some("rect".to_owned()), Some("text".to_owned())]),
                ..RAttrs::default()
            },
        }))))
    }

    /// Unpacks an `"raster"` / matrix / 3D array [`RVal`] into `(rows, cols, row_major_rgba8)`.
    ///
    /// # Arguments
    /// * `img_val` - Image R value.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// `(rows, cols, rgba_bytes)` tuple.
    ///
    /// # Errors
    /// Propagates color or coercion errors.
    fn decode_rval_to_rgba_grid(
        &self,
        img_val: &RVal,
        warns: &mut Vec<&'static str>,
    ) -> RookResult<(usize, usize, Vec<u8>)> {
        let ras_out =
            self.eval_grdevices_as_raster(&[(Some("x".to_owned()), img_val.clone())], warns)?;
        let ras = ras_out.value;
        let fb_dims = vec![1, rval_len(&ras).max(1)];
        let dims = ras.attrs().and_then(|a| a.dim.clone()).unwrap_or(fb_dims);
        let rows: usize = slice_get(&dims, 0, 1).max(1);
        let cols: usize = slice_get(&dims, 1, 1).max(1);
        let hexes = as_chr_vec(&ras);
        let mut rgba = Vec::with_capacity(rows.saturating_mul(cols).saturating_mul(4));
        for idx in 0..rows.saturating_mul(cols) {
            let s = hexes
                .get(idx)
                .and_then(|o| o.as_deref())
                .unwrap_or("transparent");
            let c = ColorRgba8::parse_color_spec(s, &self.graphics_mgr.palette)
                .unwrap_or(ColorRgba8::TRANSPARENT);
            rgba.extend_from_slice(&[c.r, c.g, c.b, c.a]);
        }
        Ok((rows, cols, rgba))
    }

    /// Evaluates `graphics::rasterImage(image, xleft, ybottom, xright, ytop, angle = 0, interpolate = TRUE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates `E1501` or image conversion errors.
    fn eval_base_raster_image(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let vp = self.prepare_base_viewport_and_clip("rasterImage", false)?;
        let img = Self::arg_by_tag_or_pos(args, "image", 0).unwrap_or(&RVal::Null);
        let (rows, cols, rgba) = self.decode_rval_to_rgba_grid(img, warns)?;
        let xl = opt_f64(Self::arg_by_tag_or_pos(args, "xleft", 1), 0.0, warns);
        let yb = opt_f64(Self::arg_by_tag_or_pos(args, "ybottom", 2), 0.0, warns);
        let xr = opt_f64(Self::arg_by_tag_or_pos(args, "xright", 3), 1.0, warns);
        let yt = opt_f64(Self::arg_by_tag_or_pos(args, "ytop", 4), 1.0, warns);
        let interp = opt_bool(
            Self::arg_by_tag_or_pos(args, "interpolate", 6),
            true,
            "interpolate",
        );
        let px0 = vp.native_x_to_pt(xl);
        let px1 = vp.native_x_to_pt(xr);
        let py0 = vp.native_y_to_pt(yb);
        let py1 = vp.native_y_to_pt(yt);
        self.push_prim_open(ScenePrimitive::RasterRgba {
            x: px0.min(px1),
            y: py0.min(py1),
            width: (px1 - px0).abs(),
            height: (py1 - py0).abs(),
            cols,
            rows,
            rgba,
            interpolate: interp,
        });
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `graphics::strwidth(s, units = "user", cex = NULL, font = NULL)` and `strheight(...)`.
    ///
    /// # Arguments
    /// * `is_width` - `true` for `strwidth`, `false` for `strheight`.
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Numeric vector of measured string widths or heights.
    ///
    /// # Errors
    /// Propagates invalid `units` errors.
    fn eval_base_str_measure(
        &mut self,
        is_width: bool,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        self.ensure_open_graphics_device();
        let labels = parse_labels_rval(Self::arg_by_tag_or_pos(args, "s", 0));
        let units = opt_str(Self::arg_by_tag_or_pos(args, "units", 1), "user");
        let (dev_w, dev_h) = self.graphics_mgr.dev_size_pt();
        let ps_snap = self.active_par_snapshot();
        let vp = ViewportTransform::from_base_par(dev_w, dev_h, &ps_snap)?;
        let cex =
            opt_f64(Self::arg_by_tag_or_pos(args, "cex", 2), 1.0, warns).max(0.05) * ps_snap.cex;
        let face = Self::arg_by_tag_or_pos(args, "font", 3)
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
                    PlotLabel::Math(m) => rook_rt::layout_math_expr(m, font_sz).width_pt,
                }
            } else {
                match lbl {
                    PlotLabel::Text(_) => 0.85 * font_sz,
                    PlotLabel::Math(m) => {
                        let b = rook_rt::layout_math_expr(m, font_sz);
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
}

// =============================================================================
// 5. Base `graphics::` Statistical & Multi-Panel Charts (`hist`, `boxplot`, `barplot`, `pie`, `image`, `contour`, `layout`, `split.screen`)
// =============================================================================

/// Unpacked `(x_coords, y_coords, z_col_major, nx, ny)` surface grid for `image()` and `contour()`.
type SurfaceGrid = (Vec<f64>, Vec<f64>, Vec<f64>, usize, usize);

/// Isoline segment endpoint pair `((x0, y0), (x1, y1))` in Marching Squares.
type EdgeSegment = ((f64, f64), (f64, f64));

/// Computes linear-interpolated empirical quantile `q` (`0.0..=1.0`) on a non-empty sorted slice.
///
/// # Arguments
/// * `sorted` - Ascending finite `f64` slice (`!sorted.is_empty()`).
/// * `prob` - Probability in `[0.0, 1.0]`.
///
/// # Returns
/// Interpolated quantile value.
fn sorted_quantile(sorted: &[f64], prob: f64) -> f64 {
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
    let hi_idx = (lo_idx.saturating_add(1)).min(max_i);
    let a = slice_get(sorted, lo_idx, 0.0);
    let b = slice_get(sorted, hi_idx, a);
    a + frac * (b - a)
}

/// Computes nice evenly spaced histogram break boundaries covering `[min_v, max_v]` with `~target_bins` bins.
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
    let k_end = (max_v / step).ceil();
    let mut out = Vec::new();
    let mut k = k_start;
    for _ in 0..256 {
        let mut b = k * step;
        if b.abs() < 1e-12 * step {
            b = 0.0;
        }
        out.push(b);
        if b >= max_v - 1e-12 * step {
            break;
        }
        k += 1.0;
    }
    let _ = k_end;
    out
}

impl Vm {
    /// Evaluates `graphics::hist(x, breaks = "Sturges", freq = NULL, probability = !freq, right = TRUE, ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// S3 `"histogram"` list (invisible when `plot = TRUE`, visible when `plot = FALSE`).
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on empty `x` or invalid non-increasing/non-spanning `breaks`.
    #[allow(clippy::too_many_lines)]
    fn eval_base_hist(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let x_val = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let mut xs: Vec<f64> = as_r_dbl_vec(x_val, warns)
            .into_iter()
            .map(RDouble::to_f64)
            .filter(|v| v.is_finite())
            .collect();
        if xs.is_empty() {
            return Err(rt_err("invalid number of 'x' observations in hist()"));
        }
        xs.sort_by(f64::total_cmp);
        let min_x = slice_get(&xs, 0, 0.0);
        let max_x = slice_get(&xs, xs.len().saturating_sub(1), min_x);
        let n_f = usize_to_pt_f64(xs.len());

        let breaks_arg = Self::arg_by_tag_or_pos(args, "breaks", 1);
        let breaks: Vec<f64> = match breaks_arg.and_then(non_null_arg_ref) {
            None => {
                let k = (n_f.log2().ceil() + 1.0).max(1.0);
                let kb = (1_usize..=128)
                    .find(|&u| usize_to_pt_f64(u) >= k)
                    .unwrap_or(128);
                compute_hist_breaks(min_x, max_x, kb)
            }
            Some(bv) if bv.typeof_str() == "character" => {
                let alg = opt_str(Some(bv), "Sturges").to_ascii_lowercase();
                let k_est = match alg.as_str() {
                    "sturges" => (n_f.log2().ceil() + 1.0).max(1.0),
                    "fd" | "freedman-diaconis" => {
                        let iqr =
                            (sorted_quantile(&xs, 0.75) - sorted_quantile(&xs, 0.25)).max(1e-9);
                        let h = 2.0 * iqr / n_f.cbrt();
                        ((max_x - min_x) / h).ceil().max(1.0)
                    }
                    "scott" => {
                        let mean = xs.iter().copied().sum::<f64>() / n_f;
                        let var = xs.iter().map(|&v| (v - mean) * (v - mean)).sum::<f64>()
                            / (n_f - 1.0).max(1.0);
                        let h = (3.49 * var.sqrt().max(1e-9)) / n_f.cbrt();
                        ((max_x - min_x) / h).ceil().max(1.0)
                    }
                    other => {
                        return Err(rt_err(format!("unknown hist() breaks algorithm '{other}'")));
                    }
                };
                let kb = (1_usize..=128)
                    .find(|&u| usize_to_pt_f64(u) >= k_est)
                    .unwrap_or(128);
                compute_hist_breaks(min_x, max_x, kb)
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
                    compute_hist_breaks(min_x, max_x, kb)
                } else {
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
                    dbls
                }
            }
        };

        let right = opt_bool(Self::arg_by_tag_or_pos(args, "right", 4), true, "right");
        let n_bins = breaks.len().saturating_sub(1);
        let mut counts = vec![0_i32; n_bins];
        for &v in &xs {
            for (b_idx, c_slot) in counts.iter_mut().enumerate() {
                let hi = slice_get(&breaks, b_idx.saturating_add(1), f64::INFINITY);
                let is_last = b_idx.saturating_add(1) == n_bins;
                let hit = is_last || if right { v <= hi } else { v < hi };
                if hit {
                    *c_slot = c_slot.saturating_add(1);
                    break;
                }
            }
        }

        let mut widths = Vec::with_capacity(n_bins);
        let mut mids = Vec::with_capacity(n_bins);
        let mut density = Vec::with_capacity(n_bins);
        for b_idx in 0..n_bins {
            let lo = slice_get(&breaks, b_idx, 0.0);
            let hi = slice_get(&breaks, b_idx.saturating_add(1), lo + 1.0);
            let w = (hi - lo).max(1e-12);
            widths.push(w);
            mids.push(f64::midpoint(lo, hi));
            let c_f = f64::from(slice_get(&counts, b_idx, 0));
            density.push(c_f / (n_f * w));
        }
        let first_w = slice_get(&widths, 0, 1.0);
        let equidist = widths
            .iter()
            .all(|&w| (w - first_w).abs() <= 1e-6 * first_w);

        let freq = Self::arg_by_tag_or_pos(args, "freq", 2)
            .and_then(non_null_arg_ref)
            .map_or_else(
                || {
                    Self::arg_by_tag_or_pos(args, "probability", 3)
                        .and_then(non_null_arg_ref)
                        .map_or(equidist, |pv| !opt_bool(Some(pv), !equidist, "probability"))
                },
                |fv| opt_bool(Some(fv), equidist, "freq"),
            );

        let do_plot = opt_bool(Self::arg_by_tag(args, "plot"), true, "plot");
        if do_plot {
            self.begin_auto_base_plot();
            let heights: Vec<f64> = if freq {
                counts.iter().map(|&c| f64::from(c)).collect()
            } else {
                density.clone()
            };
            let max_h = heights.iter().copied().fold(1.0_f64, f64::max);
            let xlim = opt_range2(
                Self::arg_by_tag(args, "xlim"),
                [
                    slice_get(&breaks, 0, min_x),
                    slice_get(&breaks, n_bins, max_x),
                ],
                warns,
            );
            let ylim = opt_range2(Self::arg_by_tag(args, "ylim"), [0.0, max_h * 1.05], warns);
            let vp = self.setup_auto_linear_window_and_vp(xlim, ylim, None, false);
            let pal = self.graphics_mgr.palette.clone();
            let def_fill = ColorRgba8::rgb(211, 211, 211);
            let fills = colors_or_default(Self::arg_by_tag(args, "col"), &pal, def_fill, warns);
            let borders = colors_or_default(
                Self::arg_by_tag(args, "border"),
                &pal,
                ColorRgba8::BLACK,
                warns,
            );
            for b_idx in 0..n_bins {
                let x0 = vp.native_x_to_pt(slice_get(&breaks, b_idx, 0.0));
                let x1 = vp.native_x_to_pt(slice_get(&breaks, b_idx.saturating_add(1), 1.0));
                let y0 = vp.native_y_to_pt(0.0);
                let y1 = vp.native_y_to_pt(slice_get(&heights, b_idx, 0.0));
                let fc = slice_cycle(&fills, b_idx, def_fill);
                let bc = slice_cycle(&borders, b_idx, ColorRgba8::BLACK);
                self.push_prim_open(ScenePrimitive::Rect {
                    x: x0.min(x1),
                    y: y0.min(y1),
                    width: (x1 - x0).abs(),
                    height: (y1 - y0).abs(),
                    fill: (!fc.is_transparent()).then_some(fc),
                    stroke: (!bc.is_transparent()).then_some(bc),
                    lwd: 1.0,
                    lty: LineType::Solid,
                });
            }
            if opt_bool(Self::arg_by_tag(args, "axes"), true, "axes") {
                let _ = self.eval_base_axis(
                    &[(Some("side".to_owned()), RVal::scalar_int(RInteger::ONE))],
                    warns,
                );
                let _ = self.eval_base_axis(
                    &[(
                        Some("side".to_owned()),
                        RVal::scalar_int(RInteger::from_raw_abi(2)),
                    )],
                    warns,
                );
            }
            let main_val = Self::arg_by_tag(args, "main")
                .cloned()
                .unwrap_or_else(|| RVal::scalar_str("Histogram of x".to_owned()));
            let xlab_val = Self::arg_by_tag(args, "xlab")
                .cloned()
                .unwrap_or_else(|| RVal::scalar_str("x".to_owned()));
            let ylab_val = Self::arg_by_tag(args, "ylab").cloned().unwrap_or_else(|| {
                RVal::scalar_str(if freq { "Frequency" } else { "Density" }.to_owned())
            });
            let _ = self.eval_base_title(
                &[
                    (Some("main".to_owned()), main_val),
                    (Some("xlab".to_owned()), xlab_val),
                    (Some("ylab".to_owned()), ylab_val),
                ],
                warns,
            );
        }

        let hist_obj = RVal::List(Rc::new(ListBox {
            elems: vec![
                RVal::dbl_vec(breaks.into_iter().map(RDouble::from_f64).collect()),
                RVal::int_vec(counts.into_iter().map(RInteger::from_raw_abi).collect()),
                RVal::dbl_vec(density.into_iter().map(RDouble::from_f64).collect()),
                RVal::dbl_vec(mids.into_iter().map(RDouble::from_f64).collect()),
                RVal::scalar_str("x".to_owned()),
                RVal::scalar_bool(equidist),
            ],
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(vec![
                    Some("breaks".to_owned()),
                    Some("counts".to_owned()),
                    Some("density".to_owned()),
                    Some("mids".to_owned()),
                    Some("xname".to_owned()),
                    Some("equidist".to_owned()),
                ]),
                class: Some(vec!["histogram".to_owned()]),
                ..RAttrs::default()
            },
        }));
        Ok(if do_plot {
            EvalOutput::invis(hist_obj)
        } else {
            EvalOutput::vis(hist_obj)
        })
    }

    /// Evaluates `graphics::boxplot.default(x, ..., range = 1.5, names, plot = TRUE, horizontal = FALSE, col, border, main, xlab, ylab)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Boxplot summary list (`stats`, `n`, `conf`, `out`, `group`, `names`).
    #[allow(clippy::too_many_lines)]
    fn eval_base_boxplot(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> EvalOutput {
        let x_val = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let mut groups: Vec<Vec<f64>> = Vec::new();
        let mut group_names: Vec<String> = Vec::new();

        if let RVal::List(lb) = x_val {
            for (idx, elem) in lb.elems.iter().enumerate() {
                let vals: Vec<f64> = as_r_dbl_vec(elem, warns)
                    .into_iter()
                    .map(RDouble::to_f64)
                    .filter(|v| v.is_finite())
                    .collect();
                groups.push(vals);
                let def_nm = idx.saturating_add(1).to_string();
                let nm = lb
                    .attrs
                    .names
                    .as_ref()
                    .and_then(|ns| ns.get(idx))
                    .and_then(Clone::clone)
                    .unwrap_or(def_nm);
                group_names.push(nm);
            }
        } else if let Some(dims) = x_val.attrs().and_then(|a| a.dim.as_ref())
            && dims.len() == 2
        {
            let nr = slice_get(dims, 0, 0);
            let nc = slice_get(dims, 1, 0);
            let flat: Vec<f64> = as_r_dbl_vec(x_val, warns)
                .into_iter()
                .map(RDouble::to_f64)
                .collect();
            for c in 0..nc {
                let col_vals: Vec<f64> = flat
                    .iter()
                    .skip(c.saturating_mul(nr))
                    .take(nr)
                    .copied()
                    .filter(|v| v.is_finite())
                    .collect();
                groups.push(col_vals);
                group_names.push(c.saturating_add(1).to_string());
            }
        } else {
            let vals: Vec<f64> = as_r_dbl_vec(x_val, warns)
                .into_iter()
                .map(RDouble::to_f64)
                .filter(|v| v.is_finite())
                .collect();
            groups.push(vals);
            group_names.push("1".to_owned());
            for (pos_i, (tag_opt, extra_v)) in args.iter().enumerate() {
                if pos_i > 0 && tag_opt.is_none() {
                    let ev: Vec<f64> = as_r_dbl_vec(extra_v, warns)
                        .into_iter()
                        .map(RDouble::to_f64)
                        .filter(|v| v.is_finite())
                        .collect();
                    groups.push(ev);
                    group_names.push(groups.len().to_string());
                }
            }
        }

        if let Some(nv) = Self::arg_by_tag(args, "names").and_then(non_null_arg_ref) {
            let custom_nms = as_chr_vec(nv);
            for (idx, opt_s) in custom_nms.into_iter().enumerate() {
                if let Some(dst) = group_names.get_mut(idx)
                    && let Some(s) = opt_s
                {
                    *dst = s;
                }
            }
        }

        let range_mult = opt_f64(Self::arg_by_tag(args, "range"), 1.5, warns).max(0.0);
        let n_groups = groups.len().max(1);
        let mut stats_col_major: Vec<RDouble> = Vec::with_capacity(n_groups.saturating_mul(5));
        let mut conf_col_major: Vec<RDouble> = Vec::with_capacity(n_groups.saturating_mul(2));
        let mut n_obs_vec: Vec<RDouble> = Vec::with_capacity(n_groups);
        let mut out_vals: Vec<RDouble> = Vec::new();
        let mut out_groups: Vec<RDouble> = Vec::new();
        let mut data_min = f64::INFINITY;
        let mut data_max = f64::NEG_INFINITY;

        for (g_idx, grp) in groups.iter_mut().enumerate() {
            grp.sort_by(f64::total_cmp);
            let n_f = usize_to_pt_f64(grp.len());
            n_obs_vec.push(RDouble::from_f64(n_f));
            if grp.is_empty() {
                for _ in 0..5 {
                    stats_col_major.push(RDouble::NA);
                }
                conf_col_major.push(RDouble::NA);
                conf_col_major.push(RDouble::NA);
                continue;
            }
            let q1 = sorted_quantile(grp, 0.25);
            let med = sorted_quantile(grp, 0.50);
            let q3 = sorted_quantile(grp, 0.75);
            let iqr = q3 - q1;
            let (lo_w, hi_w) = if range_mult <= 0.0 {
                (
                    slice_get(grp, 0, q1),
                    slice_get(grp, grp.len().saturating_sub(1), q3),
                )
            } else {
                let lo_fence = q1 - range_mult * iqr;
                let hi_fence = q3 + range_mult * iqr;
                let lw = grp.iter().copied().find(|&v| v >= lo_fence).unwrap_or(q1);
                let hw = grp
                    .iter()
                    .rev()
                    .copied()
                    .find(|&v| v <= hi_fence)
                    .unwrap_or(q3);
                (lw, hw)
            };
            for &v in grp.iter() {
                data_min = data_min.min(v);
                data_max = data_max.max(v);
                if v < lo_w - 1e-12 || v > hi_w + 1e-12 {
                    out_vals.push(RDouble::from_f64(v));
                    out_groups.push(RDouble::from_f64(usize_to_pt_f64(g_idx.saturating_add(1))));
                }
            }
            for sv in [lo_w, q1, med, q3, hi_w] {
                stats_col_major.push(RDouble::from_f64(sv));
            }
            let notch_delta = 1.58 * iqr / n_f.max(1.0).sqrt();
            conf_col_major.push(RDouble::from_f64(med - notch_delta));
            conf_col_major.push(RDouble::from_f64(med + notch_delta));
        }

        let do_plot = opt_bool(Self::arg_by_tag(args, "plot"), true, "plot");
        let horiz = opt_bool(Self::arg_by_tag(args, "horizontal"), false, "horizontal");
        if do_plot {
            self.begin_auto_base_plot();
            if !data_min.is_finite() {
                data_min = 0.0;
                data_max = 1.0;
            }
            let grp_lim = [0.5, usize_to_pt_f64(n_groups) + 0.5];
            let val_lim = if (data_max - data_min).abs() <= 1e-12 {
                [data_min - 1.0, data_max + 1.0]
            } else {
                [data_min, data_max]
            };
            let (xlim, ylim) = if horiz {
                (val_lim, grp_lim)
            } else {
                (grp_lim, val_lim)
            };
            let vp = self.setup_auto_linear_window_and_vp(xlim, ylim, None, false);
            let pal = self.graphics_mgr.palette.clone();
            let def_fill = ColorRgba8::rgb(211, 211, 211);
            let fills = colors_or_default(Self::arg_by_tag(args, "col"), &pal, def_fill, warns);
            let borders = colors_or_default(
                Self::arg_by_tag(args, "border"),
                &pal,
                ColorRgba8::BLACK,
                warns,
            );

            let mut prims = Vec::new();
            let hw = 0.28_f64;
            for g_idx in 0..n_groups {
                let base = g_idx.saturating_mul(5);
                let lo_w = slice_get(&stats_col_major, base, RDouble::NA).to_f64();
                let q1 = slice_get(&stats_col_major, base.saturating_add(1), RDouble::NA).to_f64();
                let med = slice_get(&stats_col_major, base.saturating_add(2), RDouble::NA).to_f64();
                let q3 = slice_get(&stats_col_major, base.saturating_add(3), RDouble::NA).to_f64();
                let hi_w =
                    slice_get(&stats_col_major, base.saturating_add(4), RDouble::NA).to_f64();
                if !med.is_finite() {
                    continue;
                }
                let center = usize_to_pt_f64(g_idx.saturating_add(1));
                let fc = slice_cycle(&fills, g_idx, def_fill);
                let bc = slice_cycle(&borders, g_idx, ColorRgba8::BLACK);
                let map_pt = |g_coord: f64, v_coord: f64| -> (f64, f64) {
                    if horiz {
                        (vp.native_x_to_pt(v_coord), vp.native_y_to_pt(g_coord))
                    } else {
                        (vp.native_x_to_pt(g_coord), vp.native_y_to_pt(v_coord))
                    }
                };
                let (bx0, by0) = map_pt(center - hw, q1);
                let (bx1, by1) = map_pt(center + hw, q3);
                prims.push(ScenePrimitive::Rect {
                    x: bx0.min(bx1),
                    y: by0.min(by1),
                    width: (bx1 - bx0).abs(),
                    height: (by1 - by0).abs(),
                    fill: (!fc.is_transparent()).then_some(fc),
                    stroke: Some(bc),
                    lwd: 1.0,
                    lty: LineType::Solid,
                });
                prims.push(ScenePrimitive::Polyline {
                    points: vec![map_pt(center - hw, med), map_pt(center + hw, med)],
                    stroke: bc,
                    lwd: 2.4,
                    lty: LineType::Solid,
                    lend: LineEnd::Butt,
                    ljoin: LineJoin::Mitre,
                });
                prims.push(ScenePrimitive::Polyline {
                    points: vec![map_pt(center, lo_w), map_pt(center, q1)],
                    stroke: bc,
                    lwd: 1.0,
                    lty: LineType::Dashed,
                    lend: LineEnd::Round,
                    ljoin: LineJoin::Round,
                });
                prims.push(ScenePrimitive::Polyline {
                    points: vec![map_pt(center, q3), map_pt(center, hi_w)],
                    stroke: bc,
                    lwd: 1.0,
                    lty: LineType::Dashed,
                    lend: LineEnd::Round,
                    ljoin: LineJoin::Round,
                });
                prims.push(ScenePrimitive::Polyline {
                    points: vec![
                        map_pt(center - 0.5 * hw, lo_w),
                        map_pt(center + 0.5 * hw, lo_w),
                    ],
                    stroke: bc,
                    lwd: 1.0,
                    lty: LineType::Solid,
                    lend: LineEnd::Round,
                    ljoin: LineJoin::Round,
                });
                prims.push(ScenePrimitive::Polyline {
                    points: vec![
                        map_pt(center - 0.5 * hw, hi_w),
                        map_pt(center + 0.5 * hw, hi_w),
                    ],
                    stroke: bc,
                    lwd: 1.0,
                    lty: LineType::Solid,
                    lend: LineEnd::Round,
                    ljoin: LineJoin::Round,
                });
            }
            for (&ov, &og) in out_vals.iter().zip(out_groups.iter()) {
                let (ox, oy) = if horiz {
                    (
                        vp.native_x_to_pt(ov.to_f64()),
                        vp.native_y_to_pt(og.to_f64()),
                    )
                } else {
                    (
                        vp.native_x_to_pt(og.to_f64()),
                        vp.native_y_to_pt(ov.to_f64()),
                    )
                };
                emit_pch_symbol(
                    &mut prims,
                    ox,
                    oy,
                    1,
                    3.2,
                    ColorRgba8::BLACK,
                    ColorRgba8::TRANSPARENT,
                    1.0,
                );
            }
            self.record_prims_on_open_page(prims);

            let at_vals = RVal::dbl_vec(
                (1..=n_groups)
                    .map(|i| RDouble::from_f64(usize_to_pt_f64(i)))
                    .collect(),
            );
            let lbl_vals = RVal::chr_vec(group_names.iter().cloned().map(Some).collect());
            let cat_side = if horiz { 2 } else { 1 };
            let num_side = if horiz { 1 } else { 2 };
            let _ = self.eval_base_axis(
                &[
                    (
                        Some("side".to_owned()),
                        RVal::scalar_int(RInteger::from_raw_abi(cat_side)),
                    ),
                    (Some("at".to_owned()), at_vals),
                    (Some("labels".to_owned()), lbl_vals),
                ],
                warns,
            );
            let _ = self.eval_base_axis(
                &[(
                    Some("side".to_owned()),
                    RVal::scalar_int(RInteger::from_raw_abi(num_side)),
                )],
                warns,
            );
            let _ = self.eval_base_box(&[], warns);
            let mut t_args = Vec::new();
            for k in ["main", "xlab", "ylab"] {
                if let Some(v) = Self::arg_by_tag(args, k) {
                    t_args.push((Some(k.to_owned()), v.clone()));
                }
            }
            if !t_args.is_empty() {
                let _ = self.eval_base_title(&t_args, warns);
            }
        }

        let stats_mat = RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Double(stats_col_major),
            RAttrs {
                dim: Some(vec![5, n_groups]),
                ..RAttrs::default()
            },
        )));
        let conf_mat = RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Double(conf_col_major),
            RAttrs {
                dim: Some(vec![2, n_groups]),
                ..RAttrs::default()
            },
        )));
        let res = RVal::List(Rc::new(ListBox {
            elems: vec![
                stats_mat,
                RVal::dbl_vec(n_obs_vec),
                conf_mat,
                RVal::dbl_vec(out_vals),
                RVal::dbl_vec(out_groups),
                RVal::chr_vec(group_names.into_iter().map(Some).collect()),
            ],
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(vec![
                    Some("stats".to_owned()),
                    Some("n".to_owned()),
                    Some("conf".to_owned()),
                    Some("out".to_owned()),
                    Some("group".to_owned()),
                    Some("names".to_owned()),
                ]),
                ..RAttrs::default()
            },
        }));
        if do_plot {
            EvalOutput::invis(res)
        } else {
            EvalOutput::vis(res)
        }
    }

    /// Evaluates `graphics::barplot(height, width = 1, space = NULL, names.arg = NULL, beside = FALSE, horiz = FALSE, ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible numeric vector or matrix of bar midpoint coordinates.
    ///
    /// # Errors
    /// Propagates coercion or device errors.
    #[allow(clippy::too_many_lines)]
    fn eval_base_barplot(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let h_arg = Self::arg_by_tag_or_pos(args, "height", 0).unwrap_or(&RVal::Null);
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
        let beside = opt_bool(Self::arg_by_tag_or_pos(args, "beside", 4), false, "beside");
        let horiz = opt_bool(Self::arg_by_tag_or_pos(args, "horiz", 5), false, "horiz");
        let bar_w = opt_f64(Self::arg_by_tag_or_pos(args, "width", 1), 1.0, warns).max(0.05);
        let space = opt_f64(Self::arg_by_tag_or_pos(args, "space", 2), 0.2, warns).max(0.0);

        let mut bar_rects: Vec<(f64, f64, f64, f64, usize)> = Vec::new();
        let mut mids: Vec<f64> = Vec::new();
        let mut group_centers: Vec<f64> = Vec::with_capacity(nc);
        let mut cursor = 0.0_f64;
        let mut val_min = 0.0_f64;
        let mut val_max = 0.0_f64;

        if !is_mat || !beside {
            for c in 0..nc {
                cursor += space * bar_w;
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
                        slice_get(&vals, r.saturating_add(c.saturating_mul(nr)), 0.0)
                    } else {
                        slice_get(&vals, c, 0.0)
                    };
                    if h_val >= 0.0 {
                        let y0 = pos_acc;
                        pos_acc += h_val;
                        val_max = val_max.max(pos_acc);
                        bar_rects.push((left, right, y0, pos_acc, if is_mat { r } else { c }));
                    } else {
                        let y0 = neg_acc;
                        neg_acc += h_val;
                        val_min = val_min.min(neg_acc);
                        bar_rects.push((left, right, neg_acc, y0, if is_mat { r } else { c }));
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
                    let h_val = slice_get(&vals, r.saturating_add(c.saturating_mul(nr)), 0.0);
                    val_min = val_min.min(h_val);
                    val_max = val_max.max(h_val);
                    bar_rects.push((left, right, h_val.min(0.0), h_val.max(0.0), r));
                }
                group_centers.push(f64::midpoint(grp_start, cursor));
            }
        }

        let do_plot = opt_bool(Self::arg_by_tag(args, "plot"), true, "plot");
        if do_plot {
            self.begin_auto_base_plot();
            if (val_max - val_min).abs() <= 1e-12 {
                val_max = val_min + 1.0;
            }
            let cat_lim = [0.0, cursor + space * bar_w];
            let num_lim = [val_min, val_max * 1.04];
            let (def_xlim, def_ylim) = if horiz {
                (num_lim, cat_lim)
            } else {
                (cat_lim, num_lim)
            };
            let xlim = opt_range2(Self::arg_by_tag(args, "xlim"), def_xlim, warns);
            let ylim = opt_range2(Self::arg_by_tag(args, "ylim"), def_ylim, warns);
            let vp = self.setup_auto_linear_window_and_vp(xlim, ylim, None, false);

            let pal = self.graphics_mgr.palette.clone();
            let def_cols: Vec<ColorRgba8> = (0..nr.max(1))
                .map(|i| {
                    let lvl = if nr <= 1 {
                        0.75
                    } else {
                        0.3 + 0.6 * (usize_to_pt_f64(i) / usize_to_pt_f64(nr.saturating_sub(1)))
                    };
                    ColorRgba8::from_gray_unit(lvl, None).unwrap_or(ColorRgba8::rgb(190, 190, 190))
                })
                .collect();
            let fills = Self::arg_by_tag(args, "col")
                .and_then(non_null_arg_ref)
                .map_or(def_cols, |cv| {
                    colors_or_default(Some(cv), &pal, ColorRgba8::rgb(190, 190, 190), warns)
                });
            let border = slice_get(
                &colors_or_default(
                    Self::arg_by_tag(args, "border"),
                    &pal,
                    ColorRgba8::BLACK,
                    warns,
                ),
                0,
                ColorRgba8::BLACK,
            );

            for (c0, c1, v0, v1, col_idx) in bar_rects {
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
                self.push_prim_open(ScenePrimitive::Rect {
                    x: px0.min(px1),
                    y: py0.min(py1),
                    width: (px1 - px0).abs(),
                    height: (py1 - py0).abs(),
                    fill: (!fc.is_transparent()).then_some(fc),
                    stroke: (!border.is_transparent()).then_some(border),
                    lwd: 1.0,
                    lty: LineType::Solid,
                });
            }

            let names_arg = Self::arg_by_tag_or_pos(args, "names.arg", 3)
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
                let _ = self.eval_base_axis(
                    &[
                        (
                            Some("side".to_owned()),
                            RVal::scalar_int(RInteger::from_raw_abi(cat_side)),
                        ),
                        (
                            Some("at".to_owned()),
                            RVal::dbl_vec(
                                group_centers.into_iter().map(RDouble::from_f64).collect(),
                            ),
                        ),
                        (Some("labels".to_owned()), nv),
                        (Some("tick".to_owned()), RVal::scalar_bool(false)),
                    ],
                    warns,
                );
            }
            if opt_bool(Self::arg_by_tag(args, "axes"), true, "axes") {
                let num_side = if horiz { 1 } else { 2 };
                let _ = self.eval_base_axis(
                    &[(
                        Some("side".to_owned()),
                        RVal::scalar_int(RInteger::from_raw_abi(num_side)),
                    )],
                    warns,
                );
            }
            let mut t_args = Vec::new();
            for k in ["main", "xlab", "ylab"] {
                if let Some(v) = Self::arg_by_tag(args, k) {
                    t_args.push((Some(k.to_owned()), v.clone()));
                }
            }
            if !t_args.is_empty() {
                let _ = self.eval_base_title(&t_args, warns);
            }
        }

        let mids_dbl: Vec<RDouble> = mids.into_iter().map(RDouble::from_f64).collect();
        let mids_rval = if is_mat && beside {
            RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Double(mids_dbl),
                RAttrs {
                    dim: Some(vec![nr, nc]),
                    ..RAttrs::default()
                },
            )))
        } else {
            RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Double(mids_dbl),
                RAttrs {
                    dim: Some(vec![nc, 1]),
                    ..RAttrs::default()
                },
            )))
        };
        Ok(EvalOutput::invis(mids_rval))
    }

    /// Evaluates `graphics::pie(x, labels = names(x), edges = 200, radius = 0.8, clockwise = FALSE, init.angle = ..., col = NULL, border = NULL, main = NULL)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `x` values are non-positive.
    #[allow(clippy::too_many_lines)]
    fn eval_base_pie(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let x_arg = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let vals: Vec<f64> = as_r_dbl_vec(x_arg, warns)
            .into_iter()
            .map(RDouble::to_f64)
            .collect();
        if vals.is_empty() || vals.iter().any(|&v| !v.is_finite() || v <= 0.0) {
            return Err(rt_err("'x' values must be positive in pie()"));
        }
        let total: f64 = vals.iter().copied().sum();
        let mut labels = parse_labels_rval(Self::arg_by_tag_or_pos(args, "labels", 1));
        if labels.is_empty() {
            if let Some(nms) = x_arg.attrs().and_then(|a| a.names.as_ref()) {
                labels = nms
                    .iter()
                    .enumerate()
                    .map(|(i, opt)| {
                        let def_lbl = i.saturating_add(1).to_string();
                        PlotLabel::Text(opt.clone().unwrap_or(def_lbl))
                    })
                    .collect();
            } else {
                labels = (1..=vals.len())
                    .map(|i| PlotLabel::Text(i.to_string()))
                    .collect();
            }
        }
        let radius =
            opt_f64(Self::arg_by_tag_or_pos(args, "radius", 3), 0.8, warns).clamp(0.1, 1.0);
        let clockwise = opt_bool(
            Self::arg_by_tag_or_pos(args, "clockwise", 4),
            false,
            "clockwise",
        );
        let def_init = if clockwise { 90.0 } else { 0.0 };
        let init_deg = opt_f64(
            Self::arg_by_tag_or_pos(args, "init.angle", 5),
            def_init,
            warns,
        );

        self.begin_auto_base_plot();
        let vp = self.setup_auto_linear_window_and_vp([-1.0, 1.0], [-1.0, 1.0], Some(1.0), true);

        let pal = self.graphics_mgr.palette.clone();
        let fb_pie = vec![ColorRgba8::WHITE];
        let def_pie_cols =
            generate_hcl_colors(vals.len().max(1), "Spectral", None, false).unwrap_or(fb_pie);
        let fills = Self::arg_by_tag(args, "col")
            .and_then(non_null_arg_ref)
            .map_or(def_pie_cols, |cv| {
                colors_or_default(Some(cv), &pal, ColorRgba8::WHITE, warns)
            });
        let border = slice_get(
            &colors_or_default(
                Self::arg_by_tag(args, "border"),
                &pal,
                ColorRgba8::BLACK,
                warns,
            ),
            0,
            ColorRgba8::BLACK,
        );

        let (ps, cex, family) = {
            let ps_snap = self.active_par_snapshot();
            (ps_snap.ps, ps_snap.cex, ps_snap.family)
        };
        let cx_pt = vp.native_x_to_pt(0.0);
        let cy_pt = vp.native_y_to_pt(0.0);
        let dir = if clockwise { -1.0 } else { 1.0 };
        let mut cur_rad = init_deg.to_radians();

        for (idx, &v) in vals.iter().enumerate() {
            let sweep = dir * 2.0 * core::f64::consts::PI * (v / total);
            let next_rad = cur_rad + sweep;
            let n_arc = (((sweep.abs() / (2.0 * core::f64::consts::PI)) * 96.0).ceil()).max(4.0);
            let n_steps = (4_usize..=128)
                .find(|&u| usize_to_pt_f64(u) >= n_arc)
                .unwrap_or(128);
            let mut ring = Vec::with_capacity(n_steps.saturating_add(2));
            ring.push((cx_pt, cy_pt));
            for s in 0..=n_steps {
                let t = usize_to_pt_f64(s) / usize_to_pt_f64(n_steps);
                let ang = cur_rad + t * sweep;
                ring.push((
                    vp.native_x_to_pt(radius * ang.cos()),
                    vp.native_y_to_pt(radius * ang.sin()),
                ));
            }
            let fc = slice_cycle(&fills, idx, ColorRgba8::WHITE);
            self.push_prim_open(ScenePrimitive::Polygon {
                rings: vec![ring],
                fill: Some(fc),
                stroke: (!border.is_transparent()).then_some(border),
                lwd: 1.0,
                lty: LineType::Solid,
                even_odd: false,
            });

            let mid_ang = cur_rad + 0.5 * sweep;
            let t0 = (
                vp.native_x_to_pt(radius * mid_ang.cos()),
                vp.native_y_to_pt(radius * mid_ang.sin()),
            );
            let t1 = (
                vp.native_x_to_pt(1.05 * radius * mid_ang.cos()),
                vp.native_y_to_pt(1.05 * radius * mid_ang.sin()),
            );
            self.push_prim_open(ScenePrimitive::Polyline {
                points: vec![t0, t1],
                stroke: ColorRgba8::BLACK,
                lwd: 0.8,
                lty: LineType::Solid,
                lend: LineEnd::Round,
                ljoin: LineJoin::Round,
            });
            if let Some(lbl) = labels.get(idx) {
                let lx = vp.native_x_to_pt(1.13 * radius * mid_ang.cos());
                let ly = vp.native_y_to_pt(1.13 * radius * mid_ang.sin());
                let hadj = if mid_ang.cos() >= 0.0 { 0.0 } else { 1.0 };
                self.push_prim_open(build_label_primitive(
                    lx,
                    ly,
                    lbl,
                    ColorRgba8::BLACK,
                    ps * cex,
                    FontFace::Plain,
                    &family,
                    hadj,
                    0.5,
                    0.0,
                ));
            }
            cur_rad = next_rad;
        }
        if let Some(mv) = Self::arg_by_tag(args, "main") {
            let _ = self.eval_base_title(&[(Some("main".to_owned()), mv.clone())], warns);
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Unpacks `(x_grid, y_grid, z_col_major, nx, ny)` for `image(...)` and `contour(...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// `(xs, ys, zs, nx, ny)` grid coordinates and `nx x ny` column-major `z` matrix.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `z` is not a valid 2D matrix matching `(x, y)` lengths.
    fn unpack_xyz_surface(
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<SurfaceGrid> {
        let z_explicit = Self::arg_by_tag(args, "z");
        let x_first = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let y_second = Self::arg_by_tag_or_pos(args, "y", 1).and_then(non_null_arg_ref);
        let z_third =
            z_explicit.or_else(|| Self::arg_by_tag_or_pos(args, "z", 2).and_then(non_null_arg_ref));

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
        let zs: Vec<f64> = as_r_dbl_vec(z_mat, warns)
            .into_iter()
            .map(RDouble::to_f64)
            .collect();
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

    /// Evaluates `graphics::image(x, y, z, zlim, xlim, ylim, col = hcl.colors(12, "YlOrRd", rev = TRUE), add = FALSE, ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates matrix shape or device errors.
    #[allow(clippy::too_many_lines)]
    fn eval_base_image(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let (xs, ys, zs, nx, ny) = Self::unpack_xyz_surface(args, warns)?;
        let cell_edges = |centers: &[f64]| -> Vec<f64> {
            let m = centers.len();
            if m == 1 {
                let c = slice_get(centers, 0, 0.0);
                return vec![c - 0.5, c + 0.5];
            }
            let mut edges = Vec::with_capacity(m.saturating_add(1));
            let c0 = slice_get(centers, 0, 0.0);
            let c1 = slice_get(centers, 1, c0 + 1.0);
            edges.push(c0 - 0.5 * (c1 - c0));
            for i in 0..m.saturating_sub(1) {
                edges.push(f64::midpoint(
                    slice_get(centers, i, 0.0),
                    slice_get(centers, i.saturating_add(1), 0.0),
                ));
            }
            let cm2 = slice_get(centers, m.saturating_sub(2), 0.0);
            let cm1 = slice_get(centers, m.saturating_sub(1), cm2 + 1.0);
            edges.push(cm1 + 0.5 * (cm1 - cm2));
            edges
        };
        let x_edges = if xs.len() == nx.saturating_add(1) {
            xs
        } else {
            cell_edges(&xs)
        };
        let y_edges = if ys.len() == ny.saturating_add(1) {
            ys
        } else {
            cell_edges(&ys)
        };

        let zlim = match Self::arg_by_tag(args, "zlim").and_then(non_null_arg_ref) {
            Some(zlv) => parse_finite_range2(zlv, "zlim", warns)?,
            None => auto_data_limits(&zs, false),
        };
        let pal = self.graphics_mgr.palette.clone();
        let fb_heat = vec![ColorRgba8::BLACK, ColorRgba8::WHITE];
        let def_heat = generate_hcl_colors(12, "YlOrRd", None, true).unwrap_or(fb_heat);
        let cols = Self::arg_by_tag(args, "col")
            .and_then(non_null_arg_ref)
            .map_or(def_heat, |cv| {
                colors_or_default(Some(cv), &pal, ColorRgba8::WHITE, warns)
            });

        let add = opt_bool(Self::arg_by_tag(args, "add"), false, "add");
        if !add {
            self.ensure_open_graphics_device();
            let active = self.graphics_mgr.active_id;
            for (&id, dev) in &mut self.graphics_mgr.devices {
                if Some(id) == active {
                    dev.begin_base_plot_frame();
                    dev.par.xaxs = 'i';
                    dev.par.yaxs = 'i';
                }
            }
            let xlim = [
                slice_get(&x_edges, 0, 0.0),
                slice_get(&x_edges, x_edges.len().saturating_sub(1), 1.0),
            ];
            let ylim = [
                slice_get(&y_edges, 0, 0.0),
                slice_get(&y_edges, y_edges.len().saturating_sub(1), 1.0),
            ];
            let _ = self.apply_plot_window(xlim, ylim, "", None);
            let active = self.graphics_mgr.active_id;
            for (&id, dev) in &mut self.graphics_mgr.devices {
                if Some(id) == active {
                    dev.par.xaxs = 'r';
                    dev.par.yaxs = 'r';
                }
            }
        }
        let vp = self.prepare_base_viewport_and_clip("image", false)?;
        let z_span = (zlim[1] - zlim[0]).max(1e-12);
        let n_cols = cols.len().max(1);
        for ix in 0..nx {
            let px0 = vp.native_x_to_pt(slice_get(&x_edges, ix, 0.0));
            let px1 = vp.native_x_to_pt(slice_get(&x_edges, ix.saturating_add(1), 1.0));
            for iy in 0..ny {
                let zv = slice_get(&zs, ix.saturating_add(iy.saturating_mul(nx)), f64::NAN);
                if !zv.is_finite() || zv < zlim[0] || zv > zlim[1] {
                    continue;
                }
                let py0 = vp.native_y_to_pt(slice_get(&y_edges, iy, 0.0));
                let py1 = vp.native_y_to_pt(slice_get(&y_edges, iy.saturating_add(1), 1.0));
                let t = ((zv - zlim[0]) / z_span).clamp(0.0, 0.999_999);
                let pos_f = (t * usize_to_pt_f64(n_cols)).floor();
                let c_idx = (0..n_cols)
                    .rfind(|&k| usize_to_pt_f64(k) <= pos_f)
                    .unwrap_or(0);
                let fc = slice_get(&cols, c_idx, ColorRgba8::WHITE);
                self.push_prim_open(ScenePrimitive::Rect {
                    x: px0.min(px1),
                    y: py0.min(py1),
                    width: (px1 - px0).abs(),
                    height: (py1 - py0).abs(),
                    fill: Some(fc),
                    stroke: None,
                    lwd: 0.0,
                    lty: LineType::Blank,
                });
            }
        }

        if !add && opt_bool(Self::arg_by_tag(args, "axes"), true, "axes") {
            let _ = self.eval_base_axis(
                &[(Some("side".to_owned()), RVal::scalar_int(RInteger::ONE))],
                warns,
            );
            let _ = self.eval_base_axis(
                &[(
                    Some("side".to_owned()),
                    RVal::scalar_int(RInteger::from_raw_abi(2)),
                )],
                warns,
            );
            let _ = self.eval_base_box(&[], warns);
        }
        if !add {
            let mut t_args = Vec::new();
            for k in ["main", "xlab", "ylab"] {
                if let Some(v) = Self::arg_by_tag(args, k) {
                    t_args.push((Some(k.to_owned()), v.clone()));
                }
            }
            if !t_args.is_empty() {
                let _ = self.eval_base_title(&t_args, warns);
            }
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `graphics::contour(x, y, z, nlevels = 10, levels = NULL, col, lty, lwd, add = FALSE, ...)`
    /// using clean-room Marching Squares isoline extraction.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates surface dimension (`nx < 2 || ny < 2`) or device errors.
    #[allow(clippy::too_many_lines)]
    fn eval_base_contour(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let (xs, ys, zs, nx, ny) = Self::unpack_xyz_surface(args, warns)?;
        if nx < 2 || ny < 2 {
            return Err(rt_err("'z' must be at least a 2x2 matrix in contour()"));
        }
        let nlevels = Self::arg_by_tag(args, "nlevels")
            .and_then(|v| to_int_vec(v, warns).ok())
            .and_then(|iv| iv.first().copied())
            .and_then(RInteger::to_finite_i32)
            .and_then(|i| usize::try_from(i).ok())
            .unwrap_or(10)
            .max(1);
        let levels: Vec<f64> = Self::arg_by_tag(args, "levels")
            .and_then(non_null_arg_ref)
            .map_or_else(
                || {
                    let zlim = auto_data_limits(&zs, false);
                    compute_pretty_ticks(zlim[0], zlim[1], nlevels)
                },
                |lv| {
                    as_r_dbl_vec(lv, warns)
                        .into_iter()
                        .map(RDouble::to_f64)
                        .filter(|v| v.is_finite())
                        .collect()
                },
            );

        let add = opt_bool(Self::arg_by_tag(args, "add"), false, "add");
        if !add {
            self.begin_auto_base_plot();
            let _ = self.apply_plot_window(
                auto_data_limits(&xs, false),
                auto_data_limits(&ys, false),
                "",
                None,
            );
        }
        let vp = self.prepare_base_viewport_and_clip("contour", false)?;
        let (fg, def_lwd, def_lty, lend, ljoin) = {
            let ps_snap = self.active_par_snapshot();
            (
                ps_snap.fg,
                ps_snap.lwd,
                ps_snap.lty,
                ps_snap.lend,
                ps_snap.ljoin,
            )
        };
        let pal = self.graphics_mgr.palette.clone();
        let cols = colors_or_default(Self::arg_by_tag(args, "col"), &pal, fg, warns);
        let ltys = ltys_or_default(Self::arg_by_tag(args, "lty"), def_lty, warns);
        let lwd = opt_f64(Self::arg_by_tag(args, "lwd"), def_lwd, warns).max(0.1);

        let interp_edge =
            |p_a: (f64, f64), z_a: f64, p_b: (f64, f64), z_b: f64, lvl: f64| -> (f64, f64) {
                let dz = z_b - z_a;
                let t = if dz.abs() <= 1e-12 {
                    0.5
                } else {
                    ((lvl - z_a) / dz).clamp(0.0, 1.0)
                };
                (p_a.0 + t * (p_b.0 - p_a.0), p_a.1 + t * (p_b.1 - p_a.1))
            };

        for (lvl_idx, &lvl) in levels.iter().enumerate() {
            let stroke = slice_cycle(&cols, lvl_idx, fg);
            let lty = slice_cycle(&ltys, lvl_idx, def_lty);
            if lty == LineType::Blank {
                continue;
            }
            for i in 0..nx.saturating_sub(1) {
                let x0 = slice_get(&xs, i, 0.0);
                let x1 = slice_get(&xs, i.saturating_add(1), 1.0);
                for j in 0..ny.saturating_sub(1) {
                    let y0 = slice_get(&ys, j, 0.0);
                    let y1 = slice_get(&ys, j.saturating_add(1), 1.0);
                    let z00 = slice_get(&zs, i.saturating_add(j.saturating_mul(nx)), f64::NAN);
                    let z10 = slice_get(
                        &zs,
                        i.saturating_add(1).saturating_add(j.saturating_mul(nx)),
                        f64::NAN,
                    );
                    let z11 = slice_get(
                        &zs,
                        i.saturating_add(1)
                            .saturating_add(j.saturating_add(1).saturating_mul(nx)),
                        f64::NAN,
                    );
                    let z01 = slice_get(
                        &zs,
                        i.saturating_add(j.saturating_add(1).saturating_mul(nx)),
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

                    let e_bot = interp_edge((x0, y0), z00, (x1, y0), z10, lvl);
                    let e_rgt = interp_edge((x1, y0), z10, (x1, y1), z11, lvl);
                    let e_top = interp_edge((x0, y1), z01, (x1, y1), z11, lvl);
                    let e_lft = interp_edge((x0, y0), z00, (x0, y1), z01, lvl);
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
                        self.push_prim_open(ScenePrimitive::Polyline {
                            points: vec![
                                (vp.native_x_to_pt(pa.0), vp.native_y_to_pt(pa.1)),
                                (vp.native_x_to_pt(pb.0), vp.native_y_to_pt(pb.1)),
                            ],
                            stroke,
                            lwd,
                            lty,
                            lend,
                            ljoin,
                        });
                    }
                }
            }
        }
        if !add && opt_bool(Self::arg_by_tag(args, "axes"), true, "axes") {
            let _ = self.eval_base_axis(
                &[(Some("side".to_owned()), RVal::scalar_int(RInteger::ONE))],
                warns,
            );
            let _ = self.eval_base_axis(
                &[(
                    Some("side".to_owned()),
                    RVal::scalar_int(RInteger::from_raw_abi(2)),
                )],
                warns,
            );
            let _ = self.eval_base_box(&[], warns);
        }
        if !add {
            let mut t_args = Vec::new();
            for k in ["main", "xlab", "ylab"] {
                if let Some(v) = Self::arg_by_tag(args, k) {
                    t_args.push((Some(k.to_owned()), v.clone()));
                }
            }
            if !t_args.is_empty() {
                let _ = self.eval_base_title(&t_args, warns);
            }
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `graphics::layout(mat, widths = rep(1, ncol(mat)), heights = rep(1, nrow(mat)), respect = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible integer scalar equal to `max(mat)` (number of figure panels).
    ///
    /// # Errors
    /// Propagates invalid `mat` shape errors.
    fn eval_base_layout(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        self.ensure_open_graphics_device();
        let mat = Self::arg_by_tag_or_pos(args, "mat", 0).unwrap_or(&RVal::Null);
        let fb_dims = vec![rval_len(mat).max(1), 1];
        let dims = mat.attrs().and_then(|a| a.dim.clone()).unwrap_or(fb_dims);
        let rows = slice_get(&dims, 0, 1).max(1);
        let cols = slice_get(&dims, 1, 1).max(1);
        let col_major_ints = as_r_int_vec(mat, warns);
        let mut cells = Vec::with_capacity(rows.saturating_mul(cols));
        let mut max_panel = 0_usize;
        for r in 0..rows {
            for c in 0..cols {
                let v = col_major_ints
                    .get(r.saturating_add(c.saturating_mul(rows)))
                    .and_then(|ri| ri.to_finite_i32())
                    .and_then(|i| usize::try_from(i).ok())
                    .unwrap_or(0);
                max_panel = max_panel.max(v);
                cells.push(v);
            }
        }
        if max_panel == 0 {
            return Err(rt_err(
                "'mat' must contain at least one positive figure index in layout()",
            ));
        }
        let widths: Vec<f64> = Self::arg_by_tag_or_pos(args, "widths", 1)
            .and_then(non_null_arg_ref)
            .map_or_else(
                || vec![1.0; cols],
                |wv| {
                    let d: Vec<f64> = as_r_dbl_vec(wv, warns)
                        .into_iter()
                        .map(|x| x.to_f64().abs().max(0.01))
                        .collect();
                    (0..cols).map(|i| slice_cycle(&d, i, 1.0)).collect()
                },
            );
        let heights: Vec<f64> = Self::arg_by_tag_or_pos(args, "heights", 2)
            .and_then(non_null_arg_ref)
            .map_or_else(
                || vec![1.0; rows],
                |hv| {
                    let d: Vec<f64> = as_r_dbl_vec(hv, warns)
                        .into_iter()
                        .map(|x| x.to_f64().abs().max(0.01))
                        .collect();
                    (0..rows).map(|i| slice_cycle(&d, i, 1.0)).collect()
                },
            );
        let active = self.graphics_mgr.active_id;
        for (&id, dev) in &mut self.graphics_mgr.devices {
            if Some(id) == active {
                dev.layout_grid = Some(LayoutGridSpec {
                    rows,
                    cols,
                    cells: cells.clone(),
                    widths: widths.clone(),
                    heights: heights.clone(),
                    max_panel,
                    next_panel: 1,
                });
            }
        }
        let ri = RInteger::from_raw_abi(i32::try_from(max_panel).unwrap_or(1));
        Ok(EvalOutput::invis(RVal::scalar_int(ri)))
    }

    /// Evaluates `graphics::layout.show(n = 1)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    fn eval_base_layout_show(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> EvalOutput {
        let n_show = Self::arg_by_tag_or_pos(args, "n", 0)
            .and_then(|v| to_int_vec(v, warns).ok())
            .and_then(|iv| iv.first().copied())
            .and_then(RInteger::to_finite_i32)
            .and_then(|i| usize::try_from(i).ok())
            .unwrap_or(1);
        for p in 1..=n_show {
            let _ = self.eval_graphics_builtin("plot.new", &[], 0);
            let _ = self.apply_plot_window([0.0, 1.0], [0.0, 1.0], "", None);
            let _ = self.eval_base_box(&[], warns);
            let _ = self.eval_base_text(
                &[
                    (Some("x".to_owned()), scalar_f64(0.5)),
                    (Some("y".to_owned()), scalar_f64(0.5)),
                    (Some("labels".to_owned()), RVal::scalar_str(p.to_string())),
                ],
                warns,
            );
        }
        EvalOutput::invis(RVal::Null)
    }

    /// Evaluates `split.screen(figs, screen, erase = TRUE)`, `screen(n, new = TRUE)`,
    /// `erase.screen(n)`, and `close.screen(n, all.screens = FALSE)`.
    ///
    /// # Arguments
    /// * `name` - Builtin name (`"split.screen"`, `"screen"`, `"erase.screen"`, or `"close.screen"`).
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Screen index vector (or `FALSE` when all screens are closed).
    ///
    /// # Errors
    /// Propagates invalid `figs` or `n` errors.
    fn eval_base_split_screen(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        self.ensure_open_graphics_device();
        let active = self.graphics_mgr.active_id;
        let mut res: RookResult<EvalOutput> = Ok(EvalOutput::invis(RVal::Null));
        for (&id, dev) in &mut self.graphics_mgr.devices {
            if Some(id) == active {
                res = match name {
                    "split.screen" => {
                        let Some(figs) = Self::arg_by_tag_or_pos(args, "figs", 0) else {
                            return Err(rt_err("'figs' must be specified in split.screen()"));
                        };
                        let parent_box = dev
                            .active_screen
                            .and_then(|s| dev.screens.get(s.saturating_sub(1)).copied())
                            .unwrap_or([0.0, 1.0, 0.0, 1.0]);
                        let mut new_ids = Vec::new();
                        if let Some(dims) = figs.attrs().and_then(|a| a.dim.as_ref())
                            && dims.len() == 2
                            && slice_get(dims, 1, 0) == 4
                        {
                            let nr = slice_get(dims, 0, 0);
                            let flat: Vec<f64> = as_r_dbl_vec(figs, warns)
                                .into_iter()
                                .map(RDouble::to_f64)
                                .collect();
                            for r in 0..nr {
                                let lx = parent_box[0]
                                    + slice_get(&flat, r, 0.0) * (parent_box[1] - parent_box[0]);
                                let rx = parent_box[0]
                                    + slice_get(&flat, r.saturating_add(nr), 1.0)
                                        * (parent_box[1] - parent_box[0]);
                                let by = parent_box[2]
                                    + slice_get(&flat, r.saturating_add(nr.saturating_mul(2)), 0.0)
                                        * (parent_box[3] - parent_box[2]);
                                let ty = parent_box[2]
                                    + slice_get(&flat, r.saturating_add(nr.saturating_mul(3)), 1.0)
                                        * (parent_box[3] - parent_box[2]);
                                dev.screens.push([lx, rx, by, ty]);
                                new_ids.push(dev.screens.len());
                            }
                        } else {
                            let ints = as_r_int_vec(figs, warns);
                            let nr = ints
                                .first()
                                .and_then(|i| i.to_finite_i32())
                                .and_then(|i| usize::try_from(i).ok())
                                .unwrap_or(0);
                            let nc = ints
                                .get(1)
                                .and_then(|i| i.to_finite_i32())
                                .and_then(|i| usize::try_from(i).ok())
                                .unwrap_or(0);
                            if nr == 0 || nc == 0 {
                                return Err(rt_err(
                                    "'figs' must be c(nrow, ncol) or an N x 4 matrix in split.screen()",
                                ));
                            }
                            let cw = (parent_box[1] - parent_box[0]) / usize_to_pt_f64(nc);
                            let rh = (parent_box[3] - parent_box[2]) / usize_to_pt_f64(nr);
                            for r in 0..nr {
                                for c in 0..nc {
                                    let x0 = parent_box[0] + usize_to_pt_f64(c) * cw;
                                    let x1 = x0 + cw;
                                    let y1 = parent_box[3] - usize_to_pt_f64(r) * rh;
                                    let y0 = y1 - rh;
                                    dev.screens.push([x0, x1, y0, y1]);
                                    new_ids.push(dev.screens.len());
                                }
                            }
                        }
                        if dev.current_page.is_none() {
                            dev.start_fresh_page();
                        }
                        dev.active_screen = new_ids.first().copied();
                        Ok(EvalOutput::vis(RVal::int_vec(
                            new_ids
                                .into_iter()
                                .map(|i| RInteger::from_raw_abi(i32::try_from(i).unwrap_or(1)))
                                .collect(),
                        )))
                    }
                    "screen" => {
                        if let Some(nv) =
                            Self::arg_by_tag_or_pos(args, "n", 0).and_then(non_null_arg_ref)
                        {
                            let idx = as_r_int_vec(nv, warns)
                                .first()
                                .and_then(|i| i.to_finite_i32())
                                .and_then(|i| usize::try_from(i).ok())
                                .unwrap_or(0);
                            if idx == 0 || idx > dev.screens.len() {
                                return Err(rt_err(format!("invalid screen number {idx}")));
                            }
                            dev.active_screen = Some(idx);
                            let sbox = slice_get(
                                &dev.screens,
                                idx.saturating_sub(1),
                                [0.0, 1.0, 0.0, 1.0],
                            );
                            dev.par.fig = sbox;
                            dev.par
                                .recompute_plt_from_margins(dev.width_pt, dev.height_pt);
                        }
                        let cur = dev.active_screen.unwrap_or(0);
                        if cur == 0 {
                            Ok(EvalOutput::invis(RVal::scalar_bool(false)))
                        } else {
                            Ok(EvalOutput::invis(RVal::scalar_int(RInteger::from_raw_abi(
                                i32::try_from(cur).unwrap_or(1),
                            ))))
                        }
                    }
                    "erase.screen" => {
                        let idx = Self::arg_by_tag_or_pos(args, "n", 0)
                            .and_then(|v| to_int_vec(v, warns).ok())
                            .and_then(|iv| iv.first().copied())
                            .and_then(RInteger::to_finite_i32)
                            .and_then(|i| usize::try_from(i).ok())
                            .or(dev.active_screen)
                            .unwrap_or(0);
                        if idx >= 1
                            && let Some(&sbox) = dev.screens.get(idx.saturating_sub(1))
                        {
                            let bg = if dev.par.bg.is_transparent() {
                                ColorRgba8::WHITE
                            } else {
                                dev.par.bg
                            };
                            let _ = dev.push_primitive(
                                ScenePrimitive::Rect {
                                    x: sbox[0] * dev.width_pt,
                                    y: (1.0 - sbox[3]) * dev.height_pt,
                                    width: (sbox[1] - sbox[0]) * dev.width_pt,
                                    height: (sbox[3] - sbox[2]) * dev.height_pt,
                                    fill: Some(bg),
                                    stroke: None,
                                    lwd: 0.0,
                                    lty: LineType::Blank,
                                },
                                "erase.screen",
                            );
                        }
                        Ok(EvalOutput::invis(RVal::Null))
                    }
                    _ => {
                        let all = opt_bool(
                            Self::arg_by_tag_or_pos(args, "all.screens", 1),
                            false,
                            "all.screens",
                        );
                        let drop_cnt =
                            Self::arg_by_tag_or_pos(args, "n", 0).map_or(dev.screens.len(), |nv| {
                                as_r_int_vec(nv, warns)
                                    .into_iter()
                                    .filter_map(RInteger::to_finite_i32)
                                    .filter_map(|i| usize::try_from(i).ok())
                                    .count()
                            });
                        if all || drop_cnt >= dev.screens.len() {
                            dev.screens.clear();
                            dev.active_screen = None;
                            dev.par.fig = [0.0, 1.0, 0.0, 1.0];
                            dev.par
                                .recompute_plt_from_margins(dev.width_pt, dev.height_pt);
                            Ok(EvalOutput::invis(RVal::scalar_bool(false)))
                        } else {
                            let rem: Vec<RInteger> = (1..=dev.screens.len())
                                .map(|i| RInteger::from_raw_abi(i32::try_from(i).unwrap_or(1)))
                                .collect();
                            Ok(EvalOutput::vis(RVal::int_vec(rem)))
                        }
                    }
                };
            }
        }
        res
    }
}

// =============================================================================
// 6. `grid::` Coordinate Units, `gpar`, Viewport Tree, & Grob Scene Graph
// =============================================================================

/// Constructs an S3 `"unit"` [`RVal`] from parallel `(value, CoordUnit, Option<String>)` triples.
///
/// # Arguments
/// * `items` - Sequence of `(numeric_value, CoordUnit, optional_str_data)` entries.
///
/// # Returns
/// S3 `c("simpleUnit", "unit", "unit_v2")` [`RVal`].
fn make_grid_unit_rval(items: &[(f64, CoordUnit, Option<String>)]) -> RVal {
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

/// Extracts `(value, CoordUnit, Option<String>)` items from an [`RVal`] (either an S3 `"unit"` object or numeric vector in `def_u`).
///
/// # Arguments
/// * `val_opt` - Optional R coordinate argument.
/// * `fallback_vals` - Default numeric values when `val_opt` is absent/`NULL`.
/// * `def_u` - Default [`CoordUnit`].
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Vector of `(value, CoordUnit, Option<String>)` triples.
fn parse_unit_triples_rval(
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
                scale_0 + (rel_pt / span_pt) * (scale_1 - scale_0)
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

/// Parses `grid` justification (`just`, `hjust`, `vjust`) into `(hadj, vadj)` in `[0.0, 1.0]`.
///
/// # Arguments
/// * `just_opt` - Optional `just` character or numeric vector.
/// * `hjust_opt` - Optional numeric `hjust` override.
/// * `vjust_opt` - Optional numeric `vjust` override.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `(hadj, vadj)` pair (`(0.5, 0.5)` by default).
fn parse_grid_just(
    just_opt: Option<&RVal>,
    hjust_opt: Option<&RVal>,
    vjust_opt: Option<&RVal>,
    warns: &mut Vec<&'static str>,
) -> (f64, f64) {
    let (mut h, mut v) = (0.5_f64, 0.5_f64);
    if let Some(jv) = just_opt.and_then(non_null_arg_ref) {
        if jv.typeof_str() == "character" {
            let strs = as_chr_vec(jv);
            for s in strs.into_iter().flatten() {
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
    if let Some(hv) = hjust_opt.and_then(non_null_arg_ref) {
        let hd = opt_f64(Some(hv), h, warns);
        if hd.is_finite() {
            h = hd.clamp(0.0, 1.0);
        }
    }
    if let Some(vv) = vjust_opt.and_then(non_null_arg_ref) {
        let vd = opt_f64(Some(vv), v, warns);
        if vd.is_finite() {
            v = vd.clamp(0.0, 1.0);
        }
    }
    (h, v)
}

/// Resolved `grid::gpar(...)` styling applied during grob rendering.
#[derive(Debug, Clone)]
struct ResolvedGpar {
    /// Stroke / text colors.
    cols: Vec<ColorRgba8>,
    /// Fill colors (`None` if no `fill` specified in `gpar`).
    fills: Option<Vec<ColorRgba8>>,
    /// Stroke line width (`lwd * lex`).
    lwd: f64,
    /// Stroke dash pattern.
    lty: LineType,
    /// Line cap style.
    lend: LineEnd,
    /// Line join style.
    ljoin: LineJoin,
    /// Effective font size in points (`fontsize * cex`).
    fontsize_pt: f64,
    /// Font face.
    fontface: FontFace,
    /// Font family string.
    fontfamily: String,
}

/// Extracts a named field from an [`RVal::List`] by field name.
///
/// # Arguments
/// * `list_val` - List [`RVal`].
/// * `field` - Target element name.
///
/// # Returns
/// `Some(&RVal)` if found, otherwise `None`.
fn list_field<'a>(list_val: &'a RVal, field: &str) -> Option<&'a RVal> {
    if let RVal::List(lb) = list_val
        && let Some(ref nms) = lb.attrs.names
        && let Some(pos) = nms.iter().position(|n| n.as_deref() == Some(field))
    {
        return lb.elems.get(pos);
    }
    None
}

/// Builds a named [`RVal::List`] with an S3 `class` vector.
///
/// # Arguments
/// * `pairs` - Ordered `(&str, RVal)` entries.
/// * `classes` - S3 class hierarchy names.
///
/// # Returns
/// Constructed [`RVal::List`].
fn build_classed_list(pairs: Vec<(&str, RVal)>, classes: Vec<&str>) -> RVal {
    let mut names = Vec::with_capacity(pairs.len());
    let mut elems = Vec::with_capacity(pairs.len());
    for (k, v) in pairs {
        names.push(Some(k.to_owned()));
        elems.push(v);
    }
    RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(names),
            class: Some(classes.into_iter().map(str::to_owned).collect()),
            ..RAttrs::default()
        },
    }))
}

/// Recursively locates `target` inside `node.remembered_children`.
///
/// # Arguments
/// * `node` - Current viewport tree node.
/// * `target` - Target viewport name.
///
/// # Returns
/// Ordered ancestor-to-target chain when found.
fn find_grid_path_to_child(
    node: &GridViewportEntry,
    target: &str,
) -> Option<Vec<GridViewportEntry>> {
    for ch in &node.remembered_children {
        if ch.name == target {
            return Some(vec![ch.clone()]);
        }
        if let Some(mut sub) = find_grid_path_to_child(ch, target) {
            let mut chain = vec![ch.clone()];
            chain.append(&mut sub);
            return Some(chain);
        }
    }
    None
}

impl Vm {
    /// Resolves an optional `gp = gpar(...)` list into [`ResolvedGpar`].
    ///
    /// # Arguments
    /// * `gp_opt` - Optional `gpar` list [`RVal`].
    /// * `default_ps` - Device default `pointsize`.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// [`ResolvedGpar`] styling values.
    ///
    /// # Errors
    /// Propagates color, `lty`, `lineend`, or `linejoin` parsing errors.
    fn resolve_gpar_rval(
        &self,
        gp_opt: Option<&RVal>,
        default_ps: f64,
        warns: &mut Vec<&'static str>,
    ) -> RookResult<ResolvedGpar> {
        let pal = &self.graphics_mgr.palette;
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
        let fontsize = opt_f64(list_field(gp, "fontsize"), default_ps, warns).max(1.0);
        let cex = opt_f64(list_field(gp, "cex"), 1.0, warns).max(0.05);
        let fontface = match list_field(gp, "fontface")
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
        };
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

    /// Pushes a single S3 `"viewport"` list [`RVal`] onto the active device's `grid` viewport stack.
    ///
    /// # Arguments
    /// * `vp_rval` - S3 `"viewport"` list.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// `Ok(())` when pushed.
    ///
    /// # Errors
    /// Propagates `E1501` `NoActiveGraphicsDevice` or `E1502` `GraphicsViewportInvalid`.
    fn push_single_grid_viewport(
        &mut self,
        vp_rval: &RVal,
        warns: &mut Vec<&'static str>,
    ) -> RookResult<()> {
        self.ensure_open_graphics_device();
        let parent_tf = self.active_grid_transform_ensured(true);
        let ps = parent_tf.font_size_pt;
        let gp_res = self.resolve_gpar_rval(list_field(vp_rval, "gp"), ps, warns)?;

        let x_expr = grob_units(vp_rval, "x", &[0.5], "npc", warns);
        let y_expr = grob_units(vp_rval, "y", &[0.5], "npc", warns);
        let w_expr = grob_units(vp_rval, "width", &[1.0], "npc", warns);
        let h_expr = grob_units(vp_rval, "height", &[1.0], "npc", warns);
        let (jh, jv) = parse_grid_just(list_field(vp_rval, "just"), None, None, warns);

        let cx_pt = parent_tf.resolve_pos_x_pt(
            x_expr
                .first()
                .unwrap_or(&UnitExpr::scalar(0.5, CoordUnit::Npc)),
        );
        let cy_pt = parent_tf.resolve_pos_y_pt(
            y_expr
                .first()
                .unwrap_or(&UnitExpr::scalar(0.5, CoordUnit::Npc)),
        );
        let w_pt = parent_tf.resolve_extent_pt(
            w_expr
                .first()
                .unwrap_or(&UnitExpr::scalar(1.0, CoordUnit::Npc)),
            true,
        );
        let h_pt = parent_tf.resolve_extent_pt(
            h_expr
                .first()
                .unwrap_or(&UnitExpr::scalar(1.0, CoordUnit::Npc)),
            false,
        );
        let left_pt = cx_pt - jh * w_pt;
        let top_pt = cy_pt - (1.0 - jv) * h_pt;

        let xscale = opt_range2(list_field(vp_rval, "xscale"), [0.0, 1.0], warns);
        let yscale = opt_range2(list_field(vp_rval, "yscale"), [0.0, 1.0], warns);
        let child_tf = ViewportTransform::new(
            left_pt,
            top_pt,
            w_pt,
            h_pt,
            xscale,
            yscale,
            gp_res.fontsize_pt,
            1.2 * gp_res.fontsize_pt,
        )?;
        let name = opt_str(list_field(vp_rval, "name"), "GRID.VP");
        let clip_on = match list_field(vp_rval, "clip") {
            Some(cv) if cv.typeof_str() == "logical" => opt_bool(Some(cv), false, "clip"),
            Some(cv) => opt_str(Some(cv), "inherit").eq_ignore_ascii_case("on"),
            None => false,
        };

        let active = self.graphics_mgr.active_id;
        for (&id, dev) in &mut self.graphics_mgr.devices {
            if Some(id) == active {
                dev.grid_stack.truncate(dev.grid_nav_idx.saturating_add(1));
                dev.grid_stack.push(GridViewportEntry {
                    name: name.clone(),
                    transform: child_tf,
                    clip: clip_on,
                    remembered_children: Vec::new(),
                });
                dev.grid_nav_idx = dev.grid_stack.len().saturating_sub(1);
                if clip_on {
                    let _ = dev.push_primitive(
                        ScenePrimitive::ClipRect {
                            x: child_tf.left_pt,
                            y: child_tf.top_pt,
                            width: child_tf.width_pt,
                            height: child_tf.height_pt,
                        },
                        "pushViewport",
                    );
                }
            }
        }
        Ok(())
    }

    /// Recursively renders an S3 `"grob"`, `"gTree"`, or `"gList"` onto the active `grid` page (`grid.draw`).
    ///
    /// # Arguments
    /// * `grob_val` - Grob, `gTree`, or `gList` [`RVal`].
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// `Ok(())` on completion.
    ///
    /// # Errors
    /// Propagates `E1501`, `E1502`, or grob attribute errors.
    #[allow(clippy::too_many_lines)]
    fn render_grob_tree(
        &mut self,
        grob_val: &RVal,
        warns: &mut Vec<&'static str>,
    ) -> RookResult<()> {
        if matches!(grob_val, RVal::Null | RVal::MissingArg) {
            return Ok(());
        }
        let _ = self.active_grid_transform_ensured(true);
        let classes = grob_val
            .attrs()
            .and_then(|a| a.class.clone())
            .unwrap_or_default();
        if classes.iter().any(|c| c == "gList") {
            if let RVal::List(lb) = grob_val {
                for child in &lb.elems {
                    self.render_grob_tree(child, warns)?;
                }
            }
            return Ok(());
        }

        let has_vp =
            list_field(grob_val, "vp").is_some_and(|v| !matches!(v, RVal::Null | RVal::MissingArg));
        if let Some(vp_v) = list_field(grob_val, "vp").and_then(non_null_arg_ref) {
            self.push_single_grid_viewport(vp_v, warns)?;
        }

        if classes.iter().any(|c| c == "gTree") {
            if let Some(ch_v) = list_field(grob_val, "children") {
                self.render_grob_tree(ch_v, warns)?;
            }
            if has_vp {
                let _ = self.pop_grid_viewports(1);
            }
            return Ok(());
        }

        let vp = self.active_grid_transform_ensured(false);
        let gp = self.resolve_gpar_rval(list_field(grob_val, "gp"), vp.font_size_pt, warns)?;
        let kind = opt_str(list_field(grob_val, "grob_kind"), "custom");
        let def_u = opt_str(list_field(grob_val, "default.units"), "npc");

        let mut prims: Vec<ScenePrimitive> = Vec::new();
        match kind.as_str() {
            "points" => {
                let xs = grob_units(grob_val, "x", &[0.5], "native", warns);
                let ys = grob_units(grob_val, "y", &[0.5], "native", warns);
                let pchs = parse_pchs_rval(list_field(grob_val, "pch"), 1, warns);
                let szs = grob_units(grob_val, "size", &[1.0], "char", warns);
                let n = xs.len().max(ys.len());
                for i in 0..n {
                    let ex = unit_cycle(&xs, i);
                    let ey = unit_cycle(&ys, i);
                    let esz = unit_cycle(&szs, i);
                    let px = vp.resolve_pos_x_pt(&ex);
                    let py = vp.resolve_pos_y_pt(&ey);
                    let r = 0.35 * vp.resolve_extent_pt(&esz, true);
                    let fill_c = gp.fills.as_ref().map_or(ColorRgba8::TRANSPARENT, |fs| {
                        slice_cycle(fs, i, ColorRgba8::TRANSPARENT)
                    });
                    emit_pch_symbol(
                        &mut prims,
                        px,
                        py,
                        slice_cycle(&pchs, i, 1),
                        r,
                        slice_cycle(&gp.cols, i, ColorRgba8::BLACK),
                        fill_c,
                        gp.lwd,
                    );
                }
            }
            "lines" => {
                let xs = grob_units(grob_val, "x", &[0.0, 1.0], &def_u, warns);
                let ys = grob_units(grob_val, "y", &[0.0, 1.0], &def_u, warns);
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
            "segments" => {
                let x0s = grob_units(grob_val, "x0", &[0.0], &def_u, warns);
                let y0s = grob_units(grob_val, "y0", &[0.0], &def_u, warns);
                let x1s = grob_units(grob_val, "x1", &[1.0], &def_u, warns);
                let y1s = grob_units(grob_val, "y1", &[1.0], &def_u, warns);
                let n = x0s.len().max(y0s.len()).max(x1s.len()).max(y1s.len());
                for i in 0..n {
                    let ex0 = unit_cycle(&x0s, i);
                    let ey0 = unit_cycle(&y0s, i);
                    let ex1 = unit_cycle(&x1s, i);
                    let ey1 = unit_cycle(&y1s, i);
                    if gp.lty != LineType::Blank {
                        prims.push(ScenePrimitive::Polyline {
                            points: vec![
                                (vp.resolve_pos_x_pt(&ex0), vp.resolve_pos_y_pt(&ey0)),
                                (vp.resolve_pos_x_pt(&ex1), vp.resolve_pos_y_pt(&ey1)),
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
            "rect" => {
                let xs = grob_units(grob_val, "x", &[0.5], &def_u, warns);
                let ys = grob_units(grob_val, "y", &[0.5], &def_u, warns);
                let ws = grob_units(grob_val, "width", &[1.0], &def_u, warns);
                let hs = grob_units(grob_val, "height", &[1.0], &def_u, warns);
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
                        x: cx - jh * w,
                        y: cy - (1.0 - jv) * h,
                        width: w,
                        height: h,
                        fill: fill_opt,
                        stroke: (!sc.is_transparent()).then_some(sc),
                        lwd: gp.lwd,
                        lty: gp.lty,
                    });
                }
            }
            "circle" => {
                let xs = grob_units(grob_val, "x", &[0.5], &def_u, warns);
                let ys = grob_units(grob_val, "y", &[0.5], &def_u, warns);
                let rs = grob_units(grob_val, "r", &[0.5], &def_u, warns);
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
            "polygon" => {
                let xs = grob_units(grob_val, "x", &[0.0, 0.5, 1.0], &def_u, warns);
                let ys = grob_units(grob_val, "y", &[0.0, 1.0, 0.0], &def_u, warns);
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
            "text" => {
                let labels = parse_labels_rval(list_field(grob_val, "label"));
                let xs = grob_units(grob_val, "x", &[0.5], &def_u, warns);
                let ys = grob_units(grob_val, "y", &[0.5], &def_u, warns);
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
                            slice_cycle(&gp.cols, i, ColorRgba8::BLACK),
                            gp.fontsize_pt,
                            gp.fontface,
                            &gp.fontfamily,
                            jh,
                            jv,
                            rot,
                        ));
                    }
                }
            }
            "raster" => {
                let img = list_field(grob_val, "image").unwrap_or(&RVal::Null);
                let (rows, cols, rgba) = self.decode_rval_to_rgba_grid(img, warns)?;
                let xs = grob_units(grob_val, "x", &[0.5], &def_u, warns);
                let ys = grob_units(grob_val, "y", &[0.5], &def_u, warns);
                let ws = grob_units(grob_val, "width", &[1.0], &def_u, warns);
                let hs = grob_units(grob_val, "height", &[1.0], &def_u, warns);
                let interp = opt_bool(list_field(grob_val, "interpolate"), true, "interpolate");
                let (jh, jv) = parse_grid_just(
                    list_field(grob_val, "just"),
                    list_field(grob_val, "hjust"),
                    list_field(grob_val, "vjust"),
                    warns,
                );
                let cx = vp
                    .resolve_pos_x_pt(xs.first().unwrap_or(&UnitExpr::scalar(0.5, CoordUnit::Npc)));
                let cy = vp
                    .resolve_pos_y_pt(ys.first().unwrap_or(&UnitExpr::scalar(0.5, CoordUnit::Npc)));
                let w = vp
                    .resolve_extent_pt(
                        ws.first().unwrap_or(&UnitExpr::scalar(1.0, CoordUnit::Npc)),
                        true,
                    )
                    .abs();
                let h = vp
                    .resolve_extent_pt(
                        hs.first().unwrap_or(&UnitExpr::scalar(1.0, CoordUnit::Npc)),
                        false,
                    )
                    .abs();
                prims.push(ScenePrimitive::RasterRgba {
                    x: cx - jh * w,
                    y: cy - (1.0 - jv) * h,
                    width: w,
                    height: h,
                    cols,
                    rows,
                    rgba,
                    interpolate: interp,
                });
            }
            "xaxis" | "yaxis" => {
                let is_x = kind == "xaxis";
                let main_side = opt_bool(list_field(grob_val, "main"), true, "main");
                let ticks: Vec<f64> = list_field(grob_val, "at")
                    .and_then(non_null_arg_ref)
                    .map_or_else(
                        || {
                            if is_x {
                                compute_pretty_ticks(vp.xscale[0], vp.xscale[1], 5)
                            } else {
                                compute_pretty_ticks(vp.yscale[0], vp.yscale[1], 5)
                            }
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
                    let y_line = if main_side {
                        vp.top_pt + vp.height_pt
                    } else {
                        vp.top_pt
                    };
                    let dir = if main_side { 1.0 } else { -1.0 };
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
                            points: vec![(px, y_line), (px, y_line + dir * tick_len)],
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
                                y_line + dir * (tick_len + 0.65 * gp.fontsize_pt),
                                &lbl,
                                sc,
                                gp.fontsize_pt,
                                gp.fontface,
                                &gp.fontfamily,
                                0.5,
                                0.5,
                                0.0,
                            ));
                        }
                    }
                } else {
                    let x_line = if main_side {
                        vp.left_pt
                    } else {
                        vp.left_pt + vp.width_pt
                    };
                    let dir = if main_side { -1.0 } else { 1.0 };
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
                            points: vec![(x_line, py), (x_line + dir * tick_len, py)],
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
                                x_line + dir * (tick_len + 0.35 * gp.fontsize_pt),
                                py,
                                &lbl,
                                sc,
                                gp.fontsize_pt,
                                gp.fontface,
                                &gp.fontfamily,
                                if main_side { 1.0 } else { 0.0 },
                                0.5,
                                0.0,
                            ));
                        }
                    }
                }
            }
            _ => {}
        }

        self.record_prims_on_open_page(prims);
        if has_vp {
            let _ = self.pop_grid_viewports(1);
        }
        Ok(())
    }

    /// Pops `n` (`0` = back to `"ROOT"`) viewports from the active `grid` stack.
    ///
    /// # Arguments
    /// * `n` - Number of viewports to pop (`0` pops all non-ROOT viewports).
    ///
    /// # Returns
    /// Active [`GridViewportEntry`] after popping.
    ///
    /// # Errors
    /// Returns [`RookError::GraphicsViewportInvalid`] (`E1502`) if attempting to pop `"ROOT"`.
    fn pop_grid_viewports(&mut self, n: usize) -> RookResult<GridViewportEntry> {
        let dev = self.graphics_mgr.active_device_mut("popViewport")?;
        let depth = dev.grid_nav_idx;
        if n > depth {
            return Err(RookError::GraphicsViewportInvalid {
                detail: "cannot pop the top-level 'ROOT' viewport".to_owned(),
            });
        }
        let target_idx = if n == 0 { 0 } else { depth.saturating_sub(n) };
        dev.grid_stack.truncate(target_idx.saturating_add(1));
        dev.grid_nav_idx = target_idx;
        let cur = current_grid_entry(dev);
        if dev.current_page.is_some() {
            let tf = cur.transform;
            let (cx, cy, cw, ch) = if cur.clip {
                (tf.left_pt, tf.top_pt, tf.width_pt, tf.height_pt)
            } else {
                (0.0, 0.0, dev.width_pt, dev.height_pt)
            };
            let _ = dev.push_primitive(
                ScenePrimitive::ClipRect {
                    x: cx,
                    y: cy,
                    width: cw,
                    height: ch,
                },
                "popViewport",
            );
        }
        Ok(cur)
    }

    /// Converts a [`GridViewportEntry`] into an S3 `"viewport"` [`RVal`] for `current.viewport()`.
    ///
    /// # Arguments
    /// * `entry` - Active [`GridViewportEntry`].
    ///
    /// # Returns
    /// S3 `"viewport"` list [`RVal`].
    fn grid_entry_to_rval(entry: &GridViewportEntry) -> RVal {
        build_classed_list(
            vec![
                ("name", RVal::scalar_str(entry.name.clone())),
                (
                    "xscale",
                    RVal::dbl_vec(vec![
                        RDouble::from_f64(entry.transform.xscale[0]),
                        RDouble::from_f64(entry.transform.xscale[1]),
                    ]),
                ),
                (
                    "yscale",
                    RVal::dbl_vec(vec![
                        RDouble::from_f64(entry.transform.yscale[0]),
                        RDouble::from_f64(entry.transform.yscale[1]),
                    ]),
                ),
                ("clip", RVal::scalar_bool(entry.clip)),
            ],
            vec!["viewport"],
        )
    }

    /// Evaluates all `grid::` builtins (`unit`, `gpar`, `viewport`, `pushViewport`..`downViewport`, `*Grob`, `grid.*`).
    ///
    /// # Arguments
    /// * `name` - `grid::` builtin function name.
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates `E1501` `NoActiveGraphicsDevice`, `E1502` `GraphicsViewportInvalid`, or coercion errors.
    #[allow(clippy::too_many_lines)]
    fn eval_grid_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        match name {
            "unit" => {
                let xs = as_f64_vec(
                    Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null),
                    warns,
                );
                let u_strs =
                    as_chr_vec(Self::arg_by_tag_or_pos(args, "units", 1).unwrap_or(&RVal::Null));
                if xs.is_empty() || u_strs.is_empty() {
                    return Err(RookError::GraphicsViewportInvalid {
                        detail: "'x' and 'units' must have length > 0 in unit()".to_owned(),
                    });
                }
                let data_strs = Self::arg_by_tag_or_pos(args, "data", 2)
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
            "unit.c" => {
                let mut items: Vec<(f64, CoordUnit, Option<String>)> = Vec::new();
                for (_, v) in args {
                    items.extend(parse_unit_triples_rval(Some(v), &[], CoordUnit::Npc, warns));
                }
                Ok(EvalOutput::vis(make_grid_unit_rval(&items)))
            }
            "convertX" | "convertY" | "convertWidth" | "convertHeight" => {
                let vp = self.active_grid_transform_ensured(false);
                let exprs: Vec<UnitExpr> = parse_unit_triples_rval(
                    Self::arg_by_tag_or_pos(args, "x", 0),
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
                let to_str = opt_str(Self::arg_by_tag_or_pos(args, "unitTo", 1), "npc");
                let target_u = CoordUnit::from_unit_str(&to_str)?;
                let val_only = opt_bool(
                    Self::arg_by_tag_or_pos(args, "valueOnly", 2),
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
            "gpar" => {
                let mut pairs: Vec<(&str, RVal)> = Vec::with_capacity(args.len());
                let mut names = Vec::with_capacity(args.len());
                let mut elems = Vec::with_capacity(args.len());
                for (tag_opt, val) in args {
                    if let Some(tag) = tag_opt {
                        names.push(Some(tag.clone()));
                        elems.push(val.clone());
                    }
                }
                let _ = &mut pairs;
                Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
                    elems,
                    is_pairlist: false,
                    is_expr_vec: false,
                    attrs: RAttrs {
                        names: Some(names),
                        class: Some(vec!["gpar".to_owned()]),
                        ..RAttrs::default()
                    },
                }))))
            }
            "get.gpar" => {
                let vp = self.active_grid_transform_ensured(false);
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
                let filter_opt =
                    Self::arg_by_tag_or_pos(args, "names", 0).and_then(non_null_arg_ref);
                let selected: Vec<(&str, RVal)> = filter_opt.map_or_else(
                    || all.to_vec(),
                    |fv| {
                        let req = as_chr_vec(fv);
                        req.into_iter()
                            .flatten()
                            .filter_map(|qn| {
                                all.iter()
                                    .find(|(k, _)| *k == qn.as_str())
                                    .map(|(k, v)| (*k, v.clone()))
                            })
                            .collect()
                    },
                );
                Ok(EvalOutput::vis(build_classed_list(selected, vec!["gpar"])))
            }
            "grid.layout" => {
                let nrow = Self::arg_by_tag_or_pos(args, "nrow", 0)
                    .and_then(|v| to_int_vec(v, warns).ok())
                    .and_then(|iv| iv.first().copied())
                    .and_then(RInteger::to_finite_i32)
                    .unwrap_or(1)
                    .max(1);
                let ncol = Self::arg_by_tag_or_pos(args, "ncol", 1)
                    .and_then(|v| to_int_vec(v, warns).ok())
                    .and_then(|iv| iv.first().copied())
                    .and_then(RInteger::to_finite_i32)
                    .unwrap_or(1)
                    .max(1);
                let widths = Self::arg_by_tag_or_pos(args, "widths", 2)
                    .cloned()
                    .unwrap_or_else(|| {
                        let cnt = usize::try_from(ncol).unwrap_or(1);
                        make_grid_unit_rval(&vec![
                            (1.0 / usize_to_pt_f64(cnt), CoordUnit::Npc, None);
                            cnt
                        ])
                    });
                let heights = Self::arg_by_tag_or_pos(args, "heights", 3)
                    .cloned()
                    .unwrap_or_else(|| {
                        let cnt = usize::try_from(nrow).unwrap_or(1);
                        make_grid_unit_rval(&vec![
                            (1.0 / usize_to_pt_f64(cnt), CoordUnit::Npc, None);
                            cnt
                        ])
                    });
                let respect = opt_bool(
                    Self::arg_by_tag_or_pos(args, "respect", 4),
                    false,
                    "respect",
                );
                Ok(EvalOutput::vis(build_classed_list(
                    vec![
                        ("nrow", RVal::scalar_int(RInteger::from_raw_abi(nrow))),
                        ("ncol", RVal::scalar_int(RInteger::from_raw_abi(ncol))),
                        ("widths", widths),
                        ("heights", heights),
                        ("respect", RVal::scalar_bool(respect)),
                    ],
                    vec!["layout"],
                )))
            }
            "viewport" => {
                let def_u = opt_str(Self::arg_by_tag_or_pos(args, "default.units", 4), "npc");
                let def_cu = CoordUnit::from_unit_str(&def_u)?;
                let to_u_rval =
                    |arg_opt: Option<&RVal>, fb: f64, w: &mut Vec<&'static str>| -> RVal {
                        let items = parse_unit_triples_rval(arg_opt, &[fb], def_cu, w);
                        make_grid_unit_rval(&items)
                    };
                let x_u = to_u_rval(Self::arg_by_tag_or_pos(args, "x", 0), 0.5, warns);
                let y_u = to_u_rval(Self::arg_by_tag_or_pos(args, "y", 1), 0.5, warns);
                let w_u = to_u_rval(Self::arg_by_tag_or_pos(args, "width", 2), 1.0, warns);
                let h_u = to_u_rval(Self::arg_by_tag_or_pos(args, "height", 3), 1.0, warns);
                let just = Self::arg_by_tag_or_pos(args, "just", 5)
                    .cloned()
                    .unwrap_or_else(|| RVal::scalar_str("centre".to_owned()));
                let gp = Self::arg_by_tag_or_pos(args, "gp", 6)
                    .cloned()
                    .unwrap_or(RVal::Null);
                let clip = Self::arg_by_tag_or_pos(args, "clip", 7)
                    .cloned()
                    .unwrap_or_else(|| RVal::scalar_str("inherit".to_owned()));
                let xscale =
                    match Self::arg_by_tag_or_pos(args, "xscale", 8).and_then(non_null_arg_ref) {
                        Some(xs) => {
                            let r = parse_finite_range2(xs, "xscale", warns)?;
                            if (r[1] - r[0]).abs() <= f64::EPSILON {
                                return Err(RookError::GraphicsViewportInvalid {
                                    detail: format!("degenerate viewport 'xscale' {r:?}"),
                                });
                            }
                            RVal::dbl_vec(vec![RDouble::from_f64(r[0]), RDouble::from_f64(r[1])])
                        }
                        None => RVal::dbl_vec(vec![RDouble::ZERO, RDouble::ONE]),
                    };
                let yscale =
                    match Self::arg_by_tag_or_pos(args, "yscale", 9).and_then(non_null_arg_ref) {
                        Some(ys) => {
                            let r = parse_finite_range2(ys, "yscale", warns)?;
                            if (r[1] - r[0]).abs() <= f64::EPSILON {
                                return Err(RookError::GraphicsViewportInvalid {
                                    detail: format!("degenerate viewport 'yscale' {r:?}"),
                                });
                            }
                            RVal::dbl_vec(vec![RDouble::from_f64(r[0]), RDouble::from_f64(r[1])])
                        }
                        None => RVal::dbl_vec(vec![RDouble::ZERO, RDouble::ONE]),
                    };
                let vp_name = opt_str(Self::arg_by_tag_or_pos(args, "name", 14), "GRID.VP.1");
                let layout_val = Self::arg_by_tag_or_pos(args, "layout", 11)
                    .cloned()
                    .unwrap_or(RVal::Null);
                Ok(EvalOutput::vis(build_classed_list(
                    vec![
                        ("x", x_u),
                        ("y", y_u),
                        ("width", w_u),
                        ("height", h_u),
                        ("just", just),
                        ("gp", gp),
                        ("clip", clip),
                        ("xscale", xscale),
                        ("yscale", yscale),
                        ("layout", layout_val),
                        ("name", RVal::scalar_str(vp_name)),
                    ],
                    vec!["viewport"],
                )))
            }
            "grid.newpage" => {
                self.ensure_open_graphics_device();
                let active = self.graphics_mgr.active_id;
                for (&id, dev) in &mut self.graphics_mgr.devices {
                    if Some(id) == active {
                        dev.start_fresh_page();
                    }
                }
                Ok(EvalOutput::invis(RVal::Null))
            }
            "pushViewport" => {
                self.ensure_open_graphics_device();
                for (_, vp_arg) in args {
                    self.push_single_grid_viewport(vp_arg, warns)?;
                }
                let mut cur_rval = RVal::Null;
                let active = self.graphics_mgr.active_id;
                for (&id, dev) in &self.graphics_mgr.devices {
                    if Some(id) == active {
                        cur_rval = Self::grid_entry_to_rval(&current_grid_entry(dev));
                    }
                }
                Ok(EvalOutput::invis(cur_rval))
            }
            "popViewport" => {
                let n = Self::arg_by_tag_or_pos(args, "n", 0)
                    .and_then(|v| to_int_vec(v, warns).ok())
                    .and_then(|iv| iv.first().copied())
                    .and_then(RInteger::to_finite_i32)
                    .and_then(|i| usize::try_from(i).ok())
                    .unwrap_or(1);
                let cur = self.pop_grid_viewports(n)?;
                Ok(EvalOutput::invis(Self::grid_entry_to_rval(&cur)))
            }
            "upViewport" => {
                let n = Self::arg_by_tag_or_pos(args, "n", 0)
                    .and_then(|v| to_int_vec(v, warns).ok())
                    .and_then(|iv| iv.first().copied())
                    .and_then(RInteger::to_finite_i32)
                    .and_then(|i| usize::try_from(i).ok())
                    .unwrap_or(1);
                let dev = self.graphics_mgr.active_device_mut("upViewport")?;
                let depth = dev.grid_nav_idx;
                if n > depth {
                    return Err(RookError::GraphicsViewportInvalid {
                        detail: "cannot navigate above 'ROOT' in upViewport()".to_owned(),
                    });
                }
                let steps = if n == 0 { depth } else { n };
                for _ in 0..steps {
                    let popped_vec: Vec<_> = dev.grid_stack.drain(dev.grid_nav_idx..).collect();
                    dev.grid_nav_idx = dev.grid_nav_idx.saturating_sub(1);
                    for popped in popped_vec {
                        for parent in dev.grid_stack.iter_mut().rev().take(1) {
                            parent.remembered_children.retain(|c| c.name != popped.name);
                            parent.remembered_children.push(popped.clone());
                        }
                    }
                }
                let cur = current_grid_entry(dev);
                Ok(EvalOutput::invis(Self::grid_entry_to_rval(&cur)))
            }
            "downViewport" | "seekViewport" => {
                let target_name = opt_str(Self::arg_by_tag_or_pos(args, "name", 0), "");
                let dev = self.graphics_mgr.active_device_mut("downViewport")?;
                if name == "seekViewport" {
                    while dev.grid_nav_idx > 0 {
                        let popped_vec: Vec<_> = dev.grid_stack.drain(dev.grid_nav_idx..).collect();
                        dev.grid_nav_idx = dev.grid_nav_idx.saturating_sub(1);
                        for popped in popped_vec {
                            for parent in dev.grid_stack.iter_mut().rev().take(1) {
                                parent.remembered_children.retain(|c| c.name != popped.name);
                                parent.remembered_children.push(popped.clone());
                            }
                        }
                    }
                }
                if target_name == "ROOT" && dev.grid_nav_idx == 0 {
                    return Ok(EvalOutput::invis(RVal::scalar_int(RInteger::ZERO)));
                }
                let chain = dev
                    .grid_stack
                    .get(dev.grid_nav_idx)
                    .and_then(|cur| find_grid_path_to_child(cur, &target_name))
                    .ok_or_else(|| RookError::GraphicsViewportInvalid {
                        detail: format!("viewport '{target_name}' was not found"),
                    })?;
                let depth_added = i32::try_from(chain.len()).unwrap_or(1);
                for entry in chain {
                    dev.grid_stack.push(entry);
                    dev.grid_nav_idx = dev.grid_stack.len().saturating_sub(1);
                }
                Ok(EvalOutput::invis(RVal::scalar_int(RInteger::from_raw_abi(
                    depth_added,
                ))))
            }
            "current.viewport" | "current.vpTree" => {
                self.ensure_open_graphics_device();
                let mut cur_rval = RVal::Null;
                let active = self.graphics_mgr.active_id;
                for (&id, dev) in &self.graphics_mgr.devices {
                    if Some(id) == active {
                        cur_rval = Self::grid_entry_to_rval(&current_grid_entry(dev));
                    }
                }
                Ok(EvalOutput::vis(cur_rval))
            }
            "gList" => {
                let mut elems = Vec::new();
                for (_, v) in args {
                    if let Some(nv) = non_null_arg_ref(v) {
                        elems.push(nv.clone());
                    }
                }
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
            "grob" | "gTree" => {
                let is_tree = name == "gTree";
                let mut pairs: Vec<(&str, RVal)> = Vec::new();
                let mut names = Vec::new();
                let mut elems = Vec::new();
                for (t_opt, v) in args {
                    if let Some(t) = t_opt {
                        names.push(Some(t.clone()));
                        elems.push(v.clone());
                    }
                }
                let _ = &mut pairs;
                let mut classes = Vec::new();
                if let Some(cl_v) = Self::arg_by_tag(args, "cl")
                    && let Some(cl_s) = as_chr_vec(cl_v).first().cloned().flatten()
                {
                    classes.push(cl_s);
                }
                if is_tree {
                    classes.push("gTree".to_owned());
                }
                classes.push("grob".to_owned());
                classes.push("gDesc".to_owned());
                Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
                    elems,
                    is_pairlist: false,
                    is_expr_vec: false,
                    attrs: RAttrs {
                        names: Some(names),
                        class: Some(classes),
                        ..RAttrs::default()
                    },
                }))))
            }
            "grid.draw" => {
                let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                self.render_grob_tree(x, warns)?;
                Ok(EvalOutput::invis(RVal::Null))
            }
            _ => {
                // Unified `<kind>Grob` + `grid.<kind>` constructor & optional immediate draw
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
                let pos_order: &[&str] = match kind {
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
                };
                let mut names = vec![Some("grob_kind".to_owned())];
                let mut elems = vec![RVal::scalar_str(kind.to_owned())];
                for (idx, &p_name) in pos_order.iter().enumerate() {
                    if let Some(val) = Self::arg_by_tag_or_pos(args, p_name, idx) {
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
                let should_draw = if draw_default {
                    opt_bool(Self::arg_by_tag(args, "draw"), true, "draw")
                } else {
                    false
                };
                if should_draw {
                    self.render_grob_tree(&grob_obj, warns)?;
                    Ok(EvalOutput::invis(grob_obj))
                } else {
                    Ok(EvalOutput::vis(grob_obj))
                }
            }
        }
    }
}

// =============================================================================
// 7. High-Level S3 Generics & Composite Charts (`plot`, `plot.formula`, `plot.lm`, `Axis`, `boxplot`, `curve`, `qq*`, `pairs`, `matplot`, `dotchart`, `stripchart`, `filled.contour`)
// =============================================================================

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
    (1..=n)
        .map(|i| ((usize_to_pt_f64(i) - a) / (nf + 1.0 - 2.0 * a)).clamp(1e-9, 1.0 - 1e-9))
        .collect()
}

impl Vm {
    /// Evaluates S3 generic `graphics::plot(x, y, ...)`, dispatching to `plot.<class>` (`plot.formula`, `plot.lm`, user S3 methods)
    /// and falling back to `plot.default`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `env_id` - Caller lexical environment ID.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates S3 method or `plot.default` errors.
    fn eval_base_plot_generic(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let first = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        if first.is_object()
            && let Some((mname, mfn, rem)) = self.find_s3_op_or_group("plot", None, first, env_id)
        {
            let ctx = crate::vm::S3ActiveContext {
                generic: "plot".to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: args.to_vec(),
                search_env: env_id,
            };
            return self.invoke_s3_method_with_ctx(mfn, ctx);
        }
        let mut warns = Vec::new();
        let out = self.eval_base_plot_default(args, &mut warns)?;
        self.flush_warnings(warns, env_id)?;
        Ok(out)
    }

    /// Evaluates `graphics::plot.formula(formula, data = NULL, ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `env_id` - Caller lexical environment ID.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates formula evaluation or plotting errors.
    fn eval_base_plot_formula(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let f_arg = Self::arg_by_tag_or_pos(args, "formula", 0)
            .or_else(|| Self::arg_by_tag(args, "x"))
            .ok_or_else(|| rt_err("'formula' is missing in plot.formula()"))?;
        let f_val = crate::stats_models::coerce_to_formula(f_arg, env_id)?;
        let mut mf_args = vec![(Some("formula".to_owned()), f_val)];
        if let Some(dv) = Self::arg_by_tag_or_pos(args, "data", 1).and_then(non_null_arg_ref) {
            mf_args.push((Some("data".to_owned()), dv.clone()));
        }
        let (mf, spec) = self.build_model_frame_and_spec(&mf_args, env_id)?;
        if spec.response_expr.is_none() || spec.rhs_var_exprs.is_empty() {
            return Err(rt_err("plot.formula requires 'y ~ x' formula").into());
        }
        let (cols, col_names) =
            crate::dataframe::as_data_frame_list(&mf).map_or((&[][..], Vec::new()), |lb| {
                let nms = lb.attrs.names.clone().unwrap_or_default();
                (lb.elems.as_slice(), nms)
            });
        let y_col = cols.first().cloned().unwrap_or(RVal::Null);
        let x_col = cols.get(1).cloned().unwrap_or(RVal::Null);
        let ylab_def = col_names.first().cloned().flatten().unwrap_or_default();
        let xlab_def = col_names.get(1).cloned().flatten().unwrap_or_default();

        let is_cat = x_col.typeof_str() == "character"
            || x_col
                .attrs()
                .and_then(|a| a.class.as_ref())
                .is_some_and(|cl| cl.iter().any(|c| c == "factor"));
        if is_cat {
            return self.eval_base_boxplot_formula(args, env_id, warns);
        }
        let mut fwd = vec![(Some("x".to_owned()), x_col), (Some("y".to_owned()), y_col)];
        if Self::arg_by_tag(args, "xlab").is_none() {
            fwd.push((Some("xlab".to_owned()), RVal::scalar_str(xlab_def)));
        }
        if Self::arg_by_tag(args, "ylab").is_none() {
            fwd.push((Some("ylab".to_owned()), RVal::scalar_str(ylab_def)));
        }
        for (t_opt, v) in args {
            if let Some(t) = t_opt
                && !matches!(t.as_str(), "formula" | "data" | "x" | "y")
            {
                fwd.push((Some(t.clone()), v.clone()));
            }
        }
        self.eval_base_plot_default(&fwd, warns)
            .map_err(EvalFlow::from)
    }

    /// Evaluates `graphics::plot.lm(x, which = c(1, 2), ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates invalid `"lm"` object or plotting errors.
    fn eval_base_plot_lm(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let lm_obj = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let fitted = list_field(lm_obj, "fitted.values")
            .cloned()
            .ok_or_else(|| {
                rt_err("argument is not a valid 'lm' object (missing 'fitted.values')")
            })?;
        let resids = list_field(lm_obj, "residuals")
            .cloned()
            .ok_or_else(|| rt_err("argument is not a valid 'lm' object (missing 'residuals')"))?;
        let which_vec: Vec<i32> = Self::arg_by_tag_or_pos(args, "which", 1)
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
                let _ = self.eval_base_qqnorm(
                    &[
                        (Some("y".to_owned()), resids.clone()),
                        (
                            Some("main".to_owned()),
                            RVal::scalar_str("Normal Q-Q".to_owned()),
                        ),
                    ],
                    warns,
                )?;
                let _ = self.eval_base_qqline(&[(Some("y".to_owned()), resids.clone())], warns)?;
            } else {
                let _ = self.eval_base_plot_default(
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
                let _ = self.eval_base_abline(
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

    /// Evaluates S3 generic `graphics::Axis(x = NULL, at = NULL, ..., side, labels = NULL)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `env_id` - Caller lexical environment ID.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible numeric vector of tick positions.
    ///
    /// # Errors
    /// Propagates S3 method or `axis()` errors.
    fn eval_base_axis_generic(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        if let Some(xv) = Self::arg_by_tag_or_pos(args, "x", 0).and_then(non_null_arg_ref)
            && xv.is_object()
            && let Some((mname, mfn, rem)) = self.find_s3_op_or_group("Axis", None, xv, env_id)
        {
            let ctx = crate::vm::S3ActiveContext {
                generic: "Axis".to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: args.to_vec(),
                search_env: env_id,
            };
            return self.invoke_s3_method_with_ctx(mfn, ctx);
        }
        let mut fwd = Vec::new();
        if let Some(sv) = Self::arg_by_tag_or_pos(args, "side", 2) {
            fwd.push((Some("side".to_owned()), sv.clone()));
        }
        if let Some(av) = Self::arg_by_tag_or_pos(args, "at", 1) {
            fwd.push((Some("at".to_owned()), av.clone()));
        }
        if let Some(lv) = Self::arg_by_tag_or_pos(args, "labels", 3) {
            fwd.push((Some("labels".to_owned()), lv.clone()));
        }
        self.eval_base_axis(&fwd, warns).map_err(EvalFlow::from)
    }

    /// Evaluates S3 generic `graphics::boxplot(x, ...)`, dispatching to `boxplot.formula` or user S3 methods
    /// and falling back to `boxplot.default`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `env_id` - Caller lexical environment ID.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Boxplot summary list [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates S3 method or `boxplot.default` errors.
    fn eval_base_boxplot_generic(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let first = Self::arg_by_tag_or_pos(args, "x", 0)
            .or_else(|| Self::arg_by_tag(args, "formula"))
            .unwrap_or(&RVal::Null);
        if first.is_object()
            && let Some((mname, mfn, rem)) =
                self.find_s3_op_or_group("boxplot", None, first, env_id)
        {
            let ctx = crate::vm::S3ActiveContext {
                generic: "boxplot".to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: args.to_vec(),
                search_env: env_id,
            };
            return self.invoke_s3_method_with_ctx(mfn, ctx);
        }
        Ok(self.eval_base_boxplot(args, warns))
    }

    /// Evaluates `graphics::boxplot.formula(formula, data = NULL, ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `env_id` - Caller lexical environment ID.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Boxplot summary list [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates formula parsing or `boxplot.default` errors.
    fn eval_base_boxplot_formula(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let f_arg = Self::arg_by_tag_or_pos(args, "formula", 0)
            .or_else(|| Self::arg_by_tag(args, "x"))
            .ok_or_else(|| rt_err("'formula' missing in boxplot.formula()"))?;
        let f_val = crate::stats_models::coerce_to_formula(f_arg, env_id)?;
        let mut mf_args = vec![(Some("formula".to_owned()), f_val)];
        if let Some(dv) = Self::arg_by_tag_or_pos(args, "data", 1).and_then(non_null_arg_ref) {
            mf_args.push((Some("data".to_owned()), dv.clone()));
        }
        let (mf, spec) = self.build_model_frame_and_spec(&mf_args, env_id)?;
        if spec.response_expr.is_none() || spec.rhs_var_exprs.is_empty() {
            return Err(rt_err("boxplot.formula requires 'response ~ group' formula").into());
        }
        let cols =
            crate::dataframe::as_data_frame_list(&mf).map_or(&[][..], |lb| lb.elems.as_slice());
        let y_vals = as_r_dbl_vec(cols.first().unwrap_or(&RVal::Null), warns);
        let fp = crate::relational::coerce_to_factor_parts(cols.get(1).unwrap_or(&RVal::Null))
            .unwrap_or(crate::relational::FactorParts {
                codes: Vec::new(),
                levels: Vec::new(),
                is_ordered: false,
            });
        let n_lvls = fp.levels.len().max(1);
        let mut buckets: Vec<Vec<RDouble>> = vec![Vec::new(); n_lvls];
        for (yd, code) in y_vals.into_iter().zip(fp.codes) {
            if let Ok(bi) = usize::try_from(code.raw_abi().wrapping_sub(1))
                && let Some(b) = buckets.get_mut(bi)
            {
                b.push(yd);
            }
        }
        let grp_list = RVal::List(Rc::new(ListBox {
            elems: buckets.into_iter().map(RVal::dbl_vec).collect(),
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(fp.levels.into_iter().map(Some).collect()),
                ..RAttrs::default()
            },
        }));
        let mut fwd = vec![(Some("x".to_owned()), grp_list)];
        for (t_opt, v) in args {
            if let Some(t) = t_opt
                && !matches!(t.as_str(), "formula" | "data" | "x")
            {
                fwd.push((Some(t.clone()), v.clone()));
            }
        }
        Ok(self.eval_base_boxplot(&fwd, warns))
    }

    /// NSE entry point invoked by `Vm::eval_expr` for `curve(expr, from = 0, to = 1, n = 101, ...)`
    /// so `expr` (e.g. `x^2 + sin(x)`) is captured unevaluated when not already a function!
    ///
    /// # Arguments
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` call arguments.
    /// * `env_id` - Caller lexical environment ID.
    ///
    /// # Returns
    /// Invisible `list(x = ..., y = ...)`.
    ///
    /// # Errors
    /// Propagates expression evaluation or plotting errors.
    pub fn eval_curve_nse_special(
        &mut self,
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
                    && let Ok(v) = self.lookup_var(env_id, sym, false)
                    && matches!(v, RVal::Closure(_) | RVal::Builtin(_))
                {
                    v
                } else {
                    a_expr.clone()
                };
                eval_args.push((Some("expr".to_owned()), captured));
            } else {
                eval_args.push((t_opt.clone(), self.eval_expr(a_expr, env_id)?.value));
            }
        }
        let mut warns = Vec::new();
        let out = self.eval_base_curve_evaluated(&eval_args, env_id, &mut warns)?;
        self.flush_warnings(warns, env_id)?;
        Ok(out)
    }

    /// Evaluates `graphics::curve(expr, from = 0, to = 1, n = 101, add = FALSE, type = "l", xname = "x", ...)`
    /// on already-prepared arguments (`expr` may be a `Closure`, `Builtin`, `Call`, or `Symbol`).
    ///
    /// # Arguments
    /// * `args` - Prepared `(tag, RVal)` pairs.
    /// * `env_id` - Caller lexical environment ID.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `list(x = ..., y = ...)`.
    ///
    /// # Errors
    /// Propagates evaluation or length mismatch errors.
    fn eval_base_curve_evaluated(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let expr_val = Self::arg_by_tag_or_pos(args, "expr", 0)
            .cloned()
            .ok_or_else(|| rt_err("argument 'expr' is missing in curve()"))?;
        let add = opt_bool(Self::arg_by_tag_or_pos(args, "add", 4), false, "add");
        let def_lims = if add {
            self.graphics_mgr
                .active_id
                .and_then(|id| self.graphics_mgr.devices.get(&id))
                .map_or([0.0, 1.0], |d| [d.par.usr[0], d.par.usr[1]])
        } else {
            [0.0, 1.0]
        };
        let from = opt_f64(Self::arg_by_tag_or_pos(args, "from", 1), def_lims[0], warns);
        let to = opt_f64(Self::arg_by_tag_or_pos(args, "to", 2), def_lims[1], warns);
        let n = Self::arg_by_tag_or_pos(args, "n", 3)
            .and_then(|v| to_int_vec(v, warns).ok())
            .and_then(|iv| iv.first().copied())
            .and_then(RInteger::to_finite_i32)
            .and_then(|i| usize::try_from(i).ok())
            .unwrap_or(101)
            .max(2);
        let xname = opt_str(Self::arg_by_tag(args, "xname"), "x");

        let xs_dbl: Vec<RDouble> = (0..n)
            .map(|i| {
                let t = usize_to_pt_f64(i) / usize_to_pt_f64(n.saturating_sub(1));
                RDouble::from_f64(from + t * (to - from))
            })
            .collect();
        let x_rval = RVal::dbl_vec(xs_dbl.clone());

        let y_rval = if matches!(expr_val, RVal::Closure(_) | RVal::Builtin(_)) {
            let call = RVal::make_call(expr_val, vec![(None, x_rval.clone())]);
            self.eval_expr(&call, env_id)?.value
        } else {
            let eval_eid = self.alloc_env(Some(env_id));
            self.set_var(eval_eid, xname.clone(), x_rval.clone());
            self.eval_expr(&expr_val, eval_eid)?.value
        };
        let ys_dbl = as_r_dbl_vec(&y_rval, warns);
        if ys_dbl.len() != xs_dbl.len() {
            return Err(
                rt_err("'expr' did not evaluate to an object of length 'n' in curve()").into(),
            );
        }
        let plot_type = opt_str(Self::arg_by_tag_or_pos(args, "type", 5), "l");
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
            let _ = self.eval_base_points_or_lines(true, &fwd, warns)?;
        } else {
            if Self::arg_by_tag(args, "xlab").is_none() {
                fwd.push((Some("xlab".to_owned()), RVal::scalar_str(xname)));
            }
            let _ = self.eval_base_plot_default(&fwd, warns)?;
        }
        Ok(EvalOutput::invis(build_classed_list(
            vec![("x", x_rval), ("y", RVal::dbl_vec(ys_dbl))],
            Vec::new(),
        )))
    }

    /// Evaluates `stats`/`graphics` `qqnorm(y, ylim, main = "Normal Q-Q Plot", xlab = "Theoretical Quantiles", ylab = "Sample Quantiles", plot.it = TRUE, ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// `list(x = theoretical_q, y = sample_y)` (invisible when `plot.it = TRUE`).
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `y` has no finite observations.
    fn eval_base_qqnorm(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let y_arg = Self::arg_by_tag_or_pos(args, "y", 0).unwrap_or(&RVal::Null);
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
                    rook_rt::distributions::qnorm(p, 0.0, 1.0, TailSide::Lower, ProbScale::Linear),
                )
            })
            .collect();
        orig_qs.sort_by_key(|&(orig_i, _)| orig_i);

        let plot_it = opt_bool(Self::arg_by_tag(args, "plot.it"), true, "plot.it");
        let x_rv = RVal::dbl_vec(
            orig_qs
                .into_iter()
                .map(|(_, q)| RDouble::from_f64(q))
                .collect(),
        );
        let y_rv = RVal::dbl_vec(raw_y.into_iter().map(RDouble::from_f64).collect());
        if plot_it {
            let main_v = Self::arg_by_tag(args, "main")
                .cloned()
                .unwrap_or_else(|| RVal::scalar_str("Normal Q-Q Plot".to_owned()));
            let xlab_v = Self::arg_by_tag(args, "xlab")
                .cloned()
                .unwrap_or_else(|| RVal::scalar_str("Theoretical Quantiles".to_owned()));
            let ylab_v = Self::arg_by_tag(args, "ylab")
                .cloned()
                .unwrap_or_else(|| RVal::scalar_str("Sample Quantiles".to_owned()));
            let mut fwd = vec![
                (Some("x".to_owned()), x_rv.clone()),
                (Some("y".to_owned()), y_rv.clone()),
                (Some("main".to_owned()), main_v),
                (Some("xlab".to_owned()), xlab_v),
                (Some("ylab".to_owned()), ylab_v),
            ];
            for k in ["col", "pch", "cex", "ylim", "xlim"] {
                if let Some(v) = Self::arg_by_tag(args, k) {
                    fwd.push((Some(k.to_owned()), v.clone()));
                }
            }
            let _ = self.eval_base_plot_default(&fwd, warns);
        }
        let res = RVal::List(Rc::new(ListBox {
            elems: vec![x_rv, y_rv],
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(vec![Some("x".to_owned()), Some("y".to_owned())]),
                ..RAttrs::default()
            },
        }));
        Ok(if plot_it {
            EvalOutput::invis(res)
        } else {
            EvalOutput::vis(res)
        })
    }

    /// Evaluates `qqline(y, probs = c(0.25, 0.75), ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates empty `y` or `abline` errors.
    fn eval_base_qqline(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let y_arg = Self::arg_by_tag_or_pos(args, "y", 0).unwrap_or(&RVal::Null);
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
        let x_q1 =
            rook_rt::distributions::qnorm(0.25, 0.0, 1.0, TailSide::Lower, ProbScale::Linear);
        let x_q3 =
            rook_rt::distributions::qnorm(0.75, 0.0, 1.0, TailSide::Lower, ProbScale::Linear);
        let slope = (y_q3 - y_q1) / (x_q3 - x_q1);
        let intercept = y_q1 - slope * x_q1;
        let mut fwd = vec![
            (Some("a".to_owned()), scalar_f64(intercept)),
            (Some("b".to_owned()), scalar_f64(slope)),
        ];
        for k in ["col", "lty", "lwd"] {
            if let Some(v) = Self::arg_by_tag(args, k) {
                fwd.push((Some(k.to_owned()), v.clone()));
            }
        }
        self.eval_base_abline(&fwd, warns)
    }

    /// Evaluates `qqplot(x, y, plot.it = TRUE, xlab = "x", ylab = "y", ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// `list(x = sx, y = sy)` (invisible when `plot.it = TRUE`).
    ///
    /// # Errors
    /// Propagates empty vector or plotting errors.
    fn eval_base_qqplot(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let mut sx: Vec<f64> = as_r_dbl_vec(
            Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null),
            warns,
        )
        .into_iter()
        .map(RDouble::to_f64)
        .filter(|v| v.is_finite())
        .collect();
        let mut sy: Vec<f64> = as_r_dbl_vec(
            Self::arg_by_tag_or_pos(args, "y", 1).unwrap_or(&RVal::Null),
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
        let plot_it = opt_bool(Self::arg_by_tag(args, "plot.it"), true, "plot.it");
        let x_rv = RVal::dbl_vec(qx);
        let y_rv = RVal::dbl_vec(qy);
        if plot_it {
            let _ = self.eval_base_plot_default(
                &[
                    (Some("x".to_owned()), x_rv.clone()),
                    (Some("y".to_owned()), y_rv.clone()),
                    (
                        Some("xlab".to_owned()),
                        Self::arg_by_tag(args, "xlab")
                            .cloned()
                            .unwrap_or_else(|| RVal::scalar_str("x".to_owned())),
                    ),
                    (
                        Some("ylab".to_owned()),
                        Self::arg_by_tag(args, "ylab")
                            .cloned()
                            .unwrap_or_else(|| RVal::scalar_str("y".to_owned())),
                    ),
                ],
                warns,
            );
        }
        let res = RVal::List(Rc::new(ListBox {
            elems: vec![x_rv, y_rv],
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(vec![Some("x".to_owned()), Some("y".to_owned())]),
                ..RAttrs::default()
            },
        }));
        Ok(if plot_it {
            EvalOutput::invis(res)
        } else {
            EvalOutput::vis(res)
        })
    }

    /// Evaluates `graphics::pairs(x, labels, main = NULL, ...)` scatterplot matrix.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates `< 2` column or plotting errors.
    fn eval_base_pairs(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let x_arg = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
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
            let cnames = x_arg
                .attrs()
                .and_then(|a| a.dimnames.as_ref())
                .and_then(|dn| dn.get(1))
                .and_then(Clone::clone)
                .unwrap_or_default();
            for c in 0..nc {
                let slice: Vec<RDouble> = flat
                    .iter()
                    .skip(c.saturating_mul(nr))
                    .take(nr)
                    .copied()
                    .collect();
                cols_data.push(RVal::dbl_vec(slice));
                let def_nm = format!("Var {}", c.saturating_add(1));
                labels.push(cnames.get(c).cloned().flatten().unwrap_or(def_nm));
            }
        }
        if cols_data.len() < 2 {
            return Err(rt_err("'x' must have at least 2 columns in pairs()"));
        }
        if let Some(lv) = Self::arg_by_tag_or_pos(args, "labels", 1).and_then(non_null_arg_ref) {
            for (idx, opt_s) in as_chr_vec(lv).into_iter().enumerate() {
                if let Some(dst) = labels.get_mut(idx)
                    && let Some(s) = opt_s
                {
                    *dst = s;
                }
            }
        }

        self.ensure_open_graphics_device();
        let k = cols_data.len();
        let mut prev_par = ([1, 1], true, [5.1, 4.1, 4.1, 2.1]);
        let active = self.graphics_mgr.active_id;
        for (&id, dev) in &mut self.graphics_mgr.devices {
            if Some(id) == active {
                prev_par = (dev.par.mfgrid, dev.par.mf_by_row, dev.par.mar);
                dev.par.mfgrid = [k, k];
                dev.par.mf_by_row = true;
                dev.par.mf_next_cell = 0;
                dev.par.mar = [2.0, 2.0, 2.0, 2.0];
                dev.par
                    .recompute_plt_from_margins(dev.width_pt, dev.height_pt);
            }
        }

        for r in 0..k {
            for c in 0..k {
                if r == c {
                    self.begin_auto_base_plot();
                    let _ = self.apply_plot_window([0.0, 1.0], [0.0, 1.0], "", None);
                    let _ = self.eval_base_box(&[], warns);
                    let lbl = labels.get(r).cloned().unwrap_or_default();
                    let _ = self.eval_base_text(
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
                    let _ = self.eval_base_plot_default(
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

        let active = self.graphics_mgr.active_id;
        for (&id, dev) in &mut self.graphics_mgr.devices {
            if Some(id) == active {
                dev.par.mfgrid = prev_par.0;
                dev.par.mf_by_row = prev_par.1;
                dev.par.mf_next_cell = 0;
                dev.par.mar = prev_par.2;
                dev.par.fig = [0.0, 1.0, 0.0, 1.0];
                dev.par
                    .recompute_plt_from_margins(dev.width_pt, dev.height_pt);
            }
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `graphics::matplot`, `matlines`, and `matpoints`.
    ///
    /// # Arguments
    /// * `name` - `"matplot"`, `"matlines"`, or `"matpoints"`.
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates row-count mismatch or plotting errors.
    #[allow(clippy::too_many_lines)]
    fn eval_base_matplot(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let to_mat_cols = |v: &RVal, w: &mut Vec<&'static str>| -> (usize, usize, Vec<f64>) {
            let dbls = as_f64_vec(v, w);
            if let Some(dims) = v.attrs().and_then(|a| a.dim.as_ref())
                && dims.len() == 2
            {
                (slice_get(dims, 0, 0), slice_get(dims, 1, 0), dbls)
            } else {
                (dbls.len(), 1, dbls)
            }
        };

        let x_arg = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let y_opt = Self::arg_by_tag_or_pos(args, "y", 1).and_then(non_null_arg_ref);
        let ((nr_x, nc_x, flat_x), (nr_y, nc_y, flat_y)) = if let Some(yv) = y_opt {
            (to_mat_cols(x_arg, warns), to_mat_cols(yv, warns))
        } else {
            let (nr, nc, fy) = to_mat_cols(x_arg, warns);
            let fx: Vec<f64> = (1..=nr).map(usize_to_pt_f64).collect();
            ((nr, 1, fx), (nr, nc, fy))
        };
        if nr_x != nr_y || nr_x == 0 {
            return Err(rt_err(
                "'x' and 'y' must have matching positive row counts in matplot()",
            ));
        }

        let def_type = if name == "matlines" { "l" } else { "p" };
        let type_str = opt_str(Self::arg_by_tag_or_pos(args, "type", 2), def_type);
        let type_chars: Vec<char> = type_str.chars().collect();
        let add = name != "matplot" || opt_bool(Self::arg_by_tag(args, "add"), false, "add");
        if !add {
            self.begin_auto_base_plot();
            let xlim = opt_range2(
                Self::arg_by_tag(args, "xlim"),
                auto_data_limits(&flat_x, false),
                warns,
            );
            let ylim = opt_range2(
                Self::arg_by_tag(args, "ylim"),
                auto_data_limits(&flat_y, false),
                warns,
            );
            let _ = self.apply_plot_window(xlim, ylim, "", None);
        }

        let pal = self.graphics_mgr.palette.clone();
        let def_cols: Vec<ColorRgba8> = (1..=6)
            .map(|idx| ColorRgba8::from_palette_index(idx, &pal))
            .collect();
        let cols = Self::arg_by_tag(args, "col")
            .and_then(non_null_arg_ref)
            .map_or(def_cols, |cv| {
                colors_or_default(Some(cv), &pal, ColorRgba8::BLACK, warns)
            });
        let def_ltys: Vec<LineType> = (1..=5).map(LineType::from_code).collect();
        let ltys = Self::arg_by_tag(args, "lty")
            .and_then(non_null_arg_ref)
            .map_or(def_ltys, |lv| {
                ltys_or_default(Some(lv), LineType::Solid, warns)
            });
        let pchs = parse_pchs_rval(Self::arg_by_tag(args, "pch"), 1, warns);
        let lwd = opt_f64(Self::arg_by_tag(args, "lwd"), 1.0, warns).max(0.1);

        let n_series = nc_x.max(nc_y);
        for s in 0..n_series {
            let cx_idx = s.checked_rem(nc_x.max(1)).unwrap_or(0);
            let cy_idx = s.checked_rem(nc_y.max(1)).unwrap_or(0);
            let xs: Vec<f64> = flat_x
                .iter()
                .skip(cx_idx.saturating_mul(nr_x))
                .take(nr_x)
                .copied()
                .collect();
            let ys: Vec<f64> = flat_y
                .iter()
                .skip(cy_idx.saturating_mul(nr_y))
                .take(nr_y)
                .copied()
                .collect();
            let pt_ch = slice_cycle(&type_chars, s, 'p');
            let c = slice_cycle(&cols, s, ColorRgba8::BLACK);
            let lt = slice_cycle(&ltys, s, LineType::Solid);
            let pch = slice_cycle(&pchs, s, i32::from(b'1'));
            self.draw_xy_series(
                &xs,
                &ys,
                pt_ch,
                &[c],
                &[ColorRgba8::TRANSPARENT],
                &[pch],
                &[1.0],
                &[lwd],
                &[lt],
                "matplot",
            )?;
        }

        if !add {
            let _ = self.eval_base_axis(
                &[(Some("side".to_owned()), RVal::scalar_int(RInteger::ONE))],
                warns,
            );
            let _ = self.eval_base_axis(
                &[(
                    Some("side".to_owned()),
                    RVal::scalar_int(RInteger::from_raw_abi(2)),
                )],
                warns,
            );
            let _ = self.eval_base_box(&[], warns);
            let mut t_args = Vec::new();
            for k in ["main", "xlab", "ylab"] {
                if let Some(v) = Self::arg_by_tag(args, k) {
                    t_args.push((Some(k.to_owned()), v.clone()));
                }
            }
            if !t_args.is_empty() {
                let _ = self.eval_base_title(&t_args, warns);
            }
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `graphics::dotchart(x, labels = NULL, main = NULL, xlab = NULL, pch = 21, col, ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates empty `x` or plotting errors.
    fn eval_base_dotchart(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let x_arg = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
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
        let labels_opt = Self::arg_by_tag_or_pos(args, "labels", 1)
            .cloned()
            .or_else(|| {
                x_arg
                    .attrs()
                    .and_then(|a| a.names.clone())
                    .map(RVal::chr_vec)
            });

        self.begin_auto_base_plot();
        let xlim = auto_data_limits(&xs, false);
        let ylim = [0.5, usize_to_pt_f64(n) + 0.5];
        let vp = self.setup_auto_linear_window_and_vp(xlim, ylim, None, false);
        for &yv in &ys {
            let py = vp.native_y_to_pt(yv);
            self.push_prim_open(ScenePrimitive::Polyline {
                points: vec![(vp.left_pt, py), (vp.left_pt + vp.width_pt, py)],
                stroke: ColorRgba8::rgb(190, 190, 190),
                lwd: 0.8,
                lty: LineType::Dotted,
                lend: LineEnd::Round,
                ljoin: LineJoin::Round,
            });
        }
        let pal = self.graphics_mgr.palette.clone();
        let cols = colors_or_default(
            Self::arg_by_tag(args, "col"),
            &pal,
            ColorRgba8::BLACK,
            warns,
        );
        let pchs = parse_pchs_rval(Self::arg_by_tag(args, "pch"), 21, warns);
        let _ = self.draw_xy_series(
            &xs,
            &ys,
            'p',
            &cols,
            &[ColorRgba8::WHITE],
            &pchs,
            &[1.0],
            &[1.0],
            &[LineType::Solid],
            "dotchart",
        );
        let _ = self.eval_base_axis(
            &[(Some("side".to_owned()), RVal::scalar_int(RInteger::ONE))],
            warns,
        );
        if let Some(lv) = labels_opt {
            let _ = self.eval_base_axis(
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
        let _ = self.eval_base_box(&[], warns);
        let mut t_args = Vec::new();
        for k in ["main", "xlab"] {
            if let Some(v) = Self::arg_by_tag(args, k) {
                t_args.push((Some(k.to_owned()), v.clone()));
            }
        }
        if !t_args.is_empty() {
            let _ = self.eval_base_title(&t_args, warns);
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `graphics::stripchart(x, method = "overplot", jitter = 0.1, vertical = FALSE, pch = 0, ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    fn eval_base_stripchart(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> EvalOutput {
        let x_arg = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let groups: Vec<Vec<f64>> = if let RVal::List(lb) = x_arg {
            let mut g = Vec::with_capacity(lb.elems.len());
            for elem in &lb.elems {
                g.push(
                    as_r_dbl_vec(elem, warns)
                        .into_iter()
                        .map(RDouble::to_f64)
                        .filter(|v| v.is_finite())
                        .collect(),
                );
            }
            g
        } else {
            vec![
                as_r_dbl_vec(x_arg, warns)
                    .into_iter()
                    .map(RDouble::to_f64)
                    .filter(|v| v.is_finite())
                    .collect(),
            ]
        };
        let method =
            opt_str(Self::arg_by_tag_or_pos(args, "method", 1), "overplot").to_ascii_lowercase();
        let jitter = opt_f64(Self::arg_by_tag_or_pos(args, "jitter", 2), 0.1, warns);
        let vertical = opt_bool(Self::arg_by_tag(args, "vertical"), false, "vertical");
        let mut all_vals = Vec::new();
        let mut pts_x = Vec::new();
        let mut pts_y = Vec::new();
        for (gi, grp) in groups.iter().enumerate() {
            let base_g = usize_to_pt_f64(gi.saturating_add(1));
            for (vi, &val) in grp.iter().enumerate() {
                all_vals.push(val);
                let delta = match method.as_str() {
                    "jitter" => {
                        let u = self.rng.next_unit_open_f64() * 2.0 - 1.0;
                        u * jitter
                    }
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
        self.begin_auto_base_plot();
        let val_lim = auto_data_limits(&all_vals, false);
        let grp_lim = [0.5, usize_to_pt_f64(groups.len().max(1)) + 0.5];
        let (xlim, ylim) = if vertical {
            (grp_lim, val_lim)
        } else {
            (val_lim, grp_lim)
        };
        let _ = self.apply_plot_window(xlim, ylim, "", None);
        let pal = self.graphics_mgr.palette.clone();
        let cols = colors_or_default(
            Self::arg_by_tag(args, "col"),
            &pal,
            ColorRgba8::BLACK,
            warns,
        );
        let pchs = parse_pchs_rval(Self::arg_by_tag(args, "pch"), 0, warns);
        let _ = self.draw_xy_series(
            &pts_x,
            &pts_y,
            'p',
            &cols,
            &[ColorRgba8::TRANSPARENT],
            &pchs,
            &[1.0],
            &[1.0],
            &[LineType::Solid],
            "stripchart",
        );
        let _ = self.eval_base_axis(
            &[(Some("side".to_owned()), RVal::scalar_int(RInteger::ONE))],
            warns,
        );
        let _ = self.eval_base_axis(
            &[(
                Some("side".to_owned()),
                RVal::scalar_int(RInteger::from_raw_abi(2)),
            )],
            warns,
        );
        let _ = self.eval_base_box(&[], warns);
        EvalOutput::invis(RVal::Null)
    }

    /// Evaluates `graphics::filled.contour(x, y, z, nlevels = 20, col, main, xlab, ylab, ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `warns` - Coercion warning collector.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates `image` or `contour` errors.
    fn eval_base_filled_contour(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> RookResult<EvalOutput> {
        let nlevels = Self::arg_by_tag(args, "nlevels")
            .and_then(|v| to_int_vec(v, warns).ok())
            .and_then(|iv| iv.first().copied())
            .and_then(RInteger::to_finite_i32)
            .and_then(|i| usize::try_from(i).ok())
            .unwrap_or(20)
            .max(2);
        let mut img_args = args.to_vec();
        if Self::arg_by_tag(args, "col").is_none() {
            let cols = generate_hcl_colors(nlevels, "YlOrRd", None, true).unwrap_or_default();
            img_args.push((
                Some("col".to_owned()),
                RVal::chr_vec(cols.into_iter().map(|c| Some(c.to_hex_string())).collect()),
            ));
        }
        let _ = self.eval_base_image(&img_args, warns)?;
        let mut cnt_args: Vec<(Option<String>, RVal)> = args
            .iter()
            .filter(|(t, _)| t.as_deref() != Some("col"))
            .cloned()
            .collect();
        cnt_args.push((Some("add".to_owned()), RVal::scalar_bool(true)));
        let _ = self.eval_base_contour(&cnt_args, warns)?;
        Ok(EvalOutput::invis(RVal::Null))
    }
}
