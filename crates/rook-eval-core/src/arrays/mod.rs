// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Column-major matrices, N-D arrays, axis permutation, and `BLAS`/`LAPACK` wrappers (`rook-eval-core::arrays`).
//!
//! Bridges `rook-eval-core` vector values to `rook-rt-linalg` (`DenseMatrix`, `matmul`, `crossprod`,
//! `tcrossprod`, `solve`, `invert`, `det`) and routes complex/sparse matrices through domain ports.

/// Matrix products, margin stats, diagonal helpers, and `BLAS`/`LAPACK` solvers (`%*%`, `solve`, `det`).
///
pub mod linalg_ops;

pub use linalg_ops::{
    eval_cbind_rbind, eval_crossprod_r, eval_det_r, eval_diag, eval_kronecker, eval_matmul_r,
    eval_row_col_stat, eval_solve_r, eval_tri_mask,
};

use crate::coerce::{
    CoerceRank, rank_of, to_chr_vec, to_cplx_vec, to_dbl_vec, to_int_vec, to_lgl_vec,
    to_list_elems, to_raw_vec,
};
use crate::core_types::is_sparse_s4;
use crate::ports::default_domain_ports;
use crate::value::{AtomicStorage, DimNamesList, RAttrs, RVal, VecBox, rt_err};
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_rt_core::CompactSeqDesc;
use rook_rt_linalg::DenseMatrix;
use std::rc::Rc;

/// Converts a [`DenseMatrix`] into a 2-D `double` [`RVal`] with optional `(rownames, colnames)`.
///
/// # Arguments
/// * `mat` - [`DenseMatrix`].
/// * `dimnames` - Optional 2-element `dimnames` vector.
///
/// # Returns
/// 2-D `double` matrix [`RVal`].
#[must_use]
pub fn dense_to_rval(mat: &DenseMatrix, dimnames: Option<DimNamesList>) -> RVal {
    let mut no_na = true;
    let data = mat
        .data
        .iter()
        .copied()
        .map(|x| {
            let rd = RDouble::from_f64(x);
            no_na &= !rd.is_na_real();
            rd
        })
        .collect();
    let clean_dn = dimnames.filter(|dn| dn.iter().any(Option::is_some));
    RVal::Atomic(Rc::new(VecBox::with_no_na(
        AtomicStorage::Double(data),
        RAttrs {
            dim: Some(vec![mat.rows, mat.cols]),
            dimnames: clean_dn,
            ..RAttrs::default()
        },
        no_na,
    )))
}

/// Converts a [`RVal`] into a `Vec<f64>` in a single pass when already `AtomicStorage::Double`.
///
/// # Arguments
/// * `val` - Input [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Vec<f64>` preserving IEEE-754 `NA_real_` payload bits.
///
/// # Errors
/// Propagates numeric coercion errors.
pub(super) fn rval_to_f64_vec(val: &RVal, warns: &mut Vec<&'static str>) -> RookResult<Vec<f64>> {
    if let RVal::Atomic(vb) = val
        && let AtomicStorage::Double(ds) = &vb.storage
    {
        return Ok(ds.iter().copied().map(RDouble::to_f64).collect());
    }
    let dbls = to_dbl_vec(val, warns)?;
    Ok(dbls.into_iter().map(RDouble::to_f64).collect())
}

/// Converts a 2-D [`RVal`] into a [`DenseMatrix`] (treating 1-D vector of length `n` as `n x 1`).
///
/// # Arguments
/// * `val` - Input matrix or vector [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// [`DenseMatrix`] with raw `f64` bits (preserving `NA_real_` bit patterns).
///
/// # Errors
/// Propagates coercion or dimension errors.
pub fn rval_to_dense(val: &RVal, warns: &mut Vec<&'static str>) -> RookResult<DenseMatrix> {
    let raw_f64 = rval_to_f64_vec(val, warns)?;
    if let Some(dims) = val.attrs().and_then(|a| a.dim.as_ref()) {
        if dims.len() != 2 {
            return Err(rt_err("requires a numeric matrix/vector"));
        }
        let nr = dims.first().copied().unwrap_or(0);
        let nc = dims.get(1).copied().unwrap_or(0);
        return DenseMatrix::new(nr, nc, raw_f64);
    }
    let n = raw_f64.len();
    DenseMatrix::new(n, 1, raw_f64)
}

/// Parses optional `dimnames` `list` argument into `Option<DimNamesList>`.
///
/// # Arguments
/// * `dn_val` - `NULL` or `list` of length `<= dims.len()`.
/// * `dims` - Target dimension extents.
///
/// # Returns
/// Validated `Option<DimNamesList>`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `dn_val` is not a list or axis lengths mismatch.
pub fn parse_dimnames_arg(dn_val: &RVal, dims: &[usize]) -> RookResult<Option<DimNamesList>> {
    if matches!(dn_val, RVal::Null) {
        return Ok(None);
    }
    let RVal::List(lb) = dn_val else {
        return Err(rt_err("'dimnames' must be a list"));
    };
    if lb.elems.is_empty() {
        return Ok(None);
    }
    if lb.elems.len() > dims.len() {
        return Err(rt_err("length of 'dimnames' must match extent of array"));
    }
    let mut out = Vec::with_capacity(dims.len());
    for (ax, &dlen) in dims.iter().enumerate() {
        match lb.elems.get(ax) {
            None | Some(RVal::Null) => out.push(None),
            Some(elem) => {
                let chrs = to_chr_vec(elem)?;
                if chrs.is_empty() {
                    out.push(None);
                } else if chrs.len() != dlen {
                    return Err(rt_err("length of 'dimnames' not equal to array extent"));
                } else {
                    out.push(Some(chrs));
                }
            }
        }
    }
    if out.iter().all(Option::is_none) {
        Ok(None)
    } else {
        Ok(Some(out))
    }
}

/// Recycles `data` to `target_len` elements (preserving its atomic/list storage kind).
///
/// # Arguments
/// * `data` - Input vector [`RVal`].
/// * `target_len` - Desired output length.
/// * `byrow` - When `Some((nr, nc))`, fills row-by-row instead of column-major.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Recycled [`RVal`] without `dim` attached yet.
///
/// # Errors
/// Propagates coercion errors.
pub(super) fn recycle_storage(
    data: &RVal,
    target_len: usize,
    byrow: Option<(usize, usize)>,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    if u64::try_from(target_len).unwrap_or(u64::MAX) > CompactSeqDesc::MAX_MATERIALIZE_LEN {
        return Err(rt_err("too many elements specified"));
    }
    let src_len = usize::try_from(data.r_len_u64()).unwrap_or(0);
    if src_len == 0 && target_len > 0 {
        return Ok(RVal::lgl_vec(vec![RLogical::Na; target_len]));
    }
    if src_len > 0 && target_len > 0 && target_len.checked_rem(src_len).unwrap_or(0) != 0 {
        warns.push("data length is not a sub-multiple or multiple of the number of rows");
    }
    let map_idx = |col_major_pos: usize| -> usize {
        if let Some((nr, nc)) = byrow {
            let r = col_major_pos.checked_rem(nr).unwrap_or(0);
            let c = col_major_pos.checked_div(nr).unwrap_or(0);
            return r
                .saturating_mul(nc)
                .saturating_add(c)
                .checked_rem(src_len)
                .unwrap_or(0);
        }
        col_major_pos.checked_rem(src_len).unwrap_or(0)
    };

    match rank_of(data)? {
        CoerceRank::Null | CoerceRank::Logical => {
            let v = to_lgl_vec(data).unwrap_or_default();
            Ok(RVal::lgl_vec(
                (0..target_len)
                    .map(|i| v.get(map_idx(i)).copied().unwrap_or(RLogical::Na))
                    .collect(),
            ))
        }
        CoerceRank::Raw => {
            let v = to_raw_vec(data, warns).unwrap_or_default();
            Ok(RVal::raw_vec(
                (0..target_len)
                    .map(|i| v.get(map_idx(i)).copied().unwrap_or(0))
                    .collect(),
            ))
        }
        CoerceRank::Integer => {
            let v = to_int_vec(data, warns)?;
            Ok(RVal::int_vec(
                (0..target_len)
                    .map(|i| v.get(map_idx(i)).copied().unwrap_or(RInteger::NA))
                    .collect(),
            ))
        }
        CoerceRank::Double => {
            let v = to_dbl_vec(data, warns).unwrap_or_default();
            Ok(RVal::dbl_vec(
                (0..target_len)
                    .map(|i| v.get(map_idx(i)).copied().unwrap_or(RDouble::NA))
                    .collect(),
            ))
        }
        CoerceRank::Complex => {
            let v = to_cplx_vec(data, warns).unwrap_or_default();
            Ok(RVal::cplx_vec(
                (0..target_len)
                    .map(|i| v.get(map_idx(i)).copied().unwrap_or(RComplex::NA))
                    .collect(),
            ))
        }
        CoerceRank::Character => {
            let v = to_chr_vec(data).unwrap_or_default();
            Ok(RVal::chr_vec(
                (0..target_len)
                    .map(|i| v.get(map_idx(i)).cloned().flatten())
                    .collect(),
            ))
        }
        CoerceRank::List | CoerceRank::Expression => {
            let v = to_list_elems(data).unwrap_or_default();
            Ok(RVal::list_with_names(
                (0..target_len)
                    .map(|i| v.get(map_idx(i)).cloned().unwrap_or(RVal::Null))
                    .collect(),
                None,
            ))
        }
    }
}

/// Computes `(nrow, ncol)` from `data_len` and optional `(nrow_opt, ncol_opt)` arguments.
///
/// # Arguments
/// * `data_len` - Length of `data`.
/// * `nrow_opt` - Optional explicit `nrow`.
/// * `ncol_opt` - Optional explicit `ncol`.
///
/// # Returns
/// Resolved `(nrow, ncol)` pair.
#[must_use]
fn resolve_matrix_dims(
    data_len: usize,
    nrow_opt: Option<usize>,
    ncol_opt: Option<usize>,
) -> (usize, usize) {
    match (nrow_opt, ncol_opt) {
        (Some(r), Some(c)) => (r, c),
        (Some(r), None) => {
            let c = if r == 0 {
                0
            } else {
                data_len
                    .saturating_add(r.saturating_sub(1))
                    .checked_div(r)
                    .unwrap_or(1)
                    .max(1)
            };
            (r, c)
        }
        (None, Some(c)) => {
            let r = if c == 0 {
                0
            } else {
                data_len
                    .saturating_add(c.saturating_sub(1))
                    .checked_div(c)
                    .unwrap_or(1)
                    .max(1)
            };
            (r, c)
        }
        (None, None) => (data_len, 1),
    }
}

/// Evaluates `matrix(data, nrow, ncol, byrow, dimnames)` reusing `data` in place when eligible.
///
/// # Arguments
/// * `data` - Owned source vector.
/// * `nrow_opt` - Optional `nrow`.
/// * `ncol_opt` - Optional `ncol`.
/// * `byrow` - Row-major fill flag.
/// * `dimnames` - Optional `dimnames` list.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// 2-D matrix [`RVal`].
///
/// # Errors
/// Propagates negative/overflowing dimension or `dimnames` errors.
pub fn eval_matrix_owned(
    mut data: RVal,
    nrow_opt: Option<usize>,
    ncol_opt: Option<usize>,
    byrow: bool,
    dimnames: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let data_len = usize::try_from(data.r_len_u64()).unwrap_or(0);
    let (nr, nc) = resolve_matrix_dims(data_len, nrow_opt, ncol_opt);
    let dims = vec![nr, nc];
    let dn = parse_dimnames_arg(dimnames, &dims)?;
    let total = nr
        .checked_mul(nc)
        .ok_or_else(|| rt_err("too many elements specified"))?;
    if !byrow
        && data_len == total
        && matches!(
            &data,
            RVal::Atomic(vb) if matches!(vb.storage, AtomicStorage::Double(_))
        )
    {
        let mut dummy_cow: u64 = 0;
        let _ = data.attrs_mut(&mut dummy_cow).map(|attrs| {
            attrs.names = None;
            attrs.class = None;
            attrs.custom.clear();
            attrs.dim = Some(dims);
            attrs.dimnames = dn;
        });
        return Ok(data);
    }
    let mut res = recycle_storage(&data, total, byrow.then_some((nr, nc)), warns)?;
    let mut dummy_cow: u64 = 0;
    let _ = res.attrs_mut(&mut dummy_cow).map(|attrs| {
        attrs.dim = Some(dims);
        attrs.dimnames = dn;
    });
    Ok(res)
}

/// Evaluates `matrix(data = NA, nrow = 1, ncol = 1, byrow = FALSE, dimnames = NULL)`.
///
/// # Arguments
/// * `data` - Source vector (`NA` by default).
/// * `nrow_opt` - Optional `nrow`.
/// * `ncol_opt` - Optional `ncol`.
/// * `byrow` - Row-major fill flag.
/// * `dimnames` - Optional `dimnames` list.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// 2-D matrix [`RVal`].
///
/// # Errors
/// Propagates negative dimension or `dimnames` errors.
pub fn eval_matrix(
    data: &RVal,
    nrow_opt: Option<usize>,
    ncol_opt: Option<usize>,
    byrow: bool,
    dimnames: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    eval_matrix_owned(data.clone(), nrow_opt, ncol_opt, byrow, dimnames, warns)
}

/// Evaluates `array(data = NA, dim = length(data), dimnames = NULL)`.
///
/// # Arguments
/// * `data` - Source vector.
/// * `dims` - Dimension extents (`>= 1` axis).
/// * `dimnames` - Optional `dimnames` list.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// N-D array [`RVal`].
///
/// # Errors
/// Propagates empty/overflowing `dim` or invalid `dimnames` errors.
pub fn eval_array(
    data: &RVal,
    dims: Vec<usize>,
    dimnames: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    if dims.is_empty() {
        return Err(rt_err("'dims' cannot be of length 0"));
    }
    let dn = parse_dimnames_arg(dimnames, &dims)?;
    let mut total: usize = 1;
    for &d in &dims {
        total = total
            .checked_mul(d)
            .ok_or_else(|| rt_err("negative or overflowing extents to array"))?;
    }
    let mut res = recycle_storage(data, total, None, warns)?;
    let mut dummy_cow: u64 = 0;
    let _ = res.attrs_mut(&mut dummy_cow).map(|attrs| {
        attrs.dim = Some(dims);
        attrs.dimnames = dn;
    });
    Ok(res)
}

/// Evaluates `t(x)` (matrix transpose, promoting 1-D vector of length `n` to `1 x n`).
///
/// # Arguments
/// * `val` - Matrix or 1-D vector [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Transposed 2-D matrix [`RVal`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `val` has rank >= 3 or is non-vector.
pub fn eval_transpose(val: &RVal, warns: &mut Vec<&'static str>) -> RookResult<RVal> {
    if is_sparse_s4(val) {
        return default_domain_ports().stats.sparse_transpose(val);
    }
    if let Some(dims) = val.attrs().and_then(|a| a.dim.as_ref())
        && dims.len() != 2
    {
        return Err(rt_err("argument is not a matrix"));
    }
    if val.attrs().and_then(|a| a.dim.as_ref()).is_some() {
        eval_aperm(val, &[2, 1], warns)
    } else {
        let n = usize::try_from(val.r_len_u64()).unwrap_or(0);
        let mut m = recycle_storage(val, n, None, warns)?;
        let mut cow: u64 = 0;
        let _ = m.attrs_mut(&mut cow).map(|attrs| {
            attrs.dim = Some(vec![1, n]);
            if let Some(nms) = val.attrs().and_then(|a| a.names.clone()) {
                attrs.dimnames = Some(vec![None, Some(nms)]);
            }
        });
        Ok(m)
    }
}

/// Evaluates `aperm(a, perm)` generalized N-D array axis permutation.
///
/// # Arguments
/// * `arr` - Input array [`RVal`].
/// * `perm` - 1-based permutation of `1..=rank` (empty defaults to `rank..=1`).
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Permuted array [`RVal`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `arr` has no `dim` or `perm` is not a valid permutation.
pub fn eval_aperm(arr: &RVal, perm: &[usize], warns: &mut Vec<&'static str>) -> RookResult<RVal> {
    let Some(dims) = arr.attrs().and_then(|a| a.dim.clone()) else {
        return Err(rt_err("'a' must be an array"));
    };
    let rank = dims.len();
    let p_zero = validate_aperm_axes(perm, rank)?;

    let out_dims: Vec<usize> = p_zero
        .iter()
        .map(|&ax| dims.get(ax).copied().unwrap_or(0))
        .collect();
    let mut src_strides = Vec::with_capacity(rank);
    let mut st: usize = 1;
    for &d in &dims {
        src_strides.push(st);
        st = st.saturating_mul(d);
    }
    let total: usize = out_dims
        .iter()
        .copied()
        .fold(1_usize, usize::saturating_mul);
    let mut gather_indices = Vec::with_capacity(total);
    for lin in 0..total {
        let mut rem = lin;
        let mut src_off: usize = 0;
        for (out_ax, &src_ax) in p_zero.iter().enumerate() {
            let ext = out_dims.get(out_ax).copied().unwrap_or(1).max(1);
            let c = rem.checked_rem(ext).unwrap_or(0);
            rem = rem.checked_div(ext).unwrap_or(0);
            src_off = src_off
                .saturating_add(c.saturating_mul(src_strides.get(src_ax).copied().unwrap_or(1)));
        }
        let i32_one = i32::try_from(src_off.saturating_add(1)).unwrap_or(1);
        gather_indices.push(RInteger::from_finite_i32(i32_one).unwrap_or(RInteger::NA));
    }

    let mut flat = arr.clone();
    let mut cow: u64 = 0;
    let _ = flat.attrs_mut(&mut cow).map(|at| {
        at.dim = None;
        at.dimnames = None;
        at.names = None;
    });
    let mut permuted =
        crate::subset::eval_subset_single(&flat, &[RVal::int_vec(gather_indices)], false, warns)?;
    let new_dn = arr.attrs().and_then(|a| a.dimnames.as_ref()).map(|dn| {
        p_zero
            .iter()
            .map(|&ax| dn.get(ax).cloned().flatten())
            .collect()
    });
    let _ = permuted.attrs_mut(&mut cow).map(|out_at| {
        out_at.dim = Some(out_dims);
        out_at.dimnames = new_dn;
    });
    Ok(permuted)
}

/// Validates and converts 1-based `perm` into 0-based axis permutation indices.
///
/// # Arguments
/// * `perm` - Caller-supplied 1-based axis slice (empty defaults to reversed axes).
/// * `rank` - Array rank.
///
/// # Returns
/// Validated 0-based axis indices.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on wrong length, out-of-range, or duplicate axes.
fn validate_aperm_axes(perm: &[usize], rank: usize) -> RookResult<Vec<usize>> {
    if perm.is_empty() {
        return Ok((0..rank).rev().collect());
    }
    if perm.len() != rank {
        return Err(rt_err("'perm' is of wrong length"));
    }
    let mut seen = vec![false; rank];
    let mut out = Vec::with_capacity(rank);
    for &p1 in perm {
        let zb = p1
            .checked_sub(1)
            .filter(|&z| z < rank)
            .ok_or_else(|| rt_err("value out of range in 'perm'"))?;
        if seen.get(zb).copied().unwrap_or(true) {
            return Err(rt_err("invalid 'perm' argument"));
        }
        let _ = seen.get_mut(zb).map(|s| *s = true);
        out.push(zb);
    }
    Ok(out)
}

/// Evaluates `drop(x)`, stripping dimensions of extent `1`.
///
/// # Arguments
/// * `val` - Input [`RVal`].
///
/// # Returns
/// Dimension-dropped [`RVal`].
#[must_use]
pub fn eval_drop(val: &RVal) -> RVal {
    let Some(dims) = val.attrs().and_then(|a| a.dim.clone()) else {
        return val.clone();
    };
    let kept: Vec<(usize, usize)> = dims
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, d)| *d != 1)
        .collect();
    let mut out = val.clone();
    let mut cow: u64 = 0;
    let _ = out.attrs_mut(&mut cow).map(|at| {
        if kept.len() <= 1 {
            let names = kept.first().and_then(|(ax, _)| {
                at.dimnames
                    .as_ref()
                    .and_then(|dn| dn.get(*ax))
                    .cloned()
                    .flatten()
            });
            at.dim = None;
            at.dimnames = None;
            at.names = names;
        } else {
            at.dim = Some(kept.iter().map(|(_, d)| *d).collect());
            if let Some(dn) = &at.dimnames {
                at.dimnames = Some(
                    kept.iter()
                        .map(|(ax, _)| dn.get(*ax).cloned().flatten())
                        .collect(),
                );
            }
        }
    });
    out
}
