// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Graphics device lifecycle (`pdf`, `svg`, `png`, `wasmCanvasDevice`, `dev.*`, `recordPlot`, `replayPlot`).

use super::{as_r_int_vec, non_null_arg_ref, opt_bool, opt_f64, opt_str};
use rook_core::{RDouble, RInteger};
use rook_error::{RookError, RookResult};
use rook_eval_core::value::{AtomicStorage, EvalOutput, ListBox, RAttrs, RVal, VecBox, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_graphics::{
    CM_PER_INCH, ClosedDeviceOutput, ColorRgba8, DeviceBackendSpec, GraphicsDeviceId, MM_PER_INCH,
    PT_PER_INCH, PdfColorModel, encode_scene_canvas_binary, render_pages_pdf, render_scene_png,
    render_scene_svg,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Returns `true` when `name` is a device-management builtin owned by this submodule.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` if `name` is a device opener, `dev.*`, `graphics.off`, `recordPlot`, or `replayPlot`.
#[inline]
pub(super) fn is_device_builtin(name: &str) -> bool {
    matches!(
        name,
        "svg"
            | "pdf"
            | "png"
            | "wasmCanvasDevice"
            | "dev.cur"
            | "dev.list"
            | "dev.next"
            | "dev.prev"
            | "dev.set"
            | "dev.off"
            | "graphics.off"
            | "dev.size"
            | "dev.control"
            | "recordPlot"
            | "replayPlot"
    )
}

/// Drains all binary `RKCV\x01` frames produced by `wasmCanvasDevice()` (including any live open page).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
///
/// # Returns
/// Latest encoded `RKCV\x01` binary scene frame (`empty` when no canvas frames exist).
pub fn take_wasm_canvas_stream(vm: &mut Vm) -> Vec<u8> {
    let active = vm.graphics_mgr.active_id;
    for (&id, dev) in &vm.graphics_mgr.devices {
        if Some(id) == active
            && matches!(dev.backend, DeviceBackendSpec::WasmCanvas)
            && let Some(ref page) = dev.current_page
        {
            vm.graphics_mgr
                .wasm_canvas_packets
                .push(encode_scene_canvas_binary(page));
        }
    }
    if vm.graphics_mgr.wasm_canvas_packets.is_empty() {
        return Vec::new();
    }
    let packets = core::mem::take(&mut vm.graphics_mgr.wasm_canvas_packets);
    packets.into_iter().last().unwrap_or_default()
}

/// Dispatches device openers, `dev.*` queries/mutations, and `recordPlot`/`replayPlot`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Device builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Builtin [`EvalOutput`].
///
/// # Errors
/// Propagates `E1501`, `E1502`, I/O write, or invalid argument errors.
pub(super) fn eval_device_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    match name {
        "svg" => open_svg_device(vm, args, warns),
        "pdf" => open_pdf_device(vm, args, warns),
        "png" => open_png_device(vm, args, warns),
        "wasmCanvasDevice" => open_wasm_canvas_device(vm, args, warns),
        "dev.cur" => {
            let (id, nm) = vm.graphics_mgr.dev_cur();
            Ok(EvalOutput::vis(format_dev_id_rval(id, nm)))
        }
        "dev.list" => Ok(eval_dev_list(vm)),
        "dev.next" | "dev.prev" => Ok(eval_dev_step(vm, name == "dev.next", args, warns)),
        "dev.set" => Ok(eval_dev_set(vm, args, warns)),
        "dev.off" => eval_dev_off(vm, args, warns),
        "graphics.off" => vm
            .graphics_mgr
            .graphics_off()
            .into_iter()
            .try_for_each(|closed| flush_closed_device(vm, closed))
            .map(|()| EvalOutput::invis(RVal::Null)),
        "dev.size" => eval_dev_size(vm, args),
        "dev.control" => eval_dev_control(vm, args),
        "recordPlot" => eval_record_plot(vm),
        _ => eval_replay_plot(vm, args, warns),
    }
}

/// Formats a `(GraphicsDeviceId, &str)` pair as R's named 1-element integer vector (`c(pdf = 2L)`).
///
/// # Arguments
/// * `id` - Graphics device identifier.
/// * `dev_name` - Backend device label.
///
/// # Returns
/// Named 1-element integer [`RVal`].
fn format_dev_id_rval(id: GraphicsDeviceId, dev_name: &str) -> RVal {
    let ri =
        RInteger::from_finite_i32(i32::try_from(id.raw()).unwrap_or(1)).unwrap_or(RInteger::ONE);
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(vec![ri]),
        RAttrs {
            names: Some(vec![Some(dev_name.to_owned())]),
            ..RAttrs::default()
        },
    )))
}

/// Evaluates `grDevices::dev.list()`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
///
/// # Returns
/// Named integer vector of open device IDs or `NULL` when none are open.
fn eval_dev_list(vm: &Vm) -> EvalOutput {
    let list = vm.graphics_mgr.dev_list();
    if list.is_empty() {
        return EvalOutput::vis(RVal::Null);
    }
    let ints: Vec<RInteger> = list
        .iter()
        .map(|(id, _)| RInteger::from_raw_abi(i32::try_from(id.raw()).unwrap_or(2)))
        .collect();
    let names: Vec<Option<String>> = list
        .into_iter()
        .map(|(_, nm)| Some(nm.to_owned()))
        .collect();
    EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(ints),
        RAttrs {
            names: Some(names),
            ..RAttrs::default()
        },
    ))))
}

/// Evaluates `grDevices::dev.next(which)` and `dev.prev(which)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `is_next` - `true` for `dev.next`, `false` for `dev.prev`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Named 1-element integer [`EvalOutput`].
fn eval_dev_step(
    vm: &Vm,
    is_next: bool,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> EvalOutput {
    let which_opt = parse_optional_which_u32(args, warns);
    let (id, nm) = if is_next {
        vm.graphics_mgr.dev_next(which_opt)
    } else {
        vm.graphics_mgr.dev_prev(which_opt)
    };
    EvalOutput::vis(format_dev_id_rval(id, nm))
}

/// Evaluates `grDevices::dev.set(which)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Named 1-element integer [`EvalOutput`] of the newly active device.
fn eval_dev_set(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> EvalOutput {
    let which_u32 = match Vm::arg_by_tag_or_pos(args, "which", 0).and_then(non_null_arg_ref) {
        Some(wv) => as_r_int_vec(wv, warns)
            .first()
            .copied()
            .and_then(RInteger::to_finite_i32)
            .and_then(|i| u32::try_from(i).ok())
            .unwrap_or(0),
        None => vm.graphics_mgr.dev_next(None).0.raw(),
    };
    let (id, nm) = vm.graphics_mgr.dev_set(which_u32);
    EvalOutput::vis(format_dev_id_rval(id, nm))
}

/// Evaluates `grDevices::dev.off(which)` and flushes rendered pages to VFS or `RKCV` stream.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Named 1-element integer [`EvalOutput`] of the next active device.
///
/// # Errors
/// Propagates `E1501` or VFS write errors.
fn eval_dev_off(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let which_opt = parse_optional_which_u32(args, warns);
    let (closed, (next_id, next_nm)) = vm.graphics_mgr.dev_off(which_opt)?;
    flush_closed_device(vm, closed)?;
    Ok(EvalOutput::vis(format_dev_id_rval(next_id, next_nm)))
}

/// Extracts an optional `which` positive device ID (`u32`) from `args`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// `Option<u32>` device handle.
fn parse_optional_which_u32(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> Option<u32> {
    Vm::arg_by_tag_or_pos(args, "which", 0)
        .and_then(non_null_arg_ref)
        .and_then(|wv| {
            as_r_int_vec(wv, warns)
                .first()
                .copied()
                .and_then(RInteger::to_finite_i32)
                .and_then(|i| u32::try_from(i).ok())
        })
}

/// Evaluates `grDevices::dev.size(units = c("in", "cm", "px"))`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// 2-element double vector `c(width, height)`.
///
/// # Errors
/// Returns [`RookError::Runtime`] on unrecognized `units`.
fn eval_dev_size(vm: &Vm, args: &[(Option<String>, RVal)]) -> RookResult<EvalOutput> {
    let units = opt_str(Vm::arg_by_tag_or_pos(args, "units", 0), "in");
    let (w_pt, h_pt) = vm.graphics_mgr.dev_size_pt();
    let res_dpi = vm
        .graphics_mgr
        .active_id
        .and_then(|id| vm.graphics_mgr.devices.get(&id))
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
        other => Err(rt_err(format!("invalid 'units' ('{other}') in dev.size()"))),
    }
}

/// Evaluates `grDevices::dev.control(displaylist = c("enable", "inhibit"))`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Invisible `NULL`.
///
/// # Errors
/// Propagates `E1501` or invalid `displaylist` mode errors.
fn eval_dev_control(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> RookResult<EvalOutput> {
    let dl = opt_str(Vm::arg_by_tag_or_pos(args, "displaylist", 0), "enable");
    let enable = match dl.trim().to_ascii_lowercase().as_str() {
        "enable" => true,
        "inhibit" => false,
        other => return Err(rt_err(format!("invalid 'displaylist' argument '{other}'"))),
    };
    vm.graphics_mgr.dev_control(enable)?;
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `grDevices::recordPlot()`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
///
/// # Returns
/// S3 `"recordedplot"` snapshot object.
///
/// # Errors
/// Propagates `E1501` when no device is active.
fn eval_record_plot(vm: &mut Vm) -> RookResult<EvalOutput> {
    let snap = vm.graphics_mgr.record_plot()?;
    let slot_idx = vm.recorded_plots.len();
    vm.recorded_plots.push(snap);
    let ri =
        RInteger::from_finite_i32(i32::try_from(slot_idx).unwrap_or(0)).unwrap_or(RInteger::ZERO);
    let mut custom = BTreeMap::new();
    custom.insert("recorded_plot_id".to_owned(), RVal::scalar_int(ri));
    Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
        elems: vec![RVal::scalar_int(ri)],
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            class: Some(vec!["recordedplot".to_owned()]),
            custom,
            ..RAttrs::default()
        },
    }))))
}

/// Evaluates `grDevices::replayPlot(x)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible `NULL`.
///
/// # Errors
/// Propagates invalid `"recordedplot"` or `E1501` errors.
fn eval_replay_plot(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let snap = x
        .attrs()
        .and_then(|a| a.custom.get("recorded_plot_id"))
        .and_then(|id_val| {
            as_r_int_vec(id_val, warns)
                .first()
                .copied()
                .and_then(RInteger::to_finite_i32)
                .and_then(|i| usize::try_from(i).ok())
        })
        .and_then(|idx| vm.recorded_plots.get(idx).cloned())
        .ok_or_else(|| rt_err("argument is not a valid \"recordedplot\""))?;
    vm.graphics_mgr.replay_plot(&snap)?;
    Ok(EvalOutput::invis(RVal::Null))
}

/// Writes finalized SVG / PDF / PNG files into `vm.io_host.vfs` or queues `RKCV` packets.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `closed` - Finalized [`ClosedDeviceOutput`] from `GraphicsDeviceManager`.
///
/// # Returns
/// `Ok(())` on write completion.
///
/// # Errors
/// Propagates virtual/OS filesystem write errors.
fn flush_closed_device(vm: &mut Vm, closed: ClosedDeviceOutput) -> RookResult<()> {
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
                        render_pages_pdf(core::slice::from_ref(page), &title, colormodel, compress),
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
                vm.graphics_mgr
                    .wasm_canvas_packets
                    .push(encode_scene_canvas_binary(page));
            }
        }
    }
    for (path_str, payload) in files_to_write {
        vm.io_host.vfs.write_file(&path_str, &payload, false)?;
    }
    Ok(())
}

/// Opens `grDevices::svg(filename = "Rplots.svg", width = 7, height = 7, pointsize = 12, bg = "white")`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible `NULL`.
///
/// # Errors
/// Propagates invalid dimension (`E1502`) or background color errors.
fn open_svg_device(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let filename = opt_str(Vm::arg_by_tag_or_pos(args, "filename", 0), "Rplots.svg");
    let w_in = opt_f64(Vm::arg_by_tag_or_pos(args, "width", 1), 7.0, warns);
    let h_in = opt_f64(Vm::arg_by_tag_or_pos(args, "height", 2), 7.0, warns);
    let ps = opt_f64(Vm::arg_by_tag_or_pos(args, "pointsize", 3), 12.0, warns);
    let bg_spec = opt_str(Vm::arg_by_tag_or_pos(args, "bg", 4), "white");
    let bg = ColorRgba8::parse_color_spec(&bg_spec, &vm.graphics_mgr.palette)?;
    let _ = vm.graphics_mgr.open_device(
        DeviceBackendSpec::Svg { filename },
        w_in * PT_PER_INCH,
        h_in * PT_PER_INCH,
        ps,
        bg,
    )?;
    Ok(EvalOutput::invis(RVal::Null))
}

/// Opens `grDevices::pdf(file = "Rplots.pdf", width = 7, height = 7, onefile = TRUE, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible `NULL`.
///
/// # Errors
/// Propagates invalid `paper`, `colormodel`, dimension (`E1502`), or color errors.
fn open_pdf_device(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let filename = opt_str(Vm::arg_by_tag_or_pos(args, "file", 0), "Rplots.pdf");
    let mut w_in = opt_f64(Vm::arg_by_tag_or_pos(args, "width", 1), 7.0, warns);
    let mut h_in = opt_f64(Vm::arg_by_tag_or_pos(args, "height", 2), 7.0, warns);
    let onefile = opt_bool(Vm::arg_by_tag_or_pos(args, "onefile", 3), true, "onefile");
    let title = opt_str(Vm::arg_by_tag_or_pos(args, "title", 5), "R Graphics Output");
    let paper = opt_str(Vm::arg_by_tag_or_pos(args, "paper", 6), "special");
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
    let bg_spec = opt_str(Vm::arg_by_tag_or_pos(args, "bg", 8), "transparent");
    let bg = ColorRgba8::parse_color_spec(&bg_spec, &vm.graphics_mgr.palette)?;
    let cm_str = opt_str(Vm::arg_by_tag_or_pos(args, "colormodel", 11), "srgb");
    let colormodel = PdfColorModel::from_name(&cm_str)?;
    let ps = opt_f64(Vm::arg_by_tag_or_pos(args, "pointsize", 10), 12.0, warns);
    let compress = opt_bool(
        Vm::arg_by_tag_or_pos(args, "compress", 13),
        true,
        "compress",
    );
    let _ = vm.graphics_mgr.open_device(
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
    Ok(EvalOutput::invis(RVal::Null))
}

/// Opens `grDevices::png(filename = "Rplot%03d.png", width = 480, height = 480, units = "px", ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible `NULL`.
///
/// # Errors
/// Propagates invalid `units`, pixel dimension (`E1502`), or background color errors.
fn open_png_device(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let filename = opt_str(Vm::arg_by_tag_or_pos(args, "filename", 0), "Rplot%03d.png");
    let w_raw = opt_f64(Vm::arg_by_tag_or_pos(args, "width", 1), 480.0, warns);
    let h_raw = opt_f64(Vm::arg_by_tag_or_pos(args, "height", 2), 480.0, warns);
    let units = opt_str(Vm::arg_by_tag_or_pos(args, "units", 3), "px");
    let ps = opt_f64(Vm::arg_by_tag_or_pos(args, "pointsize", 4), 12.0, warns);
    let bg_spec = opt_str(Vm::arg_by_tag_or_pos(args, "bg", 5), "white");
    let bg = ColorRgba8::parse_color_spec(&bg_spec, &vm.graphics_mgr.palette)?;
    let res_raw = opt_f64(Vm::arg_by_tag_or_pos(args, "res", 6), 72.0, warns);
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
        if !px_f.is_finite() || !(1.0..=32768.0).contains(&px_f) {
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
    let _ = vm.graphics_mgr.open_device(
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
    Ok(EvalOutput::invis(RVal::Null))
}

/// Opens `grDevices::wasmCanvasDevice(width = 7, height = 7, pointsize = 12, bg = "white")`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Coercion warning collector.
///
/// # Returns
/// Invisible `NULL`.
///
/// # Errors
/// Propagates invalid dimension (`E1502`) or background color errors.
fn open_wasm_canvas_device(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<EvalOutput> {
    let w_in = opt_f64(Vm::arg_by_tag_or_pos(args, "width", 0), 7.0, warns);
    let h_in = opt_f64(Vm::arg_by_tag_or_pos(args, "height", 1), 7.0, warns);
    let ps = opt_f64(Vm::arg_by_tag_or_pos(args, "pointsize", 2), 12.0, warns);
    let bg_spec = opt_str(Vm::arg_by_tag_or_pos(args, "bg", 3), "white");
    let bg = ColorRgba8::parse_color_spec(&bg_spec, &vm.graphics_mgr.palette)?;
    let _ = vm.graphics_mgr.open_device(
        DeviceBackendSpec::WasmCanvas,
        w_in * PT_PER_INCH,
        h_in * PT_PER_INCH,
        ps,
        bg,
    )?;
    Ok(EvalOutput::invis(RVal::Null))
}
