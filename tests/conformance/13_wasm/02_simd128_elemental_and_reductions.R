# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 13.2: WebAssembly SIMD128 (f64x2 / i32x4) elemental vectorization and odd-tail reductions.
# RUN: %rook run %s

# --- f64x2_unrolled_and_odd_remainder_epilogue ---
x <- as.numeric(1L:129L)
y <- as.numeric(129L:1L)
fma_out <- x * 2.0 + y
fms_out <- x * 3.0 - y
print(sum(fma_out))
print(sum(fms_out))
print(c(min(fma_out), max(fma_out)))
# CHECK: [1] 25155
# CHECK-NEXT: [1] 16770
# CHECK-NEXT: [1] 131 259

# --- simd128_single_opcode_rounding_and_sqrt ---
u <- c(-3.75, -1.25, -0.5, 0.0, 0.5, 1.25, 3.75, 4.0, 9.0)
print(floor(u[1L:7L]))
print(ceiling(u[1L:7L]))
print(trunc(u[1L:7L]))
print(sqrt(c(4.0, 9.0, 16.0, 25.0, 36.0)))
# CHECK-NEXT: [1] -4 -2 -1  0  0  1  3
# CHECK-NEXT: [1] -3 -1  0  0  1  2  4
# CHECK-NEXT: [1] -3 -1  0  0  0  1  3
# CHECK-NEXT: [1] 2 3 4 5 6

# --- i32x4_integer_vector_arithmetic_and_overflow_promotion ---
ix <- 1L:65L
iy <- 65L:1L
print(sum(ix + iy))
print(is.na(2147483647L + 1L))
# CHECK-NEXT: [1] 4290
# CHECK-NEXT: [1] TRUE
