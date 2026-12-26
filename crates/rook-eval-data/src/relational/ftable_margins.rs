// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Flat contingency tables (`ftable`, `format.ftable`, `print.ftable`).

use super::margins::eval_margin_sums;
use super::tables::{base26_level_label, eval_table_builtin};
use core::fmt::Write;
use rook_core::{RDouble, RInteger};
use rook_error::RookResult;
use rook_eval_core::coerce::{to_chr_vec, to_dbl_vec, to_int_vec};
use rook_eval_core::value::{AtomicStorage, DimNamesList, RAttrs, RVal, VecBox, rt_err};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Prepared `(early_ftable_opt, base_table, row_vars_opt, col_vars_opt)` tuple for `ftable()`.
type PreparedFtableInputs<'a> = (Option<RVal>, RVal, Option<&'a RVal>, Option<&'a RVal>);

/// Extracts `row.vars`, `col.vars`, and the underlying contingency table from `ftable(...)` arguments.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// `(Option<already_finished_ftable>, base_table_rval, row_vars_opt, col_vars_opt)`.
///
/// # Errors
/// Propagates `table(...)` construction errors.
fn prepare_ftable_inputs(args: &[(Option<String>, RVal)]) -> RookResult<PreparedFtableInputs<'_>> {
    let mut row_vars_opt: Option<&RVal> = None;
    let mut col_vars_opt: Option<&RVal> = None;
    let mut table_args: Vec<(Option<String>, RVal)> = Vec::new();
    for (tag, val) in args {
        match tag.as_deref() {
            Some("row.vars") => row_vars_opt = Some(val),
            Some("col.vars") => col_vars_opt = Some(val),
            _ => table_args.push((tag.clone(), val.clone())),
        }
    }
    if let [(_, single)] = table_args.as_slice()
        && single.attrs().and_then(|a| a.dim.as_ref()).is_some()
    {
        if is_ftable_rval(single) && row_vars_opt.is_none() && col_vars_opt.is_none() {
            return Ok((Some(single.clone()), RVal::Null, None, None));
        }
        return Ok((None, single.clone(), row_vars_opt, col_vars_opt));
    }
    let built = eval_table_builtin(&table_args)?;
    Ok((None, built, row_vars_opt, col_vars_opt))
}

/// Evaluates `ftable(..., exclude = c(NA, NaN), row.vars = NULL, col.vars = NULL)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// 2-D flat contingency table [`RVal`] (`class = "ftable"`, `row.vars` and `col.vars` attributes).
///
/// # Errors
/// Propagates invalid `row.vars` / `col.vars` axis specifiers or `table(...)` construction errors.
pub fn eval_ftable_builtin(args: &[(Option<String>, RVal)]) -> RookResult<RVal> {
    let (early_opt, base_tab, row_vars_opt, col_vars_opt) = prepare_ftable_inputs(args)?;
    if let Some(done) = early_opt {
        return Ok(done);
    }

    let dims = base_tab
        .attrs()
        .and_then(|a| a.dim.clone())
        .unwrap_or_default();
    let ndim = dims.len();
    let dn = base_tab.attrs().and_then(|a| a.dimnames.clone());
    let dnn_raw = base_tab
        .attrs()
        .and_then(|a| a.custom.get(".dnn"))
        .and_then(|v| to_chr_vec(v).ok())
        .unwrap_or_default();
    let axis_names: Vec<String> = (0..ndim)
        .map(|ax| {
            dnn_raw
                .get(ax)
                .and_then(Option::as_deref)
                .filter(|s| !s.is_empty())
                .map_or_else(|| format!("Var{}", ax.saturating_add(1)), str::to_owned)
        })
        .collect();

    let (row_axes, col_axes) =
        match resolve_ftable_axes(&base_tab, row_vars_opt, col_vars_opt, &axis_names)? {
            FtableAxesResolution::Collapsed(rval) => return Ok(rval),
            FtableAxesResolution::Axes(rv, cv) => (rv, cv),
        };

    let mut perm: Vec<usize> = row_axes.iter().copied().rev().collect();
    perm.extend(col_axes.iter().copied().rev());

    let n_rows = row_axes
        .iter()
        .map(|&a| dims.get(a).copied().unwrap_or(1))
        .fold(1_usize, usize::saturating_mul);
    let n_cols = col_axes
        .iter()
        .map(|&a| dims.get(a).copied().unwrap_or(1))
        .fold(1_usize, usize::saturating_mul);

    let mut src_strides = Vec::with_capacity(ndim);
    let mut st = 1_usize;
    for &d in &dims {
        src_strides.push(st);
        st = st.saturating_mul(d.max(1));
    }

    let total = n_rows.saturating_mul(n_cols);
    let permuted_storage = permute_atomic_storage(&base_tab, &dims, &src_strides, &perm, total)?;

    let mut custom = BTreeMap::new();
    custom.insert(
        "row.vars".to_owned(),
        build_ftable_vars_list(&row_axes, &axis_names, &dims, dn.as_ref()),
    );
    custom.insert(
        "col.vars".to_owned(),
        build_ftable_vars_list(&col_axes, &axis_names, &dims, dn.as_ref()),
    );
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        permuted_storage,
        RAttrs {
            names: None,
            dim: Some(vec![n_rows, n_cols]),
            dimnames: None,
            class: Some(vec!["ftable".to_owned()]),
            custom,
        },
    ))))
}

/// Resolution outcome when parsing `(row.vars, col.vars)` in `ftable()`.
enum FtableAxesResolution {
    /// Unmentioned axes were summed out recursively into a finished `"ftable"` [`RVal`].
    Collapsed(
        /// Finished `"ftable"` result.
        RVal,
    ),
    /// Resolved 0-based `(row_axes, col_axes)` partition of `0..ndim`.
    Axes(
        /// 0-based row variable axes.
        Vec<usize>,
        /// 0-based column variable axes.
        Vec<usize>,
    ),
}

/// Resolves `(row.vars, col.vars)` against `axis_names`, collapsing omitted margins if needed.
///
/// # Arguments
/// * `base_tab` - Underlying contingency table [`RVal`].
/// * `row_vars_opt` - Optional `row.vars` [`RVal`].
/// * `col_vars_opt` - Optional `col.vars` [`RVal`].
/// * `axis_names` - Axis names of `base_tab`.
///
/// # Returns
/// [`FtableAxesResolution`].
///
/// # Errors
/// Rejects overlapping or out-of-range variable specifications.
fn resolve_ftable_axes(
    base_tab: &RVal,
    row_vars_opt: Option<&RVal>,
    col_vars_opt: Option<&RVal>,
    axis_names: &[String],
) -> RookResult<FtableAxesResolution> {
    let ndim = axis_names.len();
    let parsed_rv = parse_ftable_var_spec(row_vars_opt, axis_names)?;
    let parsed_cv = parse_ftable_var_spec(col_vars_opt, axis_names)?;
    match (parsed_rv, parsed_cv) {
        (None, None) => {
            if ndim <= 1 {
                Ok(FtableAxesResolution::Axes(Vec::new(), (0..ndim).collect()))
            } else {
                Ok(FtableAxesResolution::Axes(
                    (0..ndim.saturating_sub(1)).collect(),
                    vec![ndim.saturating_sub(1)],
                ))
            }
        }
        (Some(rv), None) => {
            let cv = (0..ndim).filter(|ax| !rv.contains(ax)).collect();
            Ok(FtableAxesResolution::Axes(rv, cv))
        }
        (None, Some(cv)) => {
            let rv = (0..ndim).filter(|ax| !cv.contains(ax)).collect();
            Ok(FtableAxesResolution::Axes(rv, cv))
        }
        (Some(rv), Some(cv)) => {
            if rv.iter().any(|ax| cv.contains(ax)) {
                return Err(rt_err("'row.vars' and 'col.vars' cannot overlap"));
            }
            let mut union_axes = rv.clone();
            union_axes.extend_from_slice(&cv);
            if union_axes.len() < ndim {
                let one_based: Vec<RInteger> = union_axes
                    .iter()
                    .map(|&a| {
                        RInteger::from_finite_i32(i32::try_from(a.saturating_add(1)).unwrap_or(1))
                            .unwrap_or(RInteger::ONE)
                    })
                    .collect();
                let collapsed = eval_margin_sums(base_tab, Some(&RVal::int_vec(one_based)))?;
                let row_var_indices: Vec<RInteger> = (1..=rv.len())
                    .map(|k| {
                        RInteger::from_finite_i32(i32::try_from(k).unwrap_or(1))
                            .unwrap_or(RInteger::ONE)
                    })
                    .collect();
                let col_var_indices: Vec<RInteger> = (rv.len().saturating_add(1)
                    ..=union_axes.len())
                    .map(|k| {
                        RInteger::from_finite_i32(i32::try_from(k).unwrap_or(1))
                            .unwrap_or(RInteger::ONE)
                    })
                    .collect();
                return eval_ftable_builtin(&[
                    (None, collapsed),
                    (Some("row.vars".to_owned()), RVal::int_vec(row_var_indices)),
                    (Some("col.vars".to_owned()), RVal::int_vec(col_var_indices)),
                ])
                .map(FtableAxesResolution::Collapsed);
            }
            Ok(FtableAxesResolution::Axes(rv, cv))
        }
    }
}

/// Builds the named `"row.vars"` or `"col.vars"` metadata list for an `"ftable"`.
///
/// # Arguments
/// * `axes` - Selected 0-based axes.
/// * `axis_names` - Full axis name slice.
/// * `dims` - Full dimension slice.
/// * `dn` - Optional source `dimnames`.
///
/// # Returns
/// Named list [`RVal`] of character level vectors.
#[must_use]
fn build_ftable_vars_list(
    axes: &[usize],
    axis_names: &[String],
    dims: &[usize],
    dn: Option<&DimNamesList>,
) -> RVal {
    let mut elems = Vec::with_capacity(axes.len());
    let mut names = Vec::with_capacity(axes.len());
    for &ax in axes {
        names.push(axis_names.get(ax).cloned());
        let ext = dims.get(ax).copied().unwrap_or(0);
        let lvls = dn
            .and_then(|d| d.get(ax))
            .and_then(Option::clone)
            .unwrap_or_else(|| (0..ext).map(|k| Some(base26_level_label(k))).collect());
        elems.push(RVal::chr_vec(lvls));
    }
    RVal::list_with_names(elems, Some(names))
}

/// Returns `true` when `val` inherits S3 class `"ftable"`.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// `true` iff `val` carries `"ftable"` in `attrs.class`.
#[must_use]
fn is_ftable_rval(val: &RVal) -> bool {
    val.attrs()
        .and_then(|a| a.class.as_ref())
        .is_some_and(|c| c.iter().any(|s| s == "ftable"))
}

/// Parses an optional `row.vars` / `col.vars` argument into 0-based axis indices.
///
/// # Arguments
/// * `spec_opt` - Optional [`RVal`].
/// * `axis_names` - Axis names of the source table.
///
/// # Returns
/// `Ok(None)` when `spec_opt` is `None` or `NULL`, otherwise `Ok(Some(indices))`.
///
/// # Errors
/// Returns runtime error on out-of-range indices or unknown axis names.
fn parse_ftable_var_spec(
    spec_opt: Option<&RVal>,
    axis_names: &[String],
) -> RookResult<Option<Vec<usize>>> {
    let Some(spec) = spec_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) else {
        return Ok(None);
    };
    let ndim = axis_names.len();
    let mut out = Vec::new();
    if spec.typeof_str() == "character" {
        for opt_s in to_chr_vec(spec).unwrap_or_default() {
            let s = opt_s.unwrap_or_default();
            let pos = axis_names
                .iter()
                .position(|nm| *nm == s)
                .ok_or_else(|| rt_err(format!("unknown variable name '{s}' in 'ftable'")))?;
            if !out.contains(&pos) {
                out.push(pos);
            }
        }
    } else {
        let mut warns = Vec::new();
        for ri in to_int_vec(spec, &mut warns)? {
            let idx1 = ri
                .to_finite_i32()
                .ok_or_else(|| rt_err("NA in 'row.vars' / 'col.vars'"))?;
            let idx0 = usize::try_from(idx1.saturating_sub(1))
                .ok()
                .filter(|&u| u < ndim)
                .ok_or_else(|| rt_err("incorrect specification for 'row.vars' / 'col.vars'"))?;
            if !out.contains(&idx0) {
                out.push(idx0);
            }
        }
    }
    Ok(Some(out))
}

/// Permutes an integer or double array payload according to 0-based axis permutation `perm`.
///
/// # Arguments
/// * `arr` - Source atomic array [`RVal`].
/// * `dims` - Source dimension extents.
/// * `src_strides` - Column-major strides of `arr`.
/// * `perm` - 0-based permutation of `0..dims.len()`.
/// * `total` - Total element count.
///
/// # Returns
/// Permuted [`AtomicStorage`].
///
/// # Errors
/// Propagates numeric coercion errors.
fn permute_atomic_storage(
    arr: &RVal,
    dims: &[usize],
    src_strides: &[usize],
    perm: &[usize],
    total: usize,
) -> RookResult<AtomicStorage> {
    let compute_src_idx = |mut dst_flat: usize| -> usize {
        let mut src_flat = 0_usize;
        for &ax in perm {
            let ext = dims.get(ax).copied().unwrap_or(1).max(1);
            let coord = dst_flat.checked_rem(ext).unwrap_or(0);
            dst_flat = dst_flat.checked_div(ext).unwrap_or(0);
            src_flat = src_flat
                .saturating_add(coord.saturating_mul(src_strides.get(ax).copied().unwrap_or(1)));
        }
        src_flat
    };

    let mut warns = Vec::new();
    if matches!(arr.typeof_str(), "integer" | "logical") {
        let ints = to_int_vec(arr, &mut warns)?;
        let out: Vec<RInteger> = (0..total)
            .map(|dst| {
                ints.get(compute_src_idx(dst))
                    .copied()
                    .unwrap_or(RInteger::NA)
            })
            .collect();
        Ok(AtomicStorage::Integer(out))
    } else {
        let dbls = to_dbl_vec(arr, &mut warns)?;
        let out: Vec<RDouble> = (0..total)
            .map(|dst| {
                dbls.get(compute_src_idx(dst))
                    .copied()
                    .unwrap_or(RDouble::NA)
            })
            .collect();
        Ok(AtomicStorage::Double(out))
    }
}

/// Builds the 2-D character matrix for `format.ftable(x, quote = TRUE)` and display lines for `print.ftable`.
///
/// # Arguments
/// * `x` - `"ftable"` [`RVal`].
/// * `quote` - Whether strings in the formatted character matrix are wrapped in `"..."`.
///
/// # Returns
/// `(character_matrix_rval, rendered_print_string)`.
///
/// # Errors
/// Returns runtime error if `x` does not inherit `"ftable"`.
pub fn format_ftable_rval(x: &RVal, quote: bool) -> RookResult<(RVal, String)> {
    if !is_ftable_rval(x) {
        return Err(rt_err("'x' must be an \"ftable\" object"));
    }
    let dims = x.attrs().and_then(|a| a.dim.clone()).unwrap_or_default();
    let nr = dims.first().copied().unwrap_or(0);
    let nc = dims.get(1).copied().unwrap_or(0);

    let row_vars = extract_ftable_vars_attr(x, "row.vars");
    let col_vars = extract_ftable_vars_attr(x, "col.vars");

    let header_rows = col_vars.len().max(usize::from(!row_vars.is_empty()));
    let total_rows = header_rows.saturating_add(nr);
    let total_cols = row_vars.len().max(1).saturating_add(nc);
    let lead_cols = total_cols.saturating_sub(nc);

    let mut grid = vec![vec![String::new(); total_cols]; total_rows];
    populate_ftable_headers(
        &mut grid,
        &row_vars,
        &col_vars,
        (nr, nc, header_rows, lead_cols),
    );

    let val_strs: Vec<String> = to_chr_vec(x)?
        .into_iter()
        .map(|o| o.as_deref().unwrap_or("NA").to_owned())
        .collect();
    for c in 0..nc {
        for r in 0..nr {
            let flat = c.saturating_mul(nr).saturating_add(r);
            let s = val_strs.get(flat).cloned().unwrap_or_default();
            let _ = grid
                .get_mut(header_rows.saturating_add(r))
                .and_then(|drow| drow.get_mut(lead_cols.saturating_add(c)))
                .map(|cell| *cell = s);
        }
    }

    Ok(render_ftable_grid(&grid, lead_cols, quote))
}

/// Extracts `(var_name, level_labels)` pairs from `"row.vars"` or `"col.vars"` on an `"ftable"`.
///
/// # Arguments
/// * `x` - `"ftable"` [`RVal`].
/// * `key` - `"row.vars"` or `"col.vars"`.
///
/// # Returns
/// Vector of `(name, levels)` tuples.
#[must_use]
fn extract_ftable_vars_attr(x: &RVal, key: &str) -> Vec<(String, Vec<String>)> {
    let Some(RVal::List(lb)) = x.attrs().and_then(|a| a.custom.get(key)) else {
        return Vec::new();
    };
    lb.elems
        .iter()
        .enumerate()
        .map(|(i, el)| {
            let nm = lb
                .attrs
                .names
                .as_ref()
                .and_then(|n| n.get(i))
                .and_then(Option::clone)
                .unwrap_or_default();
            let lvls = to_chr_vec(el)
                .unwrap_or_default()
                .into_iter()
                .map(|o| o.as_deref().unwrap_or("NA").to_owned())
                .collect();
            (nm, lvls)
        })
        .collect()
}

/// Populates column headers and hierarchical row labels in an `ftable` display `grid`.
///
/// # Arguments
/// * `grid` - Mutable 2-D string table.
/// * `row_vars` - `(name, levels)` for row variables.
/// * `col_vars` - `(name, levels)` for column variables.
/// * `geom` - `(nr, nc, header_rows, lead_cols)` geometry tuple.
fn populate_ftable_headers(
    grid: &mut [Vec<String>],
    row_vars: &[(String, Vec<String>)],
    col_vars: &[(String, Vec<String>)],
    geom: (usize, usize, usize, usize),
) {
    let (nr, nc, header_rows, lead_cols) = geom;
    let mut col_repeat_after = nc;
    let mut col_cycles = 1_usize;
    for (cv_idx, (cv_name, cv_lvls)) in col_vars.iter().enumerate() {
        let lvl_cnt = cv_lvls.len().max(1);
        col_repeat_after = col_repeat_after.checked_div(lvl_cnt).unwrap_or(1).max(1);
        let _ = grid.get_mut(cv_idx).map(|hrow| {
            let _ = hrow
                .get_mut(lead_cols.saturating_sub(1))
                .map(|name_cell| name_cell.clone_from(cv_name));
            let mut c_cursor = 0_usize;
            for _ in 0..col_cycles {
                for lv in cv_lvls {
                    let _ = hrow
                        .get_mut(lead_cols.saturating_add(c_cursor))
                        .map(|cell| cell.clone_from(lv));
                    c_cursor = c_cursor.saturating_add(col_repeat_after);
                }
            }
        });
        col_cycles = col_cycles.saturating_mul(lvl_cnt);
    }

    if !row_vars.is_empty() {
        let _ = grid.get_mut(header_rows.saturating_sub(1)).map(|bot_hdr| {
            for (rv_idx, (rv_name, _)) in row_vars.iter().enumerate() {
                let _ = bot_hdr.get_mut(rv_idx).map(|cell| {
                    if cell.is_empty() {
                        cell.clone_from(rv_name);
                    } else {
                        *cell = format!("{rv_name} \\ {cell}");
                    }
                });
            }
        });
    }

    let mut row_repeat_after = nr;
    let mut row_cycles = 1_usize;
    for (rv_idx, (_, rv_lvls)) in row_vars.iter().enumerate() {
        let lvl_cnt = rv_lvls.len().max(1);
        row_repeat_after = row_repeat_after.checked_div(lvl_cnt).unwrap_or(1).max(1);
        let mut r_cursor = 0_usize;
        for _ in 0..row_cycles {
            for lv in rv_lvls {
                let _ = grid
                    .get_mut(header_rows.saturating_add(r_cursor))
                    .and_then(|drow| drow.get_mut(rv_idx))
                    .map(|cell| cell.clone_from(lv));
                r_cursor = r_cursor.saturating_add(row_repeat_after);
            }
        }
        row_cycles = row_cycles.saturating_mul(lvl_cnt);
    }
}

/// Aligns `grid` columns into `(character_matrix_rval, rendered_print_string)` for `format.ftable`.
///
/// # Arguments
/// * `grid` - Populated 2-D string table.
/// * `lead_cols` - Number of left-aligned row-label columns.
/// * `quote` - Wrap matrix cells in `"..."` when `true`.
///
/// # Returns
/// `(character_matrix_rval, rendered_print_string)`.
#[must_use]
fn render_ftable_grid(grid: &[Vec<String>], lead_cols: usize, quote: bool) -> (RVal, String) {
    let total_rows = grid.len();
    let total_cols = grid.first().map_or(0, Vec::len);
    let mut col_widths = vec![1_usize; total_cols];
    for row in grid {
        for (c, s) in row.iter().enumerate() {
            let _ = col_widths.get_mut(c).map(|w| *w = (*w).max(s.len()));
        }
    }

    let mut rendered = String::new();
    for (r_idx, row) in grid.iter().enumerate() {
        if r_idx > 0 {
            rendered.push('\n');
        }
        for (c_idx, s) in row.iter().enumerate() {
            if c_idx > 0 {
                rendered.push(' ');
            }
            let w = col_widths.get(c_idx).copied().unwrap_or(1);
            if c_idx < lead_cols {
                let _ = write!(rendered, "{s:<w$}");
            } else {
                let _ = write!(rendered, "{s:>w$}");
            }
        }
    }

    let mut col_major_cells = Vec::with_capacity(total_rows.saturating_mul(total_cols));
    for c in 0..total_cols {
        let w = col_widths.get(c).copied().unwrap_or(1);
        for r in 0..total_rows {
            let raw = grid
                .get(r)
                .and_then(|rw| rw.get(c))
                .map_or("", String::as_str);
            let padded = if c < lead_cols {
                format!("{raw:<w$}")
            } else {
                format!("{raw:>w$}")
            };
            let cell = if quote {
                format!("\"{padded}\"")
            } else {
                padded
            };
            col_major_cells.push(Some(cell));
        }
    }

    let mat = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(col_major_cells),
        RAttrs {
            names: None,
            dim: Some(vec![total_rows, total_cols]),
            dimnames: None,
            class: None,
            custom: BTreeMap::new(),
        },
    )));
    (mat, rendered)
}
