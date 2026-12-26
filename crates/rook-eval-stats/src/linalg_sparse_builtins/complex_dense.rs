// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Complex dense matrix operations (`%*%`, `crossprod`, `solve`, `det`, `eigen`, `svd`).

use super::{
    complex_matrix_to_rval, complex64_to_rcomplex, opt_lgl_flag, opt_usize_arg_plain,
    rval_or_sparse_to_dense, rval_to_complex_matrix,
};
use rook_core::{RComplex, RDouble};
use rook_error::RookResult;
use rook_eval_core::arrays::dense_to_rval;
use rook_eval_core::coerce::to_cplx_vec;
use rook_eval_core::value::{AtomicStorage, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_linalg::{
    Complex64, ComplexMatrix, DenseMatrix, complex_crossprod, complex_det, complex_eigen,
    complex_invert, complex_matmul, complex_solve, complex_svd, complex_tcrossprod, linalg,
};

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

/// Evaluates `lhs %*% rhs` when at least one operand is a `complex` vector or matrix.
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
    let l_data: Vec<Complex64> = to_cplx_vec(lhs, warns)?
        .into_iter()
        .map(Complex64::from_rcomplex)
        .collect();
    let r_data: Vec<Complex64> = to_cplx_vec(rhs, warns)?
        .into_iter()
        .map(Complex64::from_rcomplex)
        .collect();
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
    let row_dn = l_dim.and_then(|_| {
        lhs.attrs()
            .and_then(|a| a.dimnames.as_ref())
            .and_then(|dn| dn.first())
            .cloned()
            .flatten()
    });
    let col_dn = r_dim.and_then(|_| {
        rhs.attrs()
            .and_then(|a| a.dimnames.as_ref())
            .and_then(|dn| dn.get(1))
            .cloned()
            .flatten()
    });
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
                let raw: Vec<Complex64> = to_cplx_vec(yv, warns)?
                    .into_iter()
                    .map(Complex64::from_rcomplex)
                    .collect();
                let len = raw.len();
                let (rows, cols) = if mx.cols == len { (1, len) } else { (len, 1) };
                ComplexMatrix {
                    rows,
                    cols,
                    data: raw,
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

/// Checks whether a square real [`DenseMatrix`] is numerically symmetric.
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

/// Evaluates non-symmetric real `eigen(dm, symmetric = FALSE, only.values)`.
///
/// # Arguments
/// * `dm` - Real square [`DenseMatrix`].
/// * `only_values` - Omit eigenvectors when `true`.
///
/// # Returns
/// Named `list(values, vectors)` [`RVal`].
///
/// # Errors
/// Propagates `LAPACK` non-convergence or non-square errors.
fn eval_real_nonsymmetric_eigen(dm: &DenseMatrix, only_values: bool) -> RookResult<RVal> {
    let ceig = complex_eigen(&ComplexMatrix::from_real(dm), Some(false))?;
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

/// Evaluates `eigen(x, symmetric, only.values = FALSE)` across real, complex, and sparse matrices.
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
        Some(sv) => Some(opt_lgl_flag(Some(sv), false, "symmetric")?),
        None => None,
    };
    let only_values = opt_lgl_flag(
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
    if sym_opt.unwrap_or_else(|| is_real_matrix_symmetric(&dm)) {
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
    eval_real_nonsymmetric_eigen(&dm, only_values)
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
    let out_names = Some(vec![
        Some("d".to_owned()),
        Some("u".to_owned()),
        Some("v".to_owned()),
    ]);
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
            out_names,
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
        out_names,
    ))
}
