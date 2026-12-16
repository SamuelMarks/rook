// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive Phase 11 integration tests for `parallel::` multi-core execution,
//! real/complex/pivoted `LAPACK` decompositions, and S4 `dgCMatrix` / `lgCMatrix` sparse matrices.
#![allow(clippy::too_many_lines)]

use rook_core::{FileId, RLogical};
use rook_error::{RookError, RookResult, ensure};
use rook_eval::{
    FixedParallelHostAdapter, RSession,
    linalg_sparse_builtins::{s4_to_csc_f64, s4_to_csc_lgl},
    value::{RVal, S4Box},
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Evaluates `code` in `s` and asserts that the result is scalar `TRUE`.
///
/// # Arguments
/// * `s` - Active [`RSession`].
/// * `code` - R source expected to evaluate to `TRUE`.
/// * `label` - Failure diagnostic label.
///
/// # Returns
/// `Ok(())` when `code` evaluates to `TRUE`.
///
/// # Errors
/// Propagates evaluation errors or assertion failures.
fn assert_r_true(s: &mut RSession, code: &str, label: &str) -> RookResult<()> {
    let out = s.eval_source(FileId::MIN, code)?;
    let lgl = rook_eval::coerce::to_lgl_vec(&out.value)?;
    ensure(
        lgl.as_slice() == [RLogical::True],
        &format!("{label}: expected TRUE, got {:?}", out.value),
    )
}

/// Evaluates `code` in `s` and asserts that evaluation fails with an error.
///
/// # Arguments
/// * `s` - Active [`RSession`].
/// * `code` - R source expected to raise an error.
/// * `label` - Failure diagnostic label.
///
/// # Returns
/// Returned [`RookError`].
///
/// # Errors
/// Returns an error if `code` unexpectedly succeeds.
fn assert_r_err(s: &mut RSession, code: &str, label: &str) -> RookResult<RookError> {
    match s.eval_source(FileId::MIN, code) {
        Err(e) => Ok(e),
        Ok(v) => Err(RookError::Runtime {
            message: format!("{label}: expected error, got {:?}", v.value),
            span: None,
        }),
    }
}

/// Verifies real, complex, and pivoted `LAPACK` decompositions (`%*%`, `solve`, `chol`, `qr.*`, `eigen`, `svd`, `norm`, `rcond`, `kappa`, `expm`, `Schur`, `determinant`).
#[test]
fn complex_and_pivoted_lapack_builtins_cover_all_paths() -> RookResult<()> {
    let mut s = RSession::with_in_memory_io(Vec::new());

    assert_r_true(
        &mut s,
        r#"
        # 1. Complex `%*%`, `crossprod`, `tcrossprod`, `solve`, `det`
        A <- matrix(c(2+1i, 1-1i, 1+1i, 3+0i), nrow = 2L, ncol = 2L,
                    dimnames = list(c("r1", "r2"), c("c1", "c2")))
        B <- matrix(c(1+0i, 0+2i, 2-1i, 1+1i), nrow = 2L, ncol = 2L,
                    dimnames = list(c("k1", "k2"), c("d1", "d2")))
        AB <- A %*% B
        ok_mm <- identical(rownames(AB), c("r1", "r2")) &&
            identical(colnames(AB), c("d1", "d2")) &&
            typeof(AB) == "complex"

        # 1-D vector promotion rules on complex `%*%`
        v2 <- c(1+1i, 2-1i)
        r_mat <- matrix(c(1+0i, 2+1i, 3-1i), nrow = 1L, ncol = 3L)
        c_mat <- matrix(c(1+0i, 2+1i, 3-1i), nrow = 3L, ncol = 1L)
        p_v_m <- v2 %*% A
        p_v_r1 <- v2 %*% r_mat
        p_m_v <- A %*% v2
        p_c1_v <- c_mat %*% v2
        p_vv <- v2 %*% v2
        p_na <- matrix(c(1+1i, NA_complex_), 1L, 2L) %*% matrix(c(1+0i, 1+0i), 2L, 1L)
        ok_vec_mm <- identical(dim(p_v_m), c(1L, 2L)) &&
            identical(dim(p_v_r1), c(2L, 3L)) &&
            identical(dim(p_m_v), c(2L, 1L)) &&
            identical(dim(p_c1_v), c(3L, 2L)) &&
            identical(dim(p_vv), c(1L, 1L)) &&
            is.na(p_na[1L, 1L])

        # Complex crossprod & tcrossprod (1-arg, 2-arg, 1-D vector promotion)
        cp1 <- crossprod(A)
        cp2 <- crossprod(A, B)
        cp_v <- crossprod(A, v2)
        tcp1 <- tcrossprod(A)
        tcp_v_match <- tcrossprod(A, v2)
        tcp_v_col <- tcrossprod(matrix(1+1i, 2L, 1L), c(2+0i, 3+1i, 4-1i))
        p_na_im <- matrix(c(1+0i, complex(real = 1, imaginary = NA_real_)), 1L, 2L) %*% matrix(c(1+0i, 1+0i), 2L, 1L)
        ok_cp <- max(Mod(cp1 - t(A) %*% A)) < 1e-11 &&
            max(Mod(cp2 - t(A) %*% B)) < 1e-11 &&
            identical(dim(cp_v), c(2L, 1L)) && is.na(p_na_im[1L, 1L]) &&
            max(Mod(tcp1 - A %*% t(A))) < 1e-11 &&
            identical(dim(tcp_v_match), c(2L, 1L)) &&
            identical(dim(tcp_v_col), c(2L, 3L))

        # Complex solve (inverse, 1-D RHS, 2-D RHS) & det
        A_inv <- solve(A)
        sol_1d <- solve(A, v2)
        sol_2d <- solve(A, B)
        d_a <- det(A)
        ok_solve <- max(Mod(A %*% A_inv - diag(2L))) < 1e-11 &&
            is.null(dim(sol_1d)) && max(Mod(drop(A %*% sol_1d) - v2)) < 1e-11 &&
            max(Mod(A %*% sol_2d - B)) < 1e-11 &&
            Mod(d_a - (A[1,1]*A[2,2] - A[1,2]*A[2,1])) < 1e-11

        # 2. Pivoted Cholesky, chol2inv, backsolve, forwardsolve
        spd <- matrix(c(5, 2, 2, 4), 2L, 2L)
        r_plain <- chol(spd)
        r_piv <- chol(spd, pivot = TRUE)
        psd <- matrix(c(1, 2, 2, 4), 2L, 2L)
        r_psd <- chol(psd, pivot = TRUE, tol = 1e-8)
        inv_spd <- chol2inv(r_plain)
        inv_sub <- chol2inv(r_plain, size = 1L)
        bs1 <- backsolve(r_plain, c(3, 4))
        bs2 <- backsolve(r_plain, matrix(c(3, 4, 1, 2), 2L, 2L), k = 2L, upper.tri = TRUE, transpose = TRUE)
        fs1 <- forwardsolve(t(r_plain), c(3, 4))
        cu <- matrix(c(2+1i, 0+0i, 1-1i, 3+0i), 2L, 2L)
        cbs1 <- backsolve(cu, c(1+1i, 2+0i))
        cbs2 <- backsolve(cu, B)
        cbs_real_tri <- backsolve(diag(2L), c(1+1i, 2-1i))
        ok_chol <- max(abs(t(r_plain) %*% r_plain - spd)) < 1e-11 &&
            attr(r_piv, "rank") == 2L &&
            attr(r_psd, "rank") == 1L &&
            max(abs(spd %*% inv_spd - diag(2L))) < 1e-11 &&
            identical(dim(inv_sub), c(1L, 1L)) &&
            max(abs(drop(r_plain %*% bs1) - c(3, 4))) < 1e-11 &&
            identical(dim(bs2), c(2L, 2L)) &&
            max(abs(drop(t(r_plain) %*% fs1) - c(3, 4))) < 1e-11 &&
            is.null(dim(cbs1)) && max(Mod(drop(cu %*% cbs1) - c(1+1i, 2+0i))) < 1e-11 &&
            max(Mod(cu %*% cbs2 - B)) < 1e-11

        ok_mm && ok_vec_mm && ok_cp && ok_solve && ok_chol
        "#,
        "complex matmul/solve/chol/backsolve",
    )?;

    assert_r_true(
        &mut s,
        r#"
        # 3. Full QR family (real, rank-deficient, LAPACK=TRUE, complex, mixed real-QR + complex-y)
        X <- matrix(c(1, 2, 3, 4, 5, 6, 2, 4, 6.5), nrow = 3L, ncol = 3L,
                    dimnames = list(c("o1", "o2", "o3"), c("x1", "x2", "x3")))
        qr_lin <- qr(X)
        qr_lap <- qr(X, LAPACK = TRUE)
        q_thin <- qr.Q(qr_lin)
        q_full <- qr.Q(qr_lin, complete = TRUE, Dvec = c(1, 2, 3))
        r_thin <- qr.R(qr_lin)
        r_full <- qr.R(qr_lin, complete = TRUE)
        x_rec <- qr.X(qr_lap)
        x_wide <- qr.X(qr(matrix(1:6, 3L, 2L)), complete = TRUE, ncol = 3L)

        y1 <- c(1, 0, 2)
        y2 <- matrix(c(1, 0, 2, 3, 1, 4), 3L, 2L)
        coef1 <- qr.coef(qr_lin, y1)
        coef2 <- qr.coef(qr_lin, y2)
        fit1 <- qr.fitted(qr_lin, y1)
        fit2 <- qr.fitted(qr_lin, y2, k = 2L)
        res1 <- qr.resid(qr_lin, y1)
        res2 <- qr.resid(qr_lin, y2)
        qy1 <- qr.qy(qr_lin, y1)
        qty2 <- qr.qty(qr_lin, y2)
        qsol_m <- qr.solve(X, y1)
        qsol_q <- qr.solve(qr_lin, y2)
        qsol_inv <- qr.solve(X)

        # Rank-deficient real QR -> NA_real_ in qr.coef
        X_def <- matrix(c(1, 2, 3, 2, 4, 6), 3L, 2L, dimnames = list(NULL, c("a", "b")))
        c_def <- qr.coef(qr(X_def), c(1, 2, 4))

        # Mixed real QR with complex RHS
        yc1 <- c(1+1i, 0-1i, 2+0i)
        yc2 <- matrix(c(1+1i, 0-1i, 2+0i, 1+0i, 2+1i, 3-1i), 3L, 2L)
        m_qy <- qr.qy(qr_lin, yc1)
        m_coef <- qr.coef(qr_lin, yc2)
        m_fit <- qr.fitted(qr_lin, yc1)
        m_res <- qr.resid(qr_lin, yc2)

        # Complex QR family (tall and wide, complete = TRUE/FALSE, ncol override)
        CX <- matrix(c(1+1i, 2+0i, 0-1i, 3+1i, 1-1i, 2+2i), 3L, 2L,
                     dimnames = list(NULL, c("u", "v")))
        cqr <- qr(CX, LAPACK = TRUE)
        cq <- qr.Q(cqr)
        cq_full <- qr.Q(cqr, complete = TRUE)
        cr <- qr.R(cqr)
        cx_rec <- qr.X(cqr)
        cx_comp <- qr.X(cqr, complete = TRUE)
        cx_ext <- qr.X(cqr, complete = TRUE, ncol = 3L)
        CX_def <- matrix(c(1+0i, 2+0i, 2+0i, 4+0i), 2L, 2L)
        c_def_coef <- qr.coef(qr(CX_def), c(1+0i, 2+1i))
        c_qsol <- qr.solve(matrix(c(2+1i, 0+0i, 1-1i, 3+0i), 2L, 2L), c(1+0i, 2+0i))
        c_qy <- qr.qy(cqr, yc1)
        c_qty <- qr.qty(cqr, yc2)
        c_coef <- qr.coef(cqr, yc1)
        c_fit <- qr.fitted(cqr, yc1)
        c_res <- qr.resid(cqr, yc1)

        is.qr(qr_lin) && !is.qr(list(a = 1)) && isTRUE(attr(qr_lap, "useLAPACK")) &&
            identical(dim(q_full), c(3L, 3L)) && identical(dim(r_full), c(3L, 3L)) &&
            max(abs(x_rec - X)) < 1e-10 && identical(dim(x_wide), c(3L, 3L)) &&
            identical(names(coef1), c("x1", "x2", "x3")) &&
            identical(rownames(coef2), c("x1", "x2", "x3")) &&
            max(abs(fit1 + res1 - y1)) < 1e-10 &&
            identical(dim(fit2), c(3L, 2L)) && identical(dim(res2), c(3L, 2L)) &&
            length(qy1) == 3L && identical(dim(qty2), c(3L, 2L)) &&
            max(abs(drop(X %*% qsol_m) - y1)) < 1e-10 &&
            max(abs(X %*% qsol_q - y2)) < 1e-10 &&
            max(abs(X %*% qsol_inv - diag(3L))) < 1e-10 &&
            any(is.na(c_def)) &&
            typeof(m_qy) == "complex" && typeof(m_coef) == "complex" &&
            typeof(m_fit) == "complex" && typeof(m_res) == "complex" &&
            identical(dim(cq), c(3L, 2L)) && identical(dim(cq_full), c(3L, 3L)) &&
            identical(dim(cr), c(2L, 2L)) && max(Mod(cx_rec - CX)) < 1e-10 &&
            identical(dim(cx_ext), c(3L, 3L)) &&
            length(c_qy) == 3L && identical(dim(c_qty), c(3L, 2L)) &&
            identical(names(c_coef), c("u", "v")) &&
            max(Mod(c_fit + c_res - yc1)) < 1e-10
        "#,
        "QR decomposition helper suite",
    )?;

    assert_r_true(
        &mut s,
        r#"
        # 4. eigen, svd, norm, rcond, kappa, expm, Schur, determinant
        sym_m <- matrix(c(4, 1, 1, 3), 2L, 2L)
        e_sym <- eigen(sym_m)
        e_sym_ov <- eigen(sym_m, only.values = TRUE)
        # Non-symmetric real matrix with distinct real eigenvalues
        ns_real <- matrix(c(4, 0, 2, 1), 2L, 2L)
        e_ns_r <- eigen(ns_real)
        e_ns_r_ov <- eigen(ns_real, only.values = TRUE)
        # Non-symmetric real rotation matrix with complex conjugate eigenvalues
        rot_m <- matrix(c(0, 1, -1, 0), 2L, 2L)
        e_rot <- eigen(rot_m)
        e_rot_ov <- eigen(rot_m, symmetric = FALSE, only.values = TRUE)
        # Complex Hermitian & general complex eigen
        herm_m <- matrix(c(3+0i, 1-2i, 1+2i, 5+0i), 2L, 2L)
        e_herm <- eigen(herm_m)
        e_herm_ov <- eigen(herm_m, only.values = TRUE)
        gen_cm <- matrix(c(1+2i, 3-1i, 0+1i, 2-2i), 2L, 2L)
        e_gen <- eigen(gen_cm)

        # SVD (real & complex with nu/nv)
        sv_r <- svd(matrix(1:6, 3L, 2L), nu = 1L, nv = 1L)
        sv_c <- svd(gen_cm, nu = 1L, nv = 2L)

        # norm, rcond, kappa, expm, Schur, determinant
        n_o <- norm(sym_m, "O")
        n_i <- norm(sym_m, "I")
        n_f <- norm(sym_m, "F")
        n_m <- norm(sym_m, "M")
        n_2 <- norm(sym_m, "2")
        n_def <- norm(sym_m)
        n_c <- norm(gen_cm, "F")
        rc_r <- rcond(sym_m)
        rc_tri <- rcond(chol(sym_m), triangular = TRUE)
        rc_c <- rcond(gen_cm, "I", triangular = FALSE)
        kp_est <- kappa(sym_m)
        kp_ex <- kappa.default(sym_m, exact = TRUE)
        em <- expm(matrix(c(0, 0, 0, 1), 2L, 2L))
        sch_t <- Schur(ns_real, vectors = TRUE)
        sch_f <- Schur(gen_cm, vectors = FALSE)
        det_pos <- determinant(sym_m, logarithm = TRUE)
        det_neg <- determinant(matrix(c(0, 1, 1, 0), 2L, 2L), logarithm = FALSE)
        det_zero <- determinant(matrix(c(1, 2, 2, 4), 2L, 2L), logarithm = FALSE)

        typeof(e_sym$values) == "double" && is.null(e_sym_ov$vectors) &&
            typeof(e_ns_r$values) == "double" && is.null(e_ns_r_ov$vectors) &&
            typeof(e_rot$values) == "complex" && is.null(e_rot_ov$vectors) &&
            typeof(e_herm$values) == "double" && is.null(e_herm_ov$vectors) &&
            typeof(e_gen$values) == "complex" &&
            identical(dim(sv_r$u), c(3L, 1L)) && identical(dim(sv_r$v), c(2L, 1L)) &&
            identical(dim(sv_c$u), c(2L, 1L)) && identical(dim(sv_c$v), c(2L, 2L)) &&
            n_o == n_def && n_i > 0 && n_f > 0 && n_m == 4 && n_2 > 0 && n_c > 0 &&
            rc_r > 0 && rc_tri > 0 && rc_c > 0 && kp_est >= 1 && kp_ex >= 1 &&
            abs(em[1, 1] - 1) < 1e-12 && abs(em[2, 2] - exp(1)) < 1e-12 &&
            length(sch_t) == 3L && length(sch_f) == 2L &&
            inherits(det_pos, "det") && det_pos$sign == 1L &&
            det_neg$sign == -1L && det_zero$sign == 0L
        "#,
        "eigen/svd/norm/rcond/kappa/expm/Schur/determinant",
    )?;

    // Hand-crafted minimal QR list without rank/pivot + error branches
    assert_r_true(
        &mut s,
        r"
        min_qr <- list(qr = matrix(c(2, 0, 0, 3), 2L, 2L), qraux = c(1, 1))
        min_cqr <- list(qr = matrix(c(2+0i, 0+0i, 0+0i, 3+0i), 2L, 2L), qraux = c(0+0i, 0+0i))
        min_mix_qr <- list(qr = matrix(c(2, 0, 0, 3), 2L, 2L), qraux = c(0+0i, 0+0i))
        tc_2mat <- tcrossprod(matrix(c(1+1i, 2+0i), 1L, 2L), matrix(c(3+0i, 4-1i), 1L, 2L))
        cp_real_cplx <- crossprod(matrix(c(1, 2, 3, 4), 2L, 2L), matrix(c(1+1i, 2+0i, 3-1i, 4+2i), 2L, 2L))
        sol_real_cplx <- solve(diag(2L), c(1+1i, 2-1i))
        identical(dim(qr.R(min_qr)), c(2L, 2L)) && identical(dim(qr.R(min_cqr)), c(2L, 2L)) &&
            identical(dim(qr.R(min_mix_qr)), c(2L, 2L)) && identical(dim(tc_2mat), c(1L, 1L)) &&
            typeof(cp_real_cplx) == 'complex' && typeof(sol_real_cplx) == 'complex'
        ",
        "minimal QR unpack fallbacks",
    )?;

    for bad in [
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
    ] {
        let mut fresh = RSession::with_in_memory_io(Vec::new());
        let _ = assert_r_err(&mut fresh, bad, bad)?;
    }

    Ok(())
}

/// Verifies S4 `dgCMatrix` and `lgCMatrix` constructors, metadata, `[`/`[<-`, `SpGEMM`, and sparse Cholesky/LU `solve`.
#[test]
fn sparse_dgc_and_lgc_matrix_s4_builtins_cover_all_paths() -> RookResult<()> {
    let mut s = RSession::with_in_memory_io(Vec::new());

    assert_r_true(
        &mut s,
        r#"
        # 1. Constructors: sparseMatrix (triplet, symmetric, 0-based, compressed p), Matrix, Diagonal
        sm <- sparseMatrix(
            i = c(1L, 3L, 2L, 3L),
            j = c(1L, 1L, 2L, 3L),
            x = c(4.0, 1.0, 5.0, 6.0),
            dims = c(3L, 3L),
            dimnames = list(c("r1", "r2", "r3"), c("c1", "c2", "c3"))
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

        # Matrix() auto-sparsity & explicit sparse = TRUE/FALSE & reshape existing 2-D matrix
        m_auto_sp <- Matrix(c(0, 0, 0, 5), nrow = 2L, ncol = 2L)
        m_auto_dn <- Matrix(c(1, 2, 3, 0), nrow = 2L, ncol = 2L)
        m_lgl_sp <- Matrix(c(FALSE, FALSE, FALSE, TRUE), nrow = 2L, ncol = 2L)
        m_lgl_dn <- Matrix(c(TRUE, TRUE, TRUE, FALSE), nrow = 2L, ncol = 2L)
        m_from_2d <- Matrix(matrix(c(0, 0, 0, 9), 2L, 2L), sparse = TRUE)
        m_2d_nr <- Matrix(matrix(1:4, 2L, 2L), nrow = 4L, sparse = TRUE)
        m_2d_nc <- Matrix(matrix(1:4, 2L, 2L), ncol = 4L, sparse = TRUE)
        m_keep_sp <- Matrix(m_from_2d)
        m_to_dn <- Matrix(m_from_2d, sparse = FALSE)

        # Diagonal()
        d_id <- Diagonal(3L)
        d_num <- Diagonal(x = c(2.0, 0.0, 4.0))
        d_lgl <- Diagonal(x = c(TRUE, FALSE))

        isS4(sm) && inherits(sm, "dgCMatrix") && inherits(sm, "CsparseMatrix") &&
            inherits(sm, "Matrix") && validObject(sm) &&
            inherits(sm_lgl_sym, "lgCMatrix") && inherits(sm_pat_sym, "lgCMatrix") &&
            identical(dim(sm_idx0), c(2L, 2L)) &&
            inherits(sm_p_num, "dgCMatrix") && inherits(sm_p_lgl, "lgCMatrix") &&
            inherits(sm_p_pat, "lgCMatrix") &&
            isS4(m_auto_sp) && !isS4(m_auto_dn) &&
            isS4(m_lgl_sp) && !isS4(m_lgl_dn) &&
            isS4(m_keep_sp) && !isS4(m_to_dn) &&
            nnzero(d_id) == 3L && nnzero(d_num) == 2L && nnzero(d_lgl) == 1L
        "#,
        "sparseMatrix / Matrix / Diagonal constructors",
    )?;

    assert_r_true(
        &mut s,
        r#"
        # 2. Metadata, coercions, nnzero, transpose, reductions, diag, linear algebra
        sm <- sparseMatrix(
            i = c(1L, 2L, 1L, 2L),
            j = c(1L, 1L, 2L, 2L),
            x = c(5.0, 2.0, 2.0, 4.0),
            dimnames = list(c("a", "b"), c("u", "v"))
        )
        sm_shared <- sm
        dimnames(sm) <- list(c("r1", "r2"), c("c1", "c2"))
        dn_sm_get <- dimnames(sm)
        dn_only_col <- sparseMatrix(i = 1L, j = 1L, x = 1.0, dims = c(2L, 2L), dimnames = list(NULL, c("c1", "c2")))
        dn_only_row <- sparseMatrix(i = 1L, j = 1L, x = 1.0, dims = c(2L, 2L), dimnames = list(c("r1", "r2"), NULL))
        unshared_sp <- Diagonal(2L)
        dimnames(unshared_sp) <- list(c("u1", "u2"), c("v1", "v2"))
        setClass("NonSparseS4", slots = c(a = "numeric"))
        ns_obj <- new("NonSparseS4", a = 1)
        ok_ns_s4 <- length(ns_obj) == 1L && is.null(dim(ns_obj))

        lg <- sparseMatrix(i = c(1L, 2L), j = c(1L, 2L), x = c(TRUE, NA), dims = c(2L, 2L))
        lg_shared <- lg
        dimnames(lg) <- NULL

        # nnzero with NA handling across sparse and dense
        sm_na <- sparseMatrix(i = c(1L, 2L), j = c(1L, 2L), x = c(3.0, NA_real_), dims = c(2L, 2L))
        nz_ok <- is.na(nnzero(sm_na)) && nnzero(sm_na, na.counted = TRUE) == 2L &&
            nnzero(sm_na, na.counted = FALSE) == 1L &&
            is.na(nnzero(lg)) && nnzero(c(TRUE, FALSE, TRUE)) == 2L &&
            nnzero(c(0, 2, 0, 5)) == 2L

        # rowSums, colSums, rowMeans, colMeans (including na.rm = TRUE/FALSE, all-NA row, & 2x0 matrix)
        rs1 <- rowSums(sm)
        cs1 <- colSums(sm)
        rm_na_f <- rowMeans(sm_na, na.rm = FALSE)
        rm_na_t <- rowMeans(sm_na, na.rm = TRUE)
        cm_na_t <- colMeans(sm_na, na.rm = TRUE)
        sm_all_na_1x1 <- sparseMatrix(i = 1L, j = 1L, x = NA_real_, dims = c(1L, 1L))
        rm_all_na <- rowMeans(sm_all_na_1x1, na.rm = TRUE)
        sm_2x0 <- sparseMatrix(i = integer(0), j = integer(0), x = numeric(0), dims = c(2L, 0L))
        rm_2x0 <- rowMeans(sm_2x0, na.rm = FALSE)
        sm_0x0 <- sparseMatrix(i = integer(0), j = integer(0), x = numeric(0), dims = c(0L, 0L))
        rm_0 <- rowMeans(sm_0x0)

        # Sparse %*% (sparse*sparse, sparse*dense, dense*sparse, 1-D promotions), crossprod, solve, chol, qr, svd, eigen, norm, rcond, kappa, expm, Schur, determinant, det
        sp_prod <- sm %*% sm
        sd_mat <- sm %*% matrix(c(1, 2, 3, 4), 2L, 2L)
        sd_vec <- sm %*% c(1, 2)
        sd_1col <- sparseMatrix(i = 1:2, j = c(1L, 1L), x = c(2, 3), dims = c(2L, 1L)) %*% c(4, 5)
        ds_mat <- matrix(c(1, 2, 3, 4), 2L, 2L) %*% sm
        ds_vec <- c(1, 2) %*% sm
        ds_1row <- c(4, 5) %*% sparseMatrix(i = c(1L, 1L), j = 1:2, x = c(2, 3), dims = c(1L, 2L))

        cp1 <- crossprod(sm)
        tcp1 <- tcrossprod(sm)
        cp_ss <- crossprod(sm, sm)
        tcp_ss <- tcrossprod(sm, sm)
        cp_sd <- crossprod(sm, matrix(1:4, 2L, 2L))
        tcp_ds <- tcrossprod(matrix(1:4, 2L, 2L), sm)
        cp_ds <- crossprod(matrix(1:4, 2L, 2L), sm)
        tcp_sd <- tcrossprod(sm, matrix(1:4, 2L, 2L))

        # Sparse SPD Cholesky solve AND general asymmetric sparse LU solve
        asym <- sparseMatrix(i = c(1L, 2L, 1L, 2L), j = c(1L, 1L, 2L, 2L), x = c(1.0, 3.0, 2.0, 4.0))
        sol_spd_1d <- solve(sm, c(7, 6))
        sol_asym_2d <- solve(asym, matrix(c(5, 11, 1, 2), 2L, 2L))
        sol_inv <- solve(sm)
        sol_sp_rhs <- solve(sm, sm)
        sol_dn_sp <- solve(as.matrix(sm), sm)
        sp_chol <- chol(sm)
        sp_chol_piv <- chol(sm, pivot = TRUE)

        # Passing sparse matrices to LAPACK analysis functions
        ok_analysis <- chol2inv(sp_chol)[1, 1] > 0 &&
            backsolve(sp_chol, sp_chol)[1, 1] == 1 &&
            is.qr(qr(sm)) && length(eigen(sm)$values) == 2L &&
            length(svd(sm)$d) == 2L && norm(sm, "F") > 0 &&
            rcond(sm) > 0 && kappa(sm) >= 1 && expm(sm)[1, 1] > 0 &&
            length(Schur(sm)) == 3L && determinant(sm)$sign == 1L && det(sm) == 16

        identical(dim(sm), c(2L, 2L)) && nrow(sm) == 2L && ncol(sm) == 2L && length(sm) == 4L &&
            is.list(dn_sm_get) && is.list(dimnames(dn_only_col)) && is.list(dimnames(dn_only_row)) &&
            ok_ns_s4 && is.nan(rm_all_na[1L]) && all(is.nan(rm_2x0)) &&
            identical(rownames(sm), c("r1", "r2")) && identical(colnames(sm), c("c1", "c2")) &&
            identical(rownames(sm_shared), c("a", "b")) && is.null(dimnames(lg)) &&
            is.null(rownames(lg)) && length(as.numeric(sm)) == 4L &&
            length(as.integer(sm)) == 4L && length(as.logical(lg)) == 4L &&
            identical(dim(as.matrix(lg)), c(2L, 2L)) &&
            inherits(t(sm), "dgCMatrix") && inherits(t(lg), "lgCMatrix") &&
            identical(diag(sm), c(5, 4)) && identical(diag(lg), c(TRUE, NA)) &&
            nz_ok && identical(names(rs1), c("r1", "r2")) && identical(names(cs1), c("c1", "c2")) &&
            is.na(rm_na_f[2L]) && rm_na_t[2L] == 0 && cm_na_t[2L] == 0 && length(rm_0) == 0L &&
            isS4(sp_prod) && identical(dim(sd_mat), c(2L, 2L)) && identical(dim(sd_vec), c(2L, 1L)) &&
            identical(dim(sd_1col), c(2L, 2L)) && identical(dim(ds_mat), c(2L, 2L)) &&
            identical(dim(ds_vec), c(1L, 2L)) && identical(dim(ds_1row), c(2L, 2L)) &&
            isS4(cp1) && isS4(tcp1) && isS4(cp_ss) && isS4(tcp_ss) &&
            !isS4(cp_sd) && !isS4(tcp_ds) && !isS4(cp_ds) && !isS4(tcp_sd) &&
            max(abs(sol_spd_1d - c(1, 1))) < 1e-11 &&
            max(abs(as.matrix(asym) %*% sol_asym_2d - matrix(c(5, 11, 1, 2), 2L, 2L))) < 1e-11 &&
            max(abs(as.matrix(sm) %*% sol_inv - diag(2L))) < 1e-11 &&
            max(abs(sol_sp_rhs - diag(2L))) < 1e-11 &&
            max(abs(sol_dn_sp - diag(2L))) < 1e-11 &&
            isS4(sp_chol) && !isS4(sp_chol_piv) && ok_analysis
        "#,
        "sparse matrix metadata, reductions, SpGEMM, and sparse Cholesky/LU solve",
    )?;

    assert_r_true(
        &mut s,
        r#"
        # 3. Sparse `[` subsetting, `[<-` subassignment, S4 validity checks, and `show` formatting
        sm <- sparseMatrix(
            i = c(1L, 3L, 2L),
            j = c(1L, 2L, 3L),
            x = c(10.0, NA_real_, 30.0),
            dims = c(3L, 3L),
            dimnames = list(c("r1", "r2", "r3"), c("c1", "c2", "c3"))
        )
        lg <- sparseMatrix(
            i = c(1L, 2L, 3L),
            j = c(1L, 2L, 3L),
            x = c(TRUE, FALSE, NA),
            dims = c(3L, 3L),
            dimnames = list(c("a", "b", "c"), c("x", "y", "z"))
        )
        # Subsetting: empty, 1-D, 2-D drop = TRUE/FALSE, character, negative
        s_all <- sm[]
        s_1d <- sm[c(1L, 6L)]
        s_row_drop <- sm[1L, ]
        s_col_drop <- sm[, 1L]
        s_2d_nodrop <- sm[1:2, 1:2]
        s_sub_keep <- sm[1:2, c("c1", "c3"), drop = FALSE]
        l_row_drop <- lg[1L, ]
        l_col_drop <- lg[, 1L]
        l_2d_nodrop <- lg[1:2, 1:2]
        l_sub_keep <- lg[1:2, 1:2, drop = FALSE]

        # Subassignment: 2-D & 1-D on both dgCMatrix & lgCMatrix, unshared & shared COW copy
        unshared_sub <- Diagonal(2L)
        unshared_sub[1L, 2L] <- 7.0
        sm_copy <- sm
        sm[1L, 2L] <- 99.0
        sm[1L] <- 11.0
        lg_copy <- lg
        lg[1L, 2L] <- TRUE
        lg[1L] <- FALSE
        lg_prom <- lg_copy
        lg_prom[1L, 1L] <- 4.5
        lg_1d_prom <- lg_copy
        lg_1d_prom[2L] <- 2.5

        # Formatting (`show` / `print`) including > 20x20 preview truncation (both tall & wide)
        big_num <- Diagonal(25L)
        wide_num <- sparseMatrix(i = 1L, j = 25L, x = 1.0, dims = c(1L, 25L))
        big_lgl <- sparseMatrix(i = c(1L, 22L), j = c(1L, 1L), x = TRUE, dims = c(25L, 25L))
        wide_lgl <- sparseMatrix(i = 1L, j = 25L, x = TRUE, dims = c(1L, 25L))
        lg_explicit <- sparseMatrix(i = 1:3, p = 0:3, x = c(TRUE, FALSE, NA), dims = c(3L, 3L))
        txt_sm <- paste(capture.output(show(sm)), collapse = "\n")
        txt_lg <- paste(capture.output(show(lg_explicit)), collapse = "\n")
        txt_bn <- paste(capture.output(show(big_num)), collapse = "\n")
        txt_wn <- paste(capture.output(show(wide_num)), collapse = "\n")
        txt_bl <- paste(capture.output(show(big_lgl)), collapse = "\n")
        txt_wl <- paste(capture.output(show(wide_lgl)), collapse = "\n")

        # S4 validity failure diagnostics via `.rook_validate_sparse_csc`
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
            lg[1L, 2L] && !lg[1L, 1L] && inherits(lg_prom, "dgCMatrix") &&
            inherits(lg_1d_prom, "dgCMatrix") &&
            grepl("sparse Matrix", txt_sm) && grepl("NA", txt_sm) &&
            grepl("\\|", txt_lg) && grepl(":", txt_lg) && grepl("\\?", txt_lg) &&
            grepl("stored entries", txt_bn) && grepl("stored entries", txt_bl) &&
            is.character(.rook_validate_sparse_csc(bad1)) &&
            is.character(.rook_validate_sparse_csc(bad2)) &&
            is.character(.rook_validate_sparse_csc(bad3)) &&
            is.character(.rook_validate_sparse_csc(bad4)) &&
            is.character(.rook_validate_sparse_csc(bad5)) &&
            is.character(.rook_validate_sparse_csc(bad_lg)) &&
            grepl("invalid sparse", txt_bad_num) && grepl("invalid sparse", txt_bad_lgl)
        "#,
        "sparse indexing, subassignment, validity, and formatting",
    )?;

    // Direct Rust helper edge cases on non-S4 inputs & sparse error branches
    ensure(
        rook_eval::linalg_sparse_builtins::s4_to_csc_f64(&rook_eval::value::RVal::Null).is_err(),
        "s4_to_csc_f64 non-S4",
    )?;
    ensure(
        rook_eval::linalg_sparse_builtins::s4_to_csc_lgl(&rook_eval::value::RVal::Null).is_err(),
        "s4_to_csc_lgl non-S4",
    )?;
    ensure(
        rook_eval::linalg_sparse_builtins::extract_sparse_dimnames(&rook_eval::value::RVal::Null)
            .is_none(),
        "extract_sparse_dimnames non-S4",
    )?;
    ensure(
        matches!(
            rook_eval::linalg_sparse_builtins::sparse_dim_rval(&rook_eval::value::RVal::Null),
            rook_eval::value::RVal::Null
        ),
        "sparse_dim_rval non-S4",
    )?;
    ensure(
        rook_eval::linalg_sparse_builtins::sparse_length_u64(&rook_eval::value::RVal::Null) == 1,
        "sparse_length_u64 fallback",
    )?;
    let mut warns = Vec::new();
    let mut cow_zero = 0_u64;
    ensure(
        rook_eval::linalg_sparse_builtins::set_sparse_dimnames(
            &rook_eval::value::RVal::Null,
            &rook_eval::value::RVal::Null,
            &mut cow_zero,
        )
        .is_err(),
        "set_sparse_dimnames non-S4",
    )?;
    let mut null_target = rook_eval::value::RVal::Null;
    ensure(
        rook_eval::linalg_sparse_builtins::apply_sparse_subassign(
            &mut null_target,
            &[rook_eval::value::RVal::Null],
            &rook_eval::value::RVal::Null,
            &mut cow_zero,
            &mut warns,
        )
        .is_err(),
        "apply_sparse_subassign non-S4",
    )?;
    ensure(
        rook_eval::linalg_sparse_builtins::eval_sparse_matmul_r(
            &rook_eval::value::RVal::Null,
            &rook_eval::value::RVal::Null,
            &mut warns,
        )
        .is_err(),
        "eval_sparse_matmul_r neither sparse",
    )?;
    let mut bad_dn_s4 = rook_eval::value::S4Box {
        class_name: "dgCMatrix".to_owned(),
        slots: std::collections::BTreeMap::new(),
    };
    bad_dn_s4
        .slots
        .insert("Dimnames".to_owned(), rook_eval::value::RVal::Null);
    ensure(
        rook_eval::linalg_sparse_builtins::extract_sparse_dimnames(&rook_eval::value::RVal::S4(
            std::rc::Rc::new(bad_dn_s4),
        ))
        .is_none(),
        "extract_sparse_dimnames non-list slot",
    )?;

    for bad in [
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
        // Corrupt S4 slot error propagation across sparse operations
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
    ] {
        let mut fresh = RSession::with_in_memory_io(Vec::new());
        let _ = assert_r_err(&mut fresh, bad, bad)?;
    }

    // Direct S4Box slot corruption verification (bypassing S4 `@<-` slot-class guard)
    let valid_dim = s.eval_source(FileId::MIN, "c(1L, 1L)")?.value;
    let valid_p = s.eval_source(FileId::MIN, "c(0L, 1L)")?.value;
    let valid_i = s.eval_source(FileId::MIN, "0L")?.value;
    let bad_env = RVal::Env(0);
    for (cls, dim_v, p_v, i_v, x_v, use_lgl) in [
        (
            "dgCMatrix",
            bad_env.clone(),
            valid_p.clone(),
            valid_i.clone(),
            bad_env.clone(),
            false,
        ),
        (
            "dgCMatrix",
            valid_dim.clone(),
            bad_env.clone(),
            valid_i.clone(),
            bad_env.clone(),
            false,
        ),
        (
            "dgCMatrix",
            valid_dim.clone(),
            valid_p.clone(),
            bad_env.clone(),
            bad_env.clone(),
            false,
        ),
        (
            "dgCMatrix",
            valid_dim.clone(),
            valid_p.clone(),
            valid_i.clone(),
            bad_env.clone(),
            false,
        ),
        (
            "lgCMatrix",
            valid_dim.clone(),
            valid_p.clone(),
            valid_i.clone(),
            bad_env.clone(),
            true,
        ),
        ("lgCMatrix", valid_dim, valid_p, valid_i, bad_env, false),
    ] {
        let mut slots = BTreeMap::new();
        slots.insert("Dim".to_owned(), dim_v);
        slots.insert("p".to_owned(), p_v);
        slots.insert("i".to_owned(), i_v);
        slots.insert("x".to_owned(), x_v);
        let raw_s4 = RVal::S4(Rc::new(S4Box {
            class_name: cls.to_owned(),
            slots,
        }));
        let is_err = if use_lgl {
            s4_to_csc_lgl(&raw_s4).is_err()
        } else {
            s4_to_csc_f64(&raw_s4).is_err()
        };
        ensure(is_err, "expected corrupt S4Box slot extraction error")?;
    }

    Ok(())
}

/// Verifies `parallel::` multi-core `mclapply`, `mcmapply`, `PSOCK`/`FORK` worker clusters, and `L'Ecuyer-CMRG` stream stepping.
#[test]
fn parallel_multicore_mclapply_clusters_and_cmrg_streams_cover_all_paths() -> RookResult<()> {
    // 1. Real OS host adapter (`OsParallelHostAdapter`)
    let mut os_sess = RSession::new(Vec::new());
    assert_r_true(
        &mut os_sess,
        r"
        library(parallel)
        c_log <- detectCores(logical = TRUE)
        c_phys <- detectCores(all.tests = TRUE, logical = FALSE)
        is.integer(c_log) && c_log >= 1L && is.integer(c_phys) && c_phys >= 1L
        ",
        "OsParallelHostAdapter detectCores",
    )?;

    // 2. Virtualized `FixedParallelHostAdapter` (multi-core + unknown `NA_integer_`)
    let mut s = RSession::with_in_memory_io(Vec::new());
    s.vm.set_parallel_host(Box::new(FixedParallelHostAdapter::new(Some(8), Some(4))));
    assert_r_true(
        &mut s,
        "parallel::detectCores(logical = TRUE) == 8L && parallel::detectCores(logical = FALSE) == 4L",
        "FixedParallelHostAdapter 8/4",
    )?;
    s.vm.set_parallel_host(Box::new(FixedParallelHostAdapter::new(None, None)));
    assert_r_true(
        &mut s,
        "is.na(parallel::detectCores(logical = TRUE)) && is.na(parallel::detectCores(logical = FALSE))",
        "FixedParallelHostAdapter None -> NA",
    )?;
    s.vm.set_parallel_host(Box::new(FixedParallelHostAdapter::new(Some(2), Some(1))));

    // 3. Multi-core `mclapply`, `mcmapply`, and `L'Ecuyer-CMRG` reproducibility across core counts
    assert_r_true(
        &mut s,
        r#"
        library(parallel)

        # splitIndices & nextRNGStream/nextRNGSubStream edge cases
        si1 <- splitIndices(7L, 3L)
        si2 <- splitIndices(2L, 5L)
        si3 <- splitIndices(0L, 3L)
        si3b <- splitIndices(5L, 0L)
        si4 <- splitIndices(4L, 1L)
        set.seed(77L, kind = "L'Ecuyer-CMRG")
        st_a <- nextRNGStream(.Random.seed)
        st_b <- nextRNGSubStream(st_a)
        cmrg_raw1 <- .rook_cmrg_step(.Random.seed, FALSE)
        cmrg_raw2 <- .rook_cmrg_step(.Random.seed, TRUE)
        ns_fast_clos <- evalq((function(a) function(x) x + a + pi)(1)(2), asNamespace("parallel"))
        identical(cmrg_raw1, st_a) && identical(cmrg_raw2, nextRNGSubStream(.Random.seed)) && abs(ns_fast_clos - (3 + pi)) < 1e-12 &&
        {
        delayedAssign("lazy_global_unused", 99L)
        mc_single_2core <- mclapply(list(42L), identity, mc.cores = 2L)
        mc_named_chr <- mclapply(c(k1 = "x", k2 = "y"), paste0, "_z", mc.cores = 1L)

        # mc.reset.stream under non-CMRG & CMRG
        set.seed(10L, kind = "Mersenne-Twister")
        mc.reset.stream()
        mt_draws <- mclapply(1:3, function(i) runif(1L), mc.cores = 2L, mc.set.seed = TRUE)
        mt_same <- mclapply(1:2, function(i) runif(1L), mc.cores = 2L, mc.set.seed = FALSE)

        set.seed(2026L, kind = "L'Ecuyer-CMRG")
        mc.reset.stream()
        draws_1core <- unlist(mclapply(1:6, function(i) rnorm(2L),
                                       mc.cores = 1L, mc.preschedule = FALSE, mc.set.seed = TRUE))
        set.seed(2026L, kind = "L'Ecuyer-CMRG")
        draws_4core <- unlist(mclapply(1:6, function(i) rnorm(2L),
                                       mc.cores = 4L, mc.preschedule = FALSE, mc.set.seed = TRUE))
        # Consecutive mclapply advances mc_stream_seed
        draws_next <- unlist(mclapply(1:4, function(i) rnorm(1L), mc.cores = 2L, mc.preschedule = TRUE))

        # Lexical + .GlobalEnv capture, extra named & positional args, options(mc.cores), character & empty X
        global_bias <- 100L
        make_adder <- function(k) function(x, scale = 1L, shift = 0L) (x + k) * scale + shift + global_bias
        fn_add <- make_adder(5L)
        options(mc.cores = 2L)
        res_named <- mclapply(c(a = 1L, b = 2L, c = 3L), fn_add, 2L, shift = 7L)
        res_chr <- mclapply(c("x", "y"), paste0, "_ok", mc.cores = 2L)
        res_empty <- mclapply(list(), identity, mc.cores = 2L)

        # mcmapply: multi-core, recycling, MoreArgs (named & positional), SIMPLIFY (vector, matrix, list, FALSE), USE.NAMES
        mm_vec <- mcmapply(function(x, y, z, w = 0L) x + y + z + w,
                           c(u = 1L, v = 2L), 10:13,
                           MoreArgs = list(100L, w = 5L),
                           SIMPLIFY = TRUE, USE.NAMES = TRUE, mc.cores = 2L)
        mm_mat <- mcmapply(function(x, y) c(r1 = x, r2 = y),
                           c("c1", "c2", "c3"), 1:3,
                           SIMPLIFY = TRUE, USE.NAMES = TRUE, mc.preschedule = FALSE, mc.cores = 2L)
        mm_rag <- mcmapply(function(n) seq_len(n), 1:3, MoreArgs = NULL, SIMPLIFY = TRUE, USE.NAMES = TRUE, mc.cores = 2L)
        mm_unnamed_num <- mcmapply(`+`, x = 1:2, y = 3:4, SIMPLIFY = TRUE, USE.NAMES = TRUE, mc.cores = 1L)
        mm_nosimp <- mcmapply(`+`, 1:3, 4:6, SIMPLIFY = FALSE, USE.NAMES = FALSE, mc.cores = 1L)
        mm_empty1 <- mcmapply(`+`)
        mm_empty2 <- mcmapply(`+`, integer(0), 1:3)
        mm_empty_list <- simplify2array # sanity check

        length(si1) == 3L && length(si2) == 2L && length(si3) == 0L && length(si4) == 1L &&
            mt_draws[[1L]] != mt_draws[[2L]] && mt_same[[1L]] == mt_same[[2L]] &&
            identical(draws_1core, draws_4core) && length(draws_next) == 4L &&
            identical(names(res_named), c("a", "b", "c")) &&
            res_named$a == (1L + 5L) * 2L + 7L + 100L &&
            is.null(names(res_chr)) && res_chr[[2L]] == "y_ok" &&
            length(res_empty) == 0L &&
            identical(names(mm_vec), c("u", "v", "u", "v")) && mm_vec[1L] == 116L &&
            identical(dim(mm_mat), c(2L, 3L)) && identical(colnames(mm_mat), c("c1", "c2", "c3")) &&
            is.list(mm_rag) && is.list(mm_nosimp) &&
            length(mm_empty1) == 0L && length(mm_empty2) == 0L
        }
        "#,
        "mclapply, mcmapply, and L'Ecuyer-CMRG multi-core reproducibility",
    )?;

    // 4. PSOCK & FORK worker clusters, default cluster, RNG stream seeding, export, evalQ, apply, par*
    assert_r_true(
        &mut s,
        r#"
        library(parallel)

        # Default spec (uses detectCores() == 2), character hostnames (with NA fallback), FORK cluster
        cl_def <- makeCluster()
        stopCluster(cl_def)
        cl_hosts <- makeCluster(c("worker1", NA_character_), type = "SOCK")
        txt_cl <- paste(capture.output(print(cl_hosts)), collapse = "\n")
        txt_empty_cl <- paste(capture.output(print.cluster(structure(list(), class = "cluster"))), collapse = "\n")
        txt_na_host_cl <- paste(capture.output(print.cluster(structure(list(list(NA_character_)), class = "cluster"))), collapse = "\n")
        txt_prim_node_cl <- paste(capture.output(print.cluster(structure(list(1L), class = "cluster"))), collapse = "\n")
        txt_nonlist_cl <- paste(capture.output(print.cluster(structure(1L, class = "cluster"))), collapse = "\n")
        stopCluster(cl_hosts)

        fork_var <- 77L
        cl_fork <- makeForkCluster(2L)
        fork_vals <- parSapply(cl_fork, 1:2, function(i) i + fork_var)
        stopCluster(cl_fork)

        # Full PSOCK cluster workflow + default cluster registration
        cl <- makePSOCKcluster(2L)
        setDefaultCluster(cl)
        has_def <- inherits(getDefaultCluster(), "SOCKcluster")

        # Export from .GlobalEnv and custom environment
        shared_k <- 10L
        custom_env <- new.env(parent = emptyenv())
        custom_env$mult <- 3L
        clusterExport(NULL, "shared_k")
        clusterExport(cl, "mult", envir = custom_env)

        # clusterEvalQ mutates persistent worker state
        eq_res <- clusterEvalQ(NULL, { local_bias <- 5L; shared_k + local_bias })
        cc_res <- clusterCall(cl = NULL, fun = function(a, b = 1L) local_bias + a + b, 2L, b = 4L)

        # clusterSetRNGStream (explicit iseed & NULL iseed)
        clusterSetRNGStream(NULL, 999L)
        r_a <- unlist(clusterEvalQ(cl, runif(2L)))
        clusterSetRNGStream(cl, 999L)
        r_b <- unlist(clusterEvalQ(cl, runif(2L)))
        clusterSetRNGStream(cl, NULL)
        r_c <- unlist(clusterEvalQ(cl, runif(1L)))

        # clusterApply & clusterApplyLB (with extra positional & named args, plus empty x)
        ca1 <- clusterApply(NULL, 1:5, function(x, p, q = 0L) x * mult + p + q, 10L, q = 1L)
        ca2 <- clusterApplyLB(cl, 1L, function(x) x + local_bias)
        ca_empty <- clusterApply(cl, list(), identity)

        # parLapply & parSapply (named X, character X, USE.NAMES = FALSE, simplify = FALSE, empty X)
        pl <- parLapply(NULL, c(p = 1L, q = 2L, r = 3L), function(x, d, e = 0L) x + d + e, 5L, e = 2L)
        pl_unnamed <- parLapply(cl, c("a", "b"), identity)
        ps_zero_len <- parSapply(cl, 1:2, function(x) integer(0))
        ps_list_elem <- parSapply(cl, 1:2, function(x) list(x))
        ps_mat_nonames <- parSapply(cl, 1:2, function(x) c(x, x + 1L))
        ps_mat_outer_only <- parSapply(cl, c(c1 = 1L, c2 = 2L), function(x) c(x, x + 1L))
        ps_chr <- parSapply(cl, c("aa", "bbb"), nchar)
        ps_noname <- parSapply(cl, c("aa", "bbb"), nchar, USE.NAMES = FALSE)
        ps_list <- parSapply(cl, 1:2, function(x) x * 2L, simplify = FALSE)
        ps_empty <- parSapply(cl, list(), identity)

        # parApply, parRapply, parCapply (with and without dimnames, vector & scalar FUN, 0-row matrix)
        M <- matrix(1:6, nrow = 2L, ncol = 3L,
                    dimnames = list(c("row1", "row2"), c("col1", "col2", "col3")))
        M_nodn <- matrix(1:6, nrow = 2L, ncol = 3L)
        pa_row <- parApply(NULL, M, 1L, function(v, add, sc = 1L) sum(v) * sc + add, 1L, sc = 2L)
        pa_col_list <- parApply(cl, M_nodn, 2L, range, simplify = FALSE)
        pr_sum <- parRapply(NULL, M, sum)
        pc_rng <- parCapply(cl, M, range)
        M_zero <- matrix(numeric(0), nrow = 0L, ncol = 2L)
        pr_zero <- parRapply(cl, M_zero, sum)

        # stopCluster clears default cluster; setDefaultCluster(NULL) also works
        stopCluster(cl)
        cleared_def <- is.null(getDefaultCluster())
        cl2 <- makeCluster(1L, type = "FORK")
        setDefaultCluster(cl2)
        setDefaultCluster(NULL)
        cleared_null <- is.null(getDefaultCluster())
        stopCluster(cl2)

        grepl("worker1", txt_cl) && grepl("localhost", txt_empty_cl) &&
            identical(fork_vals, c(78L, 79L)) && has_def &&
            identical(eq_res, list(15L, 15L)) && identical(cc_res, list(11L, 11L)) &&
            identical(r_a, r_b) && r_a[1L] != r_a[3L] && length(r_c) == 2L &&
            length(ca1) == 5L && ca1[[1L]] == 14L && identical(ca2, list(6L)) &&
            length(ca_empty) == 0L &&
            identical(names(pl), c("p", "q", "r")) && pl$p == 8L &&
            identical(names(ps_chr), c("aa", "bbb")) && is.null(names(ps_noname)) &&
            is.list(ps_list) && is.list(ps_empty) &&
            identical(names(pa_row), c("row1", "row2")) && pa_row[1L] == 19L &&
            is.list(pa_col_list) && identical(names(pr_sum), c("row1", "row2")) &&
            length(pc_rng) == 6L && length(pr_zero) == 0L &&
            cleared_def && cleared_null
        "#,
        "PSOCK/FORK clusters, clusterSetRNGStream, clusterEvalQ, and parApply family",
    )?;

    // 5. Worker fault (`E1504` `ParallelWorkerFault`) and argument validation error branches
    let worker_err = assert_r_err(
        &mut s,
        "parallel::mclapply(1:2, function(i) if (i == 2L) stop('worker_boom') else i, mc.cores = 2L)",
        "mclapply worker stop",
    )?;
    ensure(
        matches!(worker_err, RookError::ParallelWorkerFault { .. }),
        "expected E1504 ParallelWorkerFault",
    )?;

    for bad in [
        "parallel::detectCores(all.tests = new.env())",
        "parallel::detectCores(all.tests = NA)",
        "parallel::detectCores(logical = NA)",
        "parallel::detectCores(logical = logical(0))",
        "parallel::splitIndices(new.env(), 2L)",
        "parallel::splitIndices(4L, new.env())",
        "parallel::nextRNGStream(new.env())",
        "parallel::nextRNGStream(1:5)",
        "{ set.seed(1L, kind = 'Mersenne-Twister'); parallel::nextRNGStream(.Random.seed) }",
        "{ .Random.seed <- 'bad'; parallel::mc.reset.stream() }",
        "{ .Random.seed <- 'bad'; parallel::mclapply(1:2, identity) }",
        "{ .Random.seed <- 'bad'; parallel::mcmapply(identity, 1:2) }",
        "parallel::mclapply()",
        "parallel::mclapply(1:2)",
        "parallel::mclapply(1:2, 'no_such_fn_xyz')",
        "parallel::mclapply(1:2, identity, mc.preschedule = NA)",
        "parallel::mclapply(1:2, identity, mc.set.seed = NA)",
        "parallel::mclapply(1:2, identity, mc.cores = new.env())",
        "parallel::mclapply(1:2, identity, mc.cores = 0L)",
        "parallel::mclapply(1:2, identity, mc.cores = NA_integer_)",
        "parallel::mclapply(1:1e11, identity)",
        "parallel::mcmapply()",
        "parallel::mcmapply('no_such_fn_xyz', 1:2)",
        "parallel::mcmapply(`+`, 1:2, 3:4, SIMPLIFY = NA)",
        "parallel::mcmapply(`+`, 1:2, 3:4, USE.NAMES = NA)",
        "parallel::mcmapply(`+`, 1:2, 3:4, mc.preschedule = NA)",
        "parallel::mcmapply(`+`, 1:2, 3:4, mc.set.seed = NA)",
        "parallel::mcmapply(`+`, 1:2, 3:4, mc.cores = 0L)",
        "parallel::mcmapply(`+`, 1:2, 3:4, MoreArgs = 5L)",
        "parallel::mcmapply(identity, 1:1e11)",
        "parallel::mcmapply(function(x) stop('mcm_boom'), 1:2, mc.cores = 2L)",
        "parallel::makeCluster(2L, type = 'MPI')",
        "parallel::makeCluster(character(0))",
        "parallel::makeCluster(new.env())",
        "parallel::makeCluster(0L)",
        "parallel::makeCluster(NA_integer_)",
        "parallel::stopCluster()",
        "parallel::stopCluster(123L)",
        "parallel::setDefaultCluster(123L)",
        "{ cbad <- structure(list(), class = 'cluster'); parallel::stopCluster(cbad) }",
        "{ cbad2 <- structure(list(), class = 'cluster', cluster_id = NA_integer_); parallel::stopCluster(cbad2) }",
        "{ cbad3 <- structure(list(), class = 'cluster'); attr(cbad3, 'cluster_id') <- new.env(); parallel::stopCluster(cbad3) }",
        "{ c1 <- parallel::makeCluster(1L); parallel::stopCluster(c1); parallel::stopCluster(c1) }",
        "parallel::clusterSetRNGStream(123L, 1L)",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterSetRNGStream(c1, new.env()) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterSetRNGStream(c1, NA_integer_) }",
        "{ c1 <- parallel::makeCluster(1L); .Random.seed <- 'bad'; parallel::clusterSetRNGStream(c1, NULL) }",
        "parallel::clusterExport(123L, 'x')",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterExport(c1) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterExport(c1, new.env()) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterExport(c1, 'x', envir = 123L) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterExport(c1, NA_character_) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterExport(c1, 'no_such_var_xyz') }",
        "parallel::clusterEvalQ(123L, 1L)",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterEvalQ(c1, break) }",
        "parallel::clusterCall(123L, identity)",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterCall(c1) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterCall(c1, 'no_such_fn_xyz') }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterCall(c1, function() stop('cc_boom')) }",
        "parallel::clusterApply(123L, 1:2, identity)",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterApply(c1) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterApply(c1, 1:2) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterApply(c1, 1:2, 'no_such_fn_xyz') }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterApply(c1, 1:1e11, identity) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::clusterApply(c1, 1:2, function(z) stop('ca_boom')) }",
        "parallel::parLapply(123L, 1:2, identity)",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parLapply(c1) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parLapply(c1, 1:2) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parLapply(c1, 1:2, 'no_such_fn_xyz') }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parSapply(c1, 1:2, identity, simplify = NA) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parSapply(c1, 1:2, identity, USE.NAMES = NA) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parLapply(c1, 1:1e11, identity) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parLapply(c1, 1:2, function(z) stop('pl_boom')) }",
        "parallel::parApply(123L, matrix(1, 2, 2), 1L, sum)",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parApply(c1) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parApply(c1, matrix(1, 2, 2)) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parApply(c1, matrix(1, 2, 2), new.env(), sum) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parApply(c1, matrix(1, 2, 2), 3L, sum) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parApply(c1, matrix(1, 2, 2), 1L) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parApply(c1, matrix(1, 2, 2), 1L, 'no_such_fn_xyz') }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parApply(c1, matrix(1, 2, 2), 1L, sum, simplify = NA) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parApply(c1, 1:4, 1L, sum) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parApply(c1, matrix(1, 2, 2), 1L, function(r) stop('pa_boom')) }",
        "{ c1 <- parallel::makeCluster(1L); on.exit(parallel::stopCluster(c1)); parallel::parRapply(c1, matrix(1:4, 2, 2), function(r) new.env()) }",
        "withCallingHandlers(parallel::splitIndices('not_int', 2L), warning = function(w) stop('warn_abort'))",
    ] {
        let mut fresh = RSession::with_in_memory_io(Vec::new());
        let _ = assert_r_err(&mut fresh, bad, bad)?;
    }

    Ok(())
}
