// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Complex/pivoted `LAPACK` and sparse `dgCMatrix` / `lgCMatrix` builtins.

/// Complex dense matrix operations (`%*%`, `crossprod`, `solve`, `det`, `eigen`, `svd`).
///
pub mod complex_dense;
/// Pivoted `chol`, `chol2inv`, `backsolve`/`forwardsolve`, `qr.*`, `norm`/`rcond`/`kappa`, `expm`, and `Schur`.
///
pub mod qr_chol_norms;
/// Sparse `dgCMatrix`/`lgCMatrix` constructors, arithmetic, reductions, subsetting, and formatting.
///
pub mod sparse_dgc;

pub use complex_dense::{
    eval_complex_crossprod_r, eval_complex_det_r, eval_complex_matmul_r, eval_complex_solve_r,
    eval_eigen_ext, eval_svd_ext, is_complex_rval,
};
pub use qr_chol_norms::{
    eval_chol_ext, eval_chol2inv_builtin, eval_matrix_analysis_builtin, eval_qr_ext,
    eval_qr_helper_builtin, eval_triangular_solve_builtin, is_qr_rval,
};
pub use rook_eval_core::core_types::{
    csc_f64_to_s4, csc_lgl_to_s4, extract_sparse_dimnames, is_lgc_s4, is_sparse_s4,
    register_builtin_sparse_s4_classes, s4_to_csc_f64, s4_to_csc_lgl, set_sparse_dimnames,
    sparse_dim_rval, sparse_dimnames_rval, sparse_length_u64,
};
pub use sparse_dgc::{
    apply_sparse_subassign, eval_diagonal_constructor, eval_matrix_pkg_constructor,
    eval_nnzero_builtin, eval_sparse_crossprod_r, eval_sparse_matmul_r,
    eval_sparse_matrix_constructor, eval_sparse_solve_r, eval_sparse_subset,
    eval_validate_sparse_csc, format_sparse_s4, sparse_as_matrix, sparse_diag_extract,
    sparse_row_col_stat, sparse_transpose,
};

use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_eval_core::arrays::{dense_to_rval, rval_to_dense};
use rook_eval_core::coerce::{to_cplx_vec, to_dbl_vec, to_int_vec, to_lgl_vec};
use rook_eval_core::subset::resolve_1d_slots;
use rook_eval_core::value::{
    AtomicStorage, DimNamesList, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err,
};
use rook_eval_core::vm::Vm;
use rook_rt_linalg::{
    Complex64, ComplexCompactQr, ComplexMatrix, DenseMatrix, RealCompactQr, SparseScalar,
    slice_get_copy,
};
use std::rc::Rc;

/// Converts a [`Complex64`] back into an [`RComplex`], canonicalizing `NaN` components to `RComplex::NA`.
///
/// # Arguments
/// * `z` - Raw [`Complex64`].
/// * `nan_as_na` - When `true`, maps any `NaN` component pair to `RComplex::NA`.
///
/// # Returns
/// Strongly-typed [`RComplex`].
#[inline]
#[must_use]
pub(super) const fn complex64_to_rcomplex(z: Complex64, nan_as_na: bool) -> RComplex {
    let re = RDouble::from_f64(z.re);
    let im = RDouble::from_f64(z.im);
    if re.is_na_real() | im.is_na_real() | (nan_as_na & (z.re.is_nan() | z.im.is_nan())) {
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
pub(super) fn rval_or_sparse_to_dense(
    x: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<DenseMatrix> {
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
pub(super) fn rval_or_sparse_to_complex(
    x: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<ComplexMatrix> {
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

/// Converts a 2-D or 1-D [`RVal`] into a column-major [`ComplexMatrix`] (`1-D` length `n` -> `n x 1`).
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
    let raw: Vec<Complex64> = to_cplx_vec(val, warns)?
        .into_iter()
        .map(Complex64::from_rcomplex)
        .collect();
    if let Some(dims) = val.attrs().and_then(|a| a.dim.as_ref()) {
        if dims.len() != 2 {
            return Err(rt_err("requires a numeric/complex matrix/vector"));
        }
        return ComplexMatrix::new(slice_get_copy(dims, 0, 0), slice_get_copy(dims, 1, 0), raw);
    }
    ComplexMatrix::new(raw.len(), 1, raw)
}

/// Extracts a scalar `bool` from an optional argument, returning `default` when absent.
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
pub(super) fn opt_lgl_flag(arg_opt: Option<&RVal>, default: bool, name: &str) -> RookResult<bool> {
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
pub(super) fn opt_f64_arg(
    arg_opt: Option<&RVal>,
    default: f64,
    warns: &mut Vec<&'static str>,
) -> RookResult<f64> {
    let Some(v) = arg_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) else {
        return Ok(default);
    };
    Ok(to_dbl_vec(v, warns)?
        .first()
        .copied()
        .map_or(default, RDouble::to_f64))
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
pub(super) fn opt_usize_arg_plain(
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
    usize::try_from(ri)
        .map(Some)
        .map_err(|_| rt_err(format!("invalid '{name}' argument")))
}

/// Parsed `"qr"` S3 list components (either real [`RealCompactQr`] or complex [`ComplexCompactQr`]).
pub(super) enum ParsedQrObj {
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

/// Permutes the column names of `dimnames` according to 1-based `pivot`.
///
/// # Arguments
/// * `dimnames` - Optional `(rownames, colnames)`.
/// * `pivot` - 1-based column permutation.
///
/// # Returns
/// Updated `Option<DimNamesList>`.
pub(super) fn permute_qr_dimnames(
    dimnames: Option<DimNamesList>,
    pivot: &[i32],
) -> Option<DimNamesList> {
    let dn = dimnames?;
    let rn = dn.first().cloned().flatten();
    let cn = dn.get(1).and_then(Option::as_ref).map(|cols| {
        pivot
            .iter()
            .map(|&p1| {
                cols.get(usize::try_from(p1.saturating_sub(1)).unwrap_or(0))
                    .cloned()
                    .flatten()
            })
            .collect()
    });
    Some(vec![rn, cn])
}

/// Unpermutes pivoted column names back into original column order.
///
/// # Arguments
/// * `piv_cn` - Optional pivoted column names.
/// * `pivot` - 1-based column permutation.
///
/// # Returns
/// Unpermuted names vector.
pub(super) fn unpermute_colnames(
    piv_cn: Option<Vec<Option<String>>>,
    pivot: &[i32],
) -> Option<Vec<Option<String>>> {
    let cols = piv_cn?;
    let mut out = vec![None; cols.len()];
    for (j, &p1) in pivot.iter().enumerate() {
        let orig = usize::try_from(p1.saturating_sub(1)).unwrap_or(j);
        let _ = out
            .get_mut(orig)
            .map(|slot| *slot = cols.get(j).cloned().flatten());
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
pub(super) fn shape_like_y_real(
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
        dense_to_rval(&mat, row_names.map(|rn| vec![Some(rn), None]))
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
pub(super) fn shape_like_y_complex(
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
        complex_matrix_to_rval(&mat, row_names.map(|rn| vec![Some(rn), None]), nan_as_na)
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
pub(super) fn parse_explicit_or_inferred_dims(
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

/// Recycles a length-`1` or length-`n` sparse value vector to length `n`.
///
/// # Arguments
/// * `vals` - Input scalar or vector values.
/// * `n` - Target triplet length.
///
/// # Returns
/// Recycled vector of length `n`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `vals.len()` is neither `n` nor `1`.
pub(super) fn recycle_sparse_x<T: SparseScalar>(vals: Vec<T>, n: usize) -> RookResult<Vec<T>> {
    if vals.len() == n {
        Ok(vals)
    } else if vals.len() == 1 {
        Ok(vec![slice_get_copy(&vals, 0, T::zero()); n])
    } else {
        Err(rt_err(
            "'x' must have length 1 or length(i) in 'sparseMatrix'",
        ))
    }
}

/// Mirrors off-diagonal triplets `(r, c, v)` (`r != c`) by appending `(c, r, v)`.
///
/// # Arguments
/// * `rows` - Mutable row index buffer.
/// * `cols` - Mutable col index buffer.
/// * `vals` - Mutable value buffer.
pub(super) fn mirror_symmetric_triplets<T: SparseScalar>(
    rows: &mut Vec<usize>,
    cols: &mut Vec<usize>,
    vals: &mut Vec<T>,
) {
    let orig_len = rows.len();
    for idx in 0..orig_len {
        let (r, c) = (slice_get_copy(rows, idx, 0), slice_get_copy(cols, idx, 0));
        if r != c {
            rows.push(c);
            cols.push(r);
            vals.push(slice_get_copy(vals, idx, T::zero()));
        }
    }
}

/// Resolves a single axis subscript on a sparse matrix of extent `axis_len`.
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
pub(super) fn resolve_sparse_axis_indices(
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
pub(super) fn slice_sparse_dimnames(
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

/// Returns `true` if `name` is a complex/pivoted `LAPACK` or sparse `Matrix` builtin.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` when handled by [`eval_linalg_sparse_builtin`].
#[must_use]
pub fn is_linalg_sparse_builtin(name: &str) -> bool {
    matches!(
        name,
        "backsolve"
            | "forwardsolve"
            | "chol"
            | "chol2inv"
            | "qr"
            | "is.qr"
            | "qr.Q"
            | "qr.R"
            | "qr.X"
            | "qr.qy"
            | "qr.qty"
            | "qr.coef"
            | "qr.fitted"
            | "qr.resid"
            | "qr.solve"
            | "eigen"
            | "svd"
            | "norm"
            | "rcond"
            | "kappa"
            | "kappa.default"
            | "expm"
            | "Schur"
            | "determinant"
            | "sparseMatrix"
            | "Matrix"
            | "Diagonal"
            | "nnzero"
            | ".rook_validate_sparse_csc"
    )
}

/// Evaluates a complex/pivoted `LAPACK` or sparse `Matrix` builtin.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin function name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates singularity, conformability, or CSC validation errors.
pub fn eval_linalg_sparse_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let mut warns = Vec::new();
    let res = match name {
        "backsolve" | "forwardsolve" => {
            eval_triangular_solve_builtin(name == "backsolve", args, &mut warns)?
        }
        "chol" => eval_chol_ext(args, &mut warns)?,
        "chol2inv" => eval_chol2inv_builtin(args, &mut warns)?,
        "qr" => eval_qr_ext(args, &mut warns)?,
        "is.qr" | "qr.Q" | "qr.R" | "qr.X" | "qr.qy" | "qr.qty" | "qr.coef" | "qr.fitted"
        | "qr.resid" | "qr.solve" => eval_qr_helper_builtin(name, args, &mut warns)?,
        "eigen" => eval_eigen_ext(args, &mut warns)?,
        "svd" => eval_svd_ext(args, &mut warns)?,
        "norm" | "rcond" | "kappa" | "kappa.default" | "expm" | "Schur" | "determinant" => {
            eval_matrix_analysis_builtin(name, args, &mut warns)?
        }
        "sparseMatrix" => eval_sparse_matrix_constructor(args, &mut warns)?,
        "Matrix" => eval_matrix_pkg_constructor(args, &mut warns)?,
        "Diagonal" => eval_diagonal_constructor(args, &mut warns)?,
        "nnzero" => eval_nnzero_builtin(args, &mut warns)?,
        _ => eval_validate_sparse_csc(args),
    };
    vm.flush_warnings(warns, env_id)
        .map(|()| EvalOutput::vis(res))
}
