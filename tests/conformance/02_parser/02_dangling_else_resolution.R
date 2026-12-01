# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# RUN: %rook_fc1 --emit-ast %s
# Domain 02.4: Dangling-else resolution inside { ... } and (...) vs top-level statements.

if (c1) if (c2) 1L else 2L

if (c1) (if (c2) 1L) else 2L

{
  if (c1)
    1L
  else
    2L
}

(if (c1) 1L
 else 2L)

if (c1) 1L
2L

# CHECK: (program
# CHECK-NEXT: (if (sym "c1") (if (sym "c2") (int 1L) (int 2L)))
# CHECK-NEXT: (if (sym "c1") (if (sym "c2") (int 1L)) (int 2L))
# CHECK-NEXT: (block (if (sym "c1") (int 1L) (int 2L)))
# CHECK-NEXT: (if (sym "c1") (int 1L) (int 2L))
# CHECK-NEXT: (if (sym "c1") (int 1L))
# CHECK-NEXT: (int 2L)
# CHECK-NEXT: )
