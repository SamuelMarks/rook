// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Categorical summary plots (`boxplot`, `boxplot.default`, `boxplot.formula`, `barplot`, `pie`).

use super::axes_legend_text::{eval_base_axis, eval_base_box, eval_base_title};
use super::base_barplot_pie::{eval_base_barplot, eval_base_pie};
use super::base_highlevel::sorted_quantile;
use super::scene_helpers::{
    PchSymbolSpec, begin_auto_base_plot, emit_pch_symbol, record_prims_on_open_page,
    setup_auto_linear_window_and_vp,
};
use super::{
    arg_by_tag, as_chr_vec, as_r_dbl_vec, build_classed_list, colors_or_default, non_null_arg_ref,
    opt_bool, opt_f64, slice_cycle, slice_get,
};
use rook_core::{RDouble, RInteger};
use rook_eval_core::value::{
    AtomicStorage, EvalFlow, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err,
};
use rook_eval_core::vm::{S3ActiveContext, Vm};
use rook_eval_data::dataframe::as_data_frame_list;
use rook_eval_data::relational::{FactorParts, coerce_to_factor_parts};
use rook_eval_stats::stats_models::{build_model_frame_and_spec, coerce_to_formula};
use rook_rt_graphics::{
    ColorRgba8, LineEnd, LineJoin, LineType, ScenePrimitive, ViewportTransform, usize_to_pt_f64,
};
use std::rc::Rc;

/// Computed five-number summary, notch intervals, and outliers for [`eval_base_boxplot`].
struct BoxplotSummary {
    /// `5 x n_groups` column-major summary matrix values.
    stats_col_major: Vec<RDouble>,
    /// `2 x n_groups` column-major notch confidence intervals.
    conf_col_major: Vec<RDouble>,
    /// Per-group finite observation counts.
    n_obs_vec: Vec<RDouble>,
    /// Outlier observation values.
    out_vals: Vec<RDouble>,
    /// 1-based group indices for `out_vals`.
    out_groups: Vec<RDouble>,
    /// Overall finite minimum across all groups.
    data_min: f64,
    /// Overall finite maximum across all groups.
    data_max: f64,
}

/// Returns `true` when `name` is `boxplot`, `boxplot.default`, `boxplot.formula`, `barplot`, or `pie`.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` if `name` is handled by `base_categorical`.
#[inline]
pub(super) fn is_categorical_builtin(name: &str) -> bool {
    matches!(
        name,
        "boxplot" | "boxplot.default" | "boxplot.formula" | "barplot" | "pie"
    )
}

/// Dispatches `boxplot`, `boxplot.default`, `boxplot.formula`, `barplot`, and `pie`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin function name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Caller lexical environment ID.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Builtin [`FlowResult`].
///
/// # Errors
/// Propagates S3 method, formula parsing, or invalid `barplot`/`pie` argument errors.
pub(super) fn eval_categorical_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    match name {
        "boxplot" => eval_base_boxplot_generic(vm, args, env_id, warns),
        "boxplot.default" => Ok(eval_base_boxplot(vm, args, warns)),
        "boxplot.formula" => eval_base_boxplot_formula(vm, args, env_id, warns),
        "barplot" => eval_base_barplot(vm, args, warns).map_err(EvalFlow::from),
        _ => eval_base_pie(vm, args, warns).map_err(EvalFlow::from),
    }
}

/// Evaluates S3 generic `graphics::boxplot(x, ...)`, dispatching to `boxplot.<class>` or `boxplot.default`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `env_id` - Caller lexical environment ID.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Boxplot summary list [`FlowResult`].
///
/// # Errors
/// Propagates S3 method errors.
fn eval_base_boxplot_generic(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let first = Vm::arg_by_tag_or_pos(args, "x", 0)
        .or_else(|| arg_by_tag(args, "formula"))
        .unwrap_or(&RVal::Null);
    if first.is_object()
        && let Some((mname, mfn, rem)) = vm.find_s3_op_or_group("boxplot", None, first, env_id)
    {
        let ctx = S3ActiveContext {
            generic: "boxplot".to_owned(),
            method_name: mname,
            remaining_classes: rem,
            forwarded_args: args.to_vec(),
            search_env: env_id,
        };
        return vm.invoke_s3_method_with_ctx(mfn, ctx);
    }
    Ok(eval_base_boxplot(vm, args, warns))
}

/// Evaluates `graphics::boxplot.formula(formula, data = NULL, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `env_id` - Caller lexical environment ID.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Boxplot summary list [`FlowResult`].
///
/// # Errors
/// Propagates formula parsing or model-frame errors.
pub(super) fn eval_base_boxplot_formula(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let f_arg = Vm::arg_by_tag_or_pos(args, "formula", 0)
        .or_else(|| arg_by_tag(args, "x"))
        .ok_or_else(|| rt_err("'formula' missing in boxplot.formula()"))?;
    let f_val = coerce_to_formula(f_arg, env_id)?;
    let mut mf_args = vec![(Some("formula".to_owned()), f_val)];
    if let Some(dv) = Vm::arg_by_tag_or_pos(args, "data", 1).and_then(non_null_arg_ref) {
        mf_args.push((Some("data".to_owned()), dv.clone()));
    }
    let (mf, spec) = build_model_frame_and_spec(vm, &mf_args, env_id)?;
    if spec.response_expr.is_none() || spec.rhs_var_exprs.is_empty() {
        return Err(rt_err("boxplot.formula requires 'response ~ group' formula").into());
    }
    let cols = as_data_frame_list(&mf).map_or(&[][..], |lb| lb.elems.as_slice());
    let y_vals = as_r_dbl_vec(cols.first().unwrap_or(&RVal::Null), warns);
    let fp = coerce_to_factor_parts(cols.get(1).unwrap_or(&RVal::Null)).unwrap_or(FactorParts {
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
    Ok(eval_base_boxplot(vm, &fwd, warns))
}

/// Evaluates `graphics::boxplot.default(x, ..., range = 1.5, names, plot = TRUE, horizontal = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Boxplot summary list (`stats`, `n`, `conf`, `out`, `group`, `names`).
pub(super) fn eval_base_boxplot(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> EvalOutput {
    let (mut groups, group_names) = extract_boxplot_groups(args, warns);
    let range_mult = opt_f64(arg_by_tag(args, "range"), 1.5, warns).max(0.0);
    let n_groups = groups.len().max(1);
    let summary = compute_boxplot_stats(&mut groups, range_mult);

    let do_plot = opt_bool(arg_by_tag(args, "plot"), true, "plot");
    if do_plot {
        draw_boxplot_panels(vm, args, n_groups, &group_names, &summary, warns);
    }

    let stats_mat = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(summary.stats_col_major),
        RAttrs {
            dim: Some(vec![5, n_groups]),
            ..RAttrs::default()
        },
    )));
    let conf_mat = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(summary.conf_col_major),
        RAttrs {
            dim: Some(vec![2, n_groups]),
            ..RAttrs::default()
        },
    )));
    let res = build_classed_list(
        vec![
            ("stats", stats_mat),
            ("n", RVal::dbl_vec(summary.n_obs_vec)),
            ("conf", conf_mat),
            ("out", RVal::dbl_vec(summary.out_vals)),
            ("group", RVal::dbl_vec(summary.out_groups)),
            (
                "names",
                RVal::chr_vec(group_names.into_iter().map(Some).collect()),
            ),
        ],
        &[],
    );
    if do_plot {
        EvalOutput::invis(res)
    } else {
        EvalOutput::vis(res)
    }
}

/// Extracts `(groups, group_names)` from list, 2D matrix, or variadic vectors for `boxplot.default()`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `(groups, group_names)` vectors.
fn extract_boxplot_groups(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> (Vec<Vec<f64>>, Vec<String>) {
    let x_val = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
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

    if let Some(nv) = arg_by_tag(args, "names").and_then(non_null_arg_ref) {
        for (idx, opt_s) in as_chr_vec(nv).into_iter().enumerate() {
            if let Some(dst) = group_names.get_mut(idx)
                && let Some(s) = opt_s
            {
                *dst = s;
            }
        }
    }
    (groups, group_names)
}

/// Computes five-number summaries, notch intervals, and outlier lists across `groups`.
///
/// # Arguments
/// * `groups` - Mutable per-group numeric sample vectors (sorted in place).
/// * `range_mult` - Whisker fence IQR multiplier (`1.5` default).
///
/// # Returns
/// [`BoxplotSummary`].
fn compute_boxplot_stats(groups: &mut [Vec<f64>], range_mult: f64) -> BoxplotSummary {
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
            stats_col_major.extend([RDouble::NA; 5]);
            conf_col_major.extend([RDouble::NA; 2]);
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
            let lo_fence = (-range_mult).mul_add(iqr, q1);
            let hi_fence = range_mult.mul_add(iqr, q3);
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

    BoxplotSummary {
        stats_col_major,
        conf_col_major,
        n_obs_vec,
        out_vals,
        out_groups,
        data_min,
        data_max,
    }
}

/// Renders box-and-whisker glyphs, outliers, axes, and titles for [`eval_base_boxplot`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `n_groups` - Number of plotted groups.
/// * `group_names` - Category axis labels.
/// * `summary` - Precomputed [`BoxplotSummary`].
/// * `warns` - Coercion warning collector.
fn draw_boxplot_panels(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    n_groups: usize,
    group_names: &[String],
    summary: &BoxplotSummary,
    warns: &mut Vec<&'static str>,
) {
    let horiz = opt_bool(arg_by_tag(args, "horizontal"), false, "horizontal");
    begin_auto_base_plot(vm);
    let (d_min, d_max) = if summary.data_min.is_finite() {
        (summary.data_min, summary.data_max)
    } else {
        (0.0, 1.0)
    };
    let grp_lim = [0.5, usize_to_pt_f64(n_groups) + 0.5];
    let val_lim = if (d_max - d_min).abs() <= 1e-12 {
        [d_min - 1.0, d_max + 1.0]
    } else {
        [d_min, d_max]
    };
    let (x_lim, y_lim) = if horiz {
        (val_lim, grp_lim)
    } else {
        (grp_lim, val_lim)
    };
    let vp = setup_auto_linear_window_and_vp(vm, x_lim, y_lim, None, false);
    let pal = vm.graphics_mgr.palette.clone();
    let def_fill = ColorRgba8::rgb(211, 211, 211);
    let fills = colors_or_default(arg_by_tag(args, "col"), &pal, def_fill, warns);
    let borders = colors_or_default(arg_by_tag(args, "border"), &pal, ColorRgba8::BLACK, warns);

    let mut prims = Vec::new();
    for g_idx in 0..n_groups {
        emit_single_box_glyph(&mut prims, &vp, g_idx, horiz, summary, (&fills, &borders));
    }
    for (&ov, &og) in summary.out_vals.iter().zip(summary.out_groups.iter()) {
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
            PchSymbolSpec {
                cx: ox,
                cy: oy,
                pch: 1,
                radius_pt: 3.2,
                col: ColorRgba8::BLACK,
                bg: ColorRgba8::TRANSPARENT,
                lwd: 1.0,
            },
        );
    }
    record_prims_on_open_page(vm, prims);

    let at_vals = RVal::dbl_vec(
        (1..=n_groups)
            .map(|i| RDouble::from_f64(usize_to_pt_f64(i)))
            .collect(),
    );
    let lbl_vals = RVal::chr_vec(group_names.iter().cloned().map(Some).collect());
    let cat_side = if horiz { 2 } else { 1 };
    let num_side = if horiz { 1 } else { 2 };
    let _ = eval_base_axis(
        vm,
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
    let _ = eval_base_axis(
        vm,
        &[(
            Some("side".to_owned()),
            RVal::scalar_int(RInteger::from_raw_abi(num_side)),
        )],
        warns,
    );
    let _ = eval_base_box(vm, &[], warns);
    let mut t_args = Vec::new();
    for k in ["main", "xlab", "ylab"] {
        if let Some(v) = arg_by_tag(args, k) {
            t_args.push((Some(k.to_owned()), v.clone()));
        }
    }
    if !t_args.is_empty() {
        let _ = eval_base_title(vm, &t_args, warns);
    }
}

/// Emits IQR box, median bar, dashed whiskers, and staples for one group in `boxplot()`.
///
/// # Arguments
/// * `prims` - Destination scene primitive buffer.
/// * `vp` - Active [`ViewportTransform`].
/// * `g_idx` - Zero-based group index.
/// * `horiz` - `true` for horizontal boxplots.
/// * `summary` - Precomputed [`BoxplotSummary`].
/// * `palette_pair` - `(fills, borders)` color slices.
fn emit_single_box_glyph(
    prims: &mut Vec<ScenePrimitive>,
    vp: &ViewportTransform,
    g_idx: usize,
    horiz: bool,
    summary: &BoxplotSummary,
    palette_pair: (&[ColorRgba8], &[ColorRgba8]),
) {
    let (fills, borders) = palette_pair;
    let base = g_idx.saturating_mul(5);
    let lo_w = slice_get(&summary.stats_col_major, base, RDouble::NA).to_f64();
    let q1 = slice_get(
        &summary.stats_col_major,
        base.saturating_add(1),
        RDouble::NA,
    )
    .to_f64();
    let med = slice_get(
        &summary.stats_col_major,
        base.saturating_add(2),
        RDouble::NA,
    )
    .to_f64();
    let q3 = slice_get(
        &summary.stats_col_major,
        base.saturating_add(3),
        RDouble::NA,
    )
    .to_f64();
    let hi_w = slice_get(
        &summary.stats_col_major,
        base.saturating_add(4),
        RDouble::NA,
    )
    .to_f64();
    if !med.is_finite() {
        return;
    }
    let hw = 0.28_f64;
    let center = usize_to_pt_f64(g_idx.saturating_add(1));
    let fc = slice_cycle(fills, g_idx, ColorRgba8::rgb(211, 211, 211));
    let bc = slice_cycle(borders, g_idx, ColorRgba8::BLACK);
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
    for (a, b, lty) in [
        (map_pt(center, lo_w), map_pt(center, q1), LineType::Dashed),
        (map_pt(center, q3), map_pt(center, hi_w), LineType::Dashed),
        (
            map_pt((-0.5_f64).mul_add(hw, center), lo_w),
            map_pt(0.5_f64.mul_add(hw, center), lo_w),
            LineType::Solid,
        ),
        (
            map_pt((-0.5_f64).mul_add(hw, center), hi_w),
            map_pt(0.5_f64.mul_add(hw, center), hi_w),
            LineType::Solid,
        ),
    ] {
        prims.push(ScenePrimitive::Polyline {
            points: vec![a, b],
            stroke: bc,
            lwd: 1.0,
            lty,
            lend: LineEnd::Round,
            ljoin: LineJoin::Round,
        });
    }
}
