// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Cross-tabulated contingency tables (`table`, `is.table`, `as.table*`, `print.table`,
//! `as.data.frame.table`, and formula-driven `xtabs`).

pub use super::ftable_margins::{eval_ftable_builtin, format_ftable_rval};
pub use super::margins::{eval_addmargins_builtin, eval_margin_sums, eval_proportions};

use super::aggregate_reshape::{collect_plus_terms, resolve_formula_keep_rows};
use super::extract_df_col_names;
use super::factors::{
    FactorParts, build_factor_rval, coerce_to_factor_parts, drop_unused_factor_levels,
    level_index_of_code,
};
use crate::dataframe::{
    RowCount, RowNamesStorage, as_data_frame_list, build_data_frame_rval, column_obs_len,
    populate_data_mask_env,
};
use rook_core::{RDouble, RInteger};
use rook_error::RookResult;
use rook_eval_core::coerce::{materialize_altrep_to_atomic, to_chr_vec, to_dbl_vec, to_int_vec};
use rook_eval_core::format::{deparse_val, format_rval_for_print};
use rook_eval_core::subset::eval_subset_single;
use rook_eval_core::value::{
    AtomicStorage, CompactSeqMode, DimNamesList, EvalOutput, FlowResult, RAttrs, RVal, VecBox,
    rt_err,
};
use rook_eval_core::vm::Vm;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// Strongly-typed `useNA` policy for R's `table()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TableUseNaMode {
    /// Exclude `NA` cells (`useNA = "no"`).
    No,
    /// Include an `NA` level iff at least one observation is `NA` (`useNA = "ifany"`).
    IfAny,
    /// Always append an `NA` level (`useNA = "always"`).
    Always,
}

/// Parses the `useNA` string option (`"no"`, `"ifany"`, `"always"`, supporting prefix matching).
///
/// # Arguments
/// * `val_opt` - Optional `useNA` [`RVal`].
/// * `exclude_is_null` - Whether `exclude = NULL` was explicitly passed.
///
/// # Returns
/// [`TableUseNaMode`].
///
/// # Errors
/// Returns runtime error on unrecognized `useNA` values.
fn parse_use_na_mode(val_opt: Option<&RVal>, exclude_is_null: bool) -> RookResult<TableUseNaMode> {
    let Some(v) = val_opt else {
        return Ok(if exclude_is_null {
            TableUseNaMode::IfAny
        } else {
            TableUseNaMode::No
        });
    };
    let s = to_chr_vec(v)?
        .first()
        .cloned()
        .flatten()
        .unwrap_or_default();
    if "no".starts_with(s.as_str()) && !s.is_empty() {
        Ok(TableUseNaMode::No)
    } else if "ifany".starts_with(s.as_str()) && !s.is_empty() {
        Ok(TableUseNaMode::IfAny)
    } else if "always".starts_with(s.as_str()) && !s.is_empty() {
        Ok(TableUseNaMode::Always)
    } else {
        Err(rt_err(format!("invalid 'useNA' value: '{s}'")))
    }
}

/// Prepared axis levels and 0-based observation bin assignments for one variable in `table` / `xtabs`.
struct PreparedTableAxis {
    /// Axis levels (`None` represents the `NA` level).
    levels: Vec<Option<String>>,
    /// Per-observation 0-based level index (`None` when observation is excluded).
    bins: Vec<Option<usize>>,
}

/// Prepares levels and 0-based bin indices for a single cross-tabulated variable.
///
/// # Arguments
/// * `val` - Factor or atomic vector [`RVal`].
/// * `excluded_strs` - Non-`NA` string values to omit from levels.
/// * `exclude_na` - Whether `NA` is listed in `exclude`.
/// * `use_na` - [`TableUseNaMode`] policy.
/// * `drop_unused` - Whether unused factor levels are dropped prior to tabulation.
///
/// # Returns
/// [`PreparedTableAxis`].
///
/// # Errors
/// Propagates character coercion errors.
fn prepare_single_table_axis(
    val: &RVal,
    excluded_strs: &BTreeSet<String>,
    exclude_na: bool,
    use_na: TableUseNaMode,
    drop_unused: bool,
) -> RookResult<PreparedTableAxis> {
    let base_fp = {
        let fp = coerce_to_factor_parts(val)?;
        if drop_unused {
            drop_unused_factor_levels(&fp)
        } else {
            fp
        }
    };
    let mut kept_levels: Vec<Option<String>> = Vec::new();
    let mut old_to_new: Vec<Option<usize>> = Vec::with_capacity(base_fp.levels.len());
    for lv in &base_fp.levels {
        if excluded_strs.contains(lv) {
            old_to_new.push(None);
        } else {
            old_to_new.push(Some(kept_levels.len()));
            kept_levels.push(Some(lv.clone()));
        }
    }

    let mut obs_is_na = Vec::with_capacity(base_fp.codes.len());
    let mut bins: Vec<Option<usize>> = Vec::with_capacity(base_fp.codes.len());
    let mut saw_na = false;
    for &c in &base_fp.codes {
        if let Some(idx0) = level_index_of_code(c, base_fp.levels.len()) {
            let mapped = old_to_new.get(idx0).copied().flatten();
            obs_is_na.push(false);
            bins.push(mapped);
        } else {
            obs_is_na.push(true);
            saw_na = true;
            bins.push(None);
        }
    }

    let include_na_level = match use_na {
        TableUseNaMode::Always => true,
        TableUseNaMode::IfAny => saw_na,
        TableUseNaMode::No => !exclude_na && saw_na,
    };
    if include_na_level {
        let na_idx = kept_levels.len();
        kept_levels.push(None);
        for (slot, &was_na) in bins.iter_mut().zip(&obs_is_na) {
            if was_na {
                *slot = Some(na_idx);
            }
        }
    }

    Ok(PreparedTableAxis {
        levels: kept_levels,
        bins,
    })
}

/// Evaluates `table(..., exclude, useNA = c("no", "ifany", "always"), dnn, deparse.level = 1)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Cross-tabulated integer `"table"` array [`RVal`].
///
/// # Errors
/// Propagates empty arguments, mismatched input lengths, or invalid `useNA` errors.
pub fn eval_table_builtin(args: &[(Option<String>, RVal)]) -> RookResult<RVal> {
    let mut exclude_opt: Option<&RVal> = None;
    let mut use_na_opt: Option<&RVal> = None;
    let mut dnn_opt: Option<&RVal> = None;
    let mut inputs: Vec<(Option<String>, RVal)> = Vec::new();
    for (tag, val) in args {
        match tag.as_deref() {
            Some("exclude") => exclude_opt = Some(val),
            Some("useNA") => use_na_opt = Some(val),
            Some("dnn") => dnn_opt = Some(val),
            Some("deparse.level") => {}
            _ => inputs.push((tag.clone(), val.clone())),
        }
    }
    if inputs.len() == 1
        && let Some((outer_tag, RVal::List(lb))) = inputs.first().cloned()
    {
        inputs.clear();
        for (j, el) in lb.elems.iter().enumerate() {
            let sub_nm = lb
                .attrs
                .names
                .as_ref()
                .and_then(|n| n.get(j))
                .cloned()
                .flatten()
                .or_else(|| outer_tag.clone());
            inputs.push((sub_nm, el.clone()));
        }
    }
    if inputs.is_empty() {
        return Err(rt_err("nothing to tabulate"));
    }

    let exclude_is_null = matches!(exclude_opt, Some(RVal::Null));
    let use_na = parse_use_na_mode(use_na_opt, exclude_is_null)?;
    let (excluded_strs, exclude_na) = parse_table_exclude_set(exclude_opt, use_na)?;

    let explicit_dnn: Option<Vec<Option<String>>> = match dnn_opt {
        Some(dv) if !matches!(dv, RVal::Null) => Some(to_chr_vec(dv)?),
        _ => None,
    };
    let dnn_vec: Vec<Option<String>> = (0..inputs.len())
        .map(|j| {
            explicit_dnn
                .as_ref()
                .and_then(|d| d.get(j))
                .cloned()
                .flatten()
                .or_else(|| inputs.get(j).and_then(|(t, _)| t.clone()))
                .or_else(|| Some(String::new()))
        })
        .collect();

    let axes = prepare_and_validate_table_axes(&inputs, &excluded_strs, exclude_na, use_na, false)?;
    Ok(tally_integer_contingency_table(
        &axes,
        &dnn_vec,
        vec!["table".to_owned()],
    ))
}

/// Parses `exclude` option in `table()` into `(excluded_non_na_strings, exclude_na)`.
///
/// # Arguments
/// * `exclude_opt` - Optional `exclude` [`RVal`].
/// * `use_na` - Active [`TableUseNaMode`].
///
/// # Returns
/// `(excluded_strings, exclude_na)`.
///
/// # Errors
/// Propagates character coercion errors.
fn parse_table_exclude_set(
    exclude_opt: Option<&RVal>,
    use_na: TableUseNaMode,
) -> RookResult<(BTreeSet<String>, bool)> {
    match exclude_opt {
        None => Ok((BTreeSet::new(), matches!(use_na, TableUseNaMode::No))),
        Some(RVal::Null) => Ok((BTreeSet::new(), false)),
        Some(ev) => {
            let chrs = to_chr_vec(ev)?;
            let mut set = BTreeSet::new();
            let mut has_na = false;
            for item in chrs {
                if let Some(s) = item {
                    set.insert(s);
                } else {
                    has_na = true;
                }
            }
            Ok((set, has_na))
        }
    }
}

/// Evaluates `as.table(x)` and `as.table.default(x)`.
///
/// # Arguments
/// * `args` - Evaluated `[x]` argument.
///
/// # Returns
/// `"table"`-classed atomic array [`RVal`].
///
/// # Errors
/// Rejects non-atomic inputs that cannot be coerced to a table.
pub(super) fn eval_as_table(args: &[(Option<String>, RVal)]) -> RookResult<RVal> {
    let raw_x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
    let mut x = match raw_x {
        RVal::Atomic(_) => raw_x,
        RVal::CompactSeq(_, CompactSeqMode::Integer, _) => {
            let mut warns = Vec::new();
            RVal::int_vec(to_int_vec(&raw_x, &mut warns)?)
        }
        RVal::CompactSeq(_, CompactSeqMode::Double, _) => {
            let mut warns = Vec::new();
            RVal::dbl_vec(to_dbl_vec(&raw_x, &mut warns)?)
        }
        RVal::AltRep(ref ab) => materialize_altrep_to_atomic(ab)?,
        RVal::Null
        | RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => {
            return Err(rt_err("cannot coerce to a table"));
        }
    };
    let has_dim = x.attrs().and_then(|a| a.dim.as_ref()).is_some();
    let len = usize::try_from(x.r_len_u64()).unwrap_or(0);
    let orig_names = x.attrs().and_then(|a| a.names.clone());
    let mut dummy = 0_u64;
    let _ = x.attrs_mut(&mut dummy).map(|at| {
        if !has_dim {
            at.dim = Some(vec![len]);
            let axis_lbls = orig_names
                .unwrap_or_else(|| (0..len).map(|k| Some(base26_level_label(k))).collect());
            at.dimnames = Some(vec![Some(axis_lbls)]);
            at.names = None;
        }
        at.class = Some(vec!["table".to_owned()]);
    });
    Ok(x)
}

/// Validates equal observation lengths and prepares [`PreparedTableAxis`] descriptors for all inputs.
///
/// # Arguments
/// * `inputs` - `(optional_name, RVal)` variable list.
/// * `excluded_strs` - Excluded level strings.
/// * `exclude_na` - Whether `NA` is excluded.
/// * `use_na` - [`TableUseNaMode`].
/// * `drop_unused` - Whether unused factor levels are dropped.
///
/// # Returns
/// `Vec<PreparedTableAxis>`.
///
/// # Errors
/// Returns runtime error if input lengths differ.
fn prepare_and_validate_table_axes(
    inputs: &[(Option<String>, RVal)],
    excluded_strs: &BTreeSet<String>,
    exclude_na: bool,
    use_na: TableUseNaMode,
    drop_unused: bool,
) -> RookResult<Vec<PreparedTableAxis>> {
    let mut axes = Vec::with_capacity(inputs.len());
    let mut expected_len: Option<usize> = None;
    for (_, val) in inputs {
        let ax = prepare_single_table_axis(val, excluded_strs, exclude_na, use_na, drop_unused)?;
        if let Some(exp) = expected_len {
            if ax.bins.len() != exp {
                return Err(rt_err("all arguments must have the same length"));
            }
        } else {
            expected_len = Some(ax.bins.len());
        }
        axes.push(ax);
    }
    Ok(axes)
}

/// Tallies unweighted 32-bit integer frequency counts into a multi-way `"table"` [`RVal`].
///
/// # Arguments
/// * `axes` - Prepared [`PreparedTableAxis`] slice.
/// * `dnn` - Axis dimension names.
/// * `classes` - S3 class vector (`vec!["table"]` or `vec!["xtabs", "table"]`).
///
/// # Returns
/// Multi-way integer `"table"` [`RVal`].
#[must_use]
fn tally_integer_contingency_table(
    axes: &[PreparedTableAxis],
    dnn: &[Option<String>],
    classes: Vec<String>,
) -> RVal {
    let extents: Vec<usize> = axes.iter().map(|a| a.levels.len()).collect();
    let total_cells = extents.iter().copied().fold(1_usize, usize::saturating_mul);
    let n_obs = axes.first().map_or(0, |a| a.bins.len());
    let mut counts = vec![0_i32; total_cells];

    if total_cells > 0 {
        for i in 0..n_obs {
            let mut flat = 0_usize;
            let mut stride = 1_usize;
            let mut valid = true;
            for (j, ax) in axes.iter().enumerate() {
                if let Some(Some(b)) = ax.bins.get(i).copied() {
                    flat = flat.saturating_add(b.saturating_mul(stride));
                    stride = stride.saturating_mul(extents.get(j).copied().unwrap_or(1));
                } else {
                    valid = false;
                    break;
                }
            }
            if valid {
                let _ = counts
                    .get_mut(flat)
                    .map(|slot| *slot = slot.saturating_add(1));
            }
        }
    }

    let rints: Vec<RInteger> = counts
        .into_iter()
        .map(|c| RInteger::from_finite_i32(c).unwrap_or(RInteger::NA))
        .collect();
    let dimnames: DimNamesList = axes.iter().map(|a| Some(a.levels.clone())).collect();
    let mut custom = BTreeMap::new();
    custom.insert(".dnn".to_owned(), RVal::chr_vec(dnn.to_vec()));
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(rints),
        RAttrs {
            names: None,
            dim: Some(extents),
            dimnames: Some(dimnames),
            class: Some(classes),
            custom,
        },
    )))
}

/// Evaluates `xtabs(formula = ~., data = parent.frame(), subset, addNA = FALSE, drop.unused.levels = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Cross-tabulated `"xtabs"`, `"table"` array [`RVal`].
///
/// # Errors
/// Propagates invalid formula, missing variables, or coercion errors.
pub fn eval_xtabs_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    let formula_val = Vm::arg_by_tag_or_pos(args, "formula", 0)
        .ok_or_else(|| rt_err("argument \"formula\" is missing, with no default"))?;
    let RVal::Call(lc) = formula_val else {
        return Err(rt_err("'formula' must be a formula").into());
    };
    if !matches!(&lc.head, RVal::Symbol(s) if s == "~") {
        return Err(rt_err("'formula' must be a '~' formula").into());
    }
    let form_env = if let Some(RVal::Env(eid)) = lc.attrs.custom.get(".Environment") {
        *eid
    } else {
        env_id
    };
    let data_opt = Vm::arg_by_tag_or_pos(args, "data", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let subset_opt = Vm::arg_by_tag_or_pos(args, "subset", 2)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let add_na = Vm::arg_by_tag_or_pos(args, "addNA", usize::MAX)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let drop_unused = Vm::arg_by_tag_or_pos(args, "drop.unused.levels", usize::MAX)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);

    let (lhs_opt, rhs_expr) = if lc.args.len() >= 2 {
        (
            lc.args.first().map(|(_, v)| v),
            lc.args.get(1).map_or(&RVal::Null, |(_, v)| v),
        )
    } else {
        (None, lc.args.first().map_or(&RVal::Null, |(_, v)| v))
    };

    let mask_env = data_opt.map_or(form_env, |dv| populate_data_mask_env(vm, dv, form_env));
    let (filtered_lhs, filtered_rhs, rhs_names) =
        evaluate_xtabs_columns(vm, lhs_opt, rhs_expr, data_opt, subset_opt, mask_env)?;

    let use_na = if add_na {
        TableUseNaMode::IfAny
    } else {
        TableUseNaMode::No
    };
    let axes = prepare_and_validate_table_axes(
        &filtered_rhs,
        &BTreeSet::new(),
        !add_na,
        use_na,
        drop_unused,
    )
    .unwrap_or_default();
    let dnn: Vec<Option<String>> = rhs_names.into_iter().map(Some).collect();
    let classes = vec!["xtabs".to_owned(), "table".to_owned()];

    let Some(weights_val) = filtered_lhs else {
        return Ok(tally_integer_contingency_table(&axes, &dnn, classes));
    };
    tally_weighted_xtabs(vm, &weights_val, &axes, dnn, classes, env_id)
}

/// Evaluated `(filtered_lhs, filtered_rhs_tagged, rhs_names)` columns for `xtabs()`.
type XtabsEvaluatedCols = (Option<RVal>, Vec<(Option<String>, RVal)>, Vec<String>);

/// Evaluates `xtabs()` response and classifying formula columns in `mask_env` and filters by `subset`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `lhs_opt` - Optional response variable expression.
/// * `rhs_expr` - Right-hand side classifying expression.
/// * `data_opt` - Optional `data` argument.
/// * `subset_opt` - Optional `subset` argument.
/// * `mask_env` - Data mask environment id.
///
/// # Returns
/// `(filtered_lhs, filtered_rhs_tagged, rhs_names)`.
///
/// # Errors
/// Propagates missing variables, differing lengths, or subsetting errors.
fn evaluate_xtabs_columns(
    vm: &mut Vm,
    lhs_opt: Option<&RVal>,
    rhs_expr: &RVal,
    data_opt: Option<&RVal>,
    subset_opt: Option<&RVal>,
    mask_env: u32,
) -> FlowResult<XtabsEvaluatedCols> {
    let df_cols: Vec<(String, RVal)> = data_opt.and_then(as_data_frame_list).map_or_default(|lb| {
        extract_df_col_names(lb)
            .into_iter()
            .zip(lb.elems.iter().cloned())
            .collect()
    });

    let lhs_name_opt = lhs_opt.map(deparse_val);
    let lhs_col_opt = match lhs_opt {
        Some(le) => Some(vm.eval_expr(le, mask_env)?.value),
        None => None,
    };

    let mut raw_rhs = Vec::new();
    collect_plus_terms(rhs_expr, &mut raw_rhs);
    let mut rhs_names = Vec::new();
    let mut rhs_cols = Vec::new();
    for term in &raw_rhs {
        if matches!(term, RVal::Symbol(s) if s == ".") {
            for (cn, col) in &df_cols {
                if lhs_name_opt.as_deref() != Some(cn.as_str()) {
                    rhs_names.push(cn.clone());
                    rhs_cols.push(col.clone());
                }
            }
        } else {
            rhs_names.push(deparse_val(term));
            rhs_cols.push(vm.eval_expr(term, mask_env)?.value);
        }
    }
    if rhs_cols.is_empty() {
        return Err(rt_err("no classifying variables in 'xtabs' formula").into());
    }

    let nrows = rhs_cols.first().map_or(0, column_obs_len);
    if rhs_cols.iter().any(|c| column_obs_len(c) != nrows) {
        return Err(rt_err("variable lengths differ").into());
    }
    let keep_rows = resolve_formula_keep_rows(nrows, subset_opt, false, &[], &rhs_cols)?;
    let idx_rval = RVal::int_vec(keep_rows);
    let mut warns = Vec::new();
    let filtered_rhs: Vec<(Option<String>, RVal)> = rhs_names
        .iter()
        .zip(&rhs_cols)
        .map(|(nm, c)| {
            let sliced = eval_subset_single(c, core::slice::from_ref(&idx_rval), true, &mut warns)?;
            Ok((Some(nm.clone()), sliced))
        })
        .collect::<RookResult<_>>()?;
    let filtered_lhs = match lhs_col_opt {
        Some(lc_val) => Some(eval_subset_single(&lc_val, &[idx_rval], true, &mut warns)?),
        None => None,
    };
    Ok((filtered_lhs, filtered_rhs, rhs_names))
}

/// Tallies weighted two-sided `freq ~ g1 + g2` contingency counts for `xtabs()`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `weights_val` - Evaluated LHS weight vector.
/// * `axes` - Prepared [`PreparedTableAxis`] slice.
/// * `dnn` - Axis dimension names.
/// * `classes` - S3 class vector.
/// * `env_id` - Active environment id.
///
/// # Returns
/// Weighted `"xtabs"` / `"table"` [`RVal`].
///
/// # Errors
/// Propagates weight numeric coercion errors.
fn tally_weighted_xtabs(
    vm: &mut Vm,
    weights_val: &RVal,
    axes: &[PreparedTableAxis],
    dnn: Vec<Option<String>>,
    classes: Vec<String>,
    env_id: u32,
) -> FlowResult<RVal> {
    let is_int_weights = matches!(weights_val.typeof_str(), "integer" | "logical");
    let extents: Vec<usize> = axes.iter().map(|a| a.levels.len()).collect();
    let total_cells = extents.iter().copied().fold(1_usize, usize::saturating_mul);
    let n_obs = axes.first().map_or(0, |a| a.bins.len());
    let mut warns = Vec::new();

    let storage = if is_int_weights {
        let weights_int = to_int_vec(weights_val, &mut warns).unwrap_or_default();
        let mut sums_i64 = vec![0_i64; total_cells];
        if total_cells > 0 {
            for i in 0..n_obs {
                let Some(wi) = weights_int.get(i).and_then(|r| r.to_finite_i32()) else {
                    continue;
                };
                if let Some(flat) = locate_contingency_flat_cell(axes, &extents, i) {
                    let _ = sums_i64
                        .get_mut(flat)
                        .map(|slot| *slot = slot.saturating_add(i64::from(wi)));
                }
            }
        }
        let rints = sums_i64
            .into_iter()
            .map(|s| {
                i32::try_from(s)
                    .ok()
                    .and_then(RInteger::from_finite_i32)
                    .unwrap_or(RInteger::NA)
            })
            .collect();
        AtomicStorage::Integer(rints)
    } else {
        let weights_dbl = to_dbl_vec(weights_val, &mut warns)?;
        vm.flush_warnings(warns, env_id)?;
        let mut sums = vec![0.0_f64; total_cells];
        if total_cells > 0 {
            for i in 0..n_obs {
                let w = weights_dbl.get(i).copied().unwrap_or(RDouble::NA);
                if w.is_na_or_nan() {
                    continue;
                }
                if let Some(flat) = locate_contingency_flat_cell(axes, &extents, i) {
                    let _ = sums.get_mut(flat).map(|slot| *slot += w.to_f64());
                }
            }
        }
        AtomicStorage::Double(sums.into_iter().map(RDouble::from_f64).collect())
    };
    let dimnames: DimNamesList = axes.iter().map(|a| Some(a.levels.clone())).collect();
    let mut custom = BTreeMap::new();
    custom.insert(".dnn".to_owned(), RVal::chr_vec(dnn));
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        storage,
        RAttrs {
            names: None,
            dim: Some(extents),
            dimnames: Some(dimnames),
            class: Some(classes),
            custom,
        },
    ))))
}

/// Computes the column-major cell offset across `axes` for observation `obs_idx`.
///
/// # Arguments
/// * `axes` - Prepared [`PreparedTableAxis`] slice.
/// * `extents` - Per-axis level cardinalities.
/// * `obs_idx` - 0-based observation index.
///
/// # Returns
/// `Some(flat_cell_idx)` when all axes have a valid bin, otherwise `None`.
#[must_use]
fn locate_contingency_flat_cell(
    axes: &[PreparedTableAxis],
    extents: &[usize],
    obs_idx: usize,
) -> Option<usize> {
    let mut flat = 0_usize;
    let mut stride = 1_usize;
    for (j, ax) in axes.iter().enumerate() {
        let b = ax.bins.get(obs_idx).copied().flatten()?;
        flat = flat.saturating_add(b.saturating_mul(stride));
        stride = stride.saturating_mul(extents.get(j).copied().unwrap_or(1));
    }
    Some(flat)
}

/// Constructs one coordinate factor or character column for `as.data.frame.table`.
///
/// # Arguments
/// * `raw_levels` - Axis level labels (`None` for `<NA>`).
/// * `total_rows` - Total flattened table cells.
/// * `stride` - Column-major stride of this axis.
/// * `ext` - Extent of this axis.
/// * `strings_as_factors` - Build a `"factor"` column when `true` and no level is `NA`.
///
/// # Returns
/// Expanded column [`RVal`].
#[must_use]
fn build_table_axis_column(
    raw_levels: Vec<Option<String>>,
    total_rows: usize,
    stride: usize,
    ext: usize,
    strings_as_factors: bool,
) -> RVal {
    if strings_as_factors && raw_levels.iter().all(Option::is_some) {
        let clean_levels: Vec<String> = raw_levels
            .into_iter()
            .map(Option::unwrap_or_default)
            .collect();
        let codes: Vec<RInteger> = (0..total_rows)
            .map(|r| {
                let coord = r
                    .checked_div(stride)
                    .unwrap_or(0)
                    .checked_rem(ext.max(1))
                    .unwrap_or(0);
                RInteger::from_finite_i32(i32::try_from(coord.saturating_add(1)).unwrap_or(1))
                    .unwrap_or(RInteger::NA)
            })
            .collect();
        return build_factor_rval(FactorParts {
            codes,
            levels: clean_levels,
            is_ordered: false,
        });
    }
    let chrs: Vec<Option<String>> = (0..total_rows)
        .map(|r| {
            let coord = r
                .checked_div(stride)
                .unwrap_or(0)
                .checked_rem(ext.max(1))
                .unwrap_or(0);
            raw_levels.get(coord).cloned().flatten()
        })
        .collect();
    RVal::chr_vec(chrs)
}

/// Evaluates `as.data.frame.table(x, row.names = NULL, ..., responseName = "Freq", stringsAsFactors = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Long-form frequency `data.frame` [`RVal`] (`Var1`, ..., `Freq`).
///
/// # Errors
/// Propagates non-array or `row.names` validation errors.
pub fn eval_as_data_frame_table(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let resp_vec =
        Vm::arg_by_tag_or_pos(args, "responseName", usize::MAX).and_then(|v| to_chr_vec(v).ok());
    let response_name = resp_vec
        .as_ref()
        .and_then(|v| v.first())
        .and_then(Option::as_deref)
        .unwrap_or("Freq")
        .to_owned();
    let strings_as_factors = Vm::arg_by_tag_or_pos(args, "stringsAsFactors", usize::MAX)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);

    let dims = x
        .attrs()
        .and_then(|a| a.dim.clone())
        .ok_or_else(|| rt_err("'x' is not an array/table"))?;
    let total_rows = dims.iter().copied().fold(1_usize, usize::saturating_mul);
    let dn = x.attrs().and_then(|a| a.dimnames.clone());
    let dnn = x
        .attrs()
        .and_then(|a| a.custom.get(".dnn"))
        .and_then(|v| to_chr_vec(v).ok())
        .unwrap_or_default();

    let mut out_cols = Vec::with_capacity(dims.len().saturating_add(1));
    let mut out_names = Vec::with_capacity(dims.len().saturating_add(1));
    let mut stride = 1_usize;
    for (ax, &ext) in dims.iter().enumerate() {
        let axis_nm = dnn
            .get(ax)
            .and_then(Option::as_deref)
            .filter(|s| !s.is_empty())
            .map_or_else(|| format!("Var{}", ax.saturating_add(1)), str::to_owned);
        out_names.push(axis_nm);
        let raw_levels: Vec<Option<String>> = dn
            .as_ref()
            .and_then(|d| d.get(ax))
            .and_then(Option::clone)
            .unwrap_or_else(|| (0..ext).map(|k| Some(base26_level_label(k))).collect());
        out_cols.push(build_table_axis_column(
            raw_levels,
            total_rows,
            stride,
            ext,
            strings_as_factors,
        ));
        stride = stride.saturating_mul(ext.max(1));
    }

    out_names.push(response_name);
    let mut freq_col = x.clone();
    let mut dummy = 0_u64;
    let _ = freq_col.attrs_mut(&mut dummy).map(|at| {
        at.dim = None;
        at.dimnames = None;
        at.names = None;
        at.class = None;
        at.custom.remove(".dnn");
    });
    out_cols.push(freq_col);

    Ok(build_data_frame_rval(
        out_cols,
        out_names,
        &RowNamesStorage::CompactAuto(RowCount::new(total_rows)),
        None,
    ))
}

/// Generates R's default uppercase spreadsheet-style table level labels (`"A"`, ..., `"Z"`, `"AA"`, ...).
///
/// # Arguments
/// * `idx0` - 0-based level index.
///
/// # Returns
/// Uppercase alphabetic label.
#[must_use]
pub(super) fn base26_level_label(idx0: usize) -> String {
    let mut n = idx0.saturating_add(1);
    let mut rev_chars = Vec::new();
    while n > 0 {
        let rem = n.saturating_sub(1).checked_rem(26).unwrap_or(0);
        let code = u8::try_from(rem).unwrap_or(0).saturating_add(b'A');
        rev_chars.push(char::from(code));
        n = n.saturating_sub(1).checked_div(26).unwrap_or(0);
    }
    rev_chars.into_iter().rev().collect()
}

/// Evaluates `print.table(x, ...)` writing 1-D, 2-D, or N-D table formatting to `vm.stdout`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Invisible `x`.
pub(super) fn eval_print_table(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> EvalOutput {
    let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
    let dims = x.attrs().and_then(|a| a.dim.clone()).unwrap_or_default();
    if dims.len() == 1 {
        let labels = x
            .attrs()
            .and_then(|a| a.dimnames.as_ref())
            .and_then(|d| d.first())
            .and_then(Option::clone)
            .map(|v| {
                v.into_iter()
                    .map(|o| Some(o.as_deref().unwrap_or("<NA>").to_owned()))
                    .collect()
            });
        let mut named_1d = x.clone();
        let mut dummy = 0_u64;
        let _ = named_1d.attrs_mut(&mut dummy).map(|at| {
            at.dim = None;
            at.dimnames = None;
            at.class = None;
            at.names = labels;
        });
        let s = format_rval_for_print(&named_1d);
        vm.stdout.push_str(&s);
        vm.stdout.push('\n');
        return EvalOutput::invis(x);
    }
    let s = format_rval_for_print(&x);
    vm.stdout.push_str(&s);
    vm.stdout.push('\n');
    EvalOutput::invis(x)
}
