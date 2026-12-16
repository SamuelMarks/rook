// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Text, CSV/TSV, binary, and script I/O builtins (`rook-eval::io_builtins`).
//!
//! Implements `readLines`, `writeLines`, `readChar`, `writeChar`, `scan`, `count.fields`,
//! `read.table`/`read.csv*`/`read.delim*`, `write.table`/`write.csv*`, `readBin`/`writeBin`,
//! `source`, `sys.source`, `parse`, `str2lang`, `str2expression`, `dump`, and `dget`.

use crate::coerce::{to_chr_vec, to_cplx_vec, to_dbl_vec, to_int_vec, to_lgl_vec, to_raw_vec};
use crate::conn_builtins::{ScopedConn, make_connection_rval, opt_bool_arg, opt_str_arg};
use crate::dataframe::{
    RowCount, RowNamesStorage, as_data_frame_list, build_data_frame_rval, is_data_frame,
    make_single_r_name, make_unique_vec,
};
use crate::format::{deparse_val, format_symbol_ident};
use crate::lower_ast::parse_and_lower_r;
use crate::value::{AtomicStorage, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err};
use crate::vm::Vm;
use rook_core::{FileId, RComplex, RDouble, RInteger, RLogical};
use rook_rt::{
    ColClassSpec, ConnectionTable, CsvParseOptions, CsvWriteOptions, DelimSep, FieldEscapeMode,
    JaggedRowPolicy, ParsedField, ParsedTable, ParsedTableColumn, RDS_WIRE_NA_REAL_BITS,
    count_fields_in_text, format_delimited_cell, parse_delimited_table, scan_tokens_from_text,
    try_parse_r_double, try_parse_r_integer, try_parse_r_logical,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Sentinel IEEE-754 single-precision (`f32`) quiet `NaN` word used for 4-byte `NA_real_` in `writeBin`/`readBin`.
const F32_WIRE_NA_BITS: u32 = 0x7fc0_07a2;

/// Byte order selector for `readBin` and `writeBin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EndianMode {
    /// Little-endian byte order (`"little"`, host default on `x86_64`/`aarch64`/`wasm32`).
    Little,
    /// Big-endian network byte order (`"big"` or `"swap"` on little-endian hosts).
    Big,
}

impl EndianMode {
    /// Parses an R `endian = c("little", "big", "swap")` parameter.
    ///
    /// # Arguments
    /// * `s` - Endian label.
    ///
    /// # Returns
    /// Validated [`EndianMode`].
    ///
    /// # Errors
    /// Returns [`crate::value::EvalFlow::Error`] on unrecognized endian string.
    fn from_r_str(s: &str) -> FlowResult<Self> {
        match s.trim() {
            "little" => Ok(Self::Little),
            "big" | "swap" => Ok(Self::Big),
            other => Err(rt_err(format!("unknown 'endian' value '{other}'")).into()),
        }
    }
}

/// Returns `true` when `name` is handled by [`Vm::eval_io_stream_builtin`].
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` if `name` is a Phase 6.2 text, CSV/TSV, binary stream, or script evaluation builtin.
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

impl Vm {
    /// Dispatches Phase 6.2 text, tabular CSV/TSV, binary stream, and script evaluation builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Caller lexical environment ID.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates stream, CSV (`E1303`), syntax, or coercion errors.
    pub fn eval_io_stream_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        match name {
            "readLines" => self.eval_read_lines(args, env_id),
            "writeLines" => self.eval_write_lines(args),
            "readChar" => self.eval_read_char(args),
            "writeChar" => self.eval_write_char(args),
            "scan" => self.eval_scan_builtin(args, env_id),
            "count.fields" => self.eval_count_fields(args),
            "read.table" | "read.csv" | "read.csv2" | "read.delim" | "read.delim2" => {
                self.eval_read_table_family(name, args)
            }
            "write.table" | "write.csv" | "write.csv2" => {
                self.eval_write_table_family(name, args, env_id)
            }
            "writeBin" => self.eval_write_bin_v2(args, env_id),
            "readBin" => self.eval_read_bin(args, env_id),
            "source" => self.eval_source_builtin(args, env_id),
            "sys.source" => self.eval_sys_source_builtin(args),
            "parse" => self.eval_parse_builtin(args),
            "str2lang" => Self::eval_str2lang(args),
            "str2expression" => Self::eval_str2expression(args),
            "dump" => self.eval_dump_builtin(args, env_id),
            _ => self.eval_dget_builtin(args),
        }
    }

    /// Reads UTF-8 text from either an inline `text` argument or a `file`/connection argument.
    ///
    /// # Arguments
    /// * `file_opt` - Optional `file` / `con` [`RVal`].
    /// * `text_opt` - Optional `text` character vector [`RVal`].
    ///
    /// # Returns
    /// Complete UTF-8 text buffer.
    ///
    /// # Errors
    /// Propagates connection open or read errors.
    pub fn read_all_text_from_file_or_text(
        &mut self,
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
        let default_con = make_connection_rval(
            ConnectionTable::STDIN_ID,
            rook_rt::ConnectionSubclass::Terminal,
        );
        let target = file_opt
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .unwrap_or(&default_con);
        let scoped = self.acquire_scoped_conn(target, "r")?;
        let res = self
            .connections
            .require_readable(scoped.id)
            .and_then(|rconn| self.connections.read_bytes(rconn, None, &mut self.io_host));
        self.release_scoped_conn(scoped);
        let bytes = res?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Evaluates `readLines(con = stdin(), n = -1L, ok = TRUE, warn = TRUE, encoding = "unknown", skipNul = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    /// * `env_id` - Caller lexical environment ID.
    ///
    /// # Returns
    /// Character vector of lines [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates connection errors or `ok = FALSE` line-shortfall error.
    fn eval_read_lines(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let default_con = make_connection_rval(
            ConnectionTable::STDIN_ID,
            rook_rt::ConnectionSubclass::Terminal,
        );
        let con_arg = Self::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&default_con);
        let mut warns = Vec::new();
        let n_i32 = Self::arg_by_tag_or_pos(args, "n", 1)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
            .and_then(|v| to_int_vec(v, &mut warns).ok())
            .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
            .unwrap_or(-1);
        let ok_short = opt_bool_arg(self, args, "ok", 2, true)?;
        let warn_incomplete = opt_bool_arg(self, args, "warn", 3, true)?;
        let skip_nul = opt_bool_arg(self, args, "skipNul", 5, false)?;
        let max_lines = usize::try_from(n_i32).ok();

        let scoped = self.acquire_scoped_conn(con_arg, "r")?;
        let read_res = self.connections.require_readable(scoped.id).and_then(|rc| {
            self.connections
                .read_lines(rc, max_lines, skip_nul, &mut self.io_host)
        });
        self.release_scoped_conn(scoped);
        let (lines, incomplete) = read_res?;

        if let Some(req_n) = max_lines
            && !ok_short
            && lines.len() < req_n
        {
            return Err(rt_err("too few lines read in readLines").into());
        }
        if incomplete && warn_incomplete {
            self.signal_warning("incomplete final line found by readLines", env_id)?;
        }
        Ok(EvalOutput::vis(RVal::chr_vec(
            lines.into_iter().map(Some).collect(),
        )))
    }

    /// Evaluates `writeLines(text, con = stdout(), sep = "\n", useBytes = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `invisible(NULL)`.
    ///
    /// # Errors
    /// Propagates character coercion or connection write errors.
    fn eval_write_lines(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let text_val = Self::arg_by_tag_or_pos(args, "text", 0).unwrap_or(&RVal::Null);
        let sep = opt_str_arg(args, "sep", 2, "\n")?;
        let lines = to_chr_vec(text_val)?;
        let mut payload = String::new();
        for opt in lines {
            payload.push_str(opt.as_deref().unwrap_or("NA"));
            payload.push_str(&sep);
        }

        let con_opt = Self::arg_by_tag_or_pos(args, "con", 1)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null));
        let is_stdout = con_opt.is_none_or(|v| {
            self.resolve_connection_rval(v).ok() == Some(ConnectionTable::stdout_id())
        });
        if is_stdout {
            self.emit_stdout_str(&payload);
            return Ok(EvalOutput::invis(RVal::Null));
        }

        let con_val = con_opt.unwrap_or(&RVal::Null);
        let scoped = self.acquire_scoped_conn(con_val, "w")?;
        let write_res = self.connections.require_writable(scoped.id).and_then(|wc| {
            self.connections
                .write_bytes(wc, payload.as_bytes(), &mut self.io_host)
        });
        self.release_scoped_conn(scoped);
        write_res?;
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `readChar(con, nchars, useBytes = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Character vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid `nchars` or connection read errors.
    fn eval_read_char(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let con_arg = Self::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
        let nchars_val = Self::arg_by_tag_or_pos(args, "nchars", 1).unwrap_or(&RVal::Null);
        let use_bytes = opt_bool_arg(self, args, "useBytes", 2, false)?;
        let mut warns = Vec::new();
        let counts = to_int_vec(nchars_val, &mut warns)?;

        if con_arg.typeof_str() == "raw" {
            let raw = to_raw_vec(con_arg, &mut warns).unwrap_or_default();
            return Ok(EvalOutput::vis(slice_chars_from_bytes(
                &raw, &counts, use_bytes,
            )));
        }

        let scoped = self.acquire_scoped_conn(con_arg, "rb")?;
        let read_res = (|| -> rook_error::RookResult<RVal> {
            let rc = self.connections.require_readable(scoped.id)?;
            if use_bytes {
                let mut out = Vec::with_capacity(counts.len());
                for c in &counts {
                    let Some(n) = c.to_finite_i32().and_then(|v| usize::try_from(v).ok()) else {
                        out.push(None);
                        continue;
                    };
                    let chunk = self
                        .connections
                        .read_bytes(rc, Some(n), &mut self.io_host)?;
                    if chunk.is_empty() && n > 0 {
                        break;
                    }
                    out.push(Some(String::from_utf8_lossy(&chunk).into_owned()));
                }
                Ok(RVal::chr_vec(out))
            } else {
                let all_bytes = self.connections.read_bytes(rc, None, &mut self.io_host)?;
                Ok(slice_chars_from_bytes(&all_bytes, &counts, false))
            }
        })();
        self.release_scoped_conn(scoped);
        Ok(EvalOutput::vis(read_res?))
    }

    /// Evaluates `writeChar(object, con, nchars = ..., eos = "", useBytes = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `raw` vector when `con` is a raw vector, else `invisible(NULL)`.
    ///
    /// # Errors
    /// Propagates coercion or connection write errors.
    fn eval_write_char(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let obj = Self::arg_by_tag_or_pos(args, "object", 0).unwrap_or(&RVal::Null);
        let con_arg = Self::arg_by_tag_or_pos(args, "con", 1).unwrap_or(&RVal::Null);
        let nchars_opt = Self::arg_by_tag_or_pos(args, "nchars", 2)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null));
        let eos_opt = Self::arg_by_tag_or_pos(args, "eos", 3);
        let has_null_eos = matches!(eos_opt, Some(RVal::Null));
        let eos_str = if has_null_eos {
            String::new()
        } else {
            opt_str_arg(args, "eos", 3, "")?
        };
        let append_nul = !has_null_eos;

        let strs = to_chr_vec(obj)?;
        let mut warns = Vec::new();
        let limits = match nchars_opt {
            Some(nv) => Some(to_int_vec(nv, &mut warns)?),
            None => None,
        };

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
                let cur_chars = taken.chars().count();
                for _ in cur_chars..target_n {
                    taken.push(' ');
                }
                taken
            } else {
                s.to_owned()
            };
            out_bytes.extend_from_slice(piece.as_bytes());
            out_bytes.extend_from_slice(eos_str.as_bytes());
            if append_nul {
                out_bytes.push(0);
            }
        }

        if con_arg.typeof_str() == "raw" {
            return Ok(EvalOutput::vis(RVal::raw_vec(out_bytes)));
        }
        let scoped = self.acquire_scoped_conn(con_arg, "wb")?;
        let res = self.connections.require_writable(scoped.id).and_then(|wc| {
            self.connections
                .write_bytes(wc, &out_bytes, &mut self.io_host)
        });
        self.release_scoped_conn(scoped);
        res?;
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `count.fields(file, sep = "", quote = "\"'", skip = 0L, blank.lines.skip = TRUE, comment.char = "#")`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Integer vector of per-record field counts.
    ///
    /// # Errors
    /// Propagates file read or `E1303` quote errors.
    fn eval_count_fields(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let file_arg = Self::arg_by_tag_or_pos(args, "file", 0);
        let text_arg = Self::arg_by_tag_or_pos(args, "text", usize::MAX);
        let sep_str = opt_str_arg(args, "sep", 1, "")?;
        let quote_chars = opt_str_arg(args, "quote", 2, "\"'")?;
        let skip = self
            .opt_usize_arg(Self::arg_by_tag_or_pos(args, "skip", 3), Self::GLOBAL_ENV)?
            .unwrap_or(0);
        let blank_skip = opt_bool_arg(self, args, "blank.lines.skip", 4, true)?;
        let comment_str = opt_str_arg(args, "comment.char", 5, "#")?;

        let content = self.read_all_text_from_file_or_text(file_arg, text_arg)?;
        let opts = CsvParseOptions {
            sep: DelimSep::from_r_str(&sep_str)?,
            quote_chars,
            dec: '.',
            header: false,
            na_strings: vec!["NA".to_owned()],
            comment_char: comment_str.chars().next(),
            skip,
            nrows: None,
            jagged: JaggedRowPolicy::Fill,
            blank_lines_skip: blank_skip,
            strip_white: false,
            escapes: FieldEscapeMode::Literal,
        };
        let counts = count_fields_in_text(&content, &opts)?;
        let ints = counts
            .into_iter()
            .map(|c| RInteger::from_finite_i32(c).unwrap_or(RInteger::NA))
            .collect();
        Ok(EvalOutput::vis(RVal::int_vec(ints)))
    }

    /// Evaluates `scan(file = "", what = double(), nmax = -1L, n = -1L, sep = "", ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    /// * `env_id` - Caller environment ID.
    ///
    /// # Returns
    /// Atomic vector (or `list` when `what` is a `list`) of scanned values.
    ///
    /// # Errors
    /// Propagates file read, quote (`E1303`), or token conversion errors.
    #[allow(clippy::too_many_lines)]
    fn eval_scan_builtin(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let file_opt = Self::arg_by_tag_or_pos(args, "file", 0);
        let text_opt = Self::arg_by_tag_or_pos(args, "text", 20);
        let default_what = RVal::dbl_vec(Vec::new());
        let what = Self::arg_by_tag_or_pos(args, "what", 1).unwrap_or(&default_what);

        let mut warns = Vec::new();
        let nmax_i = Self::arg_by_tag_or_pos(args, "nmax", 2)
            .and_then(|v| to_int_vec(v, &mut warns).ok())
            .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
            .unwrap_or(-1);
        let n_i = Self::arg_by_tag_or_pos(args, "n", 3)
            .and_then(|v| to_int_vec(v, &mut warns).ok())
            .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
            .unwrap_or(-1);
        let limit_tok = usize::try_from(n_i)
            .ok()
            .or_else(|| usize::try_from(nmax_i).ok());

        let sep_str = opt_str_arg(args, "sep", 4, "")?;
        let def_quote = if sep_str == "\n" { "" } else { "'\"" };
        let quote_chars = opt_str_arg(args, "quote", 5, def_quote)?;
        let dec_str = opt_str_arg(args, "dec", 6, ".")?;
        let dec = dec_str.chars().next().unwrap_or('.');
        let skip = self
            .opt_usize_arg(Self::arg_by_tag_or_pos(args, "skip", 7), env_id)?
            .unwrap_or(0);
        let nlines_i = Self::arg_by_tag_or_pos(args, "nlines", 8)
            .and_then(|v| to_int_vec(v, &mut warns).ok())
            .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
            .unwrap_or(0);
        let nrows_opt = (nlines_i > 0).then(|| usize::try_from(nlines_i).unwrap_or(0));
        let na_strings = Self::arg_by_tag_or_pos(args, "na.strings", 9)
            .map(to_chr_vec)
            .transpose()?
            .map_or_else(
                || vec!["NA".to_owned()],
                |v| v.into_iter().flatten().collect(),
            );
        let flush = opt_bool_arg(self, args, "flush", 10, false)?;
        let fill = opt_bool_arg(self, args, "fill", 11, false)?;
        let strip_white = opt_bool_arg(self, args, "strip.white", 12, false)?;
        let blank_skip = opt_bool_arg(self, args, "blank.lines.skip", 14, true)?;
        let comment_str = opt_str_arg(args, "comment.char", 16, "")?;
        let allow_esc = opt_bool_arg(self, args, "allowEscapes", 17, false)?;

        let content = self.read_all_text_from_file_or_text(file_opt, text_opt)?;
        let opts = CsvParseOptions {
            sep: DelimSep::from_r_str(&sep_str)?,
            quote_chars,
            dec,
            header: false,
            na_strings: na_strings.clone(),
            comment_char: comment_str.chars().next(),
            skip,
            nrows: nrows_opt,
            jagged: JaggedRowPolicy::from_flags(fill, flush),
            blank_lines_skip: blank_skip,
            strip_white,
            escapes: if allow_esc {
                FieldEscapeMode::CStyle
            } else {
                FieldEscapeMode::Literal
            },
        };

        if let RVal::List(lb) = what {
            let width = lb.elems.len().max(1);
            let total_cap = limit_tok.map(|r| r.saturating_mul(width));
            let tokens = scan_tokens_from_text(&content, &opts, total_cap)?;
            let mut cols: Vec<Vec<ParsedField>> = vec![Vec::new(); width];
            for (idx, tok) in tokens.into_iter().enumerate() {
                let col_idx = idx.checked_rem(width).unwrap_or(0);
                let _ = cols.get_mut(col_idx).map(|bucket| bucket.push(tok));
            }
            let mut out_elems = Vec::with_capacity(lb.elems.len());
            for (c_idx, proto) in lb.elems.iter().enumerate() {
                let bucket = cols.get(c_idx).map_or(&[][..], Vec::as_slice);
                out_elems.push(convert_scanned_fields(
                    bucket,
                    proto.typeof_str(),
                    dec,
                    &na_strings,
                )?);
            }
            return Ok(EvalOutput::vis(RVal::list_with_names(
                out_elems,
                lb.attrs.names.clone(),
            )));
        }

        let tokens = scan_tokens_from_text(&content, &opts, limit_tok)?;
        let converted = convert_scanned_fields(&tokens, what.typeof_str(), dec, &na_strings)?;
        Ok(EvalOutput::vis(converted))
    }

    /// Evaluates `read.table`, `read.csv`, `read.csv2`, `read.delim`, and `read.delim2`.
    ///
    /// # Arguments
    /// * `name` - Variant name setting default `header`, `sep`, `dec`, `quote`, `fill`, and `comment.char`.
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `data.frame` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates file read, `E1303` CSV syntax, or `colClasses` errors.
    #[allow(clippy::too_many_lines)]
    fn eval_read_table_family(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
    ) -> FlowResult {
        let (def_hdr, def_sep, def_quote, def_dec, def_fill, def_comm) = match name {
            "read.csv" => (true, ",", "\"", ".", true, ""),
            "read.csv2" => (true, ";", "\"", ",", true, ""),
            "read.delim" => (true, "\t", "\"", ".", true, ""),
            "read.delim2" => (true, "\t", "\"", ",", true, ""),
            _ => (false, "", "\"'", ".", false, "#"),
        };

        let file_opt = Self::arg_by_tag_or_pos(args, "file", 0);
        let text_opt = Self::arg_by_tag_or_pos(args, "text", 23);
        let header = opt_bool_arg(self, args, "header", 1, def_hdr)?;
        let sep_str = opt_str_arg(args, "sep", 2, def_sep)?;
        let quote_chars = opt_str_arg(args, "quote", 3, def_quote)?;
        let dec_str = opt_str_arg(args, "dec", 4, def_dec)?;
        let dec = dec_str.chars().next().unwrap_or('.');
        let na_strings = Self::arg_by_tag_or_pos(args, "na.strings", 8)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
            .map(to_chr_vec)
            .transpose()?
            .map_or_else(
                || vec!["NA".to_owned()],
                |v| v.into_iter().flatten().collect(),
            );

        let mut col_classes = Vec::new();
        if let Some(cc_val) = Self::arg_by_tag_or_pos(args, "colClasses", 9)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
        {
            for opt in to_chr_vec(cc_val)? {
                col_classes.push(ColClassSpec::from_r_opt(opt.as_deref())?);
            }
        }

        let mut warns = Vec::new();
        let nrows_i = Self::arg_by_tag_or_pos(args, "nrows", 10)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
            .and_then(|v| to_int_vec(v, &mut warns).ok())
            .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
            .unwrap_or(-1);
        let nrows_opt = usize::try_from(nrows_i).ok();
        let skip = self
            .opt_usize_arg(Self::arg_by_tag_or_pos(args, "skip", 11), Self::GLOBAL_ENV)?
            .unwrap_or(0);
        let check_names = opt_bool_arg(self, args, "check.names", 12, true)?;
        let fill = opt_bool_arg(self, args, "fill", 13, def_fill)?;
        let strip_white = opt_bool_arg(self, args, "strip.white", 14, false)?;
        let blank_skip = opt_bool_arg(self, args, "blank.lines.skip", 15, true)?;
        let comment_str = opt_str_arg(args, "comment.char", 16, def_comm)?;
        let allow_esc = opt_bool_arg(self, args, "allowEscapes", 17, false)?;
        let flush = opt_bool_arg(self, args, "flush", 18, false)?;
        let strings_as_factors = opt_bool_arg(self, args, "stringsAsFactors", 19, false)?;

        let content = self.read_all_text_from_file_or_text(file_opt, text_opt)?;
        let opts = CsvParseOptions {
            sep: DelimSep::from_r_str(&sep_str)?,
            quote_chars,
            dec,
            header,
            na_strings,
            comment_char: comment_str.chars().next(),
            skip,
            nrows: nrows_opt,
            jagged: JaggedRowPolicy::from_flags(fill, flush),
            blank_lines_skip: blank_skip,
            strip_white,
            escapes: if allow_esc {
                FieldEscapeMode::CStyle
            } else {
                FieldEscapeMode::Literal
            },
        };

        let parsed = parse_delimited_table(&content, &opts, &col_classes, strings_as_factors)?;
        let df = build_df_from_parsed_table(parsed, args, check_names)?;
        Ok(EvalOutput::vis(df))
    }

    /// Evaluates `write.table`, `write.csv`, and `write.csv2`.
    ///
    /// # Arguments
    /// * `name` - Builtin variant (`write.table`, `write.csv`, `write.csv2`).
    /// * `args` - Evaluated call arguments.
    /// * `env_id` - Caller lexical environment ID.
    ///
    /// # Returns
    /// `invisible(NULL)`.
    ///
    /// # Errors
    /// Propagates coercion or output stream write errors.
    #[allow(clippy::too_many_lines)]
    fn eval_write_table_family(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let x_raw = Self::arg_by_tag_or_pos(args, "x", 0)
            .cloned()
            .unwrap_or(RVal::Null);
        let df_val = if is_data_frame(&x_raw) {
            x_raw
        } else {
            self.call_builtin("as.data.frame", vec![(None, x_raw)], env_id)?
                .value
        };
        let Some(lb) = as_data_frame_list(&df_val).cloned() else {
            return Err(rt_err("cannot coerce 'x' to a data.frame in write.table").into());
        };

        let (def_sep, def_dec, def_qmethod) = match name {
            "write.csv" => (",", ".", "double"),
            "write.csv2" => (";", ",", "double"),
            _ => (" ", ".", "escape"),
        };
        let append = opt_bool_arg(self, args, "append", 2, false)?;
        let quote = opt_bool_arg(self, args, "quote", 3, true)?;
        let sep = if name == "write.table" {
            opt_str_arg(args, "sep", 4, def_sep)?
        } else {
            def_sep.to_owned()
        };
        let eol = opt_str_arg(args, "eol", 5, "\n")?;
        let na_str = opt_str_arg(args, "na", 6, "NA")?;
        let dec_str = if name == "write.table" {
            opt_str_arg(args, "dec", 7, def_dec)?
        } else {
            def_dec.to_owned()
        };
        let dec = dec_str.chars().next().unwrap_or('.');
        let qmethod = if name == "write.table" {
            opt_str_arg(args, "qmethod", 10, def_qmethod)?
        } else {
            def_qmethod.to_owned()
        };

        let rn_storage = RowNamesStorage::from_list_box(&lb);
        let nrows = rn_storage.row_count().get();
        let write_row_names = match Self::arg_by_tag_or_pos(args, "row.names", 8) {
            None | Some(RVal::MissingArg) => true,
            Some(v) if v.typeof_str() == "logical" => self.eval_scalar_cond(v)?,
            Some(_) => true,
        };
        let explicit_row_labels: Option<Vec<String>> = if !write_row_names {
            None
        } else if let Some(rv) = Self::arg_by_tag_or_pos(args, "row.names", 8)
            && rv.typeof_str() == "character"
        {
            Some(
                to_chr_vec(rv)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|o| o.unwrap_or_else(|| "NA".to_owned()))
                    .collect(),
            )
        } else {
            Some(materialize_row_names_strings(&rn_storage))
        };

        let (write_col_names, blank_corner) = match Self::arg_by_tag_or_pos(args, "col.names", 9) {
            None | Some(RVal::MissingArg) => (true, name != "write.table" && write_row_names),
            Some(v) if v.typeof_str() == "logical" => {
                let lv = to_lgl_vec(v).unwrap_or_default();
                match lv.first().copied().unwrap_or(RLogical::True) {
                    RLogical::Na => (true, write_row_names),
                    RLogical::True => (true, name != "write.table" && write_row_names),
                    RLogical::False => (false, false),
                }
            }
            Some(_) => (true, false),
        };

        let wopts = CsvWriteOptions {
            sep,
            eol,
            na_str,
            dec,
            quote_strings: quote,
            qmethod_double: qmethod != "escape",
            blank_corner_header: blank_corner,
        };
        let rendered = render_df_delimited(
            &lb,
            nrows,
            explicit_row_labels.as_deref(),
            write_col_names,
            &wopts,
        )?;

        let file_arg = Self::arg_by_tag_or_pos(args, "file", 1);
        let to_stdout = match file_arg {
            None | Some(RVal::MissingArg) => true,
            Some(v) if v.typeof_str() == "character" => to_chr_vec(v)
                .unwrap_or_default()
                .first()
                .and_then(Option::as_deref)
                .unwrap_or("")
                .is_empty(),
            Some(v) => self.resolve_connection_rval(v).ok() == Some(ConnectionTable::stdout_id()),
        };
        if to_stdout {
            self.emit_stdout_str(&rendered);
            return Ok(EvalOutput::invis(RVal::Null));
        }

        let target = file_arg.unwrap_or(&RVal::Null);
        let scoped = self.acquire_scoped_conn(target, if append { "a" } else { "w" })?;
        let res = self.connections.require_writable(scoped.id).and_then(|wc| {
            self.connections
                .write_bytes(wc, rendered.as_bytes(), &mut self.io_host)
        });
        self.release_scoped_conn(scoped);
        res?;
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `writeBin(object, con, size = NA_integer_, endian = .Platform$endian, useBytes = FALSE)`.
    ///
    /// Supports `raw`, `logical`, `integer` (`size = 1, 2, 4`), `double` (`size = 4, 8` preserving
    /// `0x7ff0_0000_0000_07a2` `NA_real_`!), `complex`, and NUL-terminated `character` on both `raw()`
    /// vectors and open/file `ConnectionId` handles.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    /// * `env_id` - Caller lexical environment ID.
    ///
    /// # Returns
    /// `raw` vector when `con` is a raw vector, else `invisible(NULL)`.
    ///
    /// # Errors
    /// Propagates invalid `size`, `endian`, coercion, or connection write errors.
    fn eval_write_bin_v2(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let obj = Self::arg_by_tag_or_pos(args, "object", 0).unwrap_or(&RVal::Null);
        let default_raw = RVal::raw_vec(Vec::new());
        let con_arg = Self::arg_by_tag_or_pos(args, "con", 1).unwrap_or(&default_raw);
        let mut warns = Vec::new();
        let size_opt: Option<usize> = Self::arg_by_tag_or_pos(args, "size", 2)
            .and_then(|v| to_int_vec(v, &mut warns).ok())
            .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
            .and_then(|s| usize::try_from(s).ok());
        let endian_str = opt_str_arg(args, "endian", 3, "little")?;
        let endian = EndianMode::from_r_str(&endian_str)?;

        let bytes = encode_binary_payload(obj, size_opt, endian, &mut warns)?;
        self.flush_warnings(warns, env_id)?;

        if con_arg.typeof_str() == "raw" {
            return Ok(EvalOutput::vis(RVal::raw_vec(bytes)));
        }
        let scoped: ScopedConn = self.acquire_scoped_conn(con_arg, "wb")?;
        let res = self
            .connections
            .require_writable(scoped.id)
            .and_then(|wc| self.connections.write_bytes(wc, &bytes, &mut self.io_host));
        self.release_scoped_conn(scoped);
        res?;
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `readBin(con, what, n = 1L, size = NA_integer_, signed = TRUE, endian = .Platform$endian)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    /// * `env_id` - Caller lexical environment ID.
    ///
    /// # Returns
    /// Decoded atomic vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid `what`/`size`/`endian` or connection read errors.
    fn eval_read_bin(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let con_arg = Self::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
        let what_arg = Self::arg_by_tag_or_pos(args, "what", 1).unwrap_or(&RVal::Null);
        let what_kind = resolve_what_type_name(what_arg)?;
        let n = self
            .opt_usize_arg(Self::arg_by_tag_or_pos(args, "n", 2), env_id)?
            .unwrap_or(1);
        let mut warns = Vec::new();
        let size_opt: Option<usize> = Self::arg_by_tag_or_pos(args, "size", 3)
            .and_then(|v| to_int_vec(v, &mut warns).ok())
            .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
            .and_then(|s| usize::try_from(s).ok());
        let signed = opt_bool_arg(self, args, "signed", 4, true)?;
        let endian_str = opt_str_arg(args, "endian", 5, "little")?;
        let endian = EndianMode::from_r_str(&endian_str)?;

        if con_arg.typeof_str() == "raw" {
            let raw = to_raw_vec(con_arg, &mut warns).unwrap_or_default();
            let (decoded, _) = decode_binary_payload(&raw, what_kind, n, size_opt, signed, endian)?;
            return Ok(EvalOutput::vis(decoded));
        }

        let scoped = self.acquire_scoped_conn(con_arg, "rb")?;
        let res = (|| -> FlowResult<RVal> {
            let rc = self.connections.require_readable(scoped.id)?;
            let rec_cursor_before = self
                .connections
                .get_allocated(scoped.id)
                .map_or(0, |r| r.cursor);
            let remaining = self.connections.read_bytes(rc, None, &mut self.io_host)?;
            let (decoded, consumed) =
                decode_binary_payload(&remaining, what_kind, n, size_opt, signed, endian)?;
            let _ = self.connections.get_allocated_mut(scoped.id).map(|rec| {
                if !rec.buffer.is_empty() {
                    rec.cursor = rec_cursor_before
                        .saturating_add(consumed)
                        .min(rec.buffer.len());
                }
            });
            Ok(decoded)
        })();
        self.release_scoped_conn(scoped);
        Ok(EvalOutput::vis(res?))
    }

    /// Evaluates `source(file, local = FALSE, echo = FALSE, print.eval = echo, encoding = "UTF-8", chdir = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    /// * `env_id` - Caller lexical environment ID.
    ///
    /// # Returns
    /// `invisible(list(value = ..., visible = ...))`.
    ///
    /// # Errors
    /// Propagates file read, parse, or script evaluation errors (restoring `getwd()` on unwind when `chdir = TRUE`!).
    fn eval_source_builtin(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let file_arg = Self::arg_by_tag_or_pos(args, "file", 0)
            .ok_or_else(|| rt_err("argument \"file\" is missing, with no default"))?;
        let target_env = match Self::arg_by_tag_or_pos(args, "local", 1) {
            None | Some(RVal::MissingArg) => Self::GLOBAL_ENV,
            Some(RVal::Env(eid)) => *eid,
            Some(v) => {
                if self.eval_scalar_cond(v)? {
                    env_id
                } else {
                    Self::GLOBAL_ENV
                }
            }
        };
        let echo = opt_bool_arg(self, args, "echo", 2, false)?;
        let print_eval = opt_bool_arg(self, args, "print.eval", 3, echo)?;
        let chdir = opt_bool_arg(self, args, "chdir", 6, false)?;
        let keep_src = opt_bool_arg(self, args, "keep.source", 7, self.keep_source_enabled())?;
        let display_name = if file_arg.typeof_str() == "character" {
            to_chr_vec(file_arg)
                .ok()
                .and_then(|v| v.first().cloned().flatten())
                .unwrap_or_else(|| "<source>".to_owned())
        } else {
            "<connection>".to_owned()
        };

        let src = self.read_all_text_from_file_or_text(Some(file_arg), None)?;
        let prev_wd = self.maybe_push_source_chdir(file_arg, chdir);
        let eval_res = (|| -> FlowResult {
            let fid = FileId::from_raw(1).unwrap_or(FileId::MIN);
            let stmts = if keep_src {
                let (annotated, _, _) = crate::hooks_srcref::parse_and_lower_r_with_srcref(
                    self,
                    fid,
                    &display_name,
                    &src,
                )?;
                annotated
            } else {
                parse_and_lower_r(fid, &src)?
            };
            let mut last = EvalOutput::invis(RVal::Null);
            for stmt in &stmts {
                if echo {
                    let dep = deparse_val(stmt);
                    self.emit_stdout_str(&format!("> {dep}\n"));
                }
                let out = self.eval_expr(stmt, target_env)?;
                if print_eval && out.visible {
                    let _ = self.eval_print(out.value.clone(), target_env)?;
                }
                last = out;
            }
            Ok(last)
        })();
        if let Some(old_dir) = prev_wd {
            let _ = self.io_host.vfs.setwd(&old_dir);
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
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `invisible(NULL)`.
    ///
    /// # Errors
    /// Propagates file read, parse, or evaluation errors.
    fn eval_sys_source_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let file_arg = Self::arg_by_tag_or_pos(args, "file", 0)
            .ok_or_else(|| rt_err("argument \"file\" is missing, with no default"))?;
        let target_env = match Self::arg_by_tag_or_pos(args, "envir", 1) {
            None | Some(RVal::MissingArg) => Self::BASE_ENV,
            Some(RVal::Env(eid)) => *eid,
            Some(_) => return Err(rt_err("'envir' must be an environment in sys.source").into()),
        };
        let chdir = opt_bool_arg(self, args, "chdir", 2, false)?;
        let src = self.read_all_text_from_file_or_text(Some(file_arg), None)?;
        let prev_wd = self.maybe_push_source_chdir(file_arg, chdir);
        let res = (|| -> FlowResult<()> {
            let fid = FileId::from_raw(1).unwrap_or(FileId::MIN);
            let stmts = parse_and_lower_r(fid, &src)?;
            for stmt in &stmts {
                let _ = self.eval_expr(stmt, target_env)?;
            }
            Ok(())
        })();
        if let Some(old_dir) = prev_wd {
            let _ = self.io_host.vfs.setwd(&old_dir);
        }
        res?;
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Temporarily changes working directory to `dirname(file_arg)` when `chdir == true` and `file_arg` is a non-empty file path.
    ///
    /// # Arguments
    /// * `file_arg` - File path or connection [`RVal`].
    /// * `chdir` - Whether `chdir = TRUE`.
    ///
    /// # Returns
    /// `Some(previous_wd)` if changed, `None` otherwise.
    fn maybe_push_source_chdir(&mut self, file_arg: &RVal, chdir: bool) -> Option<String> {
        if !chdir || file_arg.typeof_str() != "character" {
            return None;
        }
        let chrs = to_chr_vec(file_arg).unwrap_or_default();
        let path = chrs.first().and_then(Option::as_deref).unwrap_or("");
        if path.is_empty() {
            return None;
        }
        let resolved = self.io_host.vfs.resolve_path(path);
        let idx = resolved.rfind('/').unwrap_or(0);
        let parent = if idx == 0 {
            "/"
        } else {
            resolved.get(..idx).unwrap_or("/")
        };
        self.io_host.vfs.setwd(parent).ok()
    }

    /// Evaluates `parse(file = "", n = NULL, text = NULL, keep.source = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `expression(...)` vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates file read or syntax errors.
    fn eval_parse_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let file_opt = Self::arg_by_tag_or_pos(args, "file", 0);
        let n_opt = self.opt_usize_arg(Self::arg_by_tag_or_pos(args, "n", 1), Self::GLOBAL_ENV)?;
        let text_opt = Self::arg_by_tag_or_pos(args, "text", 2);
        let keep_src = opt_bool_arg(self, args, "keep.source", 4, self.keep_source_enabled())?;
        let srcfile_override = Self::arg_by_tag_or_pos(args, "srcfile", 5).cloned();
        let display_name = file_opt
            .filter(|v| v.typeof_str() == "character")
            .and_then(|v| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "<text>".to_owned());
        let src = self.read_all_text_from_file_or_text(file_opt, text_opt)?;
        let fid = FileId::from_raw(1).unwrap_or(FileId::MIN);
        if keep_src {
            let (mut stmts, auto_sf, mut top_srcrefs) =
                crate::hooks_srcref::parse_and_lower_r_with_srcref(self, fid, &display_name, &src)?;
            if let Some(limit) = n_opt {
                stmts.truncate(limit);
                top_srcrefs.truncate(limit);
            }
            let effective_sf = srcfile_override
                .filter(|v| matches!(v, RVal::Env(_)))
                .unwrap_or(auto_sf);
            let end_pos = rook_core::BytePos::new(u32::try_from(src.len()).unwrap_or(0));
            let zero_span = rook_core::Span::point(fid, rook_core::BytePos::ZERO);
            let whole_span = rook_core::Span::try_new(fid, rook_core::BytePos::ZERO, end_pos)
                .unwrap_or(zero_span);
            let whole_sr = crate::hooks_srcref::make_srcref_rval(
                effective_sf.clone(),
                crate::hooks_srcref::compute_srcref_lloc(&src, whole_span),
            );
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
    /// Parsed language/atomic [`EvalOutput`].
    ///
    /// # Errors
    /// Returns error if `s` does not have length `1` or parses to `0` or `> 1` expressions.
    fn eval_str2lang(args: &[(Option<String>, RVal)]) -> FlowResult {
        let s_val = Self::arg_by_tag_or_pos(args, "s", 0).unwrap_or(&RVal::Null);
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
    /// `expression(...)` vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-character or syntax errors.
    fn eval_str2expression(args: &[(Option<String>, RVal)]) -> FlowResult {
        let t_val = Self::arg_by_tag_or_pos(args, "text", 0).unwrap_or(&RVal::Null);
        if t_val.typeof_str() != "character" {
            return Err(rt_err("argument 'text' must be a character vector").into());
        }
        let lines: Vec<String> = to_chr_vec(t_val)
            .unwrap_or_default()
            .into_iter()
            .map(Option::unwrap_or_default)
            .collect();
        let joined = lines.join("\n");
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
    /// * `args` - Evaluated call arguments.
    /// * `env_id` - Caller lexical environment ID.
    ///
    /// # Returns
    /// `invisible(character)` of dumped binding names.
    ///
    /// # Errors
    /// Propagates unknown binding or file write errors.
    fn eval_dump_builtin(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let list_val = Self::arg_by_tag_or_pos(args, "list", 0).unwrap_or(&RVal::Null);
        let names: Vec<String> = to_chr_vec(list_val)?.into_iter().flatten().collect();
        let file_arg = Self::arg_by_tag_or_pos(args, "file", 1);
        let append = opt_bool_arg(self, args, "append", 2, false)?;
        let src_env = match Self::arg_by_tag_or_pos(args, "envir", 4) {
            Some(RVal::Env(eid)) => *eid,
            _ => env_id,
        };

        let mut script = String::new();
        let mut dumped = Vec::new();
        for nm in &names {
            if let Ok(val) = self.lookup_var(src_env, nm, false) {
                let lhs = format_symbol_ident(nm);
                let rhs = deparse_val(&val);
                script.push_str(&lhs);
                script.push_str(" <-\n");
                script.push_str(&rhs);
                script.push('\n');
                dumped.push(Some(nm.clone()));
            }
        }

        let default_file = RVal::scalar_str("dumpdata.R");
        let target = file_arg
            .filter(|v| !matches!(v, RVal::MissingArg))
            .unwrap_or(&default_file);
        if target.typeof_str() == "character"
            && to_chr_vec(target)
                .unwrap_or_default()
                .first()
                .and_then(Option::as_deref)
                .unwrap_or("")
                .is_empty()
        {
            self.emit_stdout_str(&script);
        } else {
            let scoped = self.acquire_scoped_conn(target, if append { "a" } else { "w" })?;
            let res = self.connections.require_writable(scoped.id).and_then(|wc| {
                self.connections
                    .write_bytes(wc, script.as_bytes(), &mut self.io_host)
            });
            self.release_scoped_conn(scoped);
            res?;
        }
        Ok(EvalOutput::invis(RVal::chr_vec(dumped)))
    }

    /// Evaluates `dget(file, keep.source = FALSE)` parsing and evaluating a deparsed R object from `file`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Reconstructed [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates file read, parse, or evaluation errors.
    fn eval_dget_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let file_arg = Self::arg_by_tag_or_pos(args, "file", 0)
            .ok_or_else(|| rt_err("argument \"file\" is missing, with no default"))?;
        let src = self.read_all_text_from_file_or_text(Some(file_arg), None)?;
        let fid = FileId::from_raw(1).unwrap_or(FileId::MIN);
        let stmts = parse_and_lower_r(fid, &src)?;
        let scratch_env = self.alloc_env(Some(Self::BASE_ENV));
        let mut last = RVal::Null;
        for s in &stmts {
            last = self.eval_expr(s, scratch_env)?.value;
        }
        Ok(EvalOutput::vis(last))
    }
}

// ============================================================================
// Pure Conversion & Binary Framing Helpers
// ============================================================================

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
    if use_bytes {
        let mut cur: usize = 0;
        let mut out = Vec::with_capacity(counts.len());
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
            out.push(Some(
                String::from_utf8_lossy(slice.get(..nul_trim).unwrap_or(&[])).into_owned(),
            ));
            cur = end;
        }
        RVal::chr_vec(out)
    } else {
        let full = String::from_utf8_lossy(bytes);
        let chars: Vec<char> = full.chars().collect();
        let mut cur: usize = 0;
        let mut out = Vec::with_capacity(counts.len());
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
        RVal::chr_vec(out)
    }
}

/// Converts a slice of scanned [`ParsedField`] tokens into an atomic [`RVal`] matching `target_typeof`.
///
/// # Arguments
/// * `fields` - Scanned field tokens.
/// * `target_typeof` - Prototype `typeof(what)` (`"double"`, `"integer"`, `"logical"`, `"character"`, `"raw"`, `"complex"`).
/// * `dec` - Decimal separator character.
/// * `na_strings` - Active `na.strings` tokens.
///
/// # Returns
/// Converted [`RVal`].
///
/// # Errors
/// Returns runtime error if a non-NA token fails parsing for `target_typeof`.
fn convert_scanned_fields(
    fields: &[ParsedField],
    target_typeof: &str,
    dec: char,
    na_strings: &[String],
) -> FlowResult<RVal> {
    let is_na_tok = |f: &ParsedField| -> bool {
        if f.was_quoted {
            na_strings.iter().any(|na| !na.is_empty() && na == &f.text)
        } else {
            na_strings.iter().any(|na| na == &f.text)
        }
    };
    match target_typeof {
        "character" => {
            let v = fields
                .iter()
                .map(|f| {
                    if is_na_tok(f) {
                        None
                    } else {
                        Some(f.text.clone())
                    }
                })
                .collect();
            Ok(RVal::chr_vec(v))
        }
        "logical" => {
            let mut out = Vec::with_capacity(fields.len());
            for f in fields {
                if is_na_tok(f) || f.text.is_empty() {
                    out.push(RLogical::Na);
                } else {
                    out.push(try_parse_r_logical(&f.text).ok_or_else(|| {
                        rt_err(format!("scan() expected 'a logical', got '{}'", f.text))
                    })?);
                }
            }
            Ok(RVal::lgl_vec(out))
        }
        "integer" => {
            let mut out = Vec::with_capacity(fields.len());
            for f in fields {
                if is_na_tok(f) || f.text.is_empty() {
                    out.push(RInteger::NA);
                } else {
                    out.push(try_parse_r_integer(&f.text).ok_or_else(|| {
                        rt_err(format!("scan() expected 'an integer', got '{}'", f.text))
                    })?);
                }
            }
            Ok(RVal::int_vec(out))
        }
        "raw" => {
            let mut out = Vec::with_capacity(fields.len());
            for f in fields {
                let b = u8::from_str_radix(f.text.trim(), 16)
                    .map_err(|_| rt_err(format!("scan() expected 'a raw', got '{}'", f.text)))?;
                out.push(b);
            }
            Ok(RVal::raw_vec(out))
        }
        _ => {
            let mut out = Vec::with_capacity(fields.len());
            for f in fields {
                if is_na_tok(f) || f.text.is_empty() {
                    out.push(RDouble::NA);
                } else {
                    out.push(try_parse_r_double(&f.text, dec).ok_or_else(|| {
                        rt_err(format!("scan() expected 'a real', got '{}'", f.text))
                    })?);
                }
            }
            Ok(RVal::dbl_vec(out))
        }
    }
}

/// Converts a [`ParsedTable`] into an R `data.frame` [`RVal`] honoring `col.names`, `row.names`, and `check.names`.
///
/// # Arguments
/// * `parsed` - Tokenized and type-inferred [`ParsedTable`].
/// * `args` - Original `read.table` evaluated arguments.
/// * `check_names` - Whether `make.names(..., unique = TRUE)` is applied to column names.
///
/// # Returns
/// Constructed `data.frame` [`RVal`].
///
/// # Errors
/// Propagates `row.names` or `col.names` validation errors.
fn build_df_from_parsed_table(
    parsed: ParsedTable,
    args: &[(Option<String>, RVal)],
    check_names: bool,
) -> FlowResult<RVal> {
    let mut col_names = if let Some(cn_val) = Vm::arg_by_tag_or_pos(args, "col.names", 6)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
    {
        let supplied: Vec<String> = to_chr_vec(cn_val)?
            .into_iter()
            .map(|o| o.unwrap_or_else(|| "NA".to_owned()))
            .collect();
        if supplied.len() != parsed.columns.len() {
            return Err(rt_err("more columns than column names in read.table").into());
        }
        supplied
    } else {
        parsed.col_names
    };

    if check_names {
        col_names = col_names
            .into_iter()
            .map(|s| make_single_r_name(Some(&s), true))
            .collect();
        col_names = make_unique_vec(col_names, ".");
    }

    let mut r_cols: Vec<RVal> = parsed.columns.into_iter().map(parsed_col_to_rval).collect();
    let row_names = if let Some(rn_val) = Vm::arg_by_tag_or_pos(args, "row.names", 5)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
    {
        if rn_val.r_len_u64() == 1 && rn_val.typeof_str() != "character" {
            let mut warns = Vec::new();
            let col_1 = to_int_vec(rn_val, &mut warns)?
                .first()
                .and_then(|i| i.to_finite_i32())
                .unwrap_or(1);
            let col_zb = usize::try_from(col_1.saturating_sub(1)).unwrap_or(usize::MAX);
            if col_zb >= r_cols.len() {
                return Err(rt_err("invalid 'row.names' column index").into());
            }
            let rn_col = r_cols.remove(col_zb);
            let _ = col_names.remove(col_zb);
            RowNamesStorage::parse_validated(&rn_col, RowCount::new(parsed.row_count))?
        } else {
            RowNamesStorage::parse_validated(rn_val, RowCount::new(parsed.row_count))?
        }
    } else {
        RowNamesStorage::CompactAuto(RowCount::new(parsed.row_count))
    };

    Ok(build_data_frame_rval(r_cols, col_names, &row_names, None))
}

/// Converts a single [`ParsedTableColumn`] into its corresponding atomic/factor [`RVal`].
///
/// # Arguments
/// * `col` - [`ParsedTableColumn`] payload.
///
/// # Returns
/// Typed [`RVal`].
fn parsed_col_to_rval(col: ParsedTableColumn) -> RVal {
    match col {
        ParsedTableColumn::Logical(v) => RVal::lgl_vec(v),
        ParsedTableColumn::Integer(v) => RVal::int_vec(v),
        ParsedTableColumn::Double(v) => RVal::dbl_vec(v),
        ParsedTableColumn::Character(v) => RVal::chr_vec(v),
        ParsedTableColumn::Factor { codes, levels } => {
            let mut custom = BTreeMap::new();
            custom.insert(
                "levels".to_owned(),
                RVal::chr_vec(levels.into_iter().map(Some).collect()),
            );
            RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Integer(codes),
                RAttrs {
                    class: Some(vec!["factor".to_owned()]),
                    custom,
                    ..RAttrs::default()
                },
            )))
        }
    }
}

/// Materializes [`RowNamesStorage`] into strings for `write.table` / `write.csv`.
///
/// # Arguments
/// * `rn` - [`RowNamesStorage`] descriptor.
///
/// # Returns
/// Vector of row-name strings.
fn materialize_row_names_strings(rn: &RowNamesStorage) -> Vec<String> {
    match rn {
        RowNamesStorage::CompactAuto(rc) => (1..=rc.get()).map(|i| i.to_string()).collect(),
        RowNamesStorage::ExplicitInt(ints) => ints
            .iter()
            .map(|i| {
                i.to_finite_i32()
                    .map_or_else(|| "NA".to_owned(), |v| v.to_string())
            })
            .collect(),
        RowNamesStorage::ExplicitChr(strs) => strs.clone(),
    }
}

/// Renders a `data.frame` [`ListBox`] into delimited text according to `opts`.
///
/// # Arguments
/// * `lb` - Data-frame [`ListBox`].
/// * `nrows` - Row count.
/// * `row_names` - Optional materialized row labels.
/// * `write_col_names` - Whether to emit the header line.
/// * `opts` - [`CsvWriteOptions`].
///
/// # Returns
/// Formatted delimited text string.
///
/// # Errors
/// Propagates column coercion errors.
fn render_df_delimited(
    lb: &ListBox,
    nrows: usize,
    row_names: Option<&[String]>,
    write_col_names: bool,
    opts: &CsvWriteOptions,
) -> FlowResult<String> {
    let ncols = lb.elems.len();
    let mut out = String::new();

    if write_col_names && ncols > 0 {
        let mut hdr_cells = Vec::with_capacity(ncols.saturating_add(1));
        if opts.blank_corner_header {
            hdr_cells.push(format_delimited_cell("", true, opts));
        }
        let names = lb.attrs.names.as_deref().unwrap_or(&[]);
        for idx in 0..ncols {
            let cname = names.get(idx).and_then(Option::as_deref).unwrap_or("");
            hdr_cells.push(format_delimited_cell(cname, true, opts));
        }
        out.push_str(&hdr_cells.join(&opts.sep));
        out.push_str(&opts.eol);
    }

    // Pre-format each column as `(cell_str, is_string_kind)` vectors.
    let mut formatted_cols: Vec<Vec<(Option<String>, bool)>> = Vec::with_capacity(ncols);
    for col in &lb.elems {
        formatted_cols.push(format_column_cells_for_csv(col, opts.dec)?);
    }

    for r in 0..nrows {
        let mut row_cells = Vec::with_capacity(ncols.saturating_add(1));
        if let Some(rns) = row_names {
            let rlabel = rns.get(r).map_or("", String::as_str);
            row_cells.push(format_delimited_cell(rlabel, true, opts));
        }
        for fcol in &formatted_cols {
            let (cell_opt, is_str) = fcol.get(r).cloned().unwrap_or((None, false));
            match cell_opt {
                None => row_cells.push(opts.na_str.clone()),
                Some(txt) => row_cells.push(format_delimited_cell(&txt, is_str, opts)),
            }
        }
        out.push_str(&row_cells.join(&opts.sep));
        out.push_str(&opts.eol);
    }

    Ok(out)
}

/// Formats one `data.frame` column into `(Option<String>, is_string_kind)` cells for delimited output.
///
/// # Arguments
/// * `col` - Column [`RVal`].
/// * `dec` - Decimal mark (`'.'` or `','`).
///
/// # Returns
/// Per-row `(optional_text, should_quote)` tuples.
///
/// # Errors
/// Propagates unexpected coercion errors.
fn format_column_cells_for_csv(col: &RVal, dec: char) -> FlowResult<Vec<(Option<String>, bool)>> {
    if col
        .attrs()
        .and_then(|a| a.class.as_ref())
        .is_some_and(|c| c.iter().any(|s| s == "factor"))
    {
        let chrs = to_chr_vec(col).unwrap_or_default();
        return Ok(chrs.into_iter().map(|o| (o, true)).collect());
    }
    let mut warns = Vec::new();
    match col.typeof_str() {
        "logical" => Ok(to_lgl_vec(col)
            .unwrap_or_default()
            .into_iter()
            .map(|l| match l {
                RLogical::True => (Some("TRUE".to_owned()), false),
                RLogical::False => (Some("FALSE".to_owned()), false),
                RLogical::Na => (None, false),
            })
            .collect()),
        "integer" => Ok(to_int_vec(col, &mut warns)?
            .into_iter()
            .map(|i| (i.to_finite_i32().map(|v| v.to_string()), false))
            .collect()),
        "double" => Ok(to_dbl_vec(col, &mut warns)?
            .into_iter()
            .map(|d| {
                if d.is_na_real() {
                    (None, false)
                } else if d.is_nan_not_na() {
                    (Some("NaN".to_owned()), false)
                } else {
                    let f = d.to_f64();
                    let s = if f == f64::INFINITY {
                        "Inf".to_owned()
                    } else if f == f64::NEG_INFINITY {
                        "-Inf".to_owned()
                    } else {
                        let raw = format!("{f}");
                        if dec == '.' {
                            raw
                        } else {
                            raw.replace('.', &dec.to_string())
                        }
                    };
                    (Some(s), false)
                }
            })
            .collect()),
        _ => Ok(to_chr_vec(col)?.into_iter().map(|o| (o, true)).collect()),
    }
}

/// Encodes an atomic [`RVal`] into raw binary bytes for `writeBin`.
///
/// # Arguments
/// * `obj` - Atomic value to encode.
/// * `size_opt` - Optional explicit element byte width (`1`, `2`, `4`, or `8`).
/// * `endian` - [`EndianMode`].
/// * `warns` - Coercion warning accumulator.
///
/// # Returns
/// Encoded byte vector.
///
/// # Errors
/// Returns runtime error on unsupported `size` or non-atomic `obj`.
fn encode_binary_payload(
    obj: &RVal,
    size_opt: Option<usize>,
    endian: EndianMode,
    warns: &mut Vec<&'static str>,
) -> FlowResult<Vec<u8>> {
    let big = endian == EndianMode::Big;
    match obj.typeof_str() {
        "raw" => Ok(to_raw_vec(obj, warns).unwrap_or_default()),
        "character" => {
            let mut out = Vec::new();
            for opt in to_chr_vec(obj).unwrap_or_default() {
                out.extend_from_slice(opt.as_deref().unwrap_or("NA").as_bytes());
                out.push(0);
            }
            Ok(out)
        }
        "logical" => {
            let sz = size_opt.unwrap_or(4);
            let mut out = Vec::new();
            for lv in to_lgl_vec(obj).unwrap_or_default() {
                let code: i32 = match lv {
                    RLogical::False => 0,
                    RLogical::True => 1,
                    RLogical::Na => i32::MIN,
                };
                push_int_bytes(&mut out, code, sz, big)?;
            }
            Ok(out)
        }
        "integer" => {
            let sz = size_opt.unwrap_or(4);
            let mut out = Vec::new();
            for iv in to_int_vec(obj, warns)? {
                let code = iv.to_finite_i32().unwrap_or(i32::MIN);
                push_int_bytes(&mut out, code, sz, big)?;
            }
            Ok(out)
        }
        "complex" => {
            let mut out = Vec::new();
            for cv in to_cplx_vec(obj, warns).unwrap_or_default() {
                push_f64_word_bytes(&mut out, cv.re, big);
                push_f64_word_bytes(&mut out, cv.im, big);
            }
            Ok(out)
        }
        "double" => {
            let sz = size_opt.unwrap_or(8);
            let mut out = Vec::new();
            for dv in to_dbl_vec(obj, warns)? {
                push_double_bytes(&mut out, dv, sz, big)?;
            }
            Ok(out)
        }
        other => Err(rt_err(format!("cannot writeBin object of type '{other}'")).into()),
    }
}

/// Appends one integer `val` of byte width `size` (`1`, `2`, or `4`) into `out`.
///
/// # Arguments
/// * `out` - Destination byte buffer.
/// * `val` - 32-bit signed integer (`i32::MIN` for `NA_integer_`).
/// * `size` - Element byte width (`1`, `2`, or `4`).
/// * `big` - `true` for big-endian, `false` for little-endian.
///
/// # Errors
/// Returns runtime error if `size` is not `1`, `2`, or `4`.
fn push_int_bytes(out: &mut Vec<u8>, val: i32, size: usize, big: bool) -> FlowResult<()> {
    match size {
        1 => {
            let [b0, ..] = val.to_le_bytes();
            out.push(b0);
            Ok(())
        }
        2 => {
            let [b0, b1, ..] = val.to_le_bytes();
            let v16 = i16::from_le_bytes([b0, b1]);
            let b = if big {
                v16.to_be_bytes()
            } else {
                v16.to_le_bytes()
            };
            out.extend_from_slice(&b);
            Ok(())
        }
        4 => {
            let b = if big {
                val.to_be_bytes()
            } else {
                val.to_le_bytes()
            };
            out.extend_from_slice(&b);
            Ok(())
        }
        other => Err(rt_err(format!("size {other} is unknown on this machine")).into()),
    }
}

/// Appends one [`RDouble`] of byte width `size` (`4` or `8`) into `out`, preserving `NA_real_` (`1954` payload).
///
/// # Arguments
/// * `out` - Destination byte buffer.
/// * `d` - [`RDouble`] scalar.
/// * `size` - Element byte width (`4` or `8`).
/// * `big` - `true` for big-endian, `false` for little-endian.
///
/// # Errors
/// Returns runtime error if `size` is not `4` or `8`.
fn push_double_bytes(out: &mut Vec<u8>, d: RDouble, size: usize, big: bool) -> FlowResult<()> {
    match size {
        4 => {
            let bits32 = if d.is_na_real() {
                F32_WIRE_NA_BITS
            } else if d.is_nan_not_na() {
                f32::NAN.to_bits()
            } else {
                #[allow(clippy::as_conversions, clippy::cast_possible_truncation)]
                let f = d.to_f64() as f32;
                f.to_bits()
            };
            let b = if big {
                bits32.to_be_bytes()
            } else {
                bits32.to_le_bytes()
            };
            out.extend_from_slice(&b);
            Ok(())
        }
        8 => {
            push_f64_word_bytes(out, d, big);
            Ok(())
        }
        other => Err(rt_err(format!("size {other} is unknown for double in writeBin")).into()),
    }
}

/// Appends one 8-byte IEEE-754 [`RDouble`] word into `out` preserving the `0x7ff0_0000_0000_07a2` `NA_real_` payload.
///
/// # Arguments
/// * `out` - Destination byte buffer.
/// * `d` - [`RDouble`] scalar.
/// * `big` - `true` for big-endian, `false` for little-endian.
fn push_f64_word_bytes(out: &mut Vec<u8>, d: RDouble, big: bool) {
    let bits64 = if d.is_na_real() {
        RDS_WIRE_NA_REAL_BITS
    } else {
        d.to_bits()
    };
    let b = if big {
        bits64.to_be_bytes()
    } else {
        bits64.to_le_bytes()
    };
    out.extend_from_slice(&b);
}

/// Resolves the `what` argument of `readBin` (character name or prototype vector) to a canonical type token.
///
/// # Arguments
/// * `what` - `what` [`RVal`].
///
/// # Returns
/// Static canonical R storage mode string.
///
/// # Errors
/// Returns runtime error on unrecognized `what` string.
fn resolve_what_type_name(what: &RVal) -> FlowResult<&'static str> {
    if what.typeof_str() == "character" {
        let chrs = to_chr_vec(what).unwrap_or_default();
        if let Some(Some(label)) = chrs.first() {
            return match label.as_str() {
                "numeric" | "double" => Ok("double"),
                "integer" | "int" => Ok("integer"),
                "logical" => Ok("logical"),
                "raw" => Ok("raw"),
                "complex" => Ok("complex"),
                "character" => Ok("character"),
                other => {
                    Err(rt_err(format!("unrecognized 'what' mode '{other}' in readBin")).into())
                }
            };
        }
    }
    match what.typeof_str() {
        "double" => Ok("double"),
        "integer" => Ok("integer"),
        "logical" => Ok("logical"),
        "raw" => Ok("raw"),
        "complex" => Ok("complex"),
        "character" => Ok("character"),
        other => Err(rt_err(format!("cannot readBin into type '{other}'")).into()),
    }
}

/// Decodes up to `n` elements of `what_kind` from `bytes` for `readBin`.
///
/// # Arguments
/// * `bytes` - Input byte slice.
/// * `what_kind` - Target canonical type (`"raw"`, `"logical"`, `"integer"`, `"double"`, `"complex"`, `"character"`).
/// * `n` - Maximum element count.
/// * `size_opt` - Optional explicit element width (`1`, `2`, `4`, `8`).
/// * `signed` - Signed vs unsigned decoding for `1`- and `2`-byte integers.
/// * `endian` - [`EndianMode`].
///
/// # Returns
/// Pair `(decoded_rval, consumed_byte_count)`.
///
/// # Errors
/// Returns runtime error if `size` is invalid for `what_kind`.
#[allow(clippy::too_many_lines)]
fn decode_binary_payload(
    bytes: &[u8],
    what_kind: &str,
    n: usize,
    size_opt: Option<usize>,
    signed: bool,
    endian: EndianMode,
) -> FlowResult<(RVal, usize)> {
    let big = endian == EndianMode::Big;
    match what_kind {
        "raw" => {
            let take = bytes.len().min(n);
            Ok((
                RVal::raw_vec(bytes.get(..take).unwrap_or(&[]).to_vec()),
                take,
            ))
        }
        "character" => {
            let mut cur: usize = 0;
            let mut out = Vec::new();
            while cur < bytes.len() && out.len() < n {
                let rem = bytes.get(cur..).unwrap_or(&[]);
                let (slice, step) = rem
                    .iter()
                    .position(|&b| b == 0)
                    .map_or((rem, rem.len()), |nul| {
                        (rem.get(..nul).unwrap_or(&[]), nul.saturating_add(1))
                    });
                out.push(Some(String::from_utf8_lossy(slice).into_owned()));
                cur = cur.saturating_add(step);
            }
            Ok((RVal::chr_vec(out), cur))
        }
        "logical" => {
            let sz = size_opt.unwrap_or(4);
            if !matches!(sz, 1 | 2 | 4) {
                return Err(rt_err(format!("size {sz} is unknown for logical in readBin")).into());
            }
            let avail = (bytes.len().checked_div(sz).unwrap_or(0)).min(n);
            let mut out = Vec::with_capacity(avail);
            for i in 0..avail {
                let chunk = bytes
                    .get(i.saturating_mul(sz)..i.saturating_add(1).saturating_mul(sz))
                    .unwrap_or(&[]);
                let iv = read_int_chunk(chunk, sz, true, big);
                let lv = match iv {
                    0 => RLogical::False,
                    i32::MIN => RLogical::Na,
                    _ => RLogical::True,
                };
                out.push(lv);
            }
            Ok((RVal::lgl_vec(out), avail.saturating_mul(sz)))
        }
        "integer" => {
            let sz = size_opt.unwrap_or(4);
            if !matches!(sz, 1 | 2 | 4) {
                return Err(rt_err(format!("size {sz} is unknown for integer in readBin")).into());
            }
            let avail = (bytes.len().checked_div(sz).unwrap_or(0)).min(n);
            let mut out = Vec::with_capacity(avail);
            for i in 0..avail {
                let chunk = bytes
                    .get(i.saturating_mul(sz)..i.saturating_add(1).saturating_mul(sz))
                    .unwrap_or(&[]);
                let iv = read_int_chunk(chunk, sz, signed, big);
                out.push(RInteger::from_finite_i32(iv).unwrap_or(RInteger::NA));
            }
            Ok((RVal::int_vec(out), avail.saturating_mul(sz)))
        }
        "complex" => {
            let avail = (bytes.len().checked_div(16).unwrap_or(0)).min(n);
            let mut out = Vec::with_capacity(avail);
            for i in 0..avail {
                let base = i.saturating_mul(16);
                let re_b = bytes.get(base..base.saturating_add(8)).unwrap_or(&[]);
                let im_b = bytes
                    .get(base.saturating_add(8)..base.saturating_add(16))
                    .unwrap_or(&[]);
                let re = read_double_chunk(re_b, 8, big);
                let im = read_double_chunk(im_b, 8, big);
                out.push(RComplex::new(re, im));
            }
            Ok((RVal::cplx_vec(out), avail.saturating_mul(16)))
        }
        _ => {
            let sz = size_opt.unwrap_or(8);
            if !matches!(sz, 4 | 8) {
                return Err(rt_err(format!("size {sz} is unknown for double in readBin")).into());
            }
            let avail = (bytes.len().checked_div(sz).unwrap_or(0)).min(n);
            let mut out = Vec::with_capacity(avail);
            for i in 0..avail {
                let chunk = bytes
                    .get(i.saturating_mul(sz)..i.saturating_add(1).saturating_mul(sz))
                    .unwrap_or(&[]);
                out.push(read_double_chunk(chunk, sz, big));
            }
            Ok((RVal::dbl_vec(out), avail.saturating_mul(sz)))
        }
    }
}

/// Decodes one `1`-, `2`-, or `4`-byte integer chunk into `i32`.
///
/// # Arguments
/// * `chunk` - Slice of length `size`.
/// * `size` - Byte width (`1`, `2`, or `4`).
/// * `signed` - Signed vs unsigned interpretation for `1` and `2` bytes.
/// * `big` - `true` for big-endian, `false` for little-endian.
///
/// # Returns
/// Decoded `i32`.
fn read_int_chunk(chunk: &[u8], size: usize, signed: bool, big: bool) -> i32 {
    match size {
        1 => {
            let b = chunk.first().copied().unwrap_or(0);
            if signed {
                i32::from(i8::from_ne_bytes([b]))
            } else {
                i32::from(b)
            }
        }
        2 => {
            let arr = [
                chunk.first().copied().unwrap_or(0),
                chunk.get(1).copied().unwrap_or(0),
            ];
            if signed {
                i32::from(if big {
                    i16::from_be_bytes(arr)
                } else {
                    i16::from_le_bytes(arr)
                })
            } else {
                i32::from(if big {
                    u16::from_be_bytes(arr)
                } else {
                    u16::from_le_bytes(arr)
                })
            }
        }
        _ => {
            let arr = [
                chunk.first().copied().unwrap_or(0),
                chunk.get(1).copied().unwrap_or(0),
                chunk.get(2).copied().unwrap_or(0),
                chunk.get(3).copied().unwrap_or(0),
            ];
            if big {
                i32::from_be_bytes(arr)
            } else {
                i32::from_le_bytes(arr)
            }
        }
    }
}

/// Decodes one `4`- or `8`-byte IEEE-754 chunk into [`RDouble`], preserving `0x7ff0_0000_0000_07a2` <-> [`RDouble::NA`].
///
/// # Arguments
/// * `chunk` - Slice of length `4` or `8`.
/// * `size` - Byte width (`4` or `8`).
/// * `big` - `true` for big-endian, `false` for little-endian.
///
/// # Returns
/// Decoded [`RDouble`].
fn read_double_chunk(chunk: &[u8], size: usize, big: bool) -> RDouble {
    if size == 4 {
        let arr = [
            chunk.first().copied().unwrap_or(0),
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
            chunk.get(3).copied().unwrap_or(0),
        ];
        let bits = if big {
            u32::from_be_bytes(arr)
        } else {
            u32::from_le_bytes(arr)
        };
        if bits == F32_WIRE_NA_BITS {
            return RDouble::NA;
        }
        let f = f32::from_bits(bits);
        if f.is_nan() {
            return RDouble::NAN;
        }
        RDouble::from_f64(f64::from(f))
    } else {
        let arr = [
            chunk.first().copied().unwrap_or(0),
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
            chunk.get(3).copied().unwrap_or(0),
            chunk.get(4).copied().unwrap_or(0),
            chunk.get(5).copied().unwrap_or(0),
            chunk.get(6).copied().unwrap_or(0),
            chunk.get(7).copied().unwrap_or(0),
        ];
        let bits = if big {
            u64::from_be_bytes(arr)
        } else {
            u64::from_le_bytes(arr)
        };
        if (bits & 0x7ff0_0000_0000_0000) == 0x7ff0_0000_0000_0000 && (bits & 0xffff_ffff) == 0x07a2
        {
            RDouble::NA
        } else {
            RDouble::from_raw_bits(bits)
        }
    }
}
