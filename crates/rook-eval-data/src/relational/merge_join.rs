// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Hash-accelerated relational joins (`merge`, `merge.default`, `merge.data.frame`) supporting
//! inner, left, right, full outer, and Cartesian cross joins in `O(N + M)` average time.

use super::extract_df_col_names;
use super::factors::{
    df_listbox_or, factor_or_vec_to_strings, gather_coalesced_join_column, is_factor_rval,
};
use crate::dataframe::{
    RowCount, RowNamesStorage, as_data_frame_list, build_data_frame_rval, coerce_as_data_frame,
    is_data_frame, subset_single_data_frame,
};
use rook_core::{RDouble, RInteger};
use rook_error::RookResult;
use rook_eval_core::coerce::{to_chr_vec, to_dbl_vec, to_int_vec};
use rook_eval_core::format::format_rval_for_print;
use rook_eval_core::subset::eval_subset_single;
use rook_eval_core::value::{EvalOutput, FlowResult, ListBox, RAttrs, RVal, rt_err};
use rook_eval_core::vm::{S3ActiveContext, Vm};
use rook_rt_text::hash_index::ByteKeyGroupTable;
use std::collections::BTreeSet;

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

/// Encoded `(x_keys, x_incomparable_flags, y_keys, y_incomparable_flags)` join buffers.
type EncodedJoinKeys = (Vec<Vec<u8>>, Vec<bool>, Vec<Vec<u8>>, Vec<bool>);

/// Outer-join retention flags (`all.x`, `all.y`) for `merge.data.frame`.
#[derive(Clone, Copy)]
struct OuterJoinFlags {
    /// Retain unmatched left rows (`all.x`).
    all_x: bool,
    /// Retain unmatched right rows (`all.y`).
    all_y: bool,
}

/// Parsed options governing `merge.data.frame` join semantics, sorting, and column disambiguation.
struct MergeOptions<'a> {
    /// Outer-join retention flags (`all.x`, `all.y`).
    outer: OuterJoinFlags,
    /// Lexicographically sort output rows by join keys (`sort`).
    sort_res: bool,
    /// `[suffix_x, suffix_y]` collision suffixes.
    suffixes: Vec<String>,
    /// Disambiguate `y` columns colliding with join key names (`no.dups`).
    no_dups: bool,
    /// Optional `incomparables` vector.
    incomp_opt: Option<&'a RVal>,
}

/// Specification passed to [`materialize_merged_dataframe`].
struct MergeMaterializeReq<'a> {
    /// Left `data.frame` [`ListBox`].
    lb_x: &'a ListBox,
    /// Right `data.frame` [`ListBox`].
    lb_y: &'a ListBox,
    /// Left column names.
    names_x: &'a [String],
    /// Right column names.
    names_y: &'a [String],
    /// Left join key specifications.
    specs_x: &'a [MergeKeySpec],
    /// Right join key specifications.
    specs_y: &'a [MergeKeySpec],
    /// Matched `(Option<rx>, Option<ry>)` 0-based row index pairs.
    pairs: &'a [(Option<usize>, Option<usize>)],
    /// `[suffix_x, suffix_y]` strings.
    suffixes: &'a [String],
    /// `no.dups` disambiguation flag.
    no_dups: bool,
}

/// Parsed `incomparables` lookup policy for join key encoding.
struct IncomparableFilter {
    /// Whether `incomparables` filtering is active.
    active: bool,
    /// Whether `NA` is listed in `incomparables`.
    has_na: bool,
    /// Non-`NA` incomparable value strings.
    strs: BTreeSet<String>,
}

/// Evaluates `merge`, `merge.default`, or `merge.data.frame`.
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

    let (specs_x, specs_y) = resolve_merge_key_pair(&args, &names_x, &names_y)?;
    let opts = parse_merge_options(vm, &args)?;

    if specs_x.is_empty() {
        let mut pairs = Vec::with_capacity(nx.saturating_mul(ny));
        for ry in 0..ny {
            for rx in 0..nx {
                pairs.push((Some(rx), Some(ry)));
            }
        }
        let joined = materialize_merged_dataframe(&MergeMaterializeReq {
            lb_x,
            lb_y,
            names_x: &names_x,
            names_y: &names_y,
            specs_x: &[],
            specs_y: &[],
            pairs: &pairs,
            suffixes: &opts.suffixes,
            no_dups: opts.no_dups,
        })?;
        return Ok(EvalOutput::vis(joined));
    }

    let row_pairs = compute_hash_join_row_pairs(lb_x, lb_y, &specs_x, &specs_y, (nx, ny), &opts)?;
    let mut joined = materialize_merged_dataframe(&MergeMaterializeReq {
        lb_x,
        lb_y,
        names_x: &names_x,
        names_y: &names_y,
        specs_x: &specs_x,
        specs_y: &specs_y,
        pairs: &row_pairs,
        suffixes: &opts.suffixes,
        no_dups: opts.no_dups,
    })?;

    if opts.sort_res && row_pairs.len() > 1 {
        joined = sort_merged_dataframe(vm, joined, specs_x.len(), row_pairs.len());
    }
    Ok(EvalOutput::vis(joined))
}

/// Sorts `joined` lexicographically by its leading `key_count` join columns and resets compact row names.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `joined` - Unsorted joined `data.frame` [`RVal`].
/// * `key_count` - Number of leading join key columns.
/// * `n_rows` - Output row count.
///
/// # Returns
/// Sorted `data.frame` [`RVal`].
#[must_use]
fn sort_merged_dataframe(vm: &Vm, joined: RVal, key_count: usize, n_rows: usize) -> RVal {
    let j_elems = as_data_frame_list(&joined).map_or(&[][..], |lb| lb.elems.as_slice());
    let order_args: Vec<(Option<String>, RVal)> = (0..key_count)
        .filter_map(|k| j_elems.get(k).cloned().map(|c| (None, c)))
        .collect();
    let mut warns = Vec::new();
    let ord = vm
        .eval_order_builtin(&order_args, &mut warns)
        .unwrap_or(RVal::Null);
    let n_sorted = RowCount::new(n_rows);
    let mut out = subset_single_data_frame(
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
    let _ = out.attrs_mut(&mut dummy).map(|at| {
        at.custom.insert(
            "row.names".to_owned(),
            RowNamesStorage::CompactAuto(n_sorted).to_attr_rval(),
        );
    });
    out
}

/// Resolves `(specs_x, specs_y)` from `by`, `by.x`, and `by.y` arguments.
///
/// # Arguments
/// * `args` - Evaluated `merge` arguments.
/// * `names_x` - Column names of `x`.
/// * `names_y` - Column names of `y`.
///
/// # Returns
/// `(specs_x, specs_y)`.
///
/// # Errors
/// Rejects invalid column specifiers or mismatched `by.x` / `by.y` lengths.
fn resolve_merge_key_pair(
    args: &[(Option<String>, RVal)],
    names_x: &[String],
    names_y: &[String],
) -> RookResult<(Vec<MergeKeySpec>, Vec<MergeKeySpec>)> {
    let by_arg = Vm::arg_by_tag_or_pos(args, "by", 2);
    let left_by_arg = Vm::arg_by_tag_or_pos(args, "by.x", 3).or(by_arg);
    let right_by_arg = Vm::arg_by_tag_or_pos(args, "by.y", 4).or(by_arg);

    let default_intersect: Vec<String> = names_x
        .iter()
        .filter(|nx_nm| names_y.contains(nx_nm))
        .cloned()
        .collect();
    let specs_x = resolve_merge_by_specs(left_by_arg, names_x, &default_intersect)?;
    let specs_y = resolve_merge_by_specs(right_by_arg, names_y, &default_intersect)?;
    if specs_x.len() != specs_y.len() {
        return Err(rt_err(
            "'by.x' and 'by.y' specify different numbers of columns",
        ));
    }
    Ok((specs_x, specs_y))
}

/// Parses `all`, `all.x`, `all.y`, `sort`, `suffixes`, `no.dups`, and `incomparables` options.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `merge` arguments.
///
/// # Returns
/// [`MergeOptions`].
///
/// # Errors
/// Propagates invalid boolean flags or `suffixes` length != 2 errors.
fn parse_merge_options<'a>(
    vm: &Vm,
    args: &'a [(Option<String>, RVal)],
) -> FlowResult<MergeOptions<'a>> {
    let all_both = Vm::arg_by_tag_or_pos(args, "all", 5)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let all_x = Vm::arg_by_tag_or_pos(args, "all.x", 6)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(all_both);
    let all_y = Vm::arg_by_tag_or_pos(args, "all.y", 7)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(all_both);
    let sort_res = Vm::arg_by_tag_or_pos(args, "sort", 8)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);
    let suffixes: Vec<String> = if let Some(sv) = Vm::arg_by_tag_or_pos(args, "suffixes", 9) {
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
    let no_dups = Vm::arg_by_tag_or_pos(args, "no.dups", 10)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);
    let incomp_opt = Vm::arg_by_tag_or_pos(args, "incomparables", 11)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    Ok(MergeOptions {
        outer: OuterJoinFlags { all_x, all_y },
        sort_res,
        suffixes,
        no_dups,
        incomp_opt,
    })
}

/// Computes `(Option<rx>, Option<ry>)` join row pairs in `O(N + M)` time via [`ByteKeyGroupTable`].
///
/// # Arguments
/// * `lb_x` - Left `data.frame` [`ListBox`].
/// * `lb_y` - Right `data.frame` [`ListBox`].
/// * `specs_x` - Left join column specifications.
/// * `specs_y` - Right join column specifications.
/// * `counts` - `(nx, ny)` row counts.
/// * `opts` - [`MergeOptions`].
///
/// # Returns
/// Joined `(Option<rx>, Option<ry>)` pairs.
///
/// # Errors
/// Propagates key coercion errors.
fn compute_hash_join_row_pairs(
    lb_x: &ListBox,
    lb_y: &ListBox,
    specs_x: &[MergeKeySpec],
    specs_y: &[MergeKeySpec],
    counts: (usize, usize),
    opts: &MergeOptions<'_>,
) -> RookResult<Vec<(Option<usize>, Option<usize>)>> {
    let (nx, ny) = counts;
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
        encode_comparable_join_keys(&key_cols_x, nx, &key_cols_y, ny, opts.incomp_opt)?;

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
            if opts.outer.all_x {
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
        } else if opts.outer.all_x {
            row_pairs.push((Some(rx), None));
        }
    }

    if opts.outer.all_y {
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
    Ok(row_pairs)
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

/// Encodes per-row canonical byte keys across common-type-promoted join columns of `x` and `y`.
///
/// # Arguments
/// * `cols_x` - Join columns of `x`.
/// * `nx` - Row count of `x`.
/// * `cols_y` - Join columns of `y`.
/// * `ny` - Row count of `y`.
/// * `incomp_opt` - Optional `incomparables` vector [`RVal`].
///
/// # Returns
/// [`EncodedJoinKeys`].
///
/// # Errors
/// Propagates coercion errors.
fn encode_comparable_join_keys(
    cols_x: &[&RVal],
    nx: usize,
    cols_y: &[&RVal],
    ny: usize,
    incomp_opt: Option<&RVal>,
) -> RookResult<EncodedJoinKeys> {
    let mut x_keys = vec![Vec::new(); nx];
    let mut y_keys = vec![Vec::new(); ny];
    let mut x_incomp = vec![false; nx];
    let mut y_incomp = vec![false; ny];

    let filter = parse_incomparable_filter(incomp_opt)?;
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
            append_chr_join_keys(&vx, &mut x_keys, &mut x_incomp, &filter);
            append_chr_join_keys(&vy, &mut y_keys, &mut y_incomp, &filter);
        } else if use_int {
            let vx = to_int_vec(cx, &mut warns)?;
            let vy = to_int_vec(cy, &mut warns)?;
            append_int_join_keys(&vx, &mut x_keys, &mut x_incomp, &filter);
            append_int_join_keys(&vy, &mut y_keys, &mut y_incomp, &filter);
        } else {
            let vx = to_dbl_vec(cx, &mut warns)?;
            let vy = to_dbl_vec(cy, &mut warns)?;
            append_dbl_join_keys(&vx, &mut x_keys, &mut x_incomp, &filter);
            append_dbl_join_keys(&vy, &mut y_keys, &mut y_incomp, &filter);
        }
    }

    Ok((x_keys, x_incomp, y_keys, y_incomp))
}

/// Parses an optional `incomparables` argument into an [`IncomparableFilter`].
///
/// # Arguments
/// * `incomp_opt` - Optional `incomparables` [`RVal`].
///
/// # Returns
/// [`IncomparableFilter`].
///
/// # Errors
/// Propagates character coercion errors.
fn parse_incomparable_filter(incomp_opt: Option<&RVal>) -> RookResult<IncomparableFilter> {
    let Some(iv) = incomp_opt else {
        return Ok(IncomparableFilter {
            active: false,
            has_na: false,
            strs: BTreeSet::new(),
        });
    };
    let chrs = to_chr_vec(iv)?;
    let mut has_na = false;
    let mut strs = BTreeSet::new();
    for o in chrs {
        if let Some(s) = o {
            strs.insert(s);
        } else {
            has_na = true;
        }
    }
    Ok(IncomparableFilter {
        active: true,
        has_na,
        strs,
    })
}

/// Appends canonical string key bytes and updates `incomp` flags for one character/factor join column.
///
/// # Arguments
/// * `vals` - Per-row optional strings.
/// * `keys` - Mutable per-row byte buffers.
/// * `incomp` - Mutable per-row incomparable flags.
/// * `filter` - [`IncomparableFilter`].
fn append_chr_join_keys(
    vals: &[Option<String>],
    keys: &mut [Vec<u8>],
    incomp: &mut [bool],
    filter: &IncomparableFilter,
) {
    for (r, buf) in keys.iter_mut().enumerate() {
        if let Some(s) = vals.get(r).and_then(Option::as_ref) {
            buf.push(1);
            let len_u32 = u32::try_from(s.len()).unwrap_or(u32::MAX);
            buf.extend_from_slice(&len_u32.to_le_bytes());
            buf.extend_from_slice(s.as_bytes());
            if filter.active && filter.strs.contains(s) {
                let _ = incomp.get_mut(r).map(|flag| *flag = true);
            }
        } else {
            buf.push(0);
            if filter.active && filter.has_na {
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
/// * `filter` - [`IncomparableFilter`].
fn append_int_join_keys(
    vals: &[RInteger],
    keys: &mut [Vec<u8>],
    incomp: &mut [bool],
    filter: &IncomparableFilter,
) {
    for (r, buf) in keys.iter_mut().enumerate() {
        let ri = vals.get(r).copied().unwrap_or(RInteger::NA);
        buf.push(2);
        buf.extend_from_slice(&ri.raw_abi().to_le_bytes());
        if filter.active {
            let matched = ri
                .to_finite_i32()
                .map_or(filter.has_na, |i| filter.strs.contains(&i.to_string()));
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
/// * `filter` - [`IncomparableFilter`].
fn append_dbl_join_keys(
    vals: &[RDouble],
    keys: &mut [Vec<u8>],
    incomp: &mut [bool],
    filter: &IncomparableFilter,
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
        if filter.active {
            let matched = if d.is_na_or_nan() {
                filter.has_na
            } else {
                let s = format_rval_for_print(&RVal::scalar_dbl(d));
                let trimmed = s.strip_prefix("[1] ").unwrap_or(&s);
                filter.strs.contains(trimmed) || filter.strs.contains(&d.to_f64().to_string())
            };
            if matched {
                let _ = incomp.get_mut(r).map(|flag| *flag = true);
            }
        }
    }
}

/// Assembles the output `data.frame` from matched `(Option<rx>, Option<ry>)` row pairs.
///
/// # Arguments
/// * `req` - [`MergeMaterializeReq`] join materialization specification.
///
/// # Returns
/// Materialized `data.frame` [`RVal`].
///
/// # Errors
/// Propagates subsetting or column-coercion errors.
fn materialize_merged_dataframe(req: &MergeMaterializeReq<'_>) -> RookResult<RVal> {
    let sx = req.suffixes.first().map_or(".x", String::as_str);
    let sy = req.suffixes.get(1).map_or(".y", String::as_str);
    let left_rn_col = RowNamesStorage::from_list_box(req.lb_x).to_character_rval();
    let right_rn_col = RowNamesStorage::from_list_box(req.lb_y).to_character_rval();

    let mut out_cols = Vec::new();
    let mut out_names = Vec::new();
    let mut warns = Vec::new();

    for (sx_spec, sy_spec) in req.specs_x.iter().zip(req.specs_y.iter()) {
        let key_nm = match sx_spec {
            MergeKeySpec::RowNames => "Row.names".to_owned(),
            MergeKeySpec::Col(idx) => req.names_x.get(*idx).cloned().unwrap_or_default(),
        };
        let cx = match sx_spec {
            MergeKeySpec::RowNames => &left_rn_col,
            MergeKeySpec::Col(idx) => req.lb_x.elems.get(*idx).unwrap_or(&RVal::Null),
        };
        let cy = match sy_spec {
            MergeKeySpec::RowNames => &right_rn_col,
            MergeKeySpec::Col(idx) => req.lb_y.elems.get(*idx).unwrap_or(&RVal::Null),
        };
        out_names.push(key_nm);
        out_cols.push(gather_coalesced_join_column(cx, cy, req.pairs, &mut warns));
    }

    let non_join_x: Vec<usize> = (0..req.lb_x.elems.len())
        .filter(|&j| !req.specs_x.contains(&MergeKeySpec::Col(j)))
        .collect();
    let non_join_y: Vec<usize> = (0..req.lb_y.elems.len())
        .filter(|&j| !req.specs_y.contains(&MergeKeySpec::Col(j)))
        .collect();
    let left_extra_names: Vec<&str> = non_join_x
        .iter()
        .filter_map(|&j| req.names_x.get(j).map(String::as_str))
        .collect();
    let right_extra_names: Vec<&str> = non_join_y
        .iter()
        .filter_map(|&j| req.names_y.get(j).map(String::as_str))
        .collect();

    let x_idx_val = RVal::int_vec(
        req.pairs
            .iter()
            .map(|(rx_opt, _)| {
                rx_opt
                    .and_then(|rx| i32::try_from(rx.saturating_add(1)).ok())
                    .and_then(RInteger::from_finite_i32)
                    .unwrap_or(RInteger::NA)
            })
            .collect(),
    );
    append_non_join_columns(
        (req.lb_x, req.names_x, &non_join_x, &x_idx_val),
        (&right_extra_names, sx, req.no_dups),
        &mut out_names,
        &mut out_cols,
        &mut warns,
    )?;

    let y_idx_val = RVal::int_vec(
        req.pairs
            .iter()
            .map(|(_, ry_opt)| {
                ry_opt
                    .and_then(|ry| i32::try_from(ry.saturating_add(1)).ok())
                    .and_then(RInteger::from_finite_i32)
                    .unwrap_or(RInteger::NA)
            })
            .collect(),
    );
    append_non_join_columns(
        (req.lb_y, req.names_y, &non_join_y, &y_idx_val),
        (&left_extra_names, sy, req.no_dups),
        &mut out_names,
        &mut out_cols,
        &mut warns,
    )?;

    Ok(build_data_frame_rval(
        out_cols,
        out_names,
        &RowNamesStorage::CompactAuto(RowCount::new(req.pairs.len())),
        None,
    ))
}

/// Appends non-join columns from one side of `merge` with collision suffixing.
///
/// # Arguments
/// * `side` - `(side_listbox, side_names, non_join_indices, gather_indices_rval)`.
/// * `collision` - `(other_side_names, suffix, no_dups)`.
/// * `out_names` - Mutable output column names.
/// * `out_cols` - Mutable output column vectors.
/// * `warns` - Coercion warning accumulator.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates subsetting errors.
fn append_non_join_columns(
    side: (&ListBox, &[String], &[usize], &RVal),
    collision: (&[&str], &str, bool),
    out_names: &mut Vec<String>,
    out_cols: &mut Vec<RVal>,
    warns: &mut Vec<&'static str>,
) -> RookResult<()> {
    let (lb, side_names, non_join_idxs, idx_val) = side;
    let (other_names, suffix, no_dups) = collision;
    for &j in non_join_idxs {
        let base_nm = side_names.get(j).cloned().unwrap_or_default();
        let final_nm = if other_names.contains(&base_nm.as_str())
            || (no_dups && out_names.contains(&base_nm))
        {
            format!("{base_nm}{suffix}")
        } else {
            base_nm
        };
        out_names.push(final_nm);
        let col = lb.elems.get(j).unwrap_or(&RVal::Null);
        out_cols.push(eval_subset_single(
            col,
            core::slice::from_ref(idx_val),
            true,
            warns,
        )?);
    }
    Ok(())
}
