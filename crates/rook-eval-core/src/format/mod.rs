// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Exact R 4.x `print()`, `formatReal`, matrix/list/S4 formatting, and `deparse()` (`rook-eval-core::format`).
//!
//! Matches R's `options(width = 80, digits = 7, scipen = 0)` alignment, column-width selection,
//! `numeric(0)` empty vector naming, and character left-padding without trailing spaces.

/// Homoiconic R source `deparse()`, identifier quoting, and closure formatting.
///
pub mod deparse;

pub use deparse::{
    deparse_val, format_closure, format_symbol_ident, is_syntactic_ident, quote_r_string,
};

use crate::value::{AtomicStorage, CompactSeqMode, RAttrs, RVal, materialize_compact_storage};
use core::fmt::Write as _;
use deparse::{format_list_box, format_s4_box};
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_rt_core::CompactSeqDesc;

/// Computes the count of base-10 digits in `n` (`>= 1`).
///
/// # Arguments
/// * `n` - Positive or zero integer.
///
/// # Returns
/// Decimal digit count.
#[must_use]
pub const fn decimal_digits(mut n: usize) -> usize {
    let mut digits: usize = 1;
    while n >= 10 {
        n /= 10;
        digits = digits.saturating_add(1);
    }
    digits
}

/// Per-element scientific analysis metrics used by [`format_real_slice`].
struct FiniteRealMetrics {
    /// Decimal places required in fixed notation (`0..`).
    dec: usize,
    /// Integer digits plus optional `'-'` sign width in fixed notation.
    int_plus_sign: usize,
    /// Fractional digits in scientific mantissa (`0..=6`).
    sci_mant_dec: usize,
    /// Exponent digit width (`3` for `|exp| < 100`, `4` otherwise).
    exp_len: usize,
    /// Base-10 exponent.
    exp: i32,
}

/// Computes R `digits = 7` formatting metrics for a non-special finite `f64` `v`.
///
/// # Arguments
/// * `v` - Finite IEEE-754 number (`-0.0` already normalized to `0.0`).
///
/// # Returns
/// [`FiniteRealMetrics`].
fn analyze_finite_real(v: f64) -> FiniteRealMetrics {
    if v == 0.0 {
        return FiniteRealMetrics {
            dec: 0,
            int_plus_sign: 1,
            sci_mant_dec: 0,
            exp_len: 3,
            exp: 0,
        };
    }
    let sci = format!("{:.6e}", v.abs());
    let (mant, exp_str) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp_str.parse().unwrap_or(0);
    let frac = mant
        .split_once('.')
        .map_or("", |(_, f)| f.trim_end_matches('0'));
    let sci_mant_dec = frac.len();
    let sig_minus_one = i32::try_from(sci_mant_dec).unwrap_or(0);
    let dec = usize::try_from(sig_minus_one.saturating_sub(exp).max(0)).unwrap_or(0);
    let int_digits = if exp >= 0 {
        usize::try_from(exp.saturating_add(1)).unwrap_or(1)
    } else {
        1
    };
    let int_plus_sign = int_digits.saturating_add(usize::from(v < 0.0));
    let exp_len = if exp.abs() < 100 { 3 } else { 4 };
    FiniteRealMetrics {
        dec,
        int_plus_sign,
        sci_mant_dec,
        exp_len,
        exp,
    }
}

/// Formats a finite `f64` in R's `e+05` / `e-02` scientific style with `prec` mantissa decimals.
///
/// # Arguments
/// * `v` - Finite value (`-0.0` normalized to `0.0`).
/// * `prec` - Fractional mantissa digits.
///
/// # Returns
/// Formatted scientific string.
fn format_sci_value(v: f64, prec: usize) -> String {
    let raw = format!("{:.prec$e}", v.abs(), prec = prec);
    let (mant, exp_s) = raw.split_once('e').unwrap_or((&raw, "0"));
    let exp: i32 = exp_s.parse().unwrap_or(0);
    let sign_prefix = if v < 0.0 { "-" } else { "" };
    if exp >= 0 {
        format!("{sign_prefix}{mant}e+{exp:02}")
    } else {
        format!("{sign_prefix}{mant}e-{:02}", exp.unsigned_abs())
    }
}

/// Formats a slice of [`RDouble`] values using R's joint column-width rules (`digits = 7, scipen = 0`).
///
/// Returns unpadded per-element strings ready for right-alignment.
///
/// # Arguments
/// * `vals` - Slice of [`RDouble`] elements.
///
/// # Returns
/// Unpadded formatted strings (`"NA"`, `"NaN"`, `"Inf"`, `"-Inf"`, or fixed/scientific number).
#[must_use]
pub fn format_real_slice(vals: &[RDouble]) -> Vec<String> {
    let mut max_dec: usize = 0;
    let mut max_int_sign: usize = 0;
    let mut max_sci_dec: usize = 0;
    let mut max_exp_len: usize = 3;
    let mut max_abs_exp: u32 = 0;
    let mut any_neg = false;
    let mut has_finite = false;

    for &d in vals {
        if !d.is_na_or_nan() && !d.is_infinite() {
            has_finite = true;
            let v = if d.to_f64() == 0.0 { 0.0 } else { d.to_f64() };
            if v < 0.0 {
                any_neg = true;
            }
            let m = analyze_finite_real(v);
            max_dec = max_dec.max(m.dec);
            max_int_sign = max_int_sign.max(m.int_plus_sign);
            max_sci_dec = max_sci_dec.max(m.sci_mant_dec);
            max_exp_len = max_exp_len.max(m.exp_len);
            max_abs_exp = max_abs_exp.max(m.exp.unsigned_abs());
        }
    }

    let fixed_w = max_int_sign.saturating_add(if max_dec > 0 {
        max_dec.saturating_add(1)
    } else {
        0
    });
    let sci_w = usize::from(any_neg)
        .saturating_add(1)
        .saturating_add(if max_sci_dec > 0 {
            max_sci_dec.saturating_add(1)
        } else {
            0
        })
        .saturating_add(1)
        .saturating_add(max_exp_len);
    let use_sci = has_finite && (fixed_w > sci_w || max_abs_exp > 100);

    let mut out = Vec::with_capacity(vals.len());
    for &d in vals {
        if d.is_na_real() {
            out.push("NA".to_owned());
        } else if d.is_nan_not_na() {
            out.push("NaN".to_owned());
        } else if d.is_infinite() {
            out.push(if d.to_f64() > 0.0 {
                "Inf".to_owned()
            } else {
                "-Inf".to_owned()
            });
        } else {
            let v = if d.to_f64() == 0.0 { 0.0 } else { d.to_f64() };
            if use_sci {
                out.push(format_sci_value(v, max_sci_dec));
            } else {
                out.push(format!("{v:.max_dec$}"));
            }
        }
    }
    out
}

/// Formats a single [`RDouble`] for `as.character(x)` (`None` for `NA_real_`).
///
/// # Arguments
/// * `d` - Scalar [`RDouble`].
///
/// # Returns
/// `None` when `d.is_na_real()`, otherwise `Some(formatted)`.
#[must_use]
pub fn double_to_char_opt(d: RDouble) -> Option<String> {
    if d.is_na_real() {
        None
    } else {
        let mut v = format_real_slice(&[d]);
        Some(v.pop().unwrap_or_default())
    }
}

/// Formats a slice of [`RComplex`] values with jointly aligned real and imaginary widths.
///
/// # Arguments
/// * `vals` - Slice of [`RComplex`] elements.
///
/// # Returns
/// Unpadded per-element strings (`"NA"` or `"{re}{+/-}{im}i"`).
#[must_use]
pub fn format_complex_slice(vals: &[RComplex]) -> Vec<String> {
    let mut re_list = Vec::with_capacity(vals.len());
    let mut im_abs_list = Vec::with_capacity(vals.len());
    for &z in vals {
        if !z.is_na() {
            re_list.push(z.re);
            let im_v = if z.im.to_f64() == 0.0 {
                0.0
            } else {
                z.im.to_f64().abs()
            };
            im_abs_list.push(RDouble::from_f64(im_v));
        }
    }
    let re_strs = format_real_slice(&re_list);
    let im_strs = format_real_slice(&im_abs_list);
    let re_w = re_strs.iter().map(String::len).max().unwrap_or(1);
    let im_w = im_strs.iter().map(String::len).max().unwrap_or(1);

    let mut out = Vec::with_capacity(vals.len());
    let mut idx: usize = 0;
    for &z in vals {
        if z.is_na() {
            out.push("NA".to_owned());
        } else {
            let re_s = re_strs.get(idx).map_or("0", String::as_str);
            let im_s = im_strs.get(idx).map_or("0", String::as_str);
            idx = idx.saturating_add(1);
            let sign = if z.im.to_f64() < 0.0 { '-' } else { '+' };
            out.push(format!("{re_s:>re_w$}{sign}{im_s:>im_w$}i"));
        }
    }
    out
}

/// Formats an [`AtomicStorage`] into raw element display strings and whether elements left-align.
///
/// # Arguments
/// * `storage` - Atomic vector payload.
/// * `has_names` - Whether the vector has `names` (turning `NA_character_` into `"<NA>"` instead of `"NA"`).
///
/// # Returns
/// `(formatted_elements, left_align)`.
#[must_use]
pub fn format_atomic_items(storage: &AtomicStorage, has_names: bool) -> (Vec<String>, bool) {
    match storage {
        AtomicStorage::Raw(v) => (v.iter().map(|b| format!("{b:02x}")).collect(), false),
        AtomicStorage::Logical(v) => (
            v.iter()
                .map(|l| match l {
                    RLogical::True => "TRUE".to_owned(),
                    RLogical::False => "FALSE".to_owned(),
                    RLogical::Na => "NA".to_owned(),
                })
                .collect(),
            false,
        ),
        AtomicStorage::Integer(v) => (
            v.iter()
                .map(|i| {
                    i.to_finite_i32()
                        .map_or_else(|| "NA".to_owned(), |n| n.to_string())
                })
                .collect(),
            false,
        ),
        AtomicStorage::Double(v) => (format_real_slice(v), false),
        AtomicStorage::Complex(v) => (format_complex_slice(v), false),
        AtomicStorage::Character(v) => {
            let na_tok = if has_names { "<NA>" } else { "NA" };
            (
                v.iter()
                    .map(|opt| {
                        opt.as_deref()
                            .map_or_else(|| na_tok.to_owned(), quote_r_string)
                    })
                    .collect(),
                true,
            )
        }
    }
}

/// Formats an unnamed 1-D vector of pre-rendered strings at `width = 80`.
///
/// # Arguments
/// * `items` - Pre-rendered element strings (`!items.is_empty()`).
/// * `left_align` - `true` for `character` vectors (pad right except at end of line), `false` otherwise.
///
/// # Returns
/// Multi-line formatted output without trailing newline.
#[must_use]
pub fn format_unnamed_1d_items(items: &[String], left_align: bool) -> String {
    let n = items.len();
    let idx_w = decimal_digits(n).saturating_add(2);
    let elem_w = items.iter().map(String::len).max().unwrap_or(1).max(1);
    let avail = 80_usize.saturating_sub(idx_w);
    let step = elem_w.saturating_add(1);
    let per_line = avail.checked_div(step).unwrap_or(1).max(1);

    let mut out = String::new();
    let mut start: usize = 0;
    while start < n {
        if start > 0 {
            out.push('\n');
        }
        let end = start.saturating_add(per_line).min(n);
        let one_based = start.saturating_add(1);
        let prefix = format!("[{one_based}]");
        let _ = write!(out, "{prefix:>idx_w$}");
        let slice = items.get(start..end).unwrap_or_default();
        for (offset, item) in slice.iter().enumerate() {
            out.push(' ');
            let is_last = offset.saturating_add(1) == slice.len();
            if left_align {
                if is_last {
                    out.push_str(item);
                } else {
                    let _ = write!(out, "{item:<elem_w$}");
                }
            } else {
                let _ = write!(out, "{item:>elem_w$}");
            }
        }
        start = end;
    }
    out
}

/// Formats a named 1-D vector as aligned 2-line `(names, values)` blocks at `width = 80`.
///
/// # Arguments
/// * `names` - Per-element optional names.
/// * `items` - Pre-rendered element strings.
/// * `left_align` - `true` for character values.
///
/// # Returns
/// Multi-line formatted named vector string.
#[must_use]
pub fn format_named_1d_items(
    names: &[Option<String>],
    items: &[String],
    left_align: bool,
) -> String {
    let n = items.len();
    let rendered_names: Vec<String> = (0..n)
        .map(|i| {
            names
                .get(i)
                .and_then(Option::as_deref)
                .map_or_else(|| "<NA>".to_owned(), ToOwned::to_owned)
        })
        .collect();
    let max_n = rendered_names.iter().map(String::len).max().unwrap_or(1);
    let max_v = items.iter().map(String::len).max().unwrap_or(1);
    let col_w = max_n.max(max_v).max(1);
    let per_line = 80_usize
        .checked_div(col_w.saturating_add(1))
        .unwrap_or(1)
        .max(1);

    let mut out = String::new();
    let mut start: usize = 0;
    while start < n {
        if start > 0 {
            out.push('\n');
        }
        let end = start.saturating_add(per_line).min(n);
        write_aligned_row(&mut out, &rendered_names, start, end, col_w, left_align);
        out.push('\n');
        write_aligned_row(&mut out, items, start, end, col_w, left_align);
        start = end;
    }
    out
}

/// Appends one aligned row slice `row_items[start..end]` to `out`.
///
/// # Arguments
/// * `out` - Destination buffer.
/// * `row_items` - Full row string slice.
/// * `start` - Inclusive start index.
/// * `end` - Exclusive end index.
/// * `col_w` - Column width.
/// * `left_align` - Left-align when `true`, right-align otherwise.
fn write_aligned_row(
    out: &mut String,
    row_items: &[String],
    start: usize,
    end: usize,
    col_w: usize,
    left_align: bool,
) {
    for k in start..end {
        if k > start {
            out.push(' ');
        }
        let token = row_items.get(k).map_or("", String::as_str);
        let is_last = k.saturating_add(1) == end;
        if left_align {
            if is_last {
                out.push_str(token);
            } else {
                let _ = write!(out, "{token:<col_w$}");
            }
        } else {
            let _ = write!(out, "{token:>col_w$}");
        }
    }
}

/// Formats a 2-D matrix slice (`nr x nc`) given column-major pre-rendered cell strings.
///
/// # Arguments
/// * `cells` - Pre-rendered strings of length `nr * nc` in column-major order.
/// * `nr` - Row count.
/// * `nc` - Column count.
/// * `row_names` - Optional row labels.
/// * `col_names` - Optional column labels.
/// * `left_align` - `true` for character cells.
///
/// # Returns
/// Formatted 2-D matrix string.
#[must_use]
pub fn format_matrix_2d(
    cells: &[String],
    nr: usize,
    nc: usize,
    row_names: Option<&[Option<String>]>,
    col_names: Option<&[Option<String>]>,
    left_align: bool,
) -> String {
    let r_hdrs: Vec<String> = (0..nr)
        .map(|r| {
            row_names
                .and_then(|rn| rn.get(r))
                .and_then(Option::as_deref)
                .map_or_else(|| format!("[{},]", r.saturating_add(1)), ToOwned::to_owned)
        })
        .collect();
    let c_hdrs: Vec<String> = (0..nc)
        .map(|c| {
            col_names
                .and_then(|cn| cn.get(c))
                .and_then(Option::as_deref)
                .map_or_else(|| format!("[,{}]", c.saturating_add(1)), ToOwned::to_owned)
        })
        .collect();
    let r_w = r_hdrs.iter().map(String::len).max().unwrap_or(0);
    let col_widths: Vec<usize> = (0..nc)
        .map(|c| {
            let hdr_w = c_hdrs.get(c).map_or(1, String::len);
            let base = c.saturating_mul(nr);
            let cell_w = (0..nr)
                .filter_map(|r| cells.get(base.saturating_add(r)))
                .map(String::len)
                .max()
                .unwrap_or(1);
            hdr_w.max(cell_w).max(1)
        })
        .collect();

    let mut out = String::new();
    if nc > 0 {
        let _ = write!(out, "{:r_w$}", "");
        for (c, chdr) in c_hdrs.iter().enumerate() {
            let cw = col_widths.get(c).copied().unwrap_or(1);
            let _ = write!(out, " {chdr:>cw$}");
        }
    }
    for (r, rhdr) in r_hdrs.iter().enumerate() {
        if !out.is_empty() {
            out.push('\n');
        }
        if row_names.is_some() {
            let _ = write!(out, "{rhdr:<r_w$}");
        } else {
            let _ = write!(out, "{rhdr:>r_w$}");
        }
        for c in 0..nc {
            let cw = col_widths.get(c).copied().unwrap_or(1);
            let idx = c.saturating_mul(nr).saturating_add(r);
            let cell = cells.get(idx).map_or("", String::as_str);
            out.push(' ');
            if left_align {
                if c.saturating_add(1) == nc {
                    out.push_str(cell);
                } else {
                    let _ = write!(out, "{cell:<cw$}");
                }
            } else {
                let _ = write!(out, "{cell:>cw$}");
            }
        }
    }
    out
}

/// Formats an empty atomic vector name (`numeric(0)` for `double`, `named ...` when `has_names`).
///
/// # Arguments
/// * `storage` - Empty [`AtomicStorage`].
/// * `has_names` - Whether `attrs.names.is_some()`.
///
/// # Returns
/// Empty vector header string.
fn format_empty_atomic(storage: &AtomicStorage, has_names: bool) -> String {
    let base = match storage {
        AtomicStorage::Raw(_) => "raw(0)",
        AtomicStorage::Logical(_) => "logical(0)",
        AtomicStorage::Integer(_) => "integer(0)",
        AtomicStorage::Double(_) => "numeric(0)",
        AtomicStorage::Complex(_) => "complex(0)",
        AtomicStorage::Character(_) => "character(0)",
    };
    if has_names {
        format!("named {base}")
    } else {
        base.to_owned()
    }
}

/// Formats an S3 `factor` vector (`class == "factor"` with `"levels"` attribute).
///
/// # Arguments
/// * `codes` - 1-based integer factor codes.
/// * `levels` - Factor levels string vector.
///
/// # Returns
/// Formatted factor display with `Levels:` trailer.
fn format_factor(codes: &[RInteger], levels: &[Option<String>]) -> String {
    let labels: Vec<String> = codes
        .iter()
        .map(|c| {
            c.to_finite_i32()
                .and_then(|k| usize::try_from(k.saturating_sub(1)).ok())
                .and_then(|idx| levels.get(idx))
                .and_then(Option::as_deref)
                .map_or_else(|| "<NA>".to_owned(), ToOwned::to_owned)
        })
        .collect();
    let body = if labels.is_empty() {
        "factor(0)".to_owned()
    } else {
        format_unnamed_1d_items(&labels, true)
    };
    let lvl_str = levels
        .iter()
        .map(|l| l.as_deref().unwrap_or("<NA>"))
        .collect::<Vec<_>>()
        .join(" ");
    format!("{body}\nLevels: {lvl_str}")
}

/// Formats an [`AtomicStorage`] + [`RAttrs`] (1-D, named, factor, 2-D matrix, or N-D array).
///
/// # Arguments
/// * `storage` - Atomic vector payload.
/// * `attrs` - Attached attributes.
///
/// # Returns
/// Formatted display string.
#[must_use]
pub fn format_atomic_with_attrs(storage: &AtomicStorage, attrs: &RAttrs) -> String {
    if attrs
        .class
        .as_ref()
        .is_some_and(|c| c.iter().any(|s| s == "factor"))
        && let AtomicStorage::Integer(codes) = storage
        && let Some(RVal::Atomic(lvl_vb)) = attrs.custom.get("levels")
        && let AtomicStorage::Character(lvls) = &lvl_vb.storage
    {
        return format_factor(codes, lvls);
    }

    if let Some(dims) = &attrs.dim {
        if dims.len() == 2 {
            let nr = dims.first().copied().unwrap_or(0);
            let nc = dims.get(1).copied().unwrap_or(0);
            if nr == 0 || nc == 0 {
                return format!("<{nr} x {nc} matrix>");
            }
            let (cells, left_align) = format_atomic_items(storage, false);
            let r_names = attrs
                .dimnames
                .as_ref()
                .and_then(|dn| dn.first())
                .and_then(Option::as_deref);
            let c_names = attrs
                .dimnames
                .as_ref()
                .and_then(|dn| dn.get(1))
                .and_then(Option::as_deref);
            return format_matrix_2d(&cells, nr, nc, r_names, c_names, left_align);
        }
        if dims.len() >= 3 {
            let nr = dims.first().copied().unwrap_or(0);
            let nc = dims.get(1).copied().unwrap_or(0);
            let slice_len = nr.saturating_mul(nc);
            let trailing: usize = dims
                .get(2..)
                .unwrap_or_default()
                .iter()
                .copied()
                .fold(1_usize, usize::saturating_mul);
            let (cells, left_align) = format_atomic_items(storage, false);
            let mut out = String::new();
            for s in 0..trailing {
                if s > 0 {
                    out.push_str("\n\n");
                }
                let _ = writeln!(out, ", , {}", s.saturating_add(1));
                let start = s.saturating_mul(slice_len);
                let end = start.saturating_add(slice_len).min(cells.len());
                let slice_cells = cells.get(start..end).unwrap_or_default();
                out.push_str(&format_matrix_2d(
                    slice_cells,
                    nr,
                    nc,
                    None,
                    None,
                    left_align,
                ));
            }
            return out;
        }
    }

    if storage.is_empty() {
        return format_empty_atomic(storage, attrs.names.is_some());
    }
    let (items, left_align) = format_atomic_items(storage, attrs.names.is_some());
    attrs.names.as_ref().map_or_else(
        || format_unnamed_1d_items(&items, left_align),
        |nms| format_named_1d_items(nms, &items, left_align),
    )
}

/// Formats a [`CompactSeqDesc`] for `print()` (materializing display items when small).
///
/// # Arguments
/// * `seq` - Compact arithmetic sequence descriptor.
/// * `mode` - Logical storage mode (`Integer` vs `Double`).
/// * `attrs` - Optional attributes.
///
/// # Returns
/// Formatted sequence display string.
fn format_compact_seq(seq: &CompactSeqDesc, mode: CompactSeqMode, attrs: &RAttrs) -> String {
    if let Ok(st) = materialize_compact_storage(seq, mode) {
        return format_atomic_with_attrs(&st, attrs);
    }
    format!("[1] {} .. ({} elements)", seq.start, seq.len)
}

/// Formats any [`RVal`] for R's default `print.default` / `show` output (without trailing `\n`).
///
/// # Arguments
/// * `val` - Value to render.
///
/// # Returns
/// Rendered print string.
#[must_use]
pub fn format_rval_for_print(val: &RVal) -> String {
    match val {
        RVal::Null => "NULL".to_owned(),
        RVal::MissingArg => String::new(),
        RVal::Symbol(s) => format_symbol_ident(s),
        RVal::Atomic(vb) => format_atomic_with_attrs(&vb.storage, &vb.attrs),
        RVal::CompactSeq(seq, mode, attrs) => format_compact_seq(seq, *mode, attrs),
        RVal::AltRep(ab) => {
            if ab.vec.len() > 256 {
                format!(
                    "<altrep {} [{} elements]>",
                    ab.vec.typeof_str(),
                    ab.vec.len()
                )
            } else if let Ok(st) = ab.materialize_storage() {
                format_atomic_with_attrs(&st, &ab.attrs)
            } else {
                format!("<altrep {}>", ab.vec.typeof_str())
            }
        }
        RVal::List(lb) => format_list_box(lb, ""),
        RVal::Call(_) => deparse_val(val),
        RVal::Closure(cl) => format_closure(cl),
        RVal::Builtin(name) => format!("function (...)  .Primitive(\"{name}\")"),
        RVal::Env(id) => format!("<environment: #{id}>"),
        RVal::S4(s4) => format_s4_box(val, s4),
        RVal::ExternalPtr(ep) => format!("<pointer: 0x{:x}>", ep.raw_addr()),
        RVal::WeakRef(wid) => format!("<weakref: #{}>", wid.raw()),
    }
}
