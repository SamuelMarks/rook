// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Column-major matrices, N-D arrays, margin reductions, and `BLAS`/`LAPACK` linear algebra (`rook-eval::arrays`).
//!
//! Bridges `rook-eval` vector values to `rook-rt::linalg` (`DenseMatrix`, `matmul`, `crossprod`,
//! `tcrossprod`, `solve`, `invert`, `det`, `backsolve`, `chol`, `qr`, `eigen_symmetric`, `svd`).

use crate::coerce::{
    CoerceRank, combine_c, rank_of, to_chr_vec, to_cplx_vec, to_dbl_vec, to_int_vec, to_lgl_vec,
    to_list_elems, to_raw_vec,
};
use crate::value::{AtomicStorage, ListBox, RAttrs, RVal, VecBox, rt_err};
use rook_core::{RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_rt::linalg::{self, DenseMatrix, EigenSymmetric, QrDecomposition, SvdDecomposition};
use std::collections::BTreeMap;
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
pub fn dense_to_rval(
    mat: &DenseMatrix,
    dimnames: Option<Vec<Option<Vec<Option<String>>>>>,
) -> RVal {
    let data = mat.data.iter().copied().map(RDouble::from_f64).collect();
    let clean_dn = dimnames.filter(|dn| dn.iter().any(Option::is_some));
    RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(data),
        attrs: RAttrs {
            dim: Some(vec![mat.rows, mat.cols]),
            dimnames: clean_dn,
            ..RAttrs::default()
        },
    }))
}

/// Converts a 2-D [`RVal`] into a [`DenseMatrix`] (treating 1-D vector of length `n` as `n x 1`).
///
/// # Arguments
/// * `val` - Input matrix or vector [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// [`DenseMatrix`] with raw `f64` bits (preserving `NA_real_` bit patterns!).
///
/// # Errors
/// Propagates coercion or dimension errors.
pub fn rval_to_dense(val: &RVal, warns: &mut Vec<&'static str>) -> RookResult<DenseMatrix> {
    let dbls = to_dbl_vec(val, warns)?;
    let raw_f64: Vec<f64> = dbls.into_iter().map(RDouble::to_f64).collect();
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

/// Parses optional `dimnames` `list` argument into `Vec<Option<Vec<Option<String>>>>`.
///
/// # Arguments
/// * `dn_val` - `NULL` or `list` of length `dims.len()`.
/// * `dims` - Target dimension extents.
///
/// # Returns
/// Validated `Option<Vec<Option<Vec<Option<String>>>>>`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `dn_val` is not a list or axis lengths mismatch.
pub fn parse_dimnames_arg(
    dn_val: &RVal,
    dims: &[usize],
) -> RookResult<Option<crate::value::DimNamesList>> {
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
fn recycle_storage(
    data: &RVal,
    target_len: usize,
    byrow: Option<(usize, usize)>,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    if u64::try_from(target_len).unwrap_or(u64::MAX) > rook_rt::CompactSeqDesc::MAX_MATERIALIZE_LEN
    {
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
            let out = (0..target_len)
                .map(|i| v.get(map_idx(i)).copied().unwrap_or(RLogical::Na))
                .collect();
            Ok(RVal::lgl_vec(out))
        }
        CoerceRank::Raw => {
            let v = to_raw_vec(data, warns).unwrap_or_default();
            let out = (0..target_len)
                .map(|i| v.get(map_idx(i)).copied().unwrap_or(0))
                .collect();
            Ok(RVal::raw_vec(out))
        }
        CoerceRank::Integer => {
            let v = to_int_vec(data, warns)?;
            let out = (0..target_len)
                .map(|i| v.get(map_idx(i)).copied().unwrap_or(RInteger::NA))
                .collect();
            Ok(RVal::int_vec(out))
        }
        CoerceRank::Double => {
            let v = to_dbl_vec(data, warns).unwrap_or_default();
            let out = (0..target_len)
                .map(|i| v.get(map_idx(i)).copied().unwrap_or(RDouble::NA))
                .collect();
            Ok(RVal::dbl_vec(out))
        }
        CoerceRank::Complex => {
            let v = to_cplx_vec(data, warns).unwrap_or_default();
            let out = (0..target_len)
                .map(|i| {
                    v.get(map_idx(i))
                        .copied()
                        .unwrap_or(rook_core::RComplex::NA)
                })
                .collect();
            Ok(RVal::cplx_vec(out))
        }
        CoerceRank::Character => {
            let v = to_chr_vec(data).unwrap_or_default();
            let out = (0..target_len)
                .map(|i| v.get(map_idx(i)).cloned().flatten())
                .collect();
            Ok(RVal::chr_vec(out))
        }
        CoerceRank::List | CoerceRank::Expression => {
            let v = to_list_elems(data).unwrap_or_default();
            let out = (0..target_len)
                .map(|i| v.get(map_idx(i)).cloned().unwrap_or(RVal::Null))
                .collect();
            Ok(RVal::list_with_names(out, None))
        }
    }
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
    let data_len = usize::try_from(data.r_len_u64()).unwrap_or(0);
    let (nr, nc) = match (nrow_opt, ncol_opt) {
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
    };
    let dims = vec![nr, nc];
    let dn = parse_dimnames_arg(dimnames, &dims)?;
    let total = nr
        .checked_mul(nc)
        .ok_or_else(|| rt_err("too many elements specified"))?;
    let mut res = recycle_storage(data, total, byrow.then_some((nr, nc)), warns)?;
    let mut dummy_cow: u64 = 0;
    let _ = res.attrs_mut(&mut dummy_cow).map(|attrs| {
        attrs.dim = Some(dims);
        attrs.dimnames = dn;
    });
    Ok(res)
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
    let p_zero: Vec<usize> = if perm.is_empty() {
        (0..rank).rev().collect()
    } else {
        if perm.len() != rank {
            return Err(rt_err("'perm' is of wrong length"));
        }
        let mut seen = vec![false; rank];
        let mut v = Vec::with_capacity(rank);
        for &p1 in perm {
            let zb = p1
                .checked_sub(1)
                .filter(|&z| z < rank)
                .ok_or_else(|| rt_err("value out of range in 'perm'"))?;
            if seen.get(zb).copied().unwrap_or(true) {
                return Err(rt_err("invalid 'perm' argument"));
            }
            let _ = seen.get_mut(zb).map(|s| *s = true);
            v.push(zb);
        }
        v
    };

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

/// Evaluates `cbind(...)` or `rbind(...)` (`by_cols = true` for `cbind`).
///
/// # Arguments
/// * `args` - `(optional_tag, value)` pairs.
/// * `by_cols` - `true` for `cbind`, `false` for `rbind`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Bound 2-D matrix [`RVal`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on mismatched matrix extents.
pub fn eval_cbind_rbind(
    args: &[(Option<String>, RVal)],
    by_cols: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let non_null: Vec<&(Option<String>, RVal)> = args
        .iter()
        .filter(|(_, v)| !matches!(v, RVal::Null))
        .collect();
    if non_null.is_empty() {
        return Ok(RVal::Null);
    }

    let mut common_len: Option<usize> = None;
    for (_, v) in &non_null {
        if let Some(dims) = v.attrs().and_then(|a| a.dim.as_ref())
            && dims.len() == 2
        {
            let ext = if by_cols {
                dims.first().copied().unwrap_or(0)
            } else {
                dims.get(1).copied().unwrap_or(0)
            };
            if let Some(prev) = common_len
                && prev != ext
            {
                return Err(rt_err("number of rows/columns of matrices must match"));
            }
            common_len = Some(ext);
        }
    }
    let fixed_ext = common_len.unwrap_or_else(|| {
        non_null
            .iter()
            .map(|(_, v)| usize::try_from(v.r_len_u64()).unwrap_or(0))
            .max()
            .unwrap_or(0)
    });

    if !by_cols {
        let mut transposed_args = Vec::with_capacity(non_null.len());
        for (tag, v) in non_null {
            let tv = if v.attrs().and_then(|a| a.dim.as_ref()).is_some() {
                eval_transpose(v, warns)?
            } else {
                recycle_storage(v, fixed_ext, None, warns)?
            };
            transposed_args.push((tag.clone(), tv));
        }
        return eval_cbind_rbind(&transposed_args, true, warns)
            .and_then(|cb| eval_transpose(&cb, warns));
    }

    let mut col_pieces: Vec<(Option<String>, RVal)> = Vec::new();
    let mut col_names: Vec<Option<String>> = Vec::new();
    let mut any_col_name = false;
    let mut total_cols: usize = 0;
    for (tag, v) in non_null {
        if let Some(dims) = v.attrs().and_then(|a| a.dim.as_ref())
            && dims.len() == 2
        {
            let nc = dims.get(1).copied().unwrap_or(0);
            total_cols = total_cols.saturating_add(nc);
            if let Some(Some(cns)) = v.attrs().and_then(|a| a.dimnames.as_ref()?.get(1)) {
                any_col_name = true;
                col_names.extend(cns.iter().cloned());
            } else {
                col_names.extend(vec![Some(String::new()); nc]);
            }
            let mut stripped = v.clone();
            let mut cow: u64 = 0;
            let _ = stripped.attrs_mut(&mut cow).map(|at| {
                at.dim = None;
                at.dimnames = None;
                at.names = None;
            });
            col_pieces.push((None, stripped));
        } else {
            total_cols = total_cols.saturating_add(1);
            if let Some(t) = tag
                && !t.is_empty()
            {
                any_col_name = true;
                col_names.push(Some(t.clone()));
            } else {
                col_names.push(Some(String::new()));
            }
            col_pieces.push((None, recycle_storage(v, fixed_ext, None, warns)?));
        }
    }

    let mut combined = combine_c(&col_pieces, warns)?;
    let mut cow: u64 = 0;
    let _ = combined.attrs_mut(&mut cow).map(|at| {
        at.names = None;
        at.dim = Some(vec![fixed_ext, total_cols]);
        if any_col_name {
            at.dimnames = Some(vec![None, Some(col_names)]);
        }
    });
    Ok(combined)
}

/// Evaluates `%*%` with R's exact 1-D vector-to-matrix promotion and `dimnames` propagation.
///
/// # Arguments
/// * `lhs` - Left matrix or 1-D vector.
/// * `rhs` - Right matrix or 1-D vector.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// 2-D matrix product [`RVal`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] (`"non-conformable arguments"`) on mismatched inner dimensions.
pub fn eval_matmul_r(lhs: &RVal, rhs: &RVal, warns: &mut Vec<&'static str>) -> RookResult<RVal> {
    let l_data: Vec<f64> = to_dbl_vec(lhs, warns)?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    let r_data: Vec<f64> = to_dbl_vec(rhs, warns)?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    let l_dim = lhs.attrs().and_then(|a| a.dim.as_ref());
    let r_dim = rhs.attrs().and_then(|a| a.dim.as_ref());

    let (nr, kl, kc, nc) = match (l_dim, r_dim) {
        (Some(d1), Some(d2)) if d1.len() == 2 && d2.len() == 2 => (
            d1.first().copied().unwrap_or(0),
            d1.get(1).copied().unwrap_or(0),
            d2.first().copied().unwrap_or(0),
            d2.get(1).copied().unwrap_or(0),
        ),
        (None, Some(d2)) if d2.len() == 2 => {
            let r2 = d2.first().copied().unwrap_or(0);
            let c2 = d2.get(1).copied().unwrap_or(0);
            if l_data.len() == r2 {
                (1, l_data.len(), r2, c2)
            } else if r2 == 1 {
                (l_data.len(), 1, 1, c2)
            } else {
                return Err(rt_err("non-conformable arguments"));
            }
        }
        (Some(d1), None) if d1.len() == 2 => {
            let r1 = d1.first().copied().unwrap_or(0);
            let c1 = d1.get(1).copied().unwrap_or(0);
            if c1 == r_data.len() {
                (r1, c1, r_data.len(), 1)
            } else if c1 == 1 {
                (r1, 1, 1, r_data.len())
            } else {
                return Err(rt_err("non-conformable arguments"));
            }
        }
        (None, None) => (1, l_data.len(), r_data.len(), 1),
        _ => return Err(rt_err("non-conformable arguments")),
    };
    let lm = DenseMatrix::new(nr, kl, l_data)?;
    let rm = DenseMatrix::new(kc, nc, r_data)?;
    let prod = linalg::matmul(&lm, &rm)?;
    let row_dn = if l_dim.is_some() {
        lhs.attrs()
            .and_then(|a| a.dimnames.as_ref())
            .and_then(|dn| dn.first())
            .cloned()
            .flatten()
    } else {
        None
    };
    let col_dn = if r_dim.is_some() {
        rhs.attrs()
            .and_then(|a| a.dimnames.as_ref())
            .and_then(|dn| dn.get(1))
            .cloned()
            .flatten()
    } else {
        None
    };
    Ok(dense_to_rval(&prod, Some(vec![row_dn, col_dn])))
}

/// Evaluates `crossprod(x, y)` or `tcrossprod(x, y)` (`is_tcross = true`).
///
/// # Arguments
/// * `x` - First matrix or vector.
/// * `y_opt` - Optional second matrix or vector (`None` uses `x`).
/// * `is_tcross` - `true` for `tcrossprod(x, y) = x %*% t(y)`, `false` for `t(x) %*% y`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// 2-D product matrix [`RVal`].
///
/// # Errors
/// Propagates non-conformable dimension errors.
pub fn eval_crossprod_r(
    x: &RVal,
    y_opt: Option<&RVal>,
    is_tcross: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    if let Some(y) = y_opt {
        return if is_tcross {
            let ty = if y.attrs().and_then(|a| a.dim.as_ref()).is_some() {
                eval_transpose(y, warns)?
            } else {
                let n = usize::try_from(y.r_len_u64()).unwrap_or(0);
                eval_matrix(y, Some(1), Some(n), false, &RVal::Null, warns)?
            };
            eval_matmul_r(x, &ty, warns)
        } else {
            let tx = eval_transpose(x, warns)?;
            eval_matmul_r(&tx, y, warns)
        };
    }
    let dm = rval_to_dense(x, warns)?;
    let prod = if is_tcross {
        linalg::tcrossprod(&dm, &dm)
    } else {
        linalg::crossprod(&dm, &dm)
    }
    .unwrap_or(dm);
    let axis_dn = if is_tcross {
        x.attrs()
            .and_then(|a| a.dimnames.as_ref())
            .and_then(|dn| dn.first())
            .cloned()
            .flatten()
    } else {
        x.attrs()
            .and_then(|a| a.dimnames.as_ref())
            .and_then(|dn| dn.get(1))
            .cloned()
            .flatten()
    };
    Ok(dense_to_rval(&prod, Some(vec![axis_dn.clone(), axis_dn])))
}

/// Evaluates Kronecker product `X %x% Y` (`kronecker(X, Y)`).
///
/// # Arguments
/// * `x` - Left matrix/vector.
/// * `y` - Right matrix/vector.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Block Kronecker product [`RVal`].
///
/// # Errors
/// Propagates numeric coercion errors.
pub fn eval_kronecker(x: &RVal, y: &RVal, warns: &mut Vec<&'static str>) -> RookResult<RVal> {
    let mx = rval_to_dense(x, warns)?;
    let my = rval_to_dense(y, warns)?;
    let nr = mx.rows.saturating_mul(my.rows);
    let nc = mx.cols.saturating_mul(my.cols);
    let mut out = DenseMatrix::zeros(nr, nc);
    for cx in 0..mx.cols {
        for rx in 0..mx.rows {
            let xv = mx.get(rx, cx);
            for cy in 0..my.cols {
                for ry in 0..my.rows {
                    out.set(
                        rx.saturating_mul(my.rows).saturating_add(ry),
                        cx.saturating_mul(my.cols).saturating_add(cy),
                        xv * my.get(ry, cy),
                    );
                }
            }
        }
    }
    if x.attrs().and_then(|a| a.dim.as_ref()).is_none()
        && y.attrs().and_then(|a| a.dim.as_ref()).is_none()
    {
        return Ok(RVal::dbl_vec(
            out.data.into_iter().map(RDouble::from_f64).collect(),
        ));
    }
    Ok(dense_to_rval(&out, None))
}

/// Evaluates `rowSums`, `colSums`, `rowMeans`, or `colMeans` on a 2-D matrix.
///
/// # Arguments
/// * `mat_val` - 2-D matrix [`RVal`].
/// * `by_row` - `true` for `rowSums`/`rowMeans`, `false` for `colSums`/`colMeans`.
/// * `is_mean` - `true` for `*Means`, `false` for `*Sums`.
/// * `na_rm` - Whether to ignore `NA`/`NaN`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// 1-D `double` vector of row/column reductions.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `mat_val` does not have 2-D `dim`.
pub fn eval_row_col_stat(
    mat_val: &RVal,
    by_row: bool,
    is_mean: bool,
    na_rm: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let Some(dims) = mat_val.attrs().and_then(|a| a.dim.as_ref()) else {
        return Err(rt_err("'x' must be an array of at least two dimensions"));
    };
    if dims.len() < 2 {
        return Err(rt_err("'x' must be an array of at least two dimensions"));
    }
    let nr = dims.first().copied().unwrap_or(0);
    let nc = dims.get(1).copied().unwrap_or(0);
    let dbls = to_dbl_vec(mat_val, warns)?;

    let outer = if by_row { nr } else { nc };
    let inner = if by_row { nc } else { nr };
    let mut out = Vec::with_capacity(outer);
    for o in 0..outer {
        let mut sum = RDouble::ZERO;
        let mut count: usize = 0;
        let mut hit_na: Option<RDouble> = None;
        for k in 0..inner {
            let idx = if by_row {
                k.saturating_mul(nr).saturating_add(o)
            } else {
                o.saturating_mul(nr).saturating_add(k)
            };
            let cell = dbls.get(idx).copied().unwrap_or(RDouble::NA);
            if cell.is_na_or_nan() {
                if !na_rm && hit_na.is_none() {
                    hit_na = Some(cell);
                }
            } else {
                sum = RDouble::from_f64(sum.to_f64() + cell.to_f64());
                count = count.saturating_add(1);
            }
        }
        if let Some(na_v) = hit_na {
            out.push(na_v);
        } else if is_mean {
            if count == 0 {
                out.push(RDouble::NAN);
            } else {
                let denom = count.to_string().parse::<f64>().unwrap_or(1.0);
                out.push(RDouble::from_f64(sum.to_f64() / denom));
            }
        } else {
            out.push(sum);
        }
    }
    let names = mat_val
        .attrs()
        .and_then(|a| a.dimnames.as_ref())
        .and_then(|dn| dn.get(usize::from(!by_row)))
        .cloned()
        .flatten();
    Ok(RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(out),
        attrs: RAttrs {
            names,
            ..RAttrs::default()
        },
    })))
}

/// Evaluates `diag(x, nrow, ncol)`.
///
/// # Arguments
/// * `x` - Matrix, scalar size, or diagonal vector.
/// * `nrow_opt` - Optional explicit `nrow`.
/// * `ncol_opt` - Optional explicit `ncol`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Extracted diagonal vector (for 2-D matrix input) or constructed diagonal matrix.
///
/// # Errors
/// Propagates coercion errors.
pub fn eval_diag(
    x: &RVal,
    nrow_opt: Option<usize>,
    ncol_opt: Option<usize>,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    if nrow_opt.is_none()
        && ncol_opt.is_none()
        && let Some(dims) = x.attrs().and_then(|a| a.dim.as_ref())
        && dims.len() == 2
    {
        let nr = dims.first().copied().unwrap_or(0);
        let nc = dims.get(1).copied().unwrap_or(0);
        let k = nr.min(nc);
        let mut flat = x.clone();
        let mut cow: u64 = 0;
        let _ = flat.attrs_mut(&mut cow).map(|at| {
            at.dim = None;
            at.dimnames = None;
            at.names = None;
        });
        let diag_idx: Vec<RInteger> = (0..k)
            .map(|i| {
                let pos1 = i.saturating_mul(nr).saturating_add(i).saturating_add(1);
                RInteger::from_finite_i32(i32::try_from(pos1).unwrap_or(1)).unwrap_or(RInteger::NA)
            })
            .collect();
        return crate::subset::eval_subset_single(&flat, &[RVal::int_vec(diag_idx)], false, warns);
    }

    let dbls = to_dbl_vec(x, warns)?;
    if dbls.len() == 1 && nrow_opt.is_none() && ncol_opt.is_none() {
        let sz_f = dbls.first().map_or(0.0, |d| d.to_f64().trunc());
        let n = format!("{sz_f:.0}").parse::<usize>().unwrap_or(0);
        return Ok(dense_to_rval(&DenseMatrix::identity(n), None));
    }
    let nr = nrow_opt.unwrap_or(dbls.len());
    let nc = ncol_opt.unwrap_or(nr);
    let mut dm = DenseMatrix::zeros(nr, nc);
    let k = nr.min(nc);
    if !dbls.is_empty() {
        for i in 0..k {
            let v = dbls
                .get(i.checked_rem(dbls.len()).unwrap_or(0))
                .copied()
                .map_or(0.0, RDouble::to_f64);
            dm.set(i, i, v);
        }
    }
    Ok(dense_to_rval(&dm, None))
}

/// Evaluates `upper.tri(x, diag)` or `lower.tri(x, diag)`.
///
/// # Arguments
/// * `x` - 2-D matrix [`RVal`].
/// * `is_upper` - `true` for `upper.tri`, `false` for `lower.tri`.
/// * `include_diag` - `diag` flag.
///
/// # Returns
/// Logical matrix [`RVal`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `x` is not 2-D.
pub fn eval_tri_mask(x: &RVal, is_upper: bool, include_diag: bool) -> RookResult<RVal> {
    let Some(dims) = x.attrs().and_then(|a| a.dim.as_ref()) else {
        return Err(rt_err("'x' must be a matrix"));
    };
    if dims.len() != 2 {
        return Err(rt_err("'x' must be a matrix"));
    }
    let nr = dims.first().copied().unwrap_or(0);
    let nc = dims.get(1).copied().unwrap_or(0);
    let mut out = Vec::with_capacity(nr.saturating_mul(nc));
    for c in 0..nc {
        for r in 0..nr {
            let cond = if is_upper {
                if include_diag { r <= c } else { r < c }
            } else if include_diag {
                r >= c
            } else {
                r > c
            };
            out.push(RLogical::from_bool(cond));
        }
    }
    Ok(RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Logical(out),
        attrs: RAttrs {
            dim: Some(vec![nr, nc]),
            ..RAttrs::default()
        },
    })))
}

/// Evaluates `solve(a, b)` (matrix inverse when `b_opt` is `None`, linear system otherwise).
///
/// # Arguments
/// * `a` - Square coefficient matrix.
/// * `b_opt` - Optional RHS vector or matrix.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Solution vector (when `b` is a 1-D vector) or 2-D matrix.
///
/// # Errors
/// Propagates singular, non-square, or `NA`/`Inf` errors from `rook-rt::linalg`.
pub fn eval_solve_r(
    a: &RVal,
    b_opt: Option<&RVal>,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let ma = rval_to_dense(a, warns)?;
    let Some(b) = b_opt else {
        let inv = linalg::invert(&ma)?;
        return Ok(dense_to_rval(&inv, None));
    };
    let mb = rval_to_dense(b, warns)?;
    let sol = linalg::solve(&ma, &mb)?;
    if b.attrs().and_then(|at| at.dim.as_ref()).is_none() {
        return Ok(RVal::dbl_vec(
            sol.data.into_iter().map(RDouble::from_f64).collect(),
        ));
    }
    Ok(dense_to_rval(&sol, None))
}

/// Evaluates `det(x)` determinant (`0.0` on singular matrices).
///
/// # Arguments
/// * `x` - Square numeric matrix.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Scalar `double` determinant.
///
/// # Errors
/// Propagates non-square or `NA`/`Inf` errors.
pub fn eval_det_r(x: &RVal, warns: &mut Vec<&'static str>) -> RookResult<RVal> {
    let m = rval_to_dense(x, warns)?;
    let d = linalg::det(&m)?;
    Ok(RVal::scalar_dbl(RDouble::from_f64(d)))
}

/// Evaluates `backsolve(r, x)` upper-triangular linear solve.
///
/// # Arguments
/// * `r` - Upper-triangular matrix.
/// * `x` - RHS vector.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Solution `double` vector.
///
/// # Errors
/// Propagates zero-diagonal or non-conformable errors.
pub fn eval_backsolve_r(r: &RVal, x: &RVal, warns: &mut Vec<&'static str>) -> RookResult<RVal> {
    let mr = rval_to_dense(r, warns)?;
    let rhs_f: Vec<f64> = to_dbl_vec(x, warns)?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    let sol = linalg::backsolve(&mr, &rhs_f)?;
    Ok(RVal::dbl_vec(
        sol.into_iter().map(RDouble::from_f64).collect(),
    ))
}

/// Evaluates `chol(x)` upper-triangular Cholesky factorization.
///
/// # Arguments
/// * `x` - Symmetric positive-definite matrix.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Upper-triangular `R` matrix (`t(R) %*% R == x`).
///
/// # Errors
/// Propagates non-SPD or `NA`/`Inf` errors.
pub fn eval_chol_r(x: &RVal, warns: &mut Vec<&'static str>) -> RookResult<RVal> {
    let m = rval_to_dense(x, warns)?;
    let c = linalg::chol(&m)?;
    Ok(dense_to_rval(&c, None))
}

/// Evaluates `qr(x)` returning an S3 `"qr"` list (`$qr`, `$rank`, `$q`, `$r`).
///
/// # Arguments
/// * `x` - Input numeric matrix.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// S3 `"qr"` list [`RVal`].
///
/// # Errors
/// Propagates `NA`/`Inf` or dimension errors.
pub fn eval_qr_r(x: &RVal, warns: &mut Vec<&'static str>) -> RookResult<RVal> {
    let m = rval_to_dense(x, warns)?;
    let QrDecomposition { rank, q, r } = linalg::qr(&m)?;
    let rank_i =
        RInteger::from_finite_i32(i32::try_from(rank).unwrap_or(0)).unwrap_or(RInteger::NA);
    let q_val = dense_to_rval(&q, None);
    let r_val = dense_to_rval(&r, None);
    Ok(RVal::List(Rc::new(ListBox {
        elems: vec![r_val.clone(), RVal::scalar_int(rank_i), q_val, r_val],
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(vec![
                Some("qr".to_owned()),
                Some("rank".to_owned()),
                Some("q".to_owned()),
                Some("r".to_owned()),
            ]),
            class: Some(vec!["qr".to_owned()]),
            custom: BTreeMap::new(),
            dim: None,
            dimnames: None,
        },
    })))
}

/// Evaluates `eigen(x)` returning `list(values = ..., vectors = ...)`.
///
/// # Arguments
/// * `x` - Square symmetric numeric matrix.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Named `list` of eigenvalues and eigenvectors.
///
/// # Errors
/// Propagates `NA`/`Inf` or non-square errors.
pub fn eval_eigen_r(x: &RVal, warns: &mut Vec<&'static str>) -> RookResult<RVal> {
    let m = rval_to_dense(x, warns)?;
    let EigenSymmetric { values, vectors } = linalg::eigen_symmetric(&m)?;
    let vals_r = RVal::dbl_vec(values.into_iter().map(RDouble::from_f64).collect());
    let vecs_r = dense_to_rval(&vectors, None);
    Ok(RVal::list_with_names(
        vec![vals_r, vecs_r],
        Some(vec![Some("values".to_owned()), Some("vectors".to_owned())]),
    ))
}

/// Evaluates `svd(x)` returning `list(d = ..., u = ..., v = ...)`.
///
/// # Arguments
/// * `x` - Numeric matrix.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Named `list` of singular values and singular vector matrices.
///
/// # Errors
/// Propagates `NA`/`Inf` errors.
pub fn eval_svd_r(x: &RVal, warns: &mut Vec<&'static str>) -> RookResult<RVal> {
    let m = rval_to_dense(x, warns)?;
    let SvdDecomposition { d, u, v } = linalg::svd(&m)?;
    Ok(RVal::list_with_names(
        vec![
            RVal::dbl_vec(d.into_iter().map(RDouble::from_f64).collect()),
            dense_to_rval(&u, None),
            dense_to_rval(&v, None),
        ],
        Some(vec![
            Some("d".to_owned()),
            Some("u".to_owned()),
            Some("v".to_owned()),
        ]),
    ))
}
