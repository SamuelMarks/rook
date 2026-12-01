# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 04.4: Sequence generation (:, seq, seq.int, seq_len, seq_along, rep, rep.int, rep_len).
# RUN: %rook run %s

# --- colon_operator_int_and_double ---
print(1L:5L)
print(5L:1L)
print((-2L):2L)
print(typeof(1L:5L))
print(1.5:5.5)
print(5.5:1.5)
print(tryCatch({ NA_integer_:3L; "OK" }, error = function(e) "NA_SEQ_ERR"))
# CHECK: [1] 1 2 3 4 5
# CHECK-NEXT: [1] 5 4 3 2 1
# CHECK-NEXT: [1] -2 -1  0  1  2
# CHECK-NEXT: [1] "integer"
# CHECK-NEXT: [1] 1.5 2.5 3.5 4.5 5.5
# CHECK-NEXT: [1] 5.5 4.5 3.5 2.5 1.5
# CHECK-NEXT: [1] "NA_SEQ_ERR"

# --- seq_seq_int_seq_len_seq_along ---
print(seq(from = 2, to = 10, by = 2))
print(seq(from = 10, to = 2, by = -3))
print(seq(from = 0, to = 1, length.out = 5L))
print(seq.int(1L, 7L, 2L))
print(seq_len(4L))
print(length(seq_len(0L)))
print(seq_along(c("a", "b", "c")))
print(length(seq_along(character(0))))
# CHECK-NEXT: [1]  2  4  6  8 10
# CHECK-NEXT: [1] 10  7  4
# CHECK-NEXT: [1] 0.00 0.25 0.50 0.75 1.00
# CHECK-NEXT: [1] 1 3 5 7
# CHECK-NEXT: [1] 1 2 3 4
# CHECK-NEXT: [1] 0
# CHECK-NEXT: [1] 1 2 3
# CHECK-NEXT: [1] 0

# --- rep_rep_int_rep_len ---
print(rep(c(10L, 20L), times = 3L))
print(rep(c(10L, 20L), times = c(1L, 3L)))
print(rep(c(10L, 20L), each = 2L))
print(rep(c(10L, 20L, 30L), length.out = 7L))
print(rep.int(c(4L, 5L), c(2L, 1L)))
print(rep_len(c(7L, 8L, 9L), 5L))
print(length(rep_len(1L:3L, 0L)))
# CHECK-NEXT: [1] 10 20 10 20 10 20
# CHECK-NEXT: [1] 10 20 20 20
# CHECK-NEXT: [1] 10 10 20 20
# CHECK-NEXT: [1] 10 20 30 10 20 30 10
# CHECK-NEXT: [1] 4 4 5
# CHECK-NEXT: [1] 7 8 9 7 8
# CHECK-NEXT: [1] 0
