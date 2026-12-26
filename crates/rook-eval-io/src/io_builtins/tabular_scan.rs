// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Delimited tabular and token-scanning builtins (`scan`, `count.fields`, `read.table`, `write.table`).

use super::read_all_text_from_file_or_text;
use rook_core::{RDouble, RInteger, RLogical};
use rook_eval_core::coerce::{to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec};
use rook_eval_core::core_types::{
    RowCount, RowNamesStorage, as_data_frame_list, build_data_frame_rval, is_data_frame,
    make_single_r_name, make_unique_vec, opt_bool_arg, opt_str_arg,
};
use rook_eval_core::value::{
    AtomicStorage, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err,
};
use rook_eval_core::vm::Vm;
use rook_rt_io::{
    ColClassSpec, ConnectionTable, CsvParseOptions, CsvWriteOptions, DelimSep, FieldEscapeMode,
    JaggedRowPolicy, ParsedField, ParsedTable, ParsedTableColumn, count_fields_in_text,
    format_delimited_cell, parse_delimited_table, scan_tokens_from_text, try_parse_r_double,
    try_parse_r_integer, try_parse_r_logical,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Evaluates `count.fields(file, sep = "", quote = "\"'", skip = 0L, blank.lines.skip = TRUE, comment.char = "#")`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Integer vector of per-record field counts.
///
/// # Errors
/// Propagates file read or `E1303` quote errors.
pub fn eval_count_fields(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let file_arg = Vm::arg_by_tag_or_pos(args, "file", 0);
    let text_arg = Vm::arg_by_tag_or_pos(args, "text", usize::MAX);
    let sep = DelimSep::from_r_str(&opt_str_arg(args, "sep", 1, "")?)?;
    let quote_chars = opt_str_arg(args, "quote", 2, "\"'")?;
    let skip = vm
        .opt_usize_arg(Vm::arg_by_tag_or_pos(args, "skip", 3), Vm::GLOBAL_ENV)?
        .unwrap_or(0);
    let blank_lines_skip = opt_bool_arg(vm, args, "blank.lines.skip", 4, true)?;
    let comment_char = opt_str_arg(args, "comment.char", 5, "#")?.chars().next();
    let content = read_all_text_from_file_or_text(vm, file_arg, text_arg)?;
    let opts = CsvParseOptions {
        sep,
        quote_chars,
        dec: '.',
        header: false,
        na_strings: vec!["NA".to_owned()],
        comment_char,
        skip,
        nrows: None,
        jagged: JaggedRowPolicy::Fill,
        blank_lines_skip,
        strip_white: false,
        escapes: FieldEscapeMode::Literal,
    };
    let ints = count_fields_in_text(&content, &opts)?
        .into_iter()
        .map(|c| RInteger::from_finite_i32(c).unwrap_or(RInteger::NA))
        .collect();
    Ok(EvalOutput::vis(RVal::int_vec(ints)))
}

/// Extracts `(CsvParseOptions, limit_tok)` from `scan(...)` call arguments.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
/// * `env_id` - Caller environment ID.
///
/// # Returns
/// `(CsvParseOptions, Option<usize>)` pair.
///
/// # Errors
/// Propagates separator or argument coercion errors.
fn parse_scan_options(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<(CsvParseOptions, Option<usize>)> {
    let mut warns = Vec::new();
    let opt_i32 = |tag: &str, pos: usize, def: i32, w: &mut Vec<&'static str>| -> i32 {
        Vm::arg_by_tag_or_pos(args, tag, pos)
            .and_then(|v| to_int_vec(v, w).ok())
            .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
            .unwrap_or(def)
    };
    let nmax_i = opt_i32("nmax", 2, -1, &mut warns);
    let n_i = opt_i32("n", 3, -1, &mut warns);
    let limit_tok = usize::try_from(n_i)
        .ok()
        .or_else(|| usize::try_from(nmax_i).ok());
    let sep_str = opt_str_arg(args, "sep", 4, "")?;
    let quote_chars = opt_str_arg(args, "quote", 5, if sep_str == "\n" { "" } else { "'\"" })?;
    let dec = opt_str_arg(args, "dec", 6, ".")?
        .chars()
        .next()
        .unwrap_or('.');
    let skip = vm
        .opt_usize_arg(Vm::arg_by_tag_or_pos(args, "skip", 7), env_id)?
        .unwrap_or(0);
    let nlines_i = opt_i32("nlines", 8, 0, &mut warns);
    let nrows = (nlines_i > 0).then(|| usize::try_from(nlines_i).unwrap_or(0));
    let na_strings = Vm::arg_by_tag_or_pos(args, "na.strings", 9)
        .map(to_chr_vec)
        .transpose()?
        .map_or_else(
            || vec!["NA".to_owned()],
            |v| v.into_iter().flatten().collect(),
        );
    let flush = opt_bool_arg(vm, args, "flush", 10, false)?;
    let fill = opt_bool_arg(vm, args, "fill", 11, false)?;
    let strip_white = opt_bool_arg(vm, args, "strip.white", 12, false)?;
    let blank_lines_skip = opt_bool_arg(vm, args, "blank.lines.skip", 14, true)?;
    let comment_char = opt_str_arg(args, "comment.char", 16, "")?.chars().next();
    let escapes = if opt_bool_arg(vm, args, "allowEscapes", 17, false)? {
        FieldEscapeMode::CStyle
    } else {
        FieldEscapeMode::Literal
    };
    Ok((
        CsvParseOptions {
            sep: DelimSep::from_r_str(&sep_str)?,
            quote_chars,
            dec,
            header: false,
            na_strings,
            comment_char,
            skip,
            nrows,
            jagged: JaggedRowPolicy::from_flags(fill, flush),
            blank_lines_skip,
            strip_white,
            escapes,
        },
        limit_tok,
    ))
}

/// Evaluates `scan(file = "", what = double(), nmax = -1L, n = -1L, sep = "", ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
/// * `env_id` - Caller environment ID.
///
/// # Returns
/// Atomic vector (or `list` when `what` is a `list`) of scanned values.
///
/// # Errors
/// Propagates file read, quote (`E1303`), or token conversion errors.
pub fn eval_scan_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let file_opt = Vm::arg_by_tag_or_pos(args, "file", 0);
    let text_opt = Vm::arg_by_tag_or_pos(args, "text", 20);
    let default_what = RVal::dbl_vec(Vec::new());
    let what = Vm::arg_by_tag_or_pos(args, "what", 1).unwrap_or(&default_what);
    let (csv_opts, limit_tok) = parse_scan_options(vm, args, env_id)?;
    let content = read_all_text_from_file_or_text(vm, file_opt, text_opt)?;

    if let RVal::List(lb) = what {
        let width = lb.elems.len().max(1);
        let tokens = scan_tokens_from_text(
            &content,
            &csv_opts,
            limit_tok.map(|r| r.saturating_mul(width)),
        )?;
        let mut cols: Vec<Vec<ParsedField>> = vec![Vec::new(); width];
        for (idx, tok) in tokens.into_iter().enumerate() {
            let _ = cols
                .get_mut(idx.checked_rem(width).unwrap_or(0))
                .map(|b| b.push(tok));
        }
        let mut out_elems = Vec::with_capacity(lb.elems.len());
        for (c_idx, proto) in lb.elems.iter().enumerate() {
            let bucket = cols.get(c_idx).map_or(&[][..], Vec::as_slice);
            out_elems.push(convert_scanned_fields(
                bucket,
                proto.typeof_str(),
                csv_opts.dec,
                &csv_opts.na_strings,
            )?);
        }
        return Ok(EvalOutput::vis(RVal::list_with_names(
            out_elems,
            lb.attrs.names.clone(),
        )));
    }

    let tokens = scan_tokens_from_text(&content, &csv_opts, limit_tok)?;
    let converted = convert_scanned_fields(
        &tokens,
        what.typeof_str(),
        csv_opts.dec,
        &csv_opts.na_strings,
    )?;
    Ok(EvalOutput::vis(converted))
}

/// Evaluates `read.table`, `read.csv`, `read.csv2`, `read.delim`, and `read.delim2`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `name` - Variant name setting default `header`, `sep`, `dec`, `quote`, `fill`, and `comment.char`.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `data.frame` [`FlowResult`].
///
/// # Errors
/// Propagates file read, `E1303` CSV syntax, or `colClasses` errors.
pub fn eval_read_table_family(
    vm: &mut Vm,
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

    let header = opt_bool_arg(vm, args, "header", 1, def_hdr)?;
    let sep = DelimSep::from_r_str(&opt_str_arg(args, "sep", 2, def_sep)?)?;
    let quote_chars = opt_str_arg(args, "quote", 3, def_quote)?;
    let dec = opt_str_arg(args, "dec", 4, def_dec)?
        .chars()
        .next()
        .unwrap_or('.');
    let na_strings = Vm::arg_by_tag_or_pos(args, "na.strings", 8)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
        .map(to_chr_vec)
        .transpose()?
        .map_or_else(
            || vec!["NA".to_owned()],
            |v| v.into_iter().flatten().collect(),
        );
    let mut col_classes = Vec::new();
    if let Some(cc_val) = Vm::arg_by_tag_or_pos(args, "colClasses", 9)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
    {
        for opt in to_chr_vec(cc_val)? {
            col_classes.push(ColClassSpec::from_r_opt(opt.as_deref())?);
        }
    }
    let mut warns = Vec::new();
    let nrows = Vm::arg_by_tag_or_pos(args, "nrows", 10)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
        .and_then(|v| to_int_vec(v, &mut warns).ok())
        .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
        .and_then(|n| usize::try_from(n).ok());
    let skip = vm
        .opt_usize_arg(Vm::arg_by_tag_or_pos(args, "skip", 11), Vm::GLOBAL_ENV)?
        .unwrap_or(0);
    let check_names = opt_bool_arg(vm, args, "check.names", 12, true)?;
    let fill = opt_bool_arg(vm, args, "fill", 13, def_fill)?;
    let strip_white = opt_bool_arg(vm, args, "strip.white", 14, false)?;
    let blank_lines_skip = opt_bool_arg(vm, args, "blank.lines.skip", 15, true)?;
    let comment_char = opt_str_arg(args, "comment.char", 16, def_comm)?
        .chars()
        .next();
    let escapes = if opt_bool_arg(vm, args, "allowEscapes", 17, false)? {
        FieldEscapeMode::CStyle
    } else {
        FieldEscapeMode::Literal
    };
    let flush = opt_bool_arg(vm, args, "flush", 18, false)?;
    let strings_as_factors = opt_bool_arg(vm, args, "stringsAsFactors", 19, false)?;

    let file_opt = Vm::arg_by_tag_or_pos(args, "file", 0);
    let text_opt = Vm::arg_by_tag_or_pos(args, "text", 23);
    let content = read_all_text_from_file_or_text(vm, file_opt, text_opt)?;
    let opts = CsvParseOptions {
        sep,
        quote_chars,
        dec,
        header,
        na_strings,
        comment_char,
        skip,
        nrows,
        jagged: JaggedRowPolicy::from_flags(fill, flush),
        blank_lines_skip,
        strip_white,
        escapes,
    };
    let parsed = parse_delimited_table(&content, &opts, &col_classes, strings_as_factors)?;
    Ok(EvalOutput::vis(build_df_from_parsed_table(
        parsed,
        args,
        check_names,
    )?))
}

/// Evaluates `write.table`, `write.csv`, and `write.csv2`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `name` - Builtin variant (`write.table`, `write.csv`, `write.csv2`).
/// * `args` - Evaluated call arguments.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// `invisible(NULL)`.
///
/// # Errors
/// Propagates coercion or output stream write errors.
pub fn eval_write_table_family(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let x_raw = Vm::arg_by_tag_or_pos(args, "x", 0)
        .cloned()
        .unwrap_or(RVal::Null);
    let df_val = if is_data_frame(&x_raw) {
        x_raw
    } else {
        vm.call_builtin("as.data.frame", vec![(None, x_raw)], env_id)?
            .value
    };
    let Some(lb) = as_data_frame_list(&df_val).cloned() else {
        return Err(rt_err("cannot coerce 'x' to a data.frame in write.table").into());
    };

    let (wopts, explicit_row_labels, write_col_names, append) =
        build_write_table_plan(vm, name, args, &lb)?;
    let nrows = RowNamesStorage::from_list_box(&lb).row_count().get();
    let rendered = render_df_delimited(
        &lb,
        nrows,
        explicit_row_labels.as_deref(),
        write_col_names,
        &wopts,
    )?;

    let file_arg = Vm::arg_by_tag_or_pos(args, "file", 1);
    let to_stdout = match file_arg {
        None | Some(RVal::MissingArg) => true,
        Some(v) if v.typeof_str() == "character" => to_chr_vec(v)
            .unwrap_or_default()
            .first()
            .and_then(Option::as_deref)
            .unwrap_or("")
            .is_empty(),
        Some(v) => vm.resolve_connection_rval(v).ok() == Some(ConnectionTable::stdout_id()),
    };
    if to_stdout {
        vm.emit_stdout_str(&rendered);
        return Ok(EvalOutput::invis(RVal::Null));
    }

    let scoped = vm.acquire_scoped_conn(
        file_arg.unwrap_or(&RVal::Null),
        if append { "a" } else { "w" },
    )?;
    let res = vm.connections.require_writable(scoped.id).and_then(|wc| {
        vm.connections
            .write_bytes(wc, rendered.as_bytes(), &mut vm.io_host)
    });
    vm.release_scoped_conn(scoped);
    res?;
    Ok(EvalOutput::invis(RVal::Null))
}

/// Extracts [`CsvWriteOptions`], optional row labels, header flag, and `append` flag for `write.table`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `name` - Builtin variant (`write.table`, `write.csv`, `write.csv2`).
/// * `args` - Evaluated call arguments.
/// * `lb` - Coerced `data.frame` [`ListBox`].
///
/// # Returns
/// `(CsvWriteOptions, Option<Vec<String>>, write_col_names, append)`.
///
/// # Errors
/// Propagates option coercion errors.
fn build_write_table_plan(
    vm: &Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    lb: &ListBox,
) -> FlowResult<(CsvWriteOptions, Option<Vec<String>>, bool, bool)> {
    let (def_sep, def_dec, def_qmethod) = match name {
        "write.csv" => (",", ".", "double"),
        "write.csv2" => (";", ",", "double"),
        _ => (" ", ".", "escape"),
    };
    let is_wt = name == "write.table";
    let append = opt_bool_arg(vm, args, "append", 2, false)?;
    let quote_strings = opt_bool_arg(vm, args, "quote", 3, true)?;
    let sep = if is_wt {
        opt_str_arg(args, "sep", 4, def_sep)?
    } else {
        def_sep.to_owned()
    };
    let eol = opt_str_arg(args, "eol", 5, "\n")?;
    let na_str = opt_str_arg(args, "na", 6, "NA")?;
    let dec_s = if is_wt {
        opt_str_arg(args, "dec", 7, def_dec)?
    } else {
        def_dec.to_owned()
    };
    let qmethod = if is_wt {
        opt_str_arg(args, "qmethod", 10, def_qmethod)?
    } else {
        def_qmethod.to_owned()
    };

    let rn_storage = RowNamesStorage::from_list_box(lb);
    let write_row_names = match Vm::arg_by_tag_or_pos(args, "row.names", 8) {
        None | Some(RVal::MissingArg) => true,
        Some(v) if v.typeof_str() == "logical" => vm.eval_scalar_cond(v)?,
        Some(_) => true,
    };
    let explicit_row_labels = if !write_row_names {
        None
    } else if let Some(rv) =
        Vm::arg_by_tag_or_pos(args, "row.names", 8).filter(|v| v.typeof_str() == "character")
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

    let (write_col_names, blank_corner_header) = match Vm::arg_by_tag_or_pos(args, "col.names", 9) {
        None | Some(RVal::MissingArg) => (true, !is_wt && write_row_names),
        Some(v) if v.typeof_str() == "logical" => {
            match to_lgl_vec(v)
                .unwrap_or_default()
                .first()
                .copied()
                .unwrap_or(RLogical::True)
            {
                RLogical::Na => (true, write_row_names),
                RLogical::True => (true, !is_wt && write_row_names),
                RLogical::False => (false, false),
            }
        }
        Some(_) => (true, false),
    };
    let wopts = CsvWriteOptions {
        sep,
        eol,
        na_str,
        dec: dec_s.chars().next().unwrap_or('.'),
        quote_strings,
        qmethod_double: qmethod != "escape",
        blank_corner_header,
    };
    Ok((wopts, explicit_row_labels, write_col_names, append))
}

/// Converts scanned [`ParsedField`] tokens into an atomic [`RVal`] matching `target_typeof`.
///
/// # Arguments
/// * `fields` - Scanned field tokens.
/// * `target_typeof` - Prototype `typeof(what)`.
/// * `dec` - Decimal separator character.
/// * `na_strings` - Active `na.strings` tokens.
///
/// # Returns
/// Converted [`RVal`].
///
/// # Errors
/// Returns runtime error if a non-`NA` token fails parsing for `target_typeof`.
fn convert_scanned_fields(
    fields: &[ParsedField],
    target_typeof: &str,
    dec: char,
    na_strings: &[String],
) -> FlowResult<RVal> {
    let is_na = |f: &ParsedField| -> bool {
        na_strings
            .iter()
            .any(|na| (!f.was_quoted || !na.is_empty()) && na == &f.text)
    };
    match target_typeof {
        "character" => Ok(RVal::chr_vec(
            fields
                .iter()
                .map(|f| (!is_na(f)).then(|| f.text.clone()))
                .collect(),
        )),
        "logical" => fields
            .iter()
            .map(|f| {
                if is_na(f) || f.text.is_empty() {
                    Ok(RLogical::Na)
                } else {
                    try_parse_r_logical(&f.text).ok_or_else(|| {
                        rt_err(format!("scan() expected 'a logical', got '{}'", f.text)).into()
                    })
                }
            })
            .collect::<FlowResult<Vec<_>>>()
            .map(RVal::lgl_vec),
        "integer" => fields
            .iter()
            .map(|f| {
                if is_na(f) || f.text.is_empty() {
                    Ok(RInteger::NA)
                } else {
                    try_parse_r_integer(&f.text).ok_or_else(|| {
                        rt_err(format!("scan() expected 'an integer', got '{}'", f.text)).into()
                    })
                }
            })
            .collect::<FlowResult<Vec<_>>>()
            .map(RVal::int_vec),
        "raw" => fields
            .iter()
            .map(|f| {
                u8::from_str_radix(f.text.trim(), 16).map_err(|_| {
                    rt_err(format!("scan() expected 'a raw', got '{}'", f.text)).into()
                })
            })
            .collect::<FlowResult<Vec<_>>>()
            .map(RVal::raw_vec),
        _ => fields
            .iter()
            .map(|f| {
                if is_na(f) || f.text.is_empty() {
                    Ok(RDouble::NA)
                } else {
                    try_parse_r_double(&f.text, dec).ok_or_else(|| {
                        rt_err(format!("scan() expected 'a real', got '{}'", f.text)).into()
                    })
                }
            })
            .collect::<FlowResult<Vec<_>>>()
            .map(RVal::dbl_vec),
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
        let cleaned = col_names
            .into_iter()
            .map(|s| make_single_r_name(Some(&s), true))
            .collect();
        col_names = make_unique_vec(cleaned, ".");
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

    let mut formatted_cols = Vec::with_capacity(ncols);
    for col in &lb.elems {
        formatted_cols.push(format_column_cells_for_csv(col, opts.dec)?);
    }
    for r in 0..nrows {
        let mut row_cells = Vec::with_capacity(ncols.saturating_add(1));
        if let Some(rns) = row_names {
            row_cells.push(format_delimited_cell(
                rns.get(r).map_or("", String::as_str),
                true,
                opts,
            ));
        }
        for fcol in &formatted_cols {
            let (cell_opt, is_str) = fcol.get(r).cloned().unwrap_or((None, false));
            row_cells.push(cell_opt.map_or_else(
                || opts.na_str.clone(),
                |txt| format_delimited_cell(&txt, is_str, opts),
            ));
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
    let is_factor = col
        .attrs()
        .and_then(|a| a.class.as_ref())
        .is_some_and(|c| c.iter().any(|s| s == "factor"));
    if is_factor {
        return Ok(to_chr_vec(col)
            .unwrap_or_default()
            .into_iter()
            .map(|o| (o, true))
            .collect());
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
            .map(|d| format_double_csv_cell(d, dec))
            .collect()),
        _ => Ok(to_chr_vec(col)?.into_iter().map(|o| (o, true)).collect()),
    }
}

/// Formats one [`RDouble`] cell for `write.table` / `write.csv` respecting `dec`.
///
/// # Arguments
/// * `d` - [`RDouble`] value.
/// * `dec` - Decimal separator character.
///
/// # Returns
/// `(optional_cell_text, should_quote)`.
fn format_double_csv_cell(d: RDouble, dec: char) -> (Option<String>, bool) {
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
        } else if dec == '.' {
            format!("{f}")
        } else {
            format!("{f}").replace('.', &dec.to_string())
        };
        (Some(s), false)
    }
}
