// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `grDevices::` color spaces, palettes, `col2rgb`, `adjustcolor`, `as.raster`, and `rasterImage`.

use super::par_layout::prepare_base_viewport_and_clip;
use super::scene_helpers::push_prim_open;
use super::{
    as_chr_vec, as_f64_vec, as_r_dbl_vec, as_r_int_vec, non_null_arg_ref, opt_bool,
    opt_bool_strict, opt_f64, opt_str, parse_colors_rval, rval_len, slice_cycle, slice_get,
};
use rook_core::{RDouble, RInteger};
use rook_error::RookResult;
use rook_eval_core::value::{AtomicStorage, EvalOutput, RAttrs, RVal, VecBox, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_graphics::{
    ColorRgba8, ScenePrimitive, generate_hcl_colors, generate_palette_colors, r_named_colors,
};
use std::rc::Rc;

/// Unpacked `(reds, greens, blues, optional_alphas)` channel vectors for `rgb()`.
type RgbChannelVectors = (Vec<f64>, Vec<f64>, Vec<f64>, Option<Vec<f64>>);

/// Returns `true` when `name` is a color, palette, or raster builtin owned by this submodule.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` if `name` is handled by `colors_palettes`.
#[inline]
pub(super) fn is_color_palette_builtin(name: &str) -> bool {
    matches!(
        name,
        "colors"
            | "colours"
            | "rgb"
            | "gray"
            | "grey"
            | "hsv"
            | "hcl"
            | "hcl.colors"
            | "palette.colors"
            | "palette"
            | "col2rgb"
            | "adjustcolor"
            | "as.raster"
            | "is.raster"
            | "rasterImage"
    )
}

/// Dispatches `grDevices::` color-space, palette, and raster builtins plus `graphics::rasterImage`.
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
/// Propagates color range, palette name, matrix shape, or `E1501` device errors.
pub(super) fn eval_color_palette_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    match name {
        "colors" | "colours" => {
            let distinct = opt_bool_strict(
                Vm::arg_by_tag_or_pos(args, "distinct", 0),
                false,
                "distinct",
            )?;
            let cols: Vec<Option<String>> = r_named_colors(distinct)
                .into_iter()
                .map(|(nm, _)| Some(nm))
                .collect();
            Ok(EvalOutput::vis(RVal::chr_vec(cols)))
        }
        "rgb" => eval_grdevices_rgb(args, warns),
        "gray" | "grey" => eval_grdevices_gray(args, warns),
        "hsv" => eval_grdevices_hsv(args, warns),
        "hcl" => eval_grdevices_hcl(args, warns),
        "hcl.colors" => eval_hcl_colors(args, warns),
        "palette.colors" => eval_palette_colors(args, warns),
        "palette" => eval_palette(vm, args, warns),
        "col2rgb" => eval_col2rgb(vm, args, warns),
        "adjustcolor" => eval_grdevices_adjustcolor(vm, args, warns),
        "as.raster" => eval_grdevices_as_raster(vm, args, warns),
        "is.raster" => {
            let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
            let ok = x
                .attrs()
                .and_then(|a| a.class.as_ref())
                .is_some_and(|cl| cl.iter().any(|c| c == "raster"));
            Ok(EvalOutput::vis(RVal::scalar_bool(ok)))
        }
        _ => eval_base_raster_image(vm, args, warns),
    }
}

/// Evaluates `grDevices::hcl.colors(n, palette = "Viridis", alpha = NULL, rev = FALSE)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Character vector of `#RRGGBB` / `#RRGGBBAA` hex colors.
///
/// # Errors
/// Propagates negative `n` or unknown palette errors.
fn eval_hcl_colors(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let n_val = Vm::arg_by_tag_or_pos(args, "n", 0).unwrap_or(&RVal::Null);
    let n_i = as_r_int_vec(n_val, warns)
        .first()
        .copied()
        .and_then(RInteger::to_finite_i32)
        .and_then(|v| usize::try_from(v).ok())
        .ok_or_else(|| rt_err("'n' must be a non-negative integer in hcl.colors()"))?;
    let pal = opt_str(Vm::arg_by_tag_or_pos(args, "palette", 1), "Viridis");
    let alpha = Vm::arg_by_tag_or_pos(args, "alpha", 2)
        .and_then(non_null_arg_ref)
        .map(|av| opt_f64(Some(av), 1.0, warns));
    let rev = opt_bool(Vm::arg_by_tag_or_pos(args, "rev", 3), false, "rev");
    let cols = generate_hcl_colors(n_i, &pal, alpha, rev)?;
    Ok(EvalOutput::vis(RVal::chr_vec(
        cols.into_iter().map(|c| Some(c.to_hex_string())).collect(),
    )))
}

/// Evaluates `grDevices::palette.colors(n = NULL, palette = "Okabe-Ito", alpha = NULL, recycle = FALSE)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Character vector of discrete palette hex colors.
///
/// # Errors
/// Propagates negative `n`, over-capacity non-recycled `n`, or unknown palette errors.
fn eval_palette_colors(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let n_opt: Option<usize> = match Vm::arg_by_tag_or_pos(args, "n", 0).and_then(non_null_arg_ref)
    {
        Some(nv) => Some(
            as_r_int_vec(nv, warns)
                .first()
                .copied()
                .and_then(RInteger::to_finite_i32)
                .and_then(|v| usize::try_from(v).ok())
                .ok_or_else(|| rt_err("'n' must be non-negative in palette.colors()"))?,
        ),
        None => None,
    };
    let pal = opt_str(Vm::arg_by_tag_or_pos(args, "palette", 1), "Okabe-Ito");
    let alpha = Vm::arg_by_tag_or_pos(args, "alpha", 2)
        .and_then(non_null_arg_ref)
        .map(|av| opt_f64(Some(av), 1.0, warns));
    let recycle = opt_bool(Vm::arg_by_tag_or_pos(args, "recycle", 3), false, "recycle");
    let cols = generate_palette_colors(n_opt, &pal, alpha, recycle)?;
    Ok(EvalOutput::vis(RVal::chr_vec(
        cols.into_iter().map(|c| Some(c.to_hex_string())).collect(),
    )))
}

/// Evaluates `grDevices::palette(value)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Previous session palette character vector (invisible when mutating, visible when querying).
///
/// # Errors
/// Propagates invalid color specification errors.
fn eval_palette(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let prev: Vec<Option<String>> = vm
        .graphics_mgr
        .palette
        .iter()
        .map(|c| Some(c.to_hex_string()))
        .collect();
    let Some(val) = Vm::arg_by_tag_or_pos(args, "value", 0).and_then(non_null_arg_ref) else {
        return Ok(EvalOutput::vis(RVal::chr_vec(prev)));
    };
    let chrs = as_chr_vec(val);
    if chrs.len() == 1
        && let Some(Some(s)) = chrs.first()
        && let Ok(named_pal) = generate_palette_colors(None, s, None, false)
    {
        vm.graphics_mgr.palette = named_pal;
        return Ok(EvalOutput::invis(RVal::chr_vec(prev)));
    }
    let parsed = parse_colors_rval(
        Some(val),
        &vm.graphics_mgr.palette,
        ColorRgba8::BLACK,
        warns,
    )?;
    vm.graphics_mgr.palette = parsed;
    Ok(EvalOutput::invis(RVal::chr_vec(prev)))
}

/// Evaluates `grDevices::col2rgb(col, alpha = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `3 x N` (or `4 x N` when `alpha = TRUE`) integer matrix of `0..=255` channels.
///
/// # Errors
/// Propagates invalid color name or hex specification errors.
fn eval_col2rgb(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let col_val = Vm::arg_by_tag_or_pos(args, "col", 0).unwrap_or(&RVal::Null);
    let alpha = opt_bool(Vm::arg_by_tag_or_pos(args, "alpha", 1), false, "alpha");
    let cols = parse_colors_rval(
        Some(col_val),
        &vm.graphics_mgr.palette,
        ColorRgba8::TRANSPARENT,
        warns,
    )?;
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
    let mut row_names = vec![
        Some("red".to_owned()),
        Some("green".to_owned()),
        Some("blue".to_owned()),
    ];
    if alpha {
        row_names.push(Some("alpha".to_owned()));
    }
    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(data),
        RAttrs {
            dim: Some(vec![nr, nc]),
            dimnames: Some(vec![Some(row_names), None]),
            ..RAttrs::default()
        },
    )))))
}

/// Evaluates `grDevices::rgb(red, green = NULL, blue = NULL, alpha, names = NULL, maxColorValue = 1)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Character vector of `#RRGGBB` / `#RRGGBBAA` hex color strings.
///
/// # Errors
/// Propagates invalid intensity, `names` length mismatch, or `maxColorValue` errors.
fn eval_grdevices_rgb(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let max_v = opt_f64(Vm::arg_by_tag_or_pos(args, "maxColorValue", 5), 1.0, warns);
    let (reds, greens, blues, alphas_opt) = extract_rgb_channels(args, warns);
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
    if let Some(nv) = Vm::arg_by_tag_or_pos(args, "names", 4).and_then(non_null_arg_ref) {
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

/// Extracts `(red, green, blue, optional_alpha)` channel vectors from vector or matrix `rgb()` inputs.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// [`RgbChannelVectors`] tuple.
fn extract_rgb_channels(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RgbChannelVectors {
    let red_arg = Vm::arg_by_tag_or_pos(args, "red", 0).unwrap_or(&RVal::Null);
    let green_opt = Vm::arg_by_tag_or_pos(args, "green", 1).and_then(non_null_arg_ref);
    let blue_opt = Vm::arg_by_tag_or_pos(args, "blue", 2).and_then(non_null_arg_ref);
    let alpha_opt = Vm::arg_by_tag_or_pos(args, "alpha", 3).and_then(non_null_arg_ref);

    if green_opt.is_none()
        && blue_opt.is_none()
        && let Some(dims) = red_arg.attrs().and_then(|a| a.dim.as_ref())
        && dims.len() == 2
        && slice_get(dims, 1, 0) >= 3
    {
        let nr = slice_get(dims, 0, 0);
        let nc = slice_get(dims, 1, 0);
        let flat = as_f64_vec(red_arg, warns);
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
            |av| Some(as_f64_vec(av, warns)),
        );
        return (r_col, g_col, b_col, a_col);
    }

    (
        as_f64_vec(red_arg, warns),
        as_f64_vec(green_opt.unwrap_or(&RVal::Null), warns),
        as_f64_vec(blue_opt.unwrap_or(&RVal::Null), warns),
        alpha_opt.map(|av| as_f64_vec(av, warns)),
    )
}

/// Evaluates `grDevices::gray(level, alpha = NULL)` / `grey(level, alpha = NULL)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Character vector of grayscale hex color strings.
///
/// # Errors
/// Propagates out-of-range `[0, 1]` level or alpha errors.
fn eval_grdevices_gray(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let lvls = as_f64_vec(
        Vm::arg_by_tag_or_pos(args, "level", 0).unwrap_or(&RVal::Null),
        warns,
    );
    let alphas_opt = Vm::arg_by_tag_or_pos(args, "alpha", 1)
        .and_then(non_null_arg_ref)
        .map(|av| as_f64_vec(av, warns));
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
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Character vector of `#RRGGBB` / `#RRGGBBAA` hex color strings.
///
/// # Errors
/// Propagates out-of-range `[0, 1]` HSV errors.
fn eval_grdevices_hsv(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let parse_chan = |tag: &str, pos: usize, w: &mut Vec<&'static str>| -> Vec<f64> {
        Vm::arg_by_tag_or_pos(args, tag, pos)
            .and_then(non_null_arg_ref)
            .map_or_else(|| vec![1.0], |v| as_f64_vec(v, w))
    };
    let hs = parse_chan("h", 0, warns);
    let ss = parse_chan("s", 1, warns);
    let vs = parse_chan("v", 2, warns);
    let alphas_opt = Vm::arg_by_tag_or_pos(args, "alpha", 3)
        .and_then(non_null_arg_ref)
        .map(|av| as_f64_vec(av, warns));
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
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Character vector of `#RRGGBB` / `#RRGGBBAA` (or `NA_character_` when `!fixup` and out-of-gamut).
///
/// # Errors
/// Propagates non-finite or invalid alpha errors.
fn eval_grdevices_hcl(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let parse_def = |tag: &str, pos: usize, def: f64, w: &mut Vec<&'static str>| -> Vec<f64> {
        Vm::arg_by_tag_or_pos(args, tag, pos)
            .and_then(non_null_arg_ref)
            .map_or_else(|| vec![def], |v| as_f64_vec(v, w))
    };
    let hs = parse_def("h", 0, 0.0, warns);
    let cs = parse_def("c", 1, 35.0, warns);
    let ls = parse_def("l", 2, 85.0, warns);
    let alphas_opt = Vm::arg_by_tag_or_pos(args, "alpha", 3)
        .and_then(non_null_arg_ref)
        .map(|av| as_f64_vec(av, warns));
    let fixup = opt_bool(Vm::arg_by_tag_or_pos(args, "fixup", 4), true, "fixup");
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

/// Evaluates `grDevices::adjustcolor(col, alpha.f = 1, red.f = 1, green.f = 1, blue.f = 1, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Character vector of adjusted `#RRGGBB` / `#RRGGBBAA` hex color strings.
///
/// # Errors
/// Propagates color parsing or invalid `transform` matrix shape errors.
fn eval_grdevices_adjustcolor(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let col_arg = Vm::arg_by_tag_or_pos(args, "col", 0).unwrap_or(&RVal::Null);
    let cols = parse_colors_rval(
        Some(col_arg),
        &vm.graphics_mgr.palette,
        ColorRgba8::TRANSPARENT,
        warns,
    )?;
    let alpha_f = opt_f64(Vm::arg_by_tag_or_pos(args, "alpha.f", 1), 1.0, warns);
    let red_f = opt_f64(Vm::arg_by_tag_or_pos(args, "red.f", 2), 1.0, warns);
    let green_f = opt_f64(Vm::arg_by_tag_or_pos(args, "green.f", 3), 1.0, warns);
    let blue_f = opt_f64(Vm::arg_by_tag_or_pos(args, "blue.f", 4), 1.0, warns);
    let mut offset = [0.0_f64; 4];
    if let Some(ov) = Vm::arg_by_tag_or_pos(args, "offset", 5).and_then(non_null_arg_ref) {
        let ov_vec = as_f64_vec(ov, warns);
        for (idx, dst) in offset.iter_mut().enumerate() {
            *dst = slice_cycle(&ov_vec, idx, 0.0);
        }
    }
    let (factors, transform) =
        if let Some(tv) = Vm::arg_by_tag_or_pos(args, "transform", 6).and_then(non_null_arg_ref) {
            let tv_vec = as_f64_vec(tv, warns);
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
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// S3 `"raster"` row-major character matrix of `#RRGGBB` / `#RRGGBBAA` colors.
///
/// # Errors
/// Propagates invalid color or channel range errors.
pub(super) fn eval_grdevices_as_raster(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    if x.attrs()
        .and_then(|a| a.class.as_ref())
        .is_some_and(|cl| cl.iter().any(|c| c == "raster"))
    {
        return Ok(EvalOutput::vis(x.clone()));
    }
    let max_v = opt_f64(Vm::arg_by_tag_or_pos(args, "max", 1), 1.0, warns);
    let fb_dims = vec![1, rval_len(x)];
    let dims = x.attrs().and_then(|a| a.dim.clone()).unwrap_or(fb_dims);
    let nr = slice_get(&dims, 0, 1).max(1);
    let nc = slice_get(&dims, 1, 1).max(1);
    let n_planes = if dims.len() >= 3 {
        slice_get(&dims, 2, 1)
    } else {
        1
    };

    let row_major_hex = if x.typeof_str() == "character" {
        let cols = parse_colors_rval(
            Some(x),
            &vm.graphics_mgr.palette,
            ColorRgba8::TRANSPARENT,
            warns,
        )?;
        let mut out = Vec::with_capacity(nr.saturating_mul(nc));
        for r in 0..nr {
            for c in 0..nc {
                let col = slice_get(
                    &cols,
                    r.saturating_add(c.saturating_mul(nr)),
                    ColorRgba8::TRANSPARENT,
                );
                out.push(Some(col.to_hex_string()));
            }
        }
        out
    } else {
        let vals: Vec<f64> = as_r_dbl_vec(x, warns)
            .into_iter()
            .map(RDouble::to_f64)
            .collect();
        numeric_array_to_raster_hex(&vals, (nr, nc, n_planes), max_v)?
    };

    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(row_major_hex),
        RAttrs {
            dim: Some(vec![nr, nc]),
            class: Some(vec!["raster".to_owned()]),
            ..RAttrs::default()
        },
    )))))
}

/// Converts a column-major 2D/3D numeric image array into row-major `#RRGGBB`/`#RRGGBBAA` strings.
///
/// # Arguments
/// * `vals` - Flattened column-major numeric pixel intensities.
/// * `shape` - `(nr, nc, n_planes)` array dimensions.
/// * `max_v` - Maximum channel intensity (`max = 1` or `255`).
///
/// # Returns
/// Row-major optional hex color vector.
///
/// # Errors
/// Propagates out-of-range channel errors.
fn numeric_array_to_raster_hex(
    vals: &[f64],
    shape: (usize, usize, usize),
    max_v: f64,
) -> RookResult<Vec<Option<String>>> {
    let (nr, nc, n_planes) = shape;
    let plane_stride = nr.saturating_mul(nc);
    let mut out = Vec::with_capacity(plane_stride);
    for r in 0..nr {
        for c in 0..nc {
            let idx = r.saturating_add(c.saturating_mul(nr));
            let rgba = if n_planes >= 3 {
                let rv = slice_get(vals, idx, 0.0);
                let gv = slice_get(vals, idx.saturating_add(plane_stride), 0.0);
                let bv = slice_get(
                    vals,
                    idx.saturating_add(plane_stride.saturating_mul(2)),
                    0.0,
                );
                let av = (n_planes >= 4).then(|| {
                    slice_get(
                        vals,
                        idx.saturating_add(plane_stride.saturating_mul(3)),
                        max_v,
                    )
                });
                ColorRgba8::from_rgb_scaled(rv, gv, bv, av, max_v)?
            } else {
                let lv = slice_get(vals, idx, 0.0) / max_v.max(1e-12);
                ColorRgba8::from_gray_unit(lv, None)?
            };
            out.push(Some(rgba.to_hex_string()));
        }
    }
    Ok(out)
}

/// Unpacks an S3 `"raster"` / matrix / 3D array [`RVal`] into `(rows, cols, row_major_rgba8)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `img_val` - Image R value.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `(rows, cols, rgba_bytes)` tuple.
///
/// # Errors
/// Propagates color or coercion errors.
pub(super) fn decode_rval_to_rgba_grid(
    vm: &Vm,
    img_val: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<(usize, usize, Vec<u8>)> {
    let ras_out = eval_grdevices_as_raster(vm, &[(Some("x".to_owned()), img_val.clone())], warns)?;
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
        let c = ColorRgba8::parse_color_spec(s, &vm.graphics_mgr.palette)
            .unwrap_or(ColorRgba8::TRANSPARENT);
        rgba.extend_from_slice(&[c.r, c.g, c.b, c.a]);
    }
    Ok((rows, cols, rgba))
}

/// Evaluates `graphics::rasterImage(image, xleft, ybottom, xright, ytop, angle = 0, interpolate = TRUE)`.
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
/// Propagates `E1501` or image conversion errors.
fn eval_base_raster_image(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let vp = prepare_base_viewport_and_clip(vm, "rasterImage", false)?;
    let img = Vm::arg_by_tag_or_pos(args, "image", 0).unwrap_or(&RVal::Null);
    let (rows, cols, rgba) = decode_rval_to_rgba_grid(vm, img, warns)?;
    let xl = opt_f64(Vm::arg_by_tag_or_pos(args, "xleft", 1), 0.0, warns);
    let yb = opt_f64(Vm::arg_by_tag_or_pos(args, "ybottom", 2), 0.0, warns);
    let xr = opt_f64(Vm::arg_by_tag_or_pos(args, "xright", 3), 1.0, warns);
    let yt = opt_f64(Vm::arg_by_tag_or_pos(args, "ytop", 4), 1.0, warns);
    let interp = opt_bool(
        Vm::arg_by_tag_or_pos(args, "interpolate", 6),
        true,
        "interpolate",
    );
    let px0 = vp.native_x_to_pt(xl);
    let px1 = vp.native_x_to_pt(xr);
    let py0 = vp.native_y_to_pt(yb);
    let py1 = vp.native_y_to_pt(yt);
    push_prim_open(
        vm,
        ScenePrimitive::RasterRgba {
            x: px0.min(px1),
            y: py0.min(py1),
            width: (px1 - px0).abs(),
            height: (py1 - py0).abs(),
            cols,
            rows,
            rgba,
            interpolate: interp,
        },
    );
    Ok(EvalOutput::invis(RVal::Null))
}
