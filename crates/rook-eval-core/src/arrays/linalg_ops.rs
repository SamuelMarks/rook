// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Matrix products, margin stats, diagonals, and `LAPACK` solvers (`rook-eval-core::arrays::linalg_ops`).

use super::{
    dense_to_rval, eval_matrix, eval_transpose, recycle_storage, rval_to_dense, rval_to_f64_vec,
};
use crate::coerce::{combine_c, to_dbl_vec};
use crate::core_types::{is_sparse_s4, s4_to_csc_f64};
use crate::ports::default_domain_ports;
use crate::value::{AtomicStorage, RAttrs, RVal, VecBox, rt_err};
use rook_core::{RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_rt_linalg::linalg::{self, DenseMatrix};
use std::rc::Rc;

/// Resolves conformable `(nr, kl, kc, nc)` dimensions for `lhs %*% rhs` with 1-D vector promotion.
///
/// # Arguments
/// * `lhs_dim` - Optional `dim(lhs)`.
/// * `rhs_dim` - Optional `dim(rhs)`.
/// * `lhs_len` - Flat element count of `lhs`.
/// * `rhs_len` - Flat element count of `rhs`.
///
/// # Returns
/// `(nr, kl, kc, nc)` inner/outer extents.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] (`"non-conformable arguments"`) on mismatch.
fn resolve_matmul_extents(
    lhs_dim: Option<&Vec<usize>>,
    rhs_dim: Option<&Vec<usize>>,
    lhs_len: usize,
    rhs_len: usize,
) -> RookResult<(usize, usize, usize, usize)> {
    match (lhs_dim, rhs_dim) {
        (Some(d1), Some(d2)) if d1.len() == 2 && d2.len() == 2 => Ok((
            d1.first().copied().unwrap_or(0),
            d1.get(1).copied().unwrap_or(0),
            d2.first().copied().unwrap_or(0),
            d2.get(1).copied().unwrap_or(0),
        )),
        (None, Some(d2)) if d2.len() == 2 => {
            let r2 = d2.first().copied().unwrap_or(0);
            let c2 = d2.get(1).copied().unwrap_or(0);
            if lhs_len == r2 {
                Ok((1, lhs_len, r2, c2))
            } else if r2 == 1 {
                Ok((lhs_len, 1, 1, c2))
            } else {
                Err(rt_err("non-conformable arguments"))
            }
        }
        (Some(d1), None) if d1.len() == 2 => {
            let r1 = d1.first().copied().unwrap_or(0);
            let c1 = d1.get(1).copied().unwrap_or(0);
            if c1 == rhs_len {
                Ok((r1, c1, rhs_len, 1))
            } else if c1 == 1 {
                Ok((r1, 1, 1, rhs_len))
            } else {
                Err(rt_err("non-conformable arguments"))
            }
        }
        (None, None) => Ok((1, lhs_len, rhs_len, 1)),
        _ => Err(rt_err("non-conformable arguments")),
    }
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
    let stats = default_domain_ports().stats;
    if is_sparse_s4(lhs) || is_sparse_s4(rhs) {
        return stats.eval_sparse_matmul_r(lhs, rhs, warns);
    }
    if stats.is_complex_rval(lhs) || stats.is_complex_rval(rhs) {
        return stats.eval_complex_matmul_r(lhs, rhs, warns);
    }
    let lhs_data = rval_to_f64_vec(lhs, warns)?;
    let rhs_data = rval_to_f64_vec(rhs, warns)?;
    let lhs_dim = lhs.attrs().and_then(|a| a.dim.as_ref());
    let rhs_dim = rhs.attrs().and_then(|a| a.dim.as_ref());
    let (nr, kl, kc, nc) =
        resolve_matmul_extents(lhs_dim, rhs_dim, lhs_data.len(), rhs_data.len())?;

    let left_mat = DenseMatrix::new(nr, kl, lhs_data)?;
    let right_mat = DenseMatrix::new(kc, nc, rhs_data)?;
    let prod = linalg::matmul(&left_mat, &right_mat)?;
    let row_dn = if lhs_dim.is_some() {
        lhs.attrs()
            .and_then(|a| a.dimnames.as_ref())
            .and_then(|dn| dn.first())
            .cloned()
            .flatten()
    } else {
        None
    };
    let col_dn = if rhs_dim.is_some() {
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
    let stats = default_domain_ports().stats;
    if is_sparse_s4(x) || y_opt.is_some_and(is_sparse_s4) {
        return stats.eval_sparse_crossprod_r(x, y_opt, is_tcross, warns);
    }
    if stats.is_complex_rval(x) || y_opt.is_some_and(|y| stats.is_complex_rval(y)) {
        return stats.eval_complex_crossprod_r(x, y_opt, is_tcross, warns);
    }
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
    let mat_x = rval_to_dense(x, warns)?;
    let mat_y = rval_to_dense(y, warns)?;
    let nr = mat_x.rows.saturating_mul(mat_y.rows);
    let nc = mat_x.cols.saturating_mul(mat_y.cols);
    let mut out = DenseMatrix::zeros(nr, nc);
    for col_x in 0..mat_x.cols {
        for row_x in 0..mat_x.rows {
            let xv = mat_x.get(row_x, col_x);
            for col_y in 0..mat_y.cols {
                for row_y in 0..mat_y.rows {
                    out.set(
                        row_x.saturating_mul(mat_y.rows).saturating_add(row_y),
                        col_x.saturating_mul(mat_y.cols).saturating_add(col_y),
                        xv * mat_y.get(row_y, col_y),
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
    if is_sparse_s4(mat_val) {
        return default_domain_ports()
            .stats
            .sparse_row_col_stat(mat_val, by_row, is_mean, na_rm);
    }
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
    let no_na = out.iter().all(|d| !d.is_na_real());
    Ok(RVal::Atomic(Rc::new(VecBox::with_no_na(
        AtomicStorage::Double(out),
        RAttrs {
            names,
            ..RAttrs::default()
        },
        no_na,
    ))))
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
    if nrow_opt.is_none() && ncol_opt.is_none() && is_sparse_s4(x) {
        return default_domain_ports().stats.sparse_diag_extract(x);
    }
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
        let mut id_buf = vec![RDouble::ZERO; n.saturating_mul(n)];
        let stride = n.saturating_add(1);
        for i in 0..n {
            let _ = id_buf
                .get_mut(i.saturating_mul(stride))
                .map(|slot| *slot = RDouble::ONE);
        }
        return Ok(RVal::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Double(id_buf),
            RAttrs {
                dim: Some(vec![n, n]),
                ..RAttrs::default()
            },
            true,
        ))));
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
    Ok(RVal::Atomic(Rc::new(VecBox::with_no_na(
        AtomicStorage::Logical(out),
        RAttrs {
            dim: Some(vec![nr, nc]),
            ..RAttrs::default()
        },
        true,
    ))))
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
/// Propagates singular, non-square, or `NA`/`Inf` errors from `rook-rt-linalg`.
pub fn eval_solve_r(
    a: &RVal,
    b_opt: Option<&RVal>,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let stats = default_domain_ports().stats;
    if is_sparse_s4(a) || b_opt.is_some_and(is_sparse_s4) {
        return stats.eval_sparse_solve_r(a, b_opt, warns);
    }
    if stats.is_complex_rval(a) || b_opt.is_some_and(|b| stats.is_complex_rval(b)) {
        return stats.eval_complex_solve_r(a, b_opt, warns);
    }
    let mat_a = rval_to_dense(a, warns)?;
    let Some(b) = b_opt else {
        let inv = linalg::invert(&mat_a)?;
        return Ok(dense_to_rval(&inv, None));
    };
    let mat_b = rval_to_dense(b, warns)?;
    let sol = linalg::solve(&mat_a, &mat_b)?;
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
/// * `x` - Square numeric, complex, or sparse matrix.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Scalar `double` or `complex` determinant.
///
/// # Errors
/// Propagates non-square or `NA`/`Inf` errors.
pub fn eval_det_r(x: &RVal, warns: &mut Vec<&'static str>) -> RookResult<RVal> {
    let stats = default_domain_ports().stats;
    if stats.is_complex_rval(x) {
        return stats.eval_complex_det_r(x, warns);
    }
    let m_res = if is_sparse_s4(x) {
        s4_to_csc_f64(x).map(|c| c.to_dense_matrix())
    } else {
        rval_to_dense(x, warns)
    };
    let m = m_res?;
    let d = linalg::det(&m)?;
    Ok(RVal::scalar_dbl(RDouble::from_f64(d)))
}

/// Assembles column vectors and column names across `non_null` inputs for `cbind`.
///
/// # Arguments
/// * `non_null` - Non-`NULL` `(optional_tag, value)` inputs.
/// * `fixed_ext` - Target row count per column.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Combined 2-D matrix [`RVal`].
///
/// # Errors
/// Propagates recycling or coercion errors.
fn assemble_cbind_columns(
    non_null: &[&(Option<String>, RVal)],
    fixed_ext: usize,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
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

    assemble_cbind_columns(&non_null, fixed_ext, warns)
}
