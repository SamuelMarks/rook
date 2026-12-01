# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Behavioral Specification Card (DOM10-OOP-001)

id = DOM10-OOP-001
domain = 10
title = Implicit S3 classes, UseMethod, NextMethod, Group Generics, and Internal Generics
contract = Matrices report implicit class c('matrix', 'array'), UseMethod/NextMethod traverse the S3 class vector, and Ops group generics fall back with warning on conflicting methods.

case = matrix_implicit_class | identical(class(matrix(1L, 2L, 2L)), c("matrix", "array")) => [1] TRUE
case = matrix_oldclass_null | is.null(oldClass(matrix(1L, 2L, 2L))) => [1] TRUE
case = inherits_check | inherits(structure(1L, class = c("sub", "super")), "super") => [1] TRUE
case = unclass_strips | is.null(oldClass(unclass(structure(1L, class = 'box')))) => [1] TRUE
