// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Complex/pivoted `LAPACK` and sparse `dgCMatrix` / `lgCMatrix` builtins.
//!
//! Bridges `rook-eval` [`RVal`] vectors, matrices, and S4 sparse matrices to:
//! - [`rook_rt::lapack_complex`]: complex `%*%`, `crossprod`, `tcrossprod`, `solve`, `det`,
//!   `determinant`, `backsolve`, `forwardsolve`, `chol(pivot = TRUE)`, `chol2inv`,
//!   `qr(LAPACK = TRUE)`, `is.qr`, `qr.Q`, `qr.R`, `qr.X`, `qr.qy`, `qr.qty`, `qr.coef`,
//!   `qr.fitted`, `qr.resid`, `qr.solve`, Hermitian & non-symmetric `eigen`, `svd`, `norm`,
//!   `rcond`, `kappa`, `expm`, and `Schur`.
//! - [`rook_rt::sparse`]: S4 `dgCMatrix` and `lgCMatrix` classes, `sparseMatrix`, `Matrix`,
//!   `Diagonal`, `nnzero`, sparse-sparse & sparse-dense `%*%`, `crossprod`, `tcrossprod`, `t`,
//!   `rowSums`, `colSums`, `rowMeans`, `colMeans`, `[` / `[<-`, `as.matrix`, and sparse
//!   Cholesky / `LU` `solve`.

use crate::arrays::{dense_to_rval, eval_matrix, parse_dimnames_arg, rval_to_dense};
use crate::coerce::{
    CoerceRank, rank_of, to_chr_vec, to_cplx_vec, to_dbl_vec, to_int_vec, to_lgl_vec,
};
use crate::oop::S4ClassDef;
use crate::subset::resolve_1d_slots;
use crate::value::{AtomicStorage, DimNamesList, ListBox, RAttrs, RVal, S4Box, VecBox, rt_err};
use crate::vm::Vm;
use core::fmt::Write as _;
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_rt::{
    Complex64, ComplexCompactQr, ComplexMatrix, CscMatrix, DenseMatrix, MatrixNormKind,
    PivotedCholesky, RealCompactQr, chol_pivoted, chol2inv, complex_crossprod, complex_det,
    complex_eigen, complex_invert, complex_matmul, complex_matrix_norm, complex_qr,
    complex_qr_apply_q, complex_qr_coef, complex_qr_q, complex_qr_r, complex_rcond, complex_schur,
    complex_solve, complex_svd, complex_tcrossprod, complex_triangular_solve, linalg, real_expm,
    real_kappa, real_matrix_norm, real_qr_apply_q, real_qr_coef, real_qr_fitted, real_qr_pivoted,
    real_qr_q, real_qr_r, real_qr_resid, real_qr_x, real_rcond, real_triangular_solve,
    slice_get_copy, slice_set_copy, sparse_cholesky, sparse_solve,
};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

// =============================================================================
// 1. Complex Matrix Conversions & Arithmetic (`%*%`, `crossprod`, `solve`, `det`)
// =============================================================================

/// Returns `true` when `val` has `typeof == "complex"`.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// `true` iff `val` is a complex atomic vector or matrix.
#[inline]
#[must_use]
pub fn is_complex_rval(val: &RVal) -> bool {
    matches!(val, RVal::Atomic(vb) if matches!(vb.storage, AtomicStorage::Complex(_)))
}

/// Converts a [`Complex64`] back into an [`RComplex`], canonicalizing `NaN` components to `RComplex::NA`
/// when produced by `NA_complex_` propagation or rank-deficient `qr.coef` slots.
///
/// # Arguments
/// * `z` - Raw [`Complex64`].
/// * `nan_as_na` - When `true`, maps any `NaN` component pair to `RComplex::NA`.
///
/// # Returns
/// Strongly-typed [`RComplex`].
#[inline]
#[must_use]
const fn complex64_to_rcomplex(z: Complex64, nan_as_na: bool) -> RComplex {
    let re = RDouble::from_f64(z.re);
    let im = RDouble::from_f64(z.im);
    let is_na = re.is_na_real() | im.is_na_real() | (nan_as_na & (z.re.is_nan() | z.im.is_nan()));
    if is_na {
        RComplex::NA
    } else {
        RComplex::new(re, im)
    }
}

/// Converts a dense numeric/logical matrix, vector, or sparse `dgCMatrix`/`lgCMatrix` into a [`DenseMatrix`].
///
/// # Arguments
/// * `x` - Input dense or sparse [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Column-major [`DenseMatrix`].
///
/// # Errors
/// Propagates CSC validation, non-2D array, or numeric coercion errors.
fn rval_or_sparse_to_dense(x: &RVal, warns: &mut Vec<&'static str>) -> RookResult<DenseMatrix> {
    if is_sparse_s4(x) {
        Ok(s4_to_csc_f64(x)?.to_dense_matrix())
    } else {
        rval_to_dense(x, warns)
    }
}

/// Converts a complex, real, or sparse matrix/vector into a [`ComplexMatrix`].
///
/// # Arguments
/// * `x` - Input [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Column-major [`ComplexMatrix`].
///
/// # Errors
/// Propagates CSC validation, non-2D array, or complex coercion errors.
fn rval_or_sparse_to_complex(x: &RVal, warns: &mut Vec<&'static str>) -> RookResult<ComplexMatrix> {
    if is_complex_rval(x) {
        rval_to_complex_matrix(x, warns)
    } else {
        Ok(ComplexMatrix::from_real(&rval_or_sparse_to_dense(
            x, warns,
        )?))
    }
}

/// Converts a [`ComplexMatrix`] into a 2-D `complex` [`RVal`] with optional `dimnames`.
///
/// # Arguments
/// * `mat` - Source [`ComplexMatrix`].
/// * `dimnames` - Optional `(rownames, colnames)`.
/// * `nan_as_na` - Whether `NaN` entries should encode as `NA_complex_`.
///
/// # Returns
/// 2-D `complex` matrix [`RVal`].
#[must_use]
pub fn complex_matrix_to_rval(
    mat: &ComplexMatrix,
    dimnames: Option<DimNamesList>,
    nan_as_na: bool,
) -> RVal {
    let mut no_na = true;
    let data: Vec<RComplex> = mat
        .data
        .iter()
        .map(|&z| {
            let rc = complex64_to_rcomplex(z, nan_as_na);
            no_na &= !rc.is_na();
            rc
        })
        .collect();
    let clean_dn = dimnames.filter(|dn| dn.iter().any(Option::is_some));
    RVal::Atomic(Rc::new(VecBox::with_no_na(
        AtomicStorage::Complex(data),
        RAttrs {
            dim: Some(vec![mat.rows, mat.cols]),
            dimnames: clean_dn,
            ..RAttrs::default()
        },
        no_na,
    )))
}

/// Converts a 2-D or 1-D [`RVal`] into a column-major [`ComplexMatrix`] (`1-D` length `n` becomes `n x 1`).
///
/// # Arguments
/// * `val` - Input complex/numeric matrix or vector [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Validated [`ComplexMatrix`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `val` has rank `!= 2` or fails complex coercion.
pub fn rval_to_complex_matrix(
    val: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<ComplexMatrix> {
    let cvec = to_cplx_vec(val, warns)?;
    let raw: Vec<Complex64> = cvec.into_iter().map(Complex64::from_rcomplex).collect();
    if let Some(dims) = val.attrs().and_then(|a| a.dim.as_ref()) {
        if dims.len() != 2 {
            return Err(rt_err("requires a numeric/complex matrix/vector"));
        }
        let nr = slice_get_copy(dims, 0, 0);
        let nc = slice_get_copy(dims, 1, 0);
        return ComplexMatrix::new(nr, nc, raw);
    }
    let n = raw.len();
    ComplexMatrix::new(n, 1, raw)
}

/// Evaluates `lhs %*% rhs` when at least one operand is a `complex` vector or matrix.
///
/// Preserves R's exact 1-D vector promotion rules (`1 x k` row vector on LHS or `k x 1` column vector on RHS).
///
/// # Arguments
/// * `lhs` - Left operand [`RVal`].
/// * `rhs` - Right operand [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// 2-D `complex` product matrix [`RVal`].
///
/// # Errors
/// Propagates conformability or coercion errors.
pub fn eval_complex_matmul_r(
    lhs: &RVal,
    rhs: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let l_cvec = to_cplx_vec(lhs, warns)?;
    let r_cvec = to_cplx_vec(rhs, warns)?;
    let l_data: Vec<Complex64> = l_cvec.into_iter().map(Complex64::from_rcomplex).collect();
    let r_data: Vec<Complex64> = r_cvec.into_iter().map(Complex64::from_rcomplex).collect();
    let l_dim = lhs.attrs().and_then(|a| a.dim.as_ref());
    let r_dim = rhs.attrs().and_then(|a| a.dim.as_ref());

    let (nr, kl, kc, nc) = match (l_dim.map(Vec::as_slice), r_dim.map(Vec::as_slice)) {
        (Some(&[r1, c1]), Some(&[r2, c2])) => (r1, c1, r2, c2),
        (None, Some(&[r2, c2])) => {
            if l_data.len() == r2 {
                (1, l_data.len(), r2, c2)
            } else if r2 == 1 {
                (l_data.len(), 1, 1, c2)
            } else {
                return Err(rt_err("non-conformable arguments"));
            }
        }
        (Some(&[r1, c1]), None) => {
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
    if kl != kc {
        return Err(rt_err("non-conformable arguments"));
    }
    let lm = ComplexMatrix {
        rows: nr,
        cols: kl,
        data: l_data,
    };
    let rm = ComplexMatrix {
        rows: kc,
        cols: nc,
        data: r_data,
    };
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
    complex_matmul(&lm, &rm)
        .map(|prod| complex_matrix_to_rval(&prod, Some(vec![row_dn, col_dn]), false))
}

/// Evaluates unconjugated `crossprod(x, y)` or `tcrossprod(x, y)` on complex matrices/vectors.
///
/// # Arguments
/// * `x` - Left matrix/vector.
/// * `y_opt` - Optional right matrix/vector (`None` uses `x`).
/// * `is_tcross` - `true` for `tcrossprod`, `false` for `crossprod`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// 2-D `complex` matrix [`RVal`].
///
/// # Errors
/// Propagates conformability errors.
pub fn eval_complex_crossprod_r(
    x: &RVal,
    y_opt: Option<&RVal>,
    is_tcross: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let mx = rval_to_complex_matrix(x, warns)?;
    let my = match y_opt {
        Some(yv) => {
            if is_tcross && yv.attrs().and_then(|a| a.dim.as_ref()).is_none() {
                let cvec = to_cplx_vec(yv, warns)?;
                let raw: Vec<Complex64> = cvec.into_iter().map(Complex64::from_rcomplex).collect();
                let len = raw.len();
                if mx.cols == len {
                    ComplexMatrix {
                        rows: 1,
                        cols: len,
                        data: raw,
                    }
                } else {
                    ComplexMatrix {
                        rows: len,
                        cols: 1,
                        data: raw,
                    }
                }
            } else {
                rval_to_complex_matrix(yv, warns)?
            }
        }
        None => mx.clone(),
    };
    let prod = if is_tcross {
        complex_tcrossprod(&mx, &my)?
    } else {
        complex_crossprod(&mx, &my)?
    };
    Ok(complex_matrix_to_rval(&prod, None, false))
}

/// Evaluates `solve(a, b)` when `a` or `b` is complex.
///
/// # Arguments
/// * `a` - Square coefficient matrix.
/// * `b_opt` - Optional right-hand side vector or matrix (`None` computes `a^{-1}`).
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Complex solution vector or 2-D matrix [`RVal`].
///
/// # Errors
/// Propagates singularity, non-square, or non-finite errors.
pub fn eval_complex_solve_r(
    a: &RVal,
    b_opt: Option<&RVal>,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let ma = rval_to_complex_matrix(a, warns)?;
    let Some(b) = b_opt else {
        let inv = complex_invert(&ma)?;
        return Ok(complex_matrix_to_rval(&inv, None, false));
    };
    let mb = rval_to_complex_matrix(b, warns)?;
    let sol = complex_solve(&ma, &mb)?;
    if b.attrs().and_then(|at| at.dim.as_ref()).is_none() {
        let vec_out: Vec<RComplex> = sol
            .data
            .into_iter()
            .map(|z| complex64_to_rcomplex(z, false))
            .collect();
        return Ok(RVal::cplx_vec(vec_out));
    }
    Ok(complex_matrix_to_rval(&sol, None, false))
}

/// Evaluates `det(x)` on a complex matrix.
///
/// # Arguments
/// * `x` - Square complex matrix.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Scalar `complex` determinant [`RVal`].
///
/// # Errors
/// Propagates non-square or non-finite errors.
pub fn eval_complex_det_r(x: &RVal, warns: &mut Vec<&'static str>) -> RookResult<RVal> {
    let cm = rval_to_complex_matrix(x, warns)?;
    let d = complex_det(&cm)?;
    Ok(RVal::cplx_vec(vec![complex64_to_rcomplex(d, false)]))
}

// =============================================================================
// 2. Phase 11.2 Extended `chol`, `chol2inv`, `forwardsolve`, `qr.*`, `eigen`,
//    `svd`, `norm`, `rcond`, `kappa`, `expm`, `Schur`, and `determinant`
// =============================================================================

/// Extracts a scalar `bool` from an optional argument, returning `default` when absent or `NULL`/`MissingArg`.
///
/// # Arguments
/// * `arg_opt` - Optional [`RVal`].
/// * `default` - Default boolean value.
/// * `name` - Parameter name for error diagnostics.
///
/// # Returns
/// Parsed boolean flag.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if the value coerces to `NA` or empty logical.
fn opt_bool_arg(arg_opt: Option<&RVal>, default: bool, name: &str) -> RookResult<bool> {
    let Some(v) = arg_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) else {
        return Ok(default);
    };
    match to_lgl_vec(v)?.first().copied() {
        Some(RLogical::True) => Ok(true),
        Some(RLogical::False) => Ok(false),
        Some(RLogical::Na) | None => Err(rt_err(format!("invalid '{name}' argument"))),
    }
}

/// Extracts a scalar `f64` from an optional argument, returning `default` when absent.
///
/// # Arguments
/// * `arg_opt` - Optional [`RVal`].
/// * `default` - Default `f64`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Parsed scalar `f64`.
///
/// # Errors
/// Propagates coercion errors.
fn opt_f64_arg(
    arg_opt: Option<&RVal>,
    default: f64,
    warns: &mut Vec<&'static str>,
) -> RookResult<f64> {
    let Some(v) = arg_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) else {
        return Ok(default);
    };
    let d = to_dbl_vec(v, warns)?
        .first()
        .copied()
        .map_or(default, RDouble::to_f64);
    Ok(d)
}

/// Extracts an optional `usize` from `arg_opt`.
///
/// # Arguments
/// * `arg_opt` - Optional [`RVal`].
/// * `warns` - Warning accumulator.
/// * `name` - Parameter name for diagnostics.
///
/// # Returns
/// `Ok(Some(usize))` when provided, `Ok(None)` when absent/`NULL`/`MissingArg`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on `NA` or negative values.
fn opt_usize_arg_plain(
    arg_opt: Option<&RVal>,
    warns: &mut Vec<&'static str>,
    name: &str,
) -> RookResult<Option<usize>> {
    let Some(v) = arg_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) else {
        return Ok(None);
    };
    let ri = to_int_vec(v, warns)?
        .first()
        .copied()
        .and_then(RInteger::to_finite_i32)
        .ok_or_else(|| rt_err(format!("invalid '{name}' argument")))?;
    let u = usize::try_from(ri).map_err(|_| rt_err(format!("invalid '{name}' argument")))?;
    Ok(Some(u))
}

/// Evaluates `chol(x, pivot = FALSE, tol = -1)` across real matrices and sparse `dgCMatrix`/`lgCMatrix`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Upper-triangular Cholesky factor (`dgCMatrix` when `x` is sparse and `!pivot`, else dense matrix with `"pivot"` and `"rank"` attributes when `pivot = TRUE`).
///
/// # Errors
/// Propagates non-square, non-SPD (when `pivot = FALSE`), or non-finite errors.
pub fn eval_chol_ext(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let pivot = opt_bool_arg(Vm::arg_by_tag_or_pos(args, "pivot", 1), false, "pivot")?;
    let tol = opt_f64_arg(Vm::arg_by_tag_or_pos(args, "tol", 2), -1.0, warns)?;

    if is_sparse_s4(x) && !pivot {
        let csc = s4_to_csc_f64(x)?;
        let sp_chol = sparse_cholesky(&csc)?;
        let upper_r = sp_chol.factor_l().transpose();
        return Ok(csc_f64_to_s4(&upper_r, extract_sparse_dimnames(x)));
    }
    let dm = rval_or_sparse_to_dense(x, warns)?;
    if !pivot {
        let c = linalg::chol(&dm)?;
        return Ok(dense_to_rval(&c, None));
    }
    let tol_opt = if tol >= 0.0 { Some(tol) } else { None };
    let PivotedCholesky {
        r,
        pivot: piv_vec,
        rank,
    } = chol_pivoted(&dm, tol_opt)?;
    let mut out = dense_to_rval(&r, None);
    let mut cow: u64 = 0;
    let piv_rval = RVal::int_vec(piv_vec.into_iter().map(RInteger::from_raw_abi).collect());
    let rank_i =
        RInteger::from_finite_i32(i32::try_from(rank).unwrap_or(0)).unwrap_or(RInteger::NA);
    let _ = out.attrs_mut(&mut cow).map(|at| {
        at.custom.insert("pivot".to_owned(), piv_rval);
        at.custom
            .insert("rank".to_owned(), RVal::scalar_int(rank_i));
    });
    Ok(out)
}

/// Evaluates `chol2inv(x, size = NCOL(x))`.
///
/// # Arguments
/// * `args` - Evaluated arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Symmetric inverse matrix $(R^T R)^{-1}$ [`RVal`].
///
/// # Errors
/// Propagates invalid `size`, zero-diagonal, or non-finite errors.
pub fn eval_chol2inv_builtin(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let dm = rval_or_sparse_to_dense(x, warns)?;
    let size = opt_usize_arg_plain(Vm::arg_by_tag_or_pos(args, "size", 1), warns, "size")?
        .unwrap_or(dm.cols);
    let inv = chol2inv(&dm, size)?;
    Ok(dense_to_rval(&inv, None))
}

/// Evaluates `backsolve(r, x, k = ncol(r), upper.tri = TRUE, transpose = FALSE)` or
/// `forwardsolve(l, x, k = ncol(l), upper.tri = FALSE, transpose = FALSE)` across real and complex inputs.
///
/// # Arguments
/// * `is_backsolve` - `true` for `backsolve`, `false` for `forwardsolve`.
/// * `args` - Evaluated arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Solution vector (when `x` is 1-D) or 2-D matrix [`RVal`].
///
/// # Errors
/// Propagates zero-diagonal, invalid `k`, or conformability errors.
pub fn eval_triangular_solve_builtin(
    is_backsolve: bool,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let first_tag = if is_backsolve { "r" } else { "l" };
    let tri_val = Vm::arg_by_tag_or_pos(args, first_tag, 0).unwrap_or(&RVal::Null);
    let rhs_val = Vm::arg_by_tag_or_pos(args, "x", 1).unwrap_or(&RVal::Null);
    let upper_tri = opt_bool_arg(
        Vm::arg_by_tag_or_pos(args, "upper.tri", 3),
        is_backsolve,
        "upper.tri",
    )?;
    let transpose = opt_bool_arg(
        Vm::arg_by_tag_or_pos(args, "transpose", 4),
        false,
        "transpose",
    )?;
    let rhs_is_1d =
        rhs_val.attrs().and_then(|a| a.dim.as_ref()).is_none() && !is_sparse_s4(rhs_val);

    if is_complex_rval(tri_val) || is_complex_rval(rhs_val) {
        let c_tri = rval_to_complex_matrix(tri_val, warns)?;
        let c_rhs = rval_to_complex_matrix(rhs_val, warns)?;
        let k = opt_usize_arg_plain(Vm::arg_by_tag_or_pos(args, "k", 2), warns, "k")?
            .unwrap_or(c_tri.cols);
        let sol = complex_triangular_solve(&c_tri, &c_rhs, k, upper_tri, transpose)?;
        if rhs_is_1d {
            let v: Vec<RComplex> = sol
                .data
                .into_iter()
                .map(|z| complex64_to_rcomplex(z, false))
                .collect();
            return Ok(RVal::cplx_vec(v));
        }
        return Ok(complex_matrix_to_rval(&sol, None, false));
    }

    let d_tri = rval_or_sparse_to_dense(tri_val, warns)?;
    let d_rhs = rval_or_sparse_to_dense(rhs_val, warns)?;
    let k =
        opt_usize_arg_plain(Vm::arg_by_tag_or_pos(args, "k", 2), warns, "k")?.unwrap_or(d_tri.cols);
    let sol = real_triangular_solve(&d_tri, &d_rhs, k, upper_tri, transpose)?;
    if rhs_is_1d {
        return Ok(RVal::dbl_vec(
            sol.data.into_iter().map(RDouble::from_f64).collect(),
        ));
    }
    Ok(dense_to_rval(&sol, None))
}

/// Evaluates `qr(x, tol = 1e-7, LAPACK = FALSE)` on real, complex, or sparse `x`.
///
/// # Arguments
/// * `args` - Evaluated arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// S3 `"qr"` list (`$qr`, `$rank`, `$qraux`, `$pivot`, plus `"useLAPACK"` attribute when `LAPACK = TRUE`).
///
/// # Errors
/// Propagates non-finite or coercion errors.
pub fn eval_qr_ext(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let tol = opt_f64_arg(Vm::arg_by_tag_or_pos(args, "tol", 1), 1e-7, warns)?;
    let use_lapack = opt_bool_arg(Vm::arg_by_tag_or_pos(args, "LAPACK", 2), false, "LAPACK")?;

    let src_dn = if is_sparse_s4(x) {
        extract_sparse_dimnames(x)
    } else {
        x.attrs().and_then(|a| a.dimnames.clone())
    };

    let (qr_val, rank, qraux_val, pivot) = if is_complex_rval(x) {
        let cm = rval_to_complex_matrix(x, warns)?;
        let cqr = complex_qr(&cm, tol, use_lapack)?;
        let permuted_dn = permute_qr_dimnames(src_dn, &cqr.pivot);
        let qv = complex_matrix_to_rval(&cqr.qr_packed, permuted_dn, false);
        let qaux = RVal::cplx_vec(
            cqr.qraux
                .into_iter()
                .map(|z| complex64_to_rcomplex(z, false))
                .collect(),
        );
        (qv, cqr.rank, qaux, cqr.pivot)
    } else {
        let dm = rval_or_sparse_to_dense(x, warns)?;
        let rqr = real_qr_pivoted(&dm, tol, use_lapack)?;
        let permuted_dn = permute_qr_dimnames(src_dn, &rqr.pivot);
        let qv = dense_to_rval(&rqr.qr_packed, permuted_dn);
        let qaux = RVal::dbl_vec(rqr.qraux.into_iter().map(RDouble::from_f64).collect());
        (qv, rqr.rank, qaux, rqr.pivot)
    };

    let rank_i =
        RInteger::from_finite_i32(i32::try_from(rank).unwrap_or(0)).unwrap_or(RInteger::NA);
    let piv_val = RVal::int_vec(pivot.into_iter().map(RInteger::from_raw_abi).collect());
    let mut custom = BTreeMap::new();
    if use_lapack {
        custom.insert("useLAPACK".to_owned(), RVal::scalar_lgl(RLogical::True));
    }
    Ok(RVal::List(Rc::new(ListBox {
        elems: vec![qr_val, RVal::scalar_int(rank_i), qraux_val, piv_val],
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(vec![
                Some("qr".to_owned()),
                Some("rank".to_owned()),
                Some("qraux".to_owned()),
                Some("pivot".to_owned()),
            ]),
            class: Some(vec!["qr".to_owned()]),
            custom,
            dim: None,
            dimnames: None,
        },
    })))
}

/// Permutes the column names of `dimnames` according to 1-based `pivot`.
///
/// # Arguments
/// * `dimnames` - Optional `(rownames, colnames)`.
/// * `pivot` - 1-based column permutation.
///
/// # Returns
/// Updated `Option<DimNamesList>`.
fn permute_qr_dimnames(dimnames: Option<DimNamesList>, pivot: &[i32]) -> Option<DimNamesList> {
    let dn = dimnames?;
    let rn = dn.first().cloned().flatten();
    let cn = dn.get(1).and_then(Option::as_ref).map(|cols| {
        pivot
            .iter()
            .map(|&p1| {
                let idx = usize::try_from(p1.saturating_sub(1)).unwrap_or(0);
                cols.get(idx).cloned().flatten()
            })
            .collect::<Vec<Option<String>>>()
    });
    Some(vec![rn, cn])
}

/// Parsed `"qr"` S3 list components (either real [`RealCompactQr`] or complex [`ComplexCompactQr`]).
enum ParsedQrObj {
    /// Real compact `QR` representation + optional pivoted column names.
    Real(
        /// Unpacked real compact `QR` factor.
        RealCompactQr,
        /// Optional pivoted column names.
        Option<Vec<Option<String>>>,
    ),
    /// Complex compact `QR` representation + optional pivoted column names.
    Complex(
        /// Unpacked complex compact `QR` factor.
        ComplexCompactQr,
        /// Optional pivoted column names.
        Option<Vec<Option<String>>>,
    ),
}

/// Validates and unpacks an S3 `"qr"` list [`RVal`] into [`ParsedQrObj`].
///
/// # Arguments
/// * `qf` - Candidate `"qr"` object.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Unpacked [`ParsedQrObj`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `qf` is not a valid `"qr"` list.
fn unpack_qr_object(qf: &RVal, warns: &mut Vec<&'static str>) -> RookResult<ParsedQrObj> {
    let RVal::List(lb) = qf else {
        return Err(rt_err("argument is not a QR object"));
    };
    let names = lb
        .attrs
        .names
        .as_ref()
        .ok_or_else(|| rt_err("malformed QR object"))?;
    let qr_pos = names
        .iter()
        .position(|c| c.as_deref() == Some("qr"))
        .ok_or_else(|| rt_err("malformed QR object"))?;
    let qraux_pos = names
        .iter()
        .position(|c| c.as_deref() == Some("qraux"))
        .ok_or_else(|| rt_err("malformed QR object"))?;
    let rank_pos = names.iter().position(|c| c.as_deref() == Some("rank"));
    let pivot_pos = names.iter().position(|c| c.as_deref() == Some("pivot"));

    let qr_elem = lb.elems.get(qr_pos).unwrap_or(&RVal::Null);
    let qraux_elem = lb.elems.get(qraux_pos).unwrap_or(&RVal::Null);
    let piv_colnames = qr_elem
        .attrs()
        .and_then(|a| a.dimnames.as_ref())
        .and_then(|dn| dn.get(1))
        .cloned()
        .flatten();
    let use_lapack = lb
        .attrs
        .custom
        .get("useLAPACK")
        .and_then(|v| to_lgl_vec(v).ok())
        .and_then(|v| v.first().copied())
        == Some(RLogical::True);

    let rank_opt = match rank_pos.and_then(|p| lb.elems.get(p)) {
        Some(rv) => to_int_vec(rv, warns)?
            .first()
            .copied()
            .and_then(RInteger::to_finite_i32)
            .and_then(|r| usize::try_from(r).ok()),
        None => None,
    };
    let pivot_opt: Option<Vec<i32>> = match pivot_pos.and_then(|p| lb.elems.get(p)) {
        Some(pv) => Some(
            to_int_vec(pv, warns)?
                .into_iter()
                .map(|ri| ri.to_finite_i32().unwrap_or(1))
                .collect(),
        ),
        None => None,
    };

    if is_complex_rval(qr_elem) || is_complex_rval(qraux_elem) {
        let cm = rval_to_complex_matrix(qr_elem, warns)?;
        let caux: Vec<Complex64> = to_cplx_vec(qraux_elem, warns)?
            .into_iter()
            .map(Complex64::from_rcomplex)
            .collect();
        let rank = rank_opt.unwrap_or_else(|| cm.rows.min(cm.cols));
        let pivot = pivot_opt.unwrap_or_else(|| {
            (1..=cm.cols)
                .map(|j| i32::try_from(j).unwrap_or(1))
                .collect()
        });
        Ok(ParsedQrObj::Complex(
            ComplexCompactQr {
                rows: cm.rows,
                cols: cm.cols,
                rank,
                qr_packed: cm,
                qraux: caux.clone(),
                tau: caux,
                pivot,
                use_lapack,
            },
            piv_colnames,
        ))
    } else {
        let dm = rval_to_dense(qr_elem, warns)?;
        let daux: Vec<f64> = to_dbl_vec(qraux_elem, warns)?
            .into_iter()
            .map(RDouble::to_f64)
            .collect();
        let rank = rank_opt.unwrap_or_else(|| dm.rows.min(dm.cols));
        let pivot = pivot_opt.unwrap_or_else(|| {
            (1..=dm.cols)
                .map(|j| i32::try_from(j).unwrap_or(1))
                .collect()
        });
        Ok(ParsedQrObj::Real(
            RealCompactQr {
                rows: dm.rows,
                cols: dm.cols,
                rank,
                qr_packed: dm,
                qraux: daux,
                pivot,
                use_lapack,
            },
            piv_colnames,
        ))
    }
}

/// Returns `true` iff `x` carries `"qr"` in its S3 class vector (`is.qr(x)`).
///
/// # Arguments
/// * `x` - Candidate [`RVal`].
///
/// # Returns
/// `true` when `inherits(x, "qr")`.
#[inline]
#[must_use]
pub fn is_qr_rval(x: &RVal) -> bool {
    x.attrs()
        .and_then(|a| a.class.as_ref())
        .is_some_and(|cl| cl.iter().any(|c| c == "qr"))
}

/// Evaluates `is.qr`, `qr.Q`, `qr.R`, `qr.X`, `qr.qy`, `qr.qty`, `qr.coef`, `qr.fitted`, `qr.resid`, and `qr.solve`.
///
/// # Arguments
/// * `name` - QR helper builtin name.
/// * `args` - Evaluated arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Computed [`RVal`].
///
/// # Errors
/// Propagates malformed QR, singular matrix, or dimension mismatch errors.
#[allow(clippy::too_many_lines)]
pub fn eval_qr_helper_builtin(
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    if name == "is.qr" {
        let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        return Ok(RVal::scalar_lgl(RLogical::from_bool(is_qr_rval(x))));
    }
    if name == "qr.solve" {
        let a = Vm::arg_by_tag_or_pos(args, "a", 0).unwrap_or(&RVal::Null);
        let qf = if is_qr_rval(a) {
            a.clone()
        } else {
            let tol = opt_f64_arg(Vm::arg_by_tag_or_pos(args, "tol", 2), 1e-7, warns)?;
            eval_qr_ext(
                &[
                    (Some("x".to_owned()), a.clone()),
                    (
                        Some("tol".to_owned()),
                        RVal::scalar_dbl(RDouble::from_f64(tol)),
                    ),
                ],
                warns,
            )?
        };
        let parsed = unpack_qr_object(&qf, warns)?;
        let (rows, cols, rank) = match &parsed {
            ParsedQrObj::Real(r, _) => (r.rows, r.cols, r.rank),
            ParsedQrObj::Complex(c, _) => (c.rows, c.cols, c.rank),
        };
        if rank < rows.min(cols) {
            return Err(rt_err("singular matrix 'a' in 'qr.solve'"));
        }
        let b_val = Vm::arg_by_tag_or_pos(args, "b", 1)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map_or_else(
                || dense_to_rval(&DenseMatrix::identity(rows), None),
                Clone::clone,
            );
        return eval_qr_helper_builtin(
            "qr.coef",
            &[(Some("qr".to_owned()), qf), (Some("y".to_owned()), b_val)],
            warns,
        );
    }

    let qf = Vm::arg_by_tag_or_pos(args, "qr", 0).unwrap_or(&RVal::Null);
    let parsed = unpack_qr_object(qf, warns)?;

    match name {
        "qr.Q" => {
            let complete = opt_bool_arg(
                Vm::arg_by_tag_or_pos(args, "complete", 1),
                false,
                "complete",
            )?;
            match parsed {
                ParsedQrObj::Real(rqr, _) => {
                    let dvec = match Vm::arg_by_tag_or_pos(args, "Dvec", 2)
                        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
                    {
                        Some(dv) => Some(
                            to_dbl_vec(dv, warns)?
                                .into_iter()
                                .map(RDouble::to_f64)
                                .collect::<Vec<f64>>(),
                        ),
                        None => None,
                    };
                    let qm = real_qr_q(&rqr, complete, dvec.as_deref())?;
                    Ok(dense_to_rval(&qm, None))
                }
                ParsedQrObj::Complex(cqr, _) => {
                    complex_qr_q(&cqr, complete).map(|qm| complex_matrix_to_rval(&qm, None, false))
                }
            }
        }
        "qr.R" => {
            let complete = opt_bool_arg(
                Vm::arg_by_tag_or_pos(args, "complete", 1),
                false,
                "complete",
            )?;
            match parsed {
                ParsedQrObj::Real(rqr, _) => Ok(dense_to_rval(&real_qr_r(&rqr, complete), None)),
                ParsedQrObj::Complex(cqr, _) => Ok(complex_matrix_to_rval(
                    &complex_qr_r(&cqr, complete),
                    None,
                    false,
                )),
            }
        }
        "qr.X" => {
            let complete = opt_bool_arg(
                Vm::arg_by_tag_or_pos(args, "complete", 1),
                false,
                "complete",
            )?;
            let ncol_opt =
                opt_usize_arg_plain(Vm::arg_by_tag_or_pos(args, "ncol", 2), warns, "ncol")?;
            match parsed {
                ParsedQrObj::Real(rqr, _) => {
                    real_qr_x(&rqr, complete, ncol_opt).map(|xm| dense_to_rval(&xm, None))
                }
                ParsedQrObj::Complex(cqr, _) => {
                    let target_ncol = ncol_opt.unwrap_or_else(|| {
                        if complete {
                            cqr.rows.max(cqr.cols)
                        } else {
                            cqr.cols
                        }
                    });
                    let need_complete = target_ncol > cqr.rows.min(cqr.cols);
                    complex_qr_q(&cqr, need_complete).and_then(|qm| {
                        let rb = complex_qr_r(&cqr, need_complete);
                        let mut r_ext = ComplexMatrix::zeros(qm.cols, target_ncol);
                        for c in 0..target_ncol.min(rb.cols) {
                            for r in 0..rb.rows.min(qm.cols) {
                                r_ext.set(r, c, rb.get(r, c));
                            }
                        }
                        for c in rb.cols..target_ncol.min(qm.cols) {
                            r_ext.set(c, c, Complex64::ONE);
                        }
                        complex_matmul(&qm, &r_ext).map(|prod| {
                            if target_ncol == cqr.cols {
                                let mut unpiv = ComplexMatrix::zeros(cqr.rows, cqr.cols);
                                for (j, &p1) in cqr.pivot.iter().enumerate() {
                                    let orig_c = usize::try_from(p1.saturating_sub(1)).unwrap_or(j);
                                    for r in 0..cqr.rows {
                                        unpiv.set(r, orig_c, prod.get(r, j));
                                    }
                                }
                                complex_matrix_to_rval(&unpiv, None, false)
                            } else {
                                complex_matrix_to_rval(&prod, None, false)
                            }
                        })
                    })
                }
            }
        }
        "qr.qy" | "qr.qty" => {
            let y_val = Vm::arg_by_tag_or_pos(args, "y", 1).unwrap_or(&RVal::Null);
            let is_adj = name == "qr.qty";
            let y_is_1d = y_val.attrs().and_then(|a| a.dim.as_ref()).is_none();
            let parsed = maybe_promote_qr_for_y(parsed, y_val);
            match parsed {
                ParsedQrObj::Real(rqr, _) => {
                    let ym = rval_to_dense(y_val, warns)?;
                    let res = real_qr_apply_q(&rqr, &ym, is_adj)?;
                    Ok(shape_like_y_real(res, y_is_1d, None))
                }
                ParsedQrObj::Complex(cqr, _) => {
                    let ym = rval_to_complex_matrix(y_val, warns)?;
                    let res = complex_qr_apply_q(&cqr, &ym, is_adj)?;
                    Ok(shape_like_y_complex(res, y_is_1d, false, None))
                }
            }
        }
        "qr.coef" => {
            let y_val = Vm::arg_by_tag_or_pos(args, "y", 1).unwrap_or(&RVal::Null);
            let y_is_1d = y_val.attrs().and_then(|a| a.dim.as_ref()).is_none();
            let parsed = maybe_promote_qr_for_y(parsed, y_val);
            match parsed {
                ParsedQrObj::Real(rqr, piv_cn) => {
                    let ym = rval_to_dense(y_val, warns)?;
                    let mut res = real_qr_coef(&rqr, &ym)?;
                    // Canonicalize `NaN` unestimated slots to `NA_real_` per R's `qr.coef`
                    for v in &mut res.data {
                        if v.is_nan() {
                            *v = RDouble::NA.to_f64();
                        }
                    }
                    let unpiv_names = unpermute_colnames(piv_cn, &rqr.pivot);
                    Ok(shape_like_y_real(res, y_is_1d, unpiv_names))
                }
                ParsedQrObj::Complex(cqr, piv_cn) => {
                    let ym = rval_to_complex_matrix(y_val, warns)?;
                    let res = complex_qr_coef(&cqr, &ym)?;
                    let unpiv_names = unpermute_colnames(piv_cn, &cqr.pivot);
                    Ok(shape_like_y_complex(res, y_is_1d, true, unpiv_names))
                }
            }
        }
        "qr.fitted" => {
            let y_val = Vm::arg_by_tag_or_pos(args, "y", 1).unwrap_or(&RVal::Null);
            let y_is_1d = y_val.attrs().and_then(|a| a.dim.as_ref()).is_none();
            let k_opt = opt_usize_arg_plain(Vm::arg_by_tag_or_pos(args, "k", 2), warns, "k")?;
            let parsed = maybe_promote_qr_for_y(parsed, y_val);
            match parsed {
                ParsedQrObj::Real(rqr, _) => {
                    let k = k_opt.unwrap_or(rqr.rank);
                    let ym = rval_to_dense(y_val, warns)?;
                    let res = real_qr_fitted(&rqr, &ym, k)?;
                    Ok(shape_like_y_real(res, y_is_1d, None))
                }
                ParsedQrObj::Complex(cqr, _) => {
                    let k = k_opt.unwrap_or(cqr.rank);
                    let ym = rval_to_complex_matrix(y_val, warns)?;
                    let res = eval_complex_qr_fitted_mat(&cqr, &ym, k)?;
                    Ok(shape_like_y_complex(res, y_is_1d, false, None))
                }
            }
        }
        _ => {
            // "qr.resid"
            let y_val = Vm::arg_by_tag_or_pos(args, "y", 1).unwrap_or(&RVal::Null);
            let y_is_1d = y_val.attrs().and_then(|a| a.dim.as_ref()).is_none();
            let parsed = maybe_promote_qr_for_y(parsed, y_val);
            match parsed {
                ParsedQrObj::Real(rqr, _) => {
                    let ym = rval_to_dense(y_val, warns)?;
                    let res = real_qr_resid(&rqr, &ym)?;
                    Ok(shape_like_y_real(res, y_is_1d, None))
                }
                ParsedQrObj::Complex(cqr, _) => {
                    let ym = rval_to_complex_matrix(y_val, warns)?;
                    let fit = eval_complex_qr_fitted_mat(
                        &cqr,
                        &ym,
                        cqr.rank.min(cqr.rows.min(cqr.cols)),
                    )?;
                    let data = ym
                        .data
                        .iter()
                        .zip(&fit.data)
                        .map(|(a, b)| a.sub(*b))
                        .collect();
                    let res = ComplexMatrix {
                        rows: ym.rows,
                        cols: ym.cols,
                        data,
                    };
                    Ok(shape_like_y_complex(res, y_is_1d, false, None))
                }
            }
        }
    }
}

/// Promotes a real [`ParsedQrObj`] to [`ParsedQrObj::Complex`] when `y_val` is complex.
///
/// # Arguments
/// * `parsed` - Unpacked `QR` object.
/// * `y_val` - Right-hand side [`RVal`].
///
/// # Returns
/// Original or complex-promoted [`ParsedQrObj`].
fn maybe_promote_qr_for_y(parsed: ParsedQrObj, y_val: &RVal) -> ParsedQrObj {
    match parsed {
        ParsedQrObj::Real(rqr, cn) if is_complex_rval(y_val) => {
            ParsedQrObj::Complex(promote_real_qr_to_complex(&rqr), cn)
        }
        ParsedQrObj::Real(rqr, cn) => ParsedQrObj::Real(rqr, cn),
        ParsedQrObj::Complex(cqr, cn) => ParsedQrObj::Complex(cqr, cn),
    }
}

/// Promotes a [`RealCompactQr`] into an equivalent [`ComplexCompactQr`].
///
/// # Arguments
/// * `rqr` - Real compact `QR`.
///
/// # Returns
/// Equivalent [`ComplexCompactQr`].
fn promote_real_qr_to_complex(rqr: &RealCompactQr) -> ComplexCompactQr {
    let tau: Vec<Complex64> = rqr.qraux.iter().map(|&t| Complex64::new(t, 0.0)).collect();
    ComplexCompactQr {
        rows: rqr.rows,
        cols: rqr.cols,
        rank: rqr.rank,
        qr_packed: ComplexMatrix::from_real(&rqr.qr_packed),
        qraux: tau.clone(),
        tau,
        pivot: rqr.pivot.clone(),
        use_lapack: rqr.use_lapack,
    }
}

/// Computes `qr.fitted(cqr, ym, k)` for a [`ComplexCompactQr`].
///
/// # Arguments
/// * `cqr` - Complex `QR` decomposition.
/// * `ym` - Right-hand side [`ComplexMatrix`].
/// * `k` - Rank truncation (`<= min(rows, cols)`).
///
/// # Returns
/// Fitted [`ComplexMatrix`].
///
/// # Errors
/// Propagates invalid `k` or row mismatch errors.
fn eval_complex_qr_fitted_mat(
    cqr: &ComplexCompactQr,
    ym: &ComplexMatrix,
    k: usize,
) -> RookResult<ComplexMatrix> {
    if k > cqr.rows.min(cqr.cols) {
        return Err(rt_err("'k' is too large in 'qr.fitted'"));
    }
    let mut qty = complex_qr_apply_q(cqr, ym, true)?;
    for col in 0..qty.cols {
        for r in k..qty.rows {
            qty.set(r, col, Complex64::ZERO);
        }
    }
    complex_qr_apply_q(cqr, &qty, false)
}

/// Unpermutes pivoted column names back into original column order.
///
/// # Arguments
/// * `piv_cn` - Optional pivoted column names.
/// * `pivot` - 1-based column permutation.
///
/// # Returns
/// Unpermuted names vector.
fn unpermute_colnames(
    piv_cn: Option<Vec<Option<String>>>,
    pivot: &[i32],
) -> Option<Vec<Option<String>>> {
    let cols = piv_cn?;
    let mut out = vec![None; cols.len()];
    for (j, &p1) in pivot.iter().enumerate() {
        let orig = usize::try_from(p1.saturating_sub(1)).unwrap_or(j);
        for slot in out.iter_mut().skip(orig).take(1) {
            *slot = cols.get(j).cloned().flatten();
        }
    }
    Some(out)
}

/// Formats a [`DenseMatrix`] as a 1-D `double` vector when `as_1d` is `true`, else as a 2-D matrix.
///
/// # Arguments
/// * `mat` - Output [`DenseMatrix`].
/// * `as_1d` - Whether input `y` was a 1-D vector.
/// * `row_names` - Optional coefficient/row names.
///
/// # Returns
/// Shaped [`RVal`].
fn shape_like_y_real(
    mat: DenseMatrix,
    as_1d: bool,
    row_names: Option<Vec<Option<String>>>,
) -> RVal {
    if as_1d {
        let data: Vec<RDouble> = mat.data.into_iter().map(RDouble::from_f64).collect();
        let no_na = data.iter().all(|d| !d.is_na_real());
        RVal::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Double(data),
            RAttrs {
                names: row_names,
                ..RAttrs::default()
            },
            no_na,
        )))
    } else {
        let dn = row_names.map(|rn| vec![Some(rn), None]);
        dense_to_rval(&mat, dn)
    }
}

/// Formats a [`ComplexMatrix`] as a 1-D `complex` vector when `as_1d` is `true`, else as a 2-D matrix.
///
/// # Arguments
/// * `mat` - Output [`ComplexMatrix`].
/// * `as_1d` - Whether input `y` was a 1-D vector.
/// * `nan_as_na` - Whether `NaN` maps to `NA_complex_`.
/// * `row_names` - Optional coefficient/row names.
///
/// # Returns
/// Shaped [`RVal`].
fn shape_like_y_complex(
    mat: ComplexMatrix,
    as_1d: bool,
    nan_as_na: bool,
    row_names: Option<Vec<Option<String>>>,
) -> RVal {
    if as_1d {
        let data: Vec<RComplex> = mat
            .data
            .into_iter()
            .map(|z| complex64_to_rcomplex(z, nan_as_na))
            .collect();
        let no_na = data.iter().all(|z| !z.is_na());
        RVal::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Complex(data),
            RAttrs {
                names: row_names,
                ..RAttrs::default()
            },
            no_na,
        )))
    } else {
        let dn = row_names.map(|rn| vec![Some(rn), None]);
        complex_matrix_to_rval(&mat, dn, nan_as_na)
    }
}

/// Checks whether a square real [`DenseMatrix`] is numerically symmetric (`|A_ij - A_ji| <= 100 * eps * ||A||_F`).
///
/// # Arguments
/// * `dm` - Square [`DenseMatrix`].
///
/// # Returns
/// `true` iff `dm` is square and numerically symmetric.
fn is_real_matrix_symmetric(dm: &DenseMatrix) -> bool {
    if dm.rows != dm.cols {
        return false;
    }
    let mut frob = 0.0_f64;
    for &v in &dm.data {
        frob = frob.hypot(v);
    }
    let tol = 100.0 * f64::EPSILON * frob.max(1.0);
    for c in 0..dm.cols {
        for r in c.saturating_add(1)..dm.rows {
            if (dm.get(r, c) - dm.get(c, r)).abs() > tol {
                return false;
            }
        }
    }
    true
}

/// Evaluates `eigen(x, symmetric, only.values = FALSE)` across symmetric/non-symmetric real and Hermitian/general complex matrices.
///
/// # Arguments
/// * `args` - Evaluated arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Named `list(values = ..., vectors = ...)`.
///
/// # Errors
/// Propagates non-square or non-finite errors.
pub fn eval_eigen_ext(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let sym_opt = match Vm::arg_by_tag_or_pos(args, "symmetric", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        Some(sv) => Some(opt_bool_arg(Some(sv), false, "symmetric")?),
        None => None,
    };
    let only_values = opt_bool_arg(
        Vm::arg_by_tag_or_pos(args, "only.values", 2),
        false,
        "only.values",
    )?;

    if is_complex_rval(x) {
        let cm = rval_to_complex_matrix(x, warns)?;
        let eig = complex_eigen(&cm, sym_opt)?;
        let vals_r = if eig.is_hermitian {
            RVal::dbl_vec(
                eig.values
                    .into_iter()
                    .map(|z| RDouble::from_f64(z.re))
                    .collect(),
            )
        } else {
            RVal::cplx_vec(
                eig.values
                    .into_iter()
                    .map(|z| complex64_to_rcomplex(z, false))
                    .collect(),
            )
        };
        let vecs_r = if only_values {
            RVal::Null
        } else {
            complex_matrix_to_rval(&eig.vectors, None, false)
        };
        return Ok(RVal::list_with_names(
            vec![vals_r, vecs_r],
            Some(vec![Some("values".to_owned()), Some("vectors".to_owned())]),
        ));
    }

    let dm = rval_or_sparse_to_dense(x, warns)?;
    let use_sym = sym_opt.unwrap_or_else(|| is_real_matrix_symmetric(&dm));
    if use_sym {
        let eig = linalg::eigen_symmetric(&dm)?;
        let vals_r = RVal::dbl_vec(eig.values.into_iter().map(RDouble::from_f64).collect());
        let vecs_r = if only_values {
            RVal::Null
        } else {
            dense_to_rval(&eig.vectors, None)
        };
        return Ok(RVal::list_with_names(
            vec![vals_r, vecs_r],
            Some(vec![Some("values".to_owned()), Some("vectors".to_owned())]),
        ));
    }

    let ceig = complex_eigen(&ComplexMatrix::from_real(&dm), Some(false))?;
    let all_real = ceig.values.iter().all(|z| z.im.abs() <= 1e-12)
        && ceig.vectors.data.iter().all(|z| z.im.abs() <= 1e-12);
    let (vals_r, vecs_r) = if all_real {
        let vr = RVal::dbl_vec(
            ceig.values
                .into_iter()
                .map(|z| RDouble::from_f64(z.re))
                .collect(),
        );
        let mr = if only_values {
            RVal::Null
        } else {
            let real_vecs = DenseMatrix {
                rows: ceig.vectors.rows,
                cols: ceig.vectors.cols,
                data: ceig.vectors.data.into_iter().map(|z| z.re).collect(),
            };
            dense_to_rval(&real_vecs, None)
        };
        (vr, mr)
    } else {
        let vr = RVal::cplx_vec(
            ceig.values
                .into_iter()
                .map(|z| complex64_to_rcomplex(z, false))
                .collect(),
        );
        let mr = if only_values {
            RVal::Null
        } else {
            complex_matrix_to_rval(&ceig.vectors, None, false)
        };
        (vr, mr)
    };
    Ok(RVal::list_with_names(
        vec![vals_r, vecs_r],
        Some(vec![Some("values".to_owned()), Some("vectors".to_owned())]),
    ))
}

/// Evaluates `svd(x, nu = min(n, p), nv = min(n, p))` across real, complex, and sparse matrices.
///
/// # Arguments
/// * `args` - Evaluated arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Named `list(d = ..., u = ..., v = ...)`.
///
/// # Errors
/// Propagates non-finite or invalid `nu`/`nv` errors.
pub fn eval_svd_ext(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    if is_complex_rval(x) {
        let cm = rval_to_complex_matrix(x, warns)?;
        let k = cm.rows.min(cm.cols);
        let nu = opt_usize_arg_plain(Vm::arg_by_tag_or_pos(args, "nu", 1), warns, "nu")?
            .unwrap_or(k)
            .min(k);
        let nv = opt_usize_arg_plain(Vm::arg_by_tag_or_pos(args, "nv", 2), warns, "nv")?
            .unwrap_or(k)
            .min(k);
        let sv = complex_svd(&cm)?;
        let u_slice = ComplexMatrix {
            rows: sv.u.rows,
            cols: nu,
            data: sv
                .u
                .data
                .into_iter()
                .take(sv.u.rows.saturating_mul(nu))
                .collect(),
        };
        let v_slice = ComplexMatrix {
            rows: sv.v.rows,
            cols: nv,
            data: sv
                .v
                .data
                .into_iter()
                .take(sv.v.rows.saturating_mul(nv))
                .collect(),
        };
        return Ok(RVal::list_with_names(
            vec![
                RVal::dbl_vec(sv.d.into_iter().map(RDouble::from_f64).collect()),
                complex_matrix_to_rval(&u_slice, None, false),
                complex_matrix_to_rval(&v_slice, None, false),
            ],
            Some(vec![
                Some("d".to_owned()),
                Some("u".to_owned()),
                Some("v".to_owned()),
            ]),
        ));
    }

    let dm = rval_or_sparse_to_dense(x, warns)?;
    let k = dm.rows.min(dm.cols);
    let nu = opt_usize_arg_plain(Vm::arg_by_tag_or_pos(args, "nu", 1), warns, "nu")?
        .unwrap_or(k)
        .min(k);
    let nv = opt_usize_arg_plain(Vm::arg_by_tag_or_pos(args, "nv", 2), warns, "nv")?
        .unwrap_or(k)
        .min(k);
    let sv = linalg::svd(&dm)?;
    let u_slice = DenseMatrix {
        rows: sv.u.rows,
        cols: nu,
        data: sv
            .u
            .data
            .into_iter()
            .take(sv.u.rows.saturating_mul(nu))
            .collect(),
    };
    let v_slice = DenseMatrix {
        rows: sv.v.rows,
        cols: nv,
        data: sv
            .v
            .data
            .into_iter()
            .take(sv.v.rows.saturating_mul(nv))
            .collect(),
    };
    Ok(RVal::list_with_names(
        vec![
            RVal::dbl_vec(sv.d.into_iter().map(RDouble::from_f64).collect()),
            dense_to_rval(&u_slice, None),
            dense_to_rval(&v_slice, None),
        ],
        Some(vec![
            Some("d".to_owned()),
            Some("u".to_owned()),
            Some("v".to_owned()),
        ]),
    ))
}

/// Parses an optional character norm specifier (`"O"`, `"I"`, `"F"`, `"M"`, `"2"`) into [`MatrixNormKind`].
///
/// # Arguments
/// * `arg_opt` - Optional character vector [`RVal`] (takes first element per `match.arg`).
/// * `default_str` - Default norm designator when `arg_opt` is omitted/`NULL`.
///
/// # Returns
/// Parsed [`MatrixNormKind`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on invalid norm string.
fn parse_norm_kind_arg(arg_opt: Option<&RVal>, default_str: &str) -> RookResult<MatrixNormKind> {
    let Some(v) = arg_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) else {
        return MatrixNormKind::from_r_str(default_str);
    };
    let chrs = to_chr_vec(v)?;
    let s = chrs
        .first()
        .and_then(Option::as_deref)
        .unwrap_or(default_str);
    MatrixNormKind::from_r_str(s)
}

/// Evaluates `norm`, `rcond`, `kappa`, `kappa.default`, `expm`, `Schur`, and `determinant`.
///
/// # Arguments
/// * `name` - Builtin name.
/// * `args` - Evaluated arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Computed [`RVal`].
///
/// # Errors
/// Propagates domain, non-square, or non-finite errors.
#[allow(clippy::too_many_lines)]
pub fn eval_matrix_analysis_builtin(
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    match name {
        "norm" => {
            let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
            let kind = parse_norm_kind_arg(Vm::arg_by_tag_or_pos(args, "type", 1), "O")?;
            let val = if is_complex_rval(x) {
                complex_matrix_norm(&rval_to_complex_matrix(x, warns)?, kind)?
            } else {
                real_matrix_norm(&rval_or_sparse_to_dense(x, warns)?, kind)?
            };
            Ok(RVal::scalar_dbl(RDouble::from_f64(val)))
        }
        "rcond" => {
            let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
            let kind = parse_norm_kind_arg(Vm::arg_by_tag_or_pos(args, "norm", 1), "O")?;
            let triangular = opt_bool_arg(
                Vm::arg_by_tag_or_pos(args, "triangular", 2),
                false,
                "triangular",
            )?;
            let val = if is_complex_rval(x) {
                complex_rcond(&rval_to_complex_matrix(x, warns)?, kind, triangular)?
            } else {
                real_rcond(&rval_or_sparse_to_dense(x, warns)?, kind, triangular)?
            };
            Ok(RVal::scalar_dbl(RDouble::from_f64(val)))
        }
        "kappa" | "kappa.default" => {
            let z = Vm::arg_by_tag_or_pos(args, "z", 0).unwrap_or(&RVal::Null);
            let exact = opt_bool_arg(Vm::arg_by_tag_or_pos(args, "exact", 1), false, "exact")?;
            let def_norm = if exact { "2" } else { "O" };
            let kind = parse_norm_kind_arg(Vm::arg_by_tag_or_pos(args, "norm", 2), def_norm)?;
            let dm = rval_or_sparse_to_dense(z, warns)?;
            let val = real_kappa(&dm, exact, kind)?;
            Ok(RVal::scalar_dbl(RDouble::from_f64(val)))
        }
        "expm" => {
            let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
            let dm = rval_or_sparse_to_dense(x, warns)?;
            let res = real_expm(&dm)?;
            Ok(dense_to_rval(&res, None))
        }
        "Schur" => {
            let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
            let vectors = opt_bool_arg(Vm::arg_by_tag_or_pos(args, "vectors", 1), true, "vectors")?;
            let cm = rval_or_sparse_to_complex(x, warns)?;
            let sch = complex_schur(&cm)?;
            let t_val = complex_matrix_to_rval(&sch.t, None, false);
            let ev_val = RVal::cplx_vec(
                sch.values
                    .into_iter()
                    .map(|z| complex64_to_rcomplex(z, false))
                    .collect(),
            );
            if vectors {
                let q_val = complex_matrix_to_rval(&sch.q, None, false);
                Ok(RVal::list_with_names(
                    vec![t_val, q_val, ev_val],
                    Some(vec![
                        Some("T".to_owned()),
                        Some("Q".to_owned()),
                        Some("EValues".to_owned()),
                    ]),
                ))
            } else {
                Ok(RVal::list_with_names(
                    vec![t_val, ev_val],
                    Some(vec![Some("T".to_owned()), Some("EValues".to_owned())]),
                ))
            }
        }
        _ => {
            // "determinant"
            let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
            let logarithm = opt_bool_arg(
                Vm::arg_by_tag_or_pos(args, "logarithm", 1),
                true,
                "logarithm",
            )?;
            let dm = rval_or_sparse_to_dense(x, warns)?;
            let d = linalg::det(&dm)?;
            let sign_i = if d > 0.0 {
                1_i32
            } else if d < 0.0 {
                -1_i32
            } else {
                0_i32
            };
            let abs_d = d.abs();
            let mod_v = if logarithm { abs_d.ln() } else { abs_d };
            let mut mod_rval = RVal::scalar_dbl(RDouble::from_f64(mod_v));
            let mut cow: u64 = 0;
            let _ = mod_rval.attrs_mut(&mut cow).map(|at| {
                at.custom.insert(
                    "logarithm".to_owned(),
                    RVal::scalar_lgl(RLogical::from_bool(logarithm)),
                );
            });
            let sign_rval = RVal::scalar_int(RInteger::from_raw_abi(sign_i));
            Ok(RVal::List(Rc::new(ListBox {
                elems: vec![mod_rval, sign_rval],
                is_pairlist: false,
                is_expr_vec: false,
                attrs: RAttrs {
                    names: Some(vec![Some("modulus".to_owned()), Some("sign".to_owned())]),
                    class: Some(vec!["det".to_owned()]),
                    ..RAttrs::default()
                },
            })))
        }
    }
}

// =============================================================================
// 3. Phase 11.3 Sparse `dgCMatrix` & `lgCMatrix` S4 Classes, Constructors, & Ops
// =============================================================================

/// Registers `"Matrix"`, `"CsparseMatrix"`, `"dgCMatrix"`, and `"lgCMatrix"` in `vm.s4_classes`.
///
/// Does not bump `vm.s4_dispatch_epoch`, preserving `O(1)` unclassed fast-plan guards at startup.
///
/// # Arguments
/// * `vm` - Target [`Vm`].
pub fn register_builtin_sparse_s4_classes(vm: &mut Vm) {
    let default_dimnames = RVal::list_with_names(vec![RVal::Null, RVal::Null], None);
    let default_dim = RVal::int_vec(vec![RInteger::ZERO, RInteger::ZERO]);
    let default_p = RVal::int_vec(vec![RInteger::ZERO]);

    let mut matrix_slots = BTreeMap::new();
    matrix_slots.insert("Dim".to_owned(), "integer".to_owned());
    matrix_slots.insert("Dimnames".to_owned(), "list".to_owned());
    let mut matrix_proto = BTreeMap::new();
    matrix_proto.insert("Dim".to_owned(), default_dim.clone());
    matrix_proto.insert("Dimnames".to_owned(), default_dimnames.clone());
    vm.s4_classes.insert(
        "Matrix".to_owned(),
        S4ClassDef {
            name: "Matrix".to_owned(),
            slots: matrix_slots,
            contains: Vec::new(),
            is_virtual: true,
            union_members: Vec::new(),
            prototype: matrix_proto,
            validity: None,
            sealed: false,
            is_old_class: false,
        },
    );

    let mut csparse_slots = BTreeMap::new();
    csparse_slots.insert("i".to_owned(), "integer".to_owned());
    csparse_slots.insert("p".to_owned(), "integer".to_owned());
    csparse_slots.insert("Dim".to_owned(), "integer".to_owned());
    csparse_slots.insert("Dimnames".to_owned(), "list".to_owned());
    let mut csparse_proto = BTreeMap::new();
    csparse_proto.insert("i".to_owned(), RVal::int_vec(Vec::new()));
    csparse_proto.insert("p".to_owned(), default_p);
    csparse_proto.insert("Dim".to_owned(), default_dim);
    csparse_proto.insert("Dimnames".to_owned(), default_dimnames);
    vm.s4_classes.insert(
        "CsparseMatrix".to_owned(),
        S4ClassDef {
            name: "CsparseMatrix".to_owned(),
            slots: csparse_slots.clone(),
            contains: vec!["Matrix".to_owned()],
            is_virtual: true,
            union_members: Vec::new(),
            prototype: csparse_proto.clone(),
            validity: None,
            sealed: false,
            is_old_class: false,
        },
    );

    let mut dgc_slots = csparse_slots.clone();
    dgc_slots.insert("x".to_owned(), "numeric".to_owned());
    dgc_slots.insert("factors".to_owned(), "list".to_owned());
    let mut dgc_proto = csparse_proto.clone();
    dgc_proto.insert("x".to_owned(), RVal::dbl_vec(Vec::new()));
    dgc_proto.insert(
        "factors".to_owned(),
        RVal::list_with_names(Vec::new(), None),
    );
    vm.s4_classes.insert(
        "dgCMatrix".to_owned(),
        S4ClassDef {
            name: "dgCMatrix".to_owned(),
            slots: dgc_slots,
            contains: vec!["CsparseMatrix".to_owned()],
            is_virtual: false,
            union_members: Vec::new(),
            prototype: dgc_proto,
            validity: Some(RVal::Builtin(".rook_validate_sparse_csc".to_owned())),
            sealed: false,
            is_old_class: false,
        },
    );

    let mut lgc_slots = csparse_slots;
    lgc_slots.insert("x".to_owned(), "logical".to_owned());
    lgc_slots.insert("factors".to_owned(), "list".to_owned());
    let mut lgc_proto = csparse_proto;
    lgc_proto.insert("x".to_owned(), RVal::lgl_vec(Vec::new()));
    lgc_proto.insert(
        "factors".to_owned(),
        RVal::list_with_names(Vec::new(), None),
    );
    vm.s4_classes.insert(
        "lgCMatrix".to_owned(),
        S4ClassDef {
            name: "lgCMatrix".to_owned(),
            slots: lgc_slots,
            contains: vec!["CsparseMatrix".to_owned()],
            is_virtual: false,
            union_members: Vec::new(),
            prototype: lgc_proto,
            validity: Some(RVal::Builtin(".rook_validate_sparse_csc".to_owned())),
            sealed: false,
            is_old_class: false,
        },
    );
}

/// Extracts `Some(&Rc<S4Box>)` when `val` is [`RVal::S4`], or `None` for all other variants.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// Optional reference to the underlying [`Rc<S4Box>`].
#[inline]
const fn as_s4_rc(val: &RVal) -> Option<&Rc<S4Box>> {
    match val {
        RVal::S4(rc) => Some(rc),
        RVal::Null
        | RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => None,
    }
}

/// Returns `true` when `val` is an S4 `"dgCMatrix"` or `"lgCMatrix"` instance.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// `true` iff `val` is [`RVal::S4`] with `class_name` `"dgCMatrix"` or `"lgCMatrix"`.
#[inline]
#[must_use]
pub fn is_sparse_s4(val: &RVal) -> bool {
    as_s4_rc(val).is_some_and(|s4| s4.class_name == "dgCMatrix" || s4.class_name == "lgCMatrix")
}

/// Returns `true` when `val` is specifically an S4 `"lgCMatrix"`.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// `true` iff `val` is `"lgCMatrix"`.
#[inline]
#[must_use]
pub fn is_lgc_s4(val: &RVal) -> bool {
    as_s4_rc(val).is_some_and(|s4| s4.class_name == "lgCMatrix")
}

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

/// Extracted `((nrow, ncol), p, i)` CSC index slots from an [`S4Box`].
type CscIndexSlots = ((usize, usize), Vec<i32>, Vec<i32>);

/// Extracts `(nrow, ncol, p_vec, i_vec)` from the `@Dim`, `@p`, and `@i` slots of an [`S4Box`].
///
/// # Arguments
/// * `s4` - Sparse matrix [`S4Box`].
///
/// # Returns
/// `((nrow, ncol), p, i)`.
///
/// # Errors
/// Returns [`rook_error::RookError`] if `@Dim` does not contain 2 non-negative finite integers or `@i`/`@p` contain `NA`.
fn extract_csc_index_slots(s4: &S4Box) -> RookResult<CscIndexSlots> {
    let mut warns = Vec::new();
    let dim_val = s4.slots.get("Dim").unwrap_or(&RVal::Null);
    let dim_ints = to_int_vec(dim_val, &mut warns)?;
    if dim_ints.len() != 2 {
        return Err(rook_error::RookError::SparseDimensionMismatch {
            detail: format!("'Dim' slot must have length 2 (got {})", dim_ints.len()),
        });
    }
    let nrow = slice_get_copy(&dim_ints, 0, RInteger::NA)
        .to_finite_i32()
        .and_then(|v| usize::try_from(v).ok())
        .ok_or_else(|| rook_error::RookError::SparseDimensionMismatch {
            detail: "negative or NA 'nrow' in @Dim".to_owned(),
        })?;
    let ncol = slice_get_copy(&dim_ints, 1, RInteger::NA)
        .to_finite_i32()
        .and_then(|v| usize::try_from(v).ok())
        .ok_or_else(|| rook_error::RookError::SparseDimensionMismatch {
            detail: "negative or NA 'ncol' in @Dim".to_owned(),
        })?;

    let p_val = s4.slots.get("p").unwrap_or(&RVal::Null);
    let mut p_vec = Vec::new();
    for ri in to_int_vec(p_val, &mut warns)? {
        let v =
            ri.to_finite_i32()
                .ok_or_else(|| rook_error::RookError::SparseDimensionMismatch {
                    detail: "@p slot cannot contain NA".to_owned(),
                })?;
        p_vec.push(v);
    }

    let i_val = s4.slots.get("i").unwrap_or(&RVal::Null);
    let mut i_vec = Vec::new();
    for ri in to_int_vec(i_val, &mut warns)? {
        let v =
            ri.to_finite_i32()
                .ok_or_else(|| rook_error::RookError::SparseDimensionMismatch {
                    detail: "@i slot cannot contain NA".to_owned(),
                })?;
        i_vec.push(v);
    }
    Ok(((nrow, ncol), p_vec, i_vec))
}

/// Unpacks a `"dgCMatrix"` or `"lgCMatrix"` [`RVal`] into a validated [`CscMatrix<f64>`].
///
/// # Arguments
/// * `val` - Sparse S4 [`RVal`].
///
/// # Returns
/// Validated [`CscMatrix<f64>`].
///
/// # Errors
/// Propagates [`rook_error::RookError::SparseDimensionMismatch`] on invalid slots.
pub fn s4_to_csc_f64(val: &RVal) -> RookResult<CscMatrix<f64>> {
    let RVal::S4(s4) = val else {
        return Err(rt_err("expected a sparse dgCMatrix or lgCMatrix"));
    };
    if s4.class_name == "lgCMatrix" {
        return Ok(s4_to_csc_lgl(val)?.to_f64_csc());
    }
    let (dim, p, i) = extract_csc_index_slots(s4)?;
    let mut warns = Vec::new();
    let x_val = s4.slots.get("x").unwrap_or(&RVal::Null);
    let x: Vec<f64> = to_dbl_vec(x_val, &mut warns)?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    CscMatrix::new(dim, p, i, x)
}

/// Unpacks an `"lgCMatrix"` [`RVal`] into a validated [`CscMatrix<RLogical>`].
///
/// # Arguments
/// * `val` - Sparse `"lgCMatrix"` [`RVal`].
///
/// # Returns
/// Validated [`CscMatrix<RLogical>`].
///
/// # Errors
/// Propagates [`rook_error::RookError::SparseDimensionMismatch`] on invalid slots.
pub fn s4_to_csc_lgl(val: &RVal) -> RookResult<CscMatrix<RLogical>> {
    let RVal::S4(s4) = val else {
        return Err(rt_err("expected an lgCMatrix"));
    };
    let (dim, p, i) = extract_csc_index_slots(s4)?;
    let x_val = s4.slots.get("x").unwrap_or(&RVal::Null);
    let x = to_lgl_vec(x_val)?;
    CscMatrix::new(dim, p, i, x)
}

/// Encodes `Option<DimNamesList>` into the canonical length-2 `@Dimnames` S4 slot `list(rn, cn)`.
///
/// # Arguments
/// * `dimnames` - Optional `(rownames, colnames)`.
///
/// # Returns
/// 2-element `list` [`RVal`].
fn build_s4_dimnames_slot(dimnames: Option<DimNamesList>) -> RVal {
    let mut it = dimnames.unwrap_or_default().into_iter();
    let rn = it.next().flatten().map_or(RVal::Null, RVal::chr_vec);
    let cn = it.next().flatten().map_or(RVal::Null, RVal::chr_vec);
    RVal::list_with_names(vec![rn, cn], None)
}

/// Extracts `Option<DimNamesList>` from a sparse S4 matrix's `@Dimnames` slot.
///
/// # Arguments
/// * `val` - Sparse S4 [`RVal`].
///
/// # Returns
/// `Some(vec![rn, cn])` when at least one axis has names, otherwise `None`.
#[must_use]
pub fn extract_sparse_dimnames(val: &RVal) -> Option<DimNamesList> {
    let RVal::S4(s4) = val else {
        return None;
    };
    let Some(RVal::List(lb)) = s4.slots.get("Dimnames") else {
        return None;
    };
    let rn = match lb.elems.first() {
        Some(v) if !matches!(v, RVal::Null) => to_chr_vec(v).ok(),
        _ => None,
    };
    let cn = match lb.elems.get(1) {
        Some(v) if !matches!(v, RVal::Null) => to_chr_vec(v).ok(),
        _ => None,
    };
    if rn.is_none() && cn.is_none() {
        None
    } else {
        Some(vec![rn, cn])
    }
}

/// Wraps a [`CscMatrix<f64>`] as an S4 `"dgCMatrix"` [`RVal`].
///
/// # Arguments
/// * `csc` - Validated numeric [`CscMatrix<f64>`].
/// * `dimnames` - Optional `(rownames, colnames)`.
///
/// # Returns
/// S4 `"dgCMatrix"` [`RVal`].
#[must_use]
pub fn csc_f64_to_s4(csc: &CscMatrix<f64>, dimnames: Option<DimNamesList>) -> RVal {
    let (nr, nc) = csc.dim();
    let mut slots = BTreeMap::new();
    slots.insert(
        "i".to_owned(),
        RVal::int_vec(csc.i.iter().copied().map(RInteger::from_raw_abi).collect()),
    );
    slots.insert(
        "p".to_owned(),
        RVal::int_vec(csc.p.iter().copied().map(RInteger::from_raw_abi).collect()),
    );
    slots.insert(
        "x".to_owned(),
        RVal::dbl_vec(csc.x.iter().copied().map(RDouble::from_f64).collect()),
    );
    slots.insert(
        "Dim".to_owned(),
        RVal::int_vec(vec![
            RInteger::from_raw_abi(i32::try_from(nr).unwrap_or(0)),
            RInteger::from_raw_abi(i32::try_from(nc).unwrap_or(0)),
        ]),
    );
    slots.insert("Dimnames".to_owned(), build_s4_dimnames_slot(dimnames));
    slots.insert(
        "factors".to_owned(),
        RVal::list_with_names(Vec::new(), None),
    );
    RVal::S4(Rc::new(S4Box {
        class_name: "dgCMatrix".to_owned(),
        slots,
    }))
}

/// Wraps a [`CscMatrix<RLogical>`] as an S4 `"lgCMatrix"` [`RVal`].
///
/// # Arguments
/// * `csc` - Validated logical [`CscMatrix<RLogical>`].
/// * `dimnames` - Optional `(rownames, colnames)`.
///
/// # Returns
/// S4 `"lgCMatrix"` [`RVal`].
#[must_use]
pub fn csc_lgl_to_s4(csc: &CscMatrix<RLogical>, dimnames: Option<DimNamesList>) -> RVal {
    let (nr, nc) = csc.dim();
    let mut slots = BTreeMap::new();
    slots.insert(
        "i".to_owned(),
        RVal::int_vec(csc.i.iter().copied().map(RInteger::from_raw_abi).collect()),
    );
    slots.insert(
        "p".to_owned(),
        RVal::int_vec(csc.p.iter().copied().map(RInteger::from_raw_abi).collect()),
    );
    slots.insert("x".to_owned(), RVal::lgl_vec(csc.x.clone()));
    slots.insert(
        "Dim".to_owned(),
        RVal::int_vec(vec![
            RInteger::from_raw_abi(i32::try_from(nr).unwrap_or(0)),
            RInteger::from_raw_abi(i32::try_from(nc).unwrap_or(0)),
        ]),
    );
    slots.insert("Dimnames".to_owned(), build_s4_dimnames_slot(dimnames));
    slots.insert(
        "factors".to_owned(),
        RVal::list_with_names(Vec::new(), None),
    );
    RVal::S4(Rc::new(S4Box {
        class_name: "lgCMatrix".to_owned(),
        slots,
    }))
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
#[allow(clippy::too_many_lines)]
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
    let symmetric = opt_bool_arg(
        Vm::arg_by_tag_or_pos(args, "symmetric", 6),
        false,
        "symmetric",
    )?;
    let index1 = opt_bool_arg(Vm::arg_by_tag_or_pos(args, "index1", 7), true, "index1")?;
    let base_shift: i32 = i32::from(index1);

    let i_raw = match i_opt {
        Some(iv) => to_int_vec(iv, warns)?,
        None => return Err(rt_err("argument 'i' is required in 'sparseMatrix'")),
    };
    let mut rows_zb = Vec::with_capacity(i_raw.len());
    let mut max_r: usize = 0;
    for ri in i_raw {
        let v = ri
            .to_finite_i32()
            .and_then(|n| n.checked_sub(base_shift))
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| rt_err("'i' contains NA or out-of-range index in 'sparseMatrix'"))?;
        max_r = max_r.max(v.saturating_add(1));
        rows_zb.push(v);
    }

    // Compressed `(i, p, x)` form when `p` is supplied and `j` is omitted:
    if let Some(pv) = p_opt
        && j_opt.is_none()
    {
        let mut p_vec = Vec::new();
        for ri in to_int_vec(pv, warns)? {
            let v = ri
                .to_finite_i32()
                .ok_or_else(|| rt_err("'p' cannot contain NA in 'sparseMatrix'"))?;
            p_vec.push(v);
        }
        let infer_nc = p_vec.len().saturating_sub(1);
        let (nr, nc) = parse_explicit_or_inferred_dims(dims_opt, (max_r, infer_nc), warns)?;
        let dn = parse_dimnames_arg(dn_val, &[nr, nc])?;
        let i_i32: Vec<i32> = rows_zb
            .iter()
            .map(|&r| i32::try_from(r).unwrap_or(0))
            .collect();
        return match x_opt {
            None => {
                let x = vec![RLogical::True; i_i32.len()];
                Ok(csc_lgl_to_s4(
                    &CscMatrix::new((nr, nc), p_vec, i_i32, x)?,
                    dn,
                ))
            }
            Some(xv) if xv.typeof_str() == "logical" => {
                let x = recycle_sparse_x_lgl(to_lgl_vec(xv).unwrap_or_default(), i_i32.len())?;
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
                let x = recycle_sparse_x_f64(raw_x, i_i32.len())?;
                Ok(csc_f64_to_s4(
                    &CscMatrix::new((nr, nc), p_vec, i_i32, x)?,
                    dn,
                ))
            }
        };
    }

    let j_val = j_opt.ok_or_else(|| rt_err("must specify 'j' or 'p' in 'sparseMatrix'"))?;
    let mut cols_zb = Vec::new();
    let mut max_c: usize = 0;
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
        let m = max_r.max(max_c);
        (m, m)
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
            let csc = CscMatrix::from_triplets((nr, nc), &rows_zb, &cols_zb, &vals, true)?;
            Ok(csc_lgl_to_s4(&csc, dn))
        }
        Some(xv) if xv.typeof_str() == "logical" => {
            let mut vals = recycle_sparse_x_lgl(to_lgl_vec(xv).unwrap_or_default(), rows_zb.len())?;
            if symmetric {
                mirror_symmetric_triplets(&mut rows_zb, &mut cols_zb, &mut vals);
            }
            let csc = CscMatrix::from_triplets((nr, nc), &rows_zb, &cols_zb, &vals, true)?;
            Ok(csc_lgl_to_s4(&csc, dn))
        }
        Some(xv) => {
            let raw_x: Vec<f64> = to_dbl_vec(xv, warns)?
                .into_iter()
                .map(RDouble::to_f64)
                .collect();
            let mut vals = recycle_sparse_x_f64(raw_x, rows_zb.len())?;
            if symmetric {
                mirror_symmetric_triplets(&mut rows_zb, &mut cols_zb, &mut vals);
            }
            let csc = CscMatrix::from_triplets((nr, nc), &rows_zb, &cols_zb, &vals, true)?;
            Ok(csc_f64_to_s4(&csc, dn))
        }
    }
}

/// Parses optional `dims = c(nr, nc)` or returns `inferred`.
///
/// # Arguments
/// * `dims_opt` - Optional 2-element integer vector.
/// * `inferred` - Fallback `(nrow, ncol)`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `(nrow, ncol)`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on malformed or negative `dims`.
fn parse_explicit_or_inferred_dims(
    dims_opt: Option<&RVal>,
    inferred: (usize, usize),
    warns: &mut Vec<&'static str>,
) -> RookResult<(usize, usize)> {
    let Some(dv) = dims_opt else {
        return Ok(inferred);
    };
    let ints = to_int_vec(dv, warns)?;
    if ints.len() != 2 {
        return Err(rt_err("'dims' must have length 2"));
    }
    let nr = slice_get_copy(&ints, 0, RInteger::NA)
        .to_finite_i32()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| rt_err("invalid 'dims' in 'sparseMatrix'"))?;
    let nc = slice_get_copy(&ints, 1, RInteger::NA)
        .to_finite_i32()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| rt_err("invalid 'dims' in 'sparseMatrix'"))?;
    Ok((nr, nc))
}

/// Recycles a length-`1` or length-`n` `f64` vector to length `n`.
///
/// # Arguments
/// * `vals` - Input values.
/// * `n` - Target triplet length.
///
/// # Returns
/// Vector of length `n`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `vals.len()` is neither `n` nor `1`.
fn recycle_sparse_x_f64(vals: Vec<f64>, n: usize) -> RookResult<Vec<f64>> {
    if vals.len() == n {
        return Ok(vals);
    }
    if vals.len() == 1 {
        return Ok(vec![slice_get_copy(&vals, 0, 0.0); n]);
    }
    Err(rt_err(
        "'x' must have length 1 or length(i) in 'sparseMatrix'",
    ))
}

/// Recycles a length-`1` or length-`n` [`RLogical`] vector to length `n`.
///
/// # Arguments
/// * `vals` - Input logical values.
/// * `n` - Target triplet length.
///
/// # Returns
/// Vector of length `n`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `vals.len()` is neither `n` nor `1`.
fn recycle_sparse_x_lgl(vals: Vec<RLogical>, n: usize) -> RookResult<Vec<RLogical>> {
    if vals.len() == n {
        return Ok(vals);
    }
    if vals.len() == 1 {
        return Ok(vec![slice_get_copy(&vals, 0, RLogical::False); n]);
    }
    Err(rt_err(
        "'x' must have length 1 or length(i) in 'sparseMatrix'",
    ))
}

/// Mirrors off-diagonal triplets `(r, c, v)` (`r != c`) by appending `(c, r, v)`.
///
/// # Arguments
/// * `rows` - Mutable row index buffer.
/// * `cols` - Mutable col index buffer.
/// * `vals` - Mutable value buffer.
fn mirror_symmetric_triplets<T: rook_rt::SparseScalar>(
    rows: &mut Vec<usize>,
    cols: &mut Vec<usize>,
    vals: &mut Vec<T>,
) {
    let orig_len = rows.len();
    for idx in 0..orig_len {
        let r = slice_get_copy(rows, idx, 0);
        let c = slice_get_copy(cols, idx, 0);
        if r != c {
            let v = slice_get_copy(vals, idx, T::zero());
            rows.push(c);
            cols.push(r);
            vals.push(v);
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
/// Sparse S4 `"dgCMatrix"` / `"lgCMatrix"` (when `sparse = TRUE` or auto-selected) or dense matrix [`RVal`].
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
        Some(sv) => Some(opt_bool_arg(Some(sv), true, "sparse")?),
        None => None,
    };

    if is_sparse_s4(data) {
        if sparse_opt == Some(false) {
            return sparse_as_matrix(data);
        }
        return Ok(data.clone());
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
        let byrow = opt_bool_arg(Vm::arg_by_tag_or_pos(args, "byrow", 3), false, "byrow")?;
        let dn = Vm::arg_by_tag_or_pos(args, "dimnames", 4).unwrap_or(&RVal::Null);
        eval_matrix(data, nrow_opt, ncol_opt, byrow, dn, warns)?
    };

    let dims = dense
        .attrs()
        .and_then(|a| a.dim.clone())
        .unwrap_or_default();
    let nr = slice_get_copy(&dims, 0, 0);
    let nc = slice_get_copy(&dims, 1, 0);
    let dn = dense.attrs().and_then(|a| a.dimnames.clone());

    if dense.typeof_str() == "logical" {
        let lgls = to_lgl_vec(&dense).unwrap_or_default();
        let use_sparse = sparse_opt.unwrap_or_else(|| {
            let zeros = lgls.iter().filter(|&&l| l == RLogical::False).count();
            zeros.saturating_mul(2) >= lgls.len()
        });
        if !use_sparse {
            return Ok(dense);
        }
        return CscMatrix::from_dense_col_major(nr, nc, &lgls).map(|csc| csc_lgl_to_s4(&csc, dn));
    }

    let dbls: Vec<f64> = to_dbl_vec(&dense, warns)?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    let use_sparse = sparse_opt.unwrap_or_else(|| {
        let zeros = dbls.iter().filter(|&&v| v == 0.0).count();
        zeros.saturating_mul(2) >= dbls.len()
    });
    if !use_sparse {
        return Ok(dense);
    }
    CscMatrix::from_dense_col_major(nr, nc, &dbls).map(|csc| csc_f64_to_s4(&csc, dn))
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
            let n = n_opt.unwrap_or(lgls.len());
            let csc = CscMatrix::diagonal(n, &lgls)?;
            Ok(csc_lgl_to_s4(&csc, None))
        }
        Some(xv) => {
            let dbls: Vec<f64> = to_dbl_vec(xv, warns)?
                .into_iter()
                .map(RDouble::to_f64)
                .collect();
            let n = n_opt.unwrap_or(dbls.len());
            let csc = CscMatrix::diagonal(n, &dbls)?;
            Ok(csc_f64_to_s4(&csc, None))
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
/// Scalar `integer` count (or `NA_integer_` when `na.counted = NA` and `NA` entries exist).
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

/// Returns `dim(x)` (`integer(2)`) for a sparse S4 matrix.
///
/// # Arguments
/// * `val` - Sparse S4 [`RVal`].
///
/// # Returns
/// `@Dim` integer vector [`RVal`].
#[must_use]
pub fn sparse_dim_rval(val: &RVal) -> RVal {
    as_s4_rc(val)
        .and_then(|s4| s4.slots.get("Dim").cloned())
        .unwrap_or(RVal::Null)
}

/// Returns `nrow * ncol` (`length(x)`) for a sparse S4 matrix.
///
/// # Arguments
/// * `val` - Sparse S4 [`RVal`].
///
/// # Returns
/// Total matrix cell count.
#[must_use]
pub fn sparse_length_u64(val: &RVal) -> u64 {
    let mut warns = Vec::new();
    as_s4_rc(val)
        .and_then(|s4| s4.slots.get("Dim"))
        .and_then(|d| to_int_vec(d, &mut warns).ok())
        .and_then(|ints| {
            ints.first()
                .and_then(|i| i.to_finite_i32())
                .zip(ints.get(1).and_then(|i| i.to_finite_i32()))
                .map(|(r, c)| {
                    u64::try_from(r)
                        .unwrap_or(0)
                        .saturating_mul(u64::try_from(c).unwrap_or(0))
                })
        })
        .unwrap_or(1)
}

/// Returns `dimnames(x)` for a sparse S4 matrix (`NULL` when both axes are `NULL`).
///
/// # Arguments
/// * `val` - Sparse S4 [`RVal`].
///
/// # Returns
/// `NULL` or 2-element `list` [`RVal`].
#[must_use]
pub fn sparse_dimnames_rval(val: &RVal) -> RVal {
    extract_sparse_dimnames(val).map_or(RVal::Null, |dn| build_s4_dimnames_slot(Some(dn)))
}

/// Updates `@Dimnames` on a sparse S4 matrix (`dimnames(x) <- value`).
///
/// # Arguments
/// * `x` - Sparse S4 [`RVal`].
/// * `val` - Replacement `NULL` or 2-element `list`.
/// * `cow_copies` - COW copy counter.
///
/// # Returns
/// Updated sparse S4 [`RVal`].
///
/// # Errors
/// Propagates invalid `dimnames` length errors.
pub fn set_sparse_dimnames(x: &RVal, val: &RVal, cow_copies: &mut u64) -> RookResult<RVal> {
    let is_shared = as_s4_rc(x).is_some_and(|rc| Rc::strong_count(rc) > 1);
    if is_lgc_s4(x) {
        let csc = s4_to_csc_lgl(x)?;
        let dims: [usize; 2] = csc.dim().into();
        let parsed = parse_dimnames_arg(val, &dims)?;
        *cow_copies = cow_copies.saturating_add(u64::from(is_shared));
        Ok(csc_lgl_to_s4(&csc, parsed))
    } else {
        let csc = s4_to_csc_f64(x)?;
        let dims: [usize; 2] = csc.dim().into();
        let parsed = parse_dimnames_arg(val, &dims)?;
        *cow_copies = cow_copies.saturating_add(u64::from(is_shared));
        Ok(csc_f64_to_s4(&csc, parsed))
    }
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
    let csc = s4_to_csc_f64(val)?;
    Ok(dense_to_rval(&csc.to_dense_matrix(), dn))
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
    let swapped_dn = extract_sparse_dimnames(val).map(|dn| {
        let rn = dn.first().cloned().flatten();
        let cn = dn.get(1).cloned().flatten();
        vec![cn, rn]
    });
    if is_lgc_s4(val) {
        let t_csc = s4_to_csc_lgl(val)?.transpose();
        return Ok(csc_lgl_to_s4(&t_csc, swapped_dn));
    }
    let t_csc = s4_to_csc_f64(val)?.transpose();
    Ok(csc_f64_to_s4(&t_csc, swapped_dn))
}

/// Evaluates `rowSums`, `colSums`, `rowMeans`, or `colMeans` on a sparse S4 matrix in `O(nnz)` time.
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
            // Subtract count of stored `NA`/`NaN` entries along each row/column from `inner`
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
                        let prev = slice_get_copy(&na_counts, key, 0);
                        slice_set_copy(&mut na_counts, key, prev.saturating_add(1));
                    }
                }
            }
            for (k, s) in sums.iter_mut().enumerate() {
                let valid = inner.saturating_sub(slice_get_copy(&na_counts, k, 0));
                *s = if valid == 0 {
                    f64::NAN
                } else {
                    *s / rook_rt::usize_to_f64(valid)
                };
            }
        } else {
            let denom = rook_rt::usize_to_f64(inner);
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
        let out: Vec<RLogical> = (0..k).map(|d| csc.get_or_zero(d, d)).collect();
        return Ok(RVal::lgl_vec(out));
    }
    let csc = s4_to_csc_f64(val)?;
    let k = csc.nrow().min(csc.ncol());
    let out: Vec<RDouble> = (0..k)
        .map(|d| RDouble::from_f64(csc.get_or_zero(d, d)))
        .collect();
    Ok(RVal::dbl_vec(out))
}

/// Evaluates `lhs %*% rhs` when at least one operand is a sparse S4 matrix.
///
/// - `sparse %*% sparse` -> returns sparse `"dgCMatrix"` via Gustavson `SpGEMM`!
/// - `sparse %*% dense` / `dense %*% sparse` -> returns dense 2-D matrix!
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
            let a = s4_to_csc_f64(lhs)?;
            let b = s4_to_csc_f64(rhs)?;
            let prod = a.spgemm(&b)?;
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
            let prod = a.matmul_dense_rhs(&b)?;
            Ok(dense_to_rval(&prod, None))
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
            let prod = b.matmul_dense_lhs(&a)?;
            Ok(dense_to_rval(&prod, None))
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
            let a = s4_to_csc_f64(x)?;
            let b = s4_to_csc_f64(y)?;
            let prod = if is_tcross {
                a.tcrossprod(Some(&b))?
            } else {
                a.crossprod(Some(&b))?
            };
            Ok(csc_f64_to_s4(&prod, None))
        }
        Some(y) => {
            if is_tcross {
                let ty = if is_sparse_s4(y) {
                    sparse_transpose(y)?
                } else {
                    crate::arrays::eval_transpose(y, warns)?
                };
                eval_sparse_matmul_r(x, &ty, warns)
            } else {
                let tx = if is_sparse_s4(x) {
                    sparse_transpose(x)?
                } else {
                    crate::arrays::eval_transpose(x, warns)?
                };
                eval_sparse_matmul_r(&tx, y, warns)
            }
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
    let sp_a_res = if is_sparse_s4(a) {
        s4_to_csc_f64(a)
    } else {
        rval_to_dense(a, warns).and_then(|dm| CscMatrix::from_dense_matrix(&dm))
    };
    let sp_a = sp_a_res?;
    let Some(b) = b_opt else {
        let inv = sparse_solve(&sp_a, None)?;
        return Ok(dense_to_rval(&inv, None));
    };
    let b_is_1d = b.attrs().and_then(|at| at.dim.as_ref()).is_none() && !is_sparse_s4(b);
    let mb = rval_or_sparse_to_dense(b, warns)?;
    let sol = sparse_solve(&sp_a, Some(&mb))?;
    if b_is_1d {
        return Ok(RVal::dbl_vec(
            sol.data.into_iter().map(RDouble::from_f64).collect(),
        ));
    }
    Ok(dense_to_rval(&sol, None))
}

/// Evaluates `[` subsetting on a sparse S4 `"dgCMatrix"` or `"lgCMatrix"`.
///
/// Supports 2-D `m[i, j, drop = ...]` (returning sparse S4 when 2-D is kept, or 1-D atomic vector
/// when `drop = TRUE` and either axis has length `1`) and 1-D linear indexing `m[idx]`.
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
        // 1-D column-major vector indexing `m[k]`
        let mut flat = sparse_as_matrix(base)?;
        let mut cow: u64 = 0;
        let _ = flat.attrs_mut(&mut cow).map(|at| {
            at.dim = None;
            at.dimnames = None;
        });
        return crate::subset::eval_subset_single(&flat, subscripts, drop, warns);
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

    if is_lgc_s4(base) {
        let csc = s4_to_csc_lgl(base)?;
        let (nr, nc) = csc.dim();
        let r_indices = resolve_sparse_axis_indices(
            subscripts.first().unwrap_or(&RVal::MissingArg),
            nr,
            rn_slice,
            warns,
        )?;
        let c_indices = resolve_sparse_axis_indices(
            subscripts.get(1).unwrap_or(&RVal::MissingArg),
            nc,
            cn_slice,
            warns,
        )?;
        return csc.get_submatrix(&r_indices, &c_indices).map(|sub| {
            if drop && (sub.nrow() == 1 || sub.ncol() == 1) {
                RVal::lgl_vec(sub.to_dense_col_major())
            } else {
                let sub_dn = dn
                    .as_ref()
                    .map(|src| slice_sparse_dimnames(src, &r_indices, &c_indices));
                csc_lgl_to_s4(&sub, sub_dn)
            }
        });
    }

    let csc = s4_to_csc_f64(base)?;
    let (nr, nc) = csc.dim();
    let r_indices = resolve_sparse_axis_indices(
        subscripts.first().unwrap_or(&RVal::MissingArg),
        nr,
        rn_slice,
        warns,
    )?;
    let c_indices = resolve_sparse_axis_indices(
        subscripts.get(1).unwrap_or(&RVal::MissingArg),
        nc,
        cn_slice,
        warns,
    )?;
    csc.get_submatrix(&r_indices, &c_indices).map(|sub| {
        if drop && (sub.nrow() == 1 || sub.ncol() == 1) {
            let dbls: Vec<RDouble> = sub
                .to_dense_col_major()
                .into_iter()
                .map(RDouble::from_f64)
                .collect();
            RVal::dbl_vec(dbls)
        } else {
            let sub_dn = dn
                .as_ref()
                .map(|src| slice_sparse_dimnames(src, &r_indices, &c_indices));
            csc_f64_to_s4(&sub, sub_dn)
        }
    })
}

/// Resolves a single axis subscript on a sparse matrix of extent `axis_len`, rejecting out-of-bounds/`NA` indices per `Matrix::`.
///
/// # Arguments
/// * `sub` - Subscript [`RVal`].
/// * `axis_len` - Axis extent (`nrow` or `ncol`).
/// * `axis_names` - Optional axis names for character indexing.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Zero-based selected indices.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on out-of-bounds or `NA` subscripts.
fn resolve_sparse_axis_indices(
    sub: &RVal,
    axis_len: usize,
    axis_names: Option<&[Option<String>]>,
    warns: &mut Vec<&'static str>,
) -> RookResult<Vec<usize>> {
    let slots = resolve_1d_slots(sub, axis_len, axis_names, true, warns)?;
    let mut out = Vec::with_capacity(slots.len());
    for sl in slots {
        let Some(p) = sl.pos else {
            return Err(rt_err(
                "subscript out of bounds or NA in sparse matrix indexing",
            ));
        };
        out.push(p);
    }
    Ok(out)
}

/// Slices `(rownames, colnames)` using `(r_indices, c_indices)`.
///
/// # Arguments
/// * `src` - Source `DimNamesList`.
/// * `r_indices` - Selected 0-based rows.
/// * `c_indices` - Selected 0-based columns.
///
/// # Returns
/// Sliced `DimNamesList`.
fn slice_sparse_dimnames(
    src: &DimNamesList,
    r_indices: &[usize],
    c_indices: &[usize],
) -> DimNamesList {
    let rn = src.first().and_then(Option::as_ref).map(|nms| {
        r_indices
            .iter()
            .map(|&i| nms.get(i).cloned().flatten())
            .collect()
    });
    let cn = src.get(1).and_then(Option::as_ref).map(|nms| {
        c_indices
            .iter()
            .map(|&j| nms.get(j).cloned().flatten())
            .collect()
    });
    vec![rn, cn]
}

/// Performs `[<-` subassignment on a sparse S4 `"dgCMatrix"` or `"lgCMatrix"`.
///
/// Supports 2-D `m[i, j] <- rhs` and 1-D `m[idx] <- rhs`, maintaining CSC sorted row indices
/// and monotonic column pointers while pruning overwritten zeros.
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
        crate::subset::apply_subassign_single(&mut dense, subscripts, rhs, cow_copies, warns)?;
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

    if is_lgc_s4(target) && matches!(rank_of(rhs), Ok(CoerceRank::Logical)) {
        let mut csc = s4_to_csc_lgl(target)?;
        let (nr, nc) = csc.dim();
        let r_idx = resolve_sparse_axis_indices(
            subscripts.first().unwrap_or(&RVal::MissingArg),
            nr,
            rn_slice,
            warns,
        )?;
        let c_idx = resolve_sparse_axis_indices(
            subscripts.get(1).unwrap_or(&RVal::MissingArg),
            nc,
            cn_slice,
            warns,
        )?;
        let vals = to_lgl_vec(rhs).unwrap_or_default();
        csc.set_submatrix(&r_idx, &c_idx, &vals)?;
        *target = csc_lgl_to_s4(&csc, dn);
        return Ok(());
    }

    let mut csc = s4_to_csc_f64(target)?;
    let (nr, nc) = csc.dim();
    let r_idx = resolve_sparse_axis_indices(
        subscripts.first().unwrap_or(&RVal::MissingArg),
        nr,
        rn_slice,
        warns,
    )?;
    let c_idx = resolve_sparse_axis_indices(
        subscripts.get(1).unwrap_or(&RVal::MissingArg),
        nc,
        cn_slice,
        warns,
    )?;
    let vals: Vec<f64> = to_dbl_vec(rhs, warns)?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    csc.set_submatrix(&r_idx, &c_idx, &vals)?;
    *target = csc_f64_to_s4(&csc, dn);
    Ok(())
}

/// Formats a `"dgCMatrix"` or `"lgCMatrix"` [`S4Box`] in clean `Matrix::` grid style (`"."` for structural zeros).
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
        let Ok(csc) = s4_to_csc_lgl(&val) else {
            return format!("An invalid sparse object of class \"{}\"", s4.class_name);
        };
        let (r_cnt, c_cnt) = csc.dim();
        let mut out = format!(
            "{r_cnt} x {c_cnt} sparse Matrix of class \"{}\"",
            s4.class_name
        );
        let preview_r = r_cnt.min(20);
        let preview_c = c_cnt.min(20);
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
    } else {
        let Ok(csc) = s4_to_csc_f64(&val) else {
            return format!("An invalid sparse object of class \"{}\"", s4.class_name);
        };
        let (r_cnt, c_cnt) = csc.dim();
        let mut out = format!(
            "{r_cnt} x {c_cnt} sparse Matrix of class \"{}\"",
            s4.class_name
        );
        let preview_r = r_cnt.min(20);
        let preview_c = c_cnt.min(20);
        for r in 0..preview_r {
            let _ = write!(out, "\n[{},]", r.saturating_add(1));
            for c in 0..preview_c {
                let target_r = i32::try_from(r).unwrap_or(-1);
                let (st, en) = csc.col_range(c);
                let col_rows = csc.i.get(st..en).unwrap_or(&[]);
                if let Ok(rel) = col_rows.binary_search(&target_r) {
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
}
