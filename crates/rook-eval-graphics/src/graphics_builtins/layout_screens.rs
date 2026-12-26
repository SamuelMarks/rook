// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Base multi-panel layout builtins (`layout`, `layout.show`, `split.screen`, `screen`, `erase.screen`, `close.screen`).

use super::axes_legend_text::eval_base_box;
use super::par_layout::apply_plot_window;
use super::plotmath_legend_text::eval_base_text;
use super::scene_helpers::{begin_auto_base_plot, ensure_open_graphics_device};
use super::{
    as_f64_vec, as_r_dbl_vec, as_r_int_vec, non_null_arg_ref, opt_bool, rval_len, scalar_f64,
    slice_cycle, slice_get,
};
use rook_core::RInteger;
use rook_error::RookResult;
use rook_eval_core::coerce::to_int_vec;
use rook_eval_core::value::{EvalOutput, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_graphics::{
    ColorRgba8, GraphicsDeviceState, LayoutGridSpec, LineType, ScenePrimitive, usize_to_pt_f64,
};

/// Evaluates `graphics::layout(mat, widths = rep(1, ncol(mat)), heights = rep(1, nrow(mat)), respect = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible integer scalar equal to `max(mat)`.
///
/// # Errors
/// Propagates invalid `mat` shape or non-positive panel index errors.
pub(super) fn eval_base_layout(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    ensure_open_graphics_device(vm);
    let mat = Vm::arg_by_tag_or_pos(args, "mat", 0).unwrap_or(&RVal::Null);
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
    let widths = parse_layout_weights(Vm::arg_by_tag_or_pos(args, "widths", 1), cols, warns);
    let heights = parse_layout_weights(Vm::arg_by_tag_or_pos(args, "heights", 2), rows, warns);
    let active = vm.graphics_mgr.active_id;
    for (&id, dev) in &mut vm.graphics_mgr.devices {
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

/// Parses cyclic positive column widths or row heights for `layout()`.
///
/// # Arguments
/// * `arg_opt` - Optional `widths` or `heights` R vector.
/// * `count` - Target column or row count.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Vector of `count` positive weights.
fn parse_layout_weights(
    arg_opt: Option<&RVal>,
    count: usize,
    warns: &mut Vec<&'static str>,
) -> Vec<f64> {
    arg_opt.and_then(non_null_arg_ref).map_or_else(
        || vec![1.0; count],
        |wv| {
            let d: Vec<f64> = as_r_dbl_vec(wv, warns)
                .into_iter()
                .map(|x| x.to_f64().abs().max(0.01))
                .collect();
            (0..count).map(|i| slice_cycle(&d, i, 1.0)).collect()
        },
    )
}

/// Evaluates `graphics::layout.show(n = 1)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible `NULL`.
pub(super) fn eval_base_layout_show(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> EvalOutput {
    let n_show = Vm::arg_by_tag_or_pos(args, "n", 0)
        .and_then(|v| to_int_vec(v, warns).ok())
        .and_then(|iv| iv.first().copied())
        .and_then(RInteger::to_finite_i32)
        .and_then(|i| usize::try_from(i).ok())
        .unwrap_or(1);
    for p in 1..=n_show {
        begin_auto_base_plot(vm);
        let _ = apply_plot_window(vm, [0.0, 1.0], [0.0, 1.0], "", None);
        let _ = eval_base_box(vm, &[], warns);
        let _ = eval_base_text(
            vm,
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

/// Evaluates `split.screen`, `screen`, `erase.screen`, and `close.screen`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Screen index vector (or `FALSE` when all screens are closed).
///
/// # Errors
/// Propagates invalid `figs` or screen number errors.
pub(super) fn eval_base_split_screen(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    ensure_open_graphics_device(vm);
    let active = vm.graphics_mgr.active_id;
    let mut res: RookResult<EvalOutput> = Ok(EvalOutput::invis(RVal::Null));
    for (&id, dev) in &mut vm.graphics_mgr.devices {
        if Some(id) == active {
            res = match name {
                "split.screen" => split_device_screens(dev, args, warns),
                "screen" => select_device_screen(dev, args, warns),
                "erase.screen" => Ok(erase_device_screen(dev, args, warns)),
                _ => Ok(close_device_screens(dev, args, warns)),
            };
        }
    }
    res
}

/// Subdivides the active screen on `dev` via `split.screen(figs, ...)`.
///
/// # Arguments
/// * `dev` - Mutable [`GraphicsDeviceState`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Visible integer vector of newly allocated screen indices.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] when `figs` is missing or malformed.
fn split_device_screens(
    dev: &mut GraphicsDeviceState,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let Some(figs) = Vm::arg_by_tag_or_pos(args, "figs", 0) else {
        return Err(rt_err("'figs' must be specified in split.screen()"));
    };
    let parent_box = dev
        .active_screen
        .and_then(|s| dev.screens.get(s.saturating_sub(1)).copied())
        .unwrap_or([0.0, 1.0, 0.0, 1.0]);
    let span_x = parent_box[1] - parent_box[0];
    let span_y = parent_box[3] - parent_box[2];
    let mut new_ids = Vec::new();
    if let Some(dims) = figs.attrs().and_then(|a| a.dim.as_ref())
        && dims.len() == 2
        && slice_get(dims, 1, 0) == 4
    {
        let nr = slice_get(dims, 0, 0);
        let flat = as_f64_vec(figs, warns);
        for r in 0..nr {
            let lx = slice_get(&flat, r, 0.0).mul_add(span_x, parent_box[0]);
            let rx = slice_get(&flat, r.saturating_add(nr), 1.0).mul_add(span_x, parent_box[0]);
            let by = slice_get(&flat, r.saturating_add(nr.saturating_mul(2)), 0.0)
                .mul_add(span_y, parent_box[2]);
            let ty = slice_get(&flat, r.saturating_add(nr.saturating_mul(3)), 1.0)
                .mul_add(span_y, parent_box[2]);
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
        let cw = span_x / usize_to_pt_f64(nc);
        let rh = span_y / usize_to_pt_f64(nr);
        for r in 0..nr {
            for c in 0..nc {
                let x0 = usize_to_pt_f64(c).mul_add(cw, parent_box[0]);
                let x1 = x0 + cw;
                let y1 = (-usize_to_pt_f64(r)).mul_add(rh, parent_box[3]);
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

/// Selects screen `n` via `screen(n, new = TRUE)`.
///
/// # Arguments
/// * `dev` - Mutable [`GraphicsDeviceState`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible active screen index (or `FALSE` when no screens exist).
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] when `n` is out of bounds.
fn select_device_screen(
    dev: &mut GraphicsDeviceState,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    if let Some(nv) = Vm::arg_by_tag_or_pos(args, "n", 0).and_then(non_null_arg_ref) {
        let idx = as_r_int_vec(nv, warns)
            .first()
            .and_then(|i| i.to_finite_i32())
            .and_then(|i| usize::try_from(i).ok())
            .unwrap_or(0);
        if idx == 0 || idx > dev.screens.len() {
            return Err(rt_err(format!("invalid screen number {idx}")));
        }
        dev.active_screen = Some(idx);
        let sbox = slice_get(&dev.screens, idx.saturating_sub(1), [0.0, 1.0, 0.0, 1.0]);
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

/// Paints an opaque background rectangle over screen `n` via `erase.screen(n)`.
///
/// # Arguments
/// * `dev` - Mutable [`GraphicsDeviceState`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible `NULL`.
fn erase_device_screen(
    dev: &mut GraphicsDeviceState,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> EvalOutput {
    let idx = Vm::arg_by_tag_or_pos(args, "n", 0)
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
    EvalOutput::invis(RVal::Null)
}

/// Closes screens on `dev` via `close.screen(n, all.screens = FALSE)`.
///
/// # Arguments
/// * `dev` - Mutable [`GraphicsDeviceState`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Remaining screen index vector (or invisible `FALSE` when all screens close).
fn close_device_screens(
    dev: &mut GraphicsDeviceState,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> EvalOutput {
    let all = opt_bool(
        Vm::arg_by_tag_or_pos(args, "all.screens", 1),
        false,
        "all.screens",
    );
    let drop_cnt = Vm::arg_by_tag_or_pos(args, "n", 0).map_or(dev.screens.len(), |nv| {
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
        EvalOutput::invis(RVal::scalar_bool(false))
    } else {
        let rem: Vec<RInteger> = (1..=dev.screens.len())
            .map(|i| RInteger::from_raw_abi(i32::try_from(i).unwrap_or(1)))
            .collect();
        EvalOutput::vis(RVal::int_vec(rem))
    }
}
