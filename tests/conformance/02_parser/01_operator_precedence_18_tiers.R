# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# RUN: %rook_fc1 --emit-ast %s
# Domain 02.3: Exhaustive 18-level R operator precedence & associativity matrix.

# Tiers 18 -> 17 -> 16: namespace, member/slot, call/subset
pkg::obj$slot@field[1L][[2L]](3L)

# Tier 15 (right-assoc ^) vs Tier 14 (unary -) vs Tier 13 (:)
-2 ^ 3 ^ 2
-1L:5L

# Tier 12 (%any% & |> left-assoc) vs Tier 11 (* /) vs Tier 10 (+ -)
1L + 2L * 3L:4L %in% c |> f()

# Tier 9 (relational) vs Tier 8 (unary !) vs Tier 7 (& &&) vs Tier 6 (| ||)
!a == b & c < d || e != g && (p < q) == r

# Tier 5 (~ unary/binary) vs Tier 4 (-> ->>) vs Tier 3 (<- <<-) vs Tier 2 (=) vs Tier 1 (?)
y <- ~x1 + x2
z = a <- b <<- 1L
v -> u ->> w
?topic
pkg ? fn = 1L

# CHECK: (program
# CHECK-NEXT: (call (subset2 (subset1 (member @ (member $ (ns :: id:"pkg" id:"obj") id:"slot") id:"field") (arg _ (int 1L))) (arg _ (int 2L))) (arg _ (int 3L)))
# CHECK-NEXT: (unary - (binary ^ (dbl 2 0x4000000000000000) (binary ^ (dbl 3 0x4008000000000000) (dbl 2 0x4000000000000000))))
# CHECK-NEXT: (binary : (unary - (int 1L)) (int 5L))
# CHECK-NEXT: (binary + (int 1L) (binary * (int 2L) (pipe |> (binary %in% (binary : (int 3L) (int 4L)) (sym "c")) (call (sym "f")))))
# CHECK-NEXT: (binary || (binary & (unary ! (binary == (sym "a") (sym "b"))) (binary < (sym "c") (sym "d"))) (binary && (binary != (sym "e") (sym "g")) (binary == (binary < (sym "p") (sym "q")) (sym "r"))))
# CHECK-NEXT: (assign <- (sym "y") (unary ~ (binary + (sym "x1") (sym "x2"))))
# CHECK-NEXT: (assign = (sym "z") (assign <- (sym "a") (assign <<- (sym "b") (int 1L))))
# CHECK-NEXT: (assign ->> (assign -> (sym "v") (sym "u")) (sym "w"))
# CHECK-NEXT: (unary ? (sym "topic"))
# CHECK-NEXT: (binary ? (sym "pkg") (assign = (sym "fn") (int 1L)))
# CHECK-NEXT: )
