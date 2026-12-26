// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Tabular formatting (`print.data.frame`, `format.data.frame`, `str.data.frame`), `summary*`,
//! and row-signature deduplication (`duplicated.data.frame`).

use core::fmt::Write;
use rook_core::{RDouble, RInteger, RLogical};
use rook_eval_core::arith::round_half_even;
use rook_eval_core::coerce::{
    materialize_altrep_to_atomic, to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec,
};
use rook_eval_core::core_types::{RowNamesStorage, build_data_frame_rval};
use rook_eval_core::format::{deparse_val, format_rval_for_print};
use rook_eval_core::value::{AtomicStorage, CompactSeqMode, RAttrs, RVal, VecBox};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Formats each cell of a single column `col` (`nrows` rows) into display strings and alignment flag.
///
/// # Arguments
/// * `col` - Column [`RVal`].
/// * `nrows` - Expected row count.
///
/// # Returns
/// Pair `(formatted_cells, right_align)`.
#[must_use]
pub fn format_df_column_cells(col: &RVal, nrows: usize) -> (Vec<String>, bool) {
    let is_factor = col
        .attrs()
        .and_then(|a| a.class.as_ref())
        .is_some_and(|c| c.iter().any(|s| s == "factor"));
    if is_factor {
        return (format_factor_df_cells(col, nrows), false);
    }

    match col {
        RVal::Atomic(vb) => format_atomic_df_cells(&vb.storage, nrows),
        RVal::CompactSeq(seq, mode, _) => {
            let cells = (0..nrows)
                .map(|i| {
                    let v = seq
                        .get_zero_based(u64::try_from(i).unwrap_or(0))
                        .unwrap_or(0);
                    match mode {
                        CompactSeqMode::Integer => v.to_string(),
                        CompactSeqMode::Double => format_df_double(RDouble::from_f64(
                            rook_rt_core::seq::i64_to_f64_approx(v),
                        )),
                    }
                })
                .collect();
            (cells, true)
        }
        RVal::List(lb) => {
            let cells = (0..nrows)
                .map(|i| {
                    lb.elems
                        .get(i)
                        .map_or_else(|| "NULL".to_owned(), deparse_val)
                })
                .collect();
            (cells, false)
        }
        RVal::AltRep(ab) => materialize_altrep_to_atomic(ab).map_or_else(
            |_| (vec!["<NA>".to_owned(); nrows], false),
            |mat| format_df_column_cells(&mat, nrows),
        ),
        RVal::Null
        | RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => (vec![deparse_val(col); nrows], false),
    }
}

/// Formats `nrows` cells of an S3 `"factor"` column (`"<NA>"` for missing codes).
///
/// # Arguments
/// * `col` - Factor [`RVal`].
/// * `nrows` - Row count.
///
/// # Returns
/// Vector of level label strings.
#[must_use]
fn format_factor_df_cells(col: &RVal, nrows: usize) -> Vec<String> {
    let levels = col
        .attrs()
        .and_then(|a| a.custom.get("levels"))
        .and_then(|v| to_chr_vec(v).ok())
        .unwrap_or_default();
    let mut warns = Vec::new();
    let ints = to_int_vec(col, &mut warns).unwrap_or_default();
    (0..nrows)
        .map(|i| {
            ints.get(i)
                .and_then(|ri| ri.to_finite_i32())
                .and_then(|c| usize::try_from(c).ok())
                .filter(|&u| u >= 1)
                .and_then(|u| levels.get(u.saturating_sub(1)))
                .and_then(Option::clone)
                .unwrap_or_else(|| "<NA>".to_owned())
        })
        .collect()
}

/// Formats `nrows` cells of an unclassed [`AtomicStorage`] column.
///
/// # Arguments
/// * `storage` - Column [`AtomicStorage`].
/// * `nrows` - Row count.
///
/// # Returns
/// `(cells, right_align)`.
#[must_use]
fn format_atomic_df_cells(storage: &AtomicStorage, nrows: usize) -> (Vec<String>, bool) {
    match storage {
        AtomicStorage::Character(chrs) => (
            (0..nrows)
                .map(|i| {
                    chrs.get(i)
                        .and_then(Option::clone)
                        .unwrap_or_else(|| "<NA>".to_owned())
                })
                .collect(),
            false,
        ),
        AtomicStorage::Logical(lgls) => (
            (0..nrows)
                .map(|i| match lgls.get(i).copied().unwrap_or(RLogical::Na) {
                    RLogical::True => "TRUE".to_owned(),
                    RLogical::False => "FALSE".to_owned(),
                    RLogical::Na => "NA".to_owned(),
                })
                .collect(),
            true,
        ),
        AtomicStorage::Integer(ints) => (
            (0..nrows)
                .map(|i| {
                    ints.get(i)
                        .and_then(|ri| ri.to_finite_i32())
                        .map_or_else(|| "NA".to_owned(), |v| v.to_string())
                })
                .collect(),
            true,
        ),
        AtomicStorage::Double(dbls) => (
            (0..nrows)
                .map(|i| format_df_double(dbls.get(i).copied().unwrap_or(RDouble::NA)))
                .collect(),
            true,
        ),
        AtomicStorage::Complex(cplx) => (
            (0..nrows)
                .map(|i| {
                    cplx.get(i).map_or_else(
                        || "NA".to_owned(),
                        |c| {
                            format_rval_for_print(&RVal::scalar_cplx(*c))
                                .trim_start_matches("[1] ")
                                .to_owned()
                        },
                    )
                })
                .collect(),
            true,
        ),
        AtomicStorage::Raw(raws) => (
            (0..nrows)
                .map(|i| format!("{:02x}", raws.get(i).copied().unwrap_or(0)))
                .collect(),
            true,
        ),
    }
}

/// Formats a scalar [`RDouble`] cleanly for tabular display and summaries.
///
/// # Arguments
/// * `d` - Input [`RDouble`].
///
/// # Returns
/// Formatted numeric string (`"NA"`, `"NaN"`, `"Inf"`, `"-Inf"`, or 6-decimal rounded value).
#[must_use]
fn format_df_double(d: RDouble) -> String {
    if d.is_na_real() {
        return "NA".to_owned();
    }
    if d.is_nan_not_na() {
        return "NaN".to_owned();
    }
    let f = d.to_f64();
    if f.is_infinite() {
        return if f.is_sign_positive() {
            "Inf".to_owned()
        } else {
            "-Inf".to_owned()
        };
    }
    let rounded = round_half_even(f, 6);
    if rounded == 0.0 {
        "0".to_owned()
    } else {
        format!("{rounded}")
    }
}

/// Formats a single printed `data.frame` row line with column widths and alignments.
///
/// # Arguments
/// * `row_label` - Optional row-name label (`Some(...)` when `show_row_names = true`).
/// * `rn_width` - Padded width of the row-name column.
/// * `formatted_cols` - `(cells, right_align, col_width)` per column.
/// * `row_idx` - 0-based row index.
///
/// # Returns
/// Trimmed row string.
#[must_use]
fn format_printed_df_row(
    row_label: Option<&str>,
    rn_width: usize,
    formatted_cols: &[(Vec<String>, bool, usize)],
    row_idx: usize,
) -> String {
    let mut row_line = String::new();
    let show_row_names = row_label.is_some();
    if let Some(rlbl) = row_label {
        let _ = write!(row_line, "{rlbl:<rn_width$}");
    }
    for (j, (cells, right_align, w)) in formatted_cols.iter().enumerate() {
        let cell = cells.get(row_idx).map_or("", String::as_str);
        if show_row_names || j > 0 {
            row_line.push(' ');
        }
        if *right_align {
            let _ = write!(row_line, "{cell:>w$}");
        } else {
            let _ = write!(row_line, "{cell:<w$}");
        }
    }
    row_line.trim_end().to_owned()
}

/// Renders a `data.frame` [`RVal`] as R's aligned tabular `print.data.frame` text.
///
/// # Arguments
/// * `df` - `data.frame` [`RVal`].
/// * `show_row_names` - `row.names = TRUE` flag (`false` hides the row-name column).
///
/// # Returns
/// Formatted tabular output string (without trailing newline).
#[must_use]
pub fn render_data_frame_for_print(df: &RVal, show_row_names: bool) -> String {
    let RVal::List(lb) = df else {
        return format_rval_for_print(df);
    };
    let rn = RowNamesStorage::from_list_box(lb);
    let nrows = rn.row_count().get();
    let ncols = lb.elems.len();
    if ncols == 0 {
        return format!("data frame with 0 columns and {nrows} rows");
    }
    let col_names: Vec<String> = (0..ncols)
        .map(|j| {
            lb.attrs
                .names
                .as_ref()
                .and_then(|n| n.get(j))
                .and_then(Option::clone)
                .unwrap_or_else(|| format!("V{}", j.saturating_add(1)))
        })
        .collect();
    if nrows == 0 {
        return format!(
            "[1] {}\n<0 rows> (or 0-length row.names)",
            col_names.join(" ")
        );
    }

    let mut formatted_cols: Vec<(Vec<String>, bool, usize)> = Vec::with_capacity(ncols);
    for (j, col) in lb.elems.iter().enumerate() {
        let (cells, right_align) = format_df_column_cells(col, nrows);
        let hdr_w = col_names.get(j).map_or(0, |s| s.chars().count());
        let max_cell_w = cells.iter().map(|c| c.chars().count()).max().unwrap_or(0);
        formatted_cols.push((cells, right_align, hdr_w.max(max_cell_w)));
    }

    let rn_labels: Vec<String> = if show_row_names {
        (0..nrows).map(|r| rn.label_at(r)).collect()
    } else {
        Vec::new()
    };
    let rn_width = rn_labels
        .iter()
        .map(|s| s.chars().count())
        .max()
        .unwrap_or(0);

    let mut lines = Vec::with_capacity(nrows.saturating_add(1));
    let mut header = String::new();
    if show_row_names {
        let _ = write!(header, "{:width$}", "", width = rn_width);
    }
    for (j, cname) in col_names.iter().enumerate() {
        let (_, right_align, w) = formatted_cols
            .get(j)
            .map_or((false, false, cname.len()), |(_, ra, wid)| {
                (false, *ra, *wid)
            });
        if show_row_names || j > 0 {
            header.push(' ');
        }
        if right_align {
            let _ = write!(header, "{cname:>w$}");
        } else {
            let _ = write!(header, "{cname:<w$}");
        }
    }
    lines.push(header.trim_end().to_owned());

    for r in 0..nrows {
        let rlbl = show_row_names.then(|| rn_labels.get(r).map_or("", String::as_str));
        lines.push(format_printed_df_row(rlbl, rn_width, &formatted_cols, r));
    }
    lines.join("\n")
}

/// Evaluates `format.data.frame(df)` returning a `data.frame` of padded character columns.
///
/// # Arguments
/// * `df` - Input `data.frame` [`RVal`].
///
/// # Returns
/// Formatted character-column `data.frame` [`RVal`].
#[must_use]
pub fn format_data_frame_rval(df: &RVal) -> RVal {
    let RVal::List(lb) = df else {
        return RVal::Null;
    };
    let rn = RowNamesStorage::from_list_box(lb);
    let nrows = rn.row_count().get();
    let ncols = lb.elems.len();
    let mut out_cols = Vec::with_capacity(ncols);
    let mut col_names = Vec::with_capacity(ncols);
    for (j, col) in lb.elems.iter().enumerate() {
        let cname = lb
            .attrs
            .names
            .as_ref()
            .and_then(|n| n.get(j))
            .and_then(Option::clone)
            .unwrap_or_else(|| format!("V{}", j.saturating_add(1)));
        let (cells, right_align) = format_df_column_cells(col, nrows);
        let w = cells.iter().map(|c| c.chars().count()).max().unwrap_or(0);
        let padded: Vec<Option<String>> = cells
            .into_iter()
            .map(|c| {
                Some(if right_align {
                    format!("{c:>w$}")
                } else {
                    format!("{c:<w$}")
                })
            })
            .collect();
        col_names.push(cname);
        out_cols.push(RVal::chr_vec(padded));
    }
    build_data_frame_rval(out_cols, col_names, &rn, None)
}

/// Renders `str.data.frame(df)` returning the structured diagnostic summary text.
///
/// # Arguments
/// * `df` - Input `data.frame` [`RVal`].
///
/// # Returns
/// Multi-line `str()` summary string (without trailing newline).
#[must_use]
pub fn render_str_data_frame(df: &RVal) -> String {
    let RVal::List(lb) = df else {
        return deparse_val(df);
    };
    let rn = RowNamesStorage::from_list_box(lb);
    let nrows = rn.row_count().get();
    let ncols = lb.elems.len();
    let var_word = if ncols == 1 { "variable" } else { "variables" };
    let mut out = format!("'data.frame':\t{nrows} obs. of  {ncols} {var_word}:");
    let max_preview = nrows.min(10);
    for (j, col) in lb.elems.iter().enumerate() {
        let cname = lb
            .attrs
            .names
            .as_ref()
            .and_then(|n| n.get(j))
            .and_then(Option::as_deref)
            .unwrap_or("V");
        let is_fac = col
            .attrs()
            .and_then(|a| a.class.as_ref())
            .is_some_and(|c| c.iter().any(|s| s == "factor"));
        let ty_tag = if is_fac {
            let n_lv = col
                .attrs()
                .and_then(|a| a.custom.get("levels"))
                .map_or(0, RVal::r_len_u64);
            format!("Factor w/ {n_lv} levels")
        } else {
            match col.typeof_str() {
                "integer" => "int".to_owned(),
                "double" => "num".to_owned(),
                "character" => "chr".to_owned(),
                "logical" => "logi".to_owned(),
                other => other.to_owned(),
            }
        };
        let (cells, _) = format_df_column_cells(col, max_preview);
        let preview = if col.typeof_str() == "character" {
            cells
                .into_iter()
                .map(|c| format!("\"{c}\""))
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            cells.join(" ")
        };
        let suffix = if nrows > max_preview { " ..." } else { "" };
        let _ = write!(out, "\n $ {cname}: {ty_tag}  {preview}{suffix}");
    }
    out
}

/// Computes `summary.default(x)` for numeric, logical, factor, and character/other vectors.
///
/// # Arguments
/// * `x` - Input vector [`RVal`].
///
/// # Returns
/// Named `"summaryDefault"` / `"table"` [`RVal`].
#[must_use]
pub fn summary_default_rval(x: &RVal) -> RVal {
    let is_fac = x
        .attrs()
        .and_then(|a| a.class.as_ref())
        .is_some_and(|c| c.iter().any(|s| s == "factor"));
    if is_fac {
        return summary_factor_rval(x);
    }

    match x.typeof_str() {
        "integer" | "double" => summary_numeric_rval(x),
        "logical" => summary_logical_rval(x),
        other => {
            let len_str = x.r_len_u64().to_string();
            let names = vec![
                Some("Length".to_owned()),
                Some("Class".to_owned()),
                Some("Mode".to_owned()),
            ];
            let vals = vec![
                Some(len_str),
                Some(other.to_owned()),
                Some(other.to_owned()),
            ];
            RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Character(vals),
                RAttrs {
                    names: Some(names),
                    class: Some(vec!["summaryDefault".to_owned(), "table".to_owned()]),
                    ..RAttrs::default()
                },
            )))
        }
    }
}

/// Computes `summary.default` frequency table for a `"factor"` vector.
///
/// # Arguments
/// * `x` - Factor [`RVal`].
///
/// # Returns
/// Named integer `"summaryDefault"` [`RVal`].
#[must_use]
fn summary_factor_rval(x: &RVal) -> RVal {
    let levels = x
        .attrs()
        .and_then(|a| a.custom.get("levels"))
        .and_then(|v| to_chr_vec(v).ok())
        .unwrap_or_default();
    let mut counts = vec![0_i32; levels.len()];
    let mut na_cnt = 0_i32;
    let mut warns = Vec::new();
    for ri in to_int_vec(x, &mut warns).unwrap_or_default() {
        if let Some(c) = ri.to_finite_i32()
            && let Ok(u) = usize::try_from(c)
            && u >= 1
            && let Some(slot) = counts.get_mut(u.saturating_sub(1))
        {
            *slot = slot.saturating_add(1);
        } else {
            na_cnt = na_cnt.saturating_add(1);
        }
    }
    let mut names: Vec<Option<String>> = levels
        .into_iter()
        .map(|o| Some(o.unwrap_or_else(|| "NA".to_owned())))
        .collect();
    let mut vals: Vec<RInteger> = counts
        .into_iter()
        .map(|c| RInteger::from_finite_i32(c).unwrap_or(RInteger::ZERO))
        .collect();
    if na_cnt > 0 {
        names.push(Some("NA's".to_owned()));
        vals.push(RInteger::from_finite_i32(na_cnt).unwrap_or(RInteger::ZERO));
    }
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(vals),
        RAttrs {
            names: Some(names),
            class: Some(vec!["summaryDefault".to_owned(), "table".to_owned()]),
            ..RAttrs::default()
        },
    )))
}

/// Computes `summary.default` 6-number summary (`Min.`, `1st Qu.`, `Median`, `Mean`, `3rd Qu.`, `Max.`) for numeric vectors.
///
/// # Arguments
/// * `x` - Numeric [`RVal`].
///
/// # Returns
/// Named double `"summaryDefault"` [`RVal`].
#[must_use]
fn summary_numeric_rval(x: &RVal) -> RVal {
    let mut warns = Vec::new();
    let raw_dbls = to_dbl_vec(x, &mut warns).unwrap_or_default();
    let mut finite: Vec<f64> = Vec::new();
    let mut na_cnt: usize = 0;
    for d in raw_dbls {
        if d.is_na_or_nan() {
            na_cnt = na_cnt.saturating_add(1);
        } else {
            finite.push(d.to_f64());
        }
    }
    finite.sort_by(f64::total_cmp);
    let stats: [RDouble; 6] = if finite.is_empty() {
        [RDouble::NA; 6]
    } else {
        let min_v = finite.first().copied().unwrap_or(0.0);
        let max_v = finite.last().copied().unwrap_or(0.0);
        let q1 = quantile_type7_sorted(&finite, 0.25);
        let med = quantile_type7_sorted(&finite, 0.50);
        let q3 = quantile_type7_sorted(&finite, 0.75);
        let n_f = u32::try_from(finite.len()).map_or(1.0, f64::from);
        let mean_v = finite.iter().copied().sum::<f64>() / n_f;
        [
            RDouble::from_f64(min_v),
            RDouble::from_f64(q1),
            RDouble::from_f64(med),
            RDouble::from_f64(mean_v),
            RDouble::from_f64(q3),
            RDouble::from_f64(max_v),
        ]
    };
    let mut names = vec![
        Some("Min.".to_owned()),
        Some("1st Qu.".to_owned()),
        Some("Median".to_owned()),
        Some("Mean".to_owned()),
        Some("3rd Qu.".to_owned()),
        Some("Max.".to_owned()),
    ];
    let mut out = stats.to_vec();
    if na_cnt > 0 {
        names.push(Some("NA's".to_owned()));
        let na_f = u32::try_from(na_cnt).map_or(0.0, f64::from);
        out.push(RDouble::from_f64(na_f));
    }
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(out),
        RAttrs {
            names: Some(names),
            class: Some(vec!["summaryDefault".to_owned(), "table".to_owned()]),
            ..RAttrs::default()
        },
    )))
}

/// Computes `summary.default` counts (`Mode`, `FALSE`, `TRUE`, `NA's`) for logical vectors.
///
/// # Arguments
/// * `x` - Logical [`RVal`].
///
/// # Returns
/// Named character `"summaryDefault"` [`RVal`].
#[must_use]
fn summary_logical_rval(x: &RVal) -> RVal {
    let lgls = to_lgl_vec(x).unwrap_or_default();
    let mut f_cnt = 0_usize;
    let mut t_cnt = 0_usize;
    let mut na_cnt = 0_usize;
    for l in lgls {
        match l {
            RLogical::False => f_cnt = f_cnt.saturating_add(1),
            RLogical::True => t_cnt = t_cnt.saturating_add(1),
            RLogical::Na => na_cnt = na_cnt.saturating_add(1),
        }
    }
    let mut names = vec![Some("Mode".to_owned())];
    let mut vals = vec![Some("logical".to_owned())];
    if f_cnt > 0 {
        names.push(Some("FALSE".to_owned()));
        vals.push(Some(f_cnt.to_string()));
    }
    if t_cnt > 0 {
        names.push(Some("TRUE".to_owned()));
        vals.push(Some(t_cnt.to_string()));
    }
    if na_cnt > 0 {
        names.push(Some("NA's".to_owned()));
        vals.push(Some(na_cnt.to_string()));
    }
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(vals),
        RAttrs {
            names: Some(names),
            class: Some(vec!["summaryDefault".to_owned(), "table".to_owned()]),
            ..RAttrs::default()
        },
    )))
}

/// Computes R's Hyndman-Fan `type = 7` linear-interpolated quantile on a sorted slice.
///
/// # Arguments
/// * `sorted` - Non-empty ascending `f64` slice.
/// * `prob` - Quantile probability in `[0.0, 1.0]`.
///
/// # Returns
/// Interpolated quantile `f64`.
#[must_use]
fn quantile_type7_sorted(sorted: &[f64], prob: f64) -> f64 {
    let n = sorted.len();
    if n <= 1 {
        return sorted.first().copied().unwrap_or(0.0);
    }
    let span = u32::try_from(n.saturating_sub(1)).map_or(0.0, f64::from);
    let h = span * prob;
    let lo = (0..n.saturating_sub(1))
        .rfind(|&k| u32::try_from(k.saturating_add(1)).is_ok_and(|u| f64::from(u) <= h))
        .map_or(0, |k| k.saturating_add(1));
    let lo_f = u32::try_from(lo).map_or(0.0, f64::from);
    let frac = (h - lo_f).clamp(0.0, 1.0);
    let v_lo = sorted.get(lo).copied().unwrap_or(0.0);
    let v_hi = sorted
        .get(lo.saturating_add(1).min(n.saturating_sub(1)))
        .copied()
        .unwrap_or(v_lo);
    frac.mul_add(v_hi - v_lo, v_lo)
}

/// Computes `summary.data.frame(df)` returning an R `"table"` character matrix summarizing each column.
///
/// # Arguments
/// * `df` - Input `data.frame` [`RVal`].
///
/// # Returns
/// 2-D character `"table"` [`RVal`].
#[must_use]
pub fn summary_data_frame_rval(df: &RVal) -> RVal {
    let RVal::List(lb) = df else {
        return summary_default_rval(df);
    };
    let ncols = lb.elems.len();
    if ncols == 0 {
        return RVal::chr_vec(Vec::new());
    }
    let mut col_entries: Vec<Vec<String>> = Vec::with_capacity(ncols);
    let mut col_headers: Vec<Option<String>> = Vec::with_capacity(ncols);
    let mut max_rows: usize = 0;

    for (j, col) in lb.elems.iter().enumerate() {
        let cname = lb
            .attrs
            .names
            .as_ref()
            .and_then(|n| n.get(j))
            .and_then(Option::clone)
            .unwrap_or_else(|| format!("V{}", j.saturating_add(1)));
        col_headers.push(Some(format!(" {cname}")));

        let s_val = summary_default_rval(col);
        let labels = s_val
            .attrs()
            .and_then(|a| a.names.clone())
            .unwrap_or_default();
        let (val_strs, _) = format_df_column_cells(&s_val, labels.len());
        let lines: Vec<String> = labels
            .into_iter()
            .zip(val_strs)
            .map(|(l_opt, v_s)| {
                let lbl = l_opt.unwrap_or_default();
                format!("{lbl:<8}:{v_s}")
            })
            .collect();
        max_rows = max_rows.max(lines.len());
        col_entries.push(lines);
    }

    let mut flat_col_major: Vec<Option<String>> =
        Vec::with_capacity(max_rows.saturating_mul(ncols));
    for lines in col_entries {
        for r in 0..max_rows {
            flat_col_major.push(lines.get(r).cloned());
        }
    }
    let row_blanks = vec![Some(String::new()); max_rows];
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(flat_col_major),
        RAttrs {
            names: None,
            dim: Some(vec![max_rows, ncols]),
            dimnames: Some(vec![Some(row_blanks), Some(col_headers)]),
            class: Some(vec!["table".to_owned()]),
            custom: BTreeMap::new(),
        },
    )))
}
