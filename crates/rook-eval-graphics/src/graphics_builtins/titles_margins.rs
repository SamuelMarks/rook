// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Base `title()` and `mtext()` margin annotation builtins (`rook-eval-graphics`).

use super::par_layout::prepare_base_viewport_and_clip;
use super::plotmath_legend_text::{
    LabelStyle, PlotLabel, build_label_primitive, parse_labels_rval,
};
use super::scene_helpers::{active_par_snapshot, push_prim_open};
use super::{arg_by_tag, colors_or_default, opt_bool, opt_f64, slice_get};
use rook_core::RInteger;
use rook_error::RookResult;
use rook_eval_core::coerce::to_int_vec;
use rook_eval_core::value::{EvalOutput, RVal};
use rook_eval_core::vm::Vm;
use rook_rt_graphics::{ColorRgba8, FontFace, ViewportTransform};

/// Evaluates `graphics::title(main = NULL, sub = NULL, xlab = NULL, ylab = NULL, ...)`.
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
pub(super) fn eval_base_title(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let vp = prepare_base_viewport_and_clip(vm, "title", true)?;
    let main_lbls = parse_labels_rval(Vm::arg_by_tag_or_pos(args, "main", 0));
    let sub_lbls = parse_labels_rval(Vm::arg_by_tag_or_pos(args, "sub", 1));
    let x_lbls = parse_labels_rval(Vm::arg_by_tag_or_pos(args, "xlab", 2));
    let y_lbls = parse_labels_rval(Vm::arg_by_tag_or_pos(args, "ylab", 3));

    let ps_snap = active_par_snapshot(vm);
    let lh = ps_snap.line_height_pt();
    let pal = vm.graphics_mgr.palette.clone();
    let col_main = slice_get(
        &colors_or_default(arg_by_tag(args, "col.main"), &pal, ps_snap.col_main, warns),
        0,
        ps_snap.col_main,
    );
    let col_lab = slice_get(
        &colors_or_default(arg_by_tag(args, "col.lab"), &pal, ps_snap.col_lab, warns),
        0,
        ps_snap.col_lab,
    );
    let cex_main = opt_f64(arg_by_tag(args, "cex.main"), ps_snap.cex_main, warns).max(0.05);
    let cex_lab = opt_f64(arg_by_tag(args, "cex.lab"), ps_snap.cex_lab, warns).max(0.05);
    let font_main = arg_by_tag(args, "font.main")
        .and_then(|v| to_int_vec(v, warns).ok())
        .and_then(|iv| iv.first().copied())
        .and_then(RInteger::to_finite_i32)
        .map_or(ps_snap.font_main, FontFace::from_code);

    let mid_x = 0.5_f64.mul_add(vp.width_pt, vp.left_pt);
    let mid_y = 0.5_f64.mul_add(vp.height_pt, vp.top_pt);
    let base_pt = ps_snap.ps * ps_snap.cex;
    let mgp0 = ps_snap.mgp[0];

    emit_optional_centered_title(
        vm,
        main_lbls.first(),
        (mid_x, (-1.5_f64).mul_add(lh, vp.top_pt).max(8.0), 0.0),
        (col_main, base_pt * cex_main, font_main, &ps_snap.family),
    );
    emit_optional_centered_title(
        vm,
        sub_lbls.first(),
        (
            mid_x,
            (mgp0 + 1.0).mul_add(lh, vp.top_pt + vp.height_pt),
            0.0,
        ),
        (
            ps_snap.col_sub,
            base_pt * ps_snap.cex_sub,
            ps_snap.font_sub,
            &ps_snap.family,
        ),
    );
    emit_optional_centered_title(
        vm,
        x_lbls.first(),
        (mid_x, mgp0.mul_add(lh, vp.top_pt + vp.height_pt), 0.0),
        (
            col_lab,
            base_pt * cex_lab,
            ps_snap.font_lab,
            &ps_snap.family,
        ),
    );
    emit_optional_centered_title(
        vm,
        y_lbls.first(),
        ((-mgp0).mul_add(lh, vp.left_pt).max(8.0), mid_y, 90.0),
        (
            col_lab,
            base_pt * cex_lab,
            ps_snap.font_lab,
            &ps_snap.family,
        ),
    );
    Ok(EvalOutput::invis(RVal::Null))
}

/// Emits a centered title/axis label primitive when `lbl_opt` is `Some`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `lbl_opt` - Optional [`PlotLabel`] to render.
/// * `pos_rot` - `(x_pt, y_pt, rot_deg)` placement tuple.
/// * `font_spec` - `(col, font_size_pt, face, family)` typography tuple.
fn emit_optional_centered_title(
    vm: &mut Vm,
    lbl_opt: Option<&PlotLabel>,
    pos_rot: (f64, f64, f64),
    font_spec: (ColorRgba8, f64, FontFace, &str),
) {
    let Some(lbl) = lbl_opt else {
        return;
    };
    let (x_pt, y_pt, rot_deg) = pos_rot;
    let (col, font_size_pt, face, family) = font_spec;
    push_prim_open(
        vm,
        build_label_primitive(
            x_pt,
            y_pt,
            lbl,
            LabelStyle {
                col,
                font_size_pt,
                face,
                family,
                h_adj: 0.5,
                v_adj: 0.0,
                rot_deg,
            },
        ),
    );
}

/// Evaluates `graphics::mtext(text, side = 3, line = 0, outer = FALSE, at = NA, adj = NA, ...)`.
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
pub(super) fn eval_base_mtext(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let labels = parse_labels_rval(Vm::arg_by_tag_or_pos(args, "text", 0));
    if labels.is_empty() {
        return Ok(EvalOutput::invis(RVal::Null));
    }
    let side = Vm::arg_by_tag_or_pos(args, "side", 1)
        .and_then(|v| to_int_vec(v, warns).ok())
        .and_then(|iv| iv.first().copied())
        .and_then(RInteger::to_finite_i32)
        .unwrap_or(3)
        .clamp(1, 4);
    let line = opt_f64(Vm::arg_by_tag_or_pos(args, "line", 2), 0.0, warns);
    let outer = opt_bool(Vm::arg_by_tag_or_pos(args, "outer", 3), false, "outer");
    let vp = prepare_base_viewport_and_clip(vm, "mtext", true)?;
    let (w_pt, h_pt) = vm.graphics_mgr.dev_size_pt();
    let ps_snap = active_par_snapshot(vm);
    let lh = ps_snap.line_height_pt();
    let pal = vm.graphics_mgr.palette.clone();
    let col = slice_get(
        &colors_or_default(arg_by_tag(args, "col"), &pal, ps_snap.col, warns),
        0,
        ps_snap.col,
    );
    let cex_raw = opt_f64(arg_by_tag(args, "cex"), f64::NAN, warns);
    let cex = if cex_raw.is_finite() {
        cex_raw.max(0.05) * ps_snap.cex
    } else {
        ps_snap.cex
    };
    let adj_raw = opt_f64(arg_by_tag(args, "adj"), f64::NAN, warns);
    let h_adj = if adj_raw.is_finite() {
        adj_raw.clamp(0.0, 1.0)
    } else {
        ps_snap.adj
    };
    let face = arg_by_tag(args, "font")
        .and_then(|v| to_int_vec(v, warns).ok())
        .and_then(|iv| iv.first().copied())
        .and_then(RInteger::to_finite_i32)
        .map_or(ps_snap.font, FontFace::from_code);

    let at_raw = opt_f64(Vm::arg_by_tag_or_pos(args, "at", 4), f64::NAN, warns);
    let (x_pt, y_pt, rot) = compute_mtext_anchor(
        &vp,
        (w_pt, h_pt),
        side,
        outer,
        (at_raw, h_adj, (line + 0.5) * lh),
    );

    for lbl in &labels {
        push_prim_open(
            vm,
            build_label_primitive(
                x_pt,
                y_pt,
                lbl,
                LabelStyle {
                    col,
                    font_size_pt: ps_snap.ps * cex,
                    face,
                    family: &ps_snap.family,
                    h_adj,
                    v_adj: 0.5,
                    rot_deg: rot,
                },
            ),
        );
    }
    Ok(EvalOutput::invis(RVal::Null))
}

/// Computes `(x_pt, y_pt, rot_deg)` anchor coordinates for `mtext()`.
///
/// # Arguments
/// * `vp` - Active [`ViewportTransform`].
/// * `dev_size` - `(dev_width_pt, dev_height_pt)`.
/// * `side` - Margin side (`1..=4`).
/// * `outer` - Whether outer device margins are targeted.
/// * `metrics` - `(at_raw, h_adj, dist_pt)` positioning values.
///
/// # Returns
/// `(x_pt, y_pt, rot_deg)` anchor tuple.
fn compute_mtext_anchor(
    vp: &ViewportTransform,
    dev_size: (f64, f64),
    side: i32,
    outer: bool,
    metrics: (f64, f64, f64),
) -> (f64, f64, f64) {
    let (w_pt, h_pt) = dev_size;
    let (at_raw, h_adj, dist_pt) = metrics;
    let (box_l, box_t, box_w, box_h) = if outer {
        (0.0, 0.0, w_pt, h_pt)
    } else {
        (vp.left_pt, vp.top_pt, vp.width_pt, vp.height_pt)
    };
    match side {
        1 => {
            let x = if at_raw.is_finite() {
                if outer {
                    at_raw * w_pt
                } else {
                    vp.native_x_to_pt(at_raw)
                }
            } else {
                h_adj.mul_add(box_w, box_l)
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
                (1.0 - h_adj).mul_add(box_h, box_t)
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
                (1.0 - h_adj).mul_add(box_h, box_t)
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
                h_adj.mul_add(box_w, box_l)
            };
            (x, (box_t - dist_pt).max(4.0), 0.0)
        }
    }
}
