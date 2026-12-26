// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unit and branch-coverage tests for `rook_rt_io::csv_table`.

use rook_core::{RDouble, RInteger, RLogical};
use rook_error::{RookError, RookResult, ensure};
use rook_rt_io::{
    ColClassSpec, CsvParseOptions, CsvWriteOptions, DelimSep, FieldEscapeMode, JaggedRowPolicy,
    ParsedTableColumn, count_fields_in_text, format_delimited_cell, parse_delimited_table,
    scan_tokens_from_text, tokenize_delimited_records, try_parse_r_double, try_parse_r_integer,
    try_parse_r_logical, unescape_c_field,
};

/// Tests `DelimSep`, `JaggedRowPolicy`, `ColClassSpec`, `unescape_c_field`, and scalar R parsers.
#[test]
fn csv_options_unescape_and_scalar_parsers_cover_all_branches() -> RookResult<()> {
    ensure(
        DelimSep::from_r_str("")? == DelimSep::Whitespace
            && DelimSep::from_r_str(",")? == DelimSep::Char(',')
            && DelimSep::from_r_str("ab").is_err(),
        "DelimSep::from_r_str",
    )?;
    ensure(
        !JaggedRowPolicy::from_flags(false, false).has_fill()
            && !JaggedRowPolicy::from_flags(false, false).has_flush()
            && JaggedRowPolicy::from_flags(true, false).has_fill()
            && JaggedRowPolicy::from_flags(false, true).has_flush()
            && JaggedRowPolicy::from_flags(true, true).has_fill()
            && JaggedRowPolicy::from_flags(true, true).has_flush(),
        "JaggedRowPolicy flags",
    )?;
    ensure(
        ColClassSpec::from_r_opt(None)? == ColClassSpec::Auto
            && ColClassSpec::from_r_opt(Some("NA"))? == ColClassSpec::Auto
            && ColClassSpec::from_r_opt(Some("NULL"))? == ColClassSpec::Drop
            && ColClassSpec::from_r_opt(Some("logical"))? == ColClassSpec::Logical
            && ColClassSpec::from_r_opt(Some("integer"))? == ColClassSpec::Integer
            && ColClassSpec::from_r_opt(Some("numeric"))? == ColClassSpec::Double
            && ColClassSpec::from_r_opt(Some("character"))? == ColClassSpec::Character
            && ColClassSpec::from_r_opt(Some("factor"))? == ColClassSpec::Factor
            && ColClassSpec::from_r_opt(Some("complex")).is_err(),
        "ColClassSpec::from_r_opt",
    )?;
    ensure(
        unescape_c_field("a\\nb\\rc\\td\\\\e\\xf\\") == "a\nb\rc\td\\e\\xf\\",
        "unescape_c_field",
    )?;
    ensure(
        try_parse_r_logical("TRUE") == Some(RLogical::True)
            && try_parse_r_logical("F") == Some(RLogical::False)
            && try_parse_r_logical("maybe").is_none()
            && try_parse_r_integer("42L") == RInteger::from_finite_i32(42)
            && try_parse_r_integer("-2147483648").is_none()
            && try_parse_r_double("", '.').is_none()
            && try_parse_r_double("Inf", '.').is_some()
            && try_parse_r_double("-Inf", '.').is_some()
            && try_parse_r_double("NaN", '.').is_some_and(RDouble::is_nan_not_na)
            && try_parse_r_double("1,25", '.').is_none()
            && try_parse_r_double("1.25", ',').is_none()
            && try_parse_r_double("1,25", ',') == Some(RDouble::from_f64(1.25)),
        "scalar CSV parsers",
    )?;
    Ok(())
}

/// Tests multi-line quotes, `count.fields`, automatic type inference, `stringsAsFactors`, and `scan`.
#[test]
fn csv_multiline_type_inference_factors_and_scan_cover_branches() -> RookResult<()> {
    let mut opts = CsvParseOptions {
        skip: 1,
        comment_char: Some('#'),
        strip_white: true,
        escapes: FieldEscapeMode::CStyle,
        ..CsvParseOptions::default()
    };
    let csv_text = concat!(
        "skip_me\r\n",
        "lgl,int,dbl,chr,empty_col\r\n\r\n",
        "TRUE, 10 , 2.5 ,\"hello \"\"world\"\"\nline2\",NA # trailing comment\n",
        "FALSE,NA,NaN,plain\\tval,\n",
    );
    let counts = count_fields_in_text(csv_text, &opts)?;
    ensure(counts == vec![5, 5, 5], "count_fields_in_text")?;

    let table = parse_delimited_table(csv_text, &opts, &[], false)?;
    ensure(
        table.row_count == 2
            && table.col_names == vec!["lgl", "int", "dbl", "chr", "empty_col"]
            && matches!(table.columns.first(), Some(ParsedTableColumn::Logical(_)))
            && matches!(table.columns.get(1), Some(ParsedTableColumn::Integer(_)))
            && matches!(table.columns.get(2), Some(ParsedTableColumn::Double(_)))
            && matches!(table.columns.get(3), Some(ParsedTableColumn::Character(_)))
            && matches!(table.columns.get(4), Some(ParsedTableColumn::Logical(_))),
        "automatic type inference failed",
    )?;

    let fac_table = parse_delimited_table("x\nb\na\nNA\n", &CsvParseOptions::default(), &[], true)?;
    ensure(
        matches!(
            fac_table.columns.first(),
            Some(ParsedTableColumn::Factor { .. })
        ),
        "stringsAsFactors = TRUE",
    )?;
    opts.skip = 99;
    ensure(
        parse_delimited_table("a,b\n1,2", &opts, &[], false)?.row_count == 0,
        "skip > lines",
    )?;

    let ws_opts = CsvParseOptions {
        sep: DelimSep::Whitespace,
        header: false,
        jagged: JaggedRowPolicy::Flush,
        nrows: Some(2),
        ..CsvParseOptions::default()
    };
    let scanned = scan_tokens_from_text("  10\t20  \n 30 40 50 \n 60 70", &ws_opts, Some(3))?;
    let ws_tbl = parse_delimited_table(
        "1 2\n3 4 5\n",
        &ws_opts,
        &[ColClassSpec::Drop, ColClassSpec::Factor],
        false,
    )?;
    ensure(
        scanned.len() == 3 && ws_tbl.columns.len() == 1 && ws_tbl.col_names == vec!["V2"],
        "scan_tokens_from_text & Drop + Factor colClasses",
    )?;
    Ok(())
}

/// Tests whitespace-only/comment-to-EOF tokenization and `blank_lines_skip` edge cases.
#[test]
fn csv_edge_whitespace_and_comment_eof_tokenization_cover_branches() -> RookResult<()> {
    let ws_only_eof = tokenize_delimited_records(
        "\t   ",
        &CsvParseOptions {
            sep: DelimSep::Whitespace,
            ..CsvParseOptions::default()
        },
    )?;
    ensure(
        ws_only_eof.is_empty()
            && count_fields_in_text("a,\"unterm", &CsvParseOptions::default()).is_err()
            && scan_tokens_from_text("a,\"unterm", &CsvParseOptions::default(), None).is_err()
            && parse_delimited_table("a,\"unterm", &CsvParseOptions::default(), &[], false)
                .is_err(),
        "ws_only_eof & unterminated quote propagation",
    )?;

    let ws_edge = tokenize_delimited_records(
        "\t   \n\t1 2   ",
        &CsvParseOptions {
            sep: DelimSep::Whitespace,
            ..CsvParseOptions::default()
        },
    )?;
    let comma_eof = tokenize_delimited_records(
        "1,\n2,#eof",
        &CsvParseOptions {
            comment_char: Some('#'),
            ..CsvParseOptions::default()
        },
    )?;
    let trailing_comma_eof = tokenize_delimited_records(
        "1,",
        &CsvParseOptions {
            quote_chars: String::new(),
            blank_lines_skip: false,
            ..CsvParseOptions::default()
        },
    )?;
    let comment_only_eof = tokenize_delimited_records(
        "\n\"\"\n   \n#only_comment",
        &CsvParseOptions {
            comment_char: Some('#'),
            blank_lines_skip: false,
            ..CsvParseOptions::default()
        },
    )?;
    ensure(
        ws_edge.len() == 1
            && comma_eof.len() == 2
            && trailing_comma_eof.len() == 1
            && comment_only_eof.len() == 4,
        "comma/comment/blank_lines_skip edge tokenization",
    )?;
    Ok(())
}

/// Tests `scan_tokens_from_text` mid-row `nmax` cutoff and jagged `Fill` column name synthesis.
#[test]
fn csv_scan_mid_row_nmax_and_jagged_fill_headers_cover_branches() -> RookResult<()> {
    let scan_mid_row = scan_tokens_from_text(
        "1 2 3\n4 5",
        &CsvParseOptions {
            sep: DelimSep::Whitespace,
            header: false,
            ..CsvParseOptions::default()
        },
        Some(2),
    )?;
    let fill_no_hdr = parse_delimited_table(
        "1,2\n1,2,3\n",
        &CsvParseOptions {
            header: false,
            jagged: JaggedRowPolicy::Fill,
            ..CsvParseOptions::default()
        },
        &[],
        false,
    )?;
    let fill_wider_hdr = parse_delimited_table(
        "a\n1,2\n",
        &CsvParseOptions {
            header: true,
            jagged: JaggedRowPolicy::Fill,
            ..CsvParseOptions::default()
        },
        &[],
        false,
    )?;
    ensure(
        scan_mid_row.len() == 2
            && fill_no_hdr.col_names == vec!["V1", "V2", "V3"]
            && fill_wider_hdr.col_names == vec!["a", "V2"],
        "scan mid-row nmax & jagged Fill column synthesis",
    )?;
    Ok(())
}

/// Tests empty-cell `NA` handling, `Strict` `E1303` errors, explicit `colClasses`, and cell writer.
#[test]
fn csv_empty_cells_strict_errors_and_cell_writer_cover_branches() -> RookResult<()> {
    let empty_na_opts = CsvParseOptions {
        na_strings: vec![String::new(), "NA".to_owned()],
        ..CsvParseOptions::default()
    };
    let empty_auto = parse_delimited_table(
        "l,i,d,q\nTRUE,10,1.5,\"\"\n,,,\"x\"\n",
        &CsvParseOptions::default(),
        &[],
        false,
    )?;
    let empty_explicit = parse_delimited_table(
        "l,i,d,q\nTRUE,10,1.5,\"\"\n,,,\"x\"\n",
        &empty_na_opts,
        &[
            ColClassSpec::Logical,
            ColClassSpec::Integer,
            ColClassSpec::Double,
            ColClassSpec::Character,
        ],
        false,
    )?;
    let empty_explicit_raw = parse_delimited_table(
        "l,i,d\n,,\nTRUE,1,2.5\n",
        &CsvParseOptions::default(),
        &[
            ColClassSpec::Logical,
            ColClassSpec::Integer,
            ColClassSpec::Double,
        ],
        false,
    )?;
    ensure(
        empty_auto.row_count == 2
            && empty_explicit.row_count == 2
            && empty_explicit_raw.row_count == 2,
        "empty cell Auto & explicit colClasses inference",
    )?;

    let strict_opts = CsvParseOptions {
        header: true,
        jagged: JaggedRowPolicy::Strict,
        ..CsvParseOptions::default()
    };
    ensure(
        matches!(
            tokenize_delimited_records("a,\"unterminated", &strict_opts),
            Err(RookError::CsvMalformedRecord { .. })
        ) && matches!(
            parse_delimited_table("a,b\n1\n", &strict_opts, &[], false),
            Err(RookError::CsvMalformedRecord { .. })
        ) && matches!(
            parse_delimited_table("a\n1,2\n", &strict_opts, &[], false),
            Err(RookError::CsvMalformedRecord { .. })
        ) && parse_delimited_table("a\nbad\n", &strict_opts, &[ColClassSpec::Logical], false)
            .is_err()
            && parse_delimited_table("a\nbad\n", &strict_opts, &[ColClassSpec::Integer], false)
                .is_err()
            && parse_delimited_table("a\nbad\n", &strict_opts, &[ColClassSpec::Double], false)
                .is_err(),
        "CSV E1303 and colClasses error branches",
    )?;

    let w_double = CsvWriteOptions {
        sep: ",".to_owned(),
        eol: "\n".to_owned(),
        na_str: "NA".to_owned(),
        dec: '.',
        quote_strings: true,
        qmethod_double: true,
        blank_corner_header: false,
    };
    let mut w_esc = w_double.clone();
    w_esc.qmethod_double = false;
    let mut w_noq = w_double.clone();
    w_noq.quote_strings = false;
    ensure(
        scan_tokens_from_text("a,b", &CsvParseOptions::default(), None)?.len() == 2
            && format_delimited_cell("a\"b\\c", true, &w_double) == "\"a\"\"b\\c\""
            && format_delimited_cell("a\"b\\c", true, &w_esc) == "\"a\\\"b\\\\c\""
            && format_delimited_cell("plain", true, &w_noq) == "plain"
            && format_delimited_cell("123", false, &w_double) == "123",
        "scan_tokens_from_text nmax and format_delimited_cell",
    )?;
    Ok(())
}
