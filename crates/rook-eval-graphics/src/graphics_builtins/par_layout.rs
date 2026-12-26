// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Base `par()`, `layout()`, `layout.show()`, `split.screen` family, `plot.new()`, and `plot.window()`.

use super::layout_screens::{eval_base_layout, eval_base_layout_show, eval_base_split_screen};
use super::scene_helpers::{
    active_par_snapshot, begin_auto_base_plot, ensure_open_graphics_device,
};
use super::{
    as_chr_vec, as_f64_vec, as_r_int_vec, opt_bool, opt_f64, opt_str, parse_colors_rval,
    parse_finite_range2, parse_ltys_rval, parse_pchs_rval, scalar_f64, slice_get,
};
use rook_core::{RDouble, RInteger, RLogical};
use rook_error::{RookError, RookResult};
use rook_eval_core::coerce::to_lgl_vec;
use rook_eval_core::value::{EvalOutput, ListBox, RAttrs, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_graphics::{ColorRgba8, FontFace, GraphicalParams, ScenePrimitive, ViewportTransform};
use std::rc::Rc;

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

/// Returns `true` when `name` is a `par`, `layout`, `split.screen`, or `plot.new`/`plot.window` builtin.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` if `name` is handled by `par_layout`.
#[inline]
pub(super) fn is_par_layout_builtin(name: &str) -> bool {
    matches!(
        name,
        "par"
            | "layout"
            | "layout.show"
            | "split.screen"
            | "screen"
            | "erase.screen"
            | "close.screen"
            | "plot.new"
            | "plot.window"
    )
}

/// Dispatches `par`, `layout`, `layout.show`, `split.screen` family, `plot.new`, and `plot.window`.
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
/// Propagates `E1501`, `E1502`, or invalid graphical parameter errors.
pub(super) fn eval_par_layout_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    match name {
        "plot.new" => {
            begin_auto_base_plot(vm);
            Ok(EvalOutput::invis(RVal::Null))
        }
        "plot.window" => eval_base_plot_window(vm, args, warns),
        "par" => eval_base_par(vm, args, warns),
        "layout" => eval_base_layout(vm, args, warns),
        "layout.show" => Ok(eval_base_layout_show(vm, args, warns)),
        _ => eval_base_split_screen(vm, name, args, warns),
    }
}

/// Computes the active base-plot [`ViewportTransform`] and emits the `par("xpd")` clip rectangle.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `op` - Calling builtin name for `E1501` diagnostics.
/// * `full_device_clip` - When `true`, clips to the full device page rather than `par("xpd")`.
///
/// # Returns
/// Active base [`ViewportTransform`].
///
/// # Errors
/// Propagates `E1501` `NoActiveGraphicsDevice` or `E1502` `GraphicsViewportInvalid`.
pub(super) fn prepare_base_viewport_and_clip(
    vm: &mut Vm,
    op: &'static str,
    full_device_clip: bool,
) -> RookResult<ViewportTransform> {
    let dev = vm.graphics_mgr.active_device_mut(op)?;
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

/// Configures `dev.par.usr`, `dev.par.xlog`, and `dev.par.ylog` from `[x0, x1]` and `[y0, y1]`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x_lim` - Data X range `[x0, x1]`.
/// * `y_lim` - Data Y range `[y0, y1]`.
/// * `log_spec` - Log axis string (`""`, `"x"`, `"y"`, `"xy"`, `"yx"`).
/// * `asp_opt` - Optional aspect ratio `y / x`.
///
/// # Returns
/// `Ok(())` on update.
///
/// # Errors
/// Propagates `E1501` if no device is open or `E1502` on non-positive log limits.
pub(super) fn apply_plot_window(
    vm: &mut Vm,
    x_lim: [f64; 2],
    y_lim: [f64; 2],
    log_spec: &str,
    asp_opt: Option<f64>,
) -> RookResult<()> {
    let x_log = log_spec.contains('x');
    let y_log = log_spec.contains('y');
    if x_log && x_lim.into_iter().any(|v| v <= 0.0) {
        return Err(RookError::GraphicsViewportInvalid {
            detail: format!("logarithmic 'xlim' must be strictly positive (got {x_lim:?})"),
        });
    }
    if y_log && y_lim.into_iter().any(|v| v <= 0.0) {
        return Err(RookError::GraphicsViewportInvalid {
            detail: format!("logarithmic 'ylim' must be strictly positive (got {y_lim:?})"),
        });
    }
    let dev = vm.graphics_mgr.active_device_mut("plot.window")?;
    let mut ux0 = if x_log { x_lim[0].log10() } else { x_lim[0] };
    let mut ux1 = if x_log { x_lim[1].log10() } else { x_lim[1] };
    let mut uy0 = if y_log { y_lim[0].log10() } else { y_lim[0] };
    let mut uy1 = if y_log { y_lim[1].log10() } else { y_lim[1] };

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
    if !x_log
        && !y_log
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
            let sign: f64 = if ux1 >= ux0 { 0.5 } else { -0.5 };
            ux0 = (-sign).mul_add(target_dx, mid);
            ux1 = sign.mul_add(target_dx, mid);
        } else {
            let target_dy = (x_per_pt * ph) / asp;
            let mid = f64::midpoint(uy0, uy1);
            let sign: f64 = if uy1 >= uy0 { 0.5 } else { -0.5 };
            uy0 = (-sign).mul_add(target_dy, mid);
            uy1 = sign.mul_add(target_dy, mid);
        }
    }
    dev.par.usr = [ux0, ux1, uy0, uy1];
    dev.par.xlog = x_log;
    dev.par.ylog = y_log;
    Ok(())
}

/// Evaluates `graphics::plot.window(xlim, ylim, log = "", asp = NA)`.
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
/// Propagates `E1501` or `E1502` errors.
fn eval_base_plot_window(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let x_lim = parse_finite_range2(
        Vm::arg_by_tag_or_pos(args, "xlim", 0).unwrap_or(&RVal::Null),
        "xlim",
        warns,
    )?;
    let y_lim = parse_finite_range2(
        Vm::arg_by_tag_or_pos(args, "ylim", 1).unwrap_or(&RVal::Null),
        "ylim",
        warns,
    )?;
    let log_spec = opt_str(Vm::arg_by_tag_or_pos(args, "log", 2), "");
    let asp_val = opt_f64(Vm::arg_by_tag_or_pos(args, "asp", 3), f64::NAN, warns);
    let asp_opt = asp_val.is_finite().then_some(asp_val);
    apply_plot_window(vm, x_lim, y_lim, &log_spec, asp_opt)?;
    Ok(EvalOutput::invis(RVal::Null))
}

/// Reads a single `par` field by R parameter name into an [`RVal`].
///
/// # Arguments
/// * `par` - Active [`GraphicalParams`].
/// * `key` - R `par()` parameter name.
///
/// # Returns
/// `Some(RVal)` when `key` is a recognized `par()` query key, otherwise `None`.
fn read_single_par_field(par: &GraphicalParams, key: &str) -> Option<RVal> {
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
        "new" => Some(RVal::scalar_bool(par.next_frame.is_overlay())),
        _ => None,
    }
}

/// Snapshots every canonical `par()` field into a named [`RVal::List`].
///
/// # Arguments
/// * `par` - Active [`GraphicalParams`].
///
/// # Returns
/// Named list containing all [`ALL_PAR_KEYS`] entries.
fn snapshot_all_par(par: &GraphicalParams) -> RVal {
    let elems: Vec<RVal> = ALL_PAR_KEYS
        .iter()
        .map(|&k| read_single_par_field(par, k).unwrap_or(RVal::Null))
        .collect();
    let names: Vec<Option<String>> = ALL_PAR_KEYS.iter().map(|&k| Some(k.to_owned())).collect();
    RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(names),
            ..RAttrs::default()
        },
    }))
}

/// Evaluates `graphics::par(...)` (both parameter queries and mutations).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Named list (or unwrapped value for a single unnamed query); invisible on mutation.
///
/// # Errors
/// Propagates invalid parameter length or color parsing errors.
fn eval_base_par(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    ensure_open_graphics_device(vm);
    let pal_snapshot = vm.graphics_mgr.palette.clone();
    let mut par = active_par_snapshot(vm);
    if args.is_empty() {
        return Ok(EvalOutput::vis(snapshot_all_par(&par)));
    }

    let mut expanded_updates: Vec<(String, RVal)> = Vec::new();
    let mut query_keys: Vec<String> = Vec::new();
    for (tag_opt, val) in args {
        if let Some(tag) = tag_opt {
            if tag != "no.readonly" {
                expanded_updates.push((tag.clone(), val.clone()));
            }
        } else if let RVal::List(lb) = val
            && let Some(ref lnames) = lb.attrs.names
        {
            for (k_opt, elem) in lnames.iter().zip(lb.elems.iter()) {
                if let Some(k) = k_opt {
                    expanded_updates.push((k.clone(), elem.clone()));
                }
            }
        } else {
            query_keys.extend(as_chr_vec(val).into_iter().flatten());
        }
    }

    if expanded_updates.is_empty() {
        return Ok(eval_par_query(&par, query_keys));
    }

    let mut old_elems = Vec::with_capacity(expanded_updates.len());
    let mut old_names = Vec::with_capacity(expanded_updates.len());
    let mut needs_plt_recompute = false;
    let mut clear_layout_grid = false;

    for (key, val) in &expanded_updates {
        old_elems.push(read_single_par_field(&par, key).unwrap_or(RVal::Null));
        old_names.push(Some(key.clone()));
        let (recompute, clear_grid) =
            apply_single_par_update(&mut par, key, val, &pal_snapshot, warns)?;
        needs_plt_recompute |= recompute;
        clear_layout_grid |= clear_grid;
    }

    let active = vm.graphics_mgr.active_id;
    for (&id, dev) in &mut vm.graphics_mgr.devices {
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

/// Evaluates a read-only `par("usr")` or `par(c("mar", "col"))` query.
///
/// # Arguments
/// * `par` - Active [`GraphicalParams`].
/// * `query_keys` - Requested parameter names.
///
/// # Returns
/// Visible unwrapped value (1 key) or named list (`!= 1` keys).
fn eval_par_query(par: &GraphicalParams, query_keys: Vec<String>) -> EvalOutput {
    if query_keys.is_empty() {
        return EvalOutput::vis(snapshot_all_par(par));
    }
    if let [first_k] = query_keys.as_slice() {
        return EvalOutput::vis(read_single_par_field(par, first_k).unwrap_or(RVal::Null));
    }
    let mut elems = Vec::with_capacity(query_keys.len());
    let mut names = Vec::with_capacity(query_keys.len());
    for k in query_keys {
        elems.push(read_single_par_field(par, &k).unwrap_or(RVal::Null));
        names.push(Some(k));
    }
    EvalOutput::vis(RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(names),
            ..RAttrs::default()
        },
    })))
}

/// Applies one `(key, val)` mutation to `par`, returning `(needs_plt_recompute, clear_layout_grid)`.
///
/// # Arguments
/// * `par` - Mutable [`GraphicalParams`] being updated.
/// * `key` - `par()` parameter name.
/// * `val` - Replacement [`RVal`].
/// * `palette` - Session color palette.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `(needs_plt_recompute, clear_layout_grid)` flags.
///
/// # Errors
/// Propagates wrong-length vector (`mar`/`oma`/`fig`/`plt`/`usr`/`mgp`) or color/lty errors.
fn apply_single_par_update(
    par: &mut GraphicalParams,
    key: &str,
    val: &RVal,
    palette: &[ColorRgba8],
    warns: &mut Vec<&'static str>,
) -> RookResult<(bool, bool)> {
    match key {
        "bg" | "fg" | "col" | "col.axis" | "col.lab" | "col.main" | "col.sub" => {
            let parsed = slice_get(
                &parse_colors_rval(Some(val), palette, ColorRgba8::BLACK, warns)?,
                0,
                ColorRgba8::BLACK,
            );
            match key {
                "bg" => par.bg = parsed,
                "fg" => par.fg = parsed,
                "col" => par.col = parsed,
                "col.axis" => par.col_axis = parsed,
                "col.lab" => par.col_lab = parsed,
                "col.main" => par.col_main = parsed,
                _ => par.col_sub = parsed,
            }
            Ok((false, false))
        }
        "cex" => {
            par.cex = opt_f64(Some(val), par.cex, warns).max(0.05);
            Ok((true, false))
        }
        "cex.axis" => {
            par.cex_axis = opt_f64(Some(val), par.cex_axis, warns).max(0.05);
            Ok((false, false))
        }
        "cex.lab" => {
            par.cex_lab = opt_f64(Some(val), par.cex_lab, warns).max(0.05);
            Ok((false, false))
        }
        "cex.main" => {
            par.cex_main = opt_f64(Some(val), par.cex_main, warns).max(0.05);
            Ok((false, false))
        }
        "cex.sub" => {
            par.cex_sub = opt_f64(Some(val), par.cex_sub, warns).max(0.05);
            Ok((false, false))
        }
        "lwd" => {
            par.lwd = opt_f64(Some(val), par.lwd, warns).max(0.1);
            Ok((false, false))
        }
        "lty" => {
            par.lty = slice_get(&parse_ltys_rval(Some(val), par.lty, warns)?, 0, par.lty);
            Ok((false, false))
        }
        "pch" => {
            par.pch = slice_get(&parse_pchs_rval(Some(val), par.pch, warns), 0, par.pch);
            Ok((false, false))
        }
        _ => apply_layout_or_font_par_update(par, key, val, warns),
    }
}

/// Applies font, margin, layout-grid, or axis-style `par()` updates.
///
/// # Arguments
/// * `par` - Mutable [`GraphicalParams`] being updated.
/// * `key` - `par()` parameter name.
/// * `val` - Replacement [`RVal`].
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `(needs_plt_recompute, clear_layout_grid)` flags.
///
/// # Errors
/// Propagates wrong-length `mar`/`oma`/`fig`/`plt`/`usr`/`mgp` errors.
fn apply_layout_or_font_par_update(
    par: &mut GraphicalParams,
    key: &str,
    val: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<(bool, bool)> {
    match key {
        "font" | "font.axis" | "font.lab" | "font.main" | "font.sub" => {
            let fi = as_r_int_vec(val, warns)
                .first()
                .and_then(|r| r.to_finite_i32())
                .unwrap_or(1);
            let face = FontFace::from_code(fi);
            match key {
                "font" => par.font = face,
                "font.axis" => par.font_axis = face,
                "font.lab" => par.font_lab = face,
                "font.main" => par.font_main = face,
                _ => par.font_sub = face,
            }
            Ok((false, false))
        }
        "ps" => {
            par.ps = opt_f64(Some(val), par.ps, warns).max(1.0);
            Ok((true, false))
        }
        "family" => {
            par.family = opt_str(Some(val), "");
            Ok((false, false))
        }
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
            match key {
                "mar" => {
                    par.mar = arr;
                    Ok((true, false))
                }
                "oma" => {
                    par.oma = arr;
                    Ok((true, false))
                }
                "fig" => {
                    par.fig = arr;
                    Ok((true, false))
                }
                "plt" => {
                    par.plt = arr;
                    Ok((false, false))
                }
                _ => {
                    par.usr = arr;
                    Ok((false, false))
                }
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
            par.mfgrid = [nr, nc];
            par.mf_order = if key == "mfrow" {
                rook_rt_graphics::MultiFigureOrder::RowMajor
            } else {
                rook_rt_graphics::MultiFigureOrder::ColMajor
            };
            par.mf_next_cell = 0;
            Ok((true, true))
        }
        _ => apply_misc_par_update(par, key, val, warns),
    }
}

/// Applies `las`, `adj`, `srt`, `xpd`, `pty`, `bty`, `tcl`, `mgp`, `ann`, `xaxs`, `yaxs`, and `new` updates.
///
/// # Arguments
/// * `par` - Mutable [`GraphicalParams`] being updated.
/// * `key` - `par()` parameter name.
/// * `val` - Replacement [`RVal`].
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `(needs_plt_recompute, clear_layout_grid)` flags.
///
/// # Errors
/// Propagates wrong-length `mgp` errors.
fn apply_misc_par_update(
    par: &mut GraphicalParams,
    key: &str,
    val: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<(bool, bool)> {
    match key {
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
            return Ok((true, false));
        }
        "bty" => par.bty = opt_str(Some(val), "o").chars().next().unwrap_or('o'),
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
        "xaxs" => par.xaxs = opt_str(Some(val), "r").chars().next().unwrap_or('r'),
        "yaxs" => par.yaxs = opt_str(Some(val), "r").chars().next().unwrap_or('r'),
        "new" => {
            par.next_frame = rook_rt_graphics::NextFrameMode::from_overlay_flag(opt_bool(
                Some(val),
                false,
                "new",
            ));
        }
        _ => {}
    }
    Ok((false, false))
}
