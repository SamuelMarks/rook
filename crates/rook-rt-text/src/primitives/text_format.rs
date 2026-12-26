// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Character formatting, `paste`, `sprintf`, `sub`/`gsub`/`grep`, `print`, `str`, and `dput`.

use super::{prim_length, prim_typeof};
use regex::Regex;
use rook_core::{InternedStr, RDouble, RInteger};
use rook_error::{RookError, RookResult};
use rook_rt_core::abi::{DecodedSexp, Sexp, VecId};
use rook_rt_core::heap::{RtHeap, VecData};
use rook_source::SymbolInterner;
use std::fmt::Write as _;

/// Formats an [`RDouble`] in clean R print notation (`NaN`, `Inf`, `-Inf`, integer-valued floats).
///
/// # Arguments
/// * `d` - [`RDouble`].
///
/// # Returns
/// Formatted string.
#[must_use]
pub fn format_r_double(d: RDouble) -> String {
    if d.is_na_real() {
        "NA".to_owned()
    } else if d.is_nan_not_na() {
        "NaN".to_owned()
    } else if d.to_f64() == f64::INFINITY {
        "Inf".to_owned()
    } else if d.to_f64() == f64::NEG_INFINITY {
        "-Inf".to_owned()
    } else {
        let fv = d.to_f64();
        if fv == 0.0 && fv.is_sign_negative() {
            "-0".to_owned()
        } else {
            format!("{fv}")
        }
    }
}

/// Evaluates recycled `paste(..., sep = sep, collapse = collapse)`.
///
/// # Arguments
/// * `columns` - Character vectors (`&[Vec<String>]`) to recycle and join row-wise.
/// * `sep` - Intra-element separator (`" "` for `paste`, `""` for `paste0`).
/// * `collapse` - Optional inter-element collapse string (`Some` collapses to 1 string).
///
/// # Returns
/// Resulting `Vec<String>`.
#[must_use]
pub fn prim_paste(columns: &[Vec<String>], sep: &str, collapse: Option<&str>) -> Vec<String> {
    if columns.is_empty() || columns.iter().any(Vec::is_empty) {
        return if collapse.is_some() {
            vec![String::new()]
        } else {
            Vec::new()
        };
    }
    let max_len = columns.iter().map(Vec::len).max().unwrap_or(0);
    let mut rows = Vec::with_capacity(max_len);
    for r in 0..max_len {
        let mut parts = Vec::with_capacity(columns.len());
        for col in columns {
            let idx = r.checked_rem(col.len()).unwrap_or(0);
            parts.push(col.get(idx).map_or("", String::as_str));
        }
        rows.push(parts.join(sep));
    }
    match collapse {
        Some(csep) => vec![rows.join(csep)],
        None => rows,
    }
}

/// Typed scalar argument for clean-room [`prim_sprintf`].
#[derive(Debug, Clone, PartialEq)]
pub enum SprintfArg {
    /// Integer `%d` / `%i`.
    Int(
        /// Signed integer value.
        i64,
    ),
    /// Floating-point `%f` / `%.Nf` / `%e`.
    Float(
        /// `f64` value.
        f64,
    ),
    /// String `%s`.
    Str(
        /// UTF-8 string value.
        String,
    ),
}

/// Evaluates clean-room `sprintf(fmt, args)` supporting `%%`, `%s`, `%d`/`%i`, `%f`, and `%.<p>f`.
///
/// # Arguments
/// * `fmt_str` - Format template.
/// * `args` - Positional [`SprintfArg`] values.
///
/// # Returns
/// Formatted string.
///
/// # Errors
/// Returns [`RookError::Runtime`] on missing arguments or unsupported format specifiers.
pub fn prim_sprintf(fmt_str: &str, args: &[SprintfArg]) -> RookResult<String> {
    let mut out = String::new();
    let chars: Vec<char> = fmt_str.chars().collect();
    let mut pos = 0_usize;
    let mut arg_idx = 0_usize;

    while let Some(&ch) = chars.get(pos) {
        if ch != '%' {
            out.push(ch);
            pos = pos.saturating_add(1);
            continue;
        }
        pos = pos.saturating_add(1);
        if chars.get(pos) == Some(&'%') {
            out.push('%');
            pos = pos.saturating_add(1);
            continue;
        }
        let precision = if chars.get(pos) == Some(&'.') {
            pos = pos.saturating_add(1);
            let mut p_val = 0_usize;
            while let Some(d) = chars.get(pos).and_then(|c| c.to_digit(10)) {
                p_val = p_val
                    .saturating_mul(10)
                    .saturating_add(usize::try_from(d).unwrap_or(0));
                pos = pos.saturating_add(1);
            }
            Some(p_val)
        } else {
            None
        };
        let spec = chars.get(pos).copied().ok_or_else(|| RookError::Runtime {
            message: "unterminated '%' format in sprintf".to_owned(),
            span: None,
        })?;
        pos = pos.saturating_add(1);
        let arg = args.get(arg_idx).ok_or_else(|| RookError::Runtime {
            message: "too few arguments for sprintf format".to_owned(),
            span: None,
        })?;
        arg_idx = arg_idx.saturating_add(1);
        format_sprintf_spec(&mut out, spec, precision, arg)?;
    }
    Ok(out)
}

/// Renders one `sprintf` conversion specifier into `out`.
///
/// # Arguments
/// * `out` - Destination buffer.
/// * `spec` - Specifier character (`'d'`, `'i'`, `'f'`, `'s'`).
/// * `precision` - Optional `.N` precision.
/// * `arg` - [`SprintfArg`].
///
/// # Returns
/// `Ok(())` when `arg` is formatted into `out`.
///
/// # Errors
/// Returns [`RookError::Runtime`] on type mismatch or unknown specifier.
fn format_sprintf_spec(
    out: &mut String,
    spec: char,
    precision: Option<usize>,
    arg: &SprintfArg,
) -> RookResult<()> {
    match (spec, arg) {
        ('d' | 'i', SprintfArg::Int(v)) => {
            let _ = write!(out, "{v}");
            Ok(())
        }
        ('f', SprintfArg::Float(v)) => {
            let prec = precision.unwrap_or(6);
            let _ = write!(out, "{v:.prec$}");
            Ok(())
        }
        ('s', SprintfArg::Str(s)) => {
            out.push_str(s);
            Ok(())
        }
        _ => Err(RookError::Runtime {
            message: format!("invalid format '%{spec}' or argument type in sprintf"),
            span: None,
        }),
    }
}

/// Evaluates `sub(pattern, replacement, x)` replacing the first regex match in each element.
///
/// # Arguments
/// * `pattern` - Regular expression pattern.
/// * `replacement` - Replacement text.
/// * `inputs` - Input optional strings (`None` == `NA_character_`).
///
/// # Returns
/// Transformed optional strings.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `pattern` is an invalid regular expression.
pub fn prim_sub(
    pattern: &str,
    replacement: &str,
    inputs: &[Option<String>],
) -> RookResult<Vec<Option<String>>> {
    let re = Regex::new(pattern).map_err(|e| RookError::Runtime {
        message: format!("invalid regular expression '{pattern}': {e}"),
        span: None,
    })?;
    Ok(inputs
        .iter()
        .map(|opt| {
            opt.as_ref()
                .map(|s| re.replace(s, replacement).into_owned())
        })
        .collect())
}

/// Evaluates `gsub(pattern, replacement, x)` replacing all regex matches in each element.
///
/// # Arguments
/// * `pattern` - Regular expression pattern.
/// * `replacement` - Replacement text.
/// * `inputs` - Input optional strings (`None` == `NA_character_`).
///
/// # Returns
/// Transformed optional strings.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `pattern` is an invalid regular expression.
pub fn prim_gsub(
    pattern: &str,
    replacement: &str,
    inputs: &[Option<String>],
) -> RookResult<Vec<Option<String>>> {
    let re = Regex::new(pattern).map_err(|e| RookError::Runtime {
        message: format!("invalid regular expression '{pattern}': {e}"),
        span: None,
    })?;
    Ok(inputs
        .iter()
        .map(|opt| {
            opt.as_ref()
                .map(|s| re.replace_all(s, replacement).into_owned())
        })
        .collect())
}

/// Evaluates 1-based `grep(pattern, x)` returning indices of matching non-`NA` elements.
///
/// # Arguments
/// * `pattern` - Regular expression pattern.
/// * `inputs` - Input optional strings (`None` == `NA_character_`, never matched by `grep`).
///
/// # Returns
/// 1-based matching [`RInteger`] indices.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `pattern` is an invalid regular expression.
pub fn prim_grep(pattern: &str, inputs: &[Option<String>]) -> RookResult<Vec<RInteger>> {
    let re = Regex::new(pattern).map_err(|e| RookError::Runtime {
        message: format!("invalid regular expression '{pattern}': {e}"),
        span: None,
    })?;
    let mut hits = Vec::new();
    for (idx, item) in inputs.iter().enumerate() {
        if let Some(s) = item
            && re.is_match(s)
        {
            let ri = idx
                .checked_add(1)
                .and_then(|o| i32::try_from(o).ok())
                .and_then(RInteger::from_finite_i32)
                .unwrap_or(RInteger::NA);
            hits.push(ri);
        }
    }
    Ok(hits)
}

/// Formats `print(val)` into canonical R console text (`[1] ...`, `NULL`, `<environment>`).
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `val` - Target [`Sexp`].
/// * `interner` - [`SymbolInterner`].
///
/// # Returns
/// Formatted `print` string.
#[must_use]
pub fn prim_print(heap: &RtHeap, val: Sexp, interner: &SymbolInterner) -> String {
    let Some(dec) = val.decode() else {
        return "NULL".to_owned();
    };
    match dec {
        DecodedSexp::Null => "NULL".to_owned(),
        DecodedSexp::Logical(l) => format!("[1] {l}"),
        DecodedSexp::Int(i) => i
            .to_finite_i32()
            .map_or_else(|| "[1] NA".to_owned(), |n| format!("[1] {n}")),
        DecodedSexp::Double(d) => format!("[1] {}", format_r_double(d)),
        DecodedSexp::Raw(r) => format!("[1] {r}"),
        DecodedSexp::Str(s) => format!("[1] {}", format_r_str(s, interner)),
        DecodedSexp::CompactSeq(sid) => heap.seq_slot(sid).map_or_else(
            |_| "integer(0)".to_owned(),
            |seq_desc| {
                let mut parts = Vec::new();
                for k in 0..seq_desc.len().min(16) {
                    let v = seq_desc.get_zero_based(k).unwrap_or(0);
                    parts.push(v.to_string());
                }
                format!("[1] {}", parts.join(" "))
            },
        ),
        DecodedSexp::Vector(vid) => format_vec_print(heap, vid, interner),
        DecodedSexp::Environment(eid) => format!("<environment: {eid}>"),
        DecodedSexp::Promise(pid) => format!("<promise: {pid}>"),
        DecodedSexp::Closure(cid) => format!("<function: {cid}>"),
        DecodedSexp::S4Object(oid) => format!("<S4 object: {oid}>"),
    }
}

/// Helper formatting a `Vector` slot for [`prim_print`].
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `vid` - [`VecId`].
/// * `interner` - [`SymbolInterner`].
///
/// # Returns
/// Formatted string.
fn format_vec_print(heap: &RtHeap, vid: VecId, interner: &SymbolInterner) -> String {
    let Ok(slot) = heap.vec_slot(vid) else {
        return "NULL".to_owned();
    };
    if slot.header.len == 0 {
        return format!(
            "{}(0)",
            prim_typeof(heap, Sexp::vector(vid, slot.header.flags))
        );
    }
    let elems: Vec<String> = match &slot.data {
        VecData::Logical(v) => v.iter().map(ToString::to_string).collect(),
        VecData::Int(v) => v
            .iter()
            .map(|i| {
                i.to_finite_i32()
                    .map_or_else(|| "NA".to_owned(), |n| n.to_string())
            })
            .collect(),
        VecData::Double(v) => v.iter().copied().map(format_r_double).collect(),
        VecData::Complex(v) => v.iter().map(ToString::to_string).collect(),
        VecData::Raw(v) => v.iter().map(ToString::to_string).collect(),
        VecData::Character(v) => v
            .iter()
            .copied()
            .map(|s| format_r_str(s, interner))
            .collect(),
        VecData::List(items) => items
            .iter()
            .enumerate()
            .map(|(i, &it)| {
                format!(
                    "[[{}]]\n{}",
                    i.saturating_add(1),
                    prim_print(heap, it, interner)
                )
            })
            .collect(),
    };
    if matches!(slot.data, VecData::List(_)) {
        elems.join("\n\n")
    } else {
        format!("[1] {}", elems.join(" "))
    }
}

/// Formats an [`InternedStr`] as `"NA"` or `"\"...\""`.
///
/// # Arguments
/// * `s` - [`InternedStr`].
/// * `interner` - [`SymbolInterner`].
///
/// # Returns
/// Quoted string or `"NA"`.
fn format_r_str(s: InternedStr, interner: &SymbolInterner) -> String {
    match s {
        InternedStr::Na => "NA".to_owned(),
        InternedStr::Present(sym) => {
            let raw = interner.resolve(sym).unwrap_or("");
            format!("\"{}\"", raw.replace('\\', "\\\\").replace('"', "\\\""))
        }
    }
}

/// Formats compact structural summary `str(val)` (`int [1:4]`, `num [1:2]`, `List of N`).
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `val` - Target [`Sexp`].
/// * `interner` - [`SymbolInterner`].
///
/// # Returns
/// Concise `str()` summary line.
#[must_use]
pub fn prim_str(heap: &RtHeap, val: Sexp, interner: &SymbolInterner) -> String {
    let ty = prim_typeof(heap, val);
    let len = prim_length(heap, val);
    let abbrev = match ty {
        "integer" => "int",
        "double" => "num",
        "logical" => "logi",
        "character" => "chr",
        "list" => return format!("List of {len}"),
        other => other,
    };
    if len <= 1 {
        format!("{abbrev} {}", prim_dput(heap, val, interner))
    } else {
        format!("{abbrev} [1:{len}]")
    }
}

/// Deparses `val` into parseable R literal syntax (`dput(val)`).
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `val` - Target [`Sexp`].
/// * `interner` - [`SymbolInterner`].
///
/// # Returns
/// Parseable R expression text (`NULL`, `1L`, `c(1L, 2L)`, `1:10`, etc.).
#[must_use]
pub fn prim_dput(heap: &RtHeap, val: Sexp, interner: &SymbolInterner) -> String {
    let Some(dec) = val.decode() else {
        return "NULL".to_owned();
    };
    match dec {
        DecodedSexp::Null => "NULL".to_owned(),
        DecodedSexp::Logical(l) => l.to_string(),
        DecodedSexp::Int(i) => i.to_string(),
        DecodedSexp::Double(d) => d.to_string(),
        DecodedSexp::Raw(r) => format!("as.raw(0x{r})"),
        DecodedSexp::Str(s) => match s {
            InternedStr::Na => "NA_character_".to_owned(),
            InternedStr::Present(_) => format_r_str(s, interner),
        },
        DecodedSexp::CompactSeq(sid) => match heap.seq_slot(sid) {
            Ok(d) if d.step == 1 => {
                let end = d
                    .get_zero_based(d.len().saturating_sub(1))
                    .unwrap_or(d.start);
                format!("{}:{end}", d.start)
            }
            Ok(d) => {
                let end = d
                    .get_zero_based(d.len().saturating_sub(1))
                    .unwrap_or(d.start);
                format!("seq.int({}, {end}, by = {})", d.start, d.step)
            }
            Err(_) => "integer(0)".to_owned(),
        },
        DecodedSexp::Vector(vid) => format_vec_dput(heap, vid, interner),
        DecodedSexp::Environment(_)
        | DecodedSexp::Promise(_)
        | DecodedSexp::Closure(_)
        | DecodedSexp::S4Object(_) => format!("<{}>", prim_typeof(heap, val)),
    }
}

/// Helper deparsing a `Vector` slot for [`prim_dput`].
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `vid` - [`VecId`].
/// * `interner` - [`SymbolInterner`].
///
/// # Returns
/// Parseable `c(...)` or `list(...)` text.
fn format_vec_dput(heap: &RtHeap, vid: VecId, interner: &SymbolInterner) -> String {
    let Ok(slot) = heap.vec_slot(vid) else {
        return "NULL".to_owned();
    };
    let parts: Vec<String> = match &slot.data {
        VecData::Logical(v) => v.iter().map(ToString::to_string).collect(),
        VecData::Int(v) => v.iter().map(ToString::to_string).collect(),
        VecData::Double(v) => v.iter().map(ToString::to_string).collect(),
        VecData::Complex(v) => v.iter().map(ToString::to_string).collect(),
        VecData::Raw(v) => v.iter().map(|r| format!("as.raw(0x{r})")).collect(),
        VecData::Character(v) => v
            .iter()
            .copied()
            .map(|s| prim_dput(heap, Sexp::str_scalar(s), interner))
            .collect(),
        VecData::List(items) => {
            let inner: Vec<String> = items
                .iter()
                .map(|&it| prim_dput(heap, it, interner))
                .collect();
            return format!("list({})", inner.join(", "));
        }
    };
    format!("c({})", parts.join(", "))
}
