# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# RUN: %rook_fc1 --emit-tokens %s
# Domain 01.1: Whitespace, '#' comments, and UTF-8 source handling.

  x   <-   10L   # inline comment after integer
# full-line comment between statements
y <- "café"

# CHECK: IDENT(x)
# CHECK-NEXT: LASSIGN
# CHECK-NEXT: INT(10L)
# CHECK-NEXT: NEWLINE
# CHECK-NEXT: IDENT(y)
# CHECK-NEXT: LASSIGN
# CHECK-NEXT: STR("café")
# CHECK-NEXT: NEWLINE
# CHECK-NEXT: EOF
