// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Relational joins, grouping, tables, and discretization (`rook-eval::relational`).
//!
//! Implements Phase 3.2 R 4.6 primitives backed by `rook_rt::hash_index::ByteKeyGroupTable` and
//! `rook_rt::hash_index::find_interval_f64`.
//!
//! - Factor utilities & multi-factor crossing: `is.factor`, `is.ordered`, `ordered`, `as.factor`,
//!   `as.ordered`, `droplevels`, and `interaction`.
//! - Single-pass open-addressed partitioning: `split`, `split.default`, `split.data.frame`, and `unsplit`.
//! - Group-wise functional aggregation: `tapply`, `by` (`by.default`, `by.data.frame`, `print.by`),
//!   `ave`, and `aggregate` (`aggregate.default`, `aggregate.data.frame`, `aggregate.formula`).
//! - Contingency tables & margins: `table`, `is.table`, `as.table`, `as.table.default`, `print.table`,
//!   `as.data.frame.table`, `xtabs`, `ftable`, `format.ftable`, `print.ftable`, `margin.table`,
//!   `marginSums`, `prop.table`, `proportions`, and `addmargins`.
//! - `O(N + M)` hash-accelerated relational joins: `merge`, `merge.default`, and `merge.data.frame`.
//! - Interval discretization & binary search: `cut`, `cut.default`, and `findInterval`.

use crate::coerce::{combine_c, to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec, to_list_elems};
use crate::dataframe::{
    RowCount, RowNamesStorage, as_data_frame_list, build_data_frame_rval, coerce_as_data_frame,
    column_obs_len, data_frame_dims, is_data_frame, rbind_data_frame, subset_single_data_frame,
};
use crate::format::{deparse_val, format_rval_for_print};
use crate::subset::eval_subset_single;
use crate::value::{
    AtomicStorage, DimNamesList, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err,
};
use crate::vm::{S3ActiveContext, Vm};
use core::fmt::Write as _;
use rook_core::{RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_rt::hash_index::{
    ByteKeyGroupTable, IntervalSearchFlags, find_interval_f64, validate_non_decreasing_no_na,
};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

// ============================================================================
// Section 1: Factor Views, `ordered`, `droplevels`, and `interaction`
// ============================================================================

/// Decoded factor payload (`codes`, `levels`, `is_ordered`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactorParts {
    /// 1-based integer codes (`RInteger::NA` for missing observations).
    pub codes: Vec<RInteger>,
    /// Ordered level label strings (`1..=levels.len()`).
    pub levels: Vec<String>,
    /// Whether the factor inherits `"ordered"` (`class = c("ordered", "factor")`).
    pub is_ordered: bool,
}

/// Returns `true` when `val` inherits from S3 class `"factor"`.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// `true` iff `val` carries `"factor"` in `attrs.class`.
#[must_use]
pub fn is_factor_rval(val: &RVal) -> bool {
    val.attrs()
        .and_then(|a| a.class.as_ref())
        .is_some_and(|cls| cls.iter().any(|c| c == "factor"))
}

/// Returns `true` when `val` inherits from both `"ordered"` and `"factor"`.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// `true` iff `val` is an ordered factor.
#[must_use]
pub fn is_ordered_rval(val: &RVal) -> bool {
    val.attrs()
        .and_then(|a| a.class.as_ref())
        .is_some_and(|cls| cls.iter().any(|c| c == "ordered") && cls.iter().any(|c| c == "factor"))
}

/// Extracts [`FactorParts`] directly when `val` is already an R `"factor"` atomic integer vector.
///
/// # Arguments
/// * `val` - Candidate factor [`RVal`].
///
/// # Returns
/// `Some(FactorParts)` when `val` is a factor, otherwise `None`.
#[must_use]
pub fn extract_factor_parts(val: &RVal) -> Option<FactorParts> {
    let RVal::Atomic(vb) = val else {
        return None;
    };
    let cls = vb.attrs.class.as_ref()?;
    if !cls.iter().any(|c| c == "factor") {
        return None;
    }
    let AtomicStorage::Integer(codes) = &vb.storage else {
        return None;
    };
    let levels: Vec<String> = vb
        .attrs
        .custom
        .get("levels")
        .and_then(|lv| to_chr_vec(lv).ok())
        .map_or_default(|v| v.into_iter().map(Option::unwrap_or_default).collect());
    let is_ordered = cls.iter().any(|c| c == "ordered");
    Some(FactorParts {
        codes: codes.clone(),
        levels,
        is_ordered,
    })
}

/// Coerces an arbitrary atomic vector (or existing factor) into [`FactorParts`].
///
/// Existing factors preserve their exact level list; non-factors sort unique non-`NA` character
/// representations ascending.
///
/// # Arguments
/// * `val` - Input [`RVal`].
///
/// # Returns
/// Coerced [`FactorParts`].
///
/// # Errors
/// Propagates character coercion errors for uncoercible types (such as functions or environments).
pub fn coerce_to_factor_parts(val: &RVal) -> RookResult<FactorParts> {
    if let Some(fp) = extract_factor_parts(val) {
        return Ok(fp);
    }
    let chrs = to_chr_vec(val)?;
    let mut uniq = BTreeSet::new();
    for s in chrs.iter().flatten() {
        uniq.insert(s.clone());
    }
    let levels: Vec<String> = uniq.into_iter().collect();
    let mut index_map = BTreeMap::new();
    for (idx, lv) in levels.iter().enumerate() {
        let code = RInteger::from_finite_i32(i32::try_from(idx.saturating_add(1)).unwrap_or(1))
            .unwrap_or(RInteger::NA);
        index_map.insert(lv.as_str(), code);
    }
    let codes = chrs
        .into_iter()
        .map(|opt| {
            opt.as_deref()
                .and_then(|s| index_map.get(s).copied())
                .unwrap_or(RInteger::NA)
        })
        .collect();
    Ok(FactorParts {
        codes,
        levels,
        is_ordered: false,
    })
}

/// Materializes an R `"factor"` (or `c("ordered", "factor")`) [`RVal`] from [`FactorParts`].
///
/// # Arguments
/// * `parts` - [`FactorParts`] payload.
///
/// # Returns
/// Factor [`RVal`].
#[must_use]
pub fn build_factor_rval(parts: FactorParts) -> RVal {
    let mut custom = BTreeMap::new();
    custom.insert(
        "levels".to_owned(),
        RVal::chr_vec(parts.levels.into_iter().map(Some).collect()),
    );
    let class_vec = if parts.is_ordered {
        vec!["ordered".to_owned(), "factor".to_owned()]
    } else {
        vec!["factor".to_owned()]
    };
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(parts.codes),
        RAttrs {
            names: None,
            dim: None,
            dimnames: None,
            class: Some(class_vec),
            custom,
        },
    )))
}

/// Converts a 1-based [`RInteger`] factor code into its validated 0-based level index `0..n_levels`.
///
/// # Arguments
/// * `code` - 1-based factor code (`RInteger::NA` or out-of-range codes yield `None`).
/// * `n_levels` - Total level cardinality.
///
/// # Returns
/// `Some(idx0)` when `1 <= code <= n_levels`, otherwise `None`.
#[must_use]
fn level_index_of_code(code: RInteger, n_levels: usize) -> Option<usize> {
    code.to_finite_i32()
        .and_then(|ci| usize::try_from(ci).ok())
        .and_then(|u1| u1.checked_sub(1))
        .filter(|&u0| u0 < n_levels)
}

/// Extracts the `data.frame` [`ListBox`] from a known `data.frame` [`RVal`], falling back to `empty_lb`.
///
/// # Arguments
/// * `val` - Validated `data.frame` [`RVal`].
/// * `empty_lb` - Fallback empty [`ListBox`].
///
/// # Returns
/// Borrowed [`ListBox`].
#[must_use]
fn df_listbox_or<'a>(val: &'a RVal, empty_lb: &'a ListBox) -> &'a ListBox {
    as_data_frame_list(val).unwrap_or(empty_lb)
}

/// Drops any level from `parts` that does not occur among `parts.codes`, remapping remaining codes `1..=K`.
///
/// # Arguments
/// * `parts` - Input [`FactorParts`].
///
/// # Returns
/// Pruned [`FactorParts`] preserving original level relative ordering.
#[must_use]
pub fn drop_unused_factor_levels(parts: &FactorParts) -> FactorParts {
    let n_lv = parts.levels.len();
    let mut used = vec![false; n_lv];
    for &c in &parts.codes {
        if let Some(idx0) = level_index_of_code(c, n_lv) {
            let _ = used.get_mut(idx0).map(|slot| *slot = true);
        }
    }
    let mut remap = vec![RInteger::NA; n_lv];
    let mut new_levels = Vec::new();
    for (idx0, is_u) in used.into_iter().enumerate() {
        if is_u {
            new_levels.push(parts.levels.get(idx0).cloned().unwrap_or_default());
            let new_c = RInteger::from_finite_i32(i32::try_from(new_levels.len()).unwrap_or(1))
                .unwrap_or(RInteger::NA);
            let _ = remap.get_mut(idx0).map(|r_slot| *r_slot = new_c);
        }
    }
    let new_codes = parts
        .codes
        .iter()
        .map(|&c| {
            level_index_of_code(c, n_lv)
                .and_then(|idx0| remap.get(idx0).copied())
                .unwrap_or(RInteger::NA)
        })
        .collect();
    FactorParts {
        codes: new_codes,
        levels: new_levels,
        is_ordered: parts.is_ordered,
    }
}

/// Evaluates `ordered(x, levels, labels)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Ordered factor [`RVal`].
///
/// # Errors
/// Propagates coercion or mismatched `labels` length errors.
fn eval_ordered_constructor(args: &[(Option<String>, RVal)]) -> RookResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let chrs = to_chr_vec(x)?;
    let raw_levels: Vec<String> = if let Some(lv_arg) = Vm::arg_by_tag_or_pos(args, "levels", 1)
        && !matches!(lv_arg, RVal::Null | RVal::MissingArg)
    {
        to_chr_vec(lv_arg)?.into_iter().flatten().collect()
    } else {
        let mut s_set = BTreeSet::new();
        for s in chrs.iter().flatten() {
            s_set.insert(s.clone());
        }
        s_set.into_iter().collect()
    };
    let final_labels: Vec<String> = if let Some(lbl_arg) = Vm::arg_by_tag_or_pos(args, "labels", 2)
        && !matches!(lbl_arg, RVal::Null | RVal::MissingArg)
    {
        let lbls: Vec<String> = to_chr_vec(lbl_arg)?
            .into_iter()
            .map(Option::unwrap_or_default)
            .collect();
        if lbls.len() != raw_levels.len() {
            return Err(rt_err(format!(
                "invalid 'labels'; length {} should be 1 or {}",
                lbls.len(),
                raw_levels.len()
            )));
        }
        lbls
    } else {
        raw_levels.clone()
    };
    let codes: Vec<RInteger> = chrs
        .into_iter()
        .map(|opt| {
            opt.and_then(|s| raw_levels.iter().position(|lv| *lv == s))
                .and_then(|p| i32::try_from(p.saturating_add(1)).ok())
                .and_then(RInteger::from_finite_i32)
                .unwrap_or(RInteger::NA)
        })
        .collect();
    Ok(build_factor_rval(FactorParts {
        codes,
        levels: final_labels,
        is_ordered: true,
    }))
}

/// Evaluates `droplevels(x)` on a factor or `data.frame` (dropping unused levels in all factor columns).
///
/// # Arguments
/// * `x` - Factor or `data.frame` [`RVal`].
///
/// # Returns
/// Pruned factor or `data.frame` [`RVal`].
///
/// # Errors
/// Returns runtime error if `x` is neither a factor nor a `data.frame`.
fn eval_droplevels(x: &RVal) -> RookResult<RVal> {
    if let Some(fp) = extract_factor_parts(x) {
        return Ok(build_factor_rval(drop_unused_factor_levels(&fp)));
    }
    if let Some(lb) = as_data_frame_list(x) {
        let rn = RowNamesStorage::from_list_box(lb);
        let cols: Vec<RVal> = lb
            .elems
            .iter()
            .map(|col| {
                extract_factor_parts(col).map_or_else(
                    || col.clone(),
                    |fp| build_factor_rval(drop_unused_factor_levels(&fp)),
                )
            })
            .collect();
        let col_names = extract_df_col_names(lb);
        return Ok(build_data_frame_rval(
            cols,
            col_names,
            &rn,
            lb.attrs.class.clone(),
        ));
    }
    Err(rt_err("'droplevels' expects a factor or data.frame"))
}

/// Evaluates `interaction(..., drop = FALSE, sep = ".", lex.order = FALSE)`.
///
/// Uses [`ByteKeyGroupTable::partition`] when `drop = TRUE` so multi-factor interactions prune
/// unobserved combinations in `O(N)` single-pass hash time without materializing unused Cartesian levels.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Crossed factor [`RVal`].
///
/// # Errors
/// Propagates empty-input or factor coercion errors.
pub fn eval_interaction_builtin(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    let mut drop_unused = false;
    let mut sep = ".".to_owned();
    let mut lex_order = false;
    let mut raw_factors: Vec<RVal> = Vec::new();
    for (tag, val) in args {
        match tag.as_deref() {
            Some("drop") => drop_unused = vm.eval_scalar_cond(val)?,
            Some("sep") => {
                let sv = to_chr_vec(val)?;
                sv.first()
                    .and_then(Option::as_deref)
                    .unwrap_or(".")
                    .clone_into(&mut sep);
            }
            Some("lex.order") => lex_order = vm.eval_scalar_cond(val)?,
            _ => raw_factors.push(val.clone()),
        }
    }
    if raw_factors.len() == 1
        && let Some(RVal::List(lb)) = raw_factors.first().cloned()
    {
        raw_factors.clone_from(&lb.elems);
    }
    if raw_factors.is_empty() {
        return Err(rt_err("'interaction' requires at least one factor argument").into());
    }
    let mut factors = Vec::with_capacity(raw_factors.len());
    for rf in &raw_factors {
        factors.push(coerce_to_factor_parts(rf)?);
    }
    Ok(compute_interaction_factor(
        &factors,
        drop_unused,
        &sep,
        lex_order,
    ))
}

/// Combines one or more [`FactorParts`] into a single crossed factor [`RVal`].
///
/// # Arguments
/// * `factors` - Non-empty slice of [`FactorParts`].
/// * `drop_unused` - Whether unobserved factor combinations are omitted.
/// * `sep` - Level separator string.
/// * `lex_order` - When `true`, `factors[0]` varies slowest; when `false`, `factors[0]` varies fastest.
///
/// # Returns
/// Combined factor [`RVal`].
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn compute_interaction_factor(
    factors: &[FactorParts],
    drop_unused: bool,
    sep: &str,
    lex_order: bool,
) -> RVal {
    let any_empty = factors.iter().any(|f| f.codes.is_empty());
    let n_obs = if any_empty {
        0
    } else {
        factors.iter().map(|f| f.codes.len()).max().unwrap_or(0)
    };
    let k = factors.len();

    if drop_unused {
        // Single-pass O(N) partition of observed valid code tuples via ByteKeyGroupTable!
        let mut valid_keys: Vec<Vec<u8>> = Vec::with_capacity(n_obs);
        let mut obs_row_to_valid_idx: Vec<Option<usize>> = Vec::with_capacity(n_obs);
        let mut valid_tuples: Vec<Vec<usize>> = Vec::new();
        for i in 0..n_obs {
            let mut key_bytes = Vec::with_capacity(k.saturating_mul(4));
            let mut tuple = Vec::with_capacity(k);
            let mut has_na = false;
            for fp in factors {
                let c_ri = fp
                    .codes
                    .get(i.checked_rem(fp.codes.len().max(1)).unwrap_or(0))
                    .copied()
                    .unwrap_or(RInteger::NA);
                if let Some(c0) = level_index_of_code(c_ri, fp.levels.len()) {
                    let ci = i32::try_from(c0.saturating_add(1)).unwrap_or(1);
                    key_bytes.extend_from_slice(&ci.to_le_bytes());
                    tuple.push(c0);
                } else {
                    has_na = true;
                    break;
                }
            }
            if has_na {
                obs_row_to_valid_idx.push(None);
            } else {
                obs_row_to_valid_idx.push(Some(valid_keys.len()));
                valid_keys.push(key_bytes);
                valid_tuples.push(tuple);
            }
        }
        let group_table = ByteKeyGroupTable::partition(&valid_keys);
        let g_count = group_table.group_count();
        // Sort discovered groups according to R's level order (`lex.order` vs first-fastest)
        let mut group_order: Vec<(Vec<usize>, usize)> = (0..g_count)
            .map(|gid| {
                let rep = group_table.first_rep_indices.get(gid).copied().unwrap_or(0);
                let tup = valid_tuples.get(rep).cloned().unwrap_or_default();
                let sort_rank = if lex_order {
                    tup
                } else {
                    tup.into_iter().rev().collect()
                };
                (sort_rank, gid)
            })
            .collect();
        group_order.sort_by(|a, b| a.0.cmp(&b.0));

        let mut gid_to_code = vec![RInteger::NA; g_count];
        let mut out_levels = Vec::with_capacity(g_count);
        for (new_idx, (_, gid)) in group_order.into_iter().enumerate() {
            let rep = group_table.first_rep_indices.get(gid).copied().unwrap_or(0);
            let tup = valid_tuples.get(rep).map_or(&[][..], Vec::as_slice);
            let label = tup
                .iter()
                .enumerate()
                .map(|(j, &c0)| {
                    factors
                        .get(j)
                        .and_then(|f| f.levels.get(c0))
                        .map_or("", String::as_str)
                })
                .collect::<Vec<_>>()
                .join(sep);
            out_levels.push(label);
            let code_ri =
                RInteger::from_finite_i32(i32::try_from(new_idx.saturating_add(1)).unwrap_or(1))
                    .unwrap_or(RInteger::NA);
            let _ = gid_to_code.get_mut(gid).map(|slot| *slot = code_ri);
        }
        let out_codes = obs_row_to_valid_idx
            .into_iter()
            .map(|opt_v| {
                opt_v
                    .and_then(|vi| group_table.group_of_row.get(vi).copied())
                    .and_then(|gid| gid_to_code.get(gid).copied())
                    .unwrap_or(RInteger::NA)
            })
            .collect();
        return build_factor_rval(FactorParts {
            codes: out_codes,
            levels: out_levels,
            is_ordered: false,
        });
    }

    // `drop = FALSE`: materialize full Cartesian product of levels
    let extents: Vec<usize> = factors.iter().map(|f| f.levels.len()).collect();
    let total_levels = extents.iter().copied().fold(1_usize, usize::saturating_mul);
    let mut full_levels = Vec::with_capacity(total_levels);
    for m in 0..total_levels {
        let mut coords = vec![0_usize; k];
        let mut rem = m;
        if lex_order {
            for j in (0..k).rev() {
                let ext = extents.get(j).copied().unwrap_or(1).max(1);
                let _ = coords
                    .get_mut(j)
                    .map(|slot| *slot = rem.checked_rem(ext).unwrap_or(0));
                rem = rem.checked_div(ext).unwrap_or(0);
            }
        } else {
            for j in 0..k {
                let ext = extents.get(j).copied().unwrap_or(1).max(1);
                let _ = coords
                    .get_mut(j)
                    .map(|slot| *slot = rem.checked_rem(ext).unwrap_or(0));
                rem = rem.checked_div(ext).unwrap_or(0);
            }
        }
        let lbl = coords
            .into_iter()
            .enumerate()
            .map(|(j, c0)| {
                factors
                    .get(j)
                    .and_then(|f| f.levels.get(c0))
                    .map_or("", String::as_str)
            })
            .collect::<Vec<_>>()
            .join(sep);
        full_levels.push(lbl);
    }

    let mut out_codes = Vec::with_capacity(n_obs);
    for i in 0..n_obs {
        if total_levels == 0 {
            out_codes.push(RInteger::NA);
            continue;
        }
        let mut coords = Vec::with_capacity(k);
        let mut has_na = false;
        for fp in factors {
            let c_ri = fp
                .codes
                .get(i.checked_rem(fp.codes.len().max(1)).unwrap_or(0))
                .copied()
                .unwrap_or(RInteger::NA);
            if let Some(c0) = level_index_of_code(c_ri, fp.levels.len()) {
                coords.push(c0);
            } else {
                has_na = true;
                break;
            }
        }
        if has_na {
            out_codes.push(RInteger::NA);
        } else {
            let mut acc = 0_usize;
            if lex_order {
                for (j, &c0) in coords.iter().enumerate() {
                    let ext = extents.get(j).copied().unwrap_or(1);
                    acc = acc.saturating_mul(ext).saturating_add(c0);
                }
            } else {
                for (j, &c0) in coords.iter().enumerate().rev() {
                    let ext = extents.get(j).copied().unwrap_or(1);
                    acc = acc.saturating_mul(ext).saturating_add(c0);
                }
            }
            let code_ri =
                RInteger::from_finite_i32(i32::try_from(acc.saturating_add(1)).unwrap_or(1))
                    .unwrap_or(RInteger::NA);
            out_codes.push(code_ri);
        }
    }

    build_factor_rval(FactorParts {
        codes: out_codes,
        levels: full_levels,
        is_ordered: false,
    })
}

// ============================================================================
// Section 2: `split`, `split.default`, `split.data.frame`, and `unsplit`
// ============================================================================

/// Normalizes a `split` / `unsplit` grouping argument `f` (single vector/factor or list of factors)
/// into [`FactorParts`] recycled to `target_len`.
///
/// # Arguments
/// * `f_val` - Grouping factor, vector, or `list`/`data.frame` of factors.
/// * `drop_unused` - Whether unused factor levels are dropped.
/// * `sep` - Level separator when `f_val` is a `list`.
/// * `lex_order` - Lexicographic level ordering flag when `f_val` is a `list`.
/// * `target_len` - Expected observation count (`nrow(x)` or `length(x)`).
///
/// # Returns
/// Normalized [`FactorParts`] of length `target_len`.
///
/// # Errors
/// Returns runtime error if `f_val` is an empty list or empty vector when `target_len > 0`.
fn normalize_split_factor(
    f_val: &RVal,
    drop_unused: bool,
    sep: &str,
    lex_order: bool,
    target_len: usize,
) -> RookResult<FactorParts> {
    let base_fp = if let RVal::List(lb) = f_val {
        if lb.elems.is_empty() {
            return Err(rt_err("'f' must not be an empty list"));
        }
        let mut sub_fps = Vec::with_capacity(lb.elems.len());
        for el in &lb.elems {
            sub_fps.push(coerce_to_factor_parts(el)?);
        }
        let combined = compute_interaction_factor(&sub_fps, drop_unused, sep, lex_order);
        extract_factor_parts(&combined).unwrap_or(FactorParts {
            codes: Vec::new(),
            levels: Vec::new(),
            is_ordered: false,
        })
    } else {
        let fp = coerce_to_factor_parts(f_val)?;
        if drop_unused {
            drop_unused_factor_levels(&fp)
        } else {
            fp
        }
    };

    if base_fp.codes.len() == target_len {
        return Ok(base_fp);
    }
    if target_len == 0 {
        let trimmed = FactorParts {
            codes: Vec::new(),
            levels: base_fp.levels,
            is_ordered: base_fp.is_ordered,
        };
        return Ok(if drop_unused {
            drop_unused_factor_levels(&trimmed)
        } else {
            trimmed
        });
    }
    if base_fp.codes.is_empty() {
        return Err(rt_err("group length is 0 but data length > 0"));
    }
    let recycled_codes: Vec<RInteger> = (0..target_len)
        .map(|i| {
            base_fp
                .codes
                .get(i.checked_rem(base_fp.codes.len()).unwrap_or(0))
                .copied()
                .unwrap_or(RInteger::NA)
        })
        .collect();
    let recycled = FactorParts {
        codes: recycled_codes,
        levels: base_fp.levels,
        is_ordered: base_fp.is_ordered,
    };
    Ok(if drop_unused {
        drop_unused_factor_levels(&recycled)
    } else {
        recycled
    })
}

/// Partitions `0..n_obs` into per-level 1-based index vectors in a single `O(N)` pass via [`ByteKeyGroupTable`].
///
/// # Arguments
/// * `fp` - Normalized [`FactorParts`] of length `n_obs`.
///
/// # Returns
/// `Vec<Vec<RInteger>>` of length `fp.levels.len()`, where entry `l` holds 1-based row/element indices for level `l + 1`.
#[must_use]
fn partition_factor_indices_1based(fp: &FactorParts) -> Vec<Vec<RInteger>> {
    let mut valid_keys: Vec<Vec<u8>> = Vec::with_capacity(fp.codes.len());
    let mut valid_pos_1based: Vec<RInteger> = Vec::with_capacity(fp.codes.len());
    for (idx0, &code) in fp.codes.iter().enumerate() {
        if let Some(c0) = level_index_of_code(code, fp.levels.len()) {
            let ci = i32::try_from(c0.saturating_add(1)).unwrap_or(1);
            valid_keys.push(ci.to_le_bytes().to_vec());
            let p1 = RInteger::from_finite_i32(i32::try_from(idx0.saturating_add(1)).unwrap_or(1))
                .unwrap_or(RInteger::ONE);
            valid_pos_1based.push(p1);
        }
    }
    let table = ByteKeyGroupTable::partition(&valid_keys);
    let mut per_level = Vec::with_capacity(fp.levels.len());
    for lv_idx in 0..fp.levels.len() {
        let code_i32 = i32::try_from(lv_idx.saturating_add(1)).unwrap_or(1);
        let probe = code_i32.to_le_bytes();
        if let Some(bucket) = table
            .lookup_group(&probe)
            .and_then(|gid| table.buckets.get(gid))
        {
            let gathered = bucket
                .iter()
                .filter_map(|&vi| valid_pos_1based.get(vi).copied())
                .collect();
            per_level.push(gathered);
        } else {
            per_level.push(Vec::new());
        }
    }
    per_level
}

/// Evaluates `split`, `split.default`, or `split.data.frame`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"split"`, `"split.default"`, or `"split.data.frame"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Named `list` [`RVal`] mapping each factor level to its partitioned vector or `data.frame` slice.
///
/// # Errors
/// Propagates factor coercion, length mismatch, or S3 method errors.
pub fn eval_split_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(&args, "x", 0)
        .cloned()
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    if name == "split"
        && x.is_object()
        && let Some((mname, mfn, rem)) = vm.find_s3_op_or_group("split", None, &x, env_id)
    {
        let ctx = S3ActiveContext {
            generic: "split".to_owned(),
            method_name: mname,
            remaining_classes: rem,
            forwarded_args: args,
            search_env: env_id,
        };
        return vm.invoke_s3_method_with_ctx(mfn, ctx);
    }

    let f_val = Vm::arg_by_tag_or_pos(&args, "f", 1)
        .cloned()
        .ok_or_else(|| rt_err("argument \"f\" is missing, with no default"))?;
    let drop_unused = Vm::arg_by_tag_or_pos(&args, "drop", 2)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let sep_vec = Vm::arg_by_tag_or_pos(&args, "sep", 3).and_then(|v| to_chr_vec(v).ok());
    let sep = sep_vec
        .as_ref()
        .and_then(|v| v.first())
        .and_then(Option::as_deref)
        .unwrap_or(".")
        .to_owned();
    let lex_order = Vm::arg_by_tag_or_pos(&args, "lex.order", 4)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);

    let as_df = name == "split.data.frame" || is_data_frame(&x);
    let x_for_df = if name == "split.data.frame" && !is_data_frame(&x) {
        coerce_as_data_frame(vm, &[(None, x)])?
    } else {
        x
    };
    let n_obs = if as_df {
        data_frame_dims(&x_for_df).map_or(0, |(r, _)| r)
    } else {
        usize::try_from(x_for_df.r_len_u64()).unwrap_or(0)
    };
    let fp = normalize_split_factor(&f_val, drop_unused, &sep, lex_order, n_obs)?;
    let buckets = partition_factor_indices_1based(&fp);

    let mut out_elems = Vec::with_capacity(fp.levels.len());
    let mut warns = Vec::new();
    for idx_vec in buckets {
        let idx_rval = RVal::int_vec(idx_vec);
        let chunk = if as_df {
            subset_single_data_frame(
                vm,
                &[
                    (None, x_for_df.clone()),
                    (None, idx_rval),
                    (None, RVal::MissingArg),
                    (Some("drop".to_owned()), RVal::scalar_bool(false)),
                ],
            )?
        } else {
            let mut s = eval_subset_single(&x_for_df, &[idx_rval], true, &mut warns)?;
            let mut dummy = 0_u64;
            let _ = s.attrs_mut(&mut dummy).map(|at| {
                at.dim = None;
                at.dimnames = None;
            });
            s
        };
        out_elems.push(chunk);
    }
    let out_names: Vec<Option<String>> = fp.levels.into_iter().map(Some).collect();
    Ok(EvalOutput::vis(RVal::list_with_names(
        out_elems,
        Some(out_names),
    )))
}

/// Evaluates `unsplit(value, f, drop = FALSE)`.
///
/// Supports reassembling both atomic/list split chunks and split `data.frame` chunks.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Reassembled vector, list, or `data.frame` [`RVal`].
///
/// # Errors
/// Propagates missing-argument, group-length mismatch, or coercion errors.
#[allow(clippy::too_many_lines)]
pub fn eval_unsplit_builtin(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let value = Vm::arg_by_tag_or_pos(args, "value", 0)
        .ok_or_else(|| rt_err("argument \"value\" is missing, with no default"))?;
    let f_val = Vm::arg_by_tag_or_pos(args, "f", 1)
        .ok_or_else(|| rt_err("argument \"f\" is missing, with no default"))?;
    let drop_unused = Vm::arg_by_tag_or_pos(args, "drop", 2)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);

    let chunks = to_list_elems(value)?;
    let chunk_names = value.attrs().and_then(|a| a.names.clone());
    let f_len = if let RVal::List(lb) = f_val {
        lb.elems
            .iter()
            .map(|e| usize::try_from(e.r_len_u64()).unwrap_or(0))
            .max()
            .unwrap_or(0)
    } else {
        usize::try_from(f_val.r_len_u64()).unwrap_or(0)
    };
    let fp = normalize_split_factor(f_val, drop_unused, ".", false, f_len)?;

    // Resolve chunk per factor level `0..fp.levels.len()` (by matching level name first, else positional)
    let mut ordered_chunks: Vec<Option<&RVal>> = Vec::with_capacity(fp.levels.len());
    for (lv_idx, lv_name) in fp.levels.iter().enumerate() {
        let by_name = chunk_names
            .as_ref()
            .and_then(|nms| {
                nms.iter()
                    .position(|o| o.as_deref() == Some(lv_name.as_str()))
            })
            .and_then(|pos| chunks.get(pos));
        let picked = by_name.or_else(|| chunks.get(lv_idx));
        ordered_chunks.push(picked);
    }

    let all_dfs = !chunks.is_empty() && chunks.iter().all(is_data_frame);
    if all_dfs {
        return unsplit_data_frames(vm, &ordered_chunks, &fp);
    }

    let mut unpacked_chunks: Vec<Vec<RVal>> = Vec::with_capacity(ordered_chunks.len());
    let mut unpacked_names: Vec<Option<Vec<Option<String>>>> =
        Vec::with_capacity(ordered_chunks.len());
    for oc in &ordered_chunks {
        if let Some(cval) = oc {
            unpacked_chunks.push(to_list_elems(cval)?);
            unpacked_names.push(cval.attrs().and_then(|a| a.names.clone()));
        } else {
            unpacked_chunks.push(Vec::new());
            unpacked_names.push(None);
        }
    }
    let na_scalar = RVal::scalar_lgl(RLogical::Na);
    let mut cursors = vec![0_usize; ordered_chunks.len()];
    let mut any_elem_named = false;
    let mut assembled: Vec<(Option<String>, RVal)> = Vec::with_capacity(fp.codes.len());
    for &code in &fp.codes {
        if let Some(lv0) = level_index_of_code(code, unpacked_chunks.len()) {
            let cur = cursors.get(lv0).copied().unwrap_or(0);
            let group_elems = unpacked_chunks.get(lv0).map_or(&[][..], Vec::as_slice);
            let item = group_elems
                .get(cur.checked_rem(group_elems.len().max(1)).unwrap_or(0))
                .unwrap_or(&na_scalar)
                .clone();
            let tag = unpacked_names
                .get(lv0)
                .and_then(Option::as_ref)
                .and_then(|nms| nms.get(cur))
                .cloned()
                .flatten();
            if tag.is_some() {
                any_elem_named = true;
            }
            let _ = cursors
                .get_mut(lv0)
                .map(|c_slot| *c_slot = cur.saturating_add(1));
            assembled.push((tag, item));
        } else {
            assembled.push((None, na_scalar.clone()));
        }
    }
    let preserve_list = chunks.iter().any(|c| matches!(c, RVal::List(_)));
    if preserve_list {
        let names_opt = any_elem_named.then(|| assembled.iter().map(|(t, _)| t.clone()).collect());
        let elems = assembled.into_iter().map(|(_, v)| v).collect();
        return Ok(EvalOutput::vis(RVal::list_with_names(elems, names_opt)));
    }
    let template_factor = chunks.first().and_then(extract_factor_parts);
    if let Some(tfp) = template_factor
        && chunks
            .iter()
            .all(|c| extract_factor_parts(c).is_some_and(|p| p.levels == tfp.levels))
    {
        let mut warns = Vec::new();
        let mut codes_out = Vec::with_capacity(assembled.len());
        for (_, item) in &assembled {
            let code = to_int_vec(item, &mut warns)
                .ok()
                .and_then(|iv| iv.first().copied())
                .unwrap_or(RInteger::NA);
            codes_out.push(code);
        }
        return Ok(EvalOutput::vis(build_factor_rval(FactorParts {
            codes: codes_out,
            levels: tfp.levels,
            is_ordered: tfp.is_ordered,
        })));
    }
    let empty_fallback = RVal::lgl_vec(Vec::new());
    let mut warns = Vec::new();
    let res = if assembled.is_empty() {
        chunks.first().unwrap_or(&empty_fallback).clone()
    } else {
        combine_c(&assembled, &mut warns)?
    };
    Ok(EvalOutput::vis(res))
}

/// Reassembles a list of split `data.frame` chunks according to `fp.codes`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `ordered_chunks` - Per-level `data.frame` chunks.
/// * `fp` - Normalized [`FactorParts`].
///
/// # Returns
/// Unsplit `data.frame` [`EvalOutput`].
///
/// # Errors
/// Propagates `rbind.data.frame` or row-slicing errors.
fn unsplit_data_frames(vm: &Vm, ordered_chunks: &[Option<&RVal>], fp: &FactorParts) -> FlowResult {
    let mut non_empty_args: Vec<(Option<String>, RVal)> = Vec::new();
    let mut chunk_row_offsets: Vec<usize> = Vec::with_capacity(ordered_chunks.len());
    let mut running = 0_usize;
    for oc in ordered_chunks {
        chunk_row_offsets.push(running);
        if let Some(df) = oc {
            let nr = data_frame_dims(df).map_or(0, |(r, _)| r);
            running = running.saturating_add(nr);
            non_empty_args.push((None, (*df).clone()));
        }
    }
    let stacked = rbind_data_frame(vm, &non_empty_args)?;
    let mut cursors = vec![0_usize; ordered_chunks.len()];
    let mut gather_indices = Vec::with_capacity(fp.codes.len());
    for &code in &fp.codes {
        if let Some(lv0) = level_index_of_code(code, ordered_chunks.len()) {
            let cur = cursors.get(lv0).copied().unwrap_or(0);
            let base = chunk_row_offsets.get(lv0).copied().unwrap_or(0);
            let row1 = RInteger::from_finite_i32(
                i32::try_from(base.saturating_add(cur).saturating_add(1)).unwrap_or(1),
            )
            .unwrap_or(RInteger::NA);
            let _ = cursors
                .get_mut(lv0)
                .map(|c_slot| *c_slot = cur.saturating_add(1));
            gather_indices.push(row1);
        } else {
            gather_indices.push(RInteger::NA);
        }
    }
    let reordered = subset_single_data_frame(
        vm,
        &[
            (None, stacked),
            (None, RVal::int_vec(gather_indices)),
            (None, RVal::MissingArg),
            (Some("drop".to_owned()), RVal::scalar_bool(false)),
        ],
    )
    .unwrap_or(RVal::Null);
    Ok(EvalOutput::vis(reordered))
}

// ============================================================================
// Section 3: `tapply`, `by`, `ave`, and `aggregate`
// ============================================================================

/// Slices observations `indices_1based` from a `data.frame`, 2-D matrix, or 1-D vector/list.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x` - Source container [`RVal`].
/// * `indices_1based` - 1-based observation indices.
/// * `warns` - Coercion/subsetting warning accumulator.
///
/// # Returns
/// Subsetted [`RVal`].
///
/// # Errors
/// Propagates subsetting errors.
fn slice_observations(
    vm: &Vm,
    x: &RVal,
    indices_1based: &[RInteger],
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let idx_val = RVal::int_vec(indices_1based.to_vec());
    if is_data_frame(x) {
        return subset_single_data_frame(
            vm,
            &[
                (None, x.clone()),
                (None, idx_val),
                (None, RVal::MissingArg),
                (Some("drop".to_owned()), RVal::scalar_bool(false)),
            ],
        );
    }
    let is_2d = x
        .attrs()
        .and_then(|a| a.dim.as_ref())
        .is_some_and(|d| d.len() == 2);
    if is_2d {
        Ok(eval_subset_single(
            x,
            &[idx_val, RVal::MissingArg],
            false,
            warns,
        )?)
    } else {
        Ok(eval_subset_single(x, &[idx_val], true, warns)?)
    }
}

/// Matches formal parameter `primary_tags[idx]` in `args` using R's exact two-stage rule:
/// exact tag match first, otherwise positional index among remaining unnamed arguments after
/// accounting for earlier `primary_tags[..idx]` that were NOT supplied by tag.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` argument slice.
/// * `primary_tags` - Ordered positional parameter names.
/// * `idx` - 0-based parameter index within `primary_tags`.
///
/// # Returns
/// `Some(&RVal)` if matched, else `None`.
#[must_use]
fn match_primary_arg<'a>(
    args: &'a [(Option<String>, RVal)],
    primary_tags: &[&str],
    idx: usize,
) -> Option<&'a RVal> {
    let target_tag = primary_tags.get(idx).copied().unwrap_or("");
    if let Some((_, v)) = args.iter().find(|(t, _)| t.as_deref() == Some(target_tag)) {
        return Some(v);
    }
    let unnamed_pos = primary_tags
        .get(..idx)
        .unwrap_or_default()
        .iter()
        .filter(|&&pt| !args.iter().any(|(t, _)| t.as_deref() == Some(pt)))
        .count();
    args.iter()
        .filter(|(t, _)| t.as_deref().is_none_or(str::is_empty))
        .nth(unnamed_pos)
        .map(|(_, v)| v)
}

/// Collects variadic `...` arguments from `args` after accounting for `primary_tags` (which may be
/// supplied either by name or positionally) and skipping `option_tags`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` argument slice.
/// * `primary_tags` - Ordered positional parameter names prior to `...`.
/// * `option_tags` - Additional named-only formal parameter names to exclude from `...`.
///
/// # Returns
/// Forwarded `(optional_tag, RVal)` vector for `FUN`.
#[must_use]
fn collect_forwarded_dots(
    args: &[(Option<String>, RVal)],
    primary_tags: &[&str],
    option_tags: &[&str],
) -> Vec<(Option<String>, RVal)> {
    let consumed_unnamed = primary_tags
        .iter()
        .filter(|&&pt| !args.iter().any(|(t, _)| t.as_deref() == Some(pt)))
        .count();
    let mut unnamed_seen = 0_usize;
    let mut extra = Vec::new();
    for (tag, val) in args {
        if let Some(t) = tag.as_deref().filter(|s| !s.is_empty()) {
            if !primary_tags.contains(&t) && !option_tags.contains(&t) {
                extra.push((Some(t.to_owned()), val.clone()));
            }
        } else {
            unnamed_seen = unnamed_seen.saturating_add(1);
            if unnamed_seen > consumed_unnamed {
                extra.push((None, val.clone()));
            }
        }
    }
    extra
}

/// Invokes a resolved callable `fun` with primary slice `slice_arg` plus any forwarded `extra_args`.
///
/// Uses the fast-plan positional shortcut when `extra_args` is empty.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `fun` - Prepared callable [`RVal`].
/// * `slice_arg` - Group subset [`RVal`].
/// * `extra_args` - Forwarded `(optional_tag, RVal)` `...` arguments.
/// * `env_id` - Caller lexical environment id.
///
/// # Returns
/// Evaluated [`RVal`].
///
/// # Errors
/// Propagates callback evaluation errors.
fn invoke_group_callback(
    vm: &mut Vm,
    fun: &RVal,
    slice_arg: RVal,
    extra_args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    if extra_args.is_empty() {
        return vm.invoke_higher_order_positional(fun, vec![slice_arg], env_id);
    }
    let mut call_args = Vec::with_capacity(extra_args.len().saturating_add(1));
    call_args.push((None, slice_arg));
    call_args.extend(extra_args.iter().cloned());
    Ok(vm
        .invoke_evaluated_callable(fun.clone(), call_args, env_id)?
        .value)
}

/// Evaluates `tapply(X, INDEX, FUN = NULL, ..., default = NA, simplify = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Multi-way atomic or list array [`RVal`] (or 1-based flat cell index vector when `FUN = NULL`).
///
/// # Errors
/// Propagates empty `INDEX`, mismatched lengths, or callback errors.
#[allow(clippy::too_many_lines)]
pub fn eval_tapply_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    let primary = ["X", "INDEX", "FUN"];
    let x = match_primary_arg(args, &primary, 0)
        .ok_or_else(|| rt_err("argument \"X\" is missing, with no default"))?;
    let index_arg = match_primary_arg(args, &primary, 1)
        .ok_or_else(|| rt_err("argument \"INDEX\" is missing, with no default"))?;
    let fun_opt = match_primary_arg(args, &primary, 2)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .cloned();
    let na_default = RVal::scalar_lgl(RLogical::Na);
    let default_val = Vm::arg_by_tag_or_pos(args, "default", usize::MAX)
        .unwrap_or(&na_default)
        .clone();
    let simplify = Vm::arg_by_tag_or_pos(args, "simplify", usize::MAX)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);

    // Collect extra `...` args forwarded to FUN
    let extra_args = collect_forwarded_dots(args, &["X", "INDEX", "FUN"], &["default", "simplify"]);

    let n_obs = column_obs_len(x);
    let (raw_idx_list, dnn_opt): (Vec<RVal>, Option<Vec<Option<String>>>) =
        if let RVal::List(lb) = index_arg {
            (lb.elems.clone(), lb.attrs.names.clone())
        } else {
            (vec![index_arg.clone()], None)
        };
    if raw_idx_list.is_empty() {
        return Err(rt_err("'INDEX' is of length zero").into());
    }
    let mut factors = Vec::with_capacity(raw_idx_list.len());
    for el in &raw_idx_list {
        let fp = coerce_to_factor_parts(el)?;
        if fp.codes.len() != n_obs {
            return Err(rt_err("arguments must have same length").into());
        }
        factors.push(fp);
    }

    let extents: Vec<usize> = factors.iter().map(|f| f.levels.len()).collect();
    let total_cells = extents.iter().copied().fold(1_usize, usize::saturating_mul);

    // When FUN is NULL, return 1-based flat cell index vector (NA if any factor is NA or total_cells == 0)
    let Some(fun_raw) = fun_opt else {
        let mut flat_indices = Vec::with_capacity(n_obs);
        for i in 0..n_obs {
            if total_cells == 0 {
                flat_indices.push(RInteger::NA);
                continue;
            }
            let mut flat0 = 0_usize;
            let mut stride = 1_usize;
            let mut has_na = false;
            for (j, fp) in factors.iter().enumerate() {
                let c_ri = fp.codes.get(i).copied().unwrap_or(RInteger::NA);
                if let Some(c0) = level_index_of_code(c_ri, fp.levels.len()) {
                    flat0 = flat0.saturating_add(c0.saturating_mul(stride));
                    stride = stride.saturating_mul(extents.get(j).copied().unwrap_or(1));
                } else {
                    has_na = true;
                    break;
                }
            }
            if has_na {
                flat_indices.push(RInteger::NA);
            } else {
                let idx1 =
                    RInteger::from_finite_i32(i32::try_from(flat0.saturating_add(1)).unwrap_or(1))
                        .unwrap_or(RInteger::NA);
                flat_indices.push(idx1);
            }
        }
        return Ok(RVal::int_vec(flat_indices));
    };

    let fun = vm.resolve_and_prepare_higher_order_fun(fun_raw, env_id)?;

    // Single-pass partition of valid cells via ByteKeyGroupTable
    let mut valid_keys: Vec<Vec<u8>> = Vec::with_capacity(n_obs);
    let mut valid_pos_1based: Vec<RInteger> = Vec::with_capacity(n_obs);
    if total_cells > 0 {
        for i in 0..n_obs {
            let mut flat0 = 0_usize;
            let mut stride = 1_usize;
            let mut has_na = false;
            for (j, fp) in factors.iter().enumerate() {
                let c_ri = fp.codes.get(i).copied().unwrap_or(RInteger::NA);
                if let Some(c0) = level_index_of_code(c_ri, fp.levels.len()) {
                    flat0 = flat0.saturating_add(c0.saturating_mul(stride));
                    stride = stride.saturating_mul(extents.get(j).copied().unwrap_or(1));
                } else {
                    has_na = true;
                    break;
                }
            }
            if !has_na {
                let key_u64 = u64::try_from(flat0).unwrap_or(0);
                valid_keys.push(key_u64.to_le_bytes().to_vec());
                let p1 = RInteger::from_finite_i32(i32::try_from(i.saturating_add(1)).unwrap_or(1))
                    .unwrap_or(RInteger::ONE);
                valid_pos_1based.push(p1);
            }
        }
    }
    let table = ByteKeyGroupTable::partition(&valid_keys);

    let mut cell_results: Vec<Option<RVal>> = Vec::with_capacity(total_cells);
    let mut warns = Vec::new();
    for cell_idx in 0..total_cells {
        let probe = u64::try_from(cell_idx).unwrap_or(0).to_le_bytes();
        if let Some(bucket) = table
            .lookup_group(&probe)
            .and_then(|gid| table.buckets.get(gid))
        {
            let idxs: Vec<RInteger> = bucket
                .iter()
                .filter_map(|&vi| valid_pos_1based.get(vi).copied())
                .collect();
            let sub = slice_observations(vm, x, &idxs, &mut warns)?;
            let val = invoke_group_callback(vm, &fun, sub, &extra_args, env_id)?;
            cell_results.push(Some(val));
        } else {
            cell_results.push(None);
        }
    }

    let dimnames: DimNamesList = factors
        .iter()
        .map(|fp| (!fp.levels.is_empty()).then(|| fp.levels.iter().cloned().map(Some).collect()))
        .collect();
    let clean_dn = dimnames.iter().any(Option::is_some).then_some(dimnames);
    let mut custom = BTreeMap::new();
    if let Some(dnn) = dnn_opt
        && dnn
            .iter()
            .any(|o| o.as_deref().is_some_and(|s| !s.is_empty()))
    {
        custom.insert(".dnn".to_owned(), RVal::chr_vec(dnn));
    }

    let can_simplify = simplify
        && cell_results
            .iter()
            .flatten()
            .all(|v| matches!(v, RVal::Atomic(_) | RVal::CompactSeq(..)) && v.r_len_u64() == 1);
    let mut out = if can_simplify {
        if total_cells == 0 {
            RVal::lgl_vec(Vec::new())
        } else {
            let pairs: Vec<(Option<String>, RVal)> = cell_results
                .iter()
                .map(|opt| (None, opt.as_ref().unwrap_or(&default_val).clone()))
                .collect();
            combine_c(&pairs, &mut warns)?
        }
    } else {
        let elems: Vec<RVal> = cell_results
            .into_iter()
            .map(|opt| opt.unwrap_or(RVal::Null))
            .collect();
        RVal::list_with_names(elems, None)
    };

    let mut dummy = 0_u64;
    let _ = out.attrs_mut(&mut dummy).map(|at| {
        at.names = None;
        at.dim = Some(extents);
        at.dimnames = clean_dn;
        for (k, v) in custom {
            at.custom.insert(k, v);
        }
    });
    Ok(out)
}

/// Evaluates `by`, `by.default`, or `by.data.frame`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"by"`, `"by.default"`, or `"by.data.frame"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// `"by"`-classed multi-way result [`EvalOutput`].
///
/// # Errors
/// Propagates missing-argument or callback evaluation errors.
pub fn eval_by_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult {
    let primary = ["data", "INDICES", "FUN"];
    let data = match_primary_arg(&args, &primary, 0)
        .cloned()
        .ok_or_else(|| rt_err("argument \"data\" is missing, with no default"))?;
    if name == "by"
        && data.is_object()
        && let Some((mname, mfn, rem)) = vm.find_s3_op_or_group("by", None, &data, env_id)
    {
        let ctx = S3ActiveContext {
            generic: "by".to_owned(),
            method_name: mname,
            remaining_classes: rem,
            forwarded_args: args,
            search_env: env_id,
        };
        return vm.invoke_s3_method_with_ctx(mfn, ctx);
    }
    let indices = match_primary_arg(&args, &primary, 1)
        .cloned()
        .ok_or_else(|| rt_err("argument \"INDICES\" is missing, with no default"))?;
    let fun = match_primary_arg(&args, &primary, 2)
        .cloned()
        .ok_or_else(|| rt_err("argument \"FUN\" is missing, with no default"))?;
    let simplify = Vm::arg_by_tag_or_pos(&args, "simplify", usize::MAX)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);

    let mut tapply_args = vec![
        (Some("X".to_owned()), data),
        (Some("INDEX".to_owned()), indices),
        (Some("FUN".to_owned()), fun),
        (Some("simplify".to_owned()), RVal::scalar_bool(simplify)),
    ];
    tapply_args.extend(collect_forwarded_dots(
        &args,
        &["data", "INDICES", "FUN"],
        &["simplify"],
    ));
    let mut res = eval_tapply_builtin(vm, &tapply_args, env_id)?;
    let mut dummy = 0_u64;
    let _ = res.attrs_mut(&mut dummy).map(|at| {
        at.class = Some(vec!["by".to_owned()]);
    });
    Ok(EvalOutput::vis(res))
}

/// Evaluates `print.by(x, ...)` writing R-formatted group sections to `vm.stdout`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Invisible `x`.
fn eval_print_by(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> EvalOutput {
    let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
    let elems = to_list_elems(&x).unwrap_or_default();
    let fallback_dims = vec![elems.len()];
    let dims = x
        .attrs()
        .and_then(|a| a.dim.clone())
        .unwrap_or(fallback_dims);
    let dn = x.attrs().and_then(|a| a.dimnames.clone());
    let dnn = x
        .attrs()
        .and_then(|a| a.custom.get(".dnn"))
        .and_then(|v| to_chr_vec(v).ok())
        .unwrap_or_default();
    let mut out = String::new();
    for (flat_idx, val) in elems.iter().enumerate() {
        if flat_idx > 0 {
            out.push_str("------------------------------------------------------------\n");
        }
        let mut rem = flat_idx;
        for (ax, &ext) in dims.iter().enumerate() {
            let step = ext.max(1);
            let coord = rem.checked_rem(step).unwrap_or(0);
            rem = rem.checked_div(step).unwrap_or(0);
            let axis_name = dnn
                .get(ax)
                .and_then(Option::as_deref)
                .filter(|s| !s.is_empty())
                .unwrap_or("INDICES");
            let lvl_lbl = dn
                .as_ref()
                .and_then(|d| d.get(ax))
                .and_then(Option::as_ref)
                .and_then(|v| v.get(coord))
                .and_then(Option::as_deref)
                .unwrap_or("");
            let _ = writeln!(out, "{axis_name}: {lvl_lbl}");
        }
        let _ = writeln!(out, "{}", format_rval_for_print(val));
    }
    vm.stdout.push_str(&out);
    EvalOutput::invis(x)
}

/// Evaluates `ave(x, ..., FUN = mean)` using [`ByteKeyGroupTable::partition`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Group-averaged vector [`RVal`] matching `length(x)` and `names(x)`.
///
/// # Errors
/// Propagates missing `x`, grouping length mismatch, or callback errors.
#[allow(clippy::too_many_lines)]
pub fn eval_ave_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    let mut x_opt: Option<RVal> = None;
    let mut fun_opt: Option<RVal> = None;
    let mut groups: Vec<RVal> = Vec::new();
    for (tag, val) in args {
        match tag.as_deref() {
            Some("x") => x_opt = Some(val.clone()),
            Some("FUN") => fun_opt = Some(val.clone()),
            _ => {
                if x_opt.is_none() && tag.as_deref().is_none_or(str::is_empty) {
                    x_opt = Some(val.clone());
                } else {
                    groups.push(val.clone());
                }
            }
        }
    }
    let x = x_opt.ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let fun_raw = fun_opt.unwrap_or_else(|| RVal::Builtin("mean".to_owned()));
    let fun = vm.resolve_and_prepare_higher_order_fun(fun_raw, env_id)?;

    let n = usize::try_from(x.r_len_u64()).unwrap_or(0);
    if n == 0 {
        return Ok(x);
    }
    let na_scalar = RVal::scalar_lgl(RLogical::Na);
    let x_names = x.attrs().and_then(|a| a.names.clone());
    let mut warns = Vec::new();

    if groups.is_empty() {
        let agg = vm.invoke_higher_order_positional(&fun, vec![x], env_id)?;
        let agg_elems = to_list_elems(&agg)?;
        let pairs: Vec<(Option<String>, RVal)> = (0..n)
            .map(|i| {
                let tag = x_names.as_ref().and_then(|nm| nm.get(i)).cloned().flatten();
                let v = agg_elems
                    .get(i.checked_rem(agg_elems.len().max(1)).unwrap_or(0))
                    .unwrap_or(&na_scalar)
                    .clone();
                (tag, v)
            })
            .collect();
        let out = combine_c(&pairs, &mut warns)?;
        return Ok(out);
    }

    let mut fps = Vec::with_capacity(groups.len());
    for g in &groups {
        let fp = coerce_to_factor_parts(g)?;
        if fp.codes.len() != n {
            return Err(rt_err("grouping factor must have same length as 'x'").into());
        }
        fps.push(fp);
    }

    let mut out_slots: Vec<RVal> = to_list_elems(&x).unwrap_or_default();

    let mut valid_keys: Vec<Vec<u8>> = Vec::with_capacity(n);
    let mut valid_orig_rows: Vec<usize> = Vec::with_capacity(n);
    for i in 0..n {
        let mut key = Vec::with_capacity(fps.len().saturating_mul(4));
        let mut has_na = false;
        for fp in &fps {
            let c_ri = fp.codes.get(i).copied().unwrap_or(RInteger::NA);
            if let Some(c0) = level_index_of_code(c_ri, fp.levels.len()) {
                let ci = i32::try_from(c0.saturating_add(1)).unwrap_or(1);
                key.extend_from_slice(&ci.to_le_bytes());
            } else {
                has_na = true;
                break;
            }
        }
        if !has_na {
            valid_keys.push(key);
            valid_orig_rows.push(i);
        }
    }
    let table = ByteKeyGroupTable::partition(&valid_keys);
    for bucket in &table.buckets {
        let idxs_1based: Vec<RInteger> = bucket
            .iter()
            .filter_map(|&vi| valid_orig_rows.get(vi).copied())
            .map(|orig_i| {
                RInteger::from_finite_i32(i32::try_from(orig_i.saturating_add(1)).unwrap_or(1))
                    .unwrap_or(RInteger::ONE)
            })
            .collect();
        let sub_x = eval_subset_single(&x, &[RVal::int_vec(idxs_1based)], true, &mut warns)?;
        let g_res = vm.invoke_higher_order_positional(&fun, vec![sub_x], env_id)?;
        let g_elems = to_list_elems(&g_res)?;
        for (pos_in_b, &vi) in bucket.iter().enumerate() {
            let orig_i = valid_orig_rows.get(vi).copied().unwrap_or(0);
            let replacement = g_elems
                .get(pos_in_b.checked_rem(g_elems.len().max(1)).unwrap_or(0))
                .unwrap_or(&na_scalar)
                .clone();
            let _ = out_slots.get_mut(orig_i).map(|slot| *slot = replacement);
        }
    }

    let pairs: Vec<(Option<String>, RVal)> = out_slots
        .into_iter()
        .enumerate()
        .map(|(i, v)| {
            let tag = x_names.as_ref().and_then(|nm| nm.get(i)).cloned().flatten();
            (tag, v)
        })
        .collect();
    let out = combine_c(&pairs, &mut warns)?;
    Ok(out)
}

/// Evaluates `aggregate`, `aggregate.default`, `aggregate.data.frame`, or `aggregate.formula`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin or S3 method name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Aggregated `data.frame` [`EvalOutput`].
///
/// # Errors
/// Propagates formula/grouping validation or callback evaluation errors.
pub fn eval_aggregate_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult {
    let first = Vm::arg_by_tag_or_pos(&args, "x", 0)
        .or_else(|| Vm::arg_by_tag_or_pos(&args, "formula", 0))
        .cloned()
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;

    if name == "aggregate"
        && first.is_object()
        && let Some((mname, mfn, rem)) = vm.find_s3_op_or_group("aggregate", None, &first, env_id)
    {
        let ctx = S3ActiveContext {
            generic: "aggregate".to_owned(),
            method_name: mname,
            remaining_classes: rem,
            forwarded_args: args,
            search_env: env_id,
        };
        return vm.invoke_s3_method_with_ctx(mfn, ctx);
    }

    if name == "aggregate.formula" || is_formula_rval(&first) {
        return Ok(EvalOutput::vis(eval_aggregate_formula(
            vm, &first, &args, env_id,
        )?));
    }
    Ok(EvalOutput::vis(eval_aggregate_data_frame_method(
        vm, &first, &args, env_id,
    )?))
}

/// Returns `true` when `val` is an R formula call (`head == Symbol("~")`).
///
/// # Arguments
/// * `val` - Inspected [`RVal`].
///
/// # Returns
/// `true` iff `val` is a `~` call.
#[must_use]
fn is_formula_rval(val: &RVal) -> bool {
    matches!(val, RVal::Call(lc) if matches!(&lc.head, RVal::Symbol(s) if s == "~"))
}

/// Evaluates `aggregate.data.frame(x, by, FUN, ..., simplify = TRUE, drop = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x_val` - Data vector, matrix, or `data.frame`.
/// * `args` - Full argument slice.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Summary `data.frame` [`RVal`].
///
/// # Errors
/// Propagates invalid `by` list, mismatched lengths, or callback evaluation errors.
#[allow(clippy::too_many_lines)]
fn eval_aggregate_data_frame_method(
    vm: &mut Vm,
    x_val: &RVal,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    let primary = ["x", "by", "FUN"];
    let by_val = match_primary_arg(args, &primary, 1)
        .ok_or_else(|| rt_err("argument \"by\" is missing, with no default"))?;
    let RVal::List(by_lb) = by_val else {
        return Err(rt_err("'by' must be a list").into());
    };
    if by_lb.elems.is_empty() {
        return Err(rt_err("'by' must contain at least one grouping element").into());
    }
    let fun_raw = match_primary_arg(args, &primary, 2)
        .cloned()
        .ok_or_else(|| rt_err("argument \"FUN\" is missing, with no default"))?;
    let simplify = Vm::arg_by_tag_or_pos(args, "simplify", usize::MAX)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);
    let drop_unused = Vm::arg_by_tag_or_pos(args, "drop", usize::MAX)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);

    let extra_args = collect_forwarded_dots(args, &["x", "by", "FUN"], &["simplify", "drop"]);

    let df_x = if is_data_frame(x_val) {
        x_val.clone()
    } else {
        coerce_as_data_frame(vm, &[(None, x_val.clone())])?
    };
    let empty_lb = ListBox {
        elems: Vec::new(),
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs::default(),
    };
    let x_lb = df_listbox_or(&df_x, &empty_lb);
    let nrows = RowNamesStorage::from_list_box(x_lb).row_count().get();
    let group_names: Vec<String> = (0..by_lb.elems.len())
        .map(|j| {
            by_lb
                .attrs
                .names
                .as_ref()
                .and_then(|nms| nms.get(j))
                .and_then(Option::as_deref)
                .filter(|s| !s.is_empty())
                .map_or_else(|| format!("Group.{}", j.saturating_add(1)), str::to_owned)
        })
        .collect();

    run_grouped_dataframe_aggregation(
        vm,
        &by_lb.elems,
        &group_names,
        &x_lb.elems,
        &extract_df_col_names(x_lb),
        nrows,
        fun_raw,
        &extra_args,
        simplify,
        drop_unused,
        env_id,
    )
}

/// Evaluates `aggregate.formula(formula, data, FUN, ..., subset, na.action)` supporting
/// `y ~ g1 + g2`, `cbind(y1, y2) ~ g1 + g2`, `. ~ g1 + g2`, and `y ~ .`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `formula_val` - Two-sided `~` formula [`RVal`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Aggregated `data.frame` [`RVal`].
///
/// # Errors
/// Propagates one-sided formula, missing `FUN`, or column evaluation errors.
#[allow(clippy::too_many_lines)]
fn eval_aggregate_formula(
    vm: &mut Vm,
    formula_val: &RVal,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    let RVal::Call(lc) = formula_val else {
        return Err(rt_err("'formula' must be a formula").into());
    };
    if lc.args.len() < 2 {
        return Err(rt_err("'formula' missing left hand side").into());
    }
    let lhs_expr = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
    let rhs_expr = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
    let form_env = if let Some(RVal::Env(eid)) = lc.attrs.custom.get(".Environment") {
        *eid
    } else {
        env_id
    };

    let primary = ["formula", "data", "FUN"];
    let data_opt = match_primary_arg(args, &primary, 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let fun_raw = match_primary_arg(args, &primary, 2)
        .cloned()
        .ok_or_else(|| rt_err("argument \"FUN\" is missing, with no default"))?;
    let subset_opt = Vm::arg_by_tag_or_pos(args, "subset", usize::MAX)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let simplify = Vm::arg_by_tag_or_pos(args, "simplify", usize::MAX)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);
    let drop_unused = Vm::arg_by_tag_or_pos(args, "drop", usize::MAX)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);
    let omit_na = !matches!(
        Vm::arg_by_tag_or_pos(args, "na.action", usize::MAX),
        Some(RVal::Null)
    );

    let extra_args = collect_forwarded_dots(
        args,
        &["formula", "data", "FUN"],
        &["x", "subset", "na.action", "simplify", "drop"],
    );

    let mask_env = data_opt.map_or(form_env, |dv| vm.populate_data_mask_env(dv, form_env));
    let df_cols: Vec<(String, RVal)> = data_opt.and_then(as_data_frame_list).map_or_default(|lb| {
        extract_df_col_names(lb)
            .into_iter()
            .zip(lb.elems.iter().cloned())
            .collect()
    });

    // Expand RHS and LHS terms supporting `.` dot notation and `cbind(...)`
    let mut raw_rhs_terms = Vec::new();
    collect_plus_terms(rhs_expr, &mut raw_rhs_terms);
    let rhs_has_dot = raw_rhs_terms
        .iter()
        .any(|e| matches!(e, RVal::Symbol(s) if s == "."));
    let lhs_is_dot = matches!(lhs_expr, RVal::Symbol(s) if s == ".");

    let mut lhs_names = Vec::new();
    let mut lhs_cols = Vec::new();
    let mut rhs_names = Vec::new();
    let mut rhs_cols = Vec::new();

    if !rhs_has_dot {
        for term in &raw_rhs_terms {
            let nm = deparse_val(term);
            let col = vm.eval_expr(term, mask_env)?.value;
            rhs_names.push(nm);
            rhs_cols.push(col);
        }
    }
    if lhs_is_dot {
        for (cn, col) in &df_cols {
            if !rhs_names.iter().any(|rn| rn == cn) {
                lhs_names.push(cn.clone());
                lhs_cols.push(col.clone());
            }
        }
    } else if let RVal::Call(cbind_call) = lhs_expr
        && matches!(&cbind_call.head, RVal::Symbol(s) if s == "cbind")
    {
        for (tag, sub_e) in &cbind_call.args {
            let nm = tag
                .as_deref()
                .filter(|s| !s.is_empty())
                .map_or_else(|| deparse_val(sub_e), str::to_owned);
            let col = vm.eval_expr(sub_e, mask_env)?.value;
            lhs_names.push(nm);
            lhs_cols.push(col);
        }
    } else {
        let nm = deparse_val(lhs_expr);
        let col = vm.eval_expr(lhs_expr, mask_env)?.value;
        lhs_names.push(nm);
        lhs_cols.push(col);
    }
    if rhs_has_dot {
        for term in &raw_rhs_terms {
            if matches!(term, RVal::Symbol(s) if s == ".") {
                for (cn, col) in &df_cols {
                    if !lhs_names.iter().any(|ln| ln == cn) && !rhs_names.iter().any(|rn| rn == cn)
                    {
                        rhs_names.push(cn.clone());
                        rhs_cols.push(col.clone());
                    }
                }
            } else {
                let nm = deparse_val(term);
                let col = vm.eval_expr(term, mask_env)?.value;
                rhs_names.push(nm);
                rhs_cols.push(col);
            }
        }
    }
    if rhs_cols.is_empty() || lhs_cols.is_empty() {
        return Err(rt_err("no variables in formula to aggregate").into());
    }

    let nrows = rhs_cols.first().map_or(0, column_obs_len);
    let keep_rows = resolve_formula_keep_rows(nrows, subset_opt, omit_na, &lhs_cols, &rhs_cols)?;
    let mut warns = Vec::new();
    let idx_rval = RVal::int_vec(keep_rows.clone());
    let filtered_rhs: Vec<RVal> = rhs_cols
        .iter()
        .map(|c| eval_subset_single(c, core::slice::from_ref(&idx_rval), true, &mut warns))
        .collect::<RookResult<_>>()?;
    let filtered_lhs: Vec<RVal> = lhs_cols
        .iter()
        .map(|c| eval_subset_single(c, core::slice::from_ref(&idx_rval), true, &mut warns))
        .collect::<RookResult<_>>()?;

    run_grouped_dataframe_aggregation(
        vm,
        &filtered_rhs,
        &rhs_names,
        &filtered_lhs,
        &lhs_names,
        keep_rows.len(),
        fun_raw,
        &extra_args,
        simplify,
        drop_unused,
        env_id,
    )
}

/// Core shared engine for `aggregate.data.frame` and `aggregate.formula` backed by [`ByteKeyGroupTable`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `group_cols` - Grouping vectors (`len == nrows`).
/// * `group_names` - Output grouping column names.
/// * `val_cols` - Value columns to aggregate (`len == nrows`).
/// * `val_names` - Output value column names.
/// * `nrows` - Number of input rows.
/// * `fun_raw` - Aggregation function [`RVal`].
/// * `extra_args` - Forwarded `...` arguments for `FUN`.
/// * `simplify` - Whether scalar callback outputs collapse to atomic vectors.
/// * `drop_unused` - Whether unobserved factor combinations are omitted.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Aggregated `data.frame` [`RVal`].
///
/// # Errors
/// Propagates length mismatches or callback evaluation errors.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn run_grouped_dataframe_aggregation(
    vm: &mut Vm,
    group_cols: &[RVal],
    group_names: &[String],
    val_cols: &[RVal],
    val_names: &[String],
    nrows: usize,
    fun_raw: RVal,
    extra_args: &[(Option<String>, RVal)],
    simplify: bool,
    drop_unused: bool,
    env_id: u32,
) -> FlowResult<RVal> {
    let fun = vm.resolve_and_prepare_higher_order_fun(fun_raw, env_id)?;
    let k = group_cols.len();
    let mut fps = Vec::with_capacity(k);
    for gc in group_cols {
        let fp = coerce_to_factor_parts(gc)?;
        if fp.codes.len() != nrows {
            return Err(rt_err("arguments must have same length").into());
        }
        fps.push(fp);
    }

    let mut valid_keys: Vec<Vec<u8>> = Vec::with_capacity(nrows);
    let mut valid_orig_rows: Vec<usize> = Vec::with_capacity(nrows);
    let mut valid_code_tuples: Vec<Vec<usize>> = Vec::with_capacity(nrows);
    for r in 0..nrows {
        let mut key = Vec::with_capacity(k.saturating_mul(4));
        let mut tup = Vec::with_capacity(k);
        let mut has_na = false;
        for fp in &fps {
            let c_ri = fp.codes.get(r).copied().unwrap_or(RInteger::NA);
            if let Some(c0) = level_index_of_code(c_ri, fp.levels.len()) {
                let ci = i32::try_from(c0.saturating_add(1)).unwrap_or(1);
                key.extend_from_slice(&ci.to_le_bytes());
                tup.push(c0);
            } else {
                has_na = true;
                break;
            }
        }
        if !has_na {
            valid_keys.push(key);
            valid_orig_rows.push(r);
            valid_code_tuples.push(tup);
        }
    }
    let table = ByteKeyGroupTable::partition(&valid_keys);

    // Build ordered list of `(code_tuple, Option<group_id>)` where `group_cols[0]` varies fastest!
    let mut ordered_groups: Vec<(Vec<usize>, Option<usize>)> = Vec::new();
    if drop_unused {
        let mut discovered: Vec<(Vec<usize>, Vec<usize>, usize)> = (0..table.group_count())
            .map(|gid| {
                let rep = table.first_rep_indices.get(gid).copied().unwrap_or(0);
                let tup = valid_code_tuples.get(rep).cloned().unwrap_or_default();
                let rev_rank: Vec<usize> = tup.iter().copied().rev().collect();
                (rev_rank, tup, gid)
            })
            .collect();
        discovered.sort_by(|a, b| a.0.cmp(&b.0));
        for (_, tup, gid) in discovered {
            ordered_groups.push((tup, Some(gid)));
        }
    } else {
        let total = fps
            .iter()
            .map(|f| f.levels.len())
            .fold(1_usize, usize::saturating_mul);
        for m in 0..total {
            let mut tup = Vec::with_capacity(k);
            let mut probe = Vec::with_capacity(k.saturating_mul(4));
            let mut rem = m;
            for fp in &fps {
                let ext = fp.levels.len().max(1);
                let c0 = rem.checked_rem(ext).unwrap_or(0);
                rem = rem.checked_div(ext).unwrap_or(0);
                tup.push(c0);
                let ci = i32::try_from(c0.saturating_add(1)).unwrap_or(1);
                probe.extend_from_slice(&ci.to_le_bytes());
            }
            let gid_opt = table.lookup_group(&probe);
            ordered_groups.push((tup, gid_opt));
        }
    }

    let n_out = ordered_groups.len();
    let mut warns = Vec::new();
    let mut out_cols = Vec::with_capacity(k.saturating_add(val_cols.len()));
    let mut out_names = Vec::with_capacity(k.saturating_add(val_cols.len()));

    // Materialize grouping columns preserving original input column types!
    for (j, gc) in group_cols.iter().enumerate() {
        out_names.push(group_names.get(j).cloned().unwrap_or_default());
        if let Some(orig_fp) = extract_factor_parts(gc) {
            let codes = ordered_groups
                .iter()
                .map(|(tup, _)| {
                    let c0 = tup.get(j).copied().unwrap_or(0);
                    RInteger::from_finite_i32(i32::try_from(c0.saturating_add(1)).unwrap_or(1))
                        .unwrap_or(RInteger::NA)
                })
                .collect();
            out_cols.push(build_factor_rval(FactorParts {
                codes,
                levels: orig_fp.levels,
                is_ordered: orig_fp.is_ordered,
            }));
        } else if ordered_groups.iter().all(|(_, g)| g.is_some()) {
            let rep_idxs: Vec<RInteger> = ordered_groups
                .iter()
                .map(|(_, g_opt)| {
                    let gid = g_opt.unwrap_or(0);
                    let vi = table.first_rep_indices.get(gid).copied().unwrap_or(0);
                    let orig_r = valid_orig_rows.get(vi).copied().unwrap_or(0);
                    RInteger::from_finite_i32(i32::try_from(orig_r.saturating_add(1)).unwrap_or(1))
                        .unwrap_or(RInteger::ONE)
                })
                .collect();
            out_cols.push(
                eval_subset_single(gc, &[RVal::int_vec(rep_idxs)], true, &mut warns)
                    .unwrap_or(RVal::Null),
            );
        } else {
            let fp_j = fps.get(j);
            let strs: Vec<Option<String>> = ordered_groups
                .iter()
                .map(|(tup, _)| {
                    let c0 = tup.get(j).copied().unwrap_or(0);
                    fp_j.and_then(|f| f.levels.get(c0)).cloned()
                })
                .collect();
            out_cols.push(RVal::chr_vec(strs));
        }
    }

    // Aggregate each value column across ordered_groups
    for (m, vc) in val_cols.iter().enumerate() {
        out_names.push(val_names.get(m).cloned().unwrap_or_default());
        let mut group_vals: Vec<Option<RVal>> = Vec::with_capacity(n_out);
        for (_, gid_opt) in &ordered_groups {
            if let Some(bucket) = gid_opt.and_then(|gid| table.buckets.get(gid)) {
                let idxs_1based: Vec<RInteger> = bucket
                    .iter()
                    .filter_map(|&vi| valid_orig_rows.get(vi).copied())
                    .map(|orig_r| {
                        RInteger::from_finite_i32(
                            i32::try_from(orig_r.saturating_add(1)).unwrap_or(1),
                        )
                        .unwrap_or(RInteger::ONE)
                    })
                    .collect();
                let slice =
                    eval_subset_single(vc, &[RVal::int_vec(idxs_1based)], true, &mut warns)?;
                let v = invoke_group_callback(vm, &fun, slice, extra_args, env_id)?;
                group_vals.push(Some(v));
            } else {
                group_vals.push(None);
            }
        }
        let all_scalar = simplify
            && group_vals
                .iter()
                .flatten()
                .all(|v| matches!(v, RVal::Atomic(_) | RVal::CompactSeq(..)) && v.r_len_u64() == 1);
        let na_fill = RVal::scalar_lgl(RLogical::Na);
        let col_out = if all_scalar {
            if n_out == 0 {
                eval_subset_single(vc, &[RVal::int_vec(Vec::new())], true, &mut warns)?
            } else {
                let pairs: Vec<(Option<String>, RVal)> = group_vals
                    .iter()
                    .map(|opt| (None, opt.as_ref().unwrap_or(&na_fill).clone()))
                    .collect();
                combine_c(&pairs, &mut warns).unwrap_or(RVal::Null)
            }
        } else {
            let elems = group_vals
                .iter()
                .map(|opt| opt.as_ref().unwrap_or(&na_fill).clone())
                .collect();
            RVal::list_with_names(elems, None)
        };
        out_cols.push(col_out);
    }

    Ok(build_data_frame_rval(
        out_cols,
        out_names,
        &RowNamesStorage::CompactAuto(RowCount::new(n_out)),
        None,
    ))
}

/// Flattens `a + b + c` formula expressions into ordered term expressions.
///
/// # Arguments
/// * `expr` - Formula sub-expression [`RVal`].
/// * `out` - Output term accumulator.
fn collect_plus_terms(expr: &RVal, out: &mut Vec<RVal>) {
    if let RVal::Call(lc) = expr
        && matches!(&lc.head, RVal::Symbol(s) if s == "+")
        && let [(_, l), (_, r)] = lc.args.as_slice()
    {
        collect_plus_terms(l, out);
        collect_plus_terms(r, out);
        return;
    }
    out.push(expr.clone());
}

/// Computes 1-based row indices kept after applying optional `subset` and `na.omit` across `cols_a` and `cols_b`.
///
/// # Arguments
/// * `nrows` - Total row count.
/// * `subset_opt` - Optional logical or integer row subset [`RVal`].
/// * `omit_na` - Whether rows containing `NA` in any column are dropped.
/// * `cols_a` - First set of evaluated columns.
/// * `cols_b` - Second set of evaluated columns.
///
/// # Returns
/// 1-based [`RInteger`] vector of retained rows.
///
/// # Errors
/// Propagates invalid `subset` coercion errors.
fn resolve_formula_keep_rows(
    nrows: usize,
    subset_opt: Option<&RVal>,
    omit_na: bool,
    cols_a: &[RVal],
    cols_b: &[RVal],
) -> RookResult<Vec<RInteger>> {
    let mut candidate_0based: Vec<usize> = if let Some(sub_v) = subset_opt {
        if matches!(sub_v.typeof_str(), "logical") {
            let lgls = to_lgl_vec(sub_v).unwrap_or_default();
            (0..nrows)
                .filter(|&r| {
                    lgls.get(r.checked_rem(lgls.len().max(1)).unwrap_or(0))
                        .copied()
                        == Some(RLogical::True)
                })
                .collect()
        } else {
            let mut warns = Vec::new();
            let ints = to_int_vec(sub_v, &mut warns)?;
            ints.into_iter()
                .filter_map(RInteger::to_finite_i32)
                .filter(|&i| i >= 1)
                .filter_map(|i| usize::try_from(i.saturating_sub(1)).ok())
                .filter(|&r| r < nrows)
                .collect()
        }
    } else {
        (0..nrows).collect()
    };

    if omit_na {
        let mut row_has_na = vec![false; nrows];
        for col in cols_a.iter().chain(cols_b.iter()) {
            mark_column_na_rows(col, &mut row_has_na);
        }
        candidate_0based.retain(|&r| !row_has_na.get(r).copied().unwrap_or(false));
    }

    Ok(candidate_0based
        .into_iter()
        .map(|r| {
            RInteger::from_finite_i32(i32::try_from(r.saturating_add(1)).unwrap_or(1))
                .unwrap_or(RInteger::ONE)
        })
        .collect())
}

/// Marks `row_has_na[r] = true` wherever `col` contains an `NA` (or `NaN`) observation.
///
/// # Arguments
/// * `col` - Inspected column [`RVal`].
/// * `row_has_na` - Mutable per-row boolean mask.
fn mark_column_na_rows(col: &RVal, row_has_na: &mut [bool]) {
    let RVal::Atomic(vb) = col else {
        return;
    };
    match &vb.storage {
        AtomicStorage::Logical(v) => {
            for (r, slot) in row_has_na.iter_mut().enumerate() {
                if v.get(r).copied() == Some(RLogical::Na) {
                    *slot = true;
                }
            }
        }
        AtomicStorage::Integer(v) => {
            for (r, slot) in row_has_na.iter_mut().enumerate() {
                if v.get(r).is_some_and(|i| i.is_na()) {
                    *slot = true;
                }
            }
        }
        AtomicStorage::Double(v) => {
            for (r, slot) in row_has_na.iter_mut().enumerate() {
                if v.get(r).is_some_and(|d| d.is_na_or_nan()) {
                    *slot = true;
                }
            }
        }
        AtomicStorage::Character(v) => {
            for (r, slot) in row_has_na.iter_mut().enumerate() {
                if v.get(r).is_some_and(Option::is_none) {
                    *slot = true;
                }
            }
        }
        AtomicStorage::Complex(v) => {
            for (r, slot) in row_has_na.iter_mut().enumerate() {
                if v.get(r).is_some_and(|c| c.is_na()) {
                    *slot = true;
                }
            }
        }
        AtomicStorage::Raw(_) => {}
    }
}

/// Extracts string column names from a `data.frame` [`ListBox`].
///
/// # Arguments
/// * `lb` - Underlying `data.frame` [`ListBox`].
///
/// # Returns
/// `Vec<String>` of length `lb.elems.len()`.
#[must_use]
fn extract_df_col_names(lb: &ListBox) -> Vec<String> {
    (0..lb.elems.len())
        .map(|j| {
            let fallback = format!("V{}", j.saturating_add(1));
            lb.attrs
                .names
                .as_ref()
                .and_then(|n| n.get(j))
                .and_then(Option::clone)
                .unwrap_or(fallback)
        })
        .collect()
}

// ============================================================================
// Section 4: Contingency Tables (`table`, `xtabs`, `ftable`, margins & proportions)
// ============================================================================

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
    let (excluded_strs, exclude_na) = match exclude_opt {
        None => (BTreeSet::new(), matches!(use_na, TableUseNaMode::No)),
        Some(RVal::Null) => (BTreeSet::new(), false),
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
            (set, has_na)
        }
    };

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
#[allow(clippy::too_many_lines)]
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

    let mask_env = data_opt.map_or(form_env, |dv| vm.populate_data_mask_env(dv, form_env));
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
            let nm = deparse_val(term);
            let col = vm.eval_expr(term, mask_env)?.value;
            rhs_names.push(nm);
            rhs_cols.push(col);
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

    // Weighted two-sided `freq ~ g1 + g2`
    let is_int_weights = matches!(weights_val.typeof_str(), "integer" | "logical");
    let extents: Vec<usize> = axes.iter().map(|a| a.levels.len()).collect();
    let total_cells = extents.iter().copied().fold(1_usize, usize::saturating_mul);
    let n_obs = axes.first().map_or(0, |a| a.bins.len());

    let storage = if is_int_weights {
        let weights_int = to_int_vec(&weights_val, &mut warns).unwrap_or_default();
        let mut sums_i64 = vec![0_i64; total_cells];
        if total_cells > 0 {
            for i in 0..n_obs {
                let Some(wi) = weights_int.get(i).and_then(|r| r.to_finite_i32()) else {
                    continue;
                };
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
        let weights_dbl = to_dbl_vec(&weights_val, &mut warns)?;
        vm.flush_warnings(warns, env_id)?;
        let mut sums = vec![0.0_f64; total_cells];
        if total_cells > 0 {
            for i in 0..n_obs {
                let w = weights_dbl.get(i).copied().unwrap_or(RDouble::NA);
                if w.is_na_or_nan() {
                    continue;
                }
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
            out_cols.push(build_factor_rval(FactorParts {
                codes,
                levels: clean_levels,
                is_ordered: false,
            }));
        } else {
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
            out_cols.push(RVal::chr_vec(chrs));
        }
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

/// Generates R's default uppercase spreadsheet-style table level labels (`"A"`, `"B"`, ..., `"Z"`, `"AA"`, ...).
///
/// # Arguments
/// * `idx0` - 0-based level index.
///
/// # Returns
/// Uppercase alphabetic label.
#[must_use]
fn base26_level_label(idx0: usize) -> String {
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
fn eval_print_table(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> EvalOutput {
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
#[allow(clippy::too_many_lines)]
pub fn eval_ftable_builtin(args: &[(Option<String>, RVal)]) -> RookResult<RVal> {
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

    let base_tab = if let [(_, single)] = table_args.as_slice()
        && single.attrs().and_then(|a| a.dim.as_ref()).is_some()
    {
        if is_ftable_rval(single) && row_vars_opt.is_none() && col_vars_opt.is_none() {
            return Ok(single.clone());
        }
        single.clone()
    } else {
        eval_table_builtin(&table_args)?
    };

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

    let parsed_rv = parse_ftable_var_spec(row_vars_opt, &axis_names)?;
    let parsed_cv = parse_ftable_var_spec(col_vars_opt, &axis_names)?;
    let (row_axes, col_axes): (Vec<usize>, Vec<usize>) = match (parsed_rv, parsed_cv) {
        (None, None) => {
            if ndim <= 1 {
                (Vec::new(), (0..ndim).collect())
            } else {
                (
                    (0..ndim.saturating_sub(1)).collect(),
                    vec![ndim.saturating_sub(1)],
                )
            }
        }
        (Some(rv), None) => {
            let cv = (0..ndim).filter(|ax| !rv.contains(ax)).collect();
            (rv, cv)
        }
        (None, Some(cv)) => {
            let rv = (0..ndim).filter(|ax| !cv.contains(ax)).collect();
            (rv, cv)
        }
        (Some(rv), Some(cv)) => {
            if rv.iter().any(|ax| cv.contains(ax)) {
                return Err(rt_err("'row.vars' and 'col.vars' cannot overlap"));
            }
            // Collapse any unmentioned axes by summing over kept union first if needed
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
                let collapsed = eval_margin_sums(&base_tab, Some(&RVal::int_vec(one_based)))?;
                let sub_row_vars: Vec<RInteger> = (1..=rv.len())
                    .map(|k| {
                        RInteger::from_finite_i32(i32::try_from(k).unwrap_or(1))
                            .unwrap_or(RInteger::ONE)
                    })
                    .collect();
                let sub_col_vars: Vec<RInteger> = (rv.len().saturating_add(1)..=union_axes.len())
                    .map(|k| {
                        RInteger::from_finite_i32(i32::try_from(k).unwrap_or(1))
                            .unwrap_or(RInteger::ONE)
                    })
                    .collect();
                return eval_ftable_builtin(&[
                    (None, collapsed),
                    (Some("row.vars".to_owned()), RVal::int_vec(sub_row_vars)),
                    (Some("col.vars".to_owned()), RVal::int_vec(sub_col_vars)),
                ]);
            }
            (rv, cv)
        }
    };

    // Permute `base_tab` in R's `c(rev(row.vars), rev(col.vars))` order so last row/col var varies fastest!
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

    // Compute source strides in `base_tab`
    let mut src_strides = Vec::with_capacity(ndim);
    let mut st = 1_usize;
    for &d in &dims {
        src_strides.push(st);
        st = st.saturating_mul(d.max(1));
    }

    let total = n_rows.saturating_mul(n_cols);
    let permuted_storage = permute_atomic_storage(&base_tab, &dims, &src_strides, &perm, total)?;

    let build_vars_list = |axes: &[usize]| -> RVal {
        let mut elems = Vec::with_capacity(axes.len());
        let mut names = Vec::with_capacity(axes.len());
        for &ax in axes {
            names.push(axis_names.get(ax).cloned());
            let ext = dims.get(ax).copied().unwrap_or(0);
            let lvls = dn
                .as_ref()
                .and_then(|d| d.get(ax))
                .and_then(Option::clone)
                .unwrap_or_else(|| (0..ext).map(|k| Some(base26_level_label(k))).collect());
            elems.push(RVal::chr_vec(lvls));
        }
        RVal::list_with_names(elems, Some(names))
    };

    let mut custom = BTreeMap::new();
    custom.insert("row.vars".to_owned(), build_vars_list(&row_axes));
    custom.insert("col.vars".to_owned(), build_vars_list(&col_axes));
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

/// Parses an optional `row.vars` / `col.vars` argument (1-based integers or axis name strings) into 0-based axis indices.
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

/// Builds the 2-D character matrix for `format.ftable(x, quote = TRUE)` and renders display lines for `print.ftable`.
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
#[allow(clippy::too_many_lines)]
pub fn format_ftable_rval(x: &RVal, quote: bool) -> RookResult<(RVal, String)> {
    if !is_ftable_rval(x) {
        return Err(rt_err("'x' must be an \"ftable\" object"));
    }
    let dims = x.attrs().and_then(|a| a.dim.clone()).unwrap_or_default();
    let nr = dims.first().copied().unwrap_or(0);
    let nc = dims.get(1).copied().unwrap_or(0);

    let extract_vars = |key: &str| -> Vec<(String, Vec<String>)> {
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
    };
    let row_vars = extract_vars("row.vars");
    let col_vars = extract_vars("col.vars");

    let row_var_cnt = row_vars.len();
    let col_var_cnt = col_vars.len();
    let header_rows = col_var_cnt.max(usize::from(row_var_cnt > 0));
    let total_rows = header_rows.saturating_add(nr);
    let total_cols = row_var_cnt.max(1).saturating_add(nc);
    let lead_cols = total_cols.saturating_sub(nc);

    let mut grid = vec![vec![String::new(); total_cols]; total_rows];

    // Populate column-variable header rows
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

    // Place row-variable names on the bottom header row
    if row_var_cnt > 0 {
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
    // Populate hierarchical row labels (blanking consecutive repeats on outer row.vars)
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

    // Populate numeric counts (`x` is column-major `nr x nc`)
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

    // Compute per-column widths and build aligned text + 2-D character matrix
    let mut col_widths = vec![1_usize; total_cols];
    for row in &grid {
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
    Ok((mat, rendered))
}

/// Evaluates `margin.table(x, margin = NULL)` / `marginSums(x, margin = NULL)`.
///
/// # Arguments
/// * `x` - Array or `"table"` [`RVal`].
/// * `margin_opt` - Optional 1-based margin index vector (`None` or `NULL` returns grand total).
///
/// # Returns
/// Scalar grand sum or collapsed marginal `"table"` / array [`RVal`].
///
/// # Errors
/// Returns runtime error if `x` has no `dim` attribute or `margin` contains invalid axes.
#[allow(clippy::too_many_lines)]
pub fn eval_margin_sums(x: &RVal, margin_opt: Option<&RVal>) -> RookResult<RVal> {
    let dims = x
        .attrs()
        .and_then(|a| a.dim.clone())
        .ok_or_else(|| rt_err("'x' is not an array"))?;
    let ndim = dims.len();
    let is_int = matches!(x.typeof_str(), "integer" | "logical");
    let is_tab = x
        .attrs()
        .and_then(|a| a.class.as_ref())
        .is_some_and(|c| c.iter().any(|s| s == "table"));

    let mut warns = Vec::new();
    let Some(m_val) = margin_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) else {
        if is_int {
            let ints = to_int_vec(x, &mut warns)?;
            let mut total_i64 = 0_i64;
            for ri in ints {
                let Some(vi) = ri.to_finite_i32() else {
                    return Ok(RVal::scalar_int(RInteger::NA));
                };
                total_i64 = total_i64.saturating_add(i64::from(vi));
            }
            if let Some(ri) = i32::try_from(total_i64)
                .ok()
                .and_then(RInteger::from_finite_i32)
            {
                return Ok(RVal::scalar_int(ri));
            }
            return Ok(RVal::scalar_dbl(RDouble::from_f64(
                rook_rt::seq::i64_to_f64_approx(total_i64),
            )));
        }
        let vals_dbl = to_dbl_vec(x, &mut warns)?;
        let mut total = 0.0_f64;
        for d in vals_dbl {
            if d.is_na_or_nan() {
                return Ok(RVal::scalar_dbl(d));
            }
            total += d.to_f64();
        }
        return Ok(RVal::scalar_dbl(RDouble::from_f64(total)));
    };

    let m_ints = to_int_vec(m_val, &mut warns)?;
    if m_ints.is_empty() {
        return eval_margin_sums(x, None);
    }
    let mut kept_axes = Vec::with_capacity(m_ints.len());
    for ri in m_ints {
        let ax1 = ri.to_finite_i32().ok_or_else(|| rt_err("NA in 'margin'"))?;
        let ax0 = usize::try_from(ax1.saturating_sub(1))
            .ok()
            .filter(|&u| u < ndim)
            .ok_or_else(|| rt_err("invalid 'margin'"))?;
        kept_axes.push(ax0);
    }

    let out_dims: Vec<usize> = kept_axes
        .iter()
        .map(|&a| dims.get(a).copied().unwrap_or(0))
        .collect();
    let out_total = out_dims
        .iter()
        .copied()
        .fold(1_usize, usize::saturating_mul);
    let mut out_strides = Vec::with_capacity(out_dims.len());
    let mut st = 1_usize;
    for &d in &out_dims {
        out_strides.push(st);
        st = st.saturating_mul(d.max(1));
    }

    let map_src_to_dst = |mut rem: usize| -> usize {
        let mut coords = vec![0_usize; ndim];
        for (ax, &ext) in dims.iter().enumerate() {
            let step = ext.max(1);
            let _ = coords
                .get_mut(ax)
                .map(|c_slot| *c_slot = rem.checked_rem(step).unwrap_or(0));
            rem = rem.checked_div(step).unwrap_or(0);
        }
        let mut dst_flat = 0_usize;
        for (pos, &ax) in kept_axes.iter().enumerate() {
            let c = coords.get(ax).copied().unwrap_or(0);
            dst_flat = dst_flat
                .saturating_add(c.saturating_mul(out_strides.get(pos).copied().unwrap_or(1)));
        }
        dst_flat
    };

    let storage = if is_int {
        let ints = to_int_vec(x, &mut warns)?;
        let mut sums_i64 = vec![0_i64; out_total];
        let mut has_na_cell = vec![false; out_total];
        for (src_flat, ri) in ints.into_iter().enumerate() {
            let dst_flat = map_src_to_dst(src_flat);
            if let Some(vi) = ri.to_finite_i32() {
                let _ = sums_i64
                    .get_mut(dst_flat)
                    .map(|s_slot| *s_slot = s_slot.saturating_add(i64::from(vi)));
            } else {
                let _ = has_na_cell.get_mut(dst_flat).map(|na_slot| *na_slot = true);
            }
        }
        let rints: Vec<RInteger> = sums_i64
            .into_iter()
            .zip(has_na_cell)
            .map(|(s, na)| {
                if na {
                    RInteger::NA
                } else {
                    i32::try_from(s)
                        .ok()
                        .and_then(RInteger::from_finite_i32)
                        .unwrap_or(RInteger::NA)
                }
            })
            .collect();
        AtomicStorage::Integer(rints)
    } else {
        let vals_dbl = to_dbl_vec(x, &mut warns)?;
        let mut sums = vec![0.0_f64; out_total];
        let mut has_na_cell = vec![false; out_total];
        for (src_flat, d) in vals_dbl.into_iter().enumerate() {
            let dst_flat = map_src_to_dst(src_flat);
            if d.is_na_or_nan() {
                let _ = has_na_cell.get_mut(dst_flat).map(|na_slot| *na_slot = true);
            } else {
                let _ = sums.get_mut(dst_flat).map(|s_slot| *s_slot += d.to_f64());
            }
        }
        let rdbls: Vec<RDouble> = sums
            .into_iter()
            .zip(has_na_cell)
            .map(|(s, na)| {
                if na {
                    RDouble::NA
                } else {
                    RDouble::from_f64(s)
                }
            })
            .collect();
        AtomicStorage::Double(rdbls)
    };

    let src_dn = x.attrs().and_then(|a| a.dimnames.as_ref());
    let out_dn: DimNamesList = kept_axes
        .iter()
        .map(|&ax| src_dn.and_then(|d| d.get(ax)).cloned().flatten())
        .collect();
    let clean_dn = out_dn.iter().any(Option::is_some).then_some(out_dn);
    let mut custom = BTreeMap::new();
    if let Some(src_dnn) = x
        .attrs()
        .and_then(|a| a.custom.get(".dnn"))
        .and_then(|v| to_chr_vec(v).ok())
    {
        let sub_dnn: Vec<Option<String>> = kept_axes
            .iter()
            .map(|&ax| src_dnn.get(ax).cloned().flatten())
            .collect();
        custom.insert(".dnn".to_owned(), RVal::chr_vec(sub_dnn));
    }

    Ok(RVal::Atomic(Rc::new(VecBox::new(
        storage,
        RAttrs {
            names: None,
            dim: Some(out_dims),
            dimnames: clean_dn,
            class: is_tab.then(|| vec!["table".to_owned()]),
            custom,
        },
    ))))
}

/// Evaluates `prop.table(x, margin = NULL)` / `proportions(x, margin = NULL)`.
///
/// # Arguments
/// * `x` - Numeric array, `"table"`, or 1-D vector [`RVal`].
/// * `margin_opt` - Optional 1-based margin index vector.
///
/// # Returns
/// Double-precision proportions [`RVal`] preserving `dim`, `dimnames`, `names`, and `"table"` class.
///
/// # Errors
/// Propagates invalid `margin` or non-numeric coercion errors.
pub fn eval_proportions(x: &RVal, margin_opt: Option<&RVal>) -> RookResult<RVal> {
    let mut warns = Vec::new();
    let x_dbls = to_dbl_vec(x, &mut warns)?;
    let orig_attrs = x.attrs().cloned().unwrap_or_default();

    let Some(m_val) = margin_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) else {
        let mut total = 0.0_f64;
        let mut any_na = false;
        for &d in &x_dbls {
            if d.is_na_or_nan() {
                any_na = true;
                break;
            }
            total += d.to_f64();
        }
        let out_dbls: Vec<RDouble> = if any_na {
            vec![RDouble::NA; x_dbls.len()]
        } else {
            x_dbls
                .into_iter()
                .map(|d| RDouble::from_f64(d.to_f64() / total))
                .collect()
        };
        return Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Double(out_dbls),
            orig_attrs,
        ))));
    };

    let dims = orig_attrs
        .dim
        .clone()
        .ok_or_else(|| rt_err("'x' is not an array"))?;
    let m_sums_rval = eval_margin_sums(x, Some(m_val))?;
    let m_sums = to_dbl_vec(&m_sums_rval, &mut warns).unwrap_or_default();
    let m_ints = to_int_vec(m_val, &mut warns).unwrap_or_default();
    let kept_axes: Vec<usize> = m_ints
        .into_iter()
        .filter_map(RInteger::to_finite_i32)
        .filter_map(|a| usize::try_from(a.saturating_sub(1)).ok())
        .collect();

    let mut m_strides = Vec::with_capacity(kept_axes.len());
    let mut st = 1_usize;
    for &ax in &kept_axes {
        m_strides.push(st);
        st = st.saturating_mul(dims.get(ax).copied().unwrap_or(1).max(1));
    }

    let mut out_dbls = Vec::with_capacity(x_dbls.len());
    for (src_flat, d) in x_dbls.into_iter().enumerate() {
        let mut coords = vec![0_usize; dims.len()];
        let mut rem = src_flat;
        for (ax, &ext) in dims.iter().enumerate() {
            let step = ext.max(1);
            let _ = coords
                .get_mut(ax)
                .map(|c_slot| *c_slot = rem.checked_rem(step).unwrap_or(0));
            rem = rem.checked_div(step).unwrap_or(0);
        }
        let mut m_flat = 0_usize;
        for (pos, &ax) in kept_axes.iter().enumerate() {
            let c = coords.get(ax).copied().unwrap_or(0);
            m_flat =
                m_flat.saturating_add(c.saturating_mul(m_strides.get(pos).copied().unwrap_or(1)));
        }
        let denom = m_sums.get(m_flat).copied().unwrap_or(RDouble::NA);
        if d.is_na_or_nan() || denom.is_na_real() {
            out_dbls.push(RDouble::NA);
        } else {
            out_dbls.push(RDouble::from_f64(d.to_f64() / denom.to_f64()));
        }
    }

    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(out_dbls),
        orig_attrs,
    ))))
}

/// Evaluates `addmargins(A, margin = seq_along(dim(A)), FUN = sum, quiet = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Margin-augmented array or `"table"` [`RVal`].
///
/// # Errors
/// Propagates non-array `A`, out-of-bounds `margin`, or callback evaluation errors.
#[allow(clippy::too_many_lines)]
pub fn eval_addmargins_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    let mut cur = Vm::arg_by_tag_or_pos(args, "A", 0)
        .cloned()
        .ok_or_else(|| rt_err("argument \"A\" is missing, with no default"))?;
    let init_dims = cur
        .attrs()
        .and_then(|a| a.dim.clone())
        .ok_or_else(|| rt_err("'A' must be an array or table"))?;
    let ndim = init_dims.len();

    let mut warns = Vec::new();
    let margins: Vec<usize> = if let Some(mv) = Vm::arg_by_tag_or_pos(args, "margin", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        let mut parsed = Vec::new();
        for ri in to_int_vec(mv, &mut warns)? {
            let ax1 = ri.to_finite_i32().ok_or_else(|| rt_err("NA in 'margin'"))?;
            let ax0 = usize::try_from(ax1.saturating_sub(1))
                .ok()
                .filter(|&u| u < ndim)
                .ok_or_else(|| rt_err("invalid 'margin'"))?;
            parsed.push(ax0);
        }
        parsed
    } else {
        (0..ndim).collect()
    };

    let default_sum_fn = RVal::Builtin("sum".to_owned());
    let fun_arg = Vm::arg_by_tag_or_pos(args, "FUN", 2)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let (funs_per_margin, labels_per_margin): (Vec<RVal>, Vec<String>) = match fun_arg {
        None => (
            vec![default_sum_fn; margins.len()],
            vec!["Sum".to_owned(); margins.len()],
        ),
        Some(RVal::List(lb)) => {
            let mut fs = Vec::with_capacity(margins.len());
            let mut ls = Vec::with_capacity(margins.len());
            for m_idx in 0..margins.len() {
                let el_pos = m_idx.checked_rem(lb.elems.len().max(1)).unwrap_or(0);
                let raw_f = lb.elems.get(el_pos).unwrap_or(&default_sum_fn).clone();
                let lbl = lb
                    .attrs
                    .names
                    .as_ref()
                    .and_then(|n| n.get(el_pos))
                    .and_then(Option::as_deref)
                    .filter(|s| !s.is_empty())
                    .map_or_else(|| infer_margin_fun_label(&raw_f), str::to_owned);
                fs.push(vm.resolve_and_prepare_higher_order_fun(raw_f, env_id)?);
                ls.push(lbl);
            }
            (fs, ls)
        }
        Some(single_f) => {
            let lbl = infer_margin_fun_label(single_f);
            let f = vm.resolve_and_prepare_higher_order_fun(single_f.clone(), env_id)?;
            (vec![f; margins.len()], vec![lbl; margins.len()])
        }
    };

    for (ax, (f, lbl)) in margins
        .into_iter()
        .zip(funs_per_margin.iter().zip(&labels_per_margin))
    {
        cur = extend_single_array_margin(vm, &cur, ax, f, lbl, env_id, &mut warns)?;
    }

    Ok(cur)
}

/// Infers the human-readable margin label (`"Sum"`, `"mean"`, etc.) for a margin function argument.
///
/// # Arguments
/// * `raw_f` - Function [`RVal`] before resolution.
///
/// # Returns
/// Margin label string.
#[must_use]
fn infer_margin_fun_label(raw_f: &RVal) -> String {
    let extracted = match raw_f {
        RVal::Builtin(b) => Some(b.clone()),
        RVal::Symbol(s) => Some(s.clone()),
        RVal::Atomic(_) => to_chr_vec(raw_f)
            .ok()
            .and_then(|v| v.first().cloned().flatten()),
        RVal::Null
        | RVal::MissingArg
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => None,
    };
    match extracted {
        Some(s) if s == "sum" => "Sum".to_owned(),
        Some(s) => s,
        None => "FUN".to_owned(),
    }
}

/// Appends one computed margin slice along 0-based axis `ax` of array `cur`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `cur` - Input array [`RVal`].
/// * `ax` - 0-based axis to extend by `1`.
/// * `fun` - Prepared margin function [`RVal`].
/// * `margin_label` - Label appended to `dimnames[ax]`.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Coercion warning accumulator.
///
/// # Returns
/// Extended array [`RVal`].
///
/// # Errors
/// Propagates callback evaluation or coercion errors.
#[allow(clippy::too_many_lines)]
fn extend_single_array_margin(
    vm: &mut Vm,
    cur: &RVal,
    ax: usize,
    fun: &RVal,
    margin_label: &str,
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let na_scalar = RVal::scalar_lgl(RLogical::Na);
    let orig_attrs = cur.attrs().cloned().unwrap_or_default();
    let dims = orig_attrs.dim.clone().unwrap_or_default();
    let ndim = dims.len();
    let old_ext = dims.get(ax).copied().unwrap_or(0);
    let mut new_dims = dims.clone();
    let _ = new_dims
        .get_mut(ax)
        .map(|d_slot| *d_slot = old_ext.saturating_add(1));

    let mut old_strides = Vec::with_capacity(ndim);
    let mut st = 1_usize;
    for &d in &dims {
        old_strides.push(st);
        st = st.saturating_mul(d.max(1));
    }
    let src_elems = to_list_elems(cur)?;

    let new_total = new_dims
        .iter()
        .copied()
        .fold(1_usize, usize::saturating_mul);
    let mut dst_pairs: Vec<(Option<String>, RVal)> = Vec::with_capacity(new_total);

    for dst_flat in 0..new_total {
        let mut coords = vec![0_usize; ndim];
        let mut rem = dst_flat;
        for (d_idx, &ext) in new_dims.iter().enumerate() {
            let step = ext.max(1);
            let _ = coords
                .get_mut(d_idx)
                .map(|c_slot| *c_slot = rem.checked_rem(step).unwrap_or(0));
            rem = rem.checked_div(step).unwrap_or(0);
        }

        if coords.get(ax).copied().unwrap_or(0) < old_ext {
            let mut src_flat = 0_usize;
            for (d_idx, &c) in coords.iter().enumerate() {
                src_flat = src_flat
                    .saturating_add(c.saturating_mul(old_strides.get(d_idx).copied().unwrap_or(1)));
            }
            let val = src_elems.get(src_flat).unwrap_or(&na_scalar).clone();
            dst_pairs.push((None, val));
        } else {
            // Margin cell: gather the 1-D slice along `ax` for `0..old_ext`
            let mut fiber_pairs = Vec::with_capacity(old_ext);
            let mut base_flat = 0_usize;
            for (d_idx, &c) in coords.iter().enumerate() {
                if d_idx != ax {
                    base_flat = base_flat.saturating_add(
                        c.saturating_mul(old_strides.get(d_idx).copied().unwrap_or(1)),
                    );
                }
            }
            let ax_stride = old_strides.get(ax).copied().unwrap_or(1);
            for k in 0..old_ext {
                let f_idx = base_flat.saturating_add(k.saturating_mul(ax_stride));
                let el = src_elems.get(f_idx).unwrap_or(&na_scalar).clone();
                fiber_pairs.push((None, el));
            }
            let fiber_vec = if fiber_pairs.is_empty() {
                RVal::dbl_vec(Vec::new())
            } else {
                combine_c(&fiber_pairs, warns)?
            };
            let m_val = vm.invoke_higher_order_positional(fun, vec![fiber_vec], env_id)?;
            dst_pairs.push((None, m_val));
        }
    }

    let mut out = if dst_pairs.is_empty() {
        RVal::dbl_vec(Vec::new())
    } else {
        combine_c(&dst_pairs, warns)?
    };
    let mut new_dn = orig_attrs.dimnames.unwrap_or_else(|| vec![None; ndim]);
    let mut ax_labels = new_dn
        .get(ax)
        .cloned()
        .flatten()
        .unwrap_or_else(|| vec![Some(String::new()); old_ext]);
    ax_labels.push(Some(margin_label.to_owned()));
    let _ = new_dn.get_mut(ax).map(|dn_slot| *dn_slot = Some(ax_labels));

    let mut dummy = 0_u64;
    let _ = out.attrs_mut(&mut dummy).map(|at| {
        at.names = None;
        at.dim = Some(new_dims);
        at.dimnames = Some(new_dn);
        at.class = orig_attrs.class;
        at.custom = orig_attrs.custom;
    });
    Ok(out)
}

// ============================================================================
// Section 5: Hash-Accelerated Relational `merge` (`O(N + M)` average time)
// ============================================================================

/// Join-column specifier resolved on a `data.frame` (`RowNames` for `0` / `"row.names"`, or `Col(idx)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MergeKeySpec {
    /// Join against `row.names(df)` (`by = 0` or `by = "row.names"`).
    RowNames,
    /// Join against 0-based column index `idx`.
    Col(
        /// 0-based column position.
        usize,
    ),
}

/// Evaluates `merge`, `merge.default`, or `merge.data.frame`.
///
/// Supports inner, left (`all.x = TRUE`), right (`all.y = TRUE`), full outer (`all = TRUE`),
/// and Cartesian (`by = character(0)`) joins in `O(N + M)` average time via [`ByteKeyGroupTable`].
///
/// Also supports `by` / `by.x` / `by.y` (column names, 1-based indices, and `0` / `"row.names"`),
/// `sort`, `suffixes`, `no.dups`, and `incomparables`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"merge"`, `"merge.default"`, or `"merge.data.frame"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Joined `data.frame` [`EvalOutput`].
///
/// # Errors
/// Propagates invalid `by` specifications, length-mismatched `suffixes`, or coercion errors.
#[allow(clippy::too_many_lines)]
pub fn eval_merge_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult {
    let x_raw = Vm::arg_by_tag_or_pos(&args, "x", 0)
        .cloned()
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    if name == "merge"
        && x_raw.is_object()
        && let Some((mname, mfn, rem)) = vm.find_s3_op_or_group("merge", None, &x_raw, env_id)
    {
        let ctx = S3ActiveContext {
            generic: "merge".to_owned(),
            method_name: mname,
            remaining_classes: rem,
            forwarded_args: args,
            search_env: env_id,
        };
        return vm.invoke_s3_method_with_ctx(mfn, ctx);
    }
    let y_raw = Vm::arg_by_tag_or_pos(&args, "y", 1)
        .cloned()
        .ok_or_else(|| rt_err("argument \"y\" is missing, with no default"))?;

    let df_x = if is_data_frame(&x_raw) {
        x_raw
    } else {
        coerce_as_data_frame(vm, &[(None, x_raw)])?
    };
    let df_y = if is_data_frame(&y_raw) {
        y_raw
    } else {
        coerce_as_data_frame(vm, &[(None, y_raw)])?
    };
    let empty_lb = ListBox {
        elems: Vec::new(),
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs::default(),
    };
    let lb_x = df_listbox_or(&df_x, &empty_lb);
    let lb_y = df_listbox_or(&df_y, &empty_lb);

    let names_x = extract_df_col_names(lb_x);
    let names_y = extract_df_col_names(lb_y);
    let nx = RowNamesStorage::from_list_box(lb_x).row_count().get();
    let ny = RowNamesStorage::from_list_box(lb_y).row_count().get();

    let by_arg = Vm::arg_by_tag_or_pos(&args, "by", 2);
    let left_by_arg = Vm::arg_by_tag_or_pos(&args, "by.x", 3).or(by_arg);
    let right_by_arg = Vm::arg_by_tag_or_pos(&args, "by.y", 4).or(by_arg);

    let default_intersect: Vec<String> = names_x
        .iter()
        .filter(|nx_nm| names_y.contains(nx_nm))
        .cloned()
        .collect();
    let specs_x = resolve_merge_by_specs(left_by_arg, &names_x, &default_intersect)?;
    let specs_y = resolve_merge_by_specs(right_by_arg, &names_y, &default_intersect)?;
    if specs_x.len() != specs_y.len() {
        return Err(rt_err("'by.x' and 'by.y' specify different numbers of columns").into());
    }

    let all_both = Vm::arg_by_tag_or_pos(&args, "all", 5)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let all_x = Vm::arg_by_tag_or_pos(&args, "all.x", 6)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(all_both);
    let all_y = Vm::arg_by_tag_or_pos(&args, "all.y", 7)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(all_both);
    let sort_res = Vm::arg_by_tag_or_pos(&args, "sort", 8)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);
    let suffixes: Vec<String> = if let Some(sv) = Vm::arg_by_tag_or_pos(&args, "suffixes", 9) {
        let parsed: Vec<String> = to_chr_vec(sv)?
            .into_iter()
            .map(Option::unwrap_or_default)
            .collect();
        if parsed.len() != 2 {
            return Err(rt_err("'suffixes' must have length 2").into());
        }
        parsed
    } else {
        vec![".x".to_owned(), ".y".to_owned()]
    };
    let no_dups = Vm::arg_by_tag_or_pos(&args, "no.dups", 10)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);
    let incomp_opt = Vm::arg_by_tag_or_pos(&args, "incomparables", 11)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));

    // Cartesian cross join when `by` specifies 0 columns!
    if specs_x.is_empty() {
        let mut pairs: Vec<(Option<usize>, Option<usize>)> =
            Vec::with_capacity(nx.saturating_mul(ny));
        for ry in 0..ny {
            for rx in 0..nx {
                pairs.push((Some(rx), Some(ry)));
            }
        }
        let joined = materialize_merged_dataframe(
            lb_x,
            lb_y,
            &names_x,
            &names_y,
            &[],
            &[],
            &pairs,
            &suffixes,
            no_dups,
        )?;
        return Ok(EvalOutput::vis(joined));
    }

    // Extract join key column vectors from `x` and `y`
    let left_rn_col = RowNamesStorage::from_list_box(lb_x).to_character_rval();
    let right_rn_col = RowNamesStorage::from_list_box(lb_y).to_character_rval();
    let key_cols_x: Vec<&RVal> = specs_x
        .iter()
        .map(|s| match s {
            MergeKeySpec::RowNames => &left_rn_col,
            MergeKeySpec::Col(idx) => lb_x.elems.get(*idx).unwrap_or(&RVal::Null),
        })
        .collect();
    let key_cols_y: Vec<&RVal> = specs_y
        .iter()
        .map(|s| match s {
            MergeKeySpec::RowNames => &right_rn_col,
            MergeKeySpec::Col(idx) => lb_y.elems.get(*idx).unwrap_or(&RVal::Null),
        })
        .collect();

    let (x_keys, x_incomp, y_keys, y_incomp) =
        encode_comparable_join_keys(&key_cols_x, nx, &key_cols_y, ny, incomp_opt)?;

    // Index matchable `y` rows in a single `O(M)` pass via `ByteKeyGroupTable`
    let mut y_matchable_keys = Vec::with_capacity(ny);
    let mut y_matchable_orig = Vec::with_capacity(ny);
    for (ry, (k_bytes, &is_inc)) in y_keys.iter().zip(&y_incomp).enumerate() {
        if !is_inc {
            y_matchable_keys.push(k_bytes.clone());
            y_matchable_orig.push(ry);
        }
    }
    let y_table = ByteKeyGroupTable::partition(&y_matchable_keys);
    let mut y_group_matched = vec![false; y_table.group_count()];

    let mut row_pairs: Vec<(Option<usize>, Option<usize>)> = Vec::with_capacity(nx.max(ny));
    for (rx, (xk, &is_inc)) in x_keys.iter().zip(&x_incomp).enumerate() {
        if is_inc {
            if all_x {
                row_pairs.push((Some(rx), None));
            }
            continue;
        }
        if let Some(gid) = y_table.lookup_group(xk) {
            let _ = y_group_matched.get_mut(gid).map(|m_slot| *m_slot = true);
            for &vi in y_table.buckets.get(gid).map_or(&[][..], Vec::as_slice) {
                let ry = y_matchable_orig.get(vi).copied().unwrap_or(0);
                row_pairs.push((Some(rx), Some(ry)));
            }
        } else if all_x {
            row_pairs.push((Some(rx), None));
        }
    }

    if all_y {
        let mut matchable_cursor = 0_usize;
        for (ry, &is_inc) in y_incomp.iter().enumerate() {
            if is_inc {
                row_pairs.push((None, Some(ry)));
            } else {
                let gid = y_table
                    .group_of_row
                    .get(matchable_cursor)
                    .copied()
                    .unwrap_or(0);
                matchable_cursor = matchable_cursor.saturating_add(1);
                if !y_group_matched.get(gid).copied().unwrap_or(false) {
                    row_pairs.push((None, Some(ry)));
                }
            }
        }
    }

    let mut joined = materialize_merged_dataframe(
        lb_x, lb_y, &names_x, &names_y, &specs_x, &specs_y, &row_pairs, &suffixes, no_dups,
    )?;

    if sort_res && row_pairs.len() > 1 {
        let j_elems = as_data_frame_list(&joined).map_or(&[][..], |lb| lb.elems.as_slice());
        let order_args: Vec<(Option<String>, RVal)> = (0..specs_x.len())
            .filter_map(|k| j_elems.get(k).cloned().map(|c| (None, c)))
            .collect();
        let mut warns = Vec::new();
        let ord = vm
            .eval_order_builtin(&order_args, &mut warns)
            .unwrap_or(RVal::Null);
        let n_sorted = RowCount::new(row_pairs.len());
        joined = subset_single_data_frame(
            vm,
            &[
                (None, joined),
                (None, ord),
                (None, RVal::MissingArg),
                (Some("drop".to_owned()), RVal::scalar_bool(false)),
            ],
        )
        .unwrap_or(RVal::Null);
        let mut dummy = 0_u64;
        let _ = joined.attrs_mut(&mut dummy).map(|at| {
            at.custom.insert(
                "row.names".to_owned(),
                RowNamesStorage::CompactAuto(n_sorted).to_attr_rval(),
            );
        });
    }

    Ok(EvalOutput::vis(joined))
}

/// Resolves `by` / `by.x` / `by.y` argument into validated [`MergeKeySpec`] entries.
///
/// # Arguments
/// * `arg_opt` - Optional `by` [`RVal`].
/// * `col_names` - Column names of the target `data.frame`.
/// * `default_names` - Default intersecting column names when `arg_opt` is `None`.
///
/// # Returns
/// `Vec<MergeKeySpec>`.
///
/// # Errors
/// Returns runtime error if a column name or index does not exist in `col_names`.
fn resolve_merge_by_specs(
    arg_opt: Option<&RVal>,
    col_names: &[String],
    default_names: &[String],
) -> RookResult<Vec<MergeKeySpec>> {
    let Some(arg) = arg_opt else {
        return Ok(default_names
            .iter()
            .filter_map(|nm| {
                col_names
                    .iter()
                    .position(|c| c == nm)
                    .map(MergeKeySpec::Col)
            })
            .collect());
    };
    if arg.r_len_u64() == 0 {
        return Ok(Vec::new());
    }
    if arg.typeof_str() == "character" {
        let mut out = Vec::new();
        for opt_s in to_chr_vec(arg).unwrap_or_default() {
            let s = opt_s.unwrap_or_default();
            if s == "row.names" {
                out.push(MergeKeySpec::RowNames);
            } else {
                let idx = col_names.iter().position(|c| *c == s).ok_or_else(|| {
                    rt_err(format!("'by' must specify a uniquely valid column: '{s}'"))
                })?;
                out.push(MergeKeySpec::Col(idx));
            }
        }
        return Ok(out);
    }
    let mut warns = Vec::new();
    let ints = to_int_vec(arg, &mut warns)?;
    let mut out = Vec::with_capacity(ints.len());
    for ri in ints {
        let i = ri
            .to_finite_i32()
            .ok_or_else(|| rt_err("'by' cannot contain NA"))?;
        if i == 0 {
            out.push(MergeKeySpec::RowNames);
        } else {
            let idx0 = usize::try_from(i.saturating_sub(1))
                .ok()
                .filter(|&u| u < col_names.len())
                .ok_or_else(|| rt_err("'by' column index out of bounds"))?;
            out.push(MergeKeySpec::Col(idx0));
        }
    }
    Ok(out)
}

/// Encodes per-row canonical byte keys across common-type-promoted join columns of `x` and `y`,
/// marking rows matching `incomparables`.
///
/// # Arguments
/// * `cols_x` - Join columns of `x`.
/// * `nx` - Row count of `x`.
/// * `cols_y` - Join columns of `y`.
/// * `ny` - Row count of `y`.
/// * `incomp_opt` - Optional `incomparables` vector [`RVal`].
///
/// # Returns
/// `(x_keys, x_incomparable_flags, y_keys, y_incomparable_flags)`.
///
/// # Errors
/// Propagates coercion errors.
#[allow(clippy::too_many_lines, clippy::type_complexity)]
fn encode_comparable_join_keys(
    cols_x: &[&RVal],
    nx: usize,
    cols_y: &[&RVal],
    ny: usize,
    incomp_opt: Option<&RVal>,
) -> RookResult<(Vec<Vec<u8>>, Vec<bool>, Vec<Vec<u8>>, Vec<bool>)> {
    let mut x_keys = vec![Vec::new(); nx];
    let mut y_keys = vec![Vec::new(); ny];
    let mut x_incomp = vec![false; nx];
    let mut y_incomp = vec![false; ny];

    let (inc_has_na, inc_strs): (bool, BTreeSet<String>) = if let Some(iv) = incomp_opt {
        let chrs = to_chr_vec(iv)?;
        let mut has_na = false;
        let mut set = BTreeSet::new();
        for o in chrs {
            if let Some(s) = o {
                set.insert(s);
            } else {
                has_na = true;
            }
        }
        (has_na, set)
    } else {
        (false, BTreeSet::new())
    };
    let check_inc = incomp_opt.is_some();

    let mut warns = Vec::new();
    for (&cx, &cy) in cols_x.iter().zip(cols_y.iter()) {
        let use_chr = cx.typeof_str() == "character"
            || cy.typeof_str() == "character"
            || is_factor_rval(cx)
            || is_factor_rval(cy);
        let use_int = !use_chr
            && matches!(cx.typeof_str(), "integer" | "logical")
            && matches!(cy.typeof_str(), "integer" | "logical");

        if use_chr {
            let vx = factor_or_vec_to_strings(cx)?;
            let vy = factor_or_vec_to_strings(cy)?;
            append_chr_join_keys(
                &vx,
                &mut x_keys,
                &mut x_incomp,
                check_inc,
                inc_has_na,
                &inc_strs,
            );
            append_chr_join_keys(
                &vy,
                &mut y_keys,
                &mut y_incomp,
                check_inc,
                inc_has_na,
                &inc_strs,
            );
        } else if use_int {
            let vx = to_int_vec(cx, &mut warns)?;
            let vy = to_int_vec(cy, &mut warns)?;
            append_int_join_keys(
                &vx,
                &mut x_keys,
                &mut x_incomp,
                check_inc,
                inc_has_na,
                &inc_strs,
            );
            append_int_join_keys(
                &vy,
                &mut y_keys,
                &mut y_incomp,
                check_inc,
                inc_has_na,
                &inc_strs,
            );
        } else {
            let vx = to_dbl_vec(cx, &mut warns)?;
            let vy = to_dbl_vec(cy, &mut warns)?;
            append_dbl_join_keys(
                &vx,
                &mut x_keys,
                &mut x_incomp,
                check_inc,
                inc_has_na,
                &inc_strs,
            );
            append_dbl_join_keys(
                &vy,
                &mut y_keys,
                &mut y_incomp,
                check_inc,
                inc_has_na,
                &inc_strs,
            );
        }
    }

    Ok((x_keys, x_incomp, y_keys, y_incomp))
}

/// Converts a factor (via its level labels) or atomic vector into `Vec<Option<String>>`.
///
/// # Arguments
/// * `col` - Column [`RVal`].
///
/// # Returns
/// Character representation per row.
///
/// # Errors
/// Propagates character coercion errors.
fn factor_or_vec_to_strings(col: &RVal) -> RookResult<Vec<Option<String>>> {
    if let Some(fp) = extract_factor_parts(col) {
        return Ok(fp
            .codes
            .iter()
            .map(|&c| {
                level_index_of_code(c, fp.levels.len()).and_then(|u| fp.levels.get(u).cloned())
            })
            .collect());
    }
    to_chr_vec(col)
}

/// Appends canonical string key bytes and updates `incomp` flags for one character/factor join column.
///
/// # Arguments
/// * `vals` - Per-row optional strings.
/// * `keys` - Mutable per-row byte buffers.
/// * `incomp` - Mutable per-row incomparable flags.
/// * `check_inc` - Whether `incomparables` checking is active.
/// * `inc_has_na` - Whether `NA` is incomparable.
/// * `inc_strs` - Non-`NA` incomparable string set.
fn append_chr_join_keys(
    vals: &[Option<String>],
    keys: &mut [Vec<u8>],
    incomp: &mut [bool],
    check_inc: bool,
    inc_has_na: bool,
    inc_strs: &BTreeSet<String>,
) {
    for (r, buf) in keys.iter_mut().enumerate() {
        if let Some(s) = vals.get(r).and_then(Option::as_ref) {
            buf.push(1);
            let len_u32 = u32::try_from(s.len()).unwrap_or(u32::MAX);
            buf.extend_from_slice(&len_u32.to_le_bytes());
            buf.extend_from_slice(s.as_bytes());
            if check_inc && inc_strs.contains(s) {
                let _ = incomp.get_mut(r).map(|flag| *flag = true);
            }
        } else {
            buf.push(0);
            if check_inc && inc_has_na {
                let _ = incomp.get_mut(r).map(|flag| *flag = true);
            }
        }
    }
}

/// Appends canonical 32-bit integer key bytes and updates `incomp` flags for one integer/logical join column.
///
/// # Arguments
/// * `vals` - Per-row [`RInteger`] slice.
/// * `keys` - Mutable per-row byte buffers.
/// * `incomp` - Mutable per-row incomparable flags.
/// * `check_inc` - Whether `incomparables` checking is active.
/// * `inc_has_na` - Whether `NA` is incomparable.
/// * `inc_strs` - Non-`NA` incomparable string set.
fn append_int_join_keys(
    vals: &[RInteger],
    keys: &mut [Vec<u8>],
    incomp: &mut [bool],
    check_inc: bool,
    inc_has_na: bool,
    inc_strs: &BTreeSet<String>,
) {
    for (r, buf) in keys.iter_mut().enumerate() {
        let ri = vals.get(r).copied().unwrap_or(RInteger::NA);
        buf.push(2);
        buf.extend_from_slice(&ri.raw_abi().to_le_bytes());
        if check_inc {
            let matched = ri
                .to_finite_i32()
                .map_or(inc_has_na, |i| inc_strs.contains(&i.to_string()));
            if matched {
                let _ = incomp.get_mut(r).map(|flag| *flag = true);
            }
        }
    }
}

/// Appends canonical IEEE-754 double key bytes (`+0.0`/`-0.0` unified) and updates `incomp` flags.
///
/// # Arguments
/// * `vals` - Per-row [`RDouble`] slice.
/// * `keys` - Mutable per-row byte buffers.
/// * `incomp` - Mutable per-row incomparable flags.
/// * `check_inc` - Whether `incomparables` checking is active.
/// * `inc_has_na` - Whether `NA` is incomparable.
/// * `inc_strs` - Non-`NA` incomparable string set.
fn append_dbl_join_keys(
    vals: &[RDouble],
    keys: &mut [Vec<u8>],
    incomp: &mut [bool],
    check_inc: bool,
    inc_has_na: bool,
    inc_strs: &BTreeSet<String>,
) {
    for (r, buf) in keys.iter_mut().enumerate() {
        let d = vals.get(r).copied().unwrap_or(RDouble::NA);
        let bits = if !d.is_na_or_nan() && d.to_f64().abs() <= 0.0 {
            0_u64
        } else {
            d.to_bits()
        };
        buf.push(3);
        buf.extend_from_slice(&bits.to_le_bytes());
        if check_inc {
            let matched = if d.is_na_or_nan() {
                inc_has_na
            } else {
                let s = format_rval_for_print(&RVal::scalar_dbl(d));
                let trimmed = s.strip_prefix("[1] ").unwrap_or(&s);
                inc_strs.contains(trimmed) || inc_strs.contains(&d.to_f64().to_string())
            };
            if matched {
                let _ = incomp.get_mut(r).map(|flag| *flag = true);
            }
        }
    }
}

/// Assembles the output `data.frame` from matched `(Option<rx>, Option<ry>)` row pairs, applying
/// R's `suffixes` and `no.dups` disambiguation rules.
///
/// # Arguments
/// * `lb_x` - Left `data.frame` [`ListBox`].
/// * `lb_y` - Right `data.frame` [`ListBox`].
/// * `names_x` - Column names of `x`.
/// * `names_y` - Column names of `y`.
/// * `specs_x` - Left join column specs.
/// * `specs_y` - Right join column specs.
/// * `pairs` - Joined `(Option<rx>, Option<ry>)` 0-based row index pairs.
/// * `suffixes` - `[suffix_x, suffix_y]` strings.
/// * `no_dups` - Whether `y` non-join columns colliding with join key names also receive `suffix_y`.
///
/// # Returns
/// Materialized `data.frame` [`RVal`].
///
/// # Errors
/// Propagates subsetting or column-coercion errors.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn materialize_merged_dataframe(
    lb_x: &ListBox,
    lb_y: &ListBox,
    names_x: &[String],
    names_y: &[String],
    specs_x: &[MergeKeySpec],
    specs_y: &[MergeKeySpec],
    pairs: &[(Option<usize>, Option<usize>)],
    suffixes: &[String],
    no_dups: bool,
) -> RookResult<RVal> {
    let sx = suffixes.first().map_or(".x", String::as_str);
    let sy = suffixes.get(1).map_or(".y", String::as_str);
    let left_rn_col = RowNamesStorage::from_list_box(lb_x).to_character_rval();
    let right_rn_col = RowNamesStorage::from_list_box(lb_y).to_character_rval();

    let mut out_cols = Vec::new();
    let mut out_names = Vec::new();
    let mut warns = Vec::new();

    // 1. Join key columns
    for (sx_spec, sy_spec) in specs_x.iter().zip(specs_y.iter()) {
        let key_nm = match sx_spec {
            MergeKeySpec::RowNames => "Row.names".to_owned(),
            MergeKeySpec::Col(idx) => names_x.get(*idx).cloned().unwrap_or_default(),
        };
        let cx = match sx_spec {
            MergeKeySpec::RowNames => &left_rn_col,
            MergeKeySpec::Col(idx) => lb_x.elems.get(*idx).unwrap_or(&RVal::Null),
        };
        let cy = match sy_spec {
            MergeKeySpec::RowNames => &right_rn_col,
            MergeKeySpec::Col(idx) => lb_y.elems.get(*idx).unwrap_or(&RVal::Null),
        };
        out_names.push(key_nm);
        out_cols.push(gather_coalesced_join_column(cx, cy, pairs, &mut warns));
    }

    let non_join_x: Vec<usize> = (0..lb_x.elems.len())
        .filter(|&j| !specs_x.contains(&MergeKeySpec::Col(j)))
        .collect();
    let non_join_y: Vec<usize> = (0..lb_y.elems.len())
        .filter(|&j| !specs_y.contains(&MergeKeySpec::Col(j)))
        .collect();
    let non_join_y_names: Vec<&str> = non_join_y
        .iter()
        .filter_map(|&j| names_y.get(j).map(String::as_str))
        .collect();

    let x_gather_idxs: Vec<RInteger> = pairs
        .iter()
        .map(|(rx_opt, _)| {
            rx_opt
                .and_then(|rx| i32::try_from(rx.saturating_add(1)).ok())
                .and_then(RInteger::from_finite_i32)
                .unwrap_or(RInteger::NA)
        })
        .collect();
    let x_idx_val = RVal::int_vec(x_gather_idxs);

    // 2. Non-join columns from `x`
    for j in non_join_x {
        let base_nm = names_x.get(j).cloned().unwrap_or_default();
        let final_nm = if non_join_y_names.contains(&base_nm.as_str())
            || (no_dups && out_names.contains(&base_nm))
        {
            format!("{base_nm}{sx}")
        } else {
            base_nm
        };
        out_names.push(final_nm);
        let col = lb_x.elems.get(j).unwrap_or(&RVal::Null);
        out_cols.push(eval_subset_single(
            col,
            core::slice::from_ref(&x_idx_val),
            true,
            &mut warns,
        )?);
    }

    let y_gather_idxs: Vec<RInteger> = pairs
        .iter()
        .map(|(_, ry_opt)| {
            ry_opt
                .and_then(|ry| i32::try_from(ry.saturating_add(1)).ok())
                .and_then(RInteger::from_finite_i32)
                .unwrap_or(RInteger::NA)
        })
        .collect();
    let y_idx_val = RVal::int_vec(y_gather_idxs);

    // 3. Non-join columns from `y`
    let non_join_x_base_names: Vec<&str> = (0..lb_x.elems.len())
        .filter(|&j| !specs_x.contains(&MergeKeySpec::Col(j)))
        .filter_map(|j| names_x.get(j).map(String::as_str))
        .collect();
    for j in non_join_y {
        let base_nm = names_y.get(j).cloned().unwrap_or_default();
        let final_nm = if non_join_x_base_names.contains(&base_nm.as_str())
            || (no_dups && out_names.contains(&base_nm))
        {
            format!("{base_nm}{sy}")
        } else {
            base_nm
        };
        out_names.push(final_nm);
        let col = lb_y.elems.get(j).unwrap_or(&RVal::Null);
        out_cols.push(eval_subset_single(
            col,
            core::slice::from_ref(&y_idx_val),
            true,
            &mut warns,
        )?);
    }

    Ok(build_data_frame_rval(
        out_cols,
        out_names,
        &RowNamesStorage::CompactAuto(RowCount::new(pairs.len())),
        None,
    ))
}

/// Gathers join key values preferring `cx[rx]` when `rx` is present and falling back to `cy[ry]`
/// for right-outer unmatched rows, preserving common column types (including factors!).
///
/// # Arguments
/// * `cx` - Validated left join key column [`RVal`].
/// * `cy` - Validated right join key column [`RVal`].
/// * `pairs` - Joined `(Option<rx>, Option<ry>)` row index pairs.
/// * `warns` - Coercion warning accumulator.
///
/// # Returns
/// Gathered key column [`RVal`] of length `pairs.len()`.
fn gather_coalesced_join_column(
    cx: &RVal,
    cy: &RVal,
    pairs: &[(Option<usize>, Option<usize>)],
    warns: &mut Vec<&'static str>,
) -> RVal {
    if pairs.iter().all(|(rx, _)| rx.is_some())
        && cx.typeof_str() == cy.typeof_str()
        && !is_factor_rval(cy)
    {
        let idxs: Vec<RInteger> = pairs
            .iter()
            .map(|(rx_opt, _)| {
                rx_opt
                    .and_then(|rx| i32::try_from(rx.saturating_add(1)).ok())
                    .and_then(RInteger::from_finite_i32)
                    .unwrap_or(RInteger::NA)
            })
            .collect();
        return eval_subset_single(cx, &[RVal::int_vec(idxs)], true, warns).unwrap_or(RVal::Null);
    }
    let fallback_fp = FactorParts {
        codes: Vec::new(),
        levels: Vec::new(),
        is_ordered: false,
    };
    if is_factor_rval(cx) || is_factor_rval(cy) {
        let fb_x = fallback_fp.clone();
        let fpx = coerce_to_factor_parts(cx).unwrap_or(fb_x);
        let fpy = coerce_to_factor_parts(cy).unwrap_or(fallback_fp);
        let mut merged_levels = fpx.levels.clone();
        for lv in &fpy.levels {
            if !merged_levels.contains(lv) {
                merged_levels.push(lv.clone());
            }
        }
        let sx = factor_or_vec_to_strings(cx).unwrap_or_default();
        let sy = factor_or_vec_to_strings(cy).unwrap_or_default();
        let codes: Vec<RInteger> = pairs
            .iter()
            .map(|&(rx_opt, ry_opt)| {
                let s_opt = rx_opt.map_or_else(
                    || ry_opt.and_then(|ry| sy.get(ry).cloned().flatten()),
                    |rx| sx.get(rx).cloned().flatten(),
                );
                s_opt
                    .and_then(|s| merged_levels.iter().position(|lv| *lv == s))
                    .and_then(|p| i32::try_from(p.saturating_add(1)).ok())
                    .and_then(RInteger::from_finite_i32)
                    .unwrap_or(RInteger::NA)
            })
            .collect();
        return build_factor_rval(FactorParts {
            codes,
            levels: merged_levels,
            is_ordered: fpx.is_ordered && fpy.is_ordered && fpx.levels == fpy.levels,
        });
    }

    let na_scalar = RVal::scalar_lgl(RLogical::Na);
    let ex = to_list_elems(cx).unwrap_or_default();
    let ey = to_list_elems(cy).unwrap_or_default();
    if pairs.is_empty() {
        let sx0 =
            eval_subset_single(cx, &[RVal::int_vec(Vec::new())], true, warns).unwrap_or(RVal::Null);
        let sy0 =
            eval_subset_single(cy, &[RVal::int_vec(Vec::new())], true, warns).unwrap_or(RVal::Null);
        return combine_c(&[(None, sx0), (None, sy0)], warns).unwrap_or(RVal::Null);
    }
    let assembled: Vec<(Option<String>, RVal)> = pairs
        .iter()
        .map(|&(rx_opt, ry_opt)| {
            let v = rx_opt.map_or_else(
                || {
                    ry_opt
                        .and_then(|ry| ey.get(ry))
                        .unwrap_or(&na_scalar)
                        .clone()
                },
                |rx| ex.get(rx).unwrap_or(&na_scalar).clone(),
            );
            (None, v)
        })
        .collect();
    combine_c(&assembled, warns).unwrap_or(RVal::Null)
}

// ============================================================================
// Section 6: `findInterval` and `cut` / `cut.default`
// ============================================================================

/// Evaluates `findInterval(x, vec, rightmost.closed = FALSE, all.inside = FALSE, left.open = FALSE, checkSorted = TRUE, checkNA = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// 1-based interval index vector [`RVal`] (`0` for values below `vec[1]`).
///
/// # Errors
/// Returns runtime error if `vec` contains `NA` or is not sorted non-decreasingly.
pub fn eval_find_interval_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    let x_val = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let vec_val = Vm::arg_by_tag_or_pos(args, "vec", 1)
        .ok_or_else(|| rt_err("argument \"vec\" is missing, with no default"))?;
    let rightmost_closed = Vm::arg_by_tag_or_pos(args, "rightmost.closed", 2)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let all_inside = Vm::arg_by_tag_or_pos(args, "all.inside", 3)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let left_open = Vm::arg_by_tag_or_pos(args, "left.open", 4)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);

    let mut warns = Vec::new();
    let x_dbl = to_dbl_vec(x_val, &mut warns)?;
    let bp_dbl = to_dbl_vec(vec_val, &mut warns)?;
    vm.flush_warnings(warns, env_id)?;

    if !validate_non_decreasing_no_na(&bp_dbl) {
        return Err(rt_err("'vec' must be sorted non-decreasingly and not contain NAs").into());
    }
    let indices = find_interval_f64(
        &x_dbl,
        &bp_dbl,
        IntervalSearchFlags {
            rightmost_closed,
            all_inside,
            left_open,
        },
    );
    Ok(RVal::int_vec(indices))
}

/// Evaluates `cut` or `cut.default(x, breaks, labels = NULL, include.lowest = FALSE, right = TRUE, dig.lab = 3L, ordered_result = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"cut"` or `"cut.default"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Discretized factor (or integer code vector when `labels = FALSE`) [`EvalOutput`].
///
/// # Errors
/// Propagates non-numeric `x`, invalid/duplicate `breaks`, or mismatched `labels` length errors.
#[allow(clippy::too_many_lines)]
pub fn eval_cut_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(&args, "x", 0)
        .cloned()
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    if name == "cut"
        && x.is_object()
        && let Some((mname, mfn, rem)) = vm.find_s3_op_or_group("cut", None, &x, env_id)
    {
        let ctx = S3ActiveContext {
            generic: "cut".to_owned(),
            method_name: mname,
            remaining_classes: rem,
            forwarded_args: args,
            search_env: env_id,
        };
        return vm.invoke_s3_method_with_ctx(mfn, ctx);
    }

    if !matches!(x.typeof_str(), "integer" | "double") {
        return Err(rt_err("'x' must be numeric").into());
    }
    let breaks_val = Vm::arg_by_tag_or_pos(&args, "breaks", 1)
        .ok_or_else(|| rt_err("argument \"breaks\" is missing, with no default"))?;
    let labels_opt = Vm::arg_by_tag_or_pos(&args, "labels", 2);
    let include_lowest = Vm::arg_by_tag_or_pos(&args, "include.lowest", 3)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let right_closed = Vm::arg_by_tag_or_pos(&args, "right", 4)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);
    let dig_lab_raw = vm
        .opt_usize_arg(Vm::arg_by_tag_or_pos(&args, "dig.lab", 5), env_id)?
        .unwrap_or(3);
    let dig_lab = dig_lab_raw.clamp(1, 50);
    let ordered_result = Vm::arg_by_tag_or_pos(&args, "ordered_result", 6)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);

    let mut warns = Vec::new();
    let x_dbls = to_dbl_vec(&x, &mut warns)?;
    let raw_breaks = to_dbl_vec(breaks_val, &mut warns)?;

    let breaks: Vec<RDouble> = if raw_breaks.len() == 1 {
        let nb_ints = to_int_vec(&RVal::dbl_vec(raw_breaks), &mut warns).unwrap_or_default();
        vm.flush_warnings(warns, env_id)?;
        let nb_i32 = nb_ints.first().and_then(|r| r.to_finite_i32()).unwrap_or(0);
        if nb_i32 < 2 {
            return Err(rt_err("invalid number of intervals").into());
        }
        let nb = usize::try_from(nb_i32).unwrap_or(2);
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        for &d in &x_dbls {
            if !d.is_na_or_nan() && d.to_f64().is_finite() {
                min_x = min_x.min(d.to_f64());
                max_x = max_x.max(d.to_f64());
            }
        }
        if !min_x.is_finite() {
            return Err(rt_err("cannot cut when 'x' contains no finite values").into());
        }
        let bins_flt = f64::from(u32::try_from(nb).unwrap_or(2));
        if max_x > min_x {
            let span = max_x - min_x;
            let mut bps: Vec<f64> = (0..=nb)
                .map(|i| {
                    let frac = f64::from(u32::try_from(i).unwrap_or(0)) / bins_flt;
                    frac.mul_add(span, min_x)
                })
                .collect();
            let _ = bps
                .first_mut()
                .map(|first| *first = 0.001_f64.mul_add(-span, *first));
            let _ = bps
                .last_mut()
                .map(|last| *last = 0.001_f64.mul_add(span, *last));
            bps.into_iter().map(RDouble::from_f64).collect()
        } else {
            let pad = if min_x.abs() <= 0.0 {
                0.001
            } else {
                min_x.abs() / 1000.0
            };
            let lo = min_x - pad;
            let span = 2.0 * pad;
            (0..=nb)
                .map(|i| {
                    let frac = f64::from(u32::try_from(i).unwrap_or(0)) / bins_flt;
                    RDouble::from_f64(frac.mul_add(span, lo))
                })
                .collect()
        }
    } else {
        vm.flush_warnings(warns, env_id)?;
        if raw_breaks.len() < 2 {
            return Err(rt_err("'breaks' must contain at least two values").into());
        }
        if raw_breaks.iter().any(|d| d.is_na_or_nan()) {
            return Err(rt_err("'breaks' cannot contain NA/NaN values").into());
        }
        let mut sorted: Vec<f64> = raw_breaks.into_iter().map(RDouble::to_f64).collect();
        sorted.sort_by(f64::total_cmp);
        for pair in sorted.windows(2) {
            let lo = pair.first().copied().unwrap_or(0.0);
            let hi = pair.get(1).copied().unwrap_or(1.0);
            if hi <= lo {
                return Err(rt_err("'breaks' are not unique").into());
            }
        }
        sorted.into_iter().map(RDouble::from_f64).collect()
    };

    let n_bins = breaks.len().saturating_sub(1);
    let n_bins_i32 = i32::try_from(n_bins).unwrap_or(i32::MAX);
    let raw_idx = find_interval_f64(
        &x_dbls,
        &breaks,
        IntervalSearchFlags {
            rightmost_closed: include_lowest,
            all_inside: false,
            left_open: right_closed,
        },
    );
    let codes: Vec<RInteger> = raw_idx
        .into_iter()
        .map(|ri| {
            ri.to_finite_i32()
                .filter(|&c| c >= 1 && c <= n_bins_i32)
                .and_then(RInteger::from_finite_i32)
                .unwrap_or(RInteger::NA)
        })
        .collect();

    // `labels = FALSE` returns raw 1-based integer bin vector
    if let Some(RVal::Atomic(vb)) = labels_opt
        && let AtomicStorage::Logical(lgls) = &vb.storage
        && lgls.len() == 1
        && lgls.first().copied() == Some(RLogical::False)
    {
        return Ok(EvalOutput::vis(RVal::int_vec(codes)));
    }

    let levels: Vec<String> = match labels_opt {
        Some(lv) if !matches!(lv, RVal::Null | RVal::MissingArg) => {
            let parsed: Vec<String> = to_chr_vec(lv)?
                .into_iter()
                .map(Option::unwrap_or_default)
                .collect();
            if parsed.len() != n_bins {
                return Err(rt_err("lengths of 'breaks' and 'labels' differ").into());
            }
            parsed
        }
        _ => synthesize_cut_interval_labels(&breaks, right_closed, include_lowest, dig_lab),
    };

    Ok(EvalOutput::vis(build_factor_rval(FactorParts {
        codes,
        levels,
        is_ordered: ordered_result,
    })))
}

/// Synthesizes R's interval notation labels (`"(a,b]"`, `"[a,b)"`, `"[a,b]"`), widening precision
/// from `dig_lab` up to `12` significant digits if adjacent formatted breakpoints collide.
///
/// # Arguments
/// * `breaks` - Sorted distinct breakpoints (`len >= 2`).
/// * `right_closed` - `true` for `(a, b]`, `false` for `[a, b)`.
/// * `include_lowest` - Whether the outermost boundary interval is closed at both ends.
/// * `dig_lab` - Minimum significant digits.
///
/// # Returns
/// `Vec<String>` of length `breaks.len() - 1`.
#[must_use]
fn synthesize_cut_interval_labels(
    breaks: &[RDouble],
    right_closed: bool,
    include_lowest: bool,
    dig_lab: usize,
) -> Vec<String> {
    let mut formatted_bps = Vec::new();
    let max_dig = dig_lab.max(12);
    for dig in dig_lab..=max_dig {
        let candidate: Vec<String> = breaks
            .iter()
            .map(|d| format_cut_endpoint(d.to_f64(), dig))
            .collect();
        let all_distinct = candidate.windows(2).all(|w| w.first() != w.get(1));
        formatted_bps = candidate;
        if all_distinct {
            break;
        }
    }

    let n_bins = breaks.len().saturating_sub(1);
    let mut out = Vec::with_capacity(n_bins);
    for k in 0..n_bins {
        let lo = formatted_bps.get(k).map_or("", String::as_str);
        let hi = formatted_bps
            .get(k.saturating_add(1))
            .map_or("", String::as_str);
        let left_ch = if !right_closed || (k == 0 && include_lowest) {
            '['
        } else {
            '('
        };
        let right_ch = if right_closed || (k.saturating_add(1) == n_bins && include_lowest) {
            ']'
        } else {
            ')'
        };
        out.push(format!("{left_ch}{lo},{hi}{right_ch}"));
    }
    out
}

/// Formats a finite `f64` breakpoint to `sig_digits` significant digits matching R's `formatC(..., format = "fg")`.
///
/// # Arguments
/// * `val` - Breakpoint value.
/// * `sig_digits` - Significant digit count (`>= 1`).
///
/// # Returns
/// Clean decimal or scientific string without trailing fractional zeros.
#[must_use]
fn format_cut_endpoint(val: f64, sig_digits: usize) -> String {
    if !val.is_finite() {
        return if val.is_sign_negative() {
            "-Inf".to_owned()
        } else {
            "Inf".to_owned()
        };
    }
    if val.abs() <= 0.0 {
        return "0".to_owned();
    }
    let abs_v = val.abs();
    let exp_i32: i32 = format!("{abs_v:e}")
        .split_once('e')
        .and_then(|(_, e)| e.parse().ok())
        .unwrap_or(0);
    let sig_i32 = i32::try_from(sig_digits).unwrap_or(3);
    if exp_i32 < -4 || exp_i32 >= sig_i32.max(6) {
        let prec = sig_digits.saturating_sub(1);
        let sci = format!("{val:.prec$e}");
        let (mant, exp_part) = sci.split_once('e').unwrap_or((&sci, "0"));
        let clean_m = trim_decimal_zeros(mant);
        let exp_num: i32 = exp_part.parse().unwrap_or(0);
        return format!("{clean_m}e{exp_num:+03}");
    }
    let frac_digits =
        usize::try_from((sig_i32.saturating_sub(1).saturating_sub(exp_i32)).max(0)).unwrap_or(0);
    let fixed = format!("{val:.frac_digits$}");
    trim_decimal_zeros(&fixed).to_owned()
}

/// Strips redundant trailing zeros (and trailing `.`) from a formatted fixed-point decimal string.
///
/// # Arguments
/// * `s` - Fixed-point string.
///
/// # Returns
/// Trimmed string slice.
#[must_use]
fn trim_decimal_zeros(s: &str) -> &str {
    if !s.contains('.') {
        return s;
    }
    let trimmed = s.trim_end_matches('0');
    trimmed.strip_suffix('.').unwrap_or(trimmed)
}

// ============================================================================
// Section 7: `Vm` Dispatch Entry Point
// ============================================================================

impl Vm {
    /// Dispatches all Phase 3.2 relational, grouping, contingency-table, and discretization builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin or S3 method name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates argument validation, coercion, or callback evaluation errors.
    #[allow(clippy::too_many_lines)]
    pub fn eval_relational_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "is.factor" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                Ok(EvalOutput::vis(RVal::scalar_bool(is_factor_rval(x))))
            }
            "is.ordered" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                Ok(EvalOutput::vis(RVal::scalar_bool(is_ordered_rval(x))))
            }
            "ordered" => Ok(EvalOutput::vis(eval_ordered_constructor(&args)?)),
            "as.factor" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if is_factor_rval(x) {
                    Ok(EvalOutput::vis(x.clone()))
                } else {
                    Ok(EvalOutput::vis(build_factor_rval(coerce_to_factor_parts(
                        x,
                    )?)))
                }
            }
            "as.ordered" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if is_ordered_rval(x) {
                    Ok(EvalOutput::vis(x.clone()))
                } else {
                    let mut fp = coerce_to_factor_parts(x)?;
                    fp.is_ordered = true;
                    Ok(EvalOutput::vis(build_factor_rval(fp)))
                }
            }
            "droplevels" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                Ok(EvalOutput::vis(eval_droplevels(x)?))
            }
            "interaction" => Ok(EvalOutput::vis(eval_interaction_builtin(self, &args)?)),
            "split" | "split.default" | "split.data.frame" => {
                eval_split_builtin(self, name, args, env_id)
            }
            "unsplit" => eval_unsplit_builtin(self, &args),
            "tapply" => Ok(EvalOutput::vis(eval_tapply_builtin(self, &args, env_id)?)),
            "by" | "by.default" | "by.data.frame" => eval_by_builtin(self, name, args, env_id),
            "print.by" => Ok(eval_print_by(self, &args)),
            "ave" => Ok(EvalOutput::vis(eval_ave_builtin(self, &args, env_id)?)),
            "aggregate" | "aggregate.default" | "aggregate.data.frame" | "aggregate.formula" => {
                eval_aggregate_builtin(self, name, args, env_id)
            }
            "table" => Ok(EvalOutput::vis(eval_table_builtin(&args)?)),
            "is.table" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let ok = x
                    .attrs()
                    .and_then(|a| a.class.as_ref())
                    .is_some_and(|c| c.iter().any(|s| s == "table"));
                Ok(EvalOutput::vis(RVal::scalar_bool(ok)))
            }
            "as.table" | "as.table.default" => {
                let raw_x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let mut x = match raw_x {
                    RVal::Atomic(_) => raw_x,
                    RVal::CompactSeq(_, crate::value::CompactSeqMode::Integer, _) => {
                        let mut warns = Vec::new();
                        RVal::int_vec(to_int_vec(&raw_x, &mut warns)?)
                    }
                    RVal::CompactSeq(_, crate::value::CompactSeqMode::Double, _) => {
                        let mut warns = Vec::new();
                        RVal::dbl_vec(to_dbl_vec(&raw_x, &mut warns)?)
                    }
                    RVal::AltRep(ref ab) => crate::coerce::materialize_altrep_to_atomic(ab)?,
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
                        return Err(rt_err("cannot coerce to a table").into());
                    }
                };
                let has_dim = x.attrs().and_then(|a| a.dim.as_ref()).is_some();
                let len = usize::try_from(x.r_len_u64()).unwrap_or(0);
                let orig_names = x.attrs().and_then(|a| a.names.clone());
                let mut dummy = 0_u64;
                let _ = x.attrs_mut(&mut dummy).map(|at| {
                    if !has_dim {
                        at.dim = Some(vec![len]);
                        let axis_lbls = orig_names.unwrap_or_else(|| {
                            (0..len).map(|k| Some(base26_level_label(k))).collect()
                        });
                        at.dimnames = Some(vec![Some(axis_lbls)]);
                        at.names = None;
                    }
                    at.class = Some(vec!["table".to_owned()]);
                });
                Ok(EvalOutput::vis(x))
            }
            "print.table" => Ok(eval_print_table(self, &args)),
            "as.data.frame.table" => Ok(EvalOutput::vis(eval_as_data_frame_table(self, &args)?)),
            "ftable" => Ok(EvalOutput::vis(eval_ftable_builtin(&args)?)),
            "format.ftable" => {
                let x = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let quote = Self::arg_by_tag_or_pos(&args, "quote", 1)
                    .map(|v| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(true);
                let (mat, _) = format_ftable_rval(x, quote)?;
                Ok(EvalOutput::vis(mat))
            }
            "print.ftable" => {
                let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let (_, rendered) = format_ftable_rval(&x, false)?;
                self.emit_stdout_str(&format!("{rendered}\n"));
                Ok(EvalOutput::invis(x))
            }
            "xtabs" => Ok(EvalOutput::vis(eval_xtabs_builtin(self, &args, env_id)?)),
            "margin.table" | "marginSums" => {
                let x = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let margin = Self::arg_by_tag_or_pos(&args, "margin", 1);
                Ok(EvalOutput::vis(eval_margin_sums(x, margin)?))
            }
            "prop.table" | "proportions" => {
                let x = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let margin = Self::arg_by_tag_or_pos(&args, "margin", 1);
                Ok(EvalOutput::vis(eval_proportions(x, margin)?))
            }
            "addmargins" => Ok(EvalOutput::vis(eval_addmargins_builtin(
                self, &args, env_id,
            )?)),
            "merge" | "merge.default" | "merge.data.frame" => {
                eval_merge_builtin(self, name, args, env_id)
            }
            "cut" | "cut.default" => eval_cut_builtin(self, name, args, env_id),
            _ => {
                // `"findInterval"`
                Ok(EvalOutput::vis(eval_find_interval_builtin(
                    self, &args, env_id,
                )?))
            }
        }
    }
}
