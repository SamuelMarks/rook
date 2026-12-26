// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Text streams, `CSV`/`TSV` tabular I/O, IEEE-754 binary codecs, and `source`/`parse` builtins.
//!
//! Implements `readLines`, `writeLines`, `readChar`, `writeChar`, `scan`, `count.fields`,
//! `read.table`/`read.csv*`/`read.delim*`, `write.table`/`write.csv*`, `readBin`/`writeBin`,
//! `source`, `sys.source`, `parse`, `str2lang`, `str2expression`, `dump`, and `dget`.

/// IEEE-754 / endian-swapping `readBin()` and `writeBin()` binary stream codecs.
///
pub mod binary_io;
/// `scan()`, `count.fields()`, `read.table`/`read.csv*`, and `write.table`/`write.csv*`.
///
pub mod tabular_scan;

pub use binary_io::{EndianMode, eval_read_bin, eval_write_bin, f64_to_f32_bits};
pub use tabular_scan::{
    eval_count_fields, eval_read_table_family, eval_scan_builtin, eval_write_table_family,
};

use rook_core::{BytePos, FileId, RInteger, Span};
use rook_error::RookResult;
use rook_eval_core::coerce::{to_chr_vec, to_int_vec, to_raw_vec};
use rook_eval_core::core_types::{make_connection_rval, opt_bool_arg, opt_str_arg};
use rook_eval_core::format::{deparse_val, format_symbol_ident};
use rook_eval_core::hooks_srcref::{
    compute_srcref_lloc, make_srcref_rval, parse_and_lower_r_with_srcref,
};
use rook_eval_core::lower_ast::parse_and_lower_r;
use rook_eval_core::value::{EvalOutput, FlowResult, ListBox, RAttrs, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_io::{ConnectionSubclass, ConnectionTable};
use std::rc::Rc;

/// Returns `true` when `name` is handled by [`eval_io_stream_builtin`].
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` if `name` is a text, tabular `CSV`/`TSV`, binary stream, or script evaluation builtin.
#[must_use]
pub fn is_io_stream_builtin(name: &str) -> bool {
    matches!(
        name,
        "readLines"
            | "writeLines"
            | "readChar"
            | "writeChar"
            | "scan"
            | "count.fields"
            | "read.table"
            | "read.csv"
            | "read.csv2"
            | "read.delim"
            | "read.delim2"
            | "write.table"
            | "write.csv"
            | "write.csv2"
            | "writeBin"
            | "readBin"
            | "source"
            | "sys.source"
            | "parse"
            | "str2lang"
            | "str2expression"
            | "dump"
            | "dget"
    )
}

/// Dispatches text, tabular `CSV`/`TSV`, binary stream, and script evaluation builtins.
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
/// Propagates stream, CSV (`E1303`), syntax, or coercion errors.
pub fn eval_io_stream_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    match name {
        "readLines" => eval_read_lines(vm, args, env_id),
        "writeLines" => eval_write_lines(vm, args),
        "readChar" => eval_read_char(vm, args),
        "writeChar" => eval_write_char(vm, args),
        "scan" => eval_scan_builtin(vm, args, env_id),
        "count.fields" => eval_count_fields(vm, args),
        "read.table" | "read.csv" | "read.csv2" | "read.delim" | "read.delim2" => {
            eval_read_table_family(vm, name, args)
        }
        "write.table" | "write.csv" | "write.csv2" => {
            eval_write_table_family(vm, name, args, env_id)
        }
        "writeBin" => eval_write_bin(vm, args, env_id),
        "readBin" => eval_read_bin(vm, args, env_id),
        "source" => eval_source_builtin(vm, args, env_id),
        "sys.source" => eval_sys_source_builtin(vm, args),
        "parse" => eval_parse_builtin(vm, args),
        "str2lang" => eval_str2lang(args),
        "str2expression" => eval_str2expression(args),
        "dump" => eval_dump_builtin(vm, args, env_id),
        _ => eval_dget_builtin(vm, args),
    }
}

/// Reads UTF-8 text from either an inline `text` argument or a `file` / connection argument.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `file_opt` - Optional `file` / `con` [`RVal`].
/// * `text_opt` - Optional `text` character vector [`RVal`].
///
/// # Returns
/// Complete UTF-8 text buffer.
///
/// # Errors
/// Propagates connection open or read errors.
pub fn read_all_text_from_file_or_text(
    vm: &mut Vm,
    file_opt: Option<&RVal>,
    text_opt: Option<&RVal>,
) -> FlowResult<String> {
    if let Some(tv) = text_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) {
        let lines: Vec<String> = to_chr_vec(tv)?
            .into_iter()
            .map(|o| o.unwrap_or_else(|| "NA".to_owned()))
            .collect();
        return Ok(lines.join("\n"));
    }
    let default_con = make_connection_rval(ConnectionTable::STDIN_ID, ConnectionSubclass::Terminal);
    let target = file_opt
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .unwrap_or(&default_con);
    let scoped = vm.acquire_scoped_conn(target, "r")?;
    let res = vm
        .connections
        .require_readable(scoped.id)
        .and_then(|rconn| vm.connections.read_bytes(rconn, None, &mut vm.io_host));
    vm.release_scoped_conn(scoped);
    Ok(String::from_utf8_lossy(&res?).into_owned())
}

/// Evaluates `readLines(con = stdin(), n = -1L, ok = TRUE, warn = TRUE, encoding = "unknown", skipNul = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// Character vector of lines [`FlowResult`].
///
/// # Errors
/// Propagates connection errors or `ok = FALSE` line-shortfall error.
pub fn eval_read_lines(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let default_con = make_connection_rval(ConnectionTable::STDIN_ID, ConnectionSubclass::Terminal);
    let con_arg = Vm::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&default_con);
    let mut warns = Vec::new();
    let n_i32 = Vm::arg_by_tag_or_pos(args, "n", 1)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
        .and_then(|v| to_int_vec(v, &mut warns).ok())
        .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
        .unwrap_or(-1);
    let ok_short = opt_bool_arg(vm, args, "ok", 2, true)?;
    let warn_incomplete = opt_bool_arg(vm, args, "warn", 3, true)?;
    let skip_nul = opt_bool_arg(vm, args, "skipNul", 5, false)?;
    let max_lines = usize::try_from(n_i32).ok();

    let scoped = vm.acquire_scoped_conn(con_arg, "r")?;
    let read_res = vm.connections.require_readable(scoped.id).and_then(|rc| {
        vm.connections
            .read_lines(rc, max_lines, skip_nul, &mut vm.io_host)
    });
    vm.release_scoped_conn(scoped);
    let (lines, incomplete) = read_res?;

    if let Some(req_n) = max_lines
        && !ok_short
        && lines.len() < req_n
    {
        return Err(rt_err("too few lines read in readLines").into());
    }
    if incomplete && warn_incomplete {
        vm.signal_warning("incomplete final line found by readLines", env_id)?;
    }
    Ok(EvalOutput::vis(RVal::chr_vec(
        lines.into_iter().map(Some).collect(),
    )))
}

/// Evaluates `writeLines(text, con = stdout(), sep = "\n", useBytes = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `invisible(NULL)`.
///
/// # Errors
/// Propagates character coercion or connection write errors.
pub fn eval_write_lines(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let text_val = Vm::arg_by_tag_or_pos(args, "text", 0).unwrap_or(&RVal::Null);
    let sep = opt_str_arg(args, "sep", 2, "\n")?;
    let mut payload = String::new();
    for opt in to_chr_vec(text_val)? {
        payload.push_str(opt.as_deref().unwrap_or("NA"));
        payload.push_str(&sep);
    }

    let con_opt = Vm::arg_by_tag_or_pos(args, "con", 1)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null));
    if con_opt
        .is_none_or(|v| vm.resolve_connection_rval(v).ok() == Some(ConnectionTable::stdout_id()))
    {
        vm.emit_stdout_str(&payload);
        return Ok(EvalOutput::invis(RVal::Null));
    }

    let scoped = vm.acquire_scoped_conn(con_opt.unwrap_or(&RVal::Null), "w")?;
    let write_res = vm.connections.require_writable(scoped.id).and_then(|wc| {
        vm.connections
            .write_bytes(wc, payload.as_bytes(), &mut vm.io_host)
    });
    vm.release_scoped_conn(scoped);
    write_res?;
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `readChar(con, nchars, useBytes = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Character vector [`FlowResult`].
///
/// # Errors
/// Propagates invalid `nchars` or connection read errors.
pub fn eval_read_char(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let con_arg = Vm::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
    let nchars_val = Vm::arg_by_tag_or_pos(args, "nchars", 1).unwrap_or(&RVal::Null);
    let use_bytes = opt_bool_arg(vm, args, "useBytes", 2, false)?;
    let mut warns = Vec::new();
    let counts = to_int_vec(nchars_val, &mut warns)?;

    if con_arg.typeof_str() == "raw" {
        let raw = to_raw_vec(con_arg, &mut warns).unwrap_or_default();
        return Ok(EvalOutput::vis(slice_chars_from_bytes(
            &raw, &counts, use_bytes,
        )));
    }

    let scoped = vm.acquire_scoped_conn(con_arg, "rb")?;
    let read_res = (|| -> RookResult<RVal> {
        let rc = vm.connections.require_readable(scoped.id)?;
        if use_bytes {
            let mut out = Vec::with_capacity(counts.len());
            for c in &counts {
                let Some(n) = c.to_finite_i32().and_then(|v| usize::try_from(v).ok()) else {
                    out.push(None);
                    continue;
                };
                let chunk = vm.connections.read_bytes(rc, Some(n), &mut vm.io_host)?;
                if chunk.is_empty() && n > 0 {
                    break;
                }
                out.push(Some(String::from_utf8_lossy(&chunk).into_owned()));
            }
            Ok(RVal::chr_vec(out))
        } else {
            let all_bytes = vm.connections.read_bytes(rc, None, &mut vm.io_host)?;
            Ok(slice_chars_from_bytes(&all_bytes, &counts, false))
        }
    })();
    vm.release_scoped_conn(scoped);
    Ok(EvalOutput::vis(read_res?))
}

/// Evaluates `writeChar(object, con, nchars = ..., eos = "", useBytes = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `raw` vector when `con` is a raw vector, else `invisible(NULL)`.
///
/// # Errors
/// Propagates coercion or connection write errors.
pub fn eval_write_char(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let obj = Vm::arg_by_tag_or_pos(args, "object", 0).unwrap_or(&RVal::Null);
    let con_arg = Vm::arg_by_tag_or_pos(args, "con", 1).unwrap_or(&RVal::Null);
    let nchars_opt = Vm::arg_by_tag_or_pos(args, "nchars", 2)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null));
    let has_null_eos = matches!(Vm::arg_by_tag_or_pos(args, "eos", 3), Some(RVal::Null));
    let eos_str = if has_null_eos {
        String::new()
    } else {
        opt_str_arg(args, "eos", 3, "")?
    };

    let strs = to_chr_vec(obj)?;
    let mut warns = Vec::new();
    let limits = nchars_opt
        .map(|nv| to_int_vec(nv, &mut warns))
        .transpose()?;

    let mut out_bytes = Vec::new();
    for (idx, s_opt) in strs.iter().enumerate() {
        let s = s_opt.as_deref().unwrap_or("NA");
        let piece: String = if let Some(ref lims) = limits
            && !lims.is_empty()
            && let Some(target_n) = lims
                .get(idx.checked_rem(lims.len()).unwrap_or(0))
                .and_then(|i| i.to_finite_i32())
                .and_then(|v| usize::try_from(v).ok())
        {
            let mut taken: String = s.chars().take(target_n).collect();
            for _ in taken.chars().count()..target_n {
                taken.push(' ');
            }
            taken
        } else {
            s.to_owned()
        };
        out_bytes.extend_from_slice(piece.as_bytes());
        out_bytes.extend_from_slice(eos_str.as_bytes());
        if !has_null_eos {
            out_bytes.push(0);
        }
    }

    if con_arg.typeof_str() == "raw" {
        return Ok(EvalOutput::vis(RVal::raw_vec(out_bytes)));
    }
    let scoped = vm.acquire_scoped_conn(con_arg, "wb")?;
    let res = vm
        .connections
        .require_writable(scoped.id)
        .and_then(|wc| vm.connections.write_bytes(wc, &out_bytes, &mut vm.io_host));
    vm.release_scoped_conn(scoped);
    res?;
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `source(file, local = FALSE, echo = FALSE, print.eval = echo, encoding = "UTF-8", chdir = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// `invisible(list(value = ..., visible = ...))`.
///
/// # Errors
/// Propagates file read, parse, or script evaluation errors after restoring `getwd()`.
pub fn eval_source_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let file_arg = Vm::arg_by_tag_or_pos(args, "file", 0)
        .ok_or_else(|| rt_err("argument \"file\" is missing, with no default"))?;
    let target_env = match Vm::arg_by_tag_or_pos(args, "local", 1) {
        None | Some(RVal::MissingArg) => Vm::GLOBAL_ENV,
        Some(RVal::Env(eid)) => *eid,
        Some(v) => {
            if vm.eval_scalar_cond(v)? {
                env_id
            } else {
                Vm::GLOBAL_ENV
            }
        }
    };
    let echo = opt_bool_arg(vm, args, "echo", 2, false)?;
    let print_eval = opt_bool_arg(vm, args, "print.eval", 3, echo)?;
    let chdir = opt_bool_arg(vm, args, "chdir", 6, false)?;
    let keep_src = opt_bool_arg(vm, args, "keep.source", 7, vm.keep_source_enabled())?;
    let display_name = (file_arg.typeof_str() == "character")
        .then(|| {
            to_chr_vec(file_arg)
                .ok()
                .and_then(|v| v.first().cloned().flatten())
        })
        .flatten()
        .unwrap_or_else(|| {
            if file_arg.typeof_str() == "character" {
                "<source>".to_owned()
            } else {
                "<connection>".to_owned()
            }
        });

    let src = read_all_text_from_file_or_text(vm, Some(file_arg), None)?;
    let prev_wd = maybe_push_source_chdir(vm, file_arg, chdir);
    let eval_res = (|| -> FlowResult {
        let fid = FileId::from_raw(1).unwrap_or(FileId::MIN);
        let stmts = if keep_src {
            parse_and_lower_r_with_srcref(vm, fid, &display_name, &src)?.0
        } else {
            parse_and_lower_r(fid, &src)?
        };
        let mut last = EvalOutput::invis(RVal::Null);
        for stmt in &stmts {
            if echo {
                vm.emit_stdout_str(&format!("> {}\n", deparse_val(stmt)));
            }
            let out = vm.eval_expr(stmt, target_env)?;
            if print_eval && out.visible {
                let _ = vm.eval_print(out.value.clone(), target_env)?;
            }
            last = out;
        }
        Ok(last)
    })();
    if let Some(old_dir) = prev_wd {
        let _ = vm.io_host.vfs.setwd(&old_dir);
    }
    let final_out = eval_res?;
    Ok(EvalOutput::invis(RVal::list_with_names(
        vec![final_out.value, RVal::scalar_bool(final_out.visible)],
        Some(vec![Some("value".to_owned()), Some("visible".to_owned())]),
    )))
}

/// Evaluates `sys.source(file, envir = baseenv(), chdir = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `invisible(NULL)`.
///
/// # Errors
/// Propagates file read, parse, or evaluation errors.
pub fn eval_sys_source_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let file_arg = Vm::arg_by_tag_or_pos(args, "file", 0)
        .ok_or_else(|| rt_err("argument \"file\" is missing, with no default"))?;
    let target_env = match Vm::arg_by_tag_or_pos(args, "envir", 1) {
        None | Some(RVal::MissingArg) => Vm::BASE_ENV,
        Some(RVal::Env(eid)) => *eid,
        Some(_) => return Err(rt_err("'envir' must be an environment in sys.source").into()),
    };
    let chdir = opt_bool_arg(vm, args, "chdir", 2, false)?;
    let src = read_all_text_from_file_or_text(vm, Some(file_arg), None)?;
    let prev_wd = maybe_push_source_chdir(vm, file_arg, chdir);
    let res = (|| -> FlowResult<()> {
        let fid = FileId::from_raw(1).unwrap_or(FileId::MIN);
        for stmt in &parse_and_lower_r(fid, &src)? {
            let _ = vm.eval_expr(stmt, target_env)?;
        }
        Ok(())
    })();
    if let Some(old_dir) = prev_wd {
        let _ = vm.io_host.vfs.setwd(&old_dir);
    }
    res?;
    Ok(EvalOutput::invis(RVal::Null))
}

/// Temporarily switches `getwd()` to `dirname(file_arg)` when `chdir` is `true`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `file_arg` - File path or connection [`RVal`].
/// * `chdir` - Whether `chdir = TRUE`.
///
/// # Returns
/// `Some(previous_wd)` if changed, `None` otherwise.
fn maybe_push_source_chdir(vm: &mut Vm, file_arg: &RVal, chdir: bool) -> Option<String> {
    if !chdir || file_arg.typeof_str() != "character" {
        return None;
    }
    let chrs = to_chr_vec(file_arg).unwrap_or_default();
    let path = chrs
        .first()
        .and_then(Option::as_deref)
        .filter(|s| !s.is_empty())?;
    let resolved = vm.io_host.vfs.resolve_path(path);
    let idx = resolved.rfind('/').unwrap_or(0);
    let parent = if idx == 0 {
        "/"
    } else {
        resolved.get(..idx).unwrap_or("/")
    };
    vm.io_host.vfs.setwd(parent).ok()
}

/// Evaluates `parse(file = "", n = NULL, text = NULL, keep.source = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `expression(...)` vector [`FlowResult`].
///
/// # Errors
/// Propagates file read or syntax errors.
pub fn eval_parse_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let file_opt = Vm::arg_by_tag_or_pos(args, "file", 0);
    let n_opt = vm.opt_usize_arg(Vm::arg_by_tag_or_pos(args, "n", 1), Vm::GLOBAL_ENV)?;
    let text_opt = Vm::arg_by_tag_or_pos(args, "text", 2);
    let keep_src = opt_bool_arg(vm, args, "keep.source", 4, vm.keep_source_enabled())?;
    let srcfile_override = Vm::arg_by_tag_or_pos(args, "srcfile", 5).cloned();
    let display_name = file_opt
        .filter(|v| v.typeof_str() == "character")
        .and_then(|v| to_chr_vec(v).ok())
        .and_then(|v| v.first().cloned().flatten())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "<text>".to_owned());
    let src = read_all_text_from_file_or_text(vm, file_opt, text_opt)?;
    let fid = FileId::from_raw(1).unwrap_or(FileId::MIN);
    if keep_src {
        let (mut stmts, auto_sf, mut top_srcrefs) =
            parse_and_lower_r_with_srcref(vm, fid, &display_name, &src)?;
        if let Some(limit) = n_opt {
            stmts.truncate(limit);
            top_srcrefs.truncate(limit);
        }
        let effective_sf = srcfile_override
            .filter(|v| matches!(v, RVal::Env(_)))
            .unwrap_or(auto_sf);
        let end_pos = BytePos::new(u32::try_from(src.len()).unwrap_or(0));
        let zero_span = Span::point(fid, BytePos::ZERO);
        let whole_span = Span::try_new(fid, BytePos::ZERO, end_pos).unwrap_or(zero_span);
        let whole_sr =
            make_srcref_rval(effective_sf.clone(), compute_srcref_lloc(&src, whole_span));
        let mut attrs = RAttrs::default();
        attrs.custom.insert(
            "srcref".to_owned(),
            RVal::list_with_names(top_srcrefs, None),
        );
        attrs.custom.insert("srcfile".to_owned(), effective_sf);
        attrs.custom.insert("wholeSrcref".to_owned(), whole_sr);
        return Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
            elems: stmts,
            is_pairlist: false,
            is_expr_vec: true,
            attrs,
        }))));
    }
    let mut stmts = parse_and_lower_r(fid, &src)?;
    if let Some(limit) = n_opt {
        stmts.truncate(limit);
    }
    Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
        elems: stmts,
        is_pairlist: false,
        is_expr_vec: true,
        attrs: RAttrs::default(),
    }))))
}

/// Evaluates `str2lang(s)` parsing a single R language expression from `character(1)`.
///
/// # Arguments
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Parsed language or atomic [`FlowResult`].
///
/// # Errors
/// Returns error if `s` does not have length `1` or parses to `0` or `> 1` expressions.
pub fn eval_str2lang(args: &[(Option<String>, RVal)]) -> FlowResult {
    let s_val = Vm::arg_by_tag_or_pos(args, "s", 0).unwrap_or(&RVal::Null);
    if s_val.typeof_str() != "character" || s_val.r_len_u64() != 1 {
        return Err(rt_err("argument 's' must be a character string of length 1").into());
    }
    let chrs = to_chr_vec(s_val).unwrap_or_default();
    let src = chrs
        .first()
        .and_then(Option::as_deref)
        .ok_or_else(|| rt_err("NA in str2lang"))?;
    let fid = FileId::from_raw(1).unwrap_or(FileId::MIN);
    let mut stmts = parse_and_lower_r(fid, src)?;
    if stmts.len() != 1 {
        return Err(
            rt_err("str2lang() requires an input containing exactly one expression").into(),
        );
    }
    Ok(EvalOutput::vis(stmts.remove(0)))
}

/// Evaluates `str2expression(text)` parsing a `character` vector into an `expression` vector.
///
/// # Arguments
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `expression(...)` vector [`FlowResult`].
///
/// # Errors
/// Propagates non-character or syntax errors.
pub fn eval_str2expression(args: &[(Option<String>, RVal)]) -> FlowResult {
    let t_val = Vm::arg_by_tag_or_pos(args, "text", 0).unwrap_or(&RVal::Null);
    if t_val.typeof_str() != "character" {
        return Err(rt_err("argument 'text' must be a character vector").into());
    }
    let joined = to_chr_vec(t_val)
        .unwrap_or_default()
        .into_iter()
        .map(Option::unwrap_or_default)
        .collect::<Vec<_>>()
        .join("\n");
    let fid = FileId::from_raw(1).unwrap_or(FileId::MIN);
    let stmts = parse_and_lower_r(fid, &joined)?;
    Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
        elems: stmts,
        is_pairlist: false,
        is_expr_vec: true,
        attrs: RAttrs::default(),
    }))))
}

/// Evaluates `dump(list, file = "dumpdata.R", append = FALSE, control = "all", envir = parent.frame())`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// `invisible(character)` of dumped binding names.
///
/// # Errors
/// Propagates coercion or file write errors.
pub fn eval_dump_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let list_val = Vm::arg_by_tag_or_pos(args, "list", 0).unwrap_or(&RVal::Null);
    let names: Vec<String> = to_chr_vec(list_val)?.into_iter().flatten().collect();
    let file_arg = Vm::arg_by_tag_or_pos(args, "file", 1);
    let append = opt_bool_arg(vm, args, "append", 2, false)?;
    let src_env = match Vm::arg_by_tag_or_pos(args, "envir", 4) {
        Some(RVal::Env(eid)) => *eid,
        _ => env_id,
    };

    let mut script = String::new();
    let mut dumped = Vec::new();
    for nm in &names {
        if let Ok(val) = vm.lookup_var(src_env, nm, false) {
            script.push_str(
                &format!("{}\n <-\n{}\n", format_symbol_ident(nm), deparse_val(&val))
                    .replace("\n <-\n", " <-\n"),
            );
            dumped.push(Some(nm.clone()));
        }
    }

    let default_file = RVal::scalar_str("dumpdata.R");
    let target = file_arg
        .filter(|v| !matches!(v, RVal::MissingArg))
        .unwrap_or(&default_file);
    let is_empty_path = target.typeof_str() == "character"
        && to_chr_vec(target)
            .unwrap_or_default()
            .first()
            .and_then(Option::as_deref)
            .unwrap_or("")
            .is_empty();
    if is_empty_path {
        vm.emit_stdout_str(&script);
    } else {
        let scoped = vm.acquire_scoped_conn(target, if append { "a" } else { "w" })?;
        let res = vm.connections.require_writable(scoped.id).and_then(|wc| {
            vm.connections
                .write_bytes(wc, script.as_bytes(), &mut vm.io_host)
        });
        vm.release_scoped_conn(scoped);
        res?;
    }
    Ok(EvalOutput::invis(RVal::chr_vec(dumped)))
}

/// Evaluates `dget(file, keep.source = FALSE)` parsing and evaluating a deparsed R object.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Reconstructed [`FlowResult`].
///
/// # Errors
/// Propagates file read, parse, or evaluation errors.
pub fn eval_dget_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let file_arg = Vm::arg_by_tag_or_pos(args, "file", 0)
        .ok_or_else(|| rt_err("argument \"file\" is missing, with no default"))?;
    let src = read_all_text_from_file_or_text(vm, Some(file_arg), None)?;
    let fid = FileId::from_raw(1).unwrap_or(FileId::MIN);
    let stmts = parse_and_lower_r(fid, &src)?;
    let scratch_env = vm.alloc_env(Some(Vm::BASE_ENV));
    let mut last = RVal::Null;
    for s in &stmts {
        last = vm.eval_expr(s, scratch_env)?.value;
    }
    Ok(EvalOutput::vis(last))
}

/// Slices sequential character or byte chunks of lengths `counts` out of `bytes` (`readChar`).
///
/// # Arguments
/// * `bytes` - Raw byte buffer.
/// * `counts` - Requested chunk lengths.
/// * `use_bytes` - `true` for byte offsets, `false` for Unicode scalar offsets.
///
/// # Returns
/// Character vector [`RVal`].
fn slice_chars_from_bytes(bytes: &[u8], counts: &[RInteger], use_bytes: bool) -> RVal {
    let mut cur: usize = 0;
    let mut out = Vec::with_capacity(counts.len());
    if use_bytes {
        for c in counts {
            let Some(n) = c.to_finite_i32().and_then(|v| usize::try_from(v).ok()) else {
                out.push(None);
                continue;
            };
            if cur >= bytes.len() && n > 0 {
                break;
            }
            let end = cur.saturating_add(n).min(bytes.len());
            let slice = bytes.get(cur..end).unwrap_or(&[]);
            let nul_trim = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
            let trimmed = slice.get(..nul_trim).unwrap_or(&[]);
            out.push(Some(String::from_utf8_lossy(trimmed).into_owned()));
            cur = end;
        }
    } else {
        let chars: Vec<char> = String::from_utf8_lossy(bytes).chars().collect();
        for c in counts {
            let Some(n) = c.to_finite_i32().and_then(|v| usize::try_from(v).ok()) else {
                out.push(None);
                continue;
            };
            if cur >= chars.len() && n > 0 {
                break;
            }
            let end = cur.saturating_add(n).min(chars.len());
            let mut s: String = chars.get(cur..end).unwrap_or(&[]).iter().collect();
            if let Some(nul) = s.find('\0') {
                s.truncate(nul);
            }
            out.push(Some(s));
            cur = end;
        }
    }
    RVal::chr_vec(out)
}
