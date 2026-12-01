# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: literals.txt :: Invalid Identifiers
# RUN: %rook_fc1 --unparse %s

# R does not allow identifiers to start with a `.` followed by a digit, as this
# would cause ambiguity with `.1L` and `.1i`. R itself rejects this as a syntax
# error, we currently parse this as `.1` followed by `foo`, just like we do with
# `1foo` (#190).
.1foo
