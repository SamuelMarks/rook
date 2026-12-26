// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.6 connection constructors, stream lifecycle operations, and `sink` diversions.
//!
//! Bridges generational [`rook_core::ConnectionId`] handles and [`rook_rt_io::ConnectionTable`]
//! into R `"connection"` S3 objects across standard streams, files, memory streams, compressed
//! archives, and TCP sockets.

/// Connection constructors (`file`, `gzfile`, `unz`, `url`, `pipe`, `textConnection`, `socket*`).
///
pub mod constructors;
/// Output and message stream diversions (`sink`, `sink.number`, `capture.output`).
///
pub mod sinks;
/// Stream lifecycle, seek/pushback, and connection table inspection (`open`, `close`, `seek`).
///
pub mod stream_ops;

pub use constructors::{
    eval_pipe_conn_ctor, eval_raw_connection_ctor, eval_server_socket_ctor, eval_socket_accept,
    eval_socket_connection_ctor, eval_socket_select, eval_text_connection_ctor, eval_unz_conn_ctor,
    eval_url_conn_ctor, eval_vfs_file_conn_ctor,
};
pub use rook_eval_core::core_types::{
    CONN_GEN_ATTR, OutputSinkEntry, ScopedConn, make_connection_rval, opt_bool_arg, opt_str_arg,
};
pub use sinks::{eval_capture_output_special, eval_sink_builtin, eval_sink_number};
pub use stream_ops::{
    eval_close_all_connections, eval_close_conn, eval_flush_conn, eval_get_connection,
    eval_is_incomplete_conn, eval_is_open_conn, eval_is_seekable_conn, eval_open_conn,
    eval_print_connection, eval_push_back, eval_push_back_length, eval_seek_conn,
    eval_show_connections, eval_summary_connection, eval_truncate_conn, u64_to_f64_lossy,
};

use rook_eval_core::coerce::{to_chr_vec, to_raw_vec};
use rook_eval_core::value::{EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_io::{
    CompressionKind, ConnectionBackend, ConnectionSubclass, ConnectionTable, auto_decompress,
    compress_bytes, decompress_bytes,
};

/// Returns `true` when `name` is handled by [`eval_conn_builtin`].
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` if `name` is a connection, `sink`, or in-memory compression builtin.
#[must_use]
pub fn is_conn_builtin(name: &str) -> bool {
    constructors::is_conn_ctor_name(name)
        || stream_ops::is_conn_stream_op_name(name)
        || matches!(
            name,
            "stdin"
                | "stdout"
                | "stderr"
                | "textConnectionValue"
                | "rawConnectionValue"
                | "gzcon"
                | "memCompress"
                | "memDecompress"
                | "sink"
                | "sink.number"
                | "capture.output"
        )
}

/// Dispatches R 4.6 connection constructors, stream operations, `sink`, and compression builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `name` - Builtin function name.
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// Builtin [`FlowResult`].
///
/// # Errors
/// Propagates `E1301`/`E1302`/`E0908` connection, codec, or host I/O errors.
pub fn eval_conn_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    if constructors::is_conn_ctor_name(name) {
        return constructors::eval_conn_constructor(vm, name, args, env_id);
    }
    match name {
        "stdin" | "stdout" | "stderr" => eval_std_stream_ctor(name),
        "textConnectionValue" => eval_text_connection_value(vm, args),
        "rawConnectionValue" => eval_raw_connection_value(vm, args),
        "gzcon" => eval_gzcon_ctor(vm, args),
        "memCompress" => eval_mem_compress(args),
        "memDecompress" => eval_mem_decompress(vm, args),
        "sink" => eval_sink_builtin(vm, args),
        "sink.number" => eval_sink_number(vm, args),
        "capture.output" => eval_capture_output_special(vm, args, env_id),
        _ => stream_ops::eval_conn_stream_op(vm, name, args),
    }
}

/// Evaluates `stdin()`, `stdout()`, or `stderr()` returning a terminal `"connection"` handle.
///
/// # Arguments
/// * `name` - Standard stream builtin name (`"stdin"`, `"stdout"`, or `"stderr"`).
///
/// # Returns
/// Terminal `"connection"` [`FlowResult`].
///
/// # Errors
/// Returns runtime error on unrecognized standard stream name.
pub fn eval_std_stream_ctor(name: &str) -> FlowResult {
    let cid = match name {
        "stdin" => ConnectionTable::STDIN_ID,
        "stdout" => ConnectionTable::stdout_id(),
        "stderr" => ConnectionTable::stderr_id(),
        other => return Err(rt_err(format!("unknown standard stream '{other}'")).into()),
    };
    Ok(EvalOutput::vis(make_connection_rval(
        cid,
        ConnectionSubclass::Terminal,
    )))
}

/// Evaluates `textConnectionValue(con)` returning accumulated lines from an output `textConnection`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Character vector [`FlowResult`].
///
/// # Errors
/// Returns `E1301` or runtime error if `con` is not an output `textConnection`.
pub fn eval_text_connection_value(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let con = Vm::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
    let (_, rec) = vm.resolve_connection_rec(con)?;
    let ConnectionBackend::TextBuffer {
        output_lines,
        pending_tail,
        ..
    } = &rec.backend
    else {
        return Err(rt_err("'con' is not a textConnection").into());
    };
    if !rec.mode.writable() {
        return Err(rt_err("'con' is not an output textConnection").into());
    }
    let mut out: Vec<Option<String>> = output_lines.iter().cloned().map(Some).collect();
    if !pending_tail.is_empty() {
        out.push(Some(pending_tail.clone()));
    }
    Ok(EvalOutput::vis(RVal::chr_vec(out)))
}

/// Evaluates `rawConnectionValue(con)` returning the raw byte vector inside a `rawConnection`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Raw vector [`FlowResult`].
///
/// # Errors
/// Returns `E1301` or runtime error if `con` is not a `rawConnection`.
pub fn eval_raw_connection_value(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let con = Vm::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
    let (_, rec) = vm.resolve_connection_rec(con)?;
    if rec.subclass != ConnectionSubclass::RawConnection {
        return Err(rt_err("'con' is not a rawConnection").into());
    }
    Ok(EvalOutput::vis(RVal::raw_vec(rec.buffer.clone())))
}

/// Wraps an existing connection in a `gzcon(con)` decompression/compression stream.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `"gzcon"` connection [`FlowResult`].
///
/// # Errors
/// Propagates underlying connection or gzip stream errors.
pub fn eval_gzcon_ctor(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let con_val = Vm::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
    let text = opt_bool_arg(vm, args, "text", 3, false)?;
    let (inner_id, mut inner_mode, inner_open, inner_desc) = {
        let (cid, rec) = vm.resolve_connection_rec(con_val)?;
        (cid, rec.mode, rec.state.is_open(), rec.description.clone())
    };
    inner_mode.binary = !text;
    let closed = vm.connections.alloc_closed(
        (
            ConnectionSubclass::GzCon,
            format!("gzcon({inner_desc})"),
            inner_mode,
        ),
        ConnectionBackend::GzWrapped { inner: inner_id },
        Vec::new(),
        "UTF-8".to_owned(),
    );
    if inner_open {
        vm.connections
            .open_typed(closed, inner_mode, &mut vm.io_host)?;
    }
    Ok(EvalOutput::vis(make_connection_rval(
        closed.id(),
        ConnectionSubclass::GzCon,
    )))
}

/// Evaluates `memCompress(from, type = c("gzip", "bzip2", "xz", "none"))`.
///
/// # Arguments
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Compressed `raw` vector [`FlowResult`].
///
/// # Errors
/// Propagates unknown compression type or raw coercion errors.
pub fn eval_mem_compress(args: &[(Option<String>, RVal)]) -> FlowResult {
    let from_val = Vm::arg_by_tag_or_pos(args, "from", 0).unwrap_or(&RVal::Null);
    let kind = CompressionKind::from_r_type(&opt_str_arg(args, "type", 1, "gzip")?, true)?;
    let src_bytes = if from_val.typeof_str() == "character" {
        to_chr_vec(from_val)
            .unwrap_or_default()
            .into_iter()
            .map(Option::unwrap_or_default)
            .collect::<Vec<_>>()
            .join("\n")
            .into_bytes()
    } else {
        let mut warns = Vec::new();
        to_raw_vec(from_val, &mut warns)?
    };
    Ok(EvalOutput::vis(RVal::raw_vec(compress_bytes(
        kind, &src_bytes,
    ))))
}

/// Evaluates `memDecompress(from, type = c("unknown", "gzip", "bzip2", "xz", "none"), asChar = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Decompressed `raw` vector (or `character(1)` when `asChar = TRUE`).
///
/// # Errors
/// Propagates corrupt compressed stream or unknown type errors.
pub fn eval_mem_decompress(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let from_val = Vm::arg_by_tag_or_pos(args, "from", 0).unwrap_or(&RVal::Null);
    let kind_str = opt_str_arg(args, "type", 1, "unknown")?;
    let as_char = opt_bool_arg(vm, args, "asChar", 2, false)?;
    let mut warns = Vec::new();
    let raw = to_raw_vec(from_val, &mut warns)?;
    let decoded = if kind_str == "unknown" {
        auto_decompress(&raw)?
    } else {
        decompress_bytes(CompressionKind::from_r_type(&kind_str, true)?, &raw)?
    };
    if as_char {
        Ok(EvalOutput::vis(RVal::scalar_str(
            String::from_utf8_lossy(&decoded).into_owned(),
        )))
    } else {
        Ok(EvalOutput::vis(RVal::raw_vec(decoded)))
    }
}
