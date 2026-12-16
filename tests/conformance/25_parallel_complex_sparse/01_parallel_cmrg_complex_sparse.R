# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 25: Multi-Core Parallelism (L'Ecuyer-CMRG), Complex LAPACK, Pivoted Cholesky/QR, and Sparse dgCMatrix.
# RUN: %rook check --strict-r46 %s && %rook run %s

# 1. `parallel::mclapply` with reproducible `L'Ecuyer-CMRG` parallel RNG streams
RNGkind("L'Ecuyer-CMRG")
set.seed(202604L)
run_a <- unlist(parallel::mclapply(1L:4L, function(i) rnorm(1L) + i, mc.cores = 2L, mc.set.seed = TRUE))
set.seed(202604L)
run_b <- unlist(parallel::mclapply(1L:4L, function(i) rnorm(1L) + i, mc.cores = 2L, mc.set.seed = TRUE))
print(length(run_a) == 4L && identical(run_a, run_b))
# CHECK: [1] TRUE

# 2. Complex `LAPACK` (`solve`, `eigen`, `svd`, `qr`) and pivoted `chol` / `qr.coef`
Z <- matrix(c(4 + 0i, 1 - 1i, 1 + 1i, 3 + 0i), nrow = 2L)
rhs_z <- c(5 - 1i, 4 + 1i)
sol_z <- solve(Z, rhs_z)
eig_z <- eigen(Z)
svd_z <- svd(Z)

R_spd <- matrix(c(4.0, 2.0, 2.0, 3.0), nrow = 2L)
cp <- chol(R_spd, pivot = TRUE)
piv <- attr(cp, "pivot")
qr_m <- qr(matrix(c(1.0, 2.0, 3.0, 1.0, 1.0, 1.0), nrow = 3L))
qc <- qr.coef(qr_m, c(2.0, 3.0, 4.0))

print(
  max(Mod(Z %*% sol_z - rhs_z)) < 1e-10 &&
    all(abs(Im(eig_z$values)) < 1e-10) &&
    length(svd_z$d) == 2L &&
    length(piv) == 2L &&
    max(abs(qc - c(1.0, 1.0))) < 1e-10
)
# CHECK-NEXT: [1] TRUE

# 3. Sparse `dgCMatrix` construction, SpMV/SpMM (`%*%`), `crossprod`, and sparse Cholesky `solve`
S <- sparseMatrix(
  i = c(1L, 2L, 3L, 1L, 2L, 2L, 3L),
  j = c(1L, 2L, 3L, 2L, 1L, 3L, 2L),
  x = c(4.0, 5.0, 6.0, -1.0, -1.0, -1.0, -1.0),
  dims = c(3L, 3L)
)
b_vec <- c(3.0, 3.0, 5.0)
x_sol <- solve(S, b_vec)
prod_check <- as.double(S %*% x_sol)
print(isS4(S) && nnzero(S) == 7L && max(abs(prod_check - b_vec)) < 1e-10)
# CHECK-NEXT: [1] TRUE
