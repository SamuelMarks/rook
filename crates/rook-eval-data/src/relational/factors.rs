// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Factor representation (`FactorParts`), constructors (`factor`, `ordered`, `as.factor`, `as.ordered`),
//! level accessors (`levels`, `levels<-`), `droplevels()`, and `interaction()`.

use super::extract_df_col_names;
use rook_core::{RInteger, RLogical};
use rook_error::RookResult;
use rook_eval_core::coerce::{combine_c, to_chr_vec, to_list_elems};
use rook_eval_core::core_types::{RowNamesStorage, as_data_frame_list, build_data_frame_rval};
use rook_eval_core::subset::eval_subset_single;
use rook_eval_core::value::{AtomicStorage, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_text::hash_index::ByteKeyGroupTable;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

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
/// # Arguments
/// * `val` - Input [`RVal`].
///
/// # Returns
/// Coerced [`FactorParts`].
///
/// # Errors
/// Propagates character coercion errors for uncoercible types.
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
pub(super) fn level_index_of_code(code: RInteger, n_levels: usize) -> Option<usize> {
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
pub(super) fn df_listbox_or<'a>(val: &'a RVal, empty_lb: &'a ListBox) -> &'a ListBox {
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
pub(super) fn eval_ordered_constructor(args: &[(Option<String>, RVal)]) -> RookResult<RVal> {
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

/// Evaluates `droplevels(x)` on a factor or `data.frame`.
///
/// # Arguments
/// * `x` - Factor or `data.frame` [`RVal`].
///
/// # Returns
/// Pruned factor or `data.frame` [`RVal`].
///
/// # Errors
/// Returns runtime error if `x` is neither a factor nor a `data.frame`.
pub(super) fn eval_droplevels(x: &RVal) -> RookResult<RVal> {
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
    if drop_unused {
        compute_dropped_interaction_factor(factors, n_obs, sep, lex_order)
    } else {
        compute_cartesian_interaction_factor(factors, n_obs, sep, lex_order)
    }
}

/// Computes `interaction(..., drop = TRUE)` in `O(N)` single-pass hash time via [`ByteKeyGroupTable`].
///
/// # Arguments
/// * `factors` - Slice of [`FactorParts`].
/// * `n_obs` - Recycled observation count.
/// * `sep` - Level separator string.
/// * `lex_order` - Lexicographic level ordering flag.
///
/// # Returns
/// Pruned crossed factor [`RVal`].
#[must_use]
fn compute_dropped_interaction_factor(
    factors: &[FactorParts],
    n_obs: usize,
    sep: &str,
    lex_order: bool,
) -> RVal {
    let k = factors.len();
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
    build_factor_rval(FactorParts {
        codes: out_codes,
        levels: out_levels,
        is_ordered: false,
    })
}

/// Generates Cartesian crossed level labels across `factors` in column-major or lexicographic order.
///
/// # Arguments
/// * `factors` - Input [`FactorParts`] slice.
/// * `extents` - Per-factor level counts.
/// * `total_levels` - Product of `extents`.
/// * `sep` - Level separator string.
/// * `lex_order` - Lexicographic level ordering flag.
///
/// # Returns
/// Crossed level label strings.
#[must_use]
fn build_cartesian_level_labels(
    factors: &[FactorParts],
    extents: &[usize],
    total_levels: usize,
    sep: &str,
    lex_order: bool,
) -> Vec<String> {
    let k = factors.len();
    let mut full_levels = Vec::with_capacity(total_levels);
    for m in 0..total_levels {
        let mut coords = vec![0_usize; k];
        let mut rem = m;
        let iter_order: Vec<usize> = if lex_order {
            (0..k).rev().collect()
        } else {
            (0..k).collect()
        };
        for j in iter_order {
            let ext = extents.get(j).copied().unwrap_or(1).max(1);
            let _ = coords
                .get_mut(j)
                .map(|slot| *slot = rem.checked_rem(ext).unwrap_or(0));
            rem = rem.checked_div(ext).unwrap_or(0);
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
    full_levels
}

/// Computes `interaction(..., drop = FALSE)` materializing the full Cartesian product of levels.
///
/// # Arguments
/// * `factors` - Slice of [`FactorParts`].
/// * `n_obs` - Recycled observation count.
/// * `sep` - Level separator string.
/// * `lex_order` - Lexicographic level ordering flag.
///
/// # Returns
/// Full Cartesian crossed factor [`RVal`].
#[must_use]
fn compute_cartesian_interaction_factor(
    factors: &[FactorParts],
    n_obs: usize,
    sep: &str,
    lex_order: bool,
) -> RVal {
    let k = factors.len();
    let extents: Vec<usize> = factors.iter().map(|f| f.levels.len()).collect();
    let total_levels = extents.iter().copied().fold(1_usize, usize::saturating_mul);
    let full_levels = build_cartesian_level_labels(factors, &extents, total_levels, sep, lex_order);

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
                    acc = acc
                        .saturating_mul(extents.get(j).copied().unwrap_or(1))
                        .saturating_add(c0);
                }
            } else {
                for (j, &c0) in coords.iter().enumerate().rev() {
                    acc = acc
                        .saturating_mul(extents.get(j).copied().unwrap_or(1))
                        .saturating_add(c0);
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
pub(super) fn factor_or_vec_to_strings(col: &RVal) -> RookResult<Vec<Option<String>>> {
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

/// Gathers join key values preferring `cx[rx]` and falling back to `cy[ry]` on right-outer unmatched rows.
///
/// # Arguments
/// * `cx` - Validated left join key column [`RVal`].
/// * `cy` - Validated right join key column [`RVal`].
/// * `pairs` - Joined `(Option<rx>, Option<ry>)` row index pairs.
/// * `warns` - Coercion warning accumulator.
///
/// # Returns
/// Gathered key column [`RVal`] of length `pairs.len()`.
pub(super) fn gather_coalesced_join_column(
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
    if is_factor_rval(cx) || is_factor_rval(cy) {
        let left_empty_parts = FactorParts {
            codes: Vec::new(),
            levels: Vec::new(),
            is_ordered: false,
        };
        let right_empty_parts = FactorParts {
            codes: Vec::new(),
            levels: Vec::new(),
            is_ordered: false,
        };
        let fpx = coerce_to_factor_parts(cx).unwrap_or(left_empty_parts);
        let fpy = coerce_to_factor_parts(cy).unwrap_or(right_empty_parts);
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
