// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `data.frame()`, `as.data.frame*()`, `make.names()`, `make.unique()`, and column recycling.

use rook_core::RInteger;
use rook_error::{RookError, RookResult};
use rook_eval_core::coerce::{to_chr_vec, to_int_vec};
use rook_eval_core::core_types::{
    RowCount, RowNamesStorage, as_data_frame_list, build_data_frame_rval, column_obs_len,
    make_single_r_name, make_unique_vec,
};
use rook_eval_core::subset::eval_subset_single;
use rook_eval_core::value::{AtomicStorage, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err};
use rook_eval_core::vm::Vm;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// Converts a character column [`RVal`] into an R `"factor"` vector (sorted unique non-`NA` levels).
///
/// # Arguments
/// * `chr_col` - Character [`RVal`].
///
/// # Returns
/// Factor [`RVal`] (`typeof == "integer"`, `class = "factor"`, `levels` attribute).
#[must_use]
pub(super) fn character_to_factor(chr_col: &RVal) -> RVal {
    let chrs = to_chr_vec(chr_col).unwrap_or_default();
    let mut level_set = BTreeSet::new();
    for s in chrs.iter().flatten() {
        level_set.insert(s.clone());
    }
    let levels: Vec<String> = level_set.into_iter().collect();
    let mut level_index = BTreeMap::new();
    for (i, lv) in levels.iter().enumerate() {
        let code_i32 = i32::try_from(i.saturating_add(1)).unwrap_or(1);
        level_index.insert(
            lv.as_str(),
            RInteger::from_finite_i32(code_i32).unwrap_or(RInteger::NA),
        );
    }
    let codes: Vec<RInteger> = chrs
        .iter()
        .map(|opt| {
            opt.as_deref()
                .and_then(|s| level_index.get(s).copied())
                .unwrap_or(RInteger::NA)
        })
        .collect();
    let mut custom = BTreeMap::new();
    custom.insert(
        "levels".to_owned(),
        RVal::chr_vec(levels.into_iter().map(Some).collect()),
    );
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(codes),
        RAttrs {
            names: None,
            dim: None,
            dimnames: None,
            class: Some(vec!["factor".to_owned()]),
            custom,
        },
    )))
}

/// Recycles a length-1 column `col` to `target_rows` rows (or returns `col` unchanged if already `target_rows`).
///
/// # Arguments
/// * `col` - Column vector (`len == 1` or `len == target_rows`).
/// * `col_name` - Column name for `E1101` diagnostic reporting.
/// * `target_rows` - Target row count.
///
/// # Returns
/// Column of length `target_rows`.
///
/// # Errors
/// Returns [`RookError::DataFrameRowLengthMismatch`] (`E1101`) if `len != 1 && len != target_rows`.
pub fn recycle_column_to_rows(col: &RVal, col_name: &str, target_rows: usize) -> RookResult<RVal> {
    let actual = column_obs_len(col);
    if actual == target_rows {
        return Ok(col.clone());
    }
    if actual != 1 || target_rows == 0 {
        return Err(RookError::DataFrameRowLengthMismatch {
            expected_rows: target_rows,
            column: col_name.to_owned(),
            actual_rows: actual,
        });
    }
    let mut warns = Vec::new();
    let idx: Vec<RInteger> = vec![RInteger::ONE; target_rows];
    eval_subset_single(col, &[RVal::int_vec(idx)], true, &mut warns)
}

/// Mutable expansion accumulator for `data.frame(...)` constructor arguments.
struct DfConstructorAcc {
    /// Synthesize `"Var.<k>"` names for unnamed columns when `true`.
    fix_empty_names: bool,
    /// Convert character columns to `"factor"` when `true`.
    strings_as_factors: bool,
    /// Accumulated `(column_name, column_rval)` pairs.
    out_cols: Vec<(String, RVal)>,
    /// First non-trivial row names discovered on an input `data.frame`, `matrix`, or named vector.
    inferred_rn: Option<RowNamesStorage>,
}

impl DfConstructorAcc {
    /// Expands one `(tag_opt, val)` argument into `self.out_cols`.
    ///
    /// # Arguments
    /// * `tag_opt` - Optional explicit argument name (`a = 1:3`).
    /// * `val` - Argument [`RVal`].
    /// * `pos_idx` - 1-based argument position for fallback naming.
    ///
    /// # Returns
    /// `Ok(())` once columns are appended.
    ///
    /// # Errors
    /// Propagates matrix column-slicing errors.
    fn expand_arg(&mut self, tag_opt: Option<&str>, val: &RVal, pos_idx: usize) -> RookResult<()> {
        let clean_tag = tag_opt.filter(|s| !s.is_empty());
        if let Some(lb) = as_data_frame_list(val) {
            self.expand_data_frame_arg(clean_tag, lb);
            return Ok(());
        }
        if let Some(dims) = val.attrs().and_then(|a| a.dim.clone())
            && dims.len() == 2
        {
            return self.expand_matrix_arg(clean_tag, val, &dims);
        }
        if let RVal::List(lb) = val
            && !lb.is_pairlist
            && !lb.is_expr_vec
            && !val.is_object()
        {
            for (i, elem) in lb.elems.iter().enumerate() {
                let sub_tag = lb
                    .attrs
                    .names
                    .as_ref()
                    .and_then(|n| n.get(i))
                    .and_then(Option::as_deref)
                    .filter(|s| !s.is_empty());
                let combined_tag = match (clean_tag, sub_tag) {
                    (Some(p), Some(s)) => Some(format!("{p}.{s}")),
                    (Some(p), None) => Some(p.to_owned()),
                    (None, Some(s)) => Some(s.to_owned()),
                    (None, None) => None,
                };
                self.expand_arg(combined_tag.as_deref(), elem, pos_idx.saturating_add(i))?;
            }
            return Ok(());
        }

        self.expand_vector_arg(clean_tag, val, pos_idx);
        Ok(())
    }

    /// Appends columns from an embedded `data.frame` argument into `self.out_cols`.
    ///
    /// # Arguments
    /// * `clean_tag` - Optional outer argument tag prefix.
    /// * `lb` - Embedded `data.frame` [`rook_eval_core::value::ListBox`].
    fn expand_data_frame_arg(
        &mut self,
        clean_tag: Option<&str>,
        lb: &rook_eval_core::value::ListBox,
    ) {
        let rn = RowNamesStorage::from_list_box(lb);
        if self.inferred_rn.is_none() && !matches!(rn, RowNamesStorage::CompactAuto(_)) {
            self.inferred_rn = Some(rn);
        }
        for (i, sub_col) in lb.elems.iter().enumerate() {
            let sub_nm = lb
                .attrs
                .names
                .as_ref()
                .and_then(|n| n.get(i))
                .and_then(Option::as_deref)
                .unwrap_or("");
            let nm = match clean_tag {
                Some(prefix) if lb.elems.len() > 1 => format!("{prefix}.{sub_nm}"),
                Some(prefix) => prefix.to_owned(),
                None => sub_nm.to_owned(),
            };
            self.out_cols.push((nm, sub_col.clone()));
        }
    }

    /// Splits a 2-D matrix argument into individual columns in `self.out_cols`.
    ///
    /// # Arguments
    /// * `clean_tag` - Optional outer argument tag prefix.
    /// * `val` - 2-D matrix [`RVal`].
    /// * `dims` - `[nrows, ncols]` dimensions.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates subsetting errors.
    fn expand_matrix_arg(
        &mut self,
        clean_tag: Option<&str>,
        val: &RVal,
        dims: &[usize],
    ) -> RookResult<()> {
        let nrows = dims.first().copied().unwrap_or(0);
        let ncols = dims.get(1).copied().unwrap_or(0);
        if self.inferred_rn.is_none()
            && let Some(Some(rn_vec)) = val.attrs().and_then(|a| a.dimnames.as_ref()?.first())
            && rn_vec.len() == nrows
            && rn_vec.iter().all(Option::is_some)
        {
            let strs: Vec<String> = rn_vec
                .iter()
                .map(|o| o.clone().unwrap_or_default())
                .collect();
            if strs.iter().collect::<BTreeSet<_>>().len() == nrows {
                self.inferred_rn = Some(RowNamesStorage::ExplicitChr(strs));
            }
        }
        let col_dimnames = val
            .attrs()
            .and_then(|a| a.dimnames.as_ref()?.get(1))
            .and_then(Option::as_ref);
        let mut warns = Vec::new();
        for j in 0..ncols {
            let j_1 = RInteger::from_finite_i32(i32::try_from(j.saturating_add(1)).unwrap_or(1))
                .unwrap_or(RInteger::ONE);
            let mut slice = eval_subset_single(
                val,
                &[RVal::MissingArg, RVal::scalar_int(j_1)],
                true,
                &mut warns,
            )?;
            let mut dummy = 0_u64;
            let _ = slice.attrs_mut(&mut dummy).map(|at| {
                at.dim = None;
                at.dimnames = None;
                at.names = None;
            });
            if self.strings_as_factors && slice.typeof_str() == "character" {
                slice = character_to_factor(&slice);
            }
            let base_cn = col_dimnames
                .and_then(|v| v.get(j))
                .and_then(Option::as_deref)
                .map_or_else(
                    || {
                        if ncols == 1 {
                            clean_tag.unwrap_or("V1").to_owned()
                        } else {
                            format!("X{}", j.saturating_add(1))
                        }
                    },
                    str::to_owned,
                );
            let nm = match clean_tag {
                Some(prefix) if ncols > 1 => format!("{prefix}.{base_cn}"),
                _ => base_cn,
            };
            self.out_cols.push((nm, slice));
        }
        Ok(())
    }

    /// Appends a 1-D vector or classed object argument to `self.out_cols`.
    ///
    /// # Arguments
    /// * `clean_tag` - Optional explicit column name.
    /// * `val` - Column [`RVal`].
    /// * `pos_idx` - 1-based positional index.
    fn expand_vector_arg(&mut self, clean_tag: Option<&str>, val: &RVal, pos_idx: usize) {
        let mut col_val = val.clone();
        if self.inferred_rn.is_none()
            && let Some(nms) = col_val.attrs().and_then(|a| a.names.clone())
            && !nms.is_empty()
            && nms.iter().all(Option::is_some)
        {
            let strs: Vec<String> = nms.into_iter().map(Option::unwrap_or_default).collect();
            if strs.iter().collect::<BTreeSet<_>>().len() == strs.len() {
                self.inferred_rn = Some(RowNamesStorage::ExplicitChr(strs));
            }
        }
        if !col_val.is_object() {
            let mut dummy = 0_u64;
            let _ = col_val.attrs_mut(&mut dummy).map(|at| {
                at.names = None;
            });
        }
        if self.strings_as_factors && !col_val.is_object() && col_val.typeof_str() == "character" {
            col_val = character_to_factor(&col_val);
        }
        let col_name = match clean_tag {
            Some(s) => s.to_owned(),
            None if self.fix_empty_names => format!("Var.{pos_idx}"),
            None => String::new(),
        };
        self.out_cols.push((col_name, col_val));
    }
}

/// Evaluates `data.frame(..., row.names = NULL, check.rows = FALSE, check.names = TRUE, fix.empty.names = TRUE, stringsAsFactors = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` argument list.
///
/// # Returns
/// Constructed `data.frame` [`RVal`].
///
/// # Errors
/// Returns [`RookError::DataFrameRowLengthMismatch`] (`E1101`) on incompatible column lengths or
/// [`RookError::Runtime`] on invalid `row.names`.
pub fn construct_data_frame(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    let mut row_names_arg: Option<RVal> = None;
    let mut check_names = true;
    let mut fix_empty_names = true;
    let mut strings_as_factors = false;
    let mut data_items: Vec<(Option<&str>, &RVal)> = Vec::new();

    for (tag, val) in args {
        match tag.as_deref() {
            Some("row.names") => row_names_arg = Some(val.clone()),
            Some("check.rows") => {
                let _ = vm.eval_scalar_cond(val)?;
            }
            Some("check.names") => check_names = vm.eval_scalar_cond(val)?,
            Some("fix.empty.names") => fix_empty_names = vm.eval_scalar_cond(val)?,
            Some("stringsAsFactors") => strings_as_factors = vm.eval_scalar_cond(val)?,
            other => data_items.push((other, val)),
        }
    }

    let mut acc = DfConstructorAcc {
        fix_empty_names,
        strings_as_factors,
        out_cols: Vec::new(),
        inferred_rn: None,
    };
    for (idx, (tag_opt, val)) in data_items.into_iter().enumerate() {
        if matches!(val, RVal::Null) && tag_opt.is_none() {
            continue;
        }
        acc.expand_arg(tag_opt, val, idx.saturating_add(1))?;
    }

    let extracted_rn_col = extract_row_names_column_spec(row_names_arg.as_ref(), &mut acc.out_cols);
    let target_rows = determine_target_df_rows(&acc.out_cols, row_names_arg.as_ref())?;

    let mut cols = Vec::with_capacity(acc.out_cols.len());
    let mut names = Vec::with_capacity(acc.out_cols.len());
    for (nm, col) in acc.out_cols {
        let recycled = recycle_column_to_rows(&col, &nm, target_rows)?;
        names.push(nm);
        cols.push(recycled);
    }

    if check_names {
        let sanitized: Vec<String> = names
            .into_iter()
            .map(|s| {
                if !fix_empty_names && s.is_empty() {
                    s
                } else {
                    make_single_r_name(Some(s.as_str()), true)
                }
            })
            .collect();
        names = make_unique_vec(sanitized, ".");
    }

    let rc = RowCount::new(target_rows);
    let final_rn = if let Some(rn_col) = extracted_rn_col {
        RowNamesStorage::parse_validated(&rn_col, rc)?
    } else if let Some(ref rn_spec) = row_names_arg {
        RowNamesStorage::parse_validated(rn_spec, rc)?
    } else if let Some(inf) = acc.inferred_rn
        && inf.row_count() == rc
    {
        inf
    } else {
        RowNamesStorage::CompactAuto(rc)
    };

    Ok(build_data_frame_rval(cols, names, &final_rn, None))
}

/// Extracts a column from `raw_cols` when `row.names` specifies a single column name or 1-based column index.
///
/// # Arguments
/// * `row_names_arg` - Optional `row.names` argument.
/// * `raw_cols` - Mutable `(name, col_val)` vector.
///
/// # Returns
/// Extracted column [`RVal`] if `row.names` designated one of `raw_cols`.
fn extract_row_names_column_spec(
    row_names_arg: Option<&RVal>,
    raw_cols: &mut Vec<(String, RVal)>,
) -> Option<RVal> {
    let rn_spec = row_names_arg.filter(|v| !matches!(v, RVal::Null))?;
    if rn_spec.r_len_u64() != 1 || !raw_cols.iter().any(|(_, c)| column_obs_len(c) != 1) {
        return None;
    }
    let RVal::Atomic(vb) = rn_spec else {
        return None;
    };
    match &vb.storage {
        AtomicStorage::Character(cv) => {
            let cname = cv.first().and_then(Option::as_ref)?;
            let found_idx = raw_cols.iter().position(|(n, _)| n == cname)?;
            Some(raw_cols.remove(found_idx).1)
        }
        AtomicStorage::Integer(_) | AtomicStorage::Double(_) => {
            let mut warns = Vec::new();
            let iv = to_int_vec(rn_spec, &mut warns).unwrap_or_default();
            let pos1 = iv.first().and_then(|i| i.to_finite_i32())?;
            let u1 = usize::try_from(pos1).ok()?;
            (u1 >= 1 && u1 <= raw_cols.len()).then(|| raw_cols.remove(u1.saturating_sub(1)).1)
        }
        AtomicStorage::Raw(_) | AtomicStorage::Logical(_) | AtomicStorage::Complex(_) => None,
    }
}

/// Computes the target row count across `raw_cols`, rejecting mixing 0-row and non-empty columns.
///
/// # Arguments
/// * `raw_cols` - Expanded `(name, col_val)` slice.
/// * `row_names_arg` - Optional explicit `row.names` [`RVal`].
///
/// # Returns
/// Target row count.
///
/// # Errors
/// Returns [`RookError::DataFrameRowLengthMismatch`] (`E1101`) when a 0-row column is mixed with non-empty columns.
fn determine_target_df_rows(
    raw_cols: &[(String, RVal)],
    row_names_arg: Option<&RVal>,
) -> RookResult<usize> {
    if raw_cols.is_empty() {
        return Ok(row_names_arg
            .filter(|v| !matches!(v, RVal::Null))
            .map_or(0, |v| usize::try_from(v.r_len_u64()).unwrap_or(0)));
    }
    if raw_cols.iter().any(|(_, c)| column_obs_len(c) == 0) {
        for (nm, c) in raw_cols {
            let clen = column_obs_len(c);
            if clen != 0 {
                return Err(RookError::DataFrameRowLengthMismatch {
                    expected_rows: 0,
                    column: nm.clone(),
                    actual_rows: clen,
                });
            }
        }
        return Ok(0);
    }
    Ok(raw_cols
        .iter()
        .map(|(_, c)| column_obs_len(c))
        .max()
        .unwrap_or(0))
}

/// Coerces an arbitrary R value `x` into a `data.frame` (`as.data.frame.*` family).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Coerced `data.frame` [`RVal`].
///
/// # Errors
/// Propagates construction or invalid `row.names` errors.
pub fn coerce_as_data_frame(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let rn_opt = Vm::arg_by_tag_or_pos(args, "row.names", 1).cloned();
    let optional = Vm::arg_by_tag_or_pos(args, "optional", 2)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let strings_as_factors = Vm::arg_by_tag_or_pos(args, "stringsAsFactors", 3)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);

    if let Some(lb) = as_data_frame_list(x) {
        if let Some(rn_val) = rn_opt
            && !matches!(rn_val, RVal::Null)
        {
            let nrows = RowNamesStorage::from_list_box(lb).row_count();
            let validated_rn = RowNamesStorage::parse_validated(&rn_val, nrows)?;
            let col_names = lb.attrs.names.as_ref().map_or_default(|v| {
                v.iter()
                    .enumerate()
                    .map(|(i, o)| {
                        o.clone()
                            .unwrap_or_else(|| format!("V{}", i.saturating_add(1)))
                    })
                    .collect()
            });
            return Ok(build_data_frame_rval(
                lb.elems.clone(),
                col_names,
                &validated_rn,
                lb.attrs.class.clone(),
            ));
        }
        return Ok(x.clone());
    }

    if matches!(x, RVal::Null) {
        return Ok(build_data_frame_rval(
            Vec::new(),
            Vec::new(),
            &RowNamesStorage::CompactAuto(RowCount::ZERO),
            None,
        ));
    }

    let mut df_args = Vec::new();
    if let Some(dims) = x.attrs().and_then(|a| a.dim.as_deref())
        && dims.len() == 2
    {
        df_args.push((None, x.clone()));
    } else if let RVal::List(_) = x {
        df_args.push((None, x.clone()));
    } else {
        let default_col_name = if optional { "" } else { "x" };
        df_args.push((Some(default_col_name.to_owned()), x.clone()));
    }
    if let Some(rn_v) = rn_opt {
        df_args.push((Some("row.names".to_owned()), rn_v));
    }
    df_args.push((Some("check.names".to_owned()), RVal::scalar_bool(!optional)));
    df_args.push((
        Some("fix.empty.names".to_owned()),
        RVal::scalar_bool(!optional),
    ));
    df_args.push((
        Some("stringsAsFactors".to_owned()),
        RVal::scalar_bool(strings_as_factors),
    ));
    construct_data_frame(vm, &df_args)
}

/// Evaluates `make.names(names, unique = FALSE, allow_ = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Syntactically valid character [`EvalOutput`].
///
/// # Errors
/// Propagates character or logical coercion errors.
pub(super) fn eval_make_names(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "names", 0).unwrap_or(&RVal::Null);
    let unique = Vm::arg_by_tag_or_pos(args, "unique", 1)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let allow_u = Vm::arg_by_tag_or_pos(args, "allow_", 2)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);
    let raw_chrs = to_chr_vec(x)?;
    let mut out: Vec<String> = raw_chrs
        .into_iter()
        .map(|opt| make_single_r_name(opt.as_deref(), allow_u))
        .collect();
    if unique {
        out = make_unique_vec(out, ".");
    }
    Ok(EvalOutput::vis(RVal::chr_vec(
        out.into_iter().map(Some).collect(),
    )))
}

/// Evaluates `make.unique(names, sep = ".")`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Deduplicated character [`EvalOutput`].
///
/// # Errors
/// Returns runtime error if `names` contains `NA` or cannot coerce to character.
pub(super) fn eval_make_unique(args: &[(Option<String>, RVal)]) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "names", 0).unwrap_or(&RVal::Null);
    let sep = Vm::arg_by_tag_or_pos(args, "sep", 1)
        .and_then(|v| to_chr_vec(v).ok())
        .and_then(|v| v.first().cloned().flatten())
        .unwrap_or_else(|| ".".to_owned());
    let raw_chrs = to_chr_vec(x)?;
    let mut plain = Vec::with_capacity(raw_chrs.len());
    for opt in raw_chrs {
        let Some(s) = opt else {
            return Err(rt_err("'names' must be a character vector without NA").into());
        };
        plain.push(s);
    }
    let dedup = make_unique_vec(plain, &sep);
    Ok(EvalOutput::vis(RVal::chr_vec(
        dedup.into_iter().map(Some).collect(),
    )))
}
