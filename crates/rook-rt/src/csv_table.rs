// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room `RFC-4180` and R delimited tabular (`CSV`/`TSV`) codec (`rook-rt::csv_table`).
//!
//! Provides `read.table`/`read.csv` tokenization, `scan`/`count.fields`, column type inference, and writing.

use rook_core::{RDouble, RInteger, RLogical};
use rook_error::{RookError, RookResult};

/// Field delimiter discipline for `read.table`, `read.csv`, `scan`, and `count.fields`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DelimSep {
    /// Default whitespace runs (`' '` and `'\t'`) when `sep == ""`.
    Whitespace,
    /// Explicit single-character delimiter (`','`, `';'`, `'\t'`, etc.).
    Char(
        /// Delimiter character.
        char,
    ),
}

impl DelimSep {
    /// Parses an R `sep` string (`""` -> [`Self::Whitespace`], single char -> [`Self::Char`]).
    ///
    /// # Arguments
    /// * `sep` - User-supplied `sep` string.
    ///
    /// # Returns
    /// Validated [`DelimSep`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `sep` contains more than one Unicode scalar.
    pub fn from_r_str(sep: &str) -> RookResult<Self> {
        if sep.is_empty() {
            return Ok(Self::Whitespace);
        }
        let mut chars = sep.chars();
        let first = chars.next().unwrap_or(',');
        if chars.next().is_some() {
            return Err(RookError::Runtime {
                message: "invalid 'sep' value: must be one character or \"\"".to_owned(),
                span: None,
            });
        }
        Ok(Self::Char(first))
    }
}

/// Policy for handling rows with fewer or more fields than the header/first record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JaggedRowPolicy {
    /// Reject rows with mismatched field counts via [`RookError::CsvMalformedRecord`] (`E1303`).
    Strict,
    /// Pad short rows with `NA` and expand columns (`fill = TRUE`).
    Fill,
    /// Discard trailing extra fields (`flush = TRUE`).
    Flush,
    /// Both pad short rows and discard/accept extra fields (`fill = TRUE, flush = TRUE`).
    FillAndFlush,
}

impl JaggedRowPolicy {
    /// Constructs a [`JaggedRowPolicy`] from R `fill` and `flush` flags.
    ///
    /// # Arguments
    /// * `fill` - Whether `fill = TRUE`.
    /// * `flush` - Whether `flush = TRUE`.
    ///
    /// # Returns
    /// Corresponding [`JaggedRowPolicy`].
    #[must_use]
    pub const fn from_flags(fill: bool, flush: bool) -> Self {
        match (fill, flush) {
            (false, false) => Self::Strict,
            (true, false) => Self::Fill,
            (false, true) => Self::Flush,
            (true, true) => Self::FillAndFlush,
        }
    }

    /// Returns `true` when short rows are padded (`fill = TRUE`).
    ///
    /// # Returns
    /// `true` if `Fill` or `FillAndFlush`.
    #[must_use]
    pub const fn has_fill(self) -> bool {
        matches!(self, Self::Fill | Self::FillAndFlush)
    }

    /// Returns `true` when extra trailing fields are flushed (`flush = TRUE`).
    ///
    /// # Returns
    /// `true` if `Flush` or `FillAndFlush`.
    #[must_use]
    pub const fn has_flush(self) -> bool {
        matches!(self, Self::Flush | Self::FillAndFlush)
    }
}

/// Escape expansion mode for delimited fields (`allowEscapes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FieldEscapeMode {
    /// Preserve backslash sequences verbatim (`allowEscapes = FALSE`).
    Literal,
    /// Expand `\n`, `\r`, `\t`, `\\` C-style escapes (`allowEscapes = TRUE`).
    CStyle,
}

/// Configuration options controlling delimited record tokenization.
#[derive(Debug, Clone)]
pub struct CsvParseOptions {
    /// Field separator (`Whitespace` or explicit character).
    pub sep: DelimSep,
    /// Active quote characters (`"\""` or `"\"'"`, empty to disable quoting).
    pub quote_chars: String,
    /// Decimal point character (`'.'` or `','`).
    pub dec: char,
    /// Whether the first logical record supplies column names.
    pub header: bool,
    /// Tokens mapped to `NA` (`vec!["NA"]` by default).
    pub na_strings: Vec<String>,
    /// Optional unquoted comment-line initiator (`Some('#')` or `None`).
    pub comment_char: Option<char>,
    /// Physical lines skipped from the top of the input before parsing.
    pub skip: usize,
    /// Optional cap on data rows read (excluding header).
    pub nrows: Option<usize>,
    /// Short/long row policy (`fill` and `flush`).
    pub jagged: JaggedRowPolicy,
    /// Ignore blank unquoted records.
    pub blank_lines_skip: bool,
    /// Trim unquoted leading/trailing horizontal whitespace from fields.
    pub strip_white: bool,
    /// Backslash escape handling (`allowEscapes`).
    pub escapes: FieldEscapeMode,
}

impl Default for CsvParseOptions {
    /// Returns standard R `read.csv` defaults (`sep = ','`, `header = true`, `fill = true`).
    ///
    /// # Returns
    /// Default [`CsvParseOptions`].
    fn default() -> Self {
        Self {
            sep: DelimSep::Char(','),
            quote_chars: "\"".to_owned(),
            dec: '.',
            header: true,
            na_strings: vec!["NA".to_owned()],
            comment_char: None,
            skip: 0,
            nrows: None,
            jagged: JaggedRowPolicy::Fill,
            blank_lines_skip: true,
            strip_white: false,
            escapes: FieldEscapeMode::Literal,
        }
    }
}

/// Explicit or automatic target storage class for a parsed tabular column (`colClasses`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColClassSpec {
    /// Automatically infer `logical` -> `integer` -> `double` -> `character` (`stringsAsFactors = FALSE`).
    Auto,
    /// Omit column from the resulting `data.frame` (`"NULL"`).
    Drop,
    /// Force `logical` vector.
    Logical,
    /// Force `integer` vector.
    Integer,
    /// Force `double` (`numeric`) vector.
    Double,
    /// Force `character` vector.
    Character,
    /// Force `factor` column (only when explicitly requested via `colClasses = "factor"` or `stringsAsFactors = TRUE`).
    Factor,
}

impl ColClassSpec {
    /// Parses an R `colClasses` element (`NA` / `""` -> `Auto`, `"NULL"` -> `Drop`, etc.).
    ///
    /// # Arguments
    /// * `spec` - Optional R class label (`None` for `NA_character_`).
    ///
    /// # Returns
    /// Parsed [`ColClassSpec`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `spec` names an unsupported column class.
    pub fn from_r_opt(spec: Option<&str>) -> RookResult<Self> {
        match spec.map(str::trim) {
            None | Some("" | "NA") => Ok(Self::Auto),
            Some("NULL") => Ok(Self::Drop),
            Some("logical") => Ok(Self::Logical),
            Some("integer") => Ok(Self::Integer),
            Some("numeric" | "double") => Ok(Self::Double),
            Some("character") => Ok(Self::Character),
            Some("factor") => Ok(Self::Factor),
            Some(other) => Err(RookError::Runtime {
                message: format!("unsupported colClasses entry '{other}'"),
                span: None,
            }),
        }
    }
}

/// Typed column payload produced by [`parse_delimited_table`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedTableColumn {
    /// Three-valued logical column.
    Logical(
        /// Column values.
        Vec<RLogical>,
    ),
    /// Signed 32-bit integer column.
    Integer(
        /// Column values.
        Vec<RInteger>,
    ),
    /// IEEE-754 double column.
    Double(
        /// Column values.
        Vec<RDouble>,
    ),
    /// UTF-8 character column (`None` = `NA_character_`).
    Character(
        /// Column values.
        Vec<Option<String>>,
    ),
    /// Factor column (`1`-based codes + sorted unique levels).
    Factor {
        /// `1`-based integer level codes (`RInteger::NA` for missing).
        codes: Vec<RInteger>,
        /// Sorted unique factor level strings.
        levels: Vec<String>,
    },
}

/// Complete parsed tabular dataset returned by [`parse_delimited_table`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTable {
    /// Raw or header-supplied column names (`V1`, `V2`, ... when `header = false`).
    pub col_names: Vec<String>,
    /// Typed column vectors (all of length `row_count`).
    pub columns: Vec<ParsedTableColumn>,
    /// Number of data rows.
    pub row_count: usize,
}

/// Tokenized field carrying its text and whether it was enclosed in quotes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedField {
    /// Unescaped field text.
    pub text: String,
    /// `true` if the field was wrapped in quotes (preventing `na.strings` match on `""` or whitespace trimming).
    pub was_quoted: bool,
}

/// Expands `\n`, `\r`, `\t`, and `\\` C-style escapes when `allowEscapes = TRUE`.
///
/// # Arguments
/// * `raw` - Raw field text.
///
/// # Returns
/// Unescaped `String`.
#[must_use]
pub fn unescape_c_field(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('\\') | None => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Tokenizes `input` into logical multi-line records of [`ParsedField`]s paired with 1-based starting line numbers.
///
/// Handles `RFC-4180` doubled quotes (`""`), multi-line quoted fields, `comment.char`, `skip`, and `blank.lines.skip`.
///
/// # Arguments
/// * `input` - Full UTF-8 text stream.
/// * `opts` - [`CsvParseOptions`] governing separator, quotes, skip, and comments.
///
/// # Returns
/// Vector of `(line_1, fields)` records.
///
/// # Errors
/// Returns [`RookError::CsvMalformedRecord`] (`E1303`) if a quoted field reaches EOF without closing.
#[allow(clippy::too_many_lines)]
pub fn tokenize_delimited_records(
    input: &str,
    opts: &CsvParseOptions,
) -> RookResult<Vec<(u64, Vec<ParsedField>)>> {
    // Skip `opts.skip` physical lines first.
    let mut rest = input;
    let mut line_num: u64 = 1;
    for _ in 0..opts.skip {
        match rest.find('\n') {
            Some(idx) => {
                rest = rest.get(idx.saturating_add(1)..).unwrap_or("");
                line_num = line_num.saturating_add(1);
            }
            None => return Ok(Vec::new()),
        }
    }

    let chars: Vec<char> = rest.chars().collect();
    let mut pos: usize = 0;
    let mut records: Vec<(u64, Vec<ParsedField>)> = Vec::new();

    while pos < chars.len() {
        let rec_line = line_num;
        let mut fields: Vec<ParsedField> = Vec::new();
        let mut cur = String::new();
        let mut cur_quoted = false;
        let mut field_started = false;
        let mut after_delim = false;

        if opts.sep == DelimSep::Whitespace {
            while let Some(&c) = chars.get(pos) {
                if c == ' ' || c == '\t' {
                    pos = pos.saturating_add(1);
                } else {
                    break;
                }
            }
        }

        loop {
            let Some(&ch) = chars.get(pos) else {
                if field_started || after_delim {
                    fields.push(finalize_field(cur, cur_quoted, opts));
                }
                break;
            };

            if ch == '\r' {
                pos = pos.saturating_add(1);
                continue;
            }
            if ch == '\n' {
                pos = pos.saturating_add(1);
                line_num = line_num.saturating_add(1);
                if field_started || after_delim || opts.sep != DelimSep::Whitespace {
                    fields.push(finalize_field(cur, cur_quoted, opts));
                }
                break;
            }
            if !field_started && !opts.quote_chars.is_empty() && opts.quote_chars.contains(ch) {
                let q = ch;
                cur_quoted = true;
                field_started = true;
                after_delim = false;
                pos = pos.saturating_add(1);
                loop {
                    let Some(&qc) = chars.get(pos) else {
                        return Err(RookError::CsvMalformedRecord {
                            line: rec_line,
                            detail: format!("unterminated quoted string opened with '{q}'"),
                        });
                    };
                    if qc == '\n' {
                        line_num = line_num.saturating_add(1);
                    }
                    if qc == q {
                        if chars.get(pos.saturating_add(1)) == Some(&q) {
                            cur.push(q);
                            pos = pos.saturating_add(2);
                            continue;
                        }
                        pos = pos.saturating_add(1);
                        break;
                    }
                    cur.push(qc);
                    pos = pos.saturating_add(1);
                }
                continue;
            }
            if Some(ch) == opts.comment_char {
                if field_started || after_delim {
                    fields.push(finalize_field(cur, cur_quoted, opts));
                }
                while let Some(&cc) = chars.get(pos) {
                    pos = pos.saturating_add(1);
                    if cc == '\n' {
                        line_num = line_num.saturating_add(1);
                        break;
                    }
                }
                break;
            }

            match opts.sep {
                DelimSep::Char(d) if ch == d => {
                    fields.push(finalize_field(core::mem::take(&mut cur), cur_quoted, opts));
                    cur_quoted = false;
                    field_started = false;
                    after_delim = true;
                    pos = pos.saturating_add(1);
                }
                DelimSep::Whitespace if ch == ' ' || ch == '\t' => {
                    fields.push(finalize_field(core::mem::take(&mut cur), cur_quoted, opts));
                    cur_quoted = false;
                    field_started = false;
                    after_delim = false;
                    while let Some(&ws) = chars.get(pos) {
                        if ws == ' ' || ws == '\t' {
                            pos = pos.saturating_add(1);
                        } else {
                            break;
                        }
                    }
                }
                DelimSep::Char(_) | DelimSep::Whitespace => {
                    field_started = true;
                    after_delim = false;
                    cur.push(ch);
                    pos = pos.saturating_add(1);
                }
            }
        }

        let is_blank = fields.is_empty()
            || (fields.len() == 1
                && !fields.first().is_some_and(|f| f.was_quoted)
                && fields.first().is_some_and(|f| f.text.trim().is_empty()));
        if is_blank && opts.blank_lines_skip {
            continue;
        }
        records.push((rec_line, fields));
    }

    Ok(records)
}

/// Applies `strip_white` and `allow_escapes` post-processing to a completed field token.
///
/// # Arguments
/// * `raw` - Collected character buffer.
/// * `was_quoted` - Whether the token was quoted.
/// * `opts` - Active [`CsvParseOptions`].
///
/// # Returns
/// Finalized [`ParsedField`].
fn finalize_field(raw: String, was_quoted: bool, opts: &CsvParseOptions) -> ParsedField {
    let trimmed = if !was_quoted && opts.strip_white {
        raw.trim_matches(|c| c == ' ' || c == '\t').to_owned()
    } else {
        raw
    };
    let text = if opts.escapes == FieldEscapeMode::CStyle {
        unescape_c_field(&trimmed)
    } else {
        trimmed
    };
    ParsedField { text, was_quoted }
}

/// Counts fields per non-skipped record (`count.fields`).
///
/// # Arguments
/// * `input` - Full UTF-8 text stream.
/// * `opts` - [`CsvParseOptions`].
///
/// # Returns
/// Vector of per-record field counts.
///
/// # Errors
/// Propagates [`RookError::CsvMalformedRecord`] (`E1303`) on unterminated quotes.
pub fn count_fields_in_text(input: &str, opts: &CsvParseOptions) -> RookResult<Vec<i32>> {
    let recs = tokenize_delimited_records(input, opts)?;
    Ok(recs
        .into_iter()
        .map(|(_, f)| i32::try_from(f.len()).unwrap_or(0))
        .collect())
}

/// Flattens tokenized records into sequential scalar tokens for `scan()`.
///
/// # Arguments
/// * `input` - Full UTF-8 text stream.
/// * `opts` - [`CsvParseOptions`] (`nlines` passed via `opts.nrows`).
/// * `nmax` - Optional maximum token count.
///
/// # Returns
/// Vector of [`ParsedField`] tokens.
///
/// # Errors
/// Propagates [`RookError::CsvMalformedRecord`] (`E1303`) on unterminated quotes.
pub fn scan_tokens_from_text(
    input: &str,
    opts: &CsvParseOptions,
    nmax: Option<usize>,
) -> RookResult<Vec<ParsedField>> {
    let recs = tokenize_delimited_records(input, opts)?;
    let max_recs = opts.nrows.unwrap_or(recs.len());
    let mut out = Vec::new();
    for (_, row) in recs.into_iter().take(max_recs) {
        for field in row {
            if nmax.is_some_and(|lim| out.len() >= lim) {
                return Ok(out);
            }
            out.push(field);
        }
    }
    Ok(out)
}

/// Parses a full delimited table (`read.table`, `read.csv`, `read.csv2`, `read.delim`, `read.delim2`).
///
/// # Arguments
/// * `input` - UTF-8 delimited text.
/// * `opts` - [`CsvParseOptions`].
/// * `col_classes` - Optional per-column [`ColClassSpec`] slice (recycled or matched when non-empty).
/// * `strings_as_factors` - Default string policy (`false` in R 4.x!).
///
/// # Returns
/// Typed [`ParsedTable`].
///
/// # Errors
/// Returns [`RookError::CsvMalformedRecord`] (`E1303`) on unterminated quotes or jagged rows when `!opts.jagged.has_fill()`,
/// or [`RookError::Runtime`] if explicit `colClasses` coercion fails.
pub fn parse_delimited_table(
    input: &str,
    opts: &CsvParseOptions,
    col_classes: &[ColClassSpec],
    strings_as_factors: bool,
) -> RookResult<ParsedTable> {
    let mut recs = tokenize_delimited_records(input, opts)?;
    if recs.is_empty() {
        return Ok(ParsedTable {
            col_names: Vec::new(),
            columns: Vec::new(),
            row_count: 0,
        });
    }

    let raw_headers: Option<Vec<String>> = if opts.header {
        let (_, hdr_fields) = recs.remove(0);
        Some(hdr_fields.into_iter().map(|f| f.text).collect())
    } else {
        None
    };

    if let Some(limit) = opts.nrows {
        recs.truncate(limit);
    }

    let fill = opts.jagged.has_fill();
    let flush = opts.jagged.has_flush();
    let max_row_w = recs.iter().map(|(_, r)| r.len()).max();
    let ncols = raw_headers.as_ref().map_or_else(
        || {
            if fill {
                max_row_w.unwrap_or(0)
            } else {
                recs.first().map_or(0, |(_, r)| r.len())
            }
        },
        |h| {
            if fill {
                max_row_w.unwrap_or(h.len()).max(h.len())
            } else {
                h.len()
            }
        },
    );

    let mut col_names: Vec<String> = raw_headers.map_or_else(
        || (1..=ncols).map(|i| format!("V{i}")).collect(),
        |mut h| {
            while h.len() < ncols {
                h.push(format!("V{}", h.len().saturating_add(1)));
            }
            h
        },
    );

    for (line_1, row) in &recs {
        if (row.len() < ncols && !fill) || (row.len() > ncols && !flush) {
            return Err(RookError::CsvMalformedRecord {
                line: *line_1,
                detail: format!(
                    "line {line_1} did not have {ncols} elements (got {})",
                    row.len()
                ),
            });
        }
    }

    let nrows = recs.len();
    let mut kept_names = Vec::with_capacity(ncols);
    let mut columns = Vec::with_capacity(ncols);

    for c_idx in 0..ncols {
        let spec = col_classes
            .get(c_idx.checked_rem(col_classes.len()).unwrap_or(0))
            .copied()
            .unwrap_or(ColClassSpec::Auto);
        if spec == ColClassSpec::Drop {
            continue;
        }
        let cname = col_names.get_mut(c_idx).map_or_default(core::mem::take);
        kept_names.push(cname);

        let raw_col: Vec<Option<String>> = recs
            .iter()
            .map(|(_, row)| extract_cell_opt(row.get(c_idx), &opts.na_strings))
            .collect();
        columns.push(convert_column(
            &raw_col,
            spec,
            opts.dec,
            strings_as_factors,
        )?);
    }

    Ok(ParsedTable {
        col_names: kept_names,
        columns,
        row_count: nrows,
    })
}

/// Maps a single optional [`ParsedField`] against `na_strings` to `Option<String>`.
///
/// # Arguments
/// * `field_opt` - Optional field at column index.
/// * `na_strings` - Active `na.strings` tokens.
///
/// # Returns
/// `None` if missing/NA, `Some(text)` otherwise.
fn extract_cell_opt(field_opt: Option<&ParsedField>, na_strings: &[String]) -> Option<String> {
    let f = field_opt?;
    let is_na = if f.was_quoted {
        na_strings.iter().any(|na| !na.is_empty() && na == &f.text)
    } else {
        na_strings.iter().any(|na| na == &f.text)
    };
    if is_na { None } else { Some(f.text.clone()) }
}

/// Parses a single logical token (`TRUE`/`FALSE`/`T`/`F`).
///
/// # Arguments
/// * `s` - Candidate string.
///
/// # Returns
/// `Some(RLogical)` if valid logical literal, else `None`.
#[must_use]
pub fn try_parse_r_logical(s: &str) -> Option<RLogical> {
    match s.trim() {
        "TRUE" | "T" | "true" => Some(RLogical::True),
        "FALSE" | "F" | "false" => Some(RLogical::False),
        _ => None,
    }
}

/// Parses a single 32-bit signed integer token (`i32::MIN` excluded as `NA_integer_`).
///
/// # Arguments
/// * `s` - Candidate string (supports optional trailing `L`).
///
/// # Returns
/// `Some(RInteger)` if lossless 32-bit integer, else `None`.
#[must_use]
pub fn try_parse_r_integer(s: &str) -> Option<RInteger> {
    let t = s.trim();
    let core = t.strip_suffix('L').unwrap_or(t);
    let parsed = core.parse::<i32>().ok()?;
    RInteger::from_finite_i32(parsed)
}

/// Parses a single double-precision floating-point token honoring decimal mark `dec`.
///
/// # Arguments
/// * `s` - Candidate numeric token.
/// * `dec` - Active decimal mark (`'.'` or `','`).
///
/// # Returns
/// `Some(RDouble)` if valid numeric/Inf/NaN literal, else `None`.
#[must_use]
pub fn try_parse_r_double(s: &str, dec: char) -> Option<RDouble> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    match t {
        "Inf" | "+Inf" => return Some(RDouble::from_f64(f64::INFINITY)),
        "-Inf" => return Some(RDouble::from_f64(f64::NEG_INFINITY)),
        "NaN" => return Some(RDouble::NAN),
        _ => {}
    }
    let normalized = if dec == '.' {
        if t.contains(',') {
            return None;
        }
        t.to_owned()
    } else {
        if t.contains('.') {
            return None;
        }
        t.replace(dec, ".")
    };
    normalized.parse::<f64>().ok().map(RDouble::from_f64)
}

/// Converts or infers a column of `Option<String>` cells into a [`ParsedTableColumn`].
///
/// # Arguments
/// * `cells` - Raw cell strings (`None` = `NA`).
/// * `spec` - Target [`ColClassSpec`].
/// * `dec` - Decimal character (`'.'` or `','`).
/// * `strings_as_factors` - Whether character fallback promotes to `Factor`.
///
/// # Returns
/// Typed [`ParsedTableColumn`].
///
/// # Errors
/// Returns [`RookError::Runtime`] when an explicit `Logical`/`Integer`/`Double` `colClasses` fails conversion.
fn convert_column(
    cells: &[Option<String>],
    spec: ColClassSpec,
    dec: char,
    strings_as_factors: bool,
) -> RookResult<ParsedTableColumn> {
    match spec {
        ColClassSpec::Character => Ok(ParsedTableColumn::Character(cells.to_vec())),
        ColClassSpec::Factor => Ok(build_factor_column(cells)),
        ColClassSpec::Logical => {
            let mut out = Vec::with_capacity(cells.len());
            for c in cells {
                match c {
                    None => out.push(RLogical::Na),
                    Some(s) if s.is_empty() => out.push(RLogical::Na),
                    Some(s) => {
                        out.push(try_parse_r_logical(s).ok_or_else(|| RookError::Runtime {
                            message: format!("scan/read.table expected 'a logical', got '{s}'"),
                            span: None,
                        })?);
                    }
                }
            }
            Ok(ParsedTableColumn::Logical(out))
        }
        ColClassSpec::Integer => {
            let mut out = Vec::with_capacity(cells.len());
            for c in cells {
                match c {
                    None => out.push(RInteger::NA),
                    Some(s) if s.is_empty() => out.push(RInteger::NA),
                    Some(s) => {
                        out.push(try_parse_r_integer(s).ok_or_else(|| RookError::Runtime {
                            message: format!("scan/read.table expected 'an integer', got '{s}'"),
                            span: None,
                        })?);
                    }
                }
            }
            Ok(ParsedTableColumn::Integer(out))
        }
        ColClassSpec::Double => {
            let mut out = Vec::with_capacity(cells.len());
            for c in cells {
                match c {
                    None => out.push(RDouble::NA),
                    Some(s) if s.is_empty() => out.push(RDouble::NA),
                    Some(s) => {
                        out.push(
                            try_parse_r_double(s, dec).ok_or_else(|| RookError::Runtime {
                                message: format!("scan/read.table expected 'a real', got '{s}'"),
                                span: None,
                            })?,
                        );
                    }
                }
            }
            Ok(ParsedTableColumn::Double(out))
        }
        ColClassSpec::Auto | ColClassSpec::Drop => {
            Ok(infer_auto_column(cells, dec, strings_as_factors))
        }
    }
}

/// Automatically infers `logical` -> `integer` -> `double` -> `character` (or `factor`) for `cells`.
///
/// # Arguments
/// * `cells` - Raw cell strings (`None` = `NA`).
/// * `dec` - Decimal character (`'.'` or `','`).
/// * `strings_as_factors` - Whether character fallback promotes to `Factor`.
///
/// # Returns
/// Typed [`ParsedTableColumn`].
fn infer_auto_column(
    cells: &[Option<String>],
    dec: char,
    strings_as_factors: bool,
) -> ParsedTableColumn {
    if cells.iter().all(|c| c.as_deref().is_none_or(str::is_empty)) {
        return ParsedTableColumn::Logical(vec![RLogical::Na; cells.len()]);
    }
    if cells.iter().all(|c| {
        c.as_deref()
            .is_none_or(|s| s.is_empty() || try_parse_r_logical(s).is_some())
    }) {
        let v = cells
            .iter()
            .map(|c| {
                c.as_deref()
                    .filter(|s| !s.is_empty())
                    .and_then(try_parse_r_logical)
                    .unwrap_or(RLogical::Na)
            })
            .collect();
        return ParsedTableColumn::Logical(v);
    }
    if cells.iter().all(|c| {
        c.as_deref()
            .is_none_or(|s| s.is_empty() || try_parse_r_integer(s).is_some())
    }) {
        let v = cells
            .iter()
            .map(|c| {
                c.as_deref()
                    .filter(|s| !s.is_empty())
                    .and_then(try_parse_r_integer)
                    .unwrap_or(RInteger::NA)
            })
            .collect();
        return ParsedTableColumn::Integer(v);
    }
    if cells.iter().all(|c| {
        c.as_deref()
            .is_none_or(|s| s.is_empty() || try_parse_r_double(s, dec).is_some())
    }) {
        let v = cells
            .iter()
            .map(|c| {
                c.as_deref()
                    .filter(|s| !s.is_empty())
                    .and_then(|s| try_parse_r_double(s, dec))
                    .unwrap_or(RDouble::NA)
            })
            .collect();
        return ParsedTableColumn::Double(v);
    }
    if strings_as_factors {
        build_factor_column(cells)
    } else {
        ParsedTableColumn::Character(cells.to_vec())
    }
}

/// Builds a [`ParsedTableColumn::Factor`] with sorted unique levels from `cells`.
///
/// # Arguments
/// * `cells` - Optional cell strings.
///
/// # Returns
/// [`ParsedTableColumn::Factor`].
fn build_factor_column(cells: &[Option<String>]) -> ParsedTableColumn {
    let mut levels: Vec<String> = cells.iter().flatten().cloned().collect();
    levels.sort();
    levels.dedup();
    let codes = cells
        .iter()
        .map(|opt| {
            opt.as_ref()
                .and_then(|s| levels.binary_search(s).ok())
                .and_then(|p| i32::try_from(p.saturating_add(1)).ok())
                .and_then(RInteger::from_finite_i32)
                .unwrap_or(RInteger::NA)
        })
        .collect();
    ParsedTableColumn::Factor { codes, levels }
}

/// Formatting options for `write.table`, `write.csv`, and `write.csv2`.
#[derive(Debug, Clone)]
pub struct CsvWriteOptions {
    /// Column separator string (`","`, `";"`, `" "`, `"\t"`).
    pub sep: String,
    /// Record terminator (`"\n"`).
    pub eol: String,
    /// Representation of `NA` values (`"NA"`).
    pub na_str: String,
    /// Decimal point character (`'.'` or `','`).
    pub dec: char,
    /// Quote character strings and row/column names (`quote = TRUE`).
    pub quote_strings: bool,
    /// `true` for `qmethod = "double"` (`""`), `false` for `qmethod = "escape"` (`\"`).
    pub qmethod_double: bool,
    /// Insert leading blank `""` corner header when both `row_names` and `col_names` are written (`col.names = NA`).
    pub blank_corner_header: bool,
}

/// Formats one string cell for delimited output (`write.table` / `write.csv`).
///
/// # Arguments
/// * `text` - Cell text.
/// * `is_string_kind` - Whether this cell is a character/factor/name cell subject to `quote = TRUE`.
/// * `opts` - [`CsvWriteOptions`].
///
/// # Returns
/// Encoded cell token.
#[must_use]
pub fn format_delimited_cell(text: &str, is_string_kind: bool, opts: &CsvWriteOptions) -> String {
    if !is_string_kind || !opts.quote_strings {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len().saturating_add(2));
    out.push('"');
    for c in text.chars() {
        if c == '"' {
            if opts.qmethod_double {
                out.push_str("\"\"");
            } else {
                out.push_str("\\\"");
            }
        } else if c == '\\' && !opts.qmethod_double {
            out.push_str("\\\\");
        } else {
            out.push(c);
        }
    }
    out.push('"');
    out
}
