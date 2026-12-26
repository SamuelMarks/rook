// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.6 `grDevices::`, Base `graphics::`, and `grid::` builtin engine (`rook-eval-graphics`).
//!
//! Connects R plotting, color-space, device-lifecycle, and viewport/grob calls to
//! `rook-rt-graphics` display-list IR and vector/raster emitters.

/// Base `axis()`, `Axis()`, `box()`, `grid()`, `title()`, `mtext()`, and tick formatters.
///
mod axes_legend_text;
/// 2D surface and matrix plots (`image`, `contour`, `filled.contour`, `pairs`, `matplot*`).
///
mod base_2d_surfaces;
/// Low-level base annotations (`points`, `lines`, `segments`, `arrows`, `rect`, `polygon*`, `abline`, `curve`).
///
mod base_annotations;
/// Base `barplot()` and `pie()` categorical chart builtins.
///
mod base_barplot_pie;
/// Categorical summary plots (`boxplot`, `boxplot.default`, `boxplot.formula`, `barplot`, `pie`).
///
mod base_categorical;
/// 1D comparison and Q-Q diagnostic charts (`dotchart`, `stripchart`, `qqnorm`, `qqline`, `qqplot`).
///
mod base_charts_qq;
/// High-level base S3 generics and histograms (`plot`, `plot.default`, `plot.formula`, `plot.lm`, `hist`).
///
mod base_highlevel;
/// `grDevices::` color spaces, palettes, `col2rgb`, `adjustcolor`, `as.raster`, and `rasterImage`.
///
mod colors_palettes;
/// Graphics device lifecycle (`pdf`, `svg`, `png`, `wasmCanvasDevice`, `dev.*`, `recordPlot`, `replayPlot`).
///
mod devices;
/// `grid::` grob constructors (`grob`, `gTree`, `gList`, `*Grob`, `grid.*`) and `grid.draw` renderer.
///
mod grid_grobs;
/// `grid::` coordinate unit constructors, unit converters, `gpar()`, `get.gpar()`, and `grid.layout()`.
///
mod grid_units_gpar;
/// `grid::` viewport tree navigation (`grid.newpage`, `viewport`, `pushViewport`..`current.vpTree`).
///
mod grid_viewports;
/// Base multi-panel layout builtins (`layout`, `layout.show`, `split.screen` family).
///
mod layout_screens;
/// Base `par()`, `plot.new()`, and `plot.window()`.
///
mod par_layout;
/// `plotmath` AST lowering, `text()`, `legend()`, `strwidth()`, and `strheight()`.
///
mod plotmath_legend_text;
/// Shared `pch` symbol emitter, `(x, y)` series renderer, and active-device `Vm` helpers.
///
mod scene_helpers;
/// Base `title()` and `mtext()` margin annotation builtins.
///
mod titles_margins;

pub use base_annotations::eval_curve_nse_special;
pub use devices::take_wasm_canvas_stream;
pub use rook_eval_core::core_types::{
    GRAPHICS_PKG_BUILTIN_NAMES, GRDEVICES_BUILTIN_NAMES, GRID_BUILTIN_NAMES,
};

use rook_core::{RDouble, RInteger, RLogical};
use rook_error::{RookError, RookResult};
use rook_eval_core::coerce::{to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec};
use rook_eval_core::value::{FlowResult, ListBox, RAttrs, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_graphics::{ColorRgba8, LineType, usize_to_pt_f64};
use std::rc::Rc;

/// All `grDevices::`, `graphics::`, and `grid::` builtin names handled by [`eval_graphics_builtin`].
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

/// Returns `true` when `name` is handled by [`eval_graphics_builtin`].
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

/// Dispatches all `grDevices::`, `graphics::`, and `grid::` builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin function name.
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// Builtin evaluation [`FlowResult`].
///
/// # Errors
/// Propagates `E1501` `NoActiveGraphicsDevice`, `E1502` `GraphicsViewportInvalid`, I/O, or argument errors.
pub fn eval_graphics_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let mut warns = Vec::new();
    validate_graphics_call_args(name, args, &vm.graphics_mgr.palette, &mut warns)?;
    let res: FlowResult = if devices::is_device_builtin(name) {
        devices::eval_device_builtin(vm, name, args, &mut warns).map_err(Into::into)
    } else if colors_palettes::is_color_palette_builtin(name) {
        colors_palettes::eval_color_palette_builtin(vm, name, args, &mut warns).map_err(Into::into)
    } else if par_layout::is_par_layout_builtin(name) {
        par_layout::eval_par_layout_builtin(vm, name, args, &mut warns).map_err(Into::into)
    } else if base_highlevel::is_highlevel_builtin(name) {
        base_highlevel::eval_highlevel_builtin(vm, name, args, env_id, &mut warns)
    } else if base_categorical::is_categorical_builtin(name) {
        base_categorical::eval_categorical_builtin(vm, name, args, env_id, &mut warns)
    } else if base_charts_qq::is_chart_qq_builtin(name) {
        base_charts_qq::eval_chart_qq_builtin(vm, name, args, &mut warns).map_err(Into::into)
    } else if base_2d_surfaces::is_surface_builtin(name) {
        base_2d_surfaces::eval_surface_builtin(vm, name, args, &mut warns).map_err(Into::into)
    } else if base_annotations::is_annotation_builtin(name) {
        base_annotations::eval_annotation_builtin(vm, name, args, env_id, &mut warns)
    } else if axes_legend_text::is_axes_text_builtin(name) {
        axes_legend_text::eval_axes_text_builtin(vm, name, args, env_id, &mut warns)
    } else if plotmath_legend_text::is_plotmath_text_builtin(name) {
        plotmath_legend_text::eval_plotmath_text_builtin(vm, name, args, &mut warns)
            .map_err(Into::into)
    } else if grid_units_gpar::is_grid_unit_gpar_builtin(name) {
        grid_units_gpar::eval_grid_unit_gpar_builtin(vm, name, args, &mut warns).map_err(Into::into)
    } else if grid_viewports::is_grid_viewport_builtin(name) {
        grid_viewports::eval_grid_viewport_builtin(vm, name, args, &mut warns).map_err(Into::into)
    } else {
        grid_grobs::eval_grid_grob_builtin(vm, name, args, &mut warns).map_err(Into::into)
    };
    let out = res?;
    vm.flush_warnings(warns, env_id)?;
    Ok(out)
}

/// Constructs a scalar double [`RVal`] from an `f64`.
///
/// # Arguments
/// * `val` - Floating-point scalar.
///
/// # Returns
/// Scalar double [`RVal`].
#[inline]
pub(super) fn scalar_f64(val: f64) -> RVal {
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
pub(super) fn rval_len(val: &RVal) -> usize {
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
pub(super) fn slice_get<T: Copy>(slice: &[T], idx: usize, fallback: T) -> T {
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
pub(super) fn slice_cycle<T: Copy>(slice: &[T], idx: usize, fallback: T) -> T {
    slice
        .get(idx.checked_rem(slice.len()).unwrap_or(0))
        .copied()
        .unwrap_or(fallback)
}

/// Filters out `RVal::Null` and `RVal::MissingArg` without allocating per-call-site closures.
///
/// # Arguments
/// * `val` - Borrowed argument [`RVal`].
///
/// # Returns
/// `None` for `Null` or `MissingArg`, otherwise `Some(val)`.
#[inline]
pub(super) const fn non_null_arg_ref(val: &RVal) -> Option<&RVal> {
    if matches!(val, RVal::Null | RVal::MissingArg) {
        None
    } else {
        Some(val)
    }
}

/// Looks up a named argument `tag` inside `args` without positional fallback.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` argument slice.
/// * `tag` - Exact formal parameter name.
///
/// # Returns
/// `Some(&RVal)` when an argument is tagged with `tag`, otherwise `None`.
#[inline]
pub(super) fn arg_by_tag<'a>(args: &'a [(Option<String>, RVal)], tag: &str) -> Option<&'a RVal> {
    args.iter()
        .find(|(t, _)| t.as_deref() == Some(tag))
        .map(|(_, v)| v)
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
pub(super) fn as_r_dbl_vec(val: &RVal, warns: &mut Vec<&'static str>) -> Vec<RDouble> {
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
pub(super) fn as_f64_vec(val: &RVal, warns: &mut Vec<&'static str>) -> Vec<f64> {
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
pub(super) fn as_r_int_vec(val: &RVal, warns: &mut Vec<&'static str>) -> Vec<RInteger> {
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
pub(super) fn as_chr_vec(val: &RVal) -> Vec<Option<String>> {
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
pub(super) fn opt_clamped_f64_vec(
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

/// Pre-validates non-vector argument types and tagged color/`lty`/`xlim`/`ylim` arguments.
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
pub(super) fn opt_bool_strict(
    arg_opt: Option<&RVal>,
    default: bool,
    name: &str,
) -> RookResult<bool> {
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
pub(super) fn opt_bool(arg_opt: Option<&RVal>, default: bool, _name: &str) -> bool {
    let Some(v) = arg_opt.and_then(non_null_arg_ref) else {
        return default;
    };
    match to_lgl_vec(v).ok().and_then(|lv| lv.first().copied()) {
        Some(RLogical::True) => true,
        Some(RLogical::False) => false,
        Some(RLogical::Na) | None => default,
    }
}

/// Extracts a scalar `f64` from `arg_opt`, returning `default` when absent/`NULL`/`MissingArg`.
///
/// # Arguments
/// * `arg_opt` - Optional R argument value.
/// * `default` - Fallback `f64` when omitted or empty.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Coerced `f64` scalar (`f64::NAN` when non-numeric).
pub(super) fn opt_f64(arg_opt: Option<&RVal>, default: f64, warns: &mut Vec<&'static str>) -> f64 {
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
pub(super) fn opt_str(arg_opt: Option<&RVal>, default: &str) -> String {
    let Some(v) = arg_opt.and_then(non_null_arg_ref) else {
        return default.to_owned();
    };
    to_chr_vec(v)
        .ok()
        .and_then(|cv| cv.first().cloned().flatten())
        .unwrap_or_else(|| default.to_owned())
}

/// Resolves an [`RVal`] (character vector, palette indices, or `NA`/`NULL`) into `Vec<ColorRgba8>`.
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
pub(super) fn parse_colors_rval(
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
pub(super) fn colors_or_default(
    val_opt: Option<&RVal>,
    palette: &[ColorRgba8],
    default: ColorRgba8,
    warns: &mut Vec<&'static str>,
) -> Vec<ColorRgba8> {
    let fallback = vec![default];
    parse_colors_rval(val_opt, palette, default, warns).unwrap_or(fallback)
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
pub(super) fn parse_ltys_rval(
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
pub(super) fn ltys_or_default(
    val_opt: Option<&RVal>,
    default: LineType,
    warns: &mut Vec<&'static str>,
) -> Vec<LineType> {
    let fallback = vec![default];
    parse_ltys_rval(val_opt, default, warns).unwrap_or(fallback)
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
pub(super) fn parse_pchs_rval(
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
pub(super) fn parse_finite_range2(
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
pub(super) fn opt_range2(
    val_opt: Option<&RVal>,
    fallback: [f64; 2],
    warns: &mut Vec<&'static str>,
) -> [f64; 2] {
    val_opt.and_then(non_null_arg_ref).map_or(fallback, |v| {
        parse_finite_range2(v, "lim", warns).unwrap_or(fallback)
    })
}

/// Computes automatic finite `[min, max]` range for a coordinate vector (respecting `is_log`).
///
/// # Arguments
/// * `vals` - Data values.
/// * `is_log` - When `true`, filters for strictly positive finite values (`> 0`).
///
/// # Returns
/// Non-degenerate `[lo, hi]` data limits.
pub(super) fn auto_data_limits(vals: &[f64], is_log: bool) -> [f64; 2] {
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

/// Extracts `(x_vec, y_vec)` per R's `xy.coords(x, y)`.
///
/// # Arguments
/// * `x_val` - Primary `x` vector, 2-column matrix, or `list(x, y)`.
/// * `y_opt` - Optional `y` coordinate vector.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `(x_coords, y_coords)` pair of `f64` vectors.
pub(super) fn extract_xy_coords(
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

/// Extracts a named field from an [`RVal::List`] by field name.
///
/// # Arguments
/// * `list_val` - List [`RVal`].
/// * `field` - Target element name.
///
/// # Returns
/// `Some(&RVal)` if found, otherwise `None`.
pub(super) fn list_field<'a>(list_val: &'a RVal, field: &str) -> Option<&'a RVal> {
    if let RVal::List(lb) = list_val
        && let Some(ref nms) = lb.attrs.names
        && let Some(pos) = nms.iter().position(|n| n.as_deref() == Some(field))
    {
        return lb.elems.get(pos);
    }
    None
}

/// Builds a named [`RVal::List`] with an optional S3 `class` slice.
///
/// # Arguments
/// * `pairs` - Ordered `(&str, RVal)` entries.
/// * `classes` - S3 class hierarchy names (omitted when empty).
///
/// # Returns
/// Constructed [`RVal::List`].
pub(super) fn build_classed_list(pairs: Vec<(&str, RVal)>, classes: &[&str]) -> RVal {
    let mut names = Vec::with_capacity(pairs.len());
    let mut elems = Vec::with_capacity(pairs.len());
    for (k, v) in pairs {
        names.push(Some(k.to_owned()));
        elems.push(v);
    }
    let class_attr = (!classes.is_empty()).then(|| {
        classes
            .iter()
            .map(|&s| s.to_owned())
            .collect::<Vec<String>>()
    });
    RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(names),
            class: class_attr,
            ..RAttrs::default()
        },
    }))
}
