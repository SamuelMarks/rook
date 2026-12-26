// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Contingency table marginal sums (`margin.table`/`marginSums`), proportions (`prop.table`/`proportions`),
//! and `addmargins()`.

use rook_core::{RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_eval_core::coerce::{combine_c, to_chr_vec, to_dbl_vec, to_int_vec, to_list_elems};
use rook_eval_core::value::{
    AtomicStorage, DimNamesList, FlowResult, RAttrs, RVal, VecBox, rt_err,
};
use rook_eval_core::vm::Vm;
use std::collections::BTreeMap;
use std::rc::Rc;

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
pub fn eval_margin_sums(x: &RVal, margin_opt: Option<&RVal>) -> RookResult<RVal> {
    let dims = x
        .attrs()
        .and_then(|a| a.dim.clone())
        .ok_or_else(|| rt_err("'x' is not an array"))?;
    let ndim = dims.len();
    let is_int = matches!(x.typeof_str(), "integer" | "logical");

    let Some(m_val) = margin_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) else {
        return eval_grand_margin_sum(x, is_int);
    };

    let mut warns = Vec::new();
    let m_ints = to_int_vec(m_val, &mut warns)?;
    if m_ints.is_empty() {
        return eval_grand_margin_sum(x, is_int);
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
    collapse_array_margins(x, &dims, &kept_axes, is_int)
}

/// Computes the scalar grand total of `x` when `margin` is `NULL` or `integer(0)`.
///
/// # Arguments
/// * `x` - Array [`RVal`].
/// * `is_int` - Sum in integer domain (falling back to `double` on `i32` overflow) when `true`.
///
/// # Returns
/// Scalar integer or double [`RVal`].
///
/// # Errors
/// Propagates numeric coercion errors.
fn eval_grand_margin_sum(x: &RVal, is_int: bool) -> RookResult<RVal> {
    let mut warns = Vec::new();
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
            rook_rt_core::seq::i64_to_f64_approx(total_i64),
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
    Ok(RVal::scalar_dbl(RDouble::from_f64(total)))
}

/// Accumulates integer or double margin sums into [`AtomicStorage`] using `map_src_to_dst`.
///
/// # Arguments
/// * `x` - Source array [`RVal`].
/// * `out_total` - Output flat length.
/// * `is_int` - Preserve integer storage when `true`.
/// * `map_src_to_dst` - Source-to-destination flat index mapper.
///
/// # Returns
/// Marginal [`AtomicStorage`].
///
/// # Errors
/// Propagates numeric coercion errors.
fn sum_collapsed_margin_storage(
    x: &RVal,
    out_total: usize,
    is_int: bool,
    map_src_to_dst: impl Fn(usize) -> usize,
) -> RookResult<AtomicStorage> {
    let mut warns = Vec::new();
    if is_int {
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
        let rints = sums_i64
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
        return Ok(AtomicStorage::Integer(rints));
    }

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
    let rdbls = sums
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
    Ok(AtomicStorage::Double(rdbls))
}

/// Collapses `x` along all axes except `kept_axes`, preserving `dimnames`, `.dnn`, and `"table"` class.
///
/// # Arguments
/// * `x` - Source array [`RVal`].
/// * `dims` - Source dimensions.
/// * `kept_axes` - Retained 0-based axes.
/// * `is_int` - Integer storage flag.
///
/// # Returns
/// Marginal array [`RVal`].
///
/// # Errors
/// Propagates numeric coercion errors.
fn collapse_array_margins(
    x: &RVal,
    dims: &[usize],
    kept_axes: &[usize],
    is_int: bool,
) -> RookResult<RVal> {
    let ndim = dims.len();
    let is_tab = x
        .attrs()
        .and_then(|a| a.class.as_ref())
        .is_some_and(|c| c.iter().any(|s| s == "table"));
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
    let storage = sum_collapsed_margin_storage(x, out_total, is_int, map_src_to_dst)?;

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

    let (funs_per_margin, labels_per_margin) = resolve_addmargins_funs(
        vm,
        Vm::arg_by_tag_or_pos(args, "FUN", 2),
        margins.len(),
        env_id,
    )?;

    for (ax, (f, lbl)) in margins
        .into_iter()
        .zip(funs_per_margin.iter().zip(&labels_per_margin))
    {
        cur = extend_single_array_margin(vm, &cur, (ax, f, lbl), env_id, &mut warns)?;
    }
    Ok(cur)
}

/// Resolves per-margin callables and display labels for `addmargins()`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `fun_arg_opt` - Optional `FUN` [`RVal`] (callable or list of callables).
/// * `count` - Number of margins to extend.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// `(funs_per_margin, labels_per_margin)`.
///
/// # Errors
/// Propagates function lookup errors.
fn resolve_addmargins_funs(
    vm: &mut Vm,
    fun_arg_opt: Option<&RVal>,
    count: usize,
    env_id: u32,
) -> FlowResult<(Vec<RVal>, Vec<String>)> {
    let default_sum_fn = RVal::Builtin("sum".to_owned());
    match fun_arg_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) {
        None => Ok((vec![default_sum_fn; count], vec!["Sum".to_owned(); count])),
        Some(RVal::List(lb)) => {
            let mut fs = Vec::with_capacity(count);
            let mut ls = Vec::with_capacity(count);
            for m_idx in 0..count {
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
            Ok((fs, ls))
        }
        Some(single_f) => {
            let lbl = infer_margin_fun_label(single_f);
            let f = vm.resolve_and_prepare_higher_order_fun(single_f.clone(), env_id)?;
            Ok((vec![f; count], vec![lbl; count]))
        }
    }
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

/// Appends one computed margin slice along 0-based axis `spec.0` of array `cur`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `cur` - Input array [`RVal`].
/// * `spec` - `(axis_0based, prepared_fun, margin_label)` tuple.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Coercion warning accumulator.
///
/// # Returns
/// Extended array [`RVal`].
///
/// # Errors
/// Propagates callback evaluation or coercion errors.
fn extend_single_array_margin(
    vm: &mut Vm,
    cur: &RVal,
    spec: (usize, &RVal, &str),
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let (ax, fun, margin_label) = spec;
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
            dst_pairs.push((None, src_elems.get(src_flat).unwrap_or(&na_scalar).clone()));
        } else {
            let m_val = eval_margin_fiber(
                vm,
                &src_elems,
                &coords,
                &old_strides,
                (ax, old_ext, fun, env_id),
                warns,
            )?;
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

/// Evaluates `fun` across one 1-D fiber along axis `ax` (`0..old_ext`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `src_elems` - Flattened source elements.
/// * `coords` - Multi-index coordinates at the margin cell.
/// * `old_strides` - Source strides.
/// * `ctx` - `(ax, old_ext, fun, env_id)` tuple.
/// * `warns` - Coercion warning accumulator.
///
/// # Returns
/// Evaluated margin cell [`RVal`].
///
/// # Errors
/// Propagates `combine_c` or callback errors.
fn eval_margin_fiber(
    vm: &mut Vm,
    src_elems: &[RVal],
    coords: &[usize],
    old_strides: &[usize],
    ctx: (usize, usize, &RVal, u32),
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let (ax, old_ext, fun, env_id) = ctx;
    let na_scalar = RVal::scalar_lgl(RLogical::Na);
    let mut fiber_pairs = Vec::with_capacity(old_ext);
    let mut base_flat = 0_usize;
    for (d_idx, &c) in coords.iter().enumerate() {
        if d_idx != ax {
            base_flat = base_flat
                .saturating_add(c.saturating_mul(old_strides.get(d_idx).copied().unwrap_or(1)));
        }
    }
    let ax_stride = old_strides.get(ax).copied().unwrap_or(1);
    for k in 0..old_ext {
        let f_idx = base_flat.saturating_add(k.saturating_mul(ax_stride));
        fiber_pairs.push((None, src_elems.get(f_idx).unwrap_or(&na_scalar).clone()));
    }
    let fiber_vec = if fiber_pairs.is_empty() {
        RVal::dbl_vec(Vec::new())
    } else {
        combine_c(&fiber_pairs, warns)?
    };
    vm.invoke_higher_order_positional(fun, vec![fiber_vec], env_id)
}
