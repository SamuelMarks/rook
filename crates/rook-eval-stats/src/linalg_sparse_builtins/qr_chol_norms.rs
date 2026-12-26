// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pivoted `chol`, `chol2inv`, `backsolve`/`forwardsolve`, `qr.*`, `norm`/`rcond`/`kappa`, `expm`, and `Schur`.

use super::{
    ParsedQrObj, complex_matrix_to_rval, complex64_to_rcomplex, csc_f64_to_s4,
    extract_sparse_dimnames, is_complex_rval, is_sparse_s4, opt_f64_arg, opt_lgl_flag,
    opt_usize_arg_plain, permute_qr_dimnames, rval_or_sparse_to_complex, rval_or_sparse_to_dense,
    rval_to_complex_matrix, s4_to_csc_f64, shape_like_y_complex, shape_like_y_real,
    unpermute_colnames,
};
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_eval_core::arrays::{dense_to_rval, rval_to_dense};
use rook_eval_core::coerce::{to_chr_vec, to_cplx_vec, to_dbl_vec, to_int_vec, to_lgl_vec};
use rook_eval_core::value::{ListBox, RAttrs, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_linalg::{
    Complex64, ComplexCompactQr, ComplexMatrix, DenseMatrix, MatrixNormKind, PivotedCholesky,
    RealCompactQr, chol_pivoted, chol2inv, complex_matmul, complex_matrix_norm, complex_qr,
    complex_qr_apply_q, complex_qr_coef, complex_qr_q, complex_qr_r, complex_rcond, complex_schur,
    complex_triangular_solve, linalg, real_expm, real_kappa, real_matrix_norm, real_qr_apply_q,
    real_qr_coef, real_qr_fitted, real_qr_pivoted, real_qr_q, real_qr_r, real_qr_resid, real_qr_x,
    real_rcond, real_triangular_solve, sparse_cholesky,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Evaluates `chol(x, pivot = FALSE, tol = -1)` across real and sparse `dgCMatrix`/`lgCMatrix`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Upper-triangular Cholesky factor [`RVal`].
///
/// # Errors
/// Propagates non-square, non-SPD (when `pivot = FALSE`), or non-finite errors.
pub fn eval_chol_ext(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let pivot = opt_lgl_flag(Vm::arg_by_tag_or_pos(args, "pivot", 1), false, "pivot")?;
    let tol = opt_f64_arg(Vm::arg_by_tag_or_pos(args, "tol", 2), -1.0, warns)?;

    if is_sparse_s4(x) && !pivot {
        let upper_r = sparse_cholesky(&s4_to_csc_f64(x)?)?.factor_l().transpose();
        return Ok(csc_f64_to_s4(&upper_r, extract_sparse_dimnames(x)));
    }
    let dm = rval_or_sparse_to_dense(x, warns)?;
    if !pivot {
        return Ok(dense_to_rval(&linalg::chol(&dm)?, None));
    }
    let PivotedCholesky {
        r,
        pivot: piv_vec,
        rank,
    } = chol_pivoted(&dm, (tol >= 0.0).then_some(tol))?;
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
    let dm = rval_or_sparse_to_dense(
        Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null),
        warns,
    )?;
    let size = opt_usize_arg_plain(Vm::arg_by_tag_or_pos(args, "size", 1), warns, "size")?
        .unwrap_or(dm.cols);
    Ok(dense_to_rval(&chol2inv(&dm, size)?, None))
}

/// Evaluates `backsolve` (`is_backsolve = true`) or `forwardsolve` (`is_backsolve = false`).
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
    let upper_tri = opt_lgl_flag(
        Vm::arg_by_tag_or_pos(args, "upper.tri", 3),
        is_backsolve,
        "upper.tri",
    )?;
    let transpose = opt_lgl_flag(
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
/// S3 `"qr"` list [`RVal`].
///
/// # Errors
/// Propagates non-finite or coercion errors.
pub fn eval_qr_ext(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let tol = opt_f64_arg(Vm::arg_by_tag_or_pos(args, "tol", 1), 1e-7, warns)?;
    let use_lapack = opt_lgl_flag(Vm::arg_by_tag_or_pos(args, "LAPACK", 2), false, "LAPACK")?;
    let src_dn = if is_sparse_s4(x) {
        extract_sparse_dimnames(x)
    } else {
        x.attrs().and_then(|a| a.dimnames.clone())
    };

    let (qr_val, rank, qraux_val, pivot) = if is_complex_rval(x) {
        let cqr = complex_qr(&rval_to_complex_matrix(x, warns)?, tol, use_lapack)?;
        let qv = complex_matrix_to_rval(
            &cqr.qr_packed,
            permute_qr_dimnames(src_dn, &cqr.pivot),
            false,
        );
        let qaux = RVal::cplx_vec(
            cqr.qraux
                .into_iter()
                .map(|z| complex64_to_rcomplex(z, false))
                .collect(),
        );
        (qv, cqr.rank, qaux, cqr.pivot)
    } else {
        let rqr = real_qr_pivoted(&rval_or_sparse_to_dense(x, warns)?, tol, use_lapack)?;
        let qv = dense_to_rval(&rqr.qr_packed, permute_qr_dimnames(src_dn, &rqr.pivot));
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
            names: Some(
                ["qr", "rank", "qraux", "pivot"]
                    .into_iter()
                    .map(|s| Some(s.to_owned()))
                    .collect(),
            ),
            class: Some(vec!["qr".to_owned()]),
            custom,
            dim: None,
            dimnames: None,
        },
    })))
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

    let rank_opt = match names
        .iter()
        .position(|c| c.as_deref() == Some("rank"))
        .and_then(|p| lb.elems.get(p))
    {
        Some(rv) => to_int_vec(rv, warns)?
            .first()
            .copied()
            .and_then(RInteger::to_finite_i32)
            .and_then(|r| usize::try_from(r).ok()),
        None => None,
    };
    let pivot_opt: Option<Vec<i32>> = match names
        .iter()
        .position(|c| c.as_deref() == Some("pivot"))
        .and_then(|p| lb.elems.get(p))
    {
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
            let tau: Vec<Complex64> = rqr.qraux.iter().map(|&t| Complex64::new(t, 0.0)).collect();
            ParsedQrObj::Complex(
                ComplexCompactQr {
                    rows: rqr.rows,
                    cols: rqr.cols,
                    rank: rqr.rank,
                    qr_packed: ComplexMatrix::from_real(&rqr.qr_packed),
                    qraux: tau.clone(),
                    tau,
                    pivot: rqr.pivot,
                    use_lapack: rqr.use_lapack,
                },
                cn,
            )
        }
        ParsedQrObj::Real(rqr, cn) => ParsedQrObj::Real(rqr, cn),
        ParsedQrObj::Complex(cqr, cn) => ParsedQrObj::Complex(cqr, cn),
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

/// Reconstructs complex `qr.X(cqr, complete, ncol_opt)`.
///
/// # Arguments
/// * `cqr` - Complex `QR` decomposition.
/// * `complete` - Whether complete column space is requested.
/// * `ncol_opt` - Explicit target column count.
///
/// # Returns
/// Reconstructed complex matrix [`RVal`].
///
/// # Errors
/// Propagates `LAPACK` multiplication errors.
fn eval_qr_x_complex(
    cqr: &ComplexCompactQr,
    complete: bool,
    ncol_opt: Option<usize>,
) -> RookResult<RVal> {
    let target_ncol = ncol_opt.unwrap_or_else(|| {
        if complete {
            cqr.rows.max(cqr.cols)
        } else {
            cqr.cols
        }
    });
    let need_complete = target_ncol > cqr.rows.min(cqr.cols);
    complex_qr_q(cqr, need_complete).and_then(|qm| {
        let rb = complex_qr_r(cqr, need_complete);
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

/// Evaluates `qr.qy`, `qr.qty`, `qr.coef`, `qr.fitted`, and `qr.resid`.
///
/// # Arguments
/// * `name` - Helper name.
/// * `parsed` - Unpacked [`ParsedQrObj`].
/// * `args` - Evaluated arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Shaped result [`RVal`].
///
/// # Errors
/// Propagates conformability or `k` bounds errors.
fn eval_qr_rhs_helper(
    name: &str,
    parsed: ParsedQrObj,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let y_val = Vm::arg_by_tag_or_pos(args, "y", 1).unwrap_or(&RVal::Null);
    let y_is_1d = y_val.attrs().and_then(|a| a.dim.as_ref()).is_none();
    let parsed = maybe_promote_qr_for_y(parsed, y_val);
    match name {
        "qr.qy" | "qr.qty" => match parsed {
            ParsedQrObj::Real(rqr, _) => Ok(shape_like_y_real(
                real_qr_apply_q(&rqr, &rval_to_dense(y_val, warns)?, name == "qr.qty")?,
                y_is_1d,
                None,
            )),
            ParsedQrObj::Complex(cqr, _) => Ok(shape_like_y_complex(
                complex_qr_apply_q(
                    &cqr,
                    &rval_to_complex_matrix(y_val, warns)?,
                    name == "qr.qty",
                )?,
                y_is_1d,
                false,
                None,
            )),
        },
        "qr.coef" => match parsed {
            ParsedQrObj::Real(rqr, piv_cn) => {
                let mut res = real_qr_coef(&rqr, &rval_to_dense(y_val, warns)?)?;
                for v in &mut res.data {
                    if v.is_nan() {
                        *v = RDouble::NA.to_f64();
                    }
                }
                Ok(shape_like_y_real(
                    res,
                    y_is_1d,
                    unpermute_colnames(piv_cn, &rqr.pivot),
                ))
            }
            ParsedQrObj::Complex(cqr, piv_cn) => Ok(shape_like_y_complex(
                complex_qr_coef(&cqr, &rval_to_complex_matrix(y_val, warns)?)?,
                y_is_1d,
                true,
                unpermute_colnames(piv_cn, &cqr.pivot),
            )),
        },
        "qr.fitted" => {
            let k_opt = opt_usize_arg_plain(Vm::arg_by_tag_or_pos(args, "k", 2), warns, "k")?;
            match parsed {
                ParsedQrObj::Real(rqr, _) => Ok(shape_like_y_real(
                    real_qr_fitted(
                        &rqr,
                        &rval_to_dense(y_val, warns)?,
                        k_opt.unwrap_or(rqr.rank),
                    )?,
                    y_is_1d,
                    None,
                )),
                ParsedQrObj::Complex(cqr, _) => Ok(shape_like_y_complex(
                    eval_complex_qr_fitted_mat(
                        &cqr,
                        &rval_to_complex_matrix(y_val, warns)?,
                        k_opt.unwrap_or(cqr.rank),
                    )?,
                    y_is_1d,
                    false,
                    None,
                )),
            }
        }
        _ => match parsed {
            ParsedQrObj::Real(rqr, _) => Ok(shape_like_y_real(
                real_qr_resid(&rqr, &rval_to_dense(y_val, warns)?)?,
                y_is_1d,
                None,
            )),
            ParsedQrObj::Complex(cqr, _) => {
                let ym = rval_to_complex_matrix(y_val, warns)?;
                let fit =
                    eval_complex_qr_fitted_mat(&cqr, &ym, cqr.rank.min(cqr.rows.min(cqr.cols)))?;
                let data = ym
                    .data
                    .iter()
                    .zip(&fit.data)
                    .map(|(a, b)| core::ops::Sub::sub(*a, *b))
                    .collect();
                Ok(shape_like_y_complex(
                    ComplexMatrix {
                        rows: ym.rows,
                        cols: ym.cols,
                        data,
                    },
                    y_is_1d,
                    false,
                    None,
                ))
            }
        },
    }
}

/// Evaluates QR helper builtins (`is.qr`, `qr.Q`, `qr.R`, `qr.X`, `qr.qy/qty/coef/fitted/resid/solve`).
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
pub fn eval_qr_helper_builtin(
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    if name == "is.qr" {
        return Ok(RVal::scalar_lgl(RLogical::from_bool(is_qr_rval(
            Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null),
        ))));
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
        let (rows, cols, rank) = match unpack_qr_object(&qf, warns)? {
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

    let parsed = unpack_qr_object(
        Vm::arg_by_tag_or_pos(args, "qr", 0).unwrap_or(&RVal::Null),
        warns,
    )?;
    match name {
        "qr.Q" => {
            let complete = opt_lgl_flag(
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
                    real_qr_q(&rqr, complete, dvec.as_deref()).map(|qm| dense_to_rval(&qm, None))
                }
                ParsedQrObj::Complex(cqr, _) => {
                    complex_qr_q(&cqr, complete).map(|qm| complex_matrix_to_rval(&qm, None, false))
                }
            }
        }
        "qr.R" => {
            let complete = opt_lgl_flag(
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
            let complete = opt_lgl_flag(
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
                ParsedQrObj::Complex(cqr, _) => eval_qr_x_complex(&cqr, complete, ncol_opt),
            }
        }
        _ => eval_qr_rhs_helper(name, parsed, args, warns),
    }
}

/// Parses an optional character norm specifier (`"O"`, `"I"`, `"F"`, `"M"`, `"2"`) into [`MatrixNormKind`].
///
/// # Arguments
/// * `arg_opt` - Optional character vector [`RVal`].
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
    MatrixNormKind::from_r_str(
        chrs.first()
            .and_then(Option::as_deref)
            .unwrap_or(default_str),
    )
}

/// Evaluates `determinant(x, logarithm = TRUE)` returning an S3 `"det"` list.
///
/// # Arguments
/// * `args` - Evaluated arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// S3 `"det"` list [`RVal`].
///
/// # Errors
/// Propagates non-square or non-finite matrix errors.
fn eval_determinant_call(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let logarithm = opt_lgl_flag(
        Vm::arg_by_tag_or_pos(args, "logarithm", 1),
        true,
        "logarithm",
    )?;
    let d = linalg::det(&rval_or_sparse_to_dense(x, warns)?)?;
    let sign_i = if d > 0.0 {
        1_i32
    } else if d < 0.0 {
        -1_i32
    } else {
        0_i32
    };
    let abs_d = d.abs();
    let mut mod_rval = RVal::scalar_dbl(RDouble::from_f64(if logarithm {
        abs_d.ln()
    } else {
        abs_d
    }));
    let mut cow: u64 = 0;
    let _ = mod_rval.attrs_mut(&mut cow).map(|at| {
        at.custom.insert(
            "logarithm".to_owned(),
            RVal::scalar_lgl(RLogical::from_bool(logarithm)),
        );
    });
    Ok(RVal::List(Rc::new(ListBox {
        elems: vec![mod_rval, RVal::scalar_int(RInteger::from_raw_abi(sign_i))],
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(vec![Some("modulus".to_owned()), Some("sign".to_owned())]),
            class: Some(vec!["det".to_owned()]),
            ..RAttrs::default()
        },
    })))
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
            let tri = opt_lgl_flag(
                Vm::arg_by_tag_or_pos(args, "triangular", 2),
                false,
                "triangular",
            )?;
            let val = if is_complex_rval(x) {
                complex_rcond(&rval_to_complex_matrix(x, warns)?, kind, tri)?
            } else {
                real_rcond(&rval_or_sparse_to_dense(x, warns)?, kind, tri)?
            };
            Ok(RVal::scalar_dbl(RDouble::from_f64(val)))
        }
        "kappa" | "kappa.default" => {
            let z = Vm::arg_by_tag_or_pos(args, "z", 0).unwrap_or(&RVal::Null);
            let exact = opt_lgl_flag(Vm::arg_by_tag_or_pos(args, "exact", 1), false, "exact")?;
            let kind = parse_norm_kind_arg(
                Vm::arg_by_tag_or_pos(args, "norm", 2),
                if exact { "2" } else { "O" },
            )?;
            Ok(RVal::scalar_dbl(RDouble::from_f64(real_kappa(
                &rval_or_sparse_to_dense(z, warns)?,
                exact,
                kind,
            )?)))
        }
        "expm" => {
            let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
            Ok(dense_to_rval(
                &real_expm(&rval_or_sparse_to_dense(x, warns)?)?,
                None,
            ))
        }
        "Schur" => {
            let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
            let vectors = opt_lgl_flag(Vm::arg_by_tag_or_pos(args, "vectors", 1), true, "vectors")?;
            let sch = complex_schur(&rval_or_sparse_to_complex(x, warns)?)?;
            let t_val = complex_matrix_to_rval(&sch.t, None, false);
            let ev_val = RVal::cplx_vec(
                sch.values
                    .into_iter()
                    .map(|z| complex64_to_rcomplex(z, false))
                    .collect(),
            );
            if vectors {
                let names = ["T", "Q", "EValues"]
                    .into_iter()
                    .map(|s| Some(s.to_owned()))
                    .collect();
                Ok(RVal::list_with_names(
                    vec![t_val, complex_matrix_to_rval(&sch.q, None, false), ev_val],
                    Some(names),
                ))
            } else {
                Ok(RVal::list_with_names(
                    vec![t_val, ev_val],
                    Some(vec![Some("T".to_owned()), Some("EValues".to_owned())]),
                ))
            }
        }
        _ => eval_determinant_call(args, warns),
    }
}
