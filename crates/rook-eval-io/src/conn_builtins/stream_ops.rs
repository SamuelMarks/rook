// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Connection lifecycle, seek/pushback, and summary/table inspection builtins.

pub use super::{eval_mem_compress, eval_mem_decompress};

use rook_core::{RDouble, RInteger, TypedConn};
use rook_eval_core::coerce::{to_chr_vec, to_dbl_vec, to_int_vec};
use rook_eval_core::core_types::{make_connection_rval, opt_bool_arg, opt_str_arg};
use rook_eval_core::value::{AtomicStorage, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_io::{
    ConnOpenMode, ConnectionBackend, ConnectionSubclass, ConnectionSummary, SeekOrigin,
};
use std::rc::Rc;

/// Returns `true` when `name` is a stream lifecycle or inspection builtin.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` when `name` is handled by [`eval_conn_stream_op`].
#[must_use]
pub(super) fn is_conn_stream_op_name(name: &str) -> bool {
    matches!(
        name,
        "open"
            | "open.connection"
            | "close"
            | "close.connection"
            | "isOpen"
            | "isIncomplete"
            | "isSeekable"
            | "flush"
            | "flush.connection"
            | "seek"
            | "seek.connection"
            | "truncate"
            | "truncate.connection"
            | "pushBack"
            | "pushBackLength"
            | "summary.connection"
            | "print.connection"
            | "showConnections"
            | "getConnection"
            | "closeAllConnections"
    )
}

/// Dispatches connection lifecycle, inspection, and seek/pushback builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `name` - Builtin function name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Builtin [`FlowResult`].
///
/// # Errors
/// Propagates `E1301`/`E1302` or coercion errors.
pub(super) fn eval_conn_stream_op(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
) -> FlowResult {
    match name {
        "open" | "open.connection" => eval_open_conn(vm, args),
        "close" | "close.connection" => eval_close_conn(vm, args),
        "isOpen" => eval_is_open_conn(vm, args),
        "isIncomplete" => eval_is_incomplete_conn(vm, args),
        "isSeekable" => eval_is_seekable_conn(vm, args),
        "flush" | "flush.connection" => eval_flush_conn(vm, args),
        "seek" | "seek.connection" => eval_seek_conn(vm, args),
        "truncate" | "truncate.connection" => eval_truncate_conn(vm, args),
        "pushBack" => eval_push_back(vm, args),
        "pushBackLength" => eval_push_back_length(vm, args),
        "summary.connection" => eval_summary_connection(vm, args),
        "print.connection" => eval_print_connection(vm, args),
        "showConnections" => eval_show_connections(vm, args),
        "getConnection" => eval_get_connection(vm, args),
        _ => eval_close_all_connections(vm),
    }
}

/// Evaluates `open(con, open = "r", blocking = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `invisible(NULL)`.
///
/// # Errors
/// Propagates `E1301`, `E1302`, or host open errors.
pub fn eval_open_conn(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let con = Vm::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
    let (cid, default_mode_str) = {
        let (id, rec) = vm.resolve_connection_rec(con)?;
        (id, rec.mode.canonical_str())
    };
    let mode = ConnOpenMode::parse(&opt_str_arg(args, "open", 1, default_mode_str)?)?;
    vm.connections
        .open_typed(TypedConn::new_closed(cid), mode, &mut vm.io_host)?;
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `close(con)` flushing output, syncing `textConnection` bindings, and retiring `con`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `invisible(NULL)`.
///
/// # Errors
/// Propagates `E1301` or `E1302`.
pub fn eval_close_conn(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let con = Vm::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
    let cid = {
        let (id, rec) = vm.resolve_connection_rec_mut(con)?;
        if let ConnectionBackend::TextBuffer {
            output_lines,
            pending_tail,
            ..
        } = &mut rec.backend
            && !pending_tail.is_empty()
        {
            output_lines.push(core::mem::take(pending_tail));
        }
        id
    };
    vm.sync_text_connection_var(cid);
    let _ = vm.connections.close(cid, &mut vm.io_host)?;
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `isOpen(con, rw = "")`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Logical scalar [`FlowResult`].
///
/// # Errors
/// Returns `E1301` if `con` is closed/unregistered, or runtime error on unknown `rw`.
pub fn eval_is_open_conn(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let con = Vm::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
    let rw = opt_str_arg(args, "rw", 1, "")?;
    let (_, rec) = vm.resolve_connection_rec(con)?;
    if !rec.state.is_open() {
        return Ok(EvalOutput::vis(RVal::scalar_bool(false)));
    }
    let ans = match rw.as_str() {
        "" => true,
        "r" | "read" => rec.mode.readable(),
        "w" | "write" => rec.mode.writable(),
        other => return Err(rt_err(format!("unknown 'rw' value '{other}' in isOpen")).into()),
    };
    Ok(EvalOutput::vis(RVal::scalar_bool(ans)))
}

/// Evaluates `isIncomplete(con)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Logical scalar [`FlowResult`].
///
/// # Errors
/// Propagates `E1301` on invalid connection handle.
pub fn eval_is_incomplete_conn(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let con = Vm::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
    let (_, rec) = vm.resolve_connection_rec(con)?;
    Ok(EvalOutput::vis(RVal::scalar_bool(rec.is_incomplete)))
}

/// Evaluates `isSeekable(con)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Logical scalar [`FlowResult`].
///
/// # Errors
/// Propagates `E1301` on invalid connection handle.
pub fn eval_is_seekable_conn(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let con = Vm::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
    let (_, rec) = vm.resolve_connection_rec(con)?;
    let seekable = matches!(
        rec.subclass,
        ConnectionSubclass::File | ConnectionSubclass::RawConnection
    );
    Ok(EvalOutput::vis(RVal::scalar_bool(seekable)))
}

/// Evaluates `flush(con)` / `flush.connection(con)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `invisible(NULL)`.
///
/// # Errors
/// Propagates `E1301` or flush I/O errors.
pub fn eval_flush_conn(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let con = Vm::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
    let cid = vm.resolve_connection_rval(con)?;
    if cid.slot().get() > 3 {
        vm.connections.flush(cid, &mut vm.io_host)?;
        vm.sync_text_connection_var(cid);
    }
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `seek(con, where = NA, origin = "start", rw = "")`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Previous byte offset `double(1)` [`FlowResult`].
///
/// # Errors
/// Propagates `E1301` or `E1302` on non-seekable connections.
pub fn eval_seek_conn(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let con = Vm::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
    let cid = vm.resolve_connection_rval(con)?;
    let where_opt: Option<i64> = if let Some(wv) = Vm::arg_by_tag_or_pos(args, "where", 1) {
        let mut warns = Vec::new();
        let dbls = to_dbl_vec(wv, &mut warns)?;
        dbls.first()
            .copied()
            .filter(|d| !d.is_na_or_nan())
            .map(|d| f64_to_i64_trunc(d.to_f64()))
    } else {
        None
    };
    let origin = SeekOrigin::from_r_str(&opt_str_arg(args, "origin", 2, "start")?)?;
    let prev = vm.connections.seek(cid, where_opt, origin)?;
    Ok(EvalOutput::vis(RVal::scalar_dbl(RDouble::from_f64(
        u64_to_f64_lossy(prev),
    ))))
}

/// Evaluates `truncate(con)` / `truncate.connection(con)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `invisible(NULL)`.
///
/// # Errors
/// Propagates `E1301` or `E1302` on non-truncatable connections.
pub fn eval_truncate_conn(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let con = Vm::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
    let cid = vm.resolve_connection_rval(con)?;
    vm.connections.truncate(cid)?;
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `pushBack(data, connection, newLine = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `invisible(NULL)`.
///
/// # Errors
/// Propagates `E1301`/`E1302` or character coercion errors.
pub fn eval_push_back(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let data = Vm::arg_by_tag_or_pos(args, "data", 0).unwrap_or(&RVal::Null);
    let con = Vm::arg_by_tag_or_pos(args, "connection", 1).unwrap_or(&RVal::Null);
    let _ = opt_bool_arg(vm, args, "newLine", 2, true)?;
    let cid = vm.resolve_connection_rval(con)?;
    let _ = vm.connections.require_readable(cid)?;
    let lines: Vec<String> = to_chr_vec(data)?
        .into_iter()
        .map(|o| o.unwrap_or_else(|| "NA".to_owned()))
        .collect();
    let _ = vm.connections.get_allocated_mut(cid).map(|rec| {
        for line in lines.into_iter().rev() {
            rec.pushback_lines.push(line);
        }
    });
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `pushBackLength(connection)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Integer count of unread pushed-back lines.
///
/// # Errors
/// Propagates `E1301` on invalid connection handle.
pub fn eval_push_back_length(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let con = Vm::arg_by_tag_or_pos(args, "connection", 0).unwrap_or(&RVal::Null);
    let (_, rec) = vm.resolve_connection_rec(con)?;
    let len = i32::try_from(rec.pushback_lines.len()).unwrap_or(0);
    Ok(EvalOutput::vis(RVal::scalar_int(
        RInteger::from_finite_i32(len).unwrap_or(RInteger::ZERO),
    )))
}

/// Evaluates `summary.connection(object)` returning a named 7-element `list`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Named `list` [`FlowResult`].
///
/// # Errors
/// Propagates `E1301` on invalid or closed connection.
pub fn eval_summary_connection(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let obj = Vm::arg_by_tag_or_pos(args, "object", 0).unwrap_or(&RVal::Null);
    let sum = vm
        .resolve_connection_rval(obj)
        .and_then(|cid| vm.connections.summarize(cid))?;
    Ok(EvalOutput::vis(summary_to_rval(&sum)))
}

/// Evaluates `print.connection(x)` emitting a formatted connection summary table to stdout.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Invisible `x`.
///
/// # Errors
/// Propagates `E1301` if `x` is invalid.
pub fn eval_print_connection(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .cloned()
        .unwrap_or(RVal::Null);
    let sum = vm
        .resolve_connection_rval(&x)
        .and_then(|cid| vm.connections.summarize(cid))?;
    let line = format!(
        "A connection with\ndescription \"{}\"\nclass       \"{}\"\nmode        \"{}\"\ntext        \"{}\"\nopened      \"{}\"\ncan read    \"{}\"\ncan write   \"{}\"\n",
        sum.description,
        sum.class_name,
        sum.mode,
        sum.text_or_binary,
        sum.opened,
        sum.can_read,
        sum.can_write
    );
    vm.emit_stdout_str(&line);
    Ok(EvalOutput::invis(x))
}

/// Evaluates `showConnections(all = FALSE)` returning an `N x 7` character matrix.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `N x 7` character matrix [`FlowResult`].
///
/// # Errors
/// Propagates logical coercion errors.
pub fn eval_show_connections(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let all = opt_bool_arg(vm, args, "all", 0, false)?;
    let rows = vm.connections.list_summaries(all);
    let nrows = rows.len();
    let col_headers = [
        "description",
        "class",
        "mode",
        "text",
        "isopen",
        "can read",
        "can write",
    ];
    let mut flat: Vec<Option<String>> = Vec::with_capacity(nrows.saturating_mul(7));
    for col_idx in 0..7 {
        for r in &rows {
            let cell = match col_idx {
                0 => r.description.clone(),
                1 => r.class_name.to_owned(),
                2 => r.mode.to_owned(),
                3 => r.text_or_binary.to_owned(),
                4 => r.opened.to_owned(),
                5 => r.can_read.to_owned(),
                _ => r.can_write.to_owned(),
            };
            flat.push(Some(cell));
        }
    }
    let row_names: Vec<Option<String>> =
        rows.iter().map(|r| Some(r.r_number.to_string())).collect();
    let col_names: Vec<Option<String>> = col_headers
        .into_iter()
        .map(|s| Some(s.to_owned()))
        .collect();
    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(flat),
        RAttrs {
            dim: Some(vec![nrows, 7]),
            dimnames: Some(vec![Some(row_names), Some(col_names)]),
            ..RAttrs::default()
        },
    )))))
}

/// Evaluates `getConnection(what)` resolving an integer connection number to its `"connection"` S3 handle.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `"connection"` [`FlowResult`].
///
/// # Errors
/// Propagates `E1301` or invalid integer coercion errors.
pub fn eval_get_connection(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let what = Vm::arg_by_tag_or_pos(args, "what", 0).unwrap_or(&RVal::Null);
    let mut warns = Vec::new();
    let r_num = to_int_vec(what, &mut warns)?
        .first()
        .and_then(|i| i.to_finite_i32())
        .ok_or_else(|| rt_err("invalid 'what' argument in getConnection"))?;
    let cid = vm.connections.resolve_r_number(r_num)?;
    let sub = vm
        .connections
        .get_allocated(cid)
        .map_or(ConnectionSubclass::File, |r| r.subclass);
    Ok(EvalOutput::vis(make_connection_rval(cid, sub)))
}

/// Evaluates `closeAllConnections()` clearing diversions and closing all user connections.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
///
/// # Returns
/// `invisible(NULL)`.
///
/// # Errors
/// Infallible once active diversions are cleared.
pub fn eval_close_all_connections(vm: &mut Vm) -> FlowResult {
    vm.output_sinks.clear();
    vm.message_sink = None;
    let _ = vm.connections.close_all_user_connections(&mut vm.io_host);
    Ok(EvalOutput::invis(RVal::Null))
}

/// Converts a [`ConnectionSummary`] into a named 7-element R `list`.
///
/// # Arguments
/// * `sum` - [`ConnectionSummary`] record.
///
/// # Returns
/// Named `list` [`RVal`].
fn summary_to_rval(sum: &ConnectionSummary) -> RVal {
    let names = [
        "description",
        "class",
        "mode",
        "text",
        "opened",
        "can read",
        "can write",
    ];
    RVal::list_with_names(
        vec![
            RVal::scalar_str(sum.description.clone()),
            RVal::scalar_str(sum.class_name),
            RVal::scalar_str(sum.mode),
            RVal::scalar_str(sum.text_or_binary),
            RVal::scalar_str(sum.opened),
            RVal::scalar_str(sum.can_read),
            RVal::scalar_str(sum.can_write),
        ],
        Some(names.into_iter().map(|s| Some(s.to_owned())).collect()),
    )
}

/// Truncates an IEEE-754 `f64` toward zero into a saturating `i64` without `as` casts.
///
/// # Arguments
/// * `val` - Input IEEE-754 double.
///
/// # Returns
/// Truncated `i64` (saturated to `i64::MIN..=i64::MAX` on overflow).
fn f64_to_i64_trunc(val: f64) -> i64 {
    let bits = val.to_bits();
    let sign = (bits >> 63) != 0;
    let exp = i32::try_from((bits >> 52) & 0x7FF)
        .unwrap_or(0)
        .saturating_sub(1023);
    if exp < 0 {
        return 0;
    }
    if exp >= 63 {
        return if sign { i64::MIN } else { i64::MAX };
    }
    let mant = (bits & 0x000F_FFFF_FFFF_FFFF) | 0x0010_0000_0000_0000;
    let mag = if exp >= 52 {
        mant << u32::try_from(exp.saturating_sub(52)).unwrap_or(0)
    } else {
        mant >> u32::try_from(52_i32.saturating_sub(exp)).unwrap_or(0)
    };
    let signed = i64::try_from(mag).unwrap_or(i64::MAX);
    if sign {
        signed.saturating_neg()
    } else {
        signed
    }
}

/// Converts a `u64` byte offset into its nearest-even IEEE-754 `f64` without `as` casts.
///
/// # Arguments
/// * `val` - Non-negative 64-bit integer offset.
///
/// # Returns
/// Nearest-even IEEE-754 `f64`.
#[must_use]
pub fn u64_to_f64_lossy(val: u64) -> f64 {
    let hi = u32::try_from(val >> 32).unwrap_or(0);
    let lo = u32::try_from(val & 0xFFFF_FFFF).unwrap_or(0);
    f64::from(hi).mul_add(4_294_967_296.0, f64::from(lo))
}
