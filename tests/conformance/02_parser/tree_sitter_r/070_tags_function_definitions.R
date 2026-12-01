# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: test/tags/function-definitions.R
# RUN: %rook_fc1 --unparse %s

fn <- function() {
# <- definition.function
}

fn = function() {
# <- definition.function
}

fn <- function(a, b) {
# <- definition.function

  bar <- function() {}
  # ^ definition.function
}

"fn" <- function() {
# <- definition.function
}

"fn" = function() {
# <- definition.function
}

'fn' <- function() {
# <- definition.function
}

'fn' = function() {
# <- definition.function
}

`fn` <- function() {
# <- definition.function
}

`fn` = function() {
# <- definition.function
}
