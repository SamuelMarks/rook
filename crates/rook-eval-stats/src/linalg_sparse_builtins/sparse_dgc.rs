// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Sparse `dgCMatrix` / `lgCMatrix` constructors, arithmetic, reductions, subsetting, and formatting.

use super::{
    csc_f64_to_s4, csc_lgl_to_s4, extract_sparse_dimnames, is_lgc_s4, is_sparse_s4,
    mirror_symmetric_triplets, opt_lgl_flag, opt_usize_arg_plain, parse_explicit_or_inferred_dims,
    recycle_sparse_x, resolve_sparse_axis_indices, rval_or_sparse_to_dense, s4_to_csc_f64,
    s4_to_csc_lgl, slice_sparse_dimnames,
};
use core::fmt::Write as _;
use rook_core::{RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_eval_core::arrays::{
    dense_to_rval, eval_matrix, eval_transpose, parse_dimnames_arg, rval_to_dense,
};
use rook_eval_core::coerce::{CoerceRank, rank_of, to_dbl_vec, to_int_vec, to_lgl_vec};
use rook_eval_core::core_types::as_s4_rc;
use rook_eval_core::subset::{apply_subassign_single, eval_subset_single};
use rook_eval_core::value::{AtomicStorage, RAttrs, RVal, S4Box, VecBox, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_linalg::{
    CscMatrix, DenseMatrix, slice_get_copy, slice_set_copy, sparse_solve, usize_to_f64,
};
use std::collections::BTreeSet;
use std::rc::Rc;

/// Validates an S4 `"dgCMatrix"` or `"lgCMatrix"` object for `validObject` / `new(...)`.
///
/// # Arguments
/// * `args` - Single-element argument slice containing the candidate S4 object.
///
/// # Returns
/// `TRUE` when valid, or a `character(1)` diagnostic message when CSC invariants fail.
#[must_use]
pub fn eval_validate_sparse_csc(args: &[(Option<String>, RVal)]) -> RVal {
    let obj = args.first().map_or(&RVal::Null, |(_, v)| v);
    let res = if is_lgc_s4(obj) {
        s4_to_csc_lgl(obj).map(|_| ())
    } else {
        s4_to_csc_f64(obj).map(|_| ())
    };
    match res {
        Ok(()) => RVal::scalar_lgl(RLogical::True),
        Err(e) => RVal::scalar_str(e.to_string()),
    }
}

/// Constructs a sparse S4 matrix from compressed `(i, p, x)` arrays (`j == NULL`).
///
/// # Arguments
/// * `rows_zb` - Zero-based row indices.
/// * `max_r` - Inferred minimum row count.
/// * `pv` - Column pointer [`RVal`].
/// * `x_opt` - Optional value vector [`RVal`].
/// * `dims_dn` - `(dims_opt, dn_val)` pair.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// S4 `"dgCMatrix"` or `"lgCMatrix"` [`RVal`].
///
/// # Errors
/// Propagates invalid CSC pointer or dimension errors.
fn eval_sparse_matrix_compressed(
    rows_zb: &[usize],
    max_r: usize,
    pv: &RVal,
    x_opt: Option<&RVal>,
    dims_dn: (Option<&RVal>, &RVal),
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let mut p_vec = Vec::new();
    for ri in to_int_vec(pv, warns)? {
        p_vec.push(
            ri.to_finite_i32()
                .ok_or_else(|| rt_err("'p' cannot contain NA in 'sparseMatrix'"))?,
        );
    }
    let (nr, nc) =
        parse_explicit_or_inferred_dims(dims_dn.0, (max_r, p_vec.len().saturating_sub(1)), warns)?;
    let dn = parse_dimnames_arg(dims_dn.1, &[nr, nc])?;
    let i_i32: Vec<i32> = rows_zb
        .iter()
        .map(|&r| i32::try_from(r).unwrap_or(0))
        .collect();
    match x_opt {
        None => Ok(csc_lgl_to_s4(
            &CscMatrix::new(
                (nr, nc),
                p_vec,
                i_i32.clone(),
                vec![RLogical::True; i_i32.len()],
            )?,
            dn,
        )),
        Some(xv) if xv.typeof_str() == "logical" => {
            let x = recycle_sparse_x(to_lgl_vec(xv).unwrap_or_default(), i_i32.len())?;
            Ok(csc_lgl_to_s4(
                &CscMatrix::new((nr, nc), p_vec, i_i32, x)?,
                dn,
            ))
        }
        Some(xv) => {
            let raw_x: Vec<f64> = to_dbl_vec(xv, warns)?
                .into_iter()
                .map(RDouble::to_f64)
                .collect();
            let x = recycle_sparse_x(raw_x, i_i32.len())?;
            Ok(csc_f64_to_s4(
                &CscMatrix::new((nr, nc), p_vec, i_i32, x)?,
                dn,
            ))
        }
    }
}

/// Evaluates `sparseMatrix(i, j, p, x, dims, dimnames, symmetric = FALSE, index1 = TRUE)`.
///
/// # Arguments
/// * `args` - Evaluated arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// S4 `"dgCMatrix"` or `"lgCMatrix"` [`RVal`].
///
/// # Errors
/// Propagates out-of-bounds indices, invalid CSC pointers, or dimension errors.
pub fn eval_sparse_matrix_constructor(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let i_opt =
        Vm::arg_by_tag_or_pos(args, "i", 0).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let j_opt =
        Vm::arg_by_tag_or_pos(args, "j", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let p_opt =
        Vm::arg_by_tag_or_pos(args, "p", 2).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let x_opt =
        Vm::arg_by_tag_or_pos(args, "x", 3).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let dims_opt = Vm::arg_by_tag_or_pos(args, "dims", 4)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let dn_val = Vm::arg_by_tag_or_pos(args, "dimnames", 5).unwrap_or(&RVal::Null);
    let symmetric = opt_lgl_flag(
        Vm::arg_by_tag_or_pos(args, "symmetric", 6),
        false,
        "symmetric",
    )?;
    let index1 = opt_lgl_flag(Vm::arg_by_tag_or_pos(args, "index1", 7), true, "index1")?;
    let base_shift: i32 = i32::from(index1);

    let Some(iv) = i_opt else {
        return Err(rt_err("argument 'i' is required in 'sparseMatrix'"));
    };
    let i_raw = to_int_vec(iv, warns)?;
    let (mut rows_zb, mut max_r) = (Vec::with_capacity(i_raw.len()), 0_usize);
    for ri in i_raw {
        let v = ri
            .to_finite_i32()
            .and_then(|n| n.checked_sub(base_shift))
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| rt_err("'i' contains NA or out-of-range index in 'sparseMatrix'"))?;
        max_r = max_r.max(v.saturating_add(1));
        rows_zb.push(v);
    }

    if let Some(pv) = p_opt
        && j_opt.is_none()
    {
        return eval_sparse_matrix_compressed(
            &rows_zb,
            max_r,
            pv,
            x_opt,
            (dims_opt, dn_val),
            warns,
        );
    }

    let j_val = j_opt.ok_or_else(|| rt_err("must specify 'j' or 'p' in 'sparseMatrix'"))?;
    let (mut cols_zb, mut max_c) = (Vec::new(), 0_usize);
    for rj in to_int_vec(j_val, warns)? {
        let v = rj
            .to_finite_i32()
            .and_then(|n| n.checked_sub(base_shift))
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| rt_err("'j' contains NA or out-of-range index in 'sparseMatrix'"))?;
        max_c = max_c.max(v.saturating_add(1));
        cols_zb.push(v);
    }
    if rows_zb.len() != cols_zb.len() {
        return Err(rt_err(
            "'i' and 'j' must have equal length in 'sparseMatrix'",
        ));
    }
    let default_dims = if symmetric {
        (max_r.max(max_c), max_r.max(max_c))
    } else {
        (max_r, max_c)
    };
    let (nr, nc) = parse_explicit_or_inferred_dims(dims_opt, default_dims, warns)?;
    if symmetric && nr != nc {
        return Err(rt_err("symmetric sparseMatrix must have square 'dims'"));
    }
    let dn = parse_dimnames_arg(dn_val, &[nr, nc])?;

    match x_opt {
        None => {
            let mut vals = vec![RLogical::True; rows_zb.len()];
            if symmetric {
                mirror_symmetric_triplets(&mut rows_zb, &mut cols_zb, &mut vals);
            }
            Ok(csc_lgl_to_s4(
                &CscMatrix::from_triplets((nr, nc), &rows_zb, &cols_zb, &vals, true)?,
                dn,
            ))
        }
        Some(xv) if xv.typeof_str() == "logical" => {
            let mut vals = recycle_sparse_x(to_lgl_vec(xv).unwrap_or_default(), rows_zb.len())?;
            if symmetric {
                mirror_symmetric_triplets(&mut rows_zb, &mut cols_zb, &mut vals);
            }
            Ok(csc_lgl_to_s4(
                &CscMatrix::from_triplets((nr, nc), &rows_zb, &cols_zb, &vals, true)?,
                dn,
            ))
        }
        Some(xv) => {
            let raw_x: Vec<f64> = to_dbl_vec(xv, warns)?
                .into_iter()
                .map(RDouble::to_f64)
                .collect();
            let mut vals = recycle_sparse_x(raw_x, rows_zb.len())?;
            if symmetric {
                mirror_symmetric_triplets(&mut rows_zb, &mut cols_zb, &mut vals);
            }
            Ok(csc_f64_to_s4(
                &CscMatrix::from_triplets((nr, nc), &rows_zb, &cols_zb, &vals, true)?,
                dn,
            ))
        }
    }
}

/// Evaluates `Matrix(data = NA, nrow = 1, ncol = 1, byrow = FALSE, dimnames = NULL, sparse = NULL)`.
///
/// # Arguments
/// * `args` - Evaluated arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Sparse S4 `"dgCMatrix"` / `"lgCMatrix"` or dense matrix [`RVal`].
///
/// # Errors
/// Propagates dimension or coercion errors.
pub fn eval_matrix_pkg_constructor(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let default_na = RVal::scalar_lgl(RLogical::Na);
    let data = Vm::arg_by_tag_or_pos(args, "data", 0).unwrap_or(&default_na);
    let sparse_opt = match Vm::arg_by_tag_or_pos(args, "sparse", 5)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        Some(sv) => Some(opt_lgl_flag(Some(sv), true, "sparse")?),
        None => None,
    };

    if is_sparse_s4(data) {
        return if sparse_opt == Some(false) {
            sparse_as_matrix(data)
        } else {
            Ok(data.clone())
        };
    }

    let dense = if data
        .attrs()
        .and_then(|a| a.dim.as_ref())
        .is_some_and(|d| d.len() == 2)
        && Vm::arg_by_tag_or_pos(args, "nrow", 1).is_none()
        && Vm::arg_by_tag_or_pos(args, "ncol", 2).is_none()
    {
        data.clone()
    } else {
        let nrow_opt = opt_usize_arg_plain(Vm::arg_by_tag_or_pos(args, "nrow", 1), warns, "nrow")?;
        let ncol_opt = opt_usize_arg_plain(Vm::arg_by_tag_or_pos(args, "ncol", 2), warns, "ncol")?;
        let byrow = opt_lgl_flag(Vm::arg_by_tag_or_pos(args, "byrow", 3), false, "byrow")?;
        let dn = Vm::arg_by_tag_or_pos(args, "dimnames", 4).unwrap_or(&RVal::Null);
        eval_matrix(data, nrow_opt, ncol_opt, byrow, dn, warns)?
    };

    let dims = dense
        .attrs()
        .and_then(|a| a.dim.clone())
        .unwrap_or_default();
    let (nr, nc) = (slice_get_copy(&dims, 0, 0), slice_get_copy(&dims, 1, 0));
    let dn = dense.attrs().and_then(|a| a.dimnames.clone());

    if dense.typeof_str() == "logical" {
        let lgls = to_lgl_vec(&dense).unwrap_or_default();
        let use_sparse = sparse_opt.unwrap_or_else(|| {
            lgls.iter()
                .filter(|&&l| l == RLogical::False)
                .count()
                .saturating_mul(2)
                >= lgls.len()
        });
        return if use_sparse {
            CscMatrix::from_dense_col_major(nr, nc, &lgls).map(|csc| csc_lgl_to_s4(&csc, dn))
        } else {
            Ok(dense)
        };
    }

    let dbls: Vec<f64> = to_dbl_vec(&dense, warns)?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    let use_sparse = sparse_opt.unwrap_or_else(|| {
        dbls.iter().filter(|&&v| v == 0.0).count().saturating_mul(2) >= dbls.len()
    });
    if use_sparse {
        CscMatrix::from_dense_col_major(nr, nc, &dbls).map(|csc| csc_f64_to_s4(&csc, dn))
    } else {
        Ok(dense)
    }
}

/// Evaluates `Diagonal(n, x = 1)`.
///
/// # Arguments
/// * `args` - Evaluated arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Diagonal S4 `"dgCMatrix"` or `"lgCMatrix"` [`RVal`].
///
/// # Errors
/// Propagates incompatible `n` and `length(x)` errors.
pub fn eval_diagonal_constructor(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let n_opt = opt_usize_arg_plain(Vm::arg_by_tag_or_pos(args, "n", 0), warns, "n")?;
    let x_opt =
        Vm::arg_by_tag_or_pos(args, "x", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));

    match x_opt {
        None => {
            let n = n_opt.ok_or_else(|| rt_err("must specify 'n' or 'x' in 'Diagonal'"))?;
            CscMatrix::<f64>::identity(n).map(|csc| csc_f64_to_s4(&csc, None))
        }
        Some(xv) if xv.typeof_str() == "logical" => {
            let lgls = to_lgl_vec(xv).unwrap_or_default();
            Ok(csc_lgl_to_s4(
                &CscMatrix::diagonal(n_opt.unwrap_or(lgls.len()), &lgls)?,
                None,
            ))
        }
        Some(xv) => {
            let dbls: Vec<f64> = to_dbl_vec(xv, warns)?
                .into_iter()
                .map(RDouble::to_f64)
                .collect();
            Ok(csc_f64_to_s4(
                &CscMatrix::diagonal(n_opt.unwrap_or(dbls.len()), &dbls)?,
                None,
            ))
        }
    }
}

/// Evaluates `nnzero(x, na.counted = NA)` across sparse S4 matrices and dense vectors/matrices.
///
/// # Arguments
/// * `args` - Evaluated arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Scalar `integer` count (or `NA_integer_`).
///
/// # Errors
/// Propagates coercion errors.
pub fn eval_nnzero_builtin(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let na_counted: Option<bool> = match Vm::arg_by_tag_or_pos(args, "na.counted", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        Some(nv) => to_lgl_vec(nv)?
            .first()
            .copied()
            .and_then(RLogical::to_opt_bool),
        None => None,
    };

    let count_opt = if is_lgc_s4(x) {
        s4_to_csc_lgl(x)?.nnzero(na_counted)
    } else if is_sparse_s4(x) {
        s4_to_csc_f64(x)?.nnzero(na_counted)
    } else {
        let v: Vec<f64> = to_dbl_vec(x, warns)?
            .into_iter()
            .map(RDouble::to_f64)
            .collect();
        CscMatrix::from_dense_col_major(v.len(), 1, &v)
            .ok()
            .and_then(|csc| csc.nnzero(na_counted))
    };
    let ri = count_opt.map_or(RInteger::NA, |c| {
        RInteger::from_finite_i32(i32::try_from(c).unwrap_or(0)).unwrap_or(RInteger::NA)
    });
    Ok(RVal::scalar_int(ri))
}

/// Converts a sparse S4 `"dgCMatrix"` or `"lgCMatrix"` into a dense 2-D matrix (`as.matrix(x)`).
///
/// # Arguments
/// * `val` - Sparse S4 [`RVal`].
///
/// # Returns
/// Dense `double` or `logical` matrix [`RVal`] preserving `dimnames`.
///
/// # Errors
/// Propagates CSC validation errors.
pub fn sparse_as_matrix(val: &RVal) -> RookResult<RVal> {
    let dn = extract_sparse_dimnames(val);
    if is_lgc_s4(val) {
        let csc = s4_to_csc_lgl(val)?;
        let (nr, nc) = csc.dim();
        let data = csc.to_dense_col_major();
        let no_na = data.iter().all(|l| !l.is_na());
        return Ok(RVal::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Logical(data),
            RAttrs {
                dim: Some(vec![nr, nc]),
                dimnames: dn,
                ..RAttrs::default()
            },
            no_na,
        ))));
    }
    Ok(dense_to_rval(&s4_to_csc_f64(val)?.to_dense_matrix(), dn))
}

/// Evaluates `t(x)` on a sparse S4 `"dgCMatrix"` or `"lgCMatrix"`.
///
/// # Arguments
/// * `val` - Sparse S4 [`RVal`].
///
/// # Returns
/// Transposed sparse S4 [`RVal`] with swapped `@Dimnames`.
///
/// # Errors
/// Propagates CSC validation errors.
pub fn sparse_transpose(val: &RVal) -> RookResult<RVal> {
    let swapped_dn = extract_sparse_dimnames(val)
        .map(|dn| vec![dn.get(1).cloned().flatten(), dn.first().cloned().flatten()]);
    if is_lgc_s4(val) {
        return Ok(csc_lgl_to_s4(&s4_to_csc_lgl(val)?.transpose(), swapped_dn));
    }
    Ok(csc_f64_to_s4(&s4_to_csc_f64(val)?.transpose(), swapped_dn))
}

/// Evaluates `rowSums`, `colSums`, `rowMeans`, or `colMeans` on a sparse S4 matrix in `O(nnz)`.
///
/// # Arguments
/// * `val` - Sparse S4 [`RVal`].
/// * `by_row` - `true` for `row*`, `false` for `col*`.
/// * `is_mean` - `true` for `*Means`, `false` for `*Sums`.
/// * `na_rm` - Whether to skip `NA`/`NaN` entries.
///
/// # Returns
/// Named or unnamed `double` vector [`RVal`].
///
/// # Errors
/// Propagates CSC validation errors.
pub fn sparse_row_col_stat(
    val: &RVal,
    by_row: bool,
    is_mean: bool,
    na_rm: bool,
) -> RookResult<RVal> {
    let csc = s4_to_csc_f64(val)?;
    let (nr, nc) = csc.dim();
    let mut sums = if by_row {
        csc.row_sums(na_rm)
    } else {
        csc.col_sums(na_rm)
    };
    if is_mean {
        let inner = if by_row { nc } else { nr };
        if na_rm {
            let outer = if by_row { nr } else { nc };
            let mut na_counts = vec![0_usize; outer];
            for col in 0..nc {
                let (st, en) = csc.col_range(col);
                for idx in st..en {
                    if slice_get_copy(&csc.x, idx, 0.0).is_nan() {
                        let key = if by_row {
                            usize::try_from(slice_get_copy(&csc.i, idx, 0)).unwrap_or(0)
                        } else {
                            col
                        };
                        let next_cnt = slice_get_copy(&na_counts, key, 0).saturating_add(1);
                        slice_set_copy(&mut na_counts, key, next_cnt);
                    }
                }
            }
            for (k, s) in sums.iter_mut().enumerate() {
                let valid = inner.saturating_sub(slice_get_copy(&na_counts, k, 0));
                *s = if valid == 0 {
                    f64::NAN
                } else {
                    *s / usize_to_f64(valid)
                };
            }
        } else {
            let denom = usize_to_f64(inner);
            for s in &mut sums {
                *s = if denom == 0.0 { f64::NAN } else { *s / denom };
            }
        }
    }
    let names = extract_sparse_dimnames(val)
        .and_then(|dn| dn.get(usize::from(!by_row)).cloned())
        .flatten();
    let dbls: Vec<RDouble> = sums.into_iter().map(RDouble::from_f64).collect();
    let no_na = dbls.iter().all(|d| !d.is_na_real());
    Ok(RVal::Atomic(Rc::new(VecBox::with_no_na(
        AtomicStorage::Double(dbls),
        RAttrs {
            names,
            ..RAttrs::default()
        },
        no_na,
    ))))
}

/// Extracts `diag(x)` from a sparse S4 matrix without dense materialization.
///
/// # Arguments
/// * `val` - Sparse S4 [`RVal`].
///
/// # Returns
/// 1-D `double` or `logical` diagonal vector [`RVal`].
///
/// # Errors
/// Propagates CSC validation errors.
pub fn sparse_diag_extract(val: &RVal) -> RookResult<RVal> {
    if is_lgc_s4(val) {
        let csc = s4_to_csc_lgl(val)?;
        let k = csc.nrow().min(csc.ncol());
        return Ok(RVal::lgl_vec(
            (0..k).map(|d| csc.get_or_zero(d, d)).collect(),
        ));
    }
    let csc = s4_to_csc_f64(val)?;
    let k = csc.nrow().min(csc.ncol());
    Ok(RVal::dbl_vec(
        (0..k)
            .map(|d| RDouble::from_f64(csc.get_or_zero(d, d)))
            .collect(),
    ))
}

/// Evaluates `lhs %*% rhs` when at least one operand is a sparse S4 matrix.
///
/// # Arguments
/// * `lhs` - Left operand.
/// * `rhs` - Right operand.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Product `"dgCMatrix"` or dense matrix [`RVal`].
///
/// # Errors
/// Propagates conformability errors.
pub fn eval_sparse_matmul_r(
    lhs: &RVal,
    rhs: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    match (is_sparse_s4(lhs), is_sparse_s4(rhs)) {
        (true, true) => {
            let prod = s4_to_csc_f64(lhs)?.spgemm(&s4_to_csc_f64(rhs)?)?;
            let rn = extract_sparse_dimnames(lhs)
                .and_then(|dn| dn.first().cloned())
                .flatten();
            let cn = extract_sparse_dimnames(rhs)
                .and_then(|dn| dn.get(1).cloned())
                .flatten();
            Ok(csc_f64_to_s4(&prod, Some(vec![rn, cn])))
        }
        (true, false) => {
            let a = s4_to_csc_f64(lhs)?;
            let b = if rhs.attrs().and_then(|at| at.dim.as_ref()).is_none() {
                let raw: Vec<f64> = to_dbl_vec(rhs, warns)?
                    .into_iter()
                    .map(RDouble::to_f64)
                    .collect();
                if a.ncol() == raw.len() {
                    DenseMatrix {
                        rows: raw.len(),
                        cols: 1,
                        data: raw,
                    }
                } else if a.ncol() == 1 {
                    DenseMatrix {
                        rows: 1,
                        cols: raw.len(),
                        data: raw,
                    }
                } else {
                    return Err(rt_err("non-conformable arguments"));
                }
            } else {
                rval_to_dense(rhs, warns)?
            };
            Ok(dense_to_rval(&a.matmul_dense_rhs(&b)?, None))
        }
        (false, true) => {
            let b = s4_to_csc_f64(rhs)?;
            let a = if lhs.attrs().and_then(|at| at.dim.as_ref()).is_none() {
                let raw: Vec<f64> = to_dbl_vec(lhs, warns)?
                    .into_iter()
                    .map(RDouble::to_f64)
                    .collect();
                if raw.len() == b.nrow() {
                    DenseMatrix {
                        rows: 1,
                        cols: raw.len(),
                        data: raw,
                    }
                } else if b.nrow() == 1 {
                    DenseMatrix {
                        rows: raw.len(),
                        cols: 1,
                        data: raw,
                    }
                } else {
                    return Err(rt_err("non-conformable arguments"));
                }
            } else {
                rval_to_dense(lhs, warns)?
            };
            Ok(dense_to_rval(&b.matmul_dense_lhs(&a)?, None))
        }
        (false, false) => Err(rt_err("internal: expected at least one sparse operand")),
    }
}

/// Evaluates `crossprod(x, y)` or `tcrossprod(x, y)` when `x` or `y` is a sparse S4 matrix.
///
/// # Arguments
/// * `x` - First matrix.
/// * `y_opt` - Optional second matrix.
/// * `is_tcross` - `true` for `tcrossprod`, `false` for `crossprod`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Sparse `"dgCMatrix"` (when both operands are sparse) or dense matrix [`RVal`].
///
/// # Errors
/// Propagates conformability errors.
pub fn eval_sparse_crossprod_r(
    x: &RVal,
    y_opt: Option<&RVal>,
    is_tcross: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    match y_opt {
        None => {
            let a = s4_to_csc_f64(x)?;
            let prod_res = if is_tcross {
                a.tcrossprod(None)
            } else {
                a.crossprod(None)
            };
            prod_res.map(|prod| csc_f64_to_s4(&prod, None))
        }
        Some(y) if is_sparse_s4(x) && is_sparse_s4(y) => {
            let (a, b) = (s4_to_csc_f64(x)?, s4_to_csc_f64(y)?);
            let prod = if is_tcross {
                a.tcrossprod(Some(&b))?
            } else {
                a.crossprod(Some(&b))?
            };
            Ok(csc_f64_to_s4(&prod, None))
        }
        Some(y) if is_tcross => {
            let ty = if is_sparse_s4(y) {
                sparse_transpose(y)?
            } else {
                eval_transpose(y, warns)?
            };
            eval_sparse_matmul_r(x, &ty, warns)
        }
        Some(y) => {
            let tx = if is_sparse_s4(x) {
                sparse_transpose(x)?
            } else {
                eval_transpose(x, warns)?
            };
            eval_sparse_matmul_r(&tx, y, warns)
        }
    }
}

/// Evaluates `solve(a, b)` when `a` or `b` is a sparse S4 matrix via [`sparse_solve`].
///
/// # Arguments
/// * `a` - Coefficient matrix.
/// * `b_opt` - Optional RHS vector/matrix.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Solution vector (when `b` is 1-D) or 2-D matrix [`RVal`].
///
/// # Errors
/// Propagates singularity or dimension errors.
pub fn eval_sparse_solve_r(
    a: &RVal,
    b_opt: Option<&RVal>,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let sp_a = if is_sparse_s4(a) {
        s4_to_csc_f64(a)?
    } else {
        rval_to_dense(a, warns).and_then(|d| CscMatrix::from_dense_matrix(&d))?
    };
    let Some(b) = b_opt else {
        return Ok(dense_to_rval(&sparse_solve(&sp_a, None)?, None));
    };
    let b_is_1d = b.attrs().and_then(|at| at.dim.as_ref()).is_none() && !is_sparse_s4(b);
    let sol = sparse_solve(&sp_a, Some(&rval_or_sparse_to_dense(b, warns)?))?;
    if b_is_1d {
        return Ok(RVal::dbl_vec(
            sol.data.into_iter().map(RDouble::from_f64).collect(),
        ));
    }
    Ok(dense_to_rval(&sol, None))
}

/// Evaluates `[` subsetting on a sparse S4 `"dgCMatrix"` or `"lgCMatrix"`.
///
/// # Arguments
/// * `base` - Sparse S4 [`RVal`].
/// * `subscripts` - Subscript arguments.
/// * `drop` - `drop` flag (`TRUE` by default).
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Extracted sparse S4 matrix or 1-D vector [`RVal`].
///
/// # Errors
/// Propagates out-of-bounds or invalid subscript errors.
pub fn eval_sparse_subset(
    base: &RVal,
    subscripts: &[RVal],
    drop: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    if subscripts.is_empty()
        || (subscripts.len() == 1 && matches!(subscripts.first(), Some(RVal::MissingArg)))
    {
        return Ok(base.clone());
    }
    if subscripts.len() == 1 {
        let mut flat = sparse_as_matrix(base)?;
        let mut cow: u64 = 0;
        let _ = flat.attrs_mut(&mut cow).map(|at| {
            at.dim = None;
            at.dimnames = None;
        });
        return eval_subset_single(&flat, subscripts, drop, warns);
    }
    if subscripts.len() != 2 {
        return Err(rt_err("incorrect number of dimensions"));
    }

    let dn = extract_sparse_dimnames(base);
    let rn_slice = dn
        .as_ref()
        .and_then(|d| d.first())
        .and_then(Option::as_deref);
    let cn_slice = dn
        .as_ref()
        .and_then(|d| d.get(1))
        .and_then(Option::as_deref);
    let (s0, s1) = (
        subscripts.first().unwrap_or(&RVal::MissingArg),
        subscripts.get(1).unwrap_or(&RVal::MissingArg),
    );

    if is_lgc_s4(base) {
        let csc = s4_to_csc_lgl(base)?;
        let (nr, nc) = csc.dim();
        let r_idx = resolve_sparse_axis_indices(s0, nr, rn_slice, warns)?;
        let c_idx = resolve_sparse_axis_indices(s1, nc, cn_slice, warns)?;
        return csc.get_submatrix(&r_idx, &c_idx).map(|sub| {
            if drop && (sub.nrow() == 1 || sub.ncol() == 1) {
                RVal::lgl_vec(sub.to_dense_col_major())
            } else {
                csc_lgl_to_s4(
                    &sub,
                    dn.as_ref()
                        .map(|src| slice_sparse_dimnames(src, &r_idx, &c_idx)),
                )
            }
        });
    }

    let csc = s4_to_csc_f64(base)?;
    let (nr, nc) = csc.dim();
    let r_idx = resolve_sparse_axis_indices(s0, nr, rn_slice, warns)?;
    let c_idx = resolve_sparse_axis_indices(s1, nc, cn_slice, warns)?;
    csc.get_submatrix(&r_idx, &c_idx).map(|sub| {
        if drop && (sub.nrow() == 1 || sub.ncol() == 1) {
            RVal::dbl_vec(
                sub.to_dense_col_major()
                    .into_iter()
                    .map(RDouble::from_f64)
                    .collect(),
            )
        } else {
            csc_f64_to_s4(
                &sub,
                dn.as_ref()
                    .map(|src| slice_sparse_dimnames(src, &r_idx, &c_idx)),
            )
        }
    })
}

/// Performs `[<-` subassignment on a sparse S4 `"dgCMatrix"` or `"lgCMatrix"`.
///
/// # Arguments
/// * `target` - Mutable sparse S4 [`RVal`].
/// * `subscripts` - Subscript arguments.
/// * `rhs` - Replacement values.
/// * `cow_copies` - COW copy counter.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates out-of-bounds or replacement-length mismatch errors.
pub fn apply_sparse_subassign(
    target: &mut RVal,
    subscripts: &[RVal],
    rhs: &RVal,
    cow_copies: &mut u64,
    warns: &mut Vec<&'static str>,
) -> RookResult<()> {
    let dn = extract_sparse_dimnames(target);
    let rn_slice = dn
        .as_ref()
        .and_then(|d| d.first())
        .and_then(Option::as_deref);
    let cn_slice = dn
        .as_ref()
        .and_then(|d| d.get(1))
        .and_then(Option::as_deref);
    let is_shared = as_s4_rc(target).is_some_and(|rc| Rc::strong_count(rc) > 1);
    *cow_copies = cow_copies.saturating_add(u64::from(is_shared));

    if subscripts.len() == 1 {
        let mut dense = sparse_as_matrix(target)?;
        apply_subassign_single(&mut dense, subscripts, rhs, cow_copies, warns)?;
        *target = eval_matrix_pkg_constructor(
            &[
                (Some("data".to_owned()), dense.clone()),
                (Some("sparse".to_owned()), RVal::scalar_bool(true)),
            ],
            warns,
        )
        .unwrap_or(dense);
        return Ok(());
    }
    if subscripts.len() != 2 {
        return Err(rt_err("incorrect number of subscripts on sparse matrix"));
    }

    let (s0, s1) = (
        subscripts.first().unwrap_or(&RVal::MissingArg),
        subscripts.get(1).unwrap_or(&RVal::MissingArg),
    );
    if is_lgc_s4(target) && matches!(rank_of(rhs), Ok(CoerceRank::Logical)) {
        let mut csc = s4_to_csc_lgl(target)?;
        let (nr, nc) = csc.dim();
        let r_idx = resolve_sparse_axis_indices(s0, nr, rn_slice, warns)?;
        let c_idx = resolve_sparse_axis_indices(s1, nc, cn_slice, warns)?;
        csc.set_submatrix(&r_idx, &c_idx, &to_lgl_vec(rhs).unwrap_or_default())?;
        *target = csc_lgl_to_s4(&csc, dn);
        return Ok(());
    }

    let mut csc = s4_to_csc_f64(target)?;
    let (nr, nc) = csc.dim();
    let r_idx = resolve_sparse_axis_indices(s0, nr, rn_slice, warns)?;
    let c_idx = resolve_sparse_axis_indices(s1, nc, cn_slice, warns)?;
    let vals: Vec<f64> = to_dbl_vec(rhs, warns)?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    csc.set_submatrix(&r_idx, &c_idx, &vals)?;
    *target = csc_f64_to_s4(&csc, dn);
    Ok(())
}

/// Formats an `"lgCMatrix"` [`S4Box`] in `Matrix::` grid style.
///
/// # Arguments
/// * `s4` - Logical sparse matrix [`S4Box`].
/// * `val` - Wrapped [`RVal`] reference.
///
/// # Returns
/// Formatted display string.
#[must_use]
fn format_lgc_sparse_s4(s4: &S4Box, val: &RVal) -> String {
    let Ok(csc) = s4_to_csc_lgl(val) else {
        return format!("An invalid sparse object of class \"{}\"", s4.class_name);
    };
    let (r_cnt, c_cnt) = csc.dim();
    let mut out = format!(
        "{r_cnt} x {c_cnt} sparse Matrix of class \"{}\"",
        s4.class_name
    );
    let (preview_r, preview_c) = (r_cnt.min(20), c_cnt.min(20));
    let mut nonzeros: BTreeSet<(usize, usize)> = BTreeSet::new();
    for c in 0..preview_c {
        let (st, en) = csc.col_range(c);
        for idx in st..en {
            let r = usize::try_from(slice_get_copy(&csc.i, idx, 0)).unwrap_or(0);
            if r < preview_r {
                nonzeros.insert((r, c));
            }
        }
    }
    for r in 0..preview_r {
        let _ = write!(out, "\n[{},]", r.saturating_add(1));
        for c in 0..preview_c {
            if nonzeros.contains(&(r, c)) {
                let sym = match csc.get_or_zero(r, c) {
                    RLogical::True => "|",
                    RLogical::False => ":",
                    RLogical::Na => "?",
                };
                let _ = write!(out, " {sym}");
            } else {
                out.push_str(" .");
            }
        }
    }
    if r_cnt > preview_r || c_cnt > preview_c {
        let _ = write!(out, "\n... ({} stored entries)", csc.nnz_stored());
    }
    out
}

/// Formats a `"dgCMatrix"` or `"lgCMatrix"` [`S4Box`] in clean `Matrix::` grid style.
///
/// # Arguments
/// * `s4` - Sparse matrix [`S4Box`].
///
/// # Returns
/// Human-readable sparse matrix representation.
#[must_use]
pub fn format_sparse_s4(s4: &S4Box) -> String {
    let val = RVal::S4(Rc::new(s4.clone()));
    if s4.class_name == "lgCMatrix" {
        return format_lgc_sparse_s4(s4, &val);
    }
    let Ok(csc) = s4_to_csc_f64(&val) else {
        return format!("An invalid sparse object of class \"{}\"", s4.class_name);
    };
    let (r_cnt, c_cnt) = csc.dim();
    let mut out = format!(
        "{r_cnt} x {c_cnt} sparse Matrix of class \"{}\"",
        s4.class_name
    );
    let (preview_r, preview_c) = (r_cnt.min(20), c_cnt.min(20));
    for r in 0..preview_r {
        let _ = write!(out, "\n[{},]", r.saturating_add(1));
        for c in 0..preview_c {
            let (st, en) = csc.col_range(c);
            let col_rows = csc.i.get(st..en).unwrap_or(&[]);
            if let Ok(rel) = col_rows.binary_search(&i32::try_from(r).unwrap_or(-1)) {
                let v = slice_get_copy(&csc.x, st.saturating_add(rel), 0.0);
                if RDouble::from_f64(v).is_na_real() {
                    out.push_str(" NA");
                } else {
                    let _ = write!(out, " {v}");
                }
            } else {
                out.push_str(" .");
            }
        }
    }
    if r_cnt > preview_r || c_cnt > preview_c {
        let _ = write!(out, "\n... ({} stored entries)", csc.nnz_stored());
    }
    out
}
