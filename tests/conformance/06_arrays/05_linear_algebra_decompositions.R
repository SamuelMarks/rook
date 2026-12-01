# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 06.5: Numerical linear algebra (solve, qr, chol, eigen, svd, det, backsolve) and singular/NA/Inf handling.
# RUN: %rook run %s

# --- solve_det_and_backsolve ---
a <- matrix(c(4.0, 1.0, 2.0, 3.0), nrow = 2L, ncol = 2L)
b <- c(9.0, 7.0)
x <- solve(a, b)
ainv <- solve(a)
print(max(abs(as.numeric(a %*% x) - b)) < 1e-12)
print(max(abs(ainv %*% a - diag(2L))) < 1e-12)
print(round(det(a), 10L))
u <- matrix(c(2.0, 0.0, 3.0, 4.0), nrow = 2L, ncol = 2L)
bs <- backsolve(u, c(11.0, 8.0))
print(max(abs(as.numeric(u %*% bs) - c(11.0, 8.0))) < 1e-12)
# CHECK: [1] TRUE
# CHECK-NEXT: [1] TRUE
# CHECK-NEXT: [1] 10
# CHECK-NEXT: [1] TRUE

# --- qr_chol_eigen_and_svd_identities ---
spd <- matrix(c(4.0, 2.0, 2.0, 5.0), nrow = 2L, ncol = 2L)
r_chol <- chol(spd)
print(max(abs(t(r_chol) %*% r_chol - spd)) < 1e-12)
qf <- qr(spd)
print(c(qf$rank, max(abs(qr.Q(qf) %*% qr.R(qf) - spd)) < 1e-12))
eg <- eigen(spd, symmetric = TRUE)
print(round(eg$values, 6L))
recon_eg <- eg$vectors %*% diag(eg$values) %*% t(eg$vectors)
print(max(abs(recon_eg - spd)) < 1e-12)
sv <- svd(matrix(c(3.0, 0.0, 0.0, -5.0), 2L, 2L))
print(round(sv$d, 10L))
recon_sv <- sv$u %*% diag(sv$d) %*% t(sv$v)
print(max(abs(recon_sv - matrix(c(3.0, 0.0, 0.0, -5.0), 2L, 2L))) < 1e-12)
# CHECK-NEXT: [1] TRUE
# CHECK-NEXT: [1] 2 1
# CHECK-NEXT: [1] 6.561553 2.438447
# CHECK-NEXT: [1] TRUE
# CHECK-NEXT: [1] 5 3
# CHECK-NEXT: [1] TRUE

# --- singular_na_and_inf_linear_algebra_errors ---
sing <- matrix(c(1.0, 2.0, 2.0, 4.0), 2L, 2L)
print(round(det(sing), 12L))
print(tryCatch({ solve(sing); "OK" }, error = function(e) "SINGULAR_ERR"))
print(tryCatch({ chol(matrix(c(-1.0, 0.0, 0.0, 1.0), 2L, 2L)); "OK" }, error = function(e) "NOT_PD_ERR"))
print(tryCatch({ svd(matrix(c(1.0, NA_real_, 0.0, 1.0), 2L, 2L)); "OK" }, error = function(e) "NA_SVD_ERR"))
print(tryCatch({ eigen(matrix(c(1.0, Inf, 0.0, 1.0), 2L, 2L)); "OK" }, error = function(e) "INF_EIGEN_ERR"))
# CHECK-NEXT: [1] 0
# CHECK-NEXT: [1] "SINGULAR_ERR"
# CHECK-NEXT: [1] "NOT_PD_ERR"
# CHECK-NEXT: [1] "NA_SVD_ERR"
# CHECK-NEXT: [1] "INF_EIGEN_ERR"
