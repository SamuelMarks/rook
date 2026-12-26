// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `grid::` viewport tree navigation (`grid.newpage`, `viewport`, `pushViewport`..`current.vpTree`).

use super::grid_units_gpar::{
    grob_units, make_grid_unit_rval, parse_grid_just, parse_unit_triples_rval, resolve_gpar_rval,
};
use super::scene_helpers::{active_grid_transform_ensured, ensure_open_graphics_device};
use super::{
    build_classed_list, list_field, non_null_arg_ref, opt_bool, opt_range2, opt_str,
    parse_finite_range2,
};
use rook_core::{RDouble, RInteger};
use rook_error::{RookError, RookResult};
use rook_eval_core::coerce::to_int_vec;
use rook_eval_core::value::{EvalOutput, RVal};
use rook_eval_core::vm::Vm;
use rook_rt_graphics::{
    CoordUnit, GraphicsDeviceState, GridViewportEntry, ScenePrimitive, UnitExpr, ViewportTransform,
};

/// Returns `true` when `name` is a `grid::` viewport or `grid.newpage` builtin.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` if `name` is handled by `grid_viewports`.
#[inline]
pub(super) fn is_grid_viewport_builtin(name: &str) -> bool {
    matches!(
        name,
        "grid.newpage"
            | "viewport"
            | "pushViewport"
            | "popViewport"
            | "upViewport"
            | "downViewport"
            | "seekViewport"
            | "current.viewport"
            | "current.vpTree"
    )
}

/// Dispatches `grid.newpage`, `viewport`, `pushViewport`, `popViewport`, `upViewport`,
/// `downViewport`, `seekViewport`, `current.viewport`, and `current.vpTree`.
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
/// Propagates `E1501` `NoActiveGraphicsDevice` or `E1502` `GraphicsViewportInvalid`.
pub(super) fn eval_grid_viewport_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    match name {
        "viewport" => eval_grid_viewport_ctor(args, warns),
        "grid.newpage" => {
            ensure_open_graphics_device(vm);
            let active = vm.graphics_mgr.active_id;
            for (&id, dev) in &mut vm.graphics_mgr.devices {
                if Some(id) == active {
                    dev.start_fresh_page();
                }
            }
            Ok(EvalOutput::invis(RVal::Null))
        }
        "pushViewport" => {
            ensure_open_graphics_device(vm);
            for (_, vp_arg) in args {
                push_single_grid_viewport(vm, vp_arg, warns)?;
            }
            Ok(EvalOutput::invis(snapshot_current_viewport_rval(vm)))
        }
        "popViewport" => {
            let n = parse_nav_steps(args, warns);
            let cur = pop_grid_viewports(vm, n)?;
            Ok(EvalOutput::invis(grid_entry_to_rval(&cur)))
        }
        "upViewport" => eval_up_viewport(vm, args, warns),
        "downViewport" | "seekViewport" => {
            eval_down_or_seek_viewport(vm, name == "seekViewport", args)
        }
        _ => {
            ensure_open_graphics_device(vm);
            Ok(EvalOutput::vis(snapshot_current_viewport_rval(vm)))
        }
    }
}

/// Snapshots the active [`GridViewportEntry`] on `dev`.
///
/// # Arguments
/// * `dev` - Active [`GraphicsDeviceState`].
///
/// # Returns
/// Current [`GridViewportEntry`].
fn current_grid_entry(dev: &GraphicsDeviceState) -> GridViewportEntry {
    let idx = dev.grid_nav_idx.min(dev.grid_stack.len().saturating_sub(1));
    let root_fb = GridViewportEntry {
        name: "ROOT".to_owned(),
        transform: dev.current_grid_transform(),
        clip: false,
        remembered_children: Vec::new(),
    };
    dev.grid_stack.get(idx).cloned().unwrap_or(root_fb)
}

/// Snapshots `current.viewport()` on `vm` as an S3 `"viewport"` [`RVal`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
///
/// # Returns
/// S3 `"viewport"` list [`RVal`].
fn snapshot_current_viewport_rval(vm: &Vm) -> RVal {
    let mut cur_rval = RVal::Null;
    let active = vm.graphics_mgr.active_id;
    for (&id, dev) in &vm.graphics_mgr.devices {
        if Some(id) == active {
            cur_rval = grid_entry_to_rval(&current_grid_entry(dev));
        }
    }
    cur_rval
}

/// Converts a [`GridViewportEntry`] into an S3 `"viewport"` [`RVal`].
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
        &["viewport"],
    )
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

/// Extracts `n` (`default = 1`) step count for `popViewport(n)` and `upViewport(n)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Step count (`0` means return to `"ROOT"`).
fn parse_nav_steps(args: &[(Option<String>, RVal)], warns: &mut Vec<&'static str>) -> usize {
    Vm::arg_by_tag_or_pos(args, "n", 0)
        .and_then(|v| to_int_vec(v, warns).ok())
        .and_then(|iv| iv.first().copied())
        .and_then(RInteger::to_finite_i32)
        .and_then(|i| usize::try_from(i).ok())
        .unwrap_or(1)
}

/// Pushes a single S3 `"viewport"` list [`RVal`] onto the active device's `grid` viewport stack.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `vp_rval` - S3 `"viewport"` list.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `Ok(())` when pushed.
///
/// # Errors
/// Propagates `E1501` `NoActiveGraphicsDevice` or `E1502` `GraphicsViewportInvalid`.
pub(super) fn push_single_grid_viewport(
    vm: &mut Vm,
    vp_rval: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<()> {
    ensure_open_graphics_device(vm);
    let parent_tf = active_grid_transform_ensured(vm, true);
    let ps = parent_tf.font_size_pt;
    let gp_res = resolve_gpar_rval(vm, list_field(vp_rval, "gp"), ps, warns)?;

    let x_expr = grob_units(vp_rval, "x", &[0.5], "npc", warns);
    let y_expr = grob_units(vp_rval, "y", &[0.5], "npc", warns);
    let w_expr = grob_units(vp_rval, "width", &[1.0], "npc", warns);
    let h_expr = grob_units(vp_rval, "height", &[1.0], "npc", warns);
    let (jh, jv) = parse_grid_just(list_field(vp_rval, "just"), None, None, warns);

    let half_npc = UnitExpr::scalar(0.5, CoordUnit::Npc);
    let full_npc = UnitExpr::scalar(1.0, CoordUnit::Npc);
    let center_horiz_pt = parent_tf.resolve_pos_x_pt(x_expr.first().unwrap_or(&half_npc));
    let center_vert_pt = parent_tf.resolve_pos_y_pt(y_expr.first().unwrap_or(&half_npc));
    let w_pt = parent_tf.resolve_extent_pt(w_expr.first().unwrap_or(&full_npc), true);
    let h_pt = parent_tf.resolve_extent_pt(h_expr.first().unwrap_or(&full_npc), false);
    let left_pt = (-jh).mul_add(w_pt, center_horiz_pt);
    let top_pt = (-(1.0 - jv)).mul_add(h_pt, center_vert_pt);

    let x_scale = opt_range2(list_field(vp_rval, "xscale"), [0.0, 1.0], warns);
    let y_scale = opt_range2(list_field(vp_rval, "yscale"), [0.0, 1.0], warns);
    let child_tf = ViewportTransform::new(
        [left_pt, top_pt, w_pt, h_pt],
        x_scale,
        y_scale,
        gp_res.fontsize_pt,
        1.2 * gp_res.fontsize_pt,
    )?;
    let name = opt_str(list_field(vp_rval, "name"), "GRID.VP");
    let clip_on = match list_field(vp_rval, "clip") {
        Some(cv) if cv.typeof_str() == "logical" => opt_bool(Some(cv), false, "clip"),
        Some(cv) => opt_str(Some(cv), "inherit").eq_ignore_ascii_case("on"),
        None => false,
    };

    let active = vm.graphics_mgr.active_id;
    for (&id, dev) in &mut vm.graphics_mgr.devices {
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

/// Pops `n` (`0` = back to `"ROOT"`) viewports from the active `grid` stack.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `n` - Number of viewports to pop (`0` pops all non-ROOT viewports).
///
/// # Returns
/// Active [`GridViewportEntry`] after popping.
///
/// # Errors
/// Returns [`RookError::GraphicsViewportInvalid`] (`E1502`) if attempting to pop `"ROOT"`.
pub(super) fn pop_grid_viewports(vm: &mut Vm, n: usize) -> RookResult<GridViewportEntry> {
    let dev = vm.graphics_mgr.active_device_mut("popViewport")?;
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

/// Evaluates `grid::viewport(x = 0.5, y = 0.5, width = 1, height = 1, default.units = "npc", ...)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// S3 `"viewport"` list [`EvalOutput`].
///
/// # Errors
/// Returns [`RookError::GraphicsViewportInvalid`] (`E1502`) on invalid unit or degenerate scale.
fn eval_grid_viewport_ctor(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let default_unit_name = opt_str(Vm::arg_by_tag_or_pos(args, "default.units", 4), "npc");
    let parsed_unit = CoordUnit::from_unit_str(&default_unit_name)?;
    let to_u_rval = |arg_opt: Option<&RVal>, fb: f64, w: &mut Vec<&'static str>| -> RVal {
        let items = parse_unit_triples_rval(arg_opt, &[fb], parsed_unit, w);
        make_grid_unit_rval(&items)
    };
    let x_u = to_u_rval(Vm::arg_by_tag_or_pos(args, "x", 0), 0.5, warns);
    let y_u = to_u_rval(Vm::arg_by_tag_or_pos(args, "y", 1), 0.5, warns);
    let w_u = to_u_rval(Vm::arg_by_tag_or_pos(args, "width", 2), 1.0, warns);
    let h_u = to_u_rval(Vm::arg_by_tag_or_pos(args, "height", 3), 1.0, warns);
    let just = Vm::arg_by_tag_or_pos(args, "just", 5)
        .cloned()
        .unwrap_or_else(|| RVal::scalar_str("centre".to_owned()));
    let gp = Vm::arg_by_tag_or_pos(args, "gp", 6)
        .cloned()
        .unwrap_or(RVal::Null);
    let clip = Vm::arg_by_tag_or_pos(args, "clip", 7)
        .cloned()
        .unwrap_or_else(|| RVal::scalar_str("inherit".to_owned()));
    let x_scale =
        parse_nondegenerate_vp_scale(Vm::arg_by_tag_or_pos(args, "xscale", 8), "xscale", warns)?;
    let y_scale =
        parse_nondegenerate_vp_scale(Vm::arg_by_tag_or_pos(args, "yscale", 9), "yscale", warns)?;
    let vp_name = opt_str(Vm::arg_by_tag_or_pos(args, "name", 14), "GRID.VP.1");
    let layout_val = Vm::arg_by_tag_or_pos(args, "layout", 11)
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
            ("xscale", x_scale),
            ("yscale", y_scale),
            ("layout", layout_val),
            ("name", RVal::scalar_str(vp_name)),
        ],
        &["viewport"],
    )))
}

/// Validates a viewport `xscale` or `yscale` range ensuring non-zero span.
///
/// # Arguments
/// * `arg_opt` - Optional 2-element numeric scale [`RVal`].
/// * `label` - `"xscale"` or `"yscale"` label for diagnostics.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// 2-element double [`RVal`].
///
/// # Errors
/// Returns [`RookError::GraphicsViewportInvalid`] (`E1502`) when non-finite or zero-span.
fn parse_nondegenerate_vp_scale(
    arg_opt: Option<&RVal>,
    label: &str,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let Some(v) = arg_opt.and_then(non_null_arg_ref) else {
        return Ok(RVal::dbl_vec(vec![RDouble::ZERO, RDouble::ONE]));
    };
    let r = parse_finite_range2(v, label, warns)?;
    if (r[1] - r[0]).abs() <= f64::EPSILON {
        return Err(RookError::GraphicsViewportInvalid {
            detail: format!("degenerate viewport '{label}' {r:?}"),
        });
    }
    Ok(RVal::dbl_vec(vec![
        RDouble::from_f64(r[0]),
        RDouble::from_f64(r[1]),
    ]))
}

/// Evaluates `grid::upViewport(n = 1)` remembering traversed child viewports on their parents.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible active `"viewport"` [`EvalOutput`].
///
/// # Errors
/// Propagates `E1501` or `E1502` when navigating above `"ROOT"`.
fn eval_up_viewport(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let n = parse_nav_steps(args, warns);
    let dev = vm.graphics_mgr.active_device_mut("upViewport")?;
    let depth = dev.grid_nav_idx;
    if n > depth {
        return Err(RookError::GraphicsViewportInvalid {
            detail: "cannot navigate above 'ROOT' in upViewport()".to_owned(),
        });
    }
    let steps = if n == 0 { depth } else { n };
    ascend_and_remember_children(dev, steps);
    let cur = current_grid_entry(dev);
    Ok(EvalOutput::invis(grid_entry_to_rval(&cur)))
}

/// Evaluates `grid::downViewport(name)` and `seekViewport(name)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `is_seek` - `true` for `seekViewport` (ascends to `"ROOT"` first), `false` for `downViewport`.
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
///
/// # Returns
/// Invisible integer depth traversed.
///
/// # Errors
/// Propagates `E1501` or `E1502` when `name` is not found.
fn eval_down_or_seek_viewport(
    vm: &mut Vm,
    is_seek: bool,
    args: &[(Option<String>, RVal)],
) -> RookResult<EvalOutput> {
    let target_name = opt_str(Vm::arg_by_tag_or_pos(args, "name", 0), "");
    let dev = vm.graphics_mgr.active_device_mut("downViewport")?;
    if is_seek {
        let depth = dev.grid_nav_idx;
        ascend_and_remember_children(dev, depth);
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

/// Ascends `steps` levels in `dev.grid_stack`, archiving popped subtrees into `remembered_children`.
///
/// # Arguments
/// * `dev` - Mutable [`GraphicsDeviceState`].
/// * `steps` - Number of parent steps to ascend.
fn ascend_and_remember_children(dev: &mut GraphicsDeviceState, steps: usize) {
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
}
