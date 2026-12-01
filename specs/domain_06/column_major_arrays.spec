# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Behavioral Specification Card (DOM06-ARR-001)

id = DOM06-ARR-001
domain = 6
title = Column-major array layout, reshaping, transpose, and matrix multiplication
contract = Matrices and N-D arrays store elements in Fortran column-major order, propagate outer dimnames across %*%, and flexibly promote 1D vectors.

case = col_major_first_row | identical(matrix(1L:6L, nrow = 2L, ncol = 3L)[1L, ], c(1L, 3L, 5L)) => [1] TRUE
case = byrow_first_row | identical(matrix(1L:6L, nrow = 2L, ncol = 3L, byrow = TRUE)[1L, ], c(1L, 2L, 3L)) => [1] TRUE
case = transpose_dims | identical(dim(t(matrix(1L:6L, 2L, 3L))), c(3L, 2L)) => [1] TRUE
case = aperm_dims | identical(dim(aperm(array(1L:24L, c(2L, 3L, 4L)), c(3L, 1L, 2L))), c(4L, 2L, 3L)) => [1] TRUE
case = vec_vec_matmul | identical(dim(c(1.0, 2.0, 3.0) %*% c(4.0, 5.0, 6.0)), c(1L, 1L)) => [1] TRUE
