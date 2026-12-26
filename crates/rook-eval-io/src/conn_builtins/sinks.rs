// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Output and diagnostic stream diversions (`sink`, `sink.number`, and `capture.output`).

use super::constructors::eval_text_connection_value;
use rook_core::RInteger;
use rook_eval_core::coerce::to_chr_vec;
use rook_eval_core::core_types::{
    OutputSinkEntry, ScopedConn, make_connection_rval, opt_bool_arg, opt_str_arg,
};
use rook_eval_core::value::{EvalFlow, EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_io::{ConnOpenMode, ConnectionBackend, ConnectionSubclass, ConnectionTable};

/// Evaluates `sink(file = NULL, append = FALSE, type = c("output", "message"), split = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `invisible(NULL)`.
///
/// # Errors
/// Propagates empty sink-stack pop, message-split rejection, or connection open errors.
pub fn eval_sink_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let file_arg = Vm::arg_by_tag_or_pos(args, "file", 0);
    let append = opt_bool_arg(vm, args, "append", 1, false)?;
    let kind = opt_str_arg(args, "type", 2, "output")?;
    let split = opt_bool_arg(vm, args, "split", 3, false)?;

    let is_pop = matches!(file_arg, None | Some(RVal::Null | RVal::MissingArg));
    if is_pop {
        if kind == "message" {
            vm.message_sink = None;
        } else {
            let Some(popped) = vm.output_sinks.pop() else {
                return Err(rt_err("no sink to remove").into());
            };
            vm.sync_text_connection_var(popped.conn);
            if popped.close_on_pop {
                let _ = vm.connections.close(popped.conn, &mut vm.io_host);
            }
        }
        return Ok(EvalOutput::invis(RVal::Null));
    }

    let target = file_arg.unwrap_or(&RVal::Null);
    let mode_str = if append { "a" } else { "w" };
    let scoped = vm.acquire_scoped_conn(target, mode_str)?;
    let _ = vm.connections.require_writable(scoped.id)?;
    if kind == "message" {
        if split {
            return Err(rt_err("cannot split the message connection").into());
        }
        vm.message_sink = Some(scoped.id);
    } else {
        vm.output_sinks.push(OutputSinkEntry {
            conn: scoped.id,
            split,
            close_on_pop: scoped.close_after,
        });
    }
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `sink.number(type = c("output", "message"))`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Active output diversion depth or message connection number (`2L` when undiverted).
///
/// # Errors
/// Propagates `type` character coercion errors.
pub fn eval_sink_number(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let kind = opt_str_arg(args, "type", 0, "output")?;
    let num = if kind == "message" {
        vm.message_sink.map_or(2, ConnectionTable::r_conn_number)
    } else {
        i32::try_from(vm.output_sinks.len()).unwrap_or(0)
    };
    Ok(EvalOutput::vis(RVal::scalar_int(
        RInteger::from_finite_i32(num).unwrap_or(RInteger::ZERO),
    )))
}

/// Parsed options and unevaluated body expressions for `capture.output(...)`.
struct CaptureOutputSpec<'a> {
    /// Unevaluated body expressions supplied in `...`.
    exprs: Vec<&'a RVal>,
    /// Target `file` argument (`RVal::Null` captures into an in-memory character vector).
    file_val: RVal,
    /// `append` flag for file targets.
    append: bool,
    /// Stream diversion target (`"output"` or `"message"`).
    kind: String,
    /// `split` tee flag for `"output"` diversions.
    split: bool,
}

/// Separates unevaluated `...` expressions from named `file`, `append`, `type`, and `split` options.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `raw_args` - Unevaluated `(optional_tag, RVal)` call arguments.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// Populated [`CaptureOutputSpec`].
///
/// # Errors
/// Propagates option evaluation or coercion errors.
fn parse_capture_output_args<'a>(
    vm: &mut Vm,
    raw_args: &'a [(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<CaptureOutputSpec<'a>> {
    let mut exprs: Vec<&'a RVal> = Vec::new();
    let mut file_val = RVal::Null;
    let mut append = false;
    let mut kind = "output".to_owned();
    let mut split = false;

    for (tag, raw_e) in raw_args {
        match tag.as_deref() {
            Some("file") => file_val = vm.eval_expr(raw_e, env_id)?.value,
            Some("append") => {
                let v = vm.eval_expr(raw_e, env_id)?.value;
                append = vm.eval_scalar_cond(&v)?;
            }
            Some("type") => {
                let v = vm.eval_expr(raw_e, env_id)?.value;
                kind = to_chr_vec(&v)?
                    .first()
                    .cloned()
                    .flatten()
                    .unwrap_or_else(|| "output".to_owned());
            }
            Some("split") => {
                let v = vm.eval_expr(raw_e, env_id)?.value;
                split = vm.eval_scalar_cond(&v)?;
            }
            _ => exprs.push(raw_e),
        }
    }
    Ok(CaptureOutputSpec {
        exprs,
        file_val,
        append,
        kind,
        split,
    })
}

/// Allocates an ephemeral in-memory writable `textConnection` for `capture.output(..., file = NULL)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
///
/// # Returns
/// Opened [`ScopedConn`] marked `close_after = true`.
fn alloc_capture_text_conn(vm: &mut Vm) -> ScopedConn {
    let mode = ConnOpenMode::WRITE_TEXT;
    let closed = vm.connections.alloc_closed(
        (
            ConnectionSubclass::TextConnection,
            "capture.output".to_owned(),
            mode,
        ),
        ConnectionBackend::TextBuffer {
            target_var: None,
            target_env: None,
            output_lines: Vec::new(),
            pending_tail: String::new(),
        },
        Vec::new(),
        "UTF-8".to_owned(),
    );
    let _ = vm.connections.open_typed(closed, mode, &mut vm.io_host);
    ScopedConn {
        id: closed.id(),
        close_after: true,
    }
}

/// Evaluates `capture.output(..., file = NULL, append = FALSE, type = c("output", "message"), split = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `raw_args` - Unevaluated `(optional_tag, RVal)` call arguments.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// Captured character vector of lines when `file = NULL`, else `invisible(NULL)`.
///
/// # Errors
/// Propagates any error signaled while evaluating `...` after deterministically restoring sink state.
pub fn eval_capture_output_special(
    vm: &mut Vm,
    raw_args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let spec = parse_capture_output_args(vm, raw_args, env_id)?;
    let return_lines = matches!(spec.file_val, RVal::Null);
    let scoped = if return_lines {
        alloc_capture_text_conn(vm)
    } else {
        vm.acquire_scoped_conn(&spec.file_val, if spec.append { "a" } else { "w" })?
    };

    let prev_msg = vm.message_sink;
    if spec.kind == "message" {
        vm.message_sink = Some(scoped.id);
    } else {
        vm.output_sinks.push(OutputSinkEntry {
            conn: scoped.id,
            split: spec.split,
            close_on_pop: false,
        });
    }

    let mut eval_err: Option<EvalFlow> = None;
    for ex in spec.exprs {
        match vm.eval_expr(ex, env_id) {
            Ok(out) => {
                if out.visible
                    && let Err(e) = vm.eval_print(out.value, env_id)
                {
                    eval_err = Some(e);
                    break;
                }
            }
            Err(e) => {
                eval_err = Some(e);
                break;
            }
        }
    }

    if spec.kind == "message" {
        vm.message_sink = prev_msg;
    } else {
        let _ = vm.output_sinks.pop();
    }

    if let Some(err_flow) = eval_err {
        vm.release_scoped_conn(scoped);
        return Err(err_flow);
    }

    if return_lines {
        let tc_rval = make_connection_rval(scoped.id, ConnectionSubclass::TextConnection);
        let lines_rval =
            eval_text_connection_value(vm, &[(None, tc_rval)]).map_or(RVal::Null, |o| o.value);
        vm.release_scoped_conn(scoped);
        Ok(EvalOutput::vis(lines_rval))
    } else {
        vm.release_scoped_conn(scoped);
        Ok(EvalOutput::invis(RVal::Null))
    }
}
