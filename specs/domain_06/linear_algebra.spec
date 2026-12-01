# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Behavioral Specification Card (DOM06-ARR-002)

id = DOM06-ARR-002
domain = 6
title = Dense linear algebra factorizations and singular matrix diagnostics
contract = solve, qr, chol, eigen, svd, det, and backsolve satisfy fundamental algebraic identities and reject singular systems.

case = solve_2x2 | all(abs(solve(matrix(c(4.0, 1.0, 2.0, 3.0), 2L, 2L), c(1.0, 2.0)) - c(-0.1, 0.7)) < 1e-12) => [1] TRUE
case = det_2x2 | abs(det(matrix(c(4.0, 1.0, 2.0, 3.0), 2L, 2L)) - 10.0) < 1e-12 => [1] TRUE
case = qr_full_rank | identical(qr(matrix(c(1.0, 0.0, 0.0, 2.0), 2L, 2L))$rank, 2L) => [1] TRUE
case = singular_solve_err | identical(tryCatch({ solve(matrix(c(1.0, 2.0, 2.0, 4.0), 2L, 2L)); "OK" }, error = function(e) "ERR"), "ERR") => [1] TRUE
