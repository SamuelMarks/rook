// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Cartesian `expand.grid`, `combn` combination generator, and `simplify2array` promotion helpers.

use super::sets_runs::strip_for_set_op;
use super::strip_shape_attrs;
use crate::coerce::{combine_c, to_chr_vec, to_int_vec};
use crate::core_types::{RowCount, RowNamesStorage, build_data_frame_rval};
use crate::subset::eval_subset_single;
use crate::value::{AtomicStorage, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err};
use crate::vm::Vm;
use rook_core::RInteger;
use rook_error::RookResult;
use rook_rt_core::CompactSeqDesc;
use std::rc::Rc;

/// Options controlling `expand.grid` column expansion and `"out.attrs"` metadata.
struct ExpandGridOpts {
    /// Whether to attach `"out.attrs"` to the returned `data.frame`.
    keep_out_attrs: bool,
    /// Whether plain character columns convert via `as.factor`.
    strings_as_factors: bool,
    /// Active caller environment id.
    env_id: u32,
}

/// Bundled execution parameters for [`generate_combn_results`].
struct CombnExecCtx<'a> {
    /// Source pool [`RVal`].
    pool: &'a RVal,
    /// Pool length.
    n: usize,
    /// Combination size (`m <= n`).
    m: usize,
    /// Optional callback [`RVal`].
    fun: Option<&'a RVal>,
    /// Forwarded `...` arguments.
    extra_args: &'a [(Option<String>, RVal)],
    /// Active caller environment id.
    env_id: u32,
}

/// Dispatches `"expand.grid"` and `"combn"` builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"expand.grid"` or `"combn"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates validation, coercion, or callback evaluation errors.
pub(super) fn dispatch_combinatorics_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    if name == "expand.grid" {
        Ok(EvalOutput::vis(eval_expand_grid_builtin(vm, args, env_id)?))
    } else {
        Ok(EvalOutput::vis(eval_combn_builtin(
            vm, args, env_id, warns,
        )?))
    }
}

/// Simplifies a `list` of uniform-length atomic elements into a vector, matrix, or array.
///
/// Matches R 4.6 `simplify2array(x, higher = TRUE)`.
///
/// # Arguments
/// * `list_val` - Input `list` [`RVal`].
/// * `higher` - If `true`, promotes uniform sub-arrays `[d1, ..., dk]` into `[d1, ..., dk, n]`.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// Simplified atomic vector/matrix/array [`RVal`], or `list_val` unchanged when heterogeneous.
///
/// # Errors
/// Propagates `combine_c` materialization errors.
pub fn simplify_list_to_array(
    list_val: &RVal,
    higher: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let RVal::List(lb) = list_val else {
        return Ok(list_val.clone());
    };
    let Some(first) = lb.elems.first() else {
        return Ok(list_val.clone());
    };
    let is_simplifiable = |v: &RVal| -> bool {
        matches!(v, RVal::Atomic(_) | RVal::CompactSeq(..) | RVal::AltRep(_)) && !v.is_object()
    };
    if !lb.elems.iter().all(is_simplifiable) {
        return Ok(list_val.clone());
    }
    let common_len = usize::try_from(first.r_len_u64()).unwrap_or(0);
    if common_len == 0
        || lb
            .elems
            .iter()
            .any(|e| usize::try_from(e.r_len_u64()).unwrap_or(0) != common_len)
    {
        return Ok(list_val.clone());
    }

    let outer_names = lb.attrs.names.clone();
    if common_len == 1 {
        let pairs: Vec<(Option<String>, RVal)> = lb
            .elems
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let tag = outer_names
                    .as_ref()
                    .and_then(|nms| nms.get(i))
                    .cloned()
                    .flatten();
                (tag, strip_shape_attrs(v))
            })
            .collect();
        return combine_c(&pairs, warns);
    }
    promote_uniform_list_to_array(&lb.elems, first, common_len, outer_names, higher, warns)
}

/// Combines uniform multi-element list entries (`common_len >= 2`) into a 2-D matrix or higher-rank array.
///
/// # Arguments
/// * `elems` - Uniform-length atomic elements.
/// * `first` - First element reference.
/// * `common_len` - Shared element length (`>= 2`).
/// * `outer_names` - Optional outer list names.
/// * `higher` - Whether higher-rank sub-array promotion is enabled.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// Combined matrix or N-D array [`RVal`].
///
/// # Errors
/// Propagates `combine_c` coercion errors.
fn promote_uniform_list_to_array(
    elems: &[RVal],
    first: &RVal,
    common_len: usize,
    outer_names: Option<Vec<Option<String>>>,
    higher: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let n = elems.len();
    let higher_subdim = first.attrs().and_then(|a| a.dim.clone()).filter(|fd| {
        higher
            && fd.len() >= 2
            && elems
                .iter()
                .all(|e| e.attrs().and_then(|a| a.dim.as_ref()) == Some(fd))
    });
    let pairs: Vec<(Option<String>, RVal)> =
        elems.iter().map(|v| (None, strip_shape_attrs(v))).collect();
    let mut flat = combine_c(&pairs, warns)?;
    let mut dummy = 0_u64;

    if let Some(mut sub_d) = higher_subdim {
        sub_d.push(n);
        let mut dn = first
            .attrs()
            .and_then(|a| a.dimnames.clone())
            .unwrap_or_else(|| vec![None; sub_d.len().saturating_sub(1)]);
        dn.push(outer_names);
        let clean_dn = dn.iter().any(Option::is_some).then_some(dn);
        let _ = flat.attrs_mut(&mut dummy).map(|at| {
            at.dim = Some(sub_d);
            at.dimnames = clean_dn;
        });
        return Ok(flat);
    }

    let row_names = first.attrs().and_then(|a| a.names.clone());
    let clean_dn =
        (row_names.is_some() || outer_names.is_some()).then(|| vec![row_names, outer_names]);
    let _ = flat.attrs_mut(&mut dummy).map(|at| {
        at.dim = Some(vec![common_len, n]);
        at.dimnames = clean_dn;
    });
    Ok(flat)
}

/// Evaluates `expand.grid(..., KEEP.OUT.ATTRS = TRUE, stringsAsFactors = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Cartesian-product `data.frame` [`RVal`].
///
/// # Errors
/// Propagates overflow, invalid logical flag, or column expansion errors.
fn eval_expand_grid_builtin(
    vm: &mut Vm,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult<RVal> {
    let mut keep_out_attrs = true;
    let mut strings_as_factors = false;
    let mut raw_factors: Vec<(Option<String>, RVal)> = Vec::new();
    for (tag, val) in args {
        match tag.as_deref() {
            Some("KEEP.OUT.ATTRS") => keep_out_attrs = vm.eval_scalar_cond(&val)?,
            Some("stringsAsFactors") => strings_as_factors = vm.eval_scalar_cond(&val)?,
            _ => raw_factors.push((tag, val)),
        }
    }

    let factors = unpack_expand_grid_factors(raw_factors);
    if factors.is_empty() {
        return Ok(build_data_frame_rval(
            Vec::new(),
            Vec::new(),
            &RowNamesStorage::CompactAuto(RowCount::ZERO),
            None,
        ));
    }

    let lengths: Vec<usize> = factors
        .iter()
        .map(|(_, v)| usize::try_from(v.r_len_u64()).unwrap_or(0))
        .collect();
    let mut total_rows = 1_usize;
    for &len in &lengths {
        total_rows = match total_rows.checked_mul(len) {
            Some(prod)
                if u64::try_from(prod).unwrap_or(u64::MAX)
                    <= CompactSeqDesc::MAX_MATERIALIZE_LEN =>
            {
                prod
            }
            _ => return Err(rt_err("too many elements specified in 'expand.grid'").into()),
        };
    }

    let opts = ExpandGridOpts {
        keep_out_attrs,
        strings_as_factors,
        env_id,
    };
    build_expanded_grid_df(vm, factors, &lengths, total_rows, &opts)
}

/// Unpacks factor arguments passed to `expand.grid`, flattening a single unnamed `list` argument.
///
/// # Arguments
/// * `raw_factors` - Raw `(optional_tag, RVal)` factor arguments.
///
/// # Returns
/// Named `(column_name, RVal)` factor list.
#[must_use]
fn unpack_expand_grid_factors(raw_factors: Vec<(Option<String>, RVal)>) -> Vec<(String, RVal)> {
    if let [(None, RVal::List(lb))] = raw_factors.as_slice()
        && !raw_factors.first().is_some_and(|(_, v)| v.is_object())
    {
        return lb
            .elems
            .iter()
            .enumerate()
            .map(|(i, el)| {
                let nm = lb
                    .attrs
                    .names
                    .as_ref()
                    .and_then(|n| n.get(i))
                    .cloned()
                    .flatten()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("Var{}", i.saturating_add(1)));
                (nm, el.clone())
            })
            .collect();
    }
    raw_factors
        .into_iter()
        .enumerate()
        .map(|(i, (t, v))| {
            let nm = t
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Var{}", i.saturating_add(1)));
            (nm, v)
        })
        .collect()
}

/// Expands Cartesian grid columns and attaches `"out.attrs"` when `opts.keep_out_attrs` is `true`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `factors` - Named `(column_name, RVal)` factor definitions.
/// * `lengths` - Per-factor element counts.
/// * `total_rows` - Product row count.
/// * `opts` - [`ExpandGridOpts`] flags and caller environment id.
///
/// # Returns
/// Expanded `data.frame` [`RVal`].
///
/// # Errors
/// Propagates `rep` or factor conversion errors.
fn build_expanded_grid_df(
    vm: &mut Vm,
    factors: Vec<(String, RVal)>,
    lengths: &[usize],
    total_rows: usize,
    opts: &ExpandGridOpts,
) -> FlowResult<RVal> {
    let mut out_cols = Vec::with_capacity(factors.len());
    let mut col_names = Vec::with_capacity(factors.len());
    let mut out_dim = Vec::with_capacity(factors.len());
    let mut out_dimnames_elems = Vec::with_capacity(factors.len());
    let mut inner_stride = 1_usize;

    for (idx, (nm, raw_col)) in factors.into_iter().enumerate() {
        let len_k = lengths.get(idx).copied().unwrap_or(0);
        out_dim.push(RInteger::from_raw_abi(
            i32::try_from(len_k).unwrap_or(i32::MAX),
        ));
        let lbls = to_chr_vec(&raw_col)
            .unwrap_or_default()
            .into_iter()
            .map(|o| Some(format!("{nm}={}", o.as_deref().unwrap_or("NA"))))
            .collect();
        out_dimnames_elems.push(RVal::chr_vec(lbls));

        let prepared_col = if opts.strings_as_factors
            && raw_col.typeof_str() == "character"
            && !raw_col.is_object()
        {
            vm.call_builtin_ext("as.factor", vec![(None, raw_col)], opts.env_id)
                .map_or(RVal::Null, |o| o.value)
        } else {
            strip_for_set_op(&raw_col)
        };

        let expanded = expand_single_grid_col(
            vm,
            prepared_col,
            total_rows,
            inner_stride,
            len_k,
            opts.env_id,
        )?;
        inner_stride = inner_stride.saturating_mul(len_k.max(1));
        out_cols.push(expanded);
        col_names.push(nm);
    }

    let mut df = build_data_frame_rval(
        out_cols,
        col_names.clone(),
        &RowNamesStorage::CompactAuto(RowCount::new(total_rows)),
        None,
    );
    if opts.keep_out_attrs {
        attach_expand_grid_out_attrs(&mut df, col_names, out_dim, out_dimnames_elems);
    }
    Ok(df)
}

/// Expands one prepared factor column to `total_rows` rows using `inner_stride` and `len_k`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `prepared_col` - Prepared column [`RVal`].
/// * `total_rows` - Total output row count.
/// * `inner_stride` - Inner repetition stride (`each`).
/// * `len_k` - Current factor cardinality.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Expanded column [`RVal`].
///
/// # Errors
/// Propagates `rep` errors.
fn expand_single_grid_col(
    vm: &mut Vm,
    prepared_col: RVal,
    total_rows: usize,
    inner_stride: usize,
    len_k: usize,
    env_id: u32,
) -> FlowResult<RVal> {
    if total_rows == 0 {
        let mut warns = Vec::new();
        if matches!(prepared_col, RVal::Null) {
            return Ok(RVal::lgl_vec(Vec::new()));
        }
        return Ok(eval_subset_single(
            &prepared_col,
            &[RVal::int_vec(Vec::new())],
            false,
            &mut warns,
        )
        .unwrap_or_else(|_| RVal::lgl_vec(Vec::new())));
    }
    let outer_reps = total_rows
        .checked_div(inner_stride.saturating_mul(len_k))
        .unwrap_or(1);
    Ok(vm
        .call_builtin_ext(
            "rep",
            vec![
                (Some("x".to_owned()), prepared_col),
                (
                    Some("each".to_owned()),
                    RVal::scalar_int(RInteger::from_raw_abi(
                        i32::try_from(inner_stride).unwrap_or(1),
                    )),
                ),
                (
                    Some("times".to_owned()),
                    RVal::scalar_int(RInteger::from_raw_abi(
                        i32::try_from(outer_reps).unwrap_or(1),
                    )),
                ),
            ],
            env_id,
        )?
        .value)
}

/// Attaches the `"out.attrs"` `list(dim, dimnames)` metadata attribute to an `expand.grid` result.
///
/// # Arguments
/// * `df` - Mutable `data.frame` [`RVal`].
/// * `col_names` - Column names.
/// * `out_dim` - Per-factor cardinalities.
/// * `out_dimnames_elems` - Per-factor `"Var=val"` label vectors.
fn attach_expand_grid_out_attrs(
    df: &mut RVal,
    col_names: Vec<String>,
    out_dim: Vec<RInteger>,
    out_dimnames_elems: Vec<RVal>,
) {
    let dn_names: Vec<Option<String>> = col_names.into_iter().map(Some).collect();
    let out_attrs = RVal::list_with_names(
        vec![
            RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Integer(out_dim),
                RAttrs {
                    names: Some(dn_names.clone()),
                    ..RAttrs::default()
                },
            ))),
            RVal::list_with_names(out_dimnames_elems, Some(dn_names)),
        ],
        Some(vec![Some("dim".to_owned()), Some("dimnames".to_owned())]),
    );
    let mut dummy = 0_u64;
    let _ = df.attrs_mut(&mut dummy).map(|at| {
        at.custom.insert("out.attrs".to_owned(), out_attrs);
    });
}

/// Evaluates `combn(x, m, FUN = NULL, simplify = TRUE, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// Matrix/array/vector of combinations (`simplify = TRUE`) or `list` (`simplify = FALSE`).
///
/// # Errors
/// Propagates `m < 0`, `n < m`, or callback errors.
fn eval_combn_builtin(
    vm: &mut Vm,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let mut x_opt: Option<RVal> = None;
    let mut m_opt: Option<RVal> = None;
    let mut fun_opt: Option<RVal> = None;
    let mut simplify_opt: Option<RVal> = None;
    let mut extra_args: Vec<(Option<String>, RVal)> = Vec::new();
    for (tag, val) in args {
        match tag.as_deref() {
            Some("x") => x_opt = Some(val),
            Some("m") => m_opt = Some(val),
            Some("FUN") => fun_opt = Some(val),
            Some("simplify") => simplify_opt = Some(val),
            None if x_opt.is_none() => x_opt = Some(val),
            None if m_opt.is_none() => m_opt = Some(val),
            None if fun_opt.is_none() => fun_opt = Some(val),
            None if simplify_opt.is_none() => simplify_opt = Some(val),
            _ => extra_args.push((tag, val)),
        }
    }
    let x_raw = x_opt.ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let m_raw = m_opt.ok_or_else(|| rt_err("argument \"m\" is missing, with no default"))?;
    let m_ints = to_int_vec(&m_raw, warns)?;
    let m_i32 = m_ints
        .first()
        .filter(|_| m_ints.len() == 1)
        .and_then(|i| i.to_finite_i32())
        .ok_or_else(|| rt_err("'m' must be a single non-negative integer"))?;
    let m = usize::try_from(m_i32).map_err(|_| rt_err("m < 0"))?;
    let simplify = simplify_opt
        .as_ref()
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);
    let fun = match fun_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) {
        Some(f_raw) => Some(vm.resolve_and_prepare_higher_order_fun(f_raw, env_id)?),
        None => None,
    };

    let pool = resolve_combn_pool(&x_raw, warns)?;
    let n = usize::try_from(pool.r_len_u64()).unwrap_or(0);
    if n < m {
        return Err(rt_err("n < m").into());
    }
    let ctx = CombnExecCtx {
        pool: &pool,
        n,
        m,
        fun: fun.as_ref(),
        extra_args: &extra_args,
        env_id,
    };
    generate_combn_results(vm, &ctx)
        .and_then(|results| finalize_combn_output(results, m, fun.is_some(), simplify, warns))
}

/// Resolves `x` in `combn(x, m)` (expanding a single non-negative scalar integer `k` to `1..=k`).
///
/// # Arguments
/// * `x_raw` - Raw `x` argument [`RVal`].
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// Pool vector/list [`RVal`].
///
/// # Errors
/// Returns error if `x_raw` is non-vector or exceeds materialization limits.
fn resolve_combn_pool(x_raw: &RVal, warns: &mut Vec<&'static str>) -> RookResult<RVal> {
    let pool = if matches!(x_raw.typeof_str(), "integer" | "double")
        && !x_raw.is_object()
        && x_raw.r_len_u64() == 1
        && let Some(k) = to_int_vec(x_raw, warns)
            .unwrap_or_default()
            .first()
            .and_then(|i| i.to_finite_i32())
        && k >= 0
    {
        let ku = usize::try_from(k).unwrap_or(0);
        let seq_ints: Vec<RInteger> = (1..=ku)
            .map(|i| RInteger::from_raw_abi(i32::try_from(i).unwrap_or(1)))
            .collect();
        RVal::int_vec(seq_ints)
    } else {
        strip_for_set_op(x_raw)
    };
    if !matches!(
        pool,
        RVal::Null | RVal::Atomic(_) | RVal::CompactSeq(..) | RVal::List(_)
    ) || pool.r_len_u64() > CompactSeqDesc::MAX_MATERIALIZE_LEN
    {
        return Err(rt_err("invalid or oversized 'x' in 'combn'"));
    }
    Ok(pool)
}

/// Generates all `choose(n, m)` combinations from `ctx.pool`, optionally applying `ctx.fun`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `ctx` - [`CombnExecCtx`] combination parameters and caller environment id.
///
/// # Returns
/// Vector of per-combination [`RVal`] outputs.
///
/// # Errors
/// Propagates callback evaluation errors.
fn generate_combn_results(vm: &mut Vm, ctx: &CombnExecCtx<'_>) -> FlowResult<Vec<RVal>> {
    let mut warns = Vec::new();
    let eval_item = |vm_inner: &mut Vm, sub_val: RVal| -> FlowResult<RVal> {
        let Some(f) = ctx.fun else {
            return Ok(sub_val);
        };
        if ctx.extra_args.is_empty() {
            vm_inner.invoke_higher_order_positional(f, vec![sub_val], ctx.env_id)
        } else {
            let mut ca = Vec::with_capacity(ctx.extra_args.len().saturating_add(1));
            ca.push((None, sub_val));
            ca.extend(ctx.extra_args.iter().cloned());
            Ok(vm_inner
                .invoke_evaluated_callable(f.clone(), ca, ctx.env_id)?
                .value)
        }
    };

    if ctx.m == 0 {
        let empty_sub =
            eval_subset_single(ctx.pool, &[RVal::int_vec(Vec::new())], false, &mut warns)
                .unwrap_or(RVal::Null);
        return Ok(vec![eval_item(vm, empty_sub)?]);
    }

    let mut comb: Vec<usize> = (0..ctx.m).collect();
    let mut results: Vec<RVal> = Vec::new();
    loop {
        let sub_idx: Vec<RInteger> = comb
            .iter()
            .map(|&c| RInteger::from_raw_abi(i32::try_from(c.saturating_add(1)).unwrap_or(1)))
            .collect();
        let sub_val = eval_subset_single(ctx.pool, &[RVal::int_vec(sub_idx)], false, &mut warns)
            .unwrap_or(RVal::Null);
        results.push(eval_item(vm, sub_val)?);

        let Some(p) = (0..ctx.m).rev().find(|&i| {
            comb.get(i).copied().unwrap_or(0) < ctx.n.saturating_sub(ctx.m.saturating_sub(i))
        }) else {
            break;
        };
        let next_base = comb.get(p).copied().unwrap_or(0).saturating_add(1);
        for (offset, slot) in comb
            .get_mut(p..ctx.m)
            .unwrap_or(&mut [])
            .iter_mut()
            .enumerate()
        {
            *slot = next_base.saturating_add(offset);
        }
    }
    Ok(results)
}

/// Formats `combn` results into a `list`, simplified array, or `m x count` matrix.
///
/// # Arguments
/// * `results` - Evaluated combination elements.
/// * `m` - Combination size.
/// * `has_fun` - Whether a custom `FUN` callback was supplied.
/// * `simplify` - Whether `simplify = TRUE`.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// Final `combn` [`RVal`].
///
/// # Errors
/// Propagates array simplification errors.
fn finalize_combn_output(
    results: Vec<RVal>,
    m: usize,
    has_fun: bool,
    simplify: bool,
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let count = results.len();
    if !simplify {
        return Ok(RVal::list_with_names(results, None));
    }
    if has_fun {
        let list_res = RVal::list_with_names(results, None);
        return Ok(simplify_list_to_array(&list_res, true, warns)?);
    }
    let mut flat = if m == 0 {
        results.into_iter().next().unwrap_or(RVal::Null)
    } else {
        let pairs: Vec<(Option<String>, RVal)> = results.into_iter().map(|v| (None, v)).collect();
        combine_c(&pairs, warns).unwrap_or(RVal::Null)
    };
    let mut dummy = 0_u64;
    let _ = flat.attrs_mut(&mut dummy).map(|at| {
        at.dim = Some(vec![m, count]);
    });
    Ok(flat)
}
