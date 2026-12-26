// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration tests for Phase 11 real/complex/pivoted `LAPACK` decompositions and S4
//! `dgCMatrix` / `lgCMatrix` sparse matrices (`SpGEMM`, sparse Cholesky/LU `solve`, `[`, `[<-`).

use super::{assert_fresh_r_errs, assert_r_true};
use rook_core::FileId;
use rook_error::{RookResult, ensure};
use rook_eval::{
    RSession,
    linalg_sparse_builtins::{
        apply_sparse_subassign, eval_sparse_matmul_r, extract_sparse_dimnames, s4_to_csc_f64,
        s4_to_csc_lgl, set_sparse_dimnames, sparse_dim_rval, sparse_length_u64,
    },
    value::{RVal, S4Box},
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Verifies complex `%*%`, `crossprod`, `tcrossprod`, `solve`, `det`, pivoted `chol`, `chol2inv`, and `backsolve`.
///
/// # Arguments
/// * `s` - Active [`RSession`].
///
/// # Returns
/// `Ok(())` when all complex multiplication, linear solve, and Cholesky checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_complex_matmul_solve_and_cholesky(s: &mut RSession) -> RookResult<()> {
    assert_r_true(
        s,
        r#"
        A <- matrix(c(2+1i, 1-1i, 1+1i, 3+0i), nrow = 2L, ncol = 2L, dimnames = list(c("r1", "r2"), c("c1", "c2")))
        B <- matrix(c(1+0i, 0+2i, 2-1i, 1+1i), nrow = 2L, ncol = 2L, dimnames = list(c("k1", "k2"), c("d1", "d2")))
        AB <- A %*% B
        ok_mm <- identical(rownames(AB), c("r1", "r2")) && identical(colnames(AB), c("d1", "d2")) && typeof(AB) == "complex"

        v2 <- c(1+1i, 2-1i)
        r_mat <- matrix(c(1+0i, 2+1i, 3-1i), nrow = 1L, ncol = 3L)
        c_mat <- matrix(c(1+0i, 2+1i, 3-1i), nrow = 3L, ncol = 1L)
        p_na <- matrix(c(1+1i, NA_complex_), 1L, 2L) %*% matrix(c(1+0i, 1+0i), 2L, 1L)
        ok_vec_mm <- identical(dim(v2 %*% A), c(1L, 2L)) && identical(dim(v2 %*% r_mat), c(2L, 3L)) &&
            identical(dim(A %*% v2), c(2L, 1L)) && identical(dim(c_mat %*% v2), c(3L, 2L)) &&
            identical(dim(v2 %*% v2), c(1L, 1L)) && is.na(p_na[1L, 1L])

        cp1 <- crossprod(A); cp2 <- crossprod(A, B); cp_v <- crossprod(A, v2)
        tcp1 <- tcrossprod(A); tcp_v_match <- tcrossprod(A, v2)
        tcp_v_col <- tcrossprod(matrix(1+1i, 2L, 1L), c(2+0i, 3+1i, 4-1i))
        p_na_im <- matrix(c(1+0i, complex(real = 1, imaginary = NA_real_)), 1L, 2L) %*% matrix(c(1+0i, 1+0i), 2L, 1L)
        ok_cp <- max(Mod(cp1 - t(A) %*% A)) < 1e-11 && max(Mod(cp2 - t(A) %*% B)) < 1e-11 &&
            identical(dim(cp_v), c(2L, 1L)) && is.na(p_na_im[1L, 1L]) &&
            max(Mod(tcp1 - A %*% t(A))) < 1e-11 && identical(dim(tcp_v_match), c(2L, 1L)) && identical(dim(tcp_v_col), c(2L, 3L))

        A_inv <- solve(A); sol_1d <- solve(A, v2); sol_2d <- solve(A, B); d_a <- det(A)
        ok_solve <- max(Mod(A %*% A_inv - diag(2L))) < 1e-11 &&
            is.null(dim(sol_1d)) && max(Mod(drop(A %*% sol_1d) - v2)) < 1e-11 &&
            max(Mod(A %*% sol_2d - B)) < 1e-11 && Mod(d_a - (A[1,1]*A[2,2] - A[1,2]*A[2,1])) < 1e-11

        spd <- matrix(c(5, 2, 2, 4), 2L, 2L)
        r_plain <- chol(spd); r_piv <- chol(spd, pivot = TRUE)
        r_psd <- chol(matrix(c(1, 2, 2, 4), 2L, 2L), pivot = TRUE, tol = 1e-8)
        inv_spd <- chol2inv(r_plain); inv_sub <- chol2inv(r_plain, size = 1L)
        bs1 <- backsolve(r_plain, c(3, 4))
        bs2 <- backsolve(r_plain, matrix(c(3, 4, 1, 2), 2L, 2L), k = 2L, upper.tri = TRUE, transpose = TRUE)
        fs1 <- forwardsolve(t(r_plain), c(3, 4))
        cu <- matrix(c(2+1i, 0+0i, 1-1i, 3+0i), 2L, 2L)
        cbs1 <- backsolve(cu, c(1+1i, 2+0i)); cbs2 <- backsolve(cu, B)
        cbs_real_tri <- backsolve(diag(2L), c(1+1i, 2-1i))
        ok_chol <- max(abs(t(r_plain) %*% r_plain - spd)) < 1e-11 &&
            attr(r_piv, "rank") == 2L && attr(r_psd, "rank") == 1L &&
            max(abs(spd %*% inv_spd - diag(2L))) < 1e-11 && identical(dim(inv_sub), c(1L, 1L)) &&
            max(abs(drop(r_plain %*% bs1) - c(3, 4))) < 1e-11 && identical(dim(bs2), c(2L, 2L)) &&
            max(abs(drop(t(r_plain) %*% fs1) - c(3, 4))) < 1e-11 && typeof(cbs_real_tri) == "complex" &&
            is.null(dim(cbs1)) && max(Mod(drop(cu %*% cbs1) - c(1+1i, 2+0i))) < 1e-11 && max(Mod(cu %*% cbs2 - B)) < 1e-11

        ok_mm && ok_vec_mm && ok_cp && ok_solve && ok_chol
        "#,
        "complex matmul/solve/chol/backsolve",
    )
}

/// Verifies `qr`, `qr.Q`, `qr.R`, `qr.X`, `qr.coef`, `qr.fitted`, `qr.resid`, `qr.qy`, `qr.qty`, and `qr.solve`.
///
/// # Arguments
/// * `s` - Active [`RSession`].
///
/// # Returns
/// `Ok(())` when all real, rank-deficient, mixed, and complex QR checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_qr_decomposition_suite(s: &mut RSession) -> RookResult<()> {
    assert_r_true(
        s,
        r#"
        X <- matrix(c(1, 2, 3, 4, 5, 6, 2, 4, 6.5), nrow = 3L, ncol = 3L, dimnames = list(c("o1", "o2", "o3"), c("x1", "x2", "x3")))
        qr_lin <- qr(X); qr_lap <- qr(X, LAPACK = TRUE)
        q_thin <- qr.Q(qr_lin); q_full <- qr.Q(qr_lin, complete = TRUE, Dvec = c(1, 2, 3))
        r_thin <- qr.R(qr_lin); r_full <- qr.R(qr_lin, complete = TRUE)
        x_rec <- qr.X(qr_lap); x_wide <- qr.X(qr(matrix(1:6, 3L, 2L)), complete = TRUE, ncol = 3L)

        y1 <- c(1, 0, 2); y2 <- matrix(c(1, 0, 2, 3, 1, 4), 3L, 2L)
        coef1 <- qr.coef(qr_lin, y1); coef2 <- qr.coef(qr_lin, y2)
        fit1 <- qr.fitted(qr_lin, y1); fit2 <- qr.fitted(qr_lin, y2, k = 2L)
        res1 <- qr.resid(qr_lin, y1); res2 <- qr.resid(qr_lin, y2)
        qy1 <- qr.qy(qr_lin, y1); qty2 <- qr.qty(qr_lin, y2)
        qsol_m <- qr.solve(X, y1); qsol_q <- qr.solve(qr_lin, y2); qsol_inv <- qr.solve(X)
        c_def <- qr.coef(qr(matrix(c(1, 2, 3, 2, 4, 6), 3L, 2L, dimnames = list(NULL, c("a", "b")))), c(1, 2, 4))

        yc1 <- c(1+1i, 0-1i, 2+0i); yc2 <- matrix(c(1+1i, 0-1i, 2+0i, 1+0i, 2+1i, 3-1i), 3L, 2L)
        m_qy <- qr.qy(qr_lin, yc1); m_coef <- qr.coef(qr_lin, yc2); m_fit <- qr.fitted(qr_lin, yc1); m_res <- qr.resid(qr_lin, yc2)

        CX <- matrix(c(1+1i, 2+0i, 0-1i, 3+1i, 1-1i, 2+2i), 3L, 2L, dimnames = list(NULL, c("u", "v")))
        cqr <- qr(CX, LAPACK = TRUE)
        cq <- qr.Q(cqr); cq_full <- qr.Q(cqr, complete = TRUE); cr <- qr.R(cqr)
        cx_rec <- qr.X(cqr); cx_comp <- qr.X(cqr, complete = TRUE); cx_ext <- qr.X(cqr, complete = TRUE, ncol = 3L)
        c_def_coef <- qr.coef(qr(matrix(c(1+0i, 2+0i, 2+0i, 4+0i), 2L, 2L)), c(1+0i, 2+1i))
        c_qsol <- qr.solve(matrix(c(2+1i, 0+0i, 1-1i, 3+0i), 2L, 2L), c(1+0i, 2+0i))
        c_qy <- qr.qy(cqr, yc1); c_qty <- qr.qty(cqr, yc2)
        c_coef <- qr.coef(cqr, yc1); c_fit <- qr.fitted(cqr, yc1); c_res <- qr.resid(cqr, yc1)

        is.qr(qr_lin) && !is.qr(list(a = 1)) && isTRUE(attr(qr_lap, "useLAPACK")) &&
            identical(dim(q_thin), c(3L, 3L)) && identical(dim(r_thin), c(3L, 3L)) &&
            identical(dim(q_full), c(3L, 3L)) && identical(dim(r_full), c(3L, 3L)) &&
            max(abs(x_rec - X)) < 1e-10 && identical(dim(x_wide), c(3L, 3L)) &&
            identical(names(coef1), c("x1", "x2", "x3")) && identical(rownames(coef2), c("x1", "x2", "x3")) &&
            max(abs(fit1 + res1 - y1)) < 1e-10 && identical(dim(fit2), c(3L, 2L)) && identical(dim(res2), c(3L, 2L)) &&
            length(qy1) == 3L && identical(dim(qty2), c(3L, 2L)) &&
            max(abs(drop(X %*% qsol_m) - y1)) < 1e-10 && max(abs(X %*% qsol_q - y2)) < 1e-10 &&
            max(abs(X %*% qsol_inv - diag(3L))) < 1e-10 && any(is.na(c_def)) && any(is.na(c_def_coef)) &&
            typeof(m_qy) == "complex" && typeof(m_coef) == "complex" && typeof(m_fit) == "complex" && typeof(m_res) == "complex" &&
            identical(dim(cq), c(3L, 2L)) && identical(dim(cq_full), c(3L, 3L)) && identical(dim(cx_comp), c(3L, 3L)) &&
            identical(dim(cr), c(2L, 2L)) && max(Mod(cx_rec - CX)) < 1e-10 && identical(dim(cx_ext), c(3L, 3L)) &&
            length(c_qsol) == 2L && length(c_qy) == 3L && identical(dim(c_qty), c(3L, 2L)) &&
            identical(names(c_coef), c("u", "v")) && max(Mod(c_fit + c_res - yc1)) < 1e-10
        "#,
        "QR decomposition helper suite",
    )
}

/// Verifies `eigen`, `svd`, `norm`, `rcond`, `kappa`, `expm`, `Schur`, `determinant`, and minimal QR list unpacks.
///
/// # Arguments
/// * `s` - Active [`RSession`].
///
/// # Returns
/// `Ok(())` when all spectral, SVD, condition-number, and matrix-exponential checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_eigen_svd_norms_schur_and_min_qr(s: &mut RSession) -> RookResult<()> {
    assert_r_true(
        s,
        r#"
        sym_m <- matrix(c(4, 1, 1, 3), 2L, 2L)
        e_sym <- eigen(sym_m); e_sym_ov <- eigen(sym_m, only.values = TRUE)
        ns_real <- matrix(c(4, 0, 2, 1), 2L, 2L)
        e_ns_r <- eigen(ns_real); e_ns_r_ov <- eigen(ns_real, only.values = TRUE)
        rot_m <- matrix(c(0, 1, -1, 0), 2L, 2L)
        e_rot <- eigen(rot_m); e_rot_ov <- eigen(rot_m, symmetric = FALSE, only.values = TRUE)
        herm_m <- matrix(c(3+0i, 1-2i, 1+2i, 5+0i), 2L, 2L)
        e_herm <- eigen(herm_m); e_herm_ov <- eigen(herm_m, only.values = TRUE)
        gen_cm <- matrix(c(1+2i, 3-1i, 0+1i, 2-2i), 2L, 2L)
        e_gen <- eigen(gen_cm)

        sv_r <- svd(matrix(1:6, 3L, 2L), nu = 1L, nv = 1L)
        sv_c <- svd(gen_cm, nu = 1L, nv = 2L)

        n_o <- norm(sym_m, "O"); n_i <- norm(sym_m, "I"); n_f <- norm(sym_m, "F")
        n_m <- norm(sym_m, "M"); n_2 <- norm(sym_m, "2"); n_def <- norm(sym_m); n_c <- norm(gen_cm, "F")
        rc_r <- rcond(sym_m); rc_tri <- rcond(chol(sym_m), triangular = TRUE); rc_c <- rcond(gen_cm, "I", triangular = FALSE)
        kp_est <- kappa(sym_m); kp_ex <- kappa.default(sym_m, exact = TRUE)
        em <- expm(matrix(c(0, 0, 0, 1), 2L, 2L))
        sch_t <- Schur(ns_real, vectors = TRUE); sch_f <- Schur(gen_cm, vectors = FALSE)
        det_pos <- determinant(sym_m, logarithm = TRUE)
        det_neg <- determinant(matrix(c(0, 1, 1, 0), 2L, 2L), logarithm = FALSE)
        det_zero <- determinant(matrix(c(1, 2, 2, 4), 2L, 2L), logarithm = FALSE)

        min_qr <- list(qr = matrix(c(2, 0, 0, 3), 2L, 2L), qraux = c(1, 1))
        min_cqr <- list(qr = matrix(c(2+0i, 0+0i, 0+0i, 3+0i), 2L, 2L), qraux = c(0+0i, 0+0i))
        min_mix_qr <- list(qr = matrix(c(2, 0, 0, 3), 2L, 2L), qraux = c(0+0i, 0+0i))
        tc_2mat <- tcrossprod(matrix(c(1+1i, 2+0i), 1L, 2L), matrix(c(3+0i, 4-1i), 1L, 2L))
        cp_real_cplx <- crossprod(matrix(c(1, 2, 3, 4), 2L, 2L), matrix(c(1+1i, 2+0i, 3-1i, 4+2i), 2L, 2L))
        sol_real_cplx <- solve(diag(2L), c(1+1i, 2-1i))

        typeof(e_sym$values) == "double" && is.null(e_sym_ov$vectors) &&
            typeof(e_ns_r$values) == "double" && is.null(e_ns_r_ov$vectors) &&
            typeof(e_rot$values) == "complex" && is.null(e_rot_ov$vectors) &&
            typeof(e_herm$values) == "double" && is.null(e_herm_ov$vectors) && typeof(e_gen$values) == "complex" &&
            identical(dim(sv_r$u), c(3L, 1L)) && identical(dim(sv_r$v), c(2L, 1L)) &&
            identical(dim(sv_c$u), c(2L, 1L)) && identical(dim(sv_c$v), c(2L, 2L)) &&
            n_o == n_def && n_i > 0 && n_f > 0 && n_m == 4 && n_2 > 0 && n_c > 0 &&
            rc_r > 0 && rc_tri > 0 && rc_c > 0 && kp_est >= 1 && kp_ex >= 1 &&
            abs(em[1, 1] - 1) < 1e-12 && abs(em[2, 2] - exp(1)) < 1e-12 &&
            length(sch_t) == 3L && length(sch_f) == 2L &&
            inherits(det_pos, "det") && det_pos$sign == 1L && det_neg$sign == -1L && det_zero$sign == 0L &&
            identical(dim(qr.R(min_qr)), c(2L, 2L)) && identical(dim(qr.R(min_cqr)), c(2L, 2L)) &&
            identical(dim(qr.R(min_mix_qr)), c(2L, 2L)) && identical(dim(tc_2mat), c(1L, 1L)) &&
            typeof(cp_real_cplx) == "complex" && typeof(sol_real_cplx) == "complex"
        "#,
        "eigen/svd/norm/rcond/kappa/expm/Schur/determinant",
    )
}

/// Verifies validation and non-conformable error branches across `LAPACK` builtins (part 1: matmul/chol/QR).
///
/// # Returns
/// `Ok(())` when every invalid matmul, Cholesky, and QR snippet raises an error.
///
/// # Errors
/// Propagates assertion errors.
fn verify_lapack_error_branches_part1() -> RookResult<()> {
    assert_fresh_r_errs(&[
        "array(1+1i, c(2, 2, 2)) %*% matrix(1+0i, 2, 2)",
        "matrix(1+0i, 2, 3) %*% matrix(1+0i, 2, 2)",
        "c(1+0i, 2+0i) %*% matrix(1+0i, 3, 2)",
        "matrix(1+0i, 2, 3) %*% c(1+0i, 2+0i)",
        "new.env() %*% matrix(1+0i, 2, 2)",
        "matrix(1+0i, 2, 2) %*% new.env()",
        "crossprod(array(1+0i, c(2, 2, 2)))",
        "tcrossprod(matrix(1+0i, 2, 2), new.env())",
        "crossprod(matrix(1+0i, 2, 2), new.env())",
        "tcrossprod(matrix(1+0i, 2, 2), matrix(1+0i, 2, 3))",
        "crossprod(matrix(1+0i, 2, 2), matrix(1+0i, 3, 2))",
        "solve(array(1+0i, c(2, 2, 2)))",
        "solve(matrix(c(1+0i, 2+0i, 2+0i, 4+0i), 2, 2))",
        "solve(matrix(c(1+0i, 0, 0, 1+0i), 2, 2), new.env())",
        "solve(matrix(c(1+0i, 0, 0, 1+0i), 2, 2), c(1+0i, 2+0i, 3+0i))",
        "det(array(1+0i, c(2, 2, 2)))",
        "det(matrix(1+0i, 2, 3))",
        "chol(matrix(1, 2, 2), pivot = new.env())",
        "chol(matrix(1, 2, 2), pivot = NA)",
        "chol(matrix(1, 2, 2), tol = new.env())",
        "chol(new.env())",
        "chol(matrix(c(1, 2, 2, 1), 2, 2))",
        "chol(matrix(Inf, 1, 1), pivot = TRUE)",
        "chol2inv(new.env())",
        "chol2inv(matrix(1, 2, 2), size = new.env())",
        "chol2inv(matrix(1, 2, 2), size = -1L)",
        "chol2inv(matrix(1, 2, 2), size = NA_integer_)",
        "chol2inv(matrix(0, 2, 2))",
        "backsolve(matrix(1, 2, 2), c(1, 2), upper.tri = NA)",
        "backsolve(matrix(1, 2, 2), c(1, 2), transpose = NA)",
        "backsolve(array(1+0i, c(2, 2, 2)), c(1+0i, 2+0i))",
        "backsolve(matrix(1+0i, 2, 2), new.env())",
        "backsolve(matrix(1+0i, 2, 2), c(1+0i, 2+0i), k = -1L)",
        "backsolve(matrix(0+0i, 2, 2), c(1+0i, 2+0i))",
        "backsolve(new.env(), c(1, 2))",
        "backsolve(matrix(1, 2, 2), new.env())",
        "backsolve(matrix(1, 2, 2), c(1, 2), k = -1L)",
        "backsolve(matrix(0, 2, 2), c(1, 2))",
        "qr(matrix(1, 2, 2), tol = new.env())",
        "qr(matrix(1, 2, 2), LAPACK = NA)",
        "qr(array(1+0i, c(2, 2, 2)))",
        "qr(matrix(complex(real = Inf, imaginary = 0), 2, 2))",
        "qr(new.env())",
        "qr(matrix(Inf, 2, 2))",
        "qr.Q(123)",
        "qr.Q(list(1, 2))",
        "qr.Q(list(a = 1))",
        "qr.Q(list(qr = matrix(1, 1, 1)))",
        "qr.Q(list(qr = matrix(1, 1, 1), qraux = 1, rank = new.env()))",
        "qr.Q(list(qr = matrix(1, 1, 1), qraux = 1, pivot = new.env()))",
        "qr.Q(list(qr = array(1+0i, c(1, 1, 1)), qraux = 1+0i))",
        "qr.Q(list(qr = matrix(1+0i, 1, 1), qraux = new.env()))",
        "qr.Q(list(qr = new.env(), qraux = 1))",
        "qr.Q(list(qr = matrix(1, 1, 1), qraux = new.env()))",
        "qr.solve(matrix(1, 2, 2), c(1, 2), tol = new.env())",
        "qr.solve(new.env(), c(1, 2))",
        "qr.solve(structure(list(qr = new.env(), qraux = 1), class = 'qr'), 1)",
        "qr.solve(matrix(c(1, 2, 2, 4), 2, 2))",
        "qr.Q(qr(matrix(1, 2, 2)), complete = NA)",
        "qr.Q(qr(matrix(1, 2, 2)), Dvec = new.env())",
        "qr.Q(qr(matrix(1, 2, 2)), Dvec = NA_real_)",
        "qr.R(qr(matrix(1, 2, 2)), complete = NA)",
        "qr.X(qr(matrix(1, 2, 2)), complete = NA)",
        "qr.X(qr(matrix(1, 2, 2)), ncol = -1L)",
        "qr.qy(qr(matrix(1, 2, 2)), new.env())",
        "qr.qy(qr(matrix(1, 2, 2)), c(1, 2, 3))",
        "qr.qy(qr(matrix(1+0i, 2, 2)), new.env())",
        "qr.qy(qr(matrix(1+0i, 2, 2)), c(1+0i, 2+0i, 3+0i))",
        "qr.coef(qr(matrix(1, 2, 2)), new.env())",
        "qr.coef(qr(matrix(1, 2, 2)), c(1, 2, 3))",
        "qr.coef(qr(matrix(1+0i, 2, 2)), new.env())",
        "qr.coef(qr(matrix(1+0i, 2, 2)), c(1+0i, 2+0i, 3+0i))",
    ])
}

/// Verifies validation error branches across `LAPACK` builtins (part 2: `qr.fitted`/`qr.resid`/spectral/norms).
///
/// # Returns
/// `Ok(())` when every invalid `qr.fitted`, `eigen`, `svd`, `norm`, `rcond`, `kappa`, `expm`, and `Schur` snippet errors.
///
/// # Errors
/// Propagates assertion errors.
fn verify_lapack_error_branches_part2() -> RookResult<()> {
    assert_fresh_r_errs(&[
        "qr.fitted(qr(matrix(1, 2, 2)), c(1, 2), k = -1L)",
        "qr.fitted(qr(matrix(1, 2, 2)), new.env())",
        "qr.fitted(qr(matrix(1, 2, 2)), c(1, 2), k = 5L)",
        "qr.fitted(qr(matrix(1+0i, 2, 2)), new.env())",
        "qr.fitted(qr(matrix(c(1+0i, 0, 0, 1+0i), 2, 2)), c(1+0i, 2+0i), k = 5L)",
        "qr.fitted(qr(matrix(c(1+0i, 0, 0, 1+0i), 2, 2)), c(1+0i, 2+0i, 3+0i))",
        "qr.resid(qr(matrix(1, 2, 2)), new.env())",
        "qr.resid(qr(matrix(1, 2, 2)), c(1, 2, 3))",
        "qr.resid(qr(matrix(1+0i, 2, 2)), new.env())",
        "qr.resid(qr(matrix(c(1+0i, 0, 0, 1+0i), 2, 2)), c(1+0i, 2+0i, 3+0i))",
        "eigen(matrix(1, 2, 2), symmetric = NA)",
        "eigen(matrix(1, 2, 2), only.values = NA)",
        "eigen(array(1+0i, c(2, 2, 2)))",
        "eigen(matrix(1+0i, 2, 3))",
        "eigen(new.env())",
        "eigen(matrix(1:6, 2L, 3L), symmetric = TRUE)",
        "eigen(matrix(1:6, 2L, 3L))",
        "svd(array(1+0i, c(2, 2, 2)))",
        "svd(matrix(1+0i, 2, 2), nu = -1L)",
        "svd(matrix(1+0i, 2, 2), nv = -1L)",
        "svd(matrix(complex(real = Inf, imaginary = 0), 2, 2))",
        "svd(new.env())",
        "svd(matrix(1, 2, 2), nu = -1L)",
        "svd(matrix(1, 2, 2), nv = -1L)",
        "svd(matrix(Inf, 2, 2))",
        "norm(matrix(1, 2, 2), new.env())",
        "norm(matrix(1, 2, 2), 'BAD')",
        "norm(array(1+0i, c(2, 2, 2)))",
        "norm(matrix(complex(real = Inf, imaginary = 0), 2, 2), '2')",
        "norm(new.env())",
        "norm(matrix(Inf, 2, 2), '2')",
        "rcond(matrix(1, 2, 2), 'BAD')",
        "rcond(matrix(1, 2, 2), triangular = NA)",
        "rcond(array(1+0i, c(2, 2, 2)))",
        "rcond(matrix(complex(real = Inf, imaginary = 0), 2, 2))",
        "rcond(new.env())",
        "rcond(matrix(Inf, 2, 2))",
        "kappa(matrix(1, 2, 2), exact = NA)",
        "kappa(matrix(1, 2, 2), norm = 'BAD')",
        "kappa(new.env())",
        "kappa(matrix(Inf, 2, 2), exact = TRUE)",
        "expm(new.env())",
        "expm(matrix(1, 2, 3))",
        "Schur(matrix(1, 2, 2), vectors = NA)",
        "Schur(new.env())",
        "Schur(matrix(1, 2, 3))",
        "determinant(matrix(1, 2, 2), logarithm = NA)",
        "determinant(new.env())",
        "determinant(matrix(1, 2, 3))",
    ])
}

/// Verifies real, complex, and pivoted `LAPACK` decompositions (`%*%`, `solve`, `chol`, `qr.*`, `eigen`, `svd`, `norm`, `rcond`, `kappa`, `expm`, `Schur`, `determinant`).
///
/// # Returns
/// `Ok(())` when all `LAPACK` positive and negative checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn complex_and_pivoted_lapack_builtins_cover_all_paths() -> RookResult<()> {
    let mut s = RSession::with_in_memory_io(Vec::new());
    verify_complex_matmul_solve_and_cholesky(&mut s)?;
    verify_qr_decomposition_suite(&mut s)?;
    verify_eigen_svd_norms_schur_and_min_qr(&mut s)?;
    verify_lapack_error_branches_part1()?;
    verify_lapack_error_branches_part2()
}

/// Verifies `sparseMatrix`, `Matrix`, and `Diagonal` constructors across `dgCMatrix` and `lgCMatrix`.
///
/// # Arguments
/// * `s` - Active [`RSession`].
///
/// # Returns
/// `Ok(())` when all sparse matrix constructors and `validObject` checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_sparse_constructors(s: &mut RSession) -> RookResult<()> {
    assert_r_true(
        s,
        r#"
        sm <- sparseMatrix(
            i = c(1L, 3L, 2L, 3L), j = c(1L, 1L, 2L, 3L), x = c(4.0, 1.0, 5.0, 6.0),
            dims = c(3L, 3L), dimnames = list(c("r1", "r2", "r3"), c("c1", "c2", "c3"))
        )
        sm_sym <- sparseMatrix(i = c(1L, 2L), j = c(1L, 1L), x = c(5.0, 2.0), symmetric = TRUE)
        sm_lgl_sym <- sparseMatrix(i = c(1L, 2L), j = c(1L, 1L), x = TRUE, symmetric = TRUE)
        sm_pat_sym <- sparseMatrix(i = c(1L, 2L), j = c(1L, 1L), symmetric = TRUE, dims = c(2L, 2L))
        sm_idx0 <- sparseMatrix(i = c(0L, 1L), j = c(0L, 1L), x = 3.0, index1 = FALSE)
        sm_p_num <- sparseMatrix(i = c(1L, 2L), p = c(0L, 1L, 2L), x = c(7.0, 8.0))
        sm_p_lgl <- sparseMatrix(i = c(1L, 2L), p = c(0L, 1L, 2L), x = c(TRUE, FALSE))
        sm_p_pat <- sparseMatrix(i = c(1L, 2L), p = c(0L, 1L, 2L))
        sm_pat_nosym <- sparseMatrix(i = c(1L, 2L), j = c(1L, 2L))
        sm_both_jp <- sparseMatrix(i = 1L, j = 1L, p = c(0L, 1L), x = 2.0)

        m_auto_sp <- Matrix(c(0, 0, 0, 5), nrow = 2L, ncol = 2L)
        m_auto_dn <- Matrix(c(1, 2, 3, 0), nrow = 2L, ncol = 2L)
        m_lgl_sp <- Matrix(c(FALSE, FALSE, FALSE, TRUE), nrow = 2L, ncol = 2L)
        m_lgl_dn <- Matrix(c(TRUE, TRUE, TRUE, FALSE), nrow = 2L, ncol = 2L)
        m_from_2d <- Matrix(matrix(c(0, 0, 0, 9), 2L, 2L), sparse = TRUE)
        m_2d_nr <- Matrix(matrix(1:4, 2L, 2L), nrow = 4L, sparse = TRUE)
        m_2d_nc <- Matrix(matrix(1:4, 2L, 2L), ncol = 4L, sparse = TRUE)
        m_keep_sp <- Matrix(m_from_2d)
        m_to_dn <- Matrix(m_from_2d, sparse = FALSE)

        d_id <- Diagonal(3L); d_num <- Diagonal(x = c(2.0, 0.0, 4.0)); d_lgl <- Diagonal(x = c(TRUE, FALSE))

        isS4(sm) && inherits(sm, "dgCMatrix") && inherits(sm, "CsparseMatrix") &&
            inherits(sm, "Matrix") && validObject(sm) && isS4(sm_sym) && isS4(sm_pat_nosym) && isS4(sm_both_jp) &&
            isS4(m_2d_nr) && isS4(m_2d_nc) &&
            inherits(sm_lgl_sym, "lgCMatrix") && inherits(sm_pat_sym, "lgCMatrix") &&
            identical(dim(sm_idx0), c(2L, 2L)) &&
            inherits(sm_p_num, "dgCMatrix") && inherits(sm_p_lgl, "lgCMatrix") && inherits(sm_p_pat, "lgCMatrix") &&
            isS4(m_auto_sp) && !isS4(m_auto_dn) && isS4(m_lgl_sp) && !isS4(m_lgl_dn) &&
            isS4(m_keep_sp) && !isS4(m_to_dn) && nnzero(d_id) == 3L && nnzero(d_num) == 2L && nnzero(d_lgl) == 1L
        "#,
        "sparseMatrix / Matrix / Diagonal constructors",
    )
}

/// Verifies sparse metadata, `nnzero`, reductions, `SpGEMM`, and sparse Cholesky/LU `solve`.
///
/// # Arguments
/// * `s` - Active [`RSession`].
///
/// # Returns
/// `Ok(())` when all sparse metadata, `rowMeans`/`colSums`, `SpGEMM`, and `solve` checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_sparse_metadata_reductions_spgemm_and_solve(s: &mut RSession) -> RookResult<()> {
    assert_r_true(
        s,
        r#"
        sm <- sparseMatrix(i = c(1L, 2L, 1L, 2L), j = c(1L, 1L, 2L, 2L), x = c(5.0, 2.0, 2.0, 4.0), dimnames = list(c("a", "b"), c("u", "v")))
        sm_shared <- sm
        dimnames(sm) <- list(c("r1", "r2"), c("c1", "c2"))
        dn_sm_get <- dimnames(sm)
        dn_only_col <- sparseMatrix(i = 1L, j = 1L, x = 1.0, dims = c(2L, 2L), dimnames = list(NULL, c("c1", "c2")))
        dn_only_row <- sparseMatrix(i = 1L, j = 1L, x = 1.0, dims = c(2L, 2L), dimnames = list(c("r1", "r2"), NULL))
        unshared_sp <- Diagonal(2L); dimnames(unshared_sp) <- list(c("u1", "u2"), c("v1", "v2"))
        setClass("NonSparseS4", slots = c(a = "numeric"))
        ns_obj <- new("NonSparseS4", a = 1)
        ok_ns_s4 <- length(ns_obj) == 1L && is.null(dim(ns_obj))

        lg <- sparseMatrix(i = c(1L, 2L), j = c(1L, 2L), x = c(TRUE, NA), dims = c(2L, 2L))
        lg_shared <- lg; dimnames(lg) <- NULL

        sm_na <- sparseMatrix(i = c(1L, 2L), j = c(1L, 2L), x = c(3.0, NA_real_), dims = c(2L, 2L))
        nz_ok <- is.na(nnzero(sm_na)) && nnzero(sm_na, na.counted = TRUE) == 2L && nnzero(sm_na, na.counted = FALSE) == 1L &&
            is.na(nnzero(lg)) && nnzero(c(TRUE, FALSE, TRUE)) == 2L && nnzero(c(0, 2, 0, 5)) == 2L

        rs1 <- rowSums(sm); cs1 <- colSums(sm)
        rm_na_f <- rowMeans(sm_na, na.rm = FALSE); rm_na_t <- rowMeans(sm_na, na.rm = TRUE); cm_na_t <- colMeans(sm_na, na.rm = TRUE)
        rm_all_na <- rowMeans(sparseMatrix(i = 1L, j = 1L, x = NA_real_, dims = c(1L, 1L)), na.rm = TRUE)
        rm_2x0 <- rowMeans(sparseMatrix(i = integer(0), j = integer(0), x = numeric(0), dims = c(2L, 0L)), na.rm = FALSE)
        rm_0 <- rowMeans(sparseMatrix(i = integer(0), j = integer(0), x = numeric(0), dims = c(0L, 0L)))

        sp_prod <- sm %*% sm
        sd_mat <- sm %*% matrix(c(1, 2, 3, 4), 2L, 2L); sd_vec <- sm %*% c(1, 2)
        sd_1col <- sparseMatrix(i = 1:2, j = c(1L, 1L), x = c(2, 3), dims = c(2L, 1L)) %*% c(4, 5)
        ds_mat <- matrix(c(1, 2, 3, 4), 2L, 2L) %*% sm; ds_vec <- c(1, 2) %*% sm
        ds_1row <- c(4, 5) %*% sparseMatrix(i = c(1L, 1L), j = 1:2, x = c(2, 3), dims = c(1L, 2L))

        cp1 <- crossprod(sm); tcp1 <- tcrossprod(sm); cp_ss <- crossprod(sm, sm); tcp_ss <- tcrossprod(sm, sm)
        cp_sd <- crossprod(sm, matrix(1:4, 2L, 2L)); tcp_ds <- tcrossprod(matrix(1:4, 2L, 2L), sm)
        cp_ds <- crossprod(matrix(1:4, 2L, 2L), sm); tcp_sd <- tcrossprod(sm, matrix(1:4, 2L, 2L))

        asym <- sparseMatrix(i = c(1L, 2L, 1L, 2L), j = c(1L, 1L, 2L, 2L), x = c(1.0, 3.0, 2.0, 4.0))
        sol_spd_1d <- solve(sm, c(7, 6)); sol_asym_2d <- solve(asym, matrix(c(5, 11, 1, 2), 2L, 2L))
        sol_inv <- solve(sm); sol_sp_rhs <- solve(sm, sm); sol_dn_sp <- solve(as.matrix(sm), sm)
        sp_chol <- chol(sm); sp_chol_piv <- chol(sm, pivot = TRUE)

        ok_analysis <- chol2inv(sp_chol)[1, 1] > 0 && backsolve(sp_chol, sp_chol)[1, 1] == 1 &&
            is.qr(qr(sm)) && length(eigen(sm)$values) == 2L && length(svd(sm)$d) == 2L && norm(sm, "F") > 0 &&
            rcond(sm) > 0 && kappa(sm) >= 1 && expm(sm)[1, 1] > 0 && length(Schur(sm)) == 3L && determinant(sm)$sign == 1L && det(sm) == 16

        identical(dim(sm), c(2L, 2L)) && nrow(sm) == 2L && ncol(sm) == 2L && length(sm) == 4L && isS4(lg_shared) &&
            is.list(dn_sm_get) && is.list(dimnames(dn_only_col)) && is.list(dimnames(dn_only_row)) &&
            ok_ns_s4 && is.nan(rm_all_na[1L]) && all(is.nan(rm_2x0)) &&
            identical(rownames(sm), c("r1", "r2")) && identical(colnames(sm), c("c1", "c2")) &&
            identical(rownames(sm_shared), c("a", "b")) && is.null(dimnames(lg)) && is.null(rownames(lg)) &&
            length(as.numeric(sm)) == 4L && length(as.integer(sm)) == 4L && length(as.logical(lg)) == 4L &&
            identical(dim(as.matrix(lg)), c(2L, 2L)) && inherits(t(sm), "dgCMatrix") && inherits(t(lg), "lgCMatrix") &&
            identical(diag(sm), c(5, 4)) && identical(diag(lg), c(TRUE, NA)) && nz_ok &&
            identical(names(rs1), c("r1", "r2")) && identical(names(cs1), c("c1", "c2")) &&
            is.na(rm_na_f[2L]) && rm_na_t[2L] == 0 && cm_na_t[2L] == 0 && length(rm_0) == 0L &&
            isS4(sp_prod) && identical(dim(sd_mat), c(2L, 2L)) && identical(dim(sd_vec), c(2L, 1L)) &&
            identical(dim(sd_1col), c(2L, 2L)) && identical(dim(ds_mat), c(2L, 2L)) &&
            identical(dim(ds_vec), c(1L, 2L)) && identical(dim(ds_1row), c(2L, 2L)) &&
            isS4(cp1) && isS4(tcp1) && isS4(cp_ss) && isS4(tcp_ss) &&
            !isS4(cp_sd) && !isS4(tcp_ds) && !isS4(cp_ds) && !isS4(tcp_sd) &&
            max(abs(sol_spd_1d - c(1, 1))) < 1e-11 &&
            max(abs(as.matrix(asym) %*% sol_asym_2d - matrix(c(5, 11, 1, 2), 2L, 2L))) < 1e-11 &&
            max(abs(as.matrix(sm) %*% sol_inv - diag(2L))) < 1e-11 &&
            max(abs(sol_sp_rhs - diag(2L))) < 1e-11 && max(abs(sol_dn_sp - diag(2L))) < 1e-11 &&
            isS4(sp_chol) && !isS4(sp_chol_piv) && ok_analysis
        "#,
        "sparse matrix metadata, reductions, SpGEMM, and sparse Cholesky/LU solve",
    )
}

/// Verifies sparse `[` subsetting, `[<-` subassignment, `.rook_validate_sparse_csc`, and `show` truncation.
///
/// # Arguments
/// * `s` - Active [`RSession`].
///
/// # Returns
/// `Ok(())` when all sparse indexing, COW subassignment, validity, and formatting checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_sparse_subsetting_subassign_and_show(s: &mut RSession) -> RookResult<()> {
    assert_r_true(
        s,
        r#"
        sm <- sparseMatrix(i = c(1L, 3L, 2L), j = c(1L, 2L, 3L), x = c(10.0, NA_real_, 30.0), dims = c(3L, 3L), dimnames = list(c("r1", "r2", "r3"), c("c1", "c2", "c3")))
        lg <- sparseMatrix(i = c(1L, 2L, 3L), j = c(1L, 2L, 3L), x = c(TRUE, FALSE, NA), dims = c(3L, 3L), dimnames = list(c("a", "b", "c"), c("x", "y", "z")))

        s_all <- sm[]; s_1d <- sm[c(1L, 6L)]; s_row_drop <- sm[1L, ]; s_col_drop <- sm[, 1L]
        s_2d_nodrop <- sm[1:2, 1:2]; s_sub_keep <- sm[1:2, c("c1", "c3"), drop = FALSE]
        l_row_drop <- lg[1L, ]; l_col_drop <- lg[, 1L]; l_2d_nodrop <- lg[1:2, 1:2]; l_sub_keep <- lg[1:2, 1:2, drop = FALSE]

        unshared_sub <- Diagonal(2L); unshared_sub[1L, 2L] <- 7.0
        sm_copy <- sm; sm[1L, 2L] <- 99.0; sm[1L] <- 11.0
        lg_copy <- lg; lg[1L, 2L] <- TRUE; lg[1L] <- FALSE
        lg_prom <- lg_copy; lg_prom[1L, 1L] <- 4.5
        lg_1d_prom <- lg_copy; lg_1d_prom[2L] <- 2.5

        big_num <- Diagonal(25L); wide_num <- sparseMatrix(i = 1L, j = 25L, x = 1.0, dims = c(1L, 25L))
        big_lgl <- sparseMatrix(i = c(1L, 22L), j = c(1L, 1L), x = TRUE, dims = c(25L, 25L))
        wide_lgl <- sparseMatrix(i = 1L, j = 25L, x = TRUE, dims = c(1L, 25L))
        lg_explicit <- sparseMatrix(i = 1:3, p = 0:3, x = c(TRUE, FALSE, NA), dims = c(3L, 3L))
        txt_sm <- paste(capture.output(show(sm)), collapse = "\n")
        txt_lg <- paste(capture.output(show(lg_explicit)), collapse = "\n")
        txt_bn <- paste(capture.output(show(big_num)), collapse = "\n")
        txt_wn <- paste(capture.output(show(wide_num)), collapse = "\n")
        txt_bl <- paste(capture.output(show(big_lgl)), collapse = "\n")
        txt_wl <- paste(capture.output(show(wide_lgl)), collapse = "\n")

        bad1 <- sm; slot(bad1, "Dim", check = FALSE) <- 1L
        bad2 <- sm; slot(bad2, "Dim", check = FALSE) <- c(-1L, 2L)
        bad3 <- sm; slot(bad3, "Dim", check = FALSE) <- c(2L, -1L)
        bad4 <- sm; slot(bad4, "p", check = FALSE) <- c(0L, NA_integer_)
        bad5 <- sm; slot(bad5, "i", check = FALSE) <- c(NA_integer_)
        bad_lg <- lg_copy; slot(bad_lg, "Dim", check = FALSE) <- 1L
        txt_bad_num <- paste(capture.output(print.default(bad1)), collapse = "\n")
        txt_bad_lgl <- paste(capture.output(print.default(bad_lg)), collapse = "\n")

        identical(s_all, sm_copy) && identical(s_1d, c(10, NA_real_)) &&
            is.null(dim(s_row_drop)) && is.null(dim(s_col_drop)) && isS4(s_2d_nodrop) && isS4(s_sub_keep) &&
            is.null(dim(l_row_drop)) && is.null(dim(l_col_drop)) && isS4(l_2d_nodrop) && isS4(l_sub_keep) &&
            unshared_sub[1L, 2L] == 7 && grepl("stored entries", txt_wn) && grepl("stored entries", txt_wl) &&
            sm[1L, 2L] == 99 && sm[1L, 1L] == 11 && sm_copy[1L, 2L] == 0 &&
            lg[1L, 2L] && !lg[1L, 1L] && inherits(lg_prom, "dgCMatrix") && inherits(lg_1d_prom, "dgCMatrix") &&
            grepl("sparse Matrix", txt_sm) && grepl("NA", txt_sm) &&
            grepl("\\|", txt_lg) && grepl(":", txt_lg) && grepl("\\?", txt_lg) &&
            grepl("stored entries", txt_bn) && grepl("stored entries", txt_bl) &&
            is.character(.rook_validate_sparse_csc(bad1)) && is.character(.rook_validate_sparse_csc(bad2)) &&
            is.character(.rook_validate_sparse_csc(bad3)) && is.character(.rook_validate_sparse_csc(bad4)) &&
            is.character(.rook_validate_sparse_csc(bad5)) && is.character(.rook_validate_sparse_csc(bad_lg)) &&
            grepl("invalid sparse", txt_bad_num) && grepl("invalid sparse", txt_bad_lgl)
        "#,
        "sparse indexing, subassignment, validity, and formatting",
    )
}

/// Verifies direct Rust sparse helper guards on non-S4 values and corrupt `S4Box` slot types.
///
/// # Arguments
/// * `s` - Active [`RSession`] used to construct atomic slot fixtures.
///
/// # Returns
/// `Ok(())` when all direct Rust sparse helper guards reject malformed inputs.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_sparse_rust_helpers_and_corrupt_s4_boxes(s: &mut RSession) -> RookResult<()> {
    let mut warns = Vec::new();
    let mut cow_zero = 0_u64;
    let mut null_target = RVal::Null;
    ensure(
        s4_to_csc_f64(&RVal::Null).is_err()
            && s4_to_csc_lgl(&RVal::Null).is_err()
            && extract_sparse_dimnames(&RVal::Null).is_none()
            && matches!(sparse_dim_rval(&RVal::Null), RVal::Null)
            && sparse_length_u64(&RVal::Null) == 1
            && set_sparse_dimnames(&RVal::Null, &RVal::Null, &mut cow_zero).is_err()
            && apply_sparse_subassign(
                &mut null_target,
                &[RVal::Null],
                &RVal::Null,
                &mut cow_zero,
                &mut warns,
            )
            .is_err()
            && eval_sparse_matmul_r(&RVal::Null, &RVal::Null, &mut warns).is_err(),
        "direct sparse Rust helper non-S4 guards",
    )?;
    let bad_dn_s4 = S4Box {
        class_name: "dgCMatrix".to_owned(),
        slots: BTreeMap::from([("Dimnames".to_owned(), RVal::Null)]),
    };
    ensure(
        extract_sparse_dimnames(&RVal::S4(Rc::new(bad_dn_s4))).is_none(),
        "extract_sparse_dimnames non-list slot",
    )?;

    let valid_dim = s.eval_source(FileId::MIN, "c(1L, 1L)")?.value;
    let valid_p = s.eval_source(FileId::MIN, "c(0L, 1L)")?.value;
    let valid_i = s.eval_source(FileId::MIN, "0L")?.value;
    let bad_env = RVal::Env(0);
    for (cls, bad_slot, use_lgl) in [
        ("dgCMatrix", Some(0_usize), false),
        ("dgCMatrix", Some(1), false),
        ("dgCMatrix", Some(2), false),
        ("dgCMatrix", None, false),
        ("lgCMatrix", None, true),
        ("lgCMatrix", None, false),
    ] {
        let dim_v = if bad_slot == Some(0) {
            &bad_env
        } else {
            &valid_dim
        };
        let p_v = if bad_slot == Some(1) {
            &bad_env
        } else {
            &valid_p
        };
        let i_v = if bad_slot == Some(2) {
            &bad_env
        } else {
            &valid_i
        };
        let raw_s4 = RVal::S4(Rc::new(S4Box {
            class_name: cls.to_owned(),
            slots: BTreeMap::from([
                ("Dim".to_owned(), dim_v.clone()),
                ("p".to_owned(), p_v.clone()),
                ("i".to_owned(), i_v.clone()),
                ("x".to_owned(), bad_env.clone()),
            ]),
        }));
        let failed = if use_lgl {
            s4_to_csc_lgl(&raw_s4).is_err()
        } else {
            s4_to_csc_f64(&raw_s4).is_err()
        };
        ensure(failed, "expected corrupt S4Box slot extraction error")?;
    }
    Ok(())
}

/// Verifies constructor, `SpGEMM`, and `solve`/`chol` validation error branches on sparse matrices.
///
/// # Returns
/// `Ok(())` when every invalid sparse constructor or algebra call raises an error.
///
/// # Errors
/// Propagates assertion errors.
fn verify_sparse_error_branches_part1() -> RookResult<()> {
    assert_fresh_r_errs(&[
        "sparseMatrix(j = 1L, x = 1)",
        "sparseMatrix(i = 1L, j = 1L, x = 1, symmetric = NA)",
        "sparseMatrix(i = 1L, j = 1L, x = 1, index1 = NA)",
        "sparseMatrix(i = new.env(), j = 1L, x = 1)",
        "sparseMatrix(i = NA_integer_, j = 1L, x = 1)",
        "sparseMatrix(i = 1L, p = new.env(), x = 1)",
        "sparseMatrix(i = 1L, p = NA_integer_, x = 1)",
        "sparseMatrix(i = 1L, p = c(0L, 1L), dims = 1L)",
        "sparseMatrix(i = 1L, p = c(0L, 1L), dimnames = 123L)",
        "sparseMatrix(i = 1L, p = c(0L, 0L))",
        "sparseMatrix(i = 1:3, p = 0:3, x = c(TRUE, FALSE))",
        "sparseMatrix(i = 1L, p = c(0L, 0L), x = TRUE)",
        "sparseMatrix(i = 1L, p = c(0L, 1L), x = new.env())",
        "sparseMatrix(i = 1:3, p = 0:3, x = c(1, 2))",
        "sparseMatrix(i = 1L, p = c(0L, 0L), x = 1)",
        "sparseMatrix(i = 1L, x = 1)",
        "sparseMatrix(i = 1L, j = new.env(), x = 1)",
        "sparseMatrix(i = 1L, j = NA_integer_, x = 1)",
        "sparseMatrix(i = 1:2, j = 1L, x = 1)",
        "sparseMatrix(i = 1L, j = 1L, x = 1, symmetric = TRUE, dims = c(2L, 3L))",
        "sparseMatrix(i = 1L, j = 1L, x = 1, dims = new.env())",
        "sparseMatrix(i = 1L, j = 1L, x = 1, dims = 2L)",
        "sparseMatrix(i = 1L, j = 1L, x = 1, dims = c(-1L, 2L))",
        "sparseMatrix(i = 1L, j = 1L, x = 1, dims = c(2L, -1L))",
        "sparseMatrix(i = 1L, j = 1L, x = 1, dimnames = 123L)",
        "sparseMatrix(i = 3L, j = 1L, dims = c(2L, 2L))",
        "sparseMatrix(i = 3L, j = 1L, x = TRUE, dims = c(2L, 2L))",
        "sparseMatrix(i = 3L, j = 1L, x = 1, dims = c(2L, 2L))",
        "sparseMatrix(i = 1L, j = 1L, x = new.env())",
        "sparseMatrix(i = 1:3, j = 1:3, x = c(1, 2))",
        "sparseMatrix(i = 1:3, j = 1:3, x = c(TRUE, FALSE))",
        "Matrix(1:4, sparse = NA)",
        "Matrix(1:4, nrow = -1L)",
        "Matrix(1:4, ncol = -1L)",
        "Matrix(1:4, byrow = NA)",
        "Matrix(1:4, dimnames = 123L)",
        "Matrix(structure(list(new.env()), dim = c(1L, 1L)), sparse = TRUE)",
        "Diagonal()",
        "Diagonal(n = -1L)",
        "Diagonal(n = 3L, x = c(TRUE, FALSE))",
        "Diagonal(n = 2L, x = new.env())",
        "Diagonal(n = 3L, x = c(1, 2))",
        "nnzero(Diagonal(2L), na.counted = new.env())",
        "nnzero(new.env())",
        "Diagonal(2L) %*% Diagonal(3L)",
        "Diagonal(2L) %*% c(1, 2, 3)",
        "Diagonal(2L) %*% new.env()",
        "Diagonal(2L) %*% array(1, c(2, 2, 2))",
        "Diagonal(2L) %*% matrix(1, 3, 2)",
        "c(1, 2, 3) %*% Diagonal(2L)",
        "new.env() %*% Diagonal(2L)",
        "array(1, c(2, 2, 2)) %*% Diagonal(2L)",
        "matrix(1, 2, 3) %*% Diagonal(2L)",
        "crossprod(Diagonal(2L), Diagonal(3L))",
        "tcrossprod(Diagonal(2L), Diagonal(3L))",
        "tcrossprod(Diagonal(2L), array(1, c(2, 2, 2)))",
        "crossprod(array(1, c(2, 2, 2)), Diagonal(2L))",
        "solve(sparseMatrix(i = 1L, j = 1L, x = 1, dims = c(2L, 2L)))",
        "solve(array(1, c(2, 2, 2)), Diagonal(2L))",
        "solve(Diagonal(2L), new.env())",
        "solve(Diagonal(2L), c(1, 2, 3))",
        "chol(sparseMatrix(i = 1:2, j = 1:2, x = c(1, -1)))",
    ])
}

/// Verifies indexing, subassignment, and corrupt-S4-slot error propagation across sparse operations.
///
/// # Returns
/// `Ok(())` when every invalid indexing and corrupt-slot sparse call raises an error.
///
/// # Errors
/// Propagates assertion errors.
fn verify_sparse_error_branches_part2() -> RookResult<()> {
    assert_fresh_r_errs(&[
        "{ m <- sparseMatrix(i = 1L, j = 1L, x = TRUE, dims = c(2L, 2L)); dimnames(m) <- 123L }",
        "{ m <- Diagonal(2L); dimnames(m) <- 123L }",
        "Diagonal(2L)[1L, 1L, 1L]",
        "Diagonal(2L)[NA_integer_, 1L]",
        "Diagonal(2L)[new.env(), 1L]",
        "Diagonal(2L)[1L, NA_integer_]",
        "{ m <- sparseMatrix(i = 1L, j = 1L, x = TRUE, dims = c(2L, 2L)); m[NA_integer_, 1L] }",
        "{ m <- sparseMatrix(i = 1L, j = 1L, x = TRUE, dims = c(2L, 2L)); m[1L, NA_integer_] }",
        "{ m <- Diagonal(2L); m[1L] <- new.env() }",
        "{ m <- Diagonal(2L); m[1L, 1L, 1L] <- 1 }",
        "{ m <- sparseMatrix(i = 1L, j = 1L, x = TRUE, dims = c(2L, 2L)); m[NA_integer_, 1L] <- TRUE }",
        "{ m <- sparseMatrix(i = 1L, j = 1L, x = TRUE, dims = c(2L, 2L)); m[1L, NA_integer_] <- TRUE }",
        "{ m <- sparseMatrix(i = 1L, j = 1L, x = TRUE, dims = c(2L, 2L)); m[1:2, 1:2] <- c(TRUE, FALSE, TRUE) }",
        "{ m <- Diagonal(2L); m[NA_integer_, 1L] <- 1 }",
        "{ m <- Diagonal(2L); m[1L, NA_integer_] <- 1 }",
        "{ m <- Diagonal(2L); m[1L, 1L] <- new.env() }",
        "{ m <- Diagonal(2L); m[1:2, 1:2] <- c(1, 2, 3) }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; as.numeric(bad) }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; Schur(bad) }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; chol(bad) }",
        "{ bad <- Diagonal(2L); bad@Dim <- new.env(); as.matrix(bad) }",
        "{ bad <- Diagonal(2L); bad@p <- new.env(); as.matrix(bad) }",
        "{ bad <- Diagonal(2L); bad@i <- new.env(); as.matrix(bad) }",
        "{ bad <- Diagonal(2L); bad@x <- new.env(); as.matrix(bad) }",
        "{ bad_l <- sparseMatrix(i = 1L, j = 1L, x = TRUE); bad_l@p <- 0L; as.numeric(bad_l) }",
        "{ bad_l <- sparseMatrix(i = 1L, j = 1L, x = TRUE); bad_l@x <- new.env(); as.matrix(bad_l) }",
        "{ bad_l <- sparseMatrix(i = 1L, j = 1L, x = TRUE); bad_l@p <- 0L; nnzero(bad_l) }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; nnzero(bad) }",
        "{ bad_l <- sparseMatrix(i = 1L, j = 1L, x = TRUE); bad_l@p <- 0L; dimnames(bad_l) <- NULL }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; dimnames(bad) <- NULL }",
        "{ bad_l <- sparseMatrix(i = 1L, j = 1L, x = TRUE); bad_l@p <- 0L; as.matrix(bad_l) }",
        "{ bad_l <- sparseMatrix(i = 1L, j = 1L, x = TRUE); bad_l@p <- 0L; t(bad_l) }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; t(bad) }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; rowSums(bad) }",
        "{ bad_l <- sparseMatrix(i = 1L, j = 1L, x = TRUE); bad_l@p <- 0L; diag(bad_l) }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; diag(bad) }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; bad %*% Diagonal(2L) }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; Diagonal(2L) %*% bad }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; bad %*% c(1, 2) }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; c(1, 2) %*% bad }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; crossprod(bad) }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; crossprod(bad, Diagonal(2L)) }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; crossprod(Diagonal(2L), bad) }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; tcrossprod(Diagonal(2L), bad) }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; crossprod(bad, matrix(1, 2, 2)) }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; tcrossprod(matrix(1, 2, 2), bad) }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; solve(bad) }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; solve(Diagonal(2L), bad) }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; bad[1L] }",
        "{ bad_l <- sparseMatrix(i = 1L, j = 1L, x = TRUE); bad_l@p <- 0L; bad_l[1L, 1L] }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; bad[1L, 1L] }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; bad[1L] <- 1 }",
        "{ bad_l <- sparseMatrix(i = 1L, j = 1L, x = TRUE); bad_l@p <- 0L; bad_l[1L, 1L] <- TRUE }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; bad[1L, 1L] <- 1 }",
        "{ bad <- Diagonal(2L); bad@p <- 0L; det(bad) }",
        "{ setClass('PlainS4CovL', slots = c(v = 'integer')); as.logical(new('PlainS4CovL')) }",
        "{ setClass('PlainS4CovI', slots = c(v = 'integer')); as.integer(new('PlainS4CovI')) }",
    ])
}

/// Verifies S4 `dgCMatrix` and `lgCMatrix` constructors, metadata, `[`/`[<-`, `SpGEMM`, and sparse Cholesky/LU `solve`.
///
/// # Returns
/// `Ok(())` when all sparse matrix positive, direct-helper, and error-branch checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn sparse_dgc_and_lgc_matrix_s4_builtins_cover_all_paths() -> RookResult<()> {
    let mut s = RSession::with_in_memory_io(Vec::new());
    verify_sparse_constructors(&mut s)?;
    verify_sparse_metadata_reductions_spgemm_and_solve(&mut s)?;
    verify_sparse_subsetting_subassign_and_show(&mut s)?;
    verify_sparse_rust_helpers_and_corrupt_s4_boxes(&mut s)?;
    verify_sparse_error_branches_part1()?;
    verify_sparse_error_branches_part2()
}
