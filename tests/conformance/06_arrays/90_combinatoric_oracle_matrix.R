# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 06 Combinatoric Matrix & Linear Algebra Matrix
# RUN: %rook run %s

m23 <- matrix(c(1.0, -2.0, 3.0, 4.0, -5.0, 6.0), 2L, 3L)
m32 <- matrix(c(2.0, 1.0, -1.0, 3.0, 0.5, 4.0), 3L, 2L)
spd2 <- matrix(c(5.0, 2.0, 2.0, 3.0), 2L, 2L)

print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * 1.0, nrow = 1L, ncol = 6L, byrow = FALSE))))
# CHECK: [1] 21
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * 1.0, nrow = 1L, ncol = 6L, byrow = FALSE))))
# CHECK-NEXT: [1] 1 2 3 4 5 6
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * 1.0, nrow = 1L, ncol = 6L, byrow = FALSE))))
# CHECK-NEXT: [1] 3.5
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * 1.0, nrow = 1L, ncol = 6L, byrow = FALSE))))
# CHECK-NEXT: [1] 1 2 3 4 5 6
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * 1.0, nrow = 1L, ncol = 6L, byrow = FALSE)))))
# CHECK-NEXT: [1] 1 2 3 4 5 6
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * 1.0, nrow = 1L, ncol = 6L, byrow = FALSE)))))
# CHECK-NEXT:  [1]  1  2  3  4  5  6  2  4  6  8 10 12  3  6  9 12 15 18  4  8 12 16 20 24  5
# CHECK-NEXT: [26] 10 15 20 25 30  6 12 18 24 30 36
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * 1.0, nrow = 1L, ncol = 6L, byrow = FALSE)))))
# CHECK-NEXT: [1] 91
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * -2.0, nrow = 1L, ncol = 6L, byrow = FALSE))))
# CHECK-NEXT: [1] -42
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * -2.0, nrow = 1L, ncol = 6L, byrow = FALSE))))
# CHECK-NEXT: [1]  -2  -4  -6  -8 -10 -12
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * -2.0, nrow = 1L, ncol = 6L, byrow = FALSE))))
# CHECK-NEXT: [1] -7
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * -2.0, nrow = 1L, ncol = 6L, byrow = FALSE))))
# CHECK-NEXT: [1]  -2  -4  -6  -8 -10 -12
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * -2.0, nrow = 1L, ncol = 6L, byrow = FALSE)))))
# CHECK-NEXT: [1]  -2  -4  -6  -8 -10 -12
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * -2.0, nrow = 1L, ncol = 6L, byrow = FALSE)))))
# CHECK-NEXT:  [1]   4   8  12  16  20  24   8  16  24  32  40  48  12  24  36  48  60  72  16
# CHECK-NEXT: [20]  32  48  64  80  96  20  40  60  80 100 120  24  48  72  96 120 144
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * -2.0, nrow = 1L, ncol = 6L, byrow = FALSE)))))
# CHECK-NEXT: [1] 364
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * 5.0, nrow = 1L, ncol = 6L, byrow = FALSE))))
# CHECK-NEXT: [1] 105
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * 5.0, nrow = 1L, ncol = 6L, byrow = FALSE))))
# CHECK-NEXT: [1]  5 10 15 20 25 30
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * 5.0, nrow = 1L, ncol = 6L, byrow = FALSE))))
# CHECK-NEXT: [1] 17.5
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * 5.0, nrow = 1L, ncol = 6L, byrow = FALSE))))
# CHECK-NEXT: [1]  5 10 15 20 25 30
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * 5.0, nrow = 1L, ncol = 6L, byrow = FALSE)))))
# CHECK-NEXT: [1]  5 10 15 20 25 30
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * 5.0, nrow = 1L, ncol = 6L, byrow = FALSE)))))
# CHECK-NEXT:  [1]  25  50  75 100 125 150  50 100 150 200 250 300  75 150 225 300 375 450 100
# CHECK-NEXT: [20] 200 300 400 500 600 125 250 375 500 625 750 150 300 450 600 750 900
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * 5.0, nrow = 1L, ncol = 6L, byrow = FALSE)))))
# CHECK-NEXT: [1] 2275
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * 1.0, nrow = 1L, ncol = 6L, byrow = TRUE))))
# CHECK-NEXT: [1] 21
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * 1.0, nrow = 1L, ncol = 6L, byrow = TRUE))))
# CHECK-NEXT: [1] 1 2 3 4 5 6
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * 1.0, nrow = 1L, ncol = 6L, byrow = TRUE))))
# CHECK-NEXT: [1] 3.5
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * 1.0, nrow = 1L, ncol = 6L, byrow = TRUE))))
# CHECK-NEXT: [1] 1 2 3 4 5 6
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * 1.0, nrow = 1L, ncol = 6L, byrow = TRUE)))))
# CHECK-NEXT: [1] 1 2 3 4 5 6
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * 1.0, nrow = 1L, ncol = 6L, byrow = TRUE)))))
# CHECK-NEXT:  [1]  1  2  3  4  5  6  2  4  6  8 10 12  3  6  9 12 15 18  4  8 12 16 20 24  5
# CHECK-NEXT: [26] 10 15 20 25 30  6 12 18 24 30 36
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * 1.0, nrow = 1L, ncol = 6L, byrow = TRUE)))))
# CHECK-NEXT: [1] 91
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * -2.0, nrow = 1L, ncol = 6L, byrow = TRUE))))
# CHECK-NEXT: [1] -42
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * -2.0, nrow = 1L, ncol = 6L, byrow = TRUE))))
# CHECK-NEXT: [1]  -2  -4  -6  -8 -10 -12
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * -2.0, nrow = 1L, ncol = 6L, byrow = TRUE))))
# CHECK-NEXT: [1] -7
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * -2.0, nrow = 1L, ncol = 6L, byrow = TRUE))))
# CHECK-NEXT: [1]  -2  -4  -6  -8 -10 -12
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * -2.0, nrow = 1L, ncol = 6L, byrow = TRUE)))))
# CHECK-NEXT: [1]  -2  -4  -6  -8 -10 -12
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * -2.0, nrow = 1L, ncol = 6L, byrow = TRUE)))))
# CHECK-NEXT:  [1]   4   8  12  16  20  24   8  16  24  32  40  48  12  24  36  48  60  72  16
# CHECK-NEXT: [20]  32  48  64  80  96  20  40  60  80 100 120  24  48  72  96 120 144
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * -2.0, nrow = 1L, ncol = 6L, byrow = TRUE)))))
# CHECK-NEXT: [1] 364
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * 5.0, nrow = 1L, ncol = 6L, byrow = TRUE))))
# CHECK-NEXT: [1] 105
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * 5.0, nrow = 1L, ncol = 6L, byrow = TRUE))))
# CHECK-NEXT: [1]  5 10 15 20 25 30
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * 5.0, nrow = 1L, ncol = 6L, byrow = TRUE))))
# CHECK-NEXT: [1] 17.5
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * 5.0, nrow = 1L, ncol = 6L, byrow = TRUE))))
# CHECK-NEXT: [1]  5 10 15 20 25 30
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * 5.0, nrow = 1L, ncol = 6L, byrow = TRUE)))))
# CHECK-NEXT: [1]  5 10 15 20 25 30
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * 5.0, nrow = 1L, ncol = 6L, byrow = TRUE)))))
# CHECK-NEXT:  [1]  25  50  75 100 125 150  50 100 150 200 250 300  75 150 225 300 375 450 100
# CHECK-NEXT: [20] 200 300 400 500 600 125 250 375 500 625 750 150 300 450 600 750 900
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * 5.0, nrow = 1L, ncol = 6L, byrow = TRUE)))))
# CHECK-NEXT: [1] 2275
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * 1.0, nrow = 2L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1]  9 12
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * 1.0, nrow = 2L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1]  3  7 11
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * 1.0, nrow = 2L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1] 3 4
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * 1.0, nrow = 2L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1] 1.5 3.5 5.5
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * 1.0, nrow = 2L, ncol = 3L, byrow = FALSE)))))
# CHECK-NEXT: [1] 1 3 5 2 4 6
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * 1.0, nrow = 2L, ncol = 3L, byrow = FALSE)))))
# CHECK-NEXT: [1]  5 11 17 11 25 39 17 39 61
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * 1.0, nrow = 2L, ncol = 3L, byrow = FALSE)))))
# CHECK-NEXT: [1] 35 44 44 56
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * -2.0, nrow = 2L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1] -18 -24
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * -2.0, nrow = 2L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1]  -6 -14 -22
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * -2.0, nrow = 2L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1] -6 -8
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * -2.0, nrow = 2L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1]  -3  -7 -11
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * -2.0, nrow = 2L, ncol = 3L, byrow = FALSE)))))
# CHECK-NEXT: [1]  -2  -6 -10  -4  -8 -12
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * -2.0, nrow = 2L, ncol = 3L, byrow = FALSE)))))
# CHECK-NEXT: [1]  20  44  68  44 100 156  68 156 244
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * -2.0, nrow = 2L, ncol = 3L, byrow = FALSE)))))
# CHECK-NEXT: [1] 140 176 176 224
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * 5.0, nrow = 2L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1] 45 60
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * 5.0, nrow = 2L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1] 15 35 55
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * 5.0, nrow = 2L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1] 15 20
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * 5.0, nrow = 2L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1]  7.5 17.5 27.5
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * 5.0, nrow = 2L, ncol = 3L, byrow = FALSE)))))
# CHECK-NEXT: [1]  5 15 25 10 20 30
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * 5.0, nrow = 2L, ncol = 3L, byrow = FALSE)))))
# CHECK-NEXT: [1]  125  275  425  275  625  975  425  975 1525
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * 5.0, nrow = 2L, ncol = 3L, byrow = FALSE)))))
# CHECK-NEXT: [1]  875 1100 1100 1400
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * 1.0, nrow = 2L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1]  6 15
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * 1.0, nrow = 2L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1] 5 7 9
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * 1.0, nrow = 2L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1] 2 5
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * 1.0, nrow = 2L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1] 2.5 3.5 4.5
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * 1.0, nrow = 2L, ncol = 3L, byrow = TRUE)))))
# CHECK-NEXT: [1] 1 2 3 4 5 6
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * 1.0, nrow = 2L, ncol = 3L, byrow = TRUE)))))
# CHECK-NEXT: [1] 17 22 27 22 29 36 27 36 45
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * 1.0, nrow = 2L, ncol = 3L, byrow = TRUE)))))
# CHECK-NEXT: [1] 14 32 32 77
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * -2.0, nrow = 2L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1] -12 -30
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * -2.0, nrow = 2L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1] -10 -14 -18
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * -2.0, nrow = 2L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1]  -4 -10
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * -2.0, nrow = 2L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1] -5 -7 -9
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * -2.0, nrow = 2L, ncol = 3L, byrow = TRUE)))))
# CHECK-NEXT: [1]  -2  -4  -6  -8 -10 -12
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * -2.0, nrow = 2L, ncol = 3L, byrow = TRUE)))))
# CHECK-NEXT: [1]  68  88 108  88 116 144 108 144 180
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * -2.0, nrow = 2L, ncol = 3L, byrow = TRUE)))))
# CHECK-NEXT: [1]  56 128 128 308
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * 5.0, nrow = 2L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1] 30 75
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * 5.0, nrow = 2L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1] 25 35 45
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * 5.0, nrow = 2L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1] 10 25
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * 5.0, nrow = 2L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1] 12.5 17.5 22.5
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * 5.0, nrow = 2L, ncol = 3L, byrow = TRUE)))))
# CHECK-NEXT: [1]  5 10 15 20 25 30
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * 5.0, nrow = 2L, ncol = 3L, byrow = TRUE)))))
# CHECK-NEXT: [1]  425  550  675  550  725  900  675  900 1125
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * 5.0, nrow = 2L, ncol = 3L, byrow = TRUE)))))
# CHECK-NEXT: [1]  350  800  800 1925
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * 1.0, nrow = 3L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1] 5 7 9
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * 1.0, nrow = 3L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1]  6 15
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * 1.0, nrow = 3L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1] 2.5 3.5 4.5
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * 1.0, nrow = 3L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1] 2 5
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * 1.0, nrow = 3L, ncol = 2L, byrow = FALSE)))))
# CHECK-NEXT: [1] 1 4 2 5 3 6
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * 1.0, nrow = 3L, ncol = 2L, byrow = FALSE)))))
# CHECK-NEXT: [1] 14 32 32 77
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * 1.0, nrow = 3L, ncol = 2L, byrow = FALSE)))))
# CHECK-NEXT: [1] 17 22 27 22 29 36 27 36 45
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * -2.0, nrow = 3L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1] -10 -14 -18
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * -2.0, nrow = 3L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1] -12 -30
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * -2.0, nrow = 3L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1] -5 -7 -9
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * -2.0, nrow = 3L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1]  -4 -10
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * -2.0, nrow = 3L, ncol = 2L, byrow = FALSE)))))
# CHECK-NEXT: [1]  -2  -8  -4 -10  -6 -12
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * -2.0, nrow = 3L, ncol = 2L, byrow = FALSE)))))
# CHECK-NEXT: [1]  56 128 128 308
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * -2.0, nrow = 3L, ncol = 2L, byrow = FALSE)))))
# CHECK-NEXT: [1]  68  88 108  88 116 144 108 144 180
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * 5.0, nrow = 3L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1] 25 35 45
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * 5.0, nrow = 3L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1] 30 75
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * 5.0, nrow = 3L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1] 12.5 17.5 22.5
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * 5.0, nrow = 3L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1] 10 25
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * 5.0, nrow = 3L, ncol = 2L, byrow = FALSE)))))
# CHECK-NEXT: [1]  5 20 10 25 15 30
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * 5.0, nrow = 3L, ncol = 2L, byrow = FALSE)))))
# CHECK-NEXT: [1]  350  800  800 1925
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * 5.0, nrow = 3L, ncol = 2L, byrow = FALSE)))))
# CHECK-NEXT: [1]  425  550  675  550  725  900  675  900 1125
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * 1.0, nrow = 3L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1]  3  7 11
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * 1.0, nrow = 3L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1]  9 12
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * 1.0, nrow = 3L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1] 1.5 3.5 5.5
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * 1.0, nrow = 3L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1] 3 4
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * 1.0, nrow = 3L, ncol = 2L, byrow = TRUE)))))
# CHECK-NEXT: [1] 1 2 3 4 5 6
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * 1.0, nrow = 3L, ncol = 2L, byrow = TRUE)))))
# CHECK-NEXT: [1] 35 44 44 56
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * 1.0, nrow = 3L, ncol = 2L, byrow = TRUE)))))
# CHECK-NEXT: [1]  5 11 17 11 25 39 17 39 61
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * -2.0, nrow = 3L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1]  -6 -14 -22
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * -2.0, nrow = 3L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1] -18 -24
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * -2.0, nrow = 3L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1]  -3  -7 -11
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * -2.0, nrow = 3L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1] -6 -8
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * -2.0, nrow = 3L, ncol = 2L, byrow = TRUE)))))
# CHECK-NEXT: [1]  -2  -4  -6  -8 -10 -12
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * -2.0, nrow = 3L, ncol = 2L, byrow = TRUE)))))
# CHECK-NEXT: [1] 140 176 176 224
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * -2.0, nrow = 3L, ncol = 2L, byrow = TRUE)))))
# CHECK-NEXT: [1]  20  44  68  44 100 156  68 156 244
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * 5.0, nrow = 3L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1] 15 35 55
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * 5.0, nrow = 3L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1] 45 60
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * 5.0, nrow = 3L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1]  7.5 17.5 27.5
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * 5.0, nrow = 3L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1] 15 20
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * 5.0, nrow = 3L, ncol = 2L, byrow = TRUE)))))
# CHECK-NEXT: [1]  5 10 15 20 25 30
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * 5.0, nrow = 3L, ncol = 2L, byrow = TRUE)))))
# CHECK-NEXT: [1]  875 1100 1100 1400
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * 5.0, nrow = 3L, ncol = 2L, byrow = TRUE)))))
# CHECK-NEXT: [1]  125  275  425  275  625  975  425  975 1525
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * 1.0, nrow = 6L, ncol = 1L, byrow = FALSE))))
# CHECK-NEXT: [1] 1 2 3 4 5 6
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * 1.0, nrow = 6L, ncol = 1L, byrow = FALSE))))
# CHECK-NEXT: [1] 21
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * 1.0, nrow = 6L, ncol = 1L, byrow = FALSE))))
# CHECK-NEXT: [1] 1 2 3 4 5 6
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * 1.0, nrow = 6L, ncol = 1L, byrow = FALSE))))
# CHECK-NEXT: [1] 3.5
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * 1.0, nrow = 6L, ncol = 1L, byrow = FALSE)))))
# CHECK-NEXT: [1] 1 2 3 4 5 6
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * 1.0, nrow = 6L, ncol = 1L, byrow = FALSE)))))
# CHECK-NEXT: [1] 91
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * 1.0, nrow = 6L, ncol = 1L, byrow = FALSE)))))
# CHECK-NEXT:  [1]  1  2  3  4  5  6  2  4  6  8 10 12  3  6  9 12 15 18  4  8 12 16 20 24  5
# CHECK-NEXT: [26] 10 15 20 25 30  6 12 18 24 30 36
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * -2.0, nrow = 6L, ncol = 1L, byrow = FALSE))))
# CHECK-NEXT: [1]  -2  -4  -6  -8 -10 -12
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * -2.0, nrow = 6L, ncol = 1L, byrow = FALSE))))
# CHECK-NEXT: [1] -42
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * -2.0, nrow = 6L, ncol = 1L, byrow = FALSE))))
# CHECK-NEXT: [1]  -2  -4  -6  -8 -10 -12
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * -2.0, nrow = 6L, ncol = 1L, byrow = FALSE))))
# CHECK-NEXT: [1] -7
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * -2.0, nrow = 6L, ncol = 1L, byrow = FALSE)))))
# CHECK-NEXT: [1]  -2  -4  -6  -8 -10 -12
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * -2.0, nrow = 6L, ncol = 1L, byrow = FALSE)))))
# CHECK-NEXT: [1] 364
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * -2.0, nrow = 6L, ncol = 1L, byrow = FALSE)))))
# CHECK-NEXT:  [1]   4   8  12  16  20  24   8  16  24  32  40  48  12  24  36  48  60  72  16
# CHECK-NEXT: [20]  32  48  64  80  96  20  40  60  80 100 120  24  48  72  96 120 144
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * 5.0, nrow = 6L, ncol = 1L, byrow = FALSE))))
# CHECK-NEXT: [1]  5 10 15 20 25 30
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * 5.0, nrow = 6L, ncol = 1L, byrow = FALSE))))
# CHECK-NEXT: [1] 105
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * 5.0, nrow = 6L, ncol = 1L, byrow = FALSE))))
# CHECK-NEXT: [1]  5 10 15 20 25 30
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * 5.0, nrow = 6L, ncol = 1L, byrow = FALSE))))
# CHECK-NEXT: [1] 17.5
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * 5.0, nrow = 6L, ncol = 1L, byrow = FALSE)))))
# CHECK-NEXT: [1]  5 10 15 20 25 30
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * 5.0, nrow = 6L, ncol = 1L, byrow = FALSE)))))
# CHECK-NEXT: [1] 2275
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * 5.0, nrow = 6L, ncol = 1L, byrow = FALSE)))))
# CHECK-NEXT:  [1]  25  50  75 100 125 150  50 100 150 200 250 300  75 150 225 300 375 450 100
# CHECK-NEXT: [20] 200 300 400 500 600 125 250 375 500 625 750 150 300 450 600 750 900
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * 1.0, nrow = 6L, ncol = 1L, byrow = TRUE))))
# CHECK-NEXT: [1] 1 2 3 4 5 6
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * 1.0, nrow = 6L, ncol = 1L, byrow = TRUE))))
# CHECK-NEXT: [1] 21
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * 1.0, nrow = 6L, ncol = 1L, byrow = TRUE))))
# CHECK-NEXT: [1] 1 2 3 4 5 6
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * 1.0, nrow = 6L, ncol = 1L, byrow = TRUE))))
# CHECK-NEXT: [1] 3.5
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * 1.0, nrow = 6L, ncol = 1L, byrow = TRUE)))))
# CHECK-NEXT: [1] 1 2 3 4 5 6
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * 1.0, nrow = 6L, ncol = 1L, byrow = TRUE)))))
# CHECK-NEXT: [1] 91
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * 1.0, nrow = 6L, ncol = 1L, byrow = TRUE)))))
# CHECK-NEXT:  [1]  1  2  3  4  5  6  2  4  6  8 10 12  3  6  9 12 15 18  4  8 12 16 20 24  5
# CHECK-NEXT: [26] 10 15 20 25 30  6 12 18 24 30 36
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * -2.0, nrow = 6L, ncol = 1L, byrow = TRUE))))
# CHECK-NEXT: [1]  -2  -4  -6  -8 -10 -12
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * -2.0, nrow = 6L, ncol = 1L, byrow = TRUE))))
# CHECK-NEXT: [1] -42
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * -2.0, nrow = 6L, ncol = 1L, byrow = TRUE))))
# CHECK-NEXT: [1]  -2  -4  -6  -8 -10 -12
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * -2.0, nrow = 6L, ncol = 1L, byrow = TRUE))))
# CHECK-NEXT: [1] -7
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * -2.0, nrow = 6L, ncol = 1L, byrow = TRUE)))))
# CHECK-NEXT: [1]  -2  -4  -6  -8 -10 -12
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * -2.0, nrow = 6L, ncol = 1L, byrow = TRUE)))))
# CHECK-NEXT: [1] 364
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * -2.0, nrow = 6L, ncol = 1L, byrow = TRUE)))))
# CHECK-NEXT:  [1]   4   8  12  16  20  24   8  16  24  32  40  48  12  24  36  48  60  72  16
# CHECK-NEXT: [20]  32  48  64  80  96  20  40  60  80 100 120  24  48  72  96 120 144
print(suppressWarnings(rowSums(matrix(as.double(1L:6L) * 5.0, nrow = 6L, ncol = 1L, byrow = TRUE))))
# CHECK-NEXT: [1]  5 10 15 20 25 30
print(suppressWarnings(colSums(matrix(as.double(1L:6L) * 5.0, nrow = 6L, ncol = 1L, byrow = TRUE))))
# CHECK-NEXT: [1] 105
print(suppressWarnings(rowMeans(matrix(as.double(1L:6L) * 5.0, nrow = 6L, ncol = 1L, byrow = TRUE))))
# CHECK-NEXT: [1]  5 10 15 20 25 30
print(suppressWarnings(colMeans(matrix(as.double(1L:6L) * 5.0, nrow = 6L, ncol = 1L, byrow = TRUE))))
# CHECK-NEXT: [1] 17.5
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:6L) * 5.0, nrow = 6L, ncol = 1L, byrow = TRUE)))))
# CHECK-NEXT: [1]  5 10 15 20 25 30
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:6L) * 5.0, nrow = 6L, ncol = 1L, byrow = TRUE)))))
# CHECK-NEXT: [1] 2275
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:6L) * 5.0, nrow = 6L, ncol = 1L, byrow = TRUE)))))
# CHECK-NEXT:  [1]  25  50  75 100 125 150  50 100 150 200 250 300  75 150 225 300 375 450 100
# CHECK-NEXT: [20] 200 300 400 500 600 125 250 375 500 625 750 150 300 450 600 750 900
print(suppressWarnings(rowSums(matrix(as.double(1L:8L) * 1.0, nrow = 2L, ncol = 4L, byrow = FALSE))))
# CHECK-NEXT: [1] 16 20
print(suppressWarnings(colSums(matrix(as.double(1L:8L) * 1.0, nrow = 2L, ncol = 4L, byrow = FALSE))))
# CHECK-NEXT: [1]  3  7 11 15
print(suppressWarnings(rowMeans(matrix(as.double(1L:8L) * 1.0, nrow = 2L, ncol = 4L, byrow = FALSE))))
# CHECK-NEXT: [1] 4 5
print(suppressWarnings(colMeans(matrix(as.double(1L:8L) * 1.0, nrow = 2L, ncol = 4L, byrow = FALSE))))
# CHECK-NEXT: [1] 1.5 3.5 5.5 7.5
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:8L) * 1.0, nrow = 2L, ncol = 4L, byrow = FALSE)))))
# CHECK-NEXT: [1] 1 3 5 7 2 4 6 8
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:8L) * 1.0, nrow = 2L, ncol = 4L, byrow = FALSE)))))
# CHECK-NEXT:  [1]   5  11  17  23  11  25  39  53  17  39  61  83  23  53  83 113
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:8L) * 1.0, nrow = 2L, ncol = 4L, byrow = FALSE)))))
# CHECK-NEXT: [1]  84 100 100 120
print(suppressWarnings(rowSums(matrix(as.double(1L:8L) * -2.0, nrow = 2L, ncol = 4L, byrow = FALSE))))
# CHECK-NEXT: [1] -32 -40
print(suppressWarnings(colSums(matrix(as.double(1L:8L) * -2.0, nrow = 2L, ncol = 4L, byrow = FALSE))))
# CHECK-NEXT: [1]  -6 -14 -22 -30
print(suppressWarnings(rowMeans(matrix(as.double(1L:8L) * -2.0, nrow = 2L, ncol = 4L, byrow = FALSE))))
# CHECK-NEXT: [1]  -8 -10
print(suppressWarnings(colMeans(matrix(as.double(1L:8L) * -2.0, nrow = 2L, ncol = 4L, byrow = FALSE))))
# CHECK-NEXT: [1]  -3  -7 -11 -15
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:8L) * -2.0, nrow = 2L, ncol = 4L, byrow = FALSE)))))
# CHECK-NEXT: [1]  -2  -6 -10 -14  -4  -8 -12 -16
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:8L) * -2.0, nrow = 2L, ncol = 4L, byrow = FALSE)))))
# CHECK-NEXT:  [1]  20  44  68  92  44 100 156 212  68 156 244 332  92 212 332 452
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:8L) * -2.0, nrow = 2L, ncol = 4L, byrow = FALSE)))))
# CHECK-NEXT: [1] 336 400 400 480
print(suppressWarnings(rowSums(matrix(as.double(1L:8L) * 5.0, nrow = 2L, ncol = 4L, byrow = FALSE))))
# CHECK-NEXT: [1]  80 100
print(suppressWarnings(colSums(matrix(as.double(1L:8L) * 5.0, nrow = 2L, ncol = 4L, byrow = FALSE))))
# CHECK-NEXT: [1] 15 35 55 75
print(suppressWarnings(rowMeans(matrix(as.double(1L:8L) * 5.0, nrow = 2L, ncol = 4L, byrow = FALSE))))
# CHECK-NEXT: [1] 20 25
print(suppressWarnings(colMeans(matrix(as.double(1L:8L) * 5.0, nrow = 2L, ncol = 4L, byrow = FALSE))))
# CHECK-NEXT: [1]  7.5 17.5 27.5 37.5
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:8L) * 5.0, nrow = 2L, ncol = 4L, byrow = FALSE)))))
# CHECK-NEXT: [1]  5 15 25 35 10 20 30 40
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:8L) * 5.0, nrow = 2L, ncol = 4L, byrow = FALSE)))))
# CHECK-NEXT:  [1]  125  275  425  575  275  625  975 1325  425  975 1525 2075  575 1325 2075
# CHECK-NEXT: [16] 2825
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:8L) * 5.0, nrow = 2L, ncol = 4L, byrow = FALSE)))))
# CHECK-NEXT: [1] 2100 2500 2500 3000
print(suppressWarnings(rowSums(matrix(as.double(1L:8L) * 1.0, nrow = 2L, ncol = 4L, byrow = TRUE))))
# CHECK-NEXT: [1] 10 26
print(suppressWarnings(colSums(matrix(as.double(1L:8L) * 1.0, nrow = 2L, ncol = 4L, byrow = TRUE))))
# CHECK-NEXT: [1]  6  8 10 12
print(suppressWarnings(rowMeans(matrix(as.double(1L:8L) * 1.0, nrow = 2L, ncol = 4L, byrow = TRUE))))
# CHECK-NEXT: [1] 2.5 6.5
print(suppressWarnings(colMeans(matrix(as.double(1L:8L) * 1.0, nrow = 2L, ncol = 4L, byrow = TRUE))))
# CHECK-NEXT: [1] 3 4 5 6
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:8L) * 1.0, nrow = 2L, ncol = 4L, byrow = TRUE)))))
# CHECK-NEXT: [1] 1 2 3 4 5 6 7 8
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:8L) * 1.0, nrow = 2L, ncol = 4L, byrow = TRUE)))))
# CHECK-NEXT:  [1] 26 32 38 44 32 40 48 56 38 48 58 68 44 56 68 80
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:8L) * 1.0, nrow = 2L, ncol = 4L, byrow = TRUE)))))
# CHECK-NEXT: [1]  30  70  70 174
print(suppressWarnings(rowSums(matrix(as.double(1L:8L) * -2.0, nrow = 2L, ncol = 4L, byrow = TRUE))))
# CHECK-NEXT: [1] -20 -52
print(suppressWarnings(colSums(matrix(as.double(1L:8L) * -2.0, nrow = 2L, ncol = 4L, byrow = TRUE))))
# CHECK-NEXT: [1] -12 -16 -20 -24
print(suppressWarnings(rowMeans(matrix(as.double(1L:8L) * -2.0, nrow = 2L, ncol = 4L, byrow = TRUE))))
# CHECK-NEXT: [1]  -5 -13
print(suppressWarnings(colMeans(matrix(as.double(1L:8L) * -2.0, nrow = 2L, ncol = 4L, byrow = TRUE))))
# CHECK-NEXT: [1]  -6  -8 -10 -12
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:8L) * -2.0, nrow = 2L, ncol = 4L, byrow = TRUE)))))
# CHECK-NEXT: [1]  -2  -4  -6  -8 -10 -12 -14 -16
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:8L) * -2.0, nrow = 2L, ncol = 4L, byrow = TRUE)))))
# CHECK-NEXT:  [1] 104 128 152 176 128 160 192 224 152 192 232 272 176 224 272 320
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:8L) * -2.0, nrow = 2L, ncol = 4L, byrow = TRUE)))))
# CHECK-NEXT: [1] 120 280 280 696
print(suppressWarnings(rowSums(matrix(as.double(1L:8L) * 5.0, nrow = 2L, ncol = 4L, byrow = TRUE))))
# CHECK-NEXT: [1]  50 130
print(suppressWarnings(colSums(matrix(as.double(1L:8L) * 5.0, nrow = 2L, ncol = 4L, byrow = TRUE))))
# CHECK-NEXT: [1] 30 40 50 60
print(suppressWarnings(rowMeans(matrix(as.double(1L:8L) * 5.0, nrow = 2L, ncol = 4L, byrow = TRUE))))
# CHECK-NEXT: [1] 12.5 32.5
print(suppressWarnings(colMeans(matrix(as.double(1L:8L) * 5.0, nrow = 2L, ncol = 4L, byrow = TRUE))))
# CHECK-NEXT: [1] 15 20 25 30
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:8L) * 5.0, nrow = 2L, ncol = 4L, byrow = TRUE)))))
# CHECK-NEXT: [1]  5 10 15 20 25 30 35 40
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:8L) * 5.0, nrow = 2L, ncol = 4L, byrow = TRUE)))))
# CHECK-NEXT:  [1]  650  800  950 1100  800 1000 1200 1400  950 1200 1450 1700 1100 1400 1700
# CHECK-NEXT: [16] 2000
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:8L) * 5.0, nrow = 2L, ncol = 4L, byrow = TRUE)))))
# CHECK-NEXT: [1]  750 1750 1750 4350
print(suppressWarnings(rowSums(matrix(as.double(1L:8L) * 1.0, nrow = 4L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1]  6  8 10 12
print(suppressWarnings(colSums(matrix(as.double(1L:8L) * 1.0, nrow = 4L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1] 10 26
print(suppressWarnings(rowMeans(matrix(as.double(1L:8L) * 1.0, nrow = 4L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1] 3 4 5 6
print(suppressWarnings(colMeans(matrix(as.double(1L:8L) * 1.0, nrow = 4L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1] 2.5 6.5
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:8L) * 1.0, nrow = 4L, ncol = 2L, byrow = FALSE)))))
# CHECK-NEXT: [1] 1 5 2 6 3 7 4 8
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:8L) * 1.0, nrow = 4L, ncol = 2L, byrow = FALSE)))))
# CHECK-NEXT: [1]  30  70  70 174
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:8L) * 1.0, nrow = 4L, ncol = 2L, byrow = FALSE)))))
# CHECK-NEXT:  [1] 26 32 38 44 32 40 48 56 38 48 58 68 44 56 68 80
print(suppressWarnings(rowSums(matrix(as.double(1L:8L) * -2.0, nrow = 4L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1] -12 -16 -20 -24
print(suppressWarnings(colSums(matrix(as.double(1L:8L) * -2.0, nrow = 4L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1] -20 -52
print(suppressWarnings(rowMeans(matrix(as.double(1L:8L) * -2.0, nrow = 4L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1]  -6  -8 -10 -12
print(suppressWarnings(colMeans(matrix(as.double(1L:8L) * -2.0, nrow = 4L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1]  -5 -13
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:8L) * -2.0, nrow = 4L, ncol = 2L, byrow = FALSE)))))
# CHECK-NEXT: [1]  -2 -10  -4 -12  -6 -14  -8 -16
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:8L) * -2.0, nrow = 4L, ncol = 2L, byrow = FALSE)))))
# CHECK-NEXT: [1] 120 280 280 696
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:8L) * -2.0, nrow = 4L, ncol = 2L, byrow = FALSE)))))
# CHECK-NEXT:  [1] 104 128 152 176 128 160 192 224 152 192 232 272 176 224 272 320
print(suppressWarnings(rowSums(matrix(as.double(1L:8L) * 5.0, nrow = 4L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1] 30 40 50 60
print(suppressWarnings(colSums(matrix(as.double(1L:8L) * 5.0, nrow = 4L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1]  50 130
print(suppressWarnings(rowMeans(matrix(as.double(1L:8L) * 5.0, nrow = 4L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1] 15 20 25 30
print(suppressWarnings(colMeans(matrix(as.double(1L:8L) * 5.0, nrow = 4L, ncol = 2L, byrow = FALSE))))
# CHECK-NEXT: [1] 12.5 32.5
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:8L) * 5.0, nrow = 4L, ncol = 2L, byrow = FALSE)))))
# CHECK-NEXT: [1]  5 25 10 30 15 35 20 40
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:8L) * 5.0, nrow = 4L, ncol = 2L, byrow = FALSE)))))
# CHECK-NEXT: [1]  750 1750 1750 4350
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:8L) * 5.0, nrow = 4L, ncol = 2L, byrow = FALSE)))))
# CHECK-NEXT:  [1]  650  800  950 1100  800 1000 1200 1400  950 1200 1450 1700 1100 1400 1700
# CHECK-NEXT: [16] 2000
print(suppressWarnings(rowSums(matrix(as.double(1L:8L) * 1.0, nrow = 4L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1]  3  7 11 15
print(suppressWarnings(colSums(matrix(as.double(1L:8L) * 1.0, nrow = 4L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1] 16 20
print(suppressWarnings(rowMeans(matrix(as.double(1L:8L) * 1.0, nrow = 4L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1] 1.5 3.5 5.5 7.5
print(suppressWarnings(colMeans(matrix(as.double(1L:8L) * 1.0, nrow = 4L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1] 4 5
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:8L) * 1.0, nrow = 4L, ncol = 2L, byrow = TRUE)))))
# CHECK-NEXT: [1] 1 2 3 4 5 6 7 8
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:8L) * 1.0, nrow = 4L, ncol = 2L, byrow = TRUE)))))
# CHECK-NEXT: [1]  84 100 100 120
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:8L) * 1.0, nrow = 4L, ncol = 2L, byrow = TRUE)))))
# CHECK-NEXT:  [1]   5  11  17  23  11  25  39  53  17  39  61  83  23  53  83 113
print(suppressWarnings(rowSums(matrix(as.double(1L:8L) * -2.0, nrow = 4L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1]  -6 -14 -22 -30
print(suppressWarnings(colSums(matrix(as.double(1L:8L) * -2.0, nrow = 4L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1] -32 -40
print(suppressWarnings(rowMeans(matrix(as.double(1L:8L) * -2.0, nrow = 4L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1]  -3  -7 -11 -15
print(suppressWarnings(colMeans(matrix(as.double(1L:8L) * -2.0, nrow = 4L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1]  -8 -10
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:8L) * -2.0, nrow = 4L, ncol = 2L, byrow = TRUE)))))
# CHECK-NEXT: [1]  -2  -4  -6  -8 -10 -12 -14 -16
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:8L) * -2.0, nrow = 4L, ncol = 2L, byrow = TRUE)))))
# CHECK-NEXT: [1] 336 400 400 480
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:8L) * -2.0, nrow = 4L, ncol = 2L, byrow = TRUE)))))
# CHECK-NEXT:  [1]  20  44  68  92  44 100 156 212  68 156 244 332  92 212 332 452
print(suppressWarnings(rowSums(matrix(as.double(1L:8L) * 5.0, nrow = 4L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1] 15 35 55 75
print(suppressWarnings(colSums(matrix(as.double(1L:8L) * 5.0, nrow = 4L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1]  80 100
print(suppressWarnings(rowMeans(matrix(as.double(1L:8L) * 5.0, nrow = 4L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1]  7.5 17.5 27.5 37.5
print(suppressWarnings(colMeans(matrix(as.double(1L:8L) * 5.0, nrow = 4L, ncol = 2L, byrow = TRUE))))
# CHECK-NEXT: [1] 20 25
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:8L) * 5.0, nrow = 4L, ncol = 2L, byrow = TRUE)))))
# CHECK-NEXT: [1]  5 10 15 20 25 30 35 40
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:8L) * 5.0, nrow = 4L, ncol = 2L, byrow = TRUE)))))
# CHECK-NEXT: [1] 2100 2500 2500 3000
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:8L) * 5.0, nrow = 4L, ncol = 2L, byrow = TRUE)))))
# CHECK-NEXT:  [1]  125  275  425  575  275  625  975 1325  425  975 1525 2075  575 1325 2075
# CHECK-NEXT: [16] 2825
print(suppressWarnings(rowSums(matrix(as.double(1L:9L) * 1.0, nrow = 3L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1] 12 15 18
print(suppressWarnings(colSums(matrix(as.double(1L:9L) * 1.0, nrow = 3L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1]  6 15 24
print(suppressWarnings(rowMeans(matrix(as.double(1L:9L) * 1.0, nrow = 3L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1] 4 5 6
print(suppressWarnings(colMeans(matrix(as.double(1L:9L) * 1.0, nrow = 3L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1] 2 5 8
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:9L) * 1.0, nrow = 3L, ncol = 3L, byrow = FALSE)))))
# CHECK-NEXT: [1] 1 4 7 2 5 8 3 6 9
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:9L) * 1.0, nrow = 3L, ncol = 3L, byrow = FALSE)))))
# CHECK-NEXT: [1]  14  32  50  32  77 122  50 122 194
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:9L) * 1.0, nrow = 3L, ncol = 3L, byrow = FALSE)))))
# CHECK-NEXT: [1]  66  78  90  78  93 108  90 108 126
print(suppressWarnings(rowSums(matrix(as.double(1L:9L) * -2.0, nrow = 3L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1] -24 -30 -36
print(suppressWarnings(colSums(matrix(as.double(1L:9L) * -2.0, nrow = 3L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1] -12 -30 -48
print(suppressWarnings(rowMeans(matrix(as.double(1L:9L) * -2.0, nrow = 3L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1]  -8 -10 -12
print(suppressWarnings(colMeans(matrix(as.double(1L:9L) * -2.0, nrow = 3L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1]  -4 -10 -16
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:9L) * -2.0, nrow = 3L, ncol = 3L, byrow = FALSE)))))
# CHECK-NEXT: [1]  -2  -8 -14  -4 -10 -16  -6 -12 -18
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:9L) * -2.0, nrow = 3L, ncol = 3L, byrow = FALSE)))))
# CHECK-NEXT: [1]  56 128 200 128 308 488 200 488 776
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:9L) * -2.0, nrow = 3L, ncol = 3L, byrow = FALSE)))))
# CHECK-NEXT: [1] 264 312 360 312 372 432 360 432 504
print(suppressWarnings(rowSums(matrix(as.double(1L:9L) * 5.0, nrow = 3L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1] 60 75 90
print(suppressWarnings(colSums(matrix(as.double(1L:9L) * 5.0, nrow = 3L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1]  30  75 120
print(suppressWarnings(rowMeans(matrix(as.double(1L:9L) * 5.0, nrow = 3L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1] 20 25 30
print(suppressWarnings(colMeans(matrix(as.double(1L:9L) * 5.0, nrow = 3L, ncol = 3L, byrow = FALSE))))
# CHECK-NEXT: [1] 10 25 40
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:9L) * 5.0, nrow = 3L, ncol = 3L, byrow = FALSE)))))
# CHECK-NEXT: [1]  5 20 35 10 25 40 15 30 45
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:9L) * 5.0, nrow = 3L, ncol = 3L, byrow = FALSE)))))
# CHECK-NEXT: [1]  350  800 1250  800 1925 3050 1250 3050 4850
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:9L) * 5.0, nrow = 3L, ncol = 3L, byrow = FALSE)))))
# CHECK-NEXT: [1] 1650 1950 2250 1950 2325 2700 2250 2700 3150
print(suppressWarnings(rowSums(matrix(as.double(1L:9L) * 1.0, nrow = 3L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1]  6 15 24
print(suppressWarnings(colSums(matrix(as.double(1L:9L) * 1.0, nrow = 3L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1] 12 15 18
print(suppressWarnings(rowMeans(matrix(as.double(1L:9L) * 1.0, nrow = 3L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1] 2 5 8
print(suppressWarnings(colMeans(matrix(as.double(1L:9L) * 1.0, nrow = 3L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1] 4 5 6
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:9L) * 1.0, nrow = 3L, ncol = 3L, byrow = TRUE)))))
# CHECK-NEXT: [1] 1 2 3 4 5 6 7 8 9
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:9L) * 1.0, nrow = 3L, ncol = 3L, byrow = TRUE)))))
# CHECK-NEXT: [1]  66  78  90  78  93 108  90 108 126
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:9L) * 1.0, nrow = 3L, ncol = 3L, byrow = TRUE)))))
# CHECK-NEXT: [1]  14  32  50  32  77 122  50 122 194
print(suppressWarnings(rowSums(matrix(as.double(1L:9L) * -2.0, nrow = 3L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1] -12 -30 -48
print(suppressWarnings(colSums(matrix(as.double(1L:9L) * -2.0, nrow = 3L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1] -24 -30 -36
print(suppressWarnings(rowMeans(matrix(as.double(1L:9L) * -2.0, nrow = 3L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1]  -4 -10 -16
print(suppressWarnings(colMeans(matrix(as.double(1L:9L) * -2.0, nrow = 3L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1]  -8 -10 -12
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:9L) * -2.0, nrow = 3L, ncol = 3L, byrow = TRUE)))))
# CHECK-NEXT: [1]  -2  -4  -6  -8 -10 -12 -14 -16 -18
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:9L) * -2.0, nrow = 3L, ncol = 3L, byrow = TRUE)))))
# CHECK-NEXT: [1] 264 312 360 312 372 432 360 432 504
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:9L) * -2.0, nrow = 3L, ncol = 3L, byrow = TRUE)))))
# CHECK-NEXT: [1]  56 128 200 128 308 488 200 488 776
print(suppressWarnings(rowSums(matrix(as.double(1L:9L) * 5.0, nrow = 3L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1]  30  75 120
print(suppressWarnings(colSums(matrix(as.double(1L:9L) * 5.0, nrow = 3L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1] 60 75 90
print(suppressWarnings(rowMeans(matrix(as.double(1L:9L) * 5.0, nrow = 3L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1] 10 25 40
print(suppressWarnings(colMeans(matrix(as.double(1L:9L) * 5.0, nrow = 3L, ncol = 3L, byrow = TRUE))))
# CHECK-NEXT: [1] 20 25 30
print(suppressWarnings(as.numeric(t(matrix(as.double(1L:9L) * 5.0, nrow = 3L, ncol = 3L, byrow = TRUE)))))
# CHECK-NEXT: [1]  5 10 15 20 25 30 35 40 45
print(suppressWarnings(as.numeric(crossprod(matrix(as.double(1L:9L) * 5.0, nrow = 3L, ncol = 3L, byrow = TRUE)))))
# CHECK-NEXT: [1] 1650 1950 2250 1950 2325 2700 2250 2700 3150
print(suppressWarnings(as.numeric(tcrossprod(matrix(as.double(1L:9L) * 5.0, nrow = 3L, ncol = 3L, byrow = TRUE)))))
# CHECK-NEXT: [1]  350  800 1250  800 1925 3050 1250 3050 4850
print(suppressWarnings(round(det(matrix(c(5.0, 0.0, 0.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 20
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 0.0, 0.0, 4.0), 2L, 2L) %*% solve(matrix(c(5.0, 0.0, 0.0, 4.0), 2L, 2L), c(-3.0, -2.0))) - c(-3.0, -2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 0.0, 0.0, 4.0), 2L, 2L))) %*% chol(matrix(c(5.0, 0.0, 0.0, 4.0), 2L, 2L)) - matrix(c(5.0, 0.0, 0.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 0.0, 0.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 0.0, 0.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(9.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 0.0, 0.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 0.0, 0.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 1.0, 1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 1.0, 1.0, 4.0), 2L, 2L) %*% solve(matrix(c(6.0, 1.0, 1.0, 4.0), 2L, 2L), c(-2.0, 1.0))) - c(-2.0, 1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 1.0, 1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(6.0, 1.0, 1.0, 4.0), 2L, 2L)) - matrix(c(6.0, 1.0, 1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 1.0, 1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 1.0, 1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(10.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 1.0, 1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 1.0, 1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, -1.0, -1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 34
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, -1.0, -1.0, 5.0), 2L, 2L) %*% solve(matrix(c(7.0, -1.0, -1.0, 5.0), 2L, 2L), c(-1.0, 4.0))) - c(-1.0, 4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, -1.0, -1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(7.0, -1.0, -1.0, 5.0), 2L, 2L)) - matrix(c(7.0, -1.0, -1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, -1.0, -1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, -1.0, -1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, -1.0, -1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, -1.0, -1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 0.0, 0.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 0.0, 0.0, 5.0), 2L, 2L) %*% solve(matrix(c(8.0, 0.0, 0.0, 5.0), 2L, 2L), c(0.0, -4.0))) - c(0.0, -4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 0.0, 0.0, 5.0), 2L, 2L))) %*% chol(matrix(c(8.0, 0.0, 0.0, 5.0), 2L, 2L)) - matrix(c(8.0, 0.0, 0.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 0.0, 0.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 0.0, 0.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 0.0, 0.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 0.0, 0.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 1.0, 1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 1.0, 1.0, 5.0), 2L, 2L) %*% solve(matrix(c(9.0, 1.0, 1.0, 5.0), 2L, 2L), c(1.0, -1.0))) - c(1.0, -1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 1.0, 1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(9.0, 1.0, 1.0, 5.0), 2L, 2L)) - matrix(c(9.0, 1.0, 1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 1.0, 1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 1.0, 1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 1.0, 1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 1.0, 1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, -1.0, -1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 59
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, -1.0, -1.0, 6.0), 2L, 2L) %*% solve(matrix(c(10.0, -1.0, -1.0, 6.0), 2L, 2L), c(2.0, 2.0))) - c(2.0, 2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, -1.0, -1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(10.0, -1.0, -1.0, 6.0), 2L, 2L)) - matrix(c(10.0, -1.0, -1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, -1.0, -1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, -1.0, -1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, -1.0, -1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, -1.0, -1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 0.0, 0.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 0.0, 0.0, 6.0), 2L, 2L) %*% solve(matrix(c(4.0, 0.0, 0.0, 6.0), 2L, 2L), c(3.0, 5.0))) - c(3.0, 5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 0.0, 0.0, 6.0), 2L, 2L))) %*% chol(matrix(c(4.0, 0.0, 0.0, 6.0), 2L, 2L)) - matrix(c(4.0, 0.0, 0.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 0.0, 0.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 0.0, 0.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(10.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 0.0, 0.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 0.0, 0.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 1.0, 1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 29
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 1.0, 1.0, 6.0), 2L, 2L) %*% solve(matrix(c(5.0, 1.0, 1.0, 6.0), 2L, 2L), c(4.0, -3.0))) - c(4.0, -3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 1.0, 1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(5.0, 1.0, 1.0, 6.0), 2L, 2L)) - matrix(c(5.0, 1.0, 1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 1.0, 1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 1.0, 1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 1.0, 1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 1.0, 1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, -1.0, -1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 41
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, -1.0, -1.0, 7.0), 2L, 2L) %*% solve(matrix(c(6.0, -1.0, -1.0, 7.0), 2L, 2L), c(-4.0, 0.0))) - c(-4.0, 0.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, -1.0, -1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(6.0, -1.0, -1.0, 7.0), 2L, 2L)) - matrix(c(6.0, -1.0, -1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, -1.0, -1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, -1.0, -1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, -1.0, -1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, -1.0, -1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, 0.0, 0.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, 0.0, 0.0, 7.0), 2L, 2L) %*% solve(matrix(c(7.0, 0.0, 0.0, 7.0), 2L, 2L), c(-3.0, 3.0))) - c(-3.0, 3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, 0.0, 0.0, 7.0), 2L, 2L))) %*% chol(matrix(c(7.0, 0.0, 0.0, 7.0), 2L, 2L)) - matrix(c(7.0, 0.0, 0.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, 0.0, 0.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, 0.0, 0.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, 0.0, 0.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, 0.0, 0.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 1.0, 1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 55
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 1.0, 1.0, 7.0), 2L, 2L) %*% solve(matrix(c(8.0, 1.0, 1.0, 7.0), 2L, 2L), c(-2.0, -5.0))) - c(-2.0, -5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 1.0, 1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(8.0, 1.0, 1.0, 7.0), 2L, 2L)) - matrix(c(8.0, 1.0, 1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 1.0, 1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 1.0, 1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 1.0, 1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 1.0, 1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, -1.0, -1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 71
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, -1.0, -1.0, 8.0), 2L, 2L) %*% solve(matrix(c(9.0, -1.0, -1.0, 8.0), 2L, 2L), c(-1.0, -2.0))) - c(-1.0, -2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, -1.0, -1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(9.0, -1.0, -1.0, 8.0), 2L, 2L)) - matrix(c(9.0, -1.0, -1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, -1.0, -1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, -1.0, -1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(17.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, -1.0, -1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, -1.0, -1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, 0.0, 0.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 80
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, 0.0, 0.0, 8.0), 2L, 2L) %*% solve(matrix(c(10.0, 0.0, 0.0, 8.0), 2L, 2L), c(0.0, 1.0))) - c(0.0, 1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, 0.0, 0.0, 8.0), 2L, 2L))) %*% chol(matrix(c(10.0, 0.0, 0.0, 8.0), 2L, 2L)) - matrix(c(10.0, 0.0, 0.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, 0.0, 0.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, 0.0, 0.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(18.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, 0.0, 0.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, 0.0, 0.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 1.0, 1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 31
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 1.0, 1.0, 8.0), 2L, 2L) %*% solve(matrix(c(4.0, 1.0, 1.0, 8.0), 2L, 2L), c(1.0, 4.0))) - c(1.0, 4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 1.0, 1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(4.0, 1.0, 1.0, 8.0), 2L, 2L)) - matrix(c(4.0, 1.0, 1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 1.0, 1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 1.0, 1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 1.0, 1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 1.0, 1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, -1.0, -1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, -1.0, -1.0, 9.0), 2L, 2L) %*% solve(matrix(c(5.0, -1.0, -1.0, 9.0), 2L, 2L), c(2.0, -4.0))) - c(2.0, -4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, -1.0, -1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(5.0, -1.0, -1.0, 9.0), 2L, 2L)) - matrix(c(5.0, -1.0, -1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, -1.0, -1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, -1.0, -1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, -1.0, -1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, -1.0, -1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 0.0, 0.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 54
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 0.0, 0.0, 9.0), 2L, 2L) %*% solve(matrix(c(6.0, 0.0, 0.0, 9.0), 2L, 2L), c(3.0, -1.0))) - c(3.0, -1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 0.0, 0.0, 9.0), 2L, 2L))) %*% chol(matrix(c(6.0, 0.0, 0.0, 9.0), 2L, 2L)) - matrix(c(6.0, 0.0, 0.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 0.0, 0.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 0.0, 0.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 0.0, 0.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 0.0, 0.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, 1.0, 1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 62
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, 1.0, 1.0, 9.0), 2L, 2L) %*% solve(matrix(c(7.0, 1.0, 1.0, 9.0), 2L, 2L), c(4.0, 2.0))) - c(4.0, 2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, 1.0, 1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(7.0, 1.0, 1.0, 9.0), 2L, 2L)) - matrix(c(7.0, 1.0, 1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, 1.0, 1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, 1.0, 1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, 1.0, 1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, 1.0, 1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, -1.0, -1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 31
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, -1.0, -1.0, 4.0), 2L, 2L) %*% solve(matrix(c(8.0, -1.0, -1.0, 4.0), 2L, 2L), c(-4.0, 5.0))) - c(-4.0, 5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, -1.0, -1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(8.0, -1.0, -1.0, 4.0), 2L, 2L)) - matrix(c(8.0, -1.0, -1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, -1.0, -1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, -1.0, -1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, -1.0, -1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, -1.0, -1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 0.0, 0.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 0.0, 0.0, 4.0), 2L, 2L) %*% solve(matrix(c(9.0, 0.0, 0.0, 4.0), 2L, 2L), c(-3.0, -3.0))) - c(-3.0, -3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 0.0, 0.0, 4.0), 2L, 2L))) %*% chol(matrix(c(9.0, 0.0, 0.0, 4.0), 2L, 2L)) - matrix(c(9.0, 0.0, 0.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 0.0, 0.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 0.0, 0.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 0.0, 0.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 0.0, 0.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, 1.0, 1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, 1.0, 1.0, 4.0), 2L, 2L) %*% solve(matrix(c(10.0, 1.0, 1.0, 4.0), 2L, 2L), c(-2.0, 0.0))) - c(-2.0, 0.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, 1.0, 1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(10.0, 1.0, 1.0, 4.0), 2L, 2L)) - matrix(c(10.0, 1.0, 1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, 1.0, 1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, 1.0, 1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, 1.0, 1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, 1.0, 1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, -1.0, -1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, -1.0, -1.0, 5.0), 2L, 2L) %*% solve(matrix(c(4.0, -1.0, -1.0, 5.0), 2L, 2L), c(-1.0, 3.0))) - c(-1.0, 3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, -1.0, -1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(4.0, -1.0, -1.0, 5.0), 2L, 2L)) - matrix(c(4.0, -1.0, -1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, -1.0, -1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, -1.0, -1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(9.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, -1.0, -1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, -1.0, -1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 0.0, 0.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 25
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 0.0, 0.0, 5.0), 2L, 2L) %*% solve(matrix(c(5.0, 0.0, 0.0, 5.0), 2L, 2L), c(0.0, -5.0))) - c(0.0, -5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 0.0, 0.0, 5.0), 2L, 2L))) %*% chol(matrix(c(5.0, 0.0, 0.0, 5.0), 2L, 2L)) - matrix(c(5.0, 0.0, 0.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 0.0, 0.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 0.0, 0.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(10.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 0.0, 0.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 0.0, 0.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 1.0, 1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 29
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 1.0, 1.0, 5.0), 2L, 2L) %*% solve(matrix(c(6.0, 1.0, 1.0, 5.0), 2L, 2L), c(1.0, -2.0))) - c(1.0, -2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 1.0, 1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(6.0, 1.0, 1.0, 5.0), 2L, 2L)) - matrix(c(6.0, 1.0, 1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 1.0, 1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 1.0, 1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 1.0, 1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 1.0, 1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, -1.0, -1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 41
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, -1.0, -1.0, 6.0), 2L, 2L) %*% solve(matrix(c(7.0, -1.0, -1.0, 6.0), 2L, 2L), c(2.0, 1.0))) - c(2.0, 1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, -1.0, -1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(7.0, -1.0, -1.0, 6.0), 2L, 2L)) - matrix(c(7.0, -1.0, -1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, -1.0, -1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, -1.0, -1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, -1.0, -1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, -1.0, -1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 0.0, 0.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 0.0, 0.0, 6.0), 2L, 2L) %*% solve(matrix(c(8.0, 0.0, 0.0, 6.0), 2L, 2L), c(3.0, 4.0))) - c(3.0, 4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 0.0, 0.0, 6.0), 2L, 2L))) %*% chol(matrix(c(8.0, 0.0, 0.0, 6.0), 2L, 2L)) - matrix(c(8.0, 0.0, 0.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 0.0, 0.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 0.0, 0.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 0.0, 0.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 0.0, 0.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 1.0, 1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 53
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 1.0, 1.0, 6.0), 2L, 2L) %*% solve(matrix(c(9.0, 1.0, 1.0, 6.0), 2L, 2L), c(4.0, -4.0))) - c(4.0, -4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 1.0, 1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(9.0, 1.0, 1.0, 6.0), 2L, 2L)) - matrix(c(9.0, 1.0, 1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 1.0, 1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 1.0, 1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 1.0, 1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 1.0, 1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, -1.0, -1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 69
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, -1.0, -1.0, 7.0), 2L, 2L) %*% solve(matrix(c(10.0, -1.0, -1.0, 7.0), 2L, 2L), c(-4.0, -1.0))) - c(-4.0, -1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, -1.0, -1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(10.0, -1.0, -1.0, 7.0), 2L, 2L)) - matrix(c(10.0, -1.0, -1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, -1.0, -1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, -1.0, -1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(17.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, -1.0, -1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, -1.0, -1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 0.0, 0.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 28
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 0.0, 0.0, 7.0), 2L, 2L) %*% solve(matrix(c(4.0, 0.0, 0.0, 7.0), 2L, 2L), c(-3.0, 2.0))) - c(-3.0, 2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 0.0, 0.0, 7.0), 2L, 2L))) %*% chol(matrix(c(4.0, 0.0, 0.0, 7.0), 2L, 2L)) - matrix(c(4.0, 0.0, 0.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 0.0, 0.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 0.0, 0.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 0.0, 0.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 0.0, 0.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 1.0, 1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 34
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 1.0, 1.0, 7.0), 2L, 2L) %*% solve(matrix(c(5.0, 1.0, 1.0, 7.0), 2L, 2L), c(-2.0, 5.0))) - c(-2.0, 5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 1.0, 1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(5.0, 1.0, 1.0, 7.0), 2L, 2L)) - matrix(c(5.0, 1.0, 1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 1.0, 1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 1.0, 1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 1.0, 1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 1.0, 1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, -1.0, -1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 47
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, -1.0, -1.0, 8.0), 2L, 2L) %*% solve(matrix(c(6.0, -1.0, -1.0, 8.0), 2L, 2L), c(-1.0, -3.0))) - c(-1.0, -3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, -1.0, -1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(6.0, -1.0, -1.0, 8.0), 2L, 2L)) - matrix(c(6.0, -1.0, -1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, -1.0, -1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, -1.0, -1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, -1.0, -1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, -1.0, -1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, 0.0, 0.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 56
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, 0.0, 0.0, 8.0), 2L, 2L) %*% solve(matrix(c(7.0, 0.0, 0.0, 8.0), 2L, 2L), c(0.0, 0.0))) - c(0.0, 0.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, 0.0, 0.0, 8.0), 2L, 2L))) %*% chol(matrix(c(7.0, 0.0, 0.0, 8.0), 2L, 2L)) - matrix(c(7.0, 0.0, 0.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, 0.0, 0.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, 0.0, 0.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, 0.0, 0.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, 0.0, 0.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 1.0, 1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 63
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 1.0, 1.0, 8.0), 2L, 2L) %*% solve(matrix(c(8.0, 1.0, 1.0, 8.0), 2L, 2L), c(1.0, 3.0))) - c(1.0, 3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 1.0, 1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(8.0, 1.0, 1.0, 8.0), 2L, 2L)) - matrix(c(8.0, 1.0, 1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 1.0, 1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 1.0, 1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 1.0, 1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 1.0, 1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, -1.0, -1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 80
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, -1.0, -1.0, 9.0), 2L, 2L) %*% solve(matrix(c(9.0, -1.0, -1.0, 9.0), 2L, 2L), c(2.0, -5.0))) - c(2.0, -5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, -1.0, -1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(9.0, -1.0, -1.0, 9.0), 2L, 2L)) - matrix(c(9.0, -1.0, -1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, -1.0, -1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, -1.0, -1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(18.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, -1.0, -1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, -1.0, -1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, 0.0, 0.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 90
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, 0.0, 0.0, 9.0), 2L, 2L) %*% solve(matrix(c(10.0, 0.0, 0.0, 9.0), 2L, 2L), c(3.0, -2.0))) - c(3.0, -2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, 0.0, 0.0, 9.0), 2L, 2L))) %*% chol(matrix(c(10.0, 0.0, 0.0, 9.0), 2L, 2L)) - matrix(c(10.0, 0.0, 0.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, 0.0, 0.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, 0.0, 0.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(19.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, 0.0, 0.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, 0.0, 0.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 1.0, 1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 1.0, 1.0, 9.0), 2L, 2L) %*% solve(matrix(c(4.0, 1.0, 1.0, 9.0), 2L, 2L), c(4.0, 1.0))) - c(4.0, 1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 1.0, 1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(4.0, 1.0, 1.0, 9.0), 2L, 2L)) - matrix(c(4.0, 1.0, 1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 1.0, 1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 1.0, 1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 1.0, 1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 1.0, 1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, -1.0, -1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, -1.0, -1.0, 4.0), 2L, 2L) %*% solve(matrix(c(5.0, -1.0, -1.0, 4.0), 2L, 2L), c(-4.0, 4.0))) - c(-4.0, 4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, -1.0, -1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(5.0, -1.0, -1.0, 4.0), 2L, 2L)) - matrix(c(5.0, -1.0, -1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, -1.0, -1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, -1.0, -1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(9.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, -1.0, -1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, -1.0, -1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 0.0, 0.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 0.0, 0.0, 4.0), 2L, 2L) %*% solve(matrix(c(6.0, 0.0, 0.0, 4.0), 2L, 2L), c(-3.0, -4.0))) - c(-3.0, -4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 0.0, 0.0, 4.0), 2L, 2L))) %*% chol(matrix(c(6.0, 0.0, 0.0, 4.0), 2L, 2L)) - matrix(c(6.0, 0.0, 0.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 0.0, 0.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 0.0, 0.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(10.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 0.0, 0.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 0.0, 0.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, 1.0, 1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, 1.0, 1.0, 4.0), 2L, 2L) %*% solve(matrix(c(7.0, 1.0, 1.0, 4.0), 2L, 2L), c(-2.0, -1.0))) - c(-2.0, -1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, 1.0, 1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(7.0, 1.0, 1.0, 4.0), 2L, 2L)) - matrix(c(7.0, 1.0, 1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, 1.0, 1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, 1.0, 1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, 1.0, 1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, 1.0, 1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, -1.0, -1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, -1.0, -1.0, 5.0), 2L, 2L) %*% solve(matrix(c(8.0, -1.0, -1.0, 5.0), 2L, 2L), c(-1.0, 2.0))) - c(-1.0, 2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, -1.0, -1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(8.0, -1.0, -1.0, 5.0), 2L, 2L)) - matrix(c(8.0, -1.0, -1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, -1.0, -1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, -1.0, -1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, -1.0, -1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, -1.0, -1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 0.0, 0.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 45
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 0.0, 0.0, 5.0), 2L, 2L) %*% solve(matrix(c(9.0, 0.0, 0.0, 5.0), 2L, 2L), c(0.0, 5.0))) - c(0.0, 5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 0.0, 0.0, 5.0), 2L, 2L))) %*% chol(matrix(c(9.0, 0.0, 0.0, 5.0), 2L, 2L)) - matrix(c(9.0, 0.0, 0.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 0.0, 0.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 0.0, 0.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 0.0, 0.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 0.0, 0.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, 1.0, 1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, 1.0, 1.0, 5.0), 2L, 2L) %*% solve(matrix(c(10.0, 1.0, 1.0, 5.0), 2L, 2L), c(1.0, -3.0))) - c(1.0, -3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, 1.0, 1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(10.0, 1.0, 1.0, 5.0), 2L, 2L)) - matrix(c(10.0, 1.0, 1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, 1.0, 1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, 1.0, 1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, 1.0, 1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, 1.0, 1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, -1.0, -1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, -1.0, -1.0, 6.0), 2L, 2L) %*% solve(matrix(c(4.0, -1.0, -1.0, 6.0), 2L, 2L), c(2.0, 0.0))) - c(2.0, 0.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, -1.0, -1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(4.0, -1.0, -1.0, 6.0), 2L, 2L)) - matrix(c(4.0, -1.0, -1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, -1.0, -1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, -1.0, -1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(10.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, -1.0, -1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, -1.0, -1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 0.0, 0.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 0.0, 0.0, 6.0), 2L, 2L) %*% solve(matrix(c(5.0, 0.0, 0.0, 6.0), 2L, 2L), c(3.0, 3.0))) - c(3.0, 3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 0.0, 0.0, 6.0), 2L, 2L))) %*% chol(matrix(c(5.0, 0.0, 0.0, 6.0), 2L, 2L)) - matrix(c(5.0, 0.0, 0.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 0.0, 0.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 0.0, 0.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 0.0, 0.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 0.0, 0.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 1.0, 1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 1.0, 1.0, 6.0), 2L, 2L) %*% solve(matrix(c(6.0, 1.0, 1.0, 6.0), 2L, 2L), c(4.0, -5.0))) - c(4.0, -5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 1.0, 1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(6.0, 1.0, 1.0, 6.0), 2L, 2L)) - matrix(c(6.0, 1.0, 1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 1.0, 1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 1.0, 1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 1.0, 1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 1.0, 1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, -1.0, -1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, -1.0, -1.0, 7.0), 2L, 2L) %*% solve(matrix(c(7.0, -1.0, -1.0, 7.0), 2L, 2L), c(-4.0, -2.0))) - c(-4.0, -2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, -1.0, -1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(7.0, -1.0, -1.0, 7.0), 2L, 2L)) - matrix(c(7.0, -1.0, -1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, -1.0, -1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, -1.0, -1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, -1.0, -1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, -1.0, -1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 0.0, 0.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 56
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 0.0, 0.0, 7.0), 2L, 2L) %*% solve(matrix(c(8.0, 0.0, 0.0, 7.0), 2L, 2L), c(-3.0, 1.0))) - c(-3.0, 1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 0.0, 0.0, 7.0), 2L, 2L))) %*% chol(matrix(c(8.0, 0.0, 0.0, 7.0), 2L, 2L)) - matrix(c(8.0, 0.0, 0.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 0.0, 0.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 0.0, 0.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 0.0, 0.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 0.0, 0.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 1.0, 1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 62
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 1.0, 1.0, 7.0), 2L, 2L) %*% solve(matrix(c(9.0, 1.0, 1.0, 7.0), 2L, 2L), c(-2.0, 4.0))) - c(-2.0, 4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 1.0, 1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(9.0, 1.0, 1.0, 7.0), 2L, 2L)) - matrix(c(9.0, 1.0, 1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 1.0, 1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 1.0, 1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 1.0, 1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 1.0, 1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, -1.0, -1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 79
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, -1.0, -1.0, 8.0), 2L, 2L) %*% solve(matrix(c(10.0, -1.0, -1.0, 8.0), 2L, 2L), c(-1.0, -4.0))) - c(-1.0, -4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, -1.0, -1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(10.0, -1.0, -1.0, 8.0), 2L, 2L)) - matrix(c(10.0, -1.0, -1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, -1.0, -1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, -1.0, -1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(18.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, -1.0, -1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, -1.0, -1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 0.0, 0.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 32
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 0.0, 0.0, 8.0), 2L, 2L) %*% solve(matrix(c(4.0, 0.0, 0.0, 8.0), 2L, 2L), c(0.0, -1.0))) - c(0.0, -1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 0.0, 0.0, 8.0), 2L, 2L))) %*% chol(matrix(c(4.0, 0.0, 0.0, 8.0), 2L, 2L)) - matrix(c(4.0, 0.0, 0.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 0.0, 0.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 0.0, 0.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 0.0, 0.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 0.0, 0.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 1.0, 1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 1.0, 1.0, 8.0), 2L, 2L) %*% solve(matrix(c(5.0, 1.0, 1.0, 8.0), 2L, 2L), c(1.0, 2.0))) - c(1.0, 2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 1.0, 1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(5.0, 1.0, 1.0, 8.0), 2L, 2L)) - matrix(c(5.0, 1.0, 1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 1.0, 1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 1.0, 1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 1.0, 1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 1.0, 1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, -1.0, -1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 53
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, -1.0, -1.0, 9.0), 2L, 2L) %*% solve(matrix(c(6.0, -1.0, -1.0, 9.0), 2L, 2L), c(2.0, 5.0))) - c(2.0, 5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, -1.0, -1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(6.0, -1.0, -1.0, 9.0), 2L, 2L)) - matrix(c(6.0, -1.0, -1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, -1.0, -1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, -1.0, -1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, -1.0, -1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, -1.0, -1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, 0.0, 0.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 63
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, 0.0, 0.0, 9.0), 2L, 2L) %*% solve(matrix(c(7.0, 0.0, 0.0, 9.0), 2L, 2L), c(3.0, -3.0))) - c(3.0, -3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, 0.0, 0.0, 9.0), 2L, 2L))) %*% chol(matrix(c(7.0, 0.0, 0.0, 9.0), 2L, 2L)) - matrix(c(7.0, 0.0, 0.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, 0.0, 0.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, 0.0, 0.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, 0.0, 0.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, 0.0, 0.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 1.0, 1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 71
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 1.0, 1.0, 9.0), 2L, 2L) %*% solve(matrix(c(8.0, 1.0, 1.0, 9.0), 2L, 2L), c(4.0, 0.0))) - c(4.0, 0.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 1.0, 1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(8.0, 1.0, 1.0, 9.0), 2L, 2L)) - matrix(c(8.0, 1.0, 1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 1.0, 1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 1.0, 1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(17.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 1.0, 1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 1.0, 1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, -1.0, -1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, -1.0, -1.0, 4.0), 2L, 2L) %*% solve(matrix(c(9.0, -1.0, -1.0, 4.0), 2L, 2L), c(-4.0, 3.0))) - c(-4.0, 3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, -1.0, -1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(9.0, -1.0, -1.0, 4.0), 2L, 2L)) - matrix(c(9.0, -1.0, -1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, -1.0, -1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, -1.0, -1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, -1.0, -1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, -1.0, -1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, 0.0, 0.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, 0.0, 0.0, 4.0), 2L, 2L) %*% solve(matrix(c(10.0, 0.0, 0.0, 4.0), 2L, 2L), c(-3.0, -5.0))) - c(-3.0, -5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, 0.0, 0.0, 4.0), 2L, 2L))) %*% chol(matrix(c(10.0, 0.0, 0.0, 4.0), 2L, 2L)) - matrix(c(10.0, 0.0, 0.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, 0.0, 0.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, 0.0, 0.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, 0.0, 0.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, 0.0, 0.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 1.0, 1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 15
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 1.0, 1.0, 4.0), 2L, 2L) %*% solve(matrix(c(4.0, 1.0, 1.0, 4.0), 2L, 2L), c(-2.0, -2.0))) - c(-2.0, -2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 1.0, 1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(4.0, 1.0, 1.0, 4.0), 2L, 2L)) - matrix(c(4.0, 1.0, 1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 1.0, 1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 1.0, 1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(8.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 1.0, 1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 1.0, 1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, -1.0, -1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, -1.0, -1.0, 5.0), 2L, 2L) %*% solve(matrix(c(5.0, -1.0, -1.0, 5.0), 2L, 2L), c(-1.0, 1.0))) - c(-1.0, 1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, -1.0, -1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(5.0, -1.0, -1.0, 5.0), 2L, 2L)) - matrix(c(5.0, -1.0, -1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, -1.0, -1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, -1.0, -1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(10.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, -1.0, -1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, -1.0, -1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 0.0, 0.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 0.0, 0.0, 5.0), 2L, 2L) %*% solve(matrix(c(6.0, 0.0, 0.0, 5.0), 2L, 2L), c(0.0, 4.0))) - c(0.0, 4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 0.0, 0.0, 5.0), 2L, 2L))) %*% chol(matrix(c(6.0, 0.0, 0.0, 5.0), 2L, 2L)) - matrix(c(6.0, 0.0, 0.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 0.0, 0.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 0.0, 0.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 0.0, 0.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 0.0, 0.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, 1.0, 1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 34
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, 1.0, 1.0, 5.0), 2L, 2L) %*% solve(matrix(c(7.0, 1.0, 1.0, 5.0), 2L, 2L), c(1.0, -4.0))) - c(1.0, -4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, 1.0, 1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(7.0, 1.0, 1.0, 5.0), 2L, 2L)) - matrix(c(7.0, 1.0, 1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, 1.0, 1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, 1.0, 1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, 1.0, 1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, 1.0, 1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, -1.0, -1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 47
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, -1.0, -1.0, 6.0), 2L, 2L) %*% solve(matrix(c(8.0, -1.0, -1.0, 6.0), 2L, 2L), c(2.0, -1.0))) - c(2.0, -1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, -1.0, -1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(8.0, -1.0, -1.0, 6.0), 2L, 2L)) - matrix(c(8.0, -1.0, -1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, -1.0, -1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, -1.0, -1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, -1.0, -1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, -1.0, -1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 0.0, 0.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 54
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 0.0, 0.0, 6.0), 2L, 2L) %*% solve(matrix(c(9.0, 0.0, 0.0, 6.0), 2L, 2L), c(3.0, 2.0))) - c(3.0, 2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 0.0, 0.0, 6.0), 2L, 2L))) %*% chol(matrix(c(9.0, 0.0, 0.0, 6.0), 2L, 2L)) - matrix(c(9.0, 0.0, 0.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 0.0, 0.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 0.0, 0.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 0.0, 0.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 0.0, 0.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, 1.0, 1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 59
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, 1.0, 1.0, 6.0), 2L, 2L) %*% solve(matrix(c(10.0, 1.0, 1.0, 6.0), 2L, 2L), c(4.0, 5.0))) - c(4.0, 5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, 1.0, 1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(10.0, 1.0, 1.0, 6.0), 2L, 2L)) - matrix(c(10.0, 1.0, 1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, 1.0, 1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, 1.0, 1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, 1.0, 1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, 1.0, 1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, -1.0, -1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, -1.0, -1.0, 7.0), 2L, 2L) %*% solve(matrix(c(4.0, -1.0, -1.0, 7.0), 2L, 2L), c(-4.0, -3.0))) - c(-4.0, -3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, -1.0, -1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(4.0, -1.0, -1.0, 7.0), 2L, 2L)) - matrix(c(4.0, -1.0, -1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, -1.0, -1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, -1.0, -1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, -1.0, -1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, -1.0, -1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 0.0, 0.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 0.0, 0.0, 7.0), 2L, 2L) %*% solve(matrix(c(5.0, 0.0, 0.0, 7.0), 2L, 2L), c(-3.0, 0.0))) - c(-3.0, 0.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 0.0, 0.0, 7.0), 2L, 2L))) %*% chol(matrix(c(5.0, 0.0, 0.0, 7.0), 2L, 2L)) - matrix(c(5.0, 0.0, 0.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 0.0, 0.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 0.0, 0.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 0.0, 0.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 0.0, 0.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 1.0, 1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 41
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 1.0, 1.0, 7.0), 2L, 2L) %*% solve(matrix(c(6.0, 1.0, 1.0, 7.0), 2L, 2L), c(-2.0, 3.0))) - c(-2.0, 3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 1.0, 1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(6.0, 1.0, 1.0, 7.0), 2L, 2L)) - matrix(c(6.0, 1.0, 1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 1.0, 1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 1.0, 1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 1.0, 1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 1.0, 1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, -1.0, -1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 55
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, -1.0, -1.0, 8.0), 2L, 2L) %*% solve(matrix(c(7.0, -1.0, -1.0, 8.0), 2L, 2L), c(-1.0, -5.0))) - c(-1.0, -5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, -1.0, -1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(7.0, -1.0, -1.0, 8.0), 2L, 2L)) - matrix(c(7.0, -1.0, -1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, -1.0, -1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, -1.0, -1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, -1.0, -1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, -1.0, -1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 0.0, 0.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 64
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 0.0, 0.0, 8.0), 2L, 2L) %*% solve(matrix(c(8.0, 0.0, 0.0, 8.0), 2L, 2L), c(0.0, -2.0))) - c(0.0, -2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 0.0, 0.0, 8.0), 2L, 2L))) %*% chol(matrix(c(8.0, 0.0, 0.0, 8.0), 2L, 2L)) - matrix(c(8.0, 0.0, 0.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 0.0, 0.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 0.0, 0.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 0.0, 0.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 0.0, 0.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 1.0, 1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 71
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 1.0, 1.0, 8.0), 2L, 2L) %*% solve(matrix(c(9.0, 1.0, 1.0, 8.0), 2L, 2L), c(1.0, 1.0))) - c(1.0, 1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 1.0, 1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(9.0, 1.0, 1.0, 8.0), 2L, 2L)) - matrix(c(9.0, 1.0, 1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 1.0, 1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 1.0, 1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(17.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 1.0, 1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 1.0, 1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, -1.0, -1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 89
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, -1.0, -1.0, 9.0), 2L, 2L) %*% solve(matrix(c(10.0, -1.0, -1.0, 9.0), 2L, 2L), c(2.0, 4.0))) - c(2.0, 4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, -1.0, -1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(10.0, -1.0, -1.0, 9.0), 2L, 2L)) - matrix(c(10.0, -1.0, -1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, -1.0, -1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, -1.0, -1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(19.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, -1.0, -1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, -1.0, -1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 0.0, 0.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 0.0, 0.0, 9.0), 2L, 2L) %*% solve(matrix(c(4.0, 0.0, 0.0, 9.0), 2L, 2L), c(3.0, -4.0))) - c(3.0, -4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 0.0, 0.0, 9.0), 2L, 2L))) %*% chol(matrix(c(4.0, 0.0, 0.0, 9.0), 2L, 2L)) - matrix(c(4.0, 0.0, 0.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 0.0, 0.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 0.0, 0.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 0.0, 0.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 0.0, 0.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 1.0, 1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 1.0, 1.0, 9.0), 2L, 2L) %*% solve(matrix(c(5.0, 1.0, 1.0, 9.0), 2L, 2L), c(4.0, -1.0))) - c(4.0, -1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 1.0, 1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(5.0, 1.0, 1.0, 9.0), 2L, 2L)) - matrix(c(5.0, 1.0, 1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 1.0, 1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 1.0, 1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 1.0, 1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 1.0, 1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, -1.0, -1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, -1.0, -1.0, 4.0), 2L, 2L) %*% solve(matrix(c(6.0, -1.0, -1.0, 4.0), 2L, 2L), c(-4.0, 2.0))) - c(-4.0, 2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, -1.0, -1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(6.0, -1.0, -1.0, 4.0), 2L, 2L)) - matrix(c(6.0, -1.0, -1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, -1.0, -1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, -1.0, -1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(10.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, -1.0, -1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, -1.0, -1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, 0.0, 0.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 28
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, 0.0, 0.0, 4.0), 2L, 2L) %*% solve(matrix(c(7.0, 0.0, 0.0, 4.0), 2L, 2L), c(-3.0, 5.0))) - c(-3.0, 5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, 0.0, 0.0, 4.0), 2L, 2L))) %*% chol(matrix(c(7.0, 0.0, 0.0, 4.0), 2L, 2L)) - matrix(c(7.0, 0.0, 0.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, 0.0, 0.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, 0.0, 0.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, 0.0, 0.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, 0.0, 0.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 1.0, 1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 31
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 1.0, 1.0, 4.0), 2L, 2L) %*% solve(matrix(c(8.0, 1.0, 1.0, 4.0), 2L, 2L), c(-2.0, -3.0))) - c(-2.0, -3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 1.0, 1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(8.0, 1.0, 1.0, 4.0), 2L, 2L)) - matrix(c(8.0, 1.0, 1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 1.0, 1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 1.0, 1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 1.0, 1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 1.0, 1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, -1.0, -1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, -1.0, -1.0, 5.0), 2L, 2L) %*% solve(matrix(c(9.0, -1.0, -1.0, 5.0), 2L, 2L), c(-1.0, 0.0))) - c(-1.0, 0.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, -1.0, -1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(9.0, -1.0, -1.0, 5.0), 2L, 2L)) - matrix(c(9.0, -1.0, -1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, -1.0, -1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, -1.0, -1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, -1.0, -1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, -1.0, -1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, 0.0, 0.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 50
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, 0.0, 0.0, 5.0), 2L, 2L) %*% solve(matrix(c(10.0, 0.0, 0.0, 5.0), 2L, 2L), c(0.0, 3.0))) - c(0.0, 3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, 0.0, 0.0, 5.0), 2L, 2L))) %*% chol(matrix(c(10.0, 0.0, 0.0, 5.0), 2L, 2L)) - matrix(c(10.0, 0.0, 0.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, 0.0, 0.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, 0.0, 0.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, 0.0, 0.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, 0.0, 0.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 1.0, 1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 1.0, 1.0, 5.0), 2L, 2L) %*% solve(matrix(c(4.0, 1.0, 1.0, 5.0), 2L, 2L), c(1.0, -5.0))) - c(1.0, -5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 1.0, 1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(4.0, 1.0, 1.0, 5.0), 2L, 2L)) - matrix(c(4.0, 1.0, 1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 1.0, 1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 1.0, 1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(9.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 1.0, 1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 1.0, 1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, -1.0, -1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 29
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, -1.0, -1.0, 6.0), 2L, 2L) %*% solve(matrix(c(5.0, -1.0, -1.0, 6.0), 2L, 2L), c(2.0, -2.0))) - c(2.0, -2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, -1.0, -1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(5.0, -1.0, -1.0, 6.0), 2L, 2L)) - matrix(c(5.0, -1.0, -1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, -1.0, -1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, -1.0, -1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, -1.0, -1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, -1.0, -1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 0.0, 0.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 0.0, 0.0, 6.0), 2L, 2L) %*% solve(matrix(c(6.0, 0.0, 0.0, 6.0), 2L, 2L), c(3.0, 1.0))) - c(3.0, 1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 0.0, 0.0, 6.0), 2L, 2L))) %*% chol(matrix(c(6.0, 0.0, 0.0, 6.0), 2L, 2L)) - matrix(c(6.0, 0.0, 0.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 0.0, 0.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 0.0, 0.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 0.0, 0.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 0.0, 0.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, 1.0, 1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 41
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, 1.0, 1.0, 6.0), 2L, 2L) %*% solve(matrix(c(7.0, 1.0, 1.0, 6.0), 2L, 2L), c(4.0, 4.0))) - c(4.0, 4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, 1.0, 1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(7.0, 1.0, 1.0, 6.0), 2L, 2L)) - matrix(c(7.0, 1.0, 1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, 1.0, 1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, 1.0, 1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, 1.0, 1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, 1.0, 1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, -1.0, -1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 55
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, -1.0, -1.0, 7.0), 2L, 2L) %*% solve(matrix(c(8.0, -1.0, -1.0, 7.0), 2L, 2L), c(-4.0, -4.0))) - c(-4.0, -4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, -1.0, -1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(8.0, -1.0, -1.0, 7.0), 2L, 2L)) - matrix(c(8.0, -1.0, -1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, -1.0, -1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, -1.0, -1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, -1.0, -1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, -1.0, -1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 0.0, 0.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 63
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 0.0, 0.0, 7.0), 2L, 2L) %*% solve(matrix(c(9.0, 0.0, 0.0, 7.0), 2L, 2L), c(-3.0, -1.0))) - c(-3.0, -1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 0.0, 0.0, 7.0), 2L, 2L))) %*% chol(matrix(c(9.0, 0.0, 0.0, 7.0), 2L, 2L)) - matrix(c(9.0, 0.0, 0.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 0.0, 0.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 0.0, 0.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 0.0, 0.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 0.0, 0.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, 1.0, 1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 69
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, 1.0, 1.0, 7.0), 2L, 2L) %*% solve(matrix(c(10.0, 1.0, 1.0, 7.0), 2L, 2L), c(-2.0, 2.0))) - c(-2.0, 2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, 1.0, 1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(10.0, 1.0, 1.0, 7.0), 2L, 2L)) - matrix(c(10.0, 1.0, 1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, 1.0, 1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, 1.0, 1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(17.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, 1.0, 1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, 1.0, 1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, -1.0, -1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 31
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, -1.0, -1.0, 8.0), 2L, 2L) %*% solve(matrix(c(4.0, -1.0, -1.0, 8.0), 2L, 2L), c(-1.0, 5.0))) - c(-1.0, 5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, -1.0, -1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(4.0, -1.0, -1.0, 8.0), 2L, 2L)) - matrix(c(4.0, -1.0, -1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, -1.0, -1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, -1.0, -1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, -1.0, -1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, -1.0, -1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 0.0, 0.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 0.0, 0.0, 8.0), 2L, 2L) %*% solve(matrix(c(5.0, 0.0, 0.0, 8.0), 2L, 2L), c(0.0, -3.0))) - c(0.0, -3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 0.0, 0.0, 8.0), 2L, 2L))) %*% chol(matrix(c(5.0, 0.0, 0.0, 8.0), 2L, 2L)) - matrix(c(5.0, 0.0, 0.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 0.0, 0.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 0.0, 0.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 0.0, 0.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 0.0, 0.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 1.0, 1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 47
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 1.0, 1.0, 8.0), 2L, 2L) %*% solve(matrix(c(6.0, 1.0, 1.0, 8.0), 2L, 2L), c(1.0, 0.0))) - c(1.0, 0.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 1.0, 1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(6.0, 1.0, 1.0, 8.0), 2L, 2L)) - matrix(c(6.0, 1.0, 1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 1.0, 1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 1.0, 1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 1.0, 1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 1.0, 1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, -1.0, -1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 62
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, -1.0, -1.0, 9.0), 2L, 2L) %*% solve(matrix(c(7.0, -1.0, -1.0, 9.0), 2L, 2L), c(2.0, 3.0))) - c(2.0, 3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, -1.0, -1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(7.0, -1.0, -1.0, 9.0), 2L, 2L)) - matrix(c(7.0, -1.0, -1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, -1.0, -1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, -1.0, -1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, -1.0, -1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, -1.0, -1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 0.0, 0.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 72
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 0.0, 0.0, 9.0), 2L, 2L) %*% solve(matrix(c(8.0, 0.0, 0.0, 9.0), 2L, 2L), c(3.0, -5.0))) - c(3.0, -5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 0.0, 0.0, 9.0), 2L, 2L))) %*% chol(matrix(c(8.0, 0.0, 0.0, 9.0), 2L, 2L)) - matrix(c(8.0, 0.0, 0.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 0.0, 0.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 0.0, 0.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(17.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 0.0, 0.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 0.0, 0.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 1.0, 1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 80
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 1.0, 1.0, 9.0), 2L, 2L) %*% solve(matrix(c(9.0, 1.0, 1.0, 9.0), 2L, 2L), c(4.0, -2.0))) - c(4.0, -2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 1.0, 1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(9.0, 1.0, 1.0, 9.0), 2L, 2L)) - matrix(c(9.0, 1.0, 1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 1.0, 1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 1.0, 1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(18.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 1.0, 1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 1.0, 1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, -1.0, -1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, -1.0, -1.0, 4.0), 2L, 2L) %*% solve(matrix(c(10.0, -1.0, -1.0, 4.0), 2L, 2L), c(-4.0, 1.0))) - c(-4.0, 1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, -1.0, -1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(10.0, -1.0, -1.0, 4.0), 2L, 2L)) - matrix(c(10.0, -1.0, -1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, -1.0, -1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, -1.0, -1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, -1.0, -1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, -1.0, -1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 0.0, 0.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 0.0, 0.0, 4.0), 2L, 2L) %*% solve(matrix(c(4.0, 0.0, 0.0, 4.0), 2L, 2L), c(-3.0, 4.0))) - c(-3.0, 4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 0.0, 0.0, 4.0), 2L, 2L))) %*% chol(matrix(c(4.0, 0.0, 0.0, 4.0), 2L, 2L)) - matrix(c(4.0, 0.0, 0.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 0.0, 0.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 0.0, 0.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(8.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 0.0, 0.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 0.0, 0.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 1.0, 1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 1.0, 1.0, 4.0), 2L, 2L) %*% solve(matrix(c(5.0, 1.0, 1.0, 4.0), 2L, 2L), c(-2.0, -4.0))) - c(-2.0, -4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 1.0, 1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(5.0, 1.0, 1.0, 4.0), 2L, 2L)) - matrix(c(5.0, 1.0, 1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 1.0, 1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 1.0, 1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(9.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 1.0, 1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 1.0, 1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, -1.0, -1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 29
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, -1.0, -1.0, 5.0), 2L, 2L) %*% solve(matrix(c(6.0, -1.0, -1.0, 5.0), 2L, 2L), c(-1.0, -1.0))) - c(-1.0, -1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, -1.0, -1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(6.0, -1.0, -1.0, 5.0), 2L, 2L)) - matrix(c(6.0, -1.0, -1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, -1.0, -1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, -1.0, -1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, -1.0, -1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, -1.0, -1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, 0.0, 0.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, 0.0, 0.0, 5.0), 2L, 2L) %*% solve(matrix(c(7.0, 0.0, 0.0, 5.0), 2L, 2L), c(0.0, 2.0))) - c(0.0, 2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, 0.0, 0.0, 5.0), 2L, 2L))) %*% chol(matrix(c(7.0, 0.0, 0.0, 5.0), 2L, 2L)) - matrix(c(7.0, 0.0, 0.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, 0.0, 0.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, 0.0, 0.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, 0.0, 0.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, 0.0, 0.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 1.0, 1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 1.0, 1.0, 5.0), 2L, 2L) %*% solve(matrix(c(8.0, 1.0, 1.0, 5.0), 2L, 2L), c(1.0, 5.0))) - c(1.0, 5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 1.0, 1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(8.0, 1.0, 1.0, 5.0), 2L, 2L)) - matrix(c(8.0, 1.0, 1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 1.0, 1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 1.0, 1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 1.0, 1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 1.0, 1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, -1.0, -1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 53
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, -1.0, -1.0, 6.0), 2L, 2L) %*% solve(matrix(c(9.0, -1.0, -1.0, 6.0), 2L, 2L), c(2.0, -3.0))) - c(2.0, -3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, -1.0, -1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(9.0, -1.0, -1.0, 6.0), 2L, 2L)) - matrix(c(9.0, -1.0, -1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, -1.0, -1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, -1.0, -1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, -1.0, -1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, -1.0, -1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, 0.0, 0.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 60
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, 0.0, 0.0, 6.0), 2L, 2L) %*% solve(matrix(c(10.0, 0.0, 0.0, 6.0), 2L, 2L), c(3.0, 0.0))) - c(3.0, 0.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, 0.0, 0.0, 6.0), 2L, 2L))) %*% chol(matrix(c(10.0, 0.0, 0.0, 6.0), 2L, 2L)) - matrix(c(10.0, 0.0, 0.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, 0.0, 0.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, 0.0, 0.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, 0.0, 0.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, 0.0, 0.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 1.0, 1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 1.0, 1.0, 6.0), 2L, 2L) %*% solve(matrix(c(4.0, 1.0, 1.0, 6.0), 2L, 2L), c(4.0, 3.0))) - c(4.0, 3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 1.0, 1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(4.0, 1.0, 1.0, 6.0), 2L, 2L)) - matrix(c(4.0, 1.0, 1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 1.0, 1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 1.0, 1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(10.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 1.0, 1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 1.0, 1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, -1.0, -1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 34
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, -1.0, -1.0, 7.0), 2L, 2L) %*% solve(matrix(c(5.0, -1.0, -1.0, 7.0), 2L, 2L), c(-4.0, -5.0))) - c(-4.0, -5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, -1.0, -1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(5.0, -1.0, -1.0, 7.0), 2L, 2L)) - matrix(c(5.0, -1.0, -1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, -1.0, -1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, -1.0, -1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, -1.0, -1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, -1.0, -1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 0.0, 0.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 42
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 0.0, 0.0, 7.0), 2L, 2L) %*% solve(matrix(c(6.0, 0.0, 0.0, 7.0), 2L, 2L), c(-3.0, -2.0))) - c(-3.0, -2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 0.0, 0.0, 7.0), 2L, 2L))) %*% chol(matrix(c(6.0, 0.0, 0.0, 7.0), 2L, 2L)) - matrix(c(6.0, 0.0, 0.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 0.0, 0.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 0.0, 0.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 0.0, 0.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 0.0, 0.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, 1.0, 1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, 1.0, 1.0, 7.0), 2L, 2L) %*% solve(matrix(c(7.0, 1.0, 1.0, 7.0), 2L, 2L), c(-2.0, 1.0))) - c(-2.0, 1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, 1.0, 1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(7.0, 1.0, 1.0, 7.0), 2L, 2L)) - matrix(c(7.0, 1.0, 1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, 1.0, 1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, 1.0, 1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, 1.0, 1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, 1.0, 1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, -1.0, -1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 63
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, -1.0, -1.0, 8.0), 2L, 2L) %*% solve(matrix(c(8.0, -1.0, -1.0, 8.0), 2L, 2L), c(-1.0, 4.0))) - c(-1.0, 4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, -1.0, -1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(8.0, -1.0, -1.0, 8.0), 2L, 2L)) - matrix(c(8.0, -1.0, -1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, -1.0, -1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, -1.0, -1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, -1.0, -1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, -1.0, -1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 0.0, 0.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 72
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 0.0, 0.0, 8.0), 2L, 2L) %*% solve(matrix(c(9.0, 0.0, 0.0, 8.0), 2L, 2L), c(0.0, -4.0))) - c(0.0, -4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 0.0, 0.0, 8.0), 2L, 2L))) %*% chol(matrix(c(9.0, 0.0, 0.0, 8.0), 2L, 2L)) - matrix(c(9.0, 0.0, 0.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 0.0, 0.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 0.0, 0.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(17.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 0.0, 0.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 0.0, 0.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, 1.0, 1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 79
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, 1.0, 1.0, 8.0), 2L, 2L) %*% solve(matrix(c(10.0, 1.0, 1.0, 8.0), 2L, 2L), c(1.0, -1.0))) - c(1.0, -1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, 1.0, 1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(10.0, 1.0, 1.0, 8.0), 2L, 2L)) - matrix(c(10.0, 1.0, 1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, 1.0, 1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, 1.0, 1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(18.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, 1.0, 1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, 1.0, 1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, -1.0, -1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, -1.0, -1.0, 9.0), 2L, 2L) %*% solve(matrix(c(4.0, -1.0, -1.0, 9.0), 2L, 2L), c(2.0, 2.0))) - c(2.0, 2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, -1.0, -1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(4.0, -1.0, -1.0, 9.0), 2L, 2L)) - matrix(c(4.0, -1.0, -1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, -1.0, -1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, -1.0, -1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, -1.0, -1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, -1.0, -1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 0.0, 0.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 45
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 0.0, 0.0, 9.0), 2L, 2L) %*% solve(matrix(c(5.0, 0.0, 0.0, 9.0), 2L, 2L), c(3.0, 5.0))) - c(3.0, 5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 0.0, 0.0, 9.0), 2L, 2L))) %*% chol(matrix(c(5.0, 0.0, 0.0, 9.0), 2L, 2L)) - matrix(c(5.0, 0.0, 0.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 0.0, 0.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 0.0, 0.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 0.0, 0.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 0.0, 0.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 1.0, 1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 53
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 1.0, 1.0, 9.0), 2L, 2L) %*% solve(matrix(c(6.0, 1.0, 1.0, 9.0), 2L, 2L), c(4.0, -3.0))) - c(4.0, -3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 1.0, 1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(6.0, 1.0, 1.0, 9.0), 2L, 2L)) - matrix(c(6.0, 1.0, 1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 1.0, 1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 1.0, 1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 1.0, 1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 1.0, 1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, -1.0, -1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, -1.0, -1.0, 4.0), 2L, 2L) %*% solve(matrix(c(7.0, -1.0, -1.0, 4.0), 2L, 2L), c(-4.0, 0.0))) - c(-4.0, 0.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, -1.0, -1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(7.0, -1.0, -1.0, 4.0), 2L, 2L)) - matrix(c(7.0, -1.0, -1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, -1.0, -1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, -1.0, -1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, -1.0, -1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, -1.0, -1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 0.0, 0.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 32
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 0.0, 0.0, 4.0), 2L, 2L) %*% solve(matrix(c(8.0, 0.0, 0.0, 4.0), 2L, 2L), c(-3.0, 3.0))) - c(-3.0, 3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 0.0, 0.0, 4.0), 2L, 2L))) %*% chol(matrix(c(8.0, 0.0, 0.0, 4.0), 2L, 2L)) - matrix(c(8.0, 0.0, 0.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 0.0, 0.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 0.0, 0.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 0.0, 0.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 0.0, 0.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 1.0, 1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 1.0, 1.0, 4.0), 2L, 2L) %*% solve(matrix(c(9.0, 1.0, 1.0, 4.0), 2L, 2L), c(-2.0, -5.0))) - c(-2.0, -5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 1.0, 1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(9.0, 1.0, 1.0, 4.0), 2L, 2L)) - matrix(c(9.0, 1.0, 1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 1.0, 1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 1.0, 1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 1.0, 1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 1.0, 1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, -1.0, -1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, -1.0, -1.0, 5.0), 2L, 2L) %*% solve(matrix(c(10.0, -1.0, -1.0, 5.0), 2L, 2L), c(-1.0, -2.0))) - c(-1.0, -2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, -1.0, -1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(10.0, -1.0, -1.0, 5.0), 2L, 2L)) - matrix(c(10.0, -1.0, -1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, -1.0, -1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, -1.0, -1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, -1.0, -1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, -1.0, -1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 0.0, 0.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 20
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 0.0, 0.0, 5.0), 2L, 2L) %*% solve(matrix(c(4.0, 0.0, 0.0, 5.0), 2L, 2L), c(0.0, 1.0))) - c(0.0, 1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 0.0, 0.0, 5.0), 2L, 2L))) %*% chol(matrix(c(4.0, 0.0, 0.0, 5.0), 2L, 2L)) - matrix(c(4.0, 0.0, 0.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 0.0, 0.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 0.0, 0.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(9.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 0.0, 0.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 0.0, 0.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 1.0, 1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 1.0, 1.0, 5.0), 2L, 2L) %*% solve(matrix(c(5.0, 1.0, 1.0, 5.0), 2L, 2L), c(1.0, 4.0))) - c(1.0, 4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 1.0, 1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(5.0, 1.0, 1.0, 5.0), 2L, 2L)) - matrix(c(5.0, 1.0, 1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 1.0, 1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 1.0, 1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(10.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 1.0, 1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 1.0, 1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, -1.0, -1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, -1.0, -1.0, 6.0), 2L, 2L) %*% solve(matrix(c(6.0, -1.0, -1.0, 6.0), 2L, 2L), c(2.0, -4.0))) - c(2.0, -4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, -1.0, -1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(6.0, -1.0, -1.0, 6.0), 2L, 2L)) - matrix(c(6.0, -1.0, -1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, -1.0, -1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, -1.0, -1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, -1.0, -1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, -1.0, -1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, 0.0, 0.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 42
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, 0.0, 0.0, 6.0), 2L, 2L) %*% solve(matrix(c(7.0, 0.0, 0.0, 6.0), 2L, 2L), c(3.0, -1.0))) - c(3.0, -1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, 0.0, 0.0, 6.0), 2L, 2L))) %*% chol(matrix(c(7.0, 0.0, 0.0, 6.0), 2L, 2L)) - matrix(c(7.0, 0.0, 0.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, 0.0, 0.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, 0.0, 0.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, 0.0, 0.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, 0.0, 0.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 1.0, 1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 47
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 1.0, 1.0, 6.0), 2L, 2L) %*% solve(matrix(c(8.0, 1.0, 1.0, 6.0), 2L, 2L), c(4.0, 2.0))) - c(4.0, 2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 1.0, 1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(8.0, 1.0, 1.0, 6.0), 2L, 2L)) - matrix(c(8.0, 1.0, 1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 1.0, 1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 1.0, 1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 1.0, 1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 1.0, 1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, -1.0, -1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 62
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, -1.0, -1.0, 7.0), 2L, 2L) %*% solve(matrix(c(9.0, -1.0, -1.0, 7.0), 2L, 2L), c(-4.0, 5.0))) - c(-4.0, 5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, -1.0, -1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(9.0, -1.0, -1.0, 7.0), 2L, 2L)) - matrix(c(9.0, -1.0, -1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, -1.0, -1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, -1.0, -1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, -1.0, -1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, -1.0, -1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, 0.0, 0.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 70
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, 0.0, 0.0, 7.0), 2L, 2L) %*% solve(matrix(c(10.0, 0.0, 0.0, 7.0), 2L, 2L), c(-3.0, -3.0))) - c(-3.0, -3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, 0.0, 0.0, 7.0), 2L, 2L))) %*% chol(matrix(c(10.0, 0.0, 0.0, 7.0), 2L, 2L)) - matrix(c(10.0, 0.0, 0.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, 0.0, 0.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, 0.0, 0.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(17.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, 0.0, 0.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, 0.0, 0.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 1.0, 1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 1.0, 1.0, 7.0), 2L, 2L) %*% solve(matrix(c(4.0, 1.0, 1.0, 7.0), 2L, 2L), c(-2.0, 0.0))) - c(-2.0, 0.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 1.0, 1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(4.0, 1.0, 1.0, 7.0), 2L, 2L)) - matrix(c(4.0, 1.0, 1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 1.0, 1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 1.0, 1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 1.0, 1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 1.0, 1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, -1.0, -1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, -1.0, -1.0, 8.0), 2L, 2L) %*% solve(matrix(c(5.0, -1.0, -1.0, 8.0), 2L, 2L), c(-1.0, 3.0))) - c(-1.0, 3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, -1.0, -1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(5.0, -1.0, -1.0, 8.0), 2L, 2L)) - matrix(c(5.0, -1.0, -1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, -1.0, -1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, -1.0, -1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, -1.0, -1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, -1.0, -1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 0.0, 0.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 0.0, 0.0, 8.0), 2L, 2L) %*% solve(matrix(c(6.0, 0.0, 0.0, 8.0), 2L, 2L), c(0.0, -5.0))) - c(0.0, -5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 0.0, 0.0, 8.0), 2L, 2L))) %*% chol(matrix(c(6.0, 0.0, 0.0, 8.0), 2L, 2L)) - matrix(c(6.0, 0.0, 0.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 0.0, 0.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 0.0, 0.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 0.0, 0.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 0.0, 0.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, 1.0, 1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 55
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, 1.0, 1.0, 8.0), 2L, 2L) %*% solve(matrix(c(7.0, 1.0, 1.0, 8.0), 2L, 2L), c(1.0, -2.0))) - c(1.0, -2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, 1.0, 1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(7.0, 1.0, 1.0, 8.0), 2L, 2L)) - matrix(c(7.0, 1.0, 1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, 1.0, 1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, 1.0, 1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, 1.0, 1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, 1.0, 1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, -1.0, -1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 71
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, -1.0, -1.0, 9.0), 2L, 2L) %*% solve(matrix(c(8.0, -1.0, -1.0, 9.0), 2L, 2L), c(2.0, 1.0))) - c(2.0, 1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, -1.0, -1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(8.0, -1.0, -1.0, 9.0), 2L, 2L)) - matrix(c(8.0, -1.0, -1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, -1.0, -1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, -1.0, -1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(17.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, -1.0, -1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, -1.0, -1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 0.0, 0.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 0.0, 0.0, 9.0), 2L, 2L) %*% solve(matrix(c(9.0, 0.0, 0.0, 9.0), 2L, 2L), c(3.0, 4.0))) - c(3.0, 4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 0.0, 0.0, 9.0), 2L, 2L))) %*% chol(matrix(c(9.0, 0.0, 0.0, 9.0), 2L, 2L)) - matrix(c(9.0, 0.0, 0.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 0.0, 0.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 0.0, 0.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(18.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 0.0, 0.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 0.0, 0.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, 1.0, 1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 89
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, 1.0, 1.0, 9.0), 2L, 2L) %*% solve(matrix(c(10.0, 1.0, 1.0, 9.0), 2L, 2L), c(4.0, -4.0))) - c(4.0, -4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, 1.0, 1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(10.0, 1.0, 1.0, 9.0), 2L, 2L)) - matrix(c(10.0, 1.0, 1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, 1.0, 1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, 1.0, 1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(19.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, 1.0, 1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, 1.0, 1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, -1.0, -1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 15
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, -1.0, -1.0, 4.0), 2L, 2L) %*% solve(matrix(c(4.0, -1.0, -1.0, 4.0), 2L, 2L), c(-4.0, -1.0))) - c(-4.0, -1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, -1.0, -1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(4.0, -1.0, -1.0, 4.0), 2L, 2L)) - matrix(c(4.0, -1.0, -1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, -1.0, -1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, -1.0, -1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(8.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, -1.0, -1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, -1.0, -1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 0.0, 0.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 20
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 0.0, 0.0, 4.0), 2L, 2L) %*% solve(matrix(c(5.0, 0.0, 0.0, 4.0), 2L, 2L), c(-3.0, 2.0))) - c(-3.0, 2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 0.0, 0.0, 4.0), 2L, 2L))) %*% chol(matrix(c(5.0, 0.0, 0.0, 4.0), 2L, 2L)) - matrix(c(5.0, 0.0, 0.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 0.0, 0.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 0.0, 0.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(9.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 0.0, 0.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 0.0, 0.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 1.0, 1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 1.0, 1.0, 4.0), 2L, 2L) %*% solve(matrix(c(6.0, 1.0, 1.0, 4.0), 2L, 2L), c(-2.0, 5.0))) - c(-2.0, 5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 1.0, 1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(6.0, 1.0, 1.0, 4.0), 2L, 2L)) - matrix(c(6.0, 1.0, 1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 1.0, 1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 1.0, 1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(10.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 1.0, 1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 1.0, 1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, -1.0, -1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 34
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, -1.0, -1.0, 5.0), 2L, 2L) %*% solve(matrix(c(7.0, -1.0, -1.0, 5.0), 2L, 2L), c(-1.0, -3.0))) - c(-1.0, -3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, -1.0, -1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(7.0, -1.0, -1.0, 5.0), 2L, 2L)) - matrix(c(7.0, -1.0, -1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, -1.0, -1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, -1.0, -1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, -1.0, -1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, -1.0, -1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 0.0, 0.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 0.0, 0.0, 5.0), 2L, 2L) %*% solve(matrix(c(8.0, 0.0, 0.0, 5.0), 2L, 2L), c(0.0, 0.0))) - c(0.0, 0.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 0.0, 0.0, 5.0), 2L, 2L))) %*% chol(matrix(c(8.0, 0.0, 0.0, 5.0), 2L, 2L)) - matrix(c(8.0, 0.0, 0.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 0.0, 0.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 0.0, 0.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 0.0, 0.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 0.0, 0.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 1.0, 1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 1.0, 1.0, 5.0), 2L, 2L) %*% solve(matrix(c(9.0, 1.0, 1.0, 5.0), 2L, 2L), c(1.0, 3.0))) - c(1.0, 3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 1.0, 1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(9.0, 1.0, 1.0, 5.0), 2L, 2L)) - matrix(c(9.0, 1.0, 1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 1.0, 1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 1.0, 1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 1.0, 1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 1.0, 1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, -1.0, -1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 59
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, -1.0, -1.0, 6.0), 2L, 2L) %*% solve(matrix(c(10.0, -1.0, -1.0, 6.0), 2L, 2L), c(2.0, -5.0))) - c(2.0, -5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, -1.0, -1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(10.0, -1.0, -1.0, 6.0), 2L, 2L)) - matrix(c(10.0, -1.0, -1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, -1.0, -1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, -1.0, -1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, -1.0, -1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, -1.0, -1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 0.0, 0.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 0.0, 0.0, 6.0), 2L, 2L) %*% solve(matrix(c(4.0, 0.0, 0.0, 6.0), 2L, 2L), c(3.0, -2.0))) - c(3.0, -2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 0.0, 0.0, 6.0), 2L, 2L))) %*% chol(matrix(c(4.0, 0.0, 0.0, 6.0), 2L, 2L)) - matrix(c(4.0, 0.0, 0.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 0.0, 0.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 0.0, 0.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(10.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 0.0, 0.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 0.0, 0.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 1.0, 1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 29
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 1.0, 1.0, 6.0), 2L, 2L) %*% solve(matrix(c(5.0, 1.0, 1.0, 6.0), 2L, 2L), c(4.0, 1.0))) - c(4.0, 1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 1.0, 1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(5.0, 1.0, 1.0, 6.0), 2L, 2L)) - matrix(c(5.0, 1.0, 1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 1.0, 1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 1.0, 1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 1.0, 1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 1.0, 1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, -1.0, -1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 41
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, -1.0, -1.0, 7.0), 2L, 2L) %*% solve(matrix(c(6.0, -1.0, -1.0, 7.0), 2L, 2L), c(-4.0, 4.0))) - c(-4.0, 4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, -1.0, -1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(6.0, -1.0, -1.0, 7.0), 2L, 2L)) - matrix(c(6.0, -1.0, -1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, -1.0, -1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, -1.0, -1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, -1.0, -1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, -1.0, -1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, 0.0, 0.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, 0.0, 0.0, 7.0), 2L, 2L) %*% solve(matrix(c(7.0, 0.0, 0.0, 7.0), 2L, 2L), c(-3.0, -4.0))) - c(-3.0, -4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, 0.0, 0.0, 7.0), 2L, 2L))) %*% chol(matrix(c(7.0, 0.0, 0.0, 7.0), 2L, 2L)) - matrix(c(7.0, 0.0, 0.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, 0.0, 0.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, 0.0, 0.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, 0.0, 0.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, 0.0, 0.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 1.0, 1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 55
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 1.0, 1.0, 7.0), 2L, 2L) %*% solve(matrix(c(8.0, 1.0, 1.0, 7.0), 2L, 2L), c(-2.0, -1.0))) - c(-2.0, -1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 1.0, 1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(8.0, 1.0, 1.0, 7.0), 2L, 2L)) - matrix(c(8.0, 1.0, 1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 1.0, 1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 1.0, 1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 1.0, 1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 1.0, 1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, -1.0, -1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 71
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, -1.0, -1.0, 8.0), 2L, 2L) %*% solve(matrix(c(9.0, -1.0, -1.0, 8.0), 2L, 2L), c(-1.0, 2.0))) - c(-1.0, 2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, -1.0, -1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(9.0, -1.0, -1.0, 8.0), 2L, 2L)) - matrix(c(9.0, -1.0, -1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, -1.0, -1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, -1.0, -1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(17.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, -1.0, -1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, -1.0, -1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, 0.0, 0.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 80
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, 0.0, 0.0, 8.0), 2L, 2L) %*% solve(matrix(c(10.0, 0.0, 0.0, 8.0), 2L, 2L), c(0.0, 5.0))) - c(0.0, 5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, 0.0, 0.0, 8.0), 2L, 2L))) %*% chol(matrix(c(10.0, 0.0, 0.0, 8.0), 2L, 2L)) - matrix(c(10.0, 0.0, 0.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, 0.0, 0.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, 0.0, 0.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(18.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, 0.0, 0.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, 0.0, 0.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 1.0, 1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 31
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 1.0, 1.0, 8.0), 2L, 2L) %*% solve(matrix(c(4.0, 1.0, 1.0, 8.0), 2L, 2L), c(1.0, -3.0))) - c(1.0, -3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 1.0, 1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(4.0, 1.0, 1.0, 8.0), 2L, 2L)) - matrix(c(4.0, 1.0, 1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 1.0, 1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 1.0, 1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 1.0, 1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 1.0, 1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, -1.0, -1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, -1.0, -1.0, 9.0), 2L, 2L) %*% solve(matrix(c(5.0, -1.0, -1.0, 9.0), 2L, 2L), c(2.0, 0.0))) - c(2.0, 0.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, -1.0, -1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(5.0, -1.0, -1.0, 9.0), 2L, 2L)) - matrix(c(5.0, -1.0, -1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, -1.0, -1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, -1.0, -1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, -1.0, -1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, -1.0, -1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 0.0, 0.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 54
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 0.0, 0.0, 9.0), 2L, 2L) %*% solve(matrix(c(6.0, 0.0, 0.0, 9.0), 2L, 2L), c(3.0, 3.0))) - c(3.0, 3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 0.0, 0.0, 9.0), 2L, 2L))) %*% chol(matrix(c(6.0, 0.0, 0.0, 9.0), 2L, 2L)) - matrix(c(6.0, 0.0, 0.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 0.0, 0.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 0.0, 0.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 0.0, 0.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 0.0, 0.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, 1.0, 1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 62
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, 1.0, 1.0, 9.0), 2L, 2L) %*% solve(matrix(c(7.0, 1.0, 1.0, 9.0), 2L, 2L), c(4.0, -5.0))) - c(4.0, -5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, 1.0, 1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(7.0, 1.0, 1.0, 9.0), 2L, 2L)) - matrix(c(7.0, 1.0, 1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, 1.0, 1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, 1.0, 1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, 1.0, 1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, 1.0, 1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, -1.0, -1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 31
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, -1.0, -1.0, 4.0), 2L, 2L) %*% solve(matrix(c(8.0, -1.0, -1.0, 4.0), 2L, 2L), c(-4.0, -2.0))) - c(-4.0, -2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, -1.0, -1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(8.0, -1.0, -1.0, 4.0), 2L, 2L)) - matrix(c(8.0, -1.0, -1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, -1.0, -1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, -1.0, -1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, -1.0, -1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, -1.0, -1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 0.0, 0.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 0.0, 0.0, 4.0), 2L, 2L) %*% solve(matrix(c(9.0, 0.0, 0.0, 4.0), 2L, 2L), c(-3.0, 1.0))) - c(-3.0, 1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 0.0, 0.0, 4.0), 2L, 2L))) %*% chol(matrix(c(9.0, 0.0, 0.0, 4.0), 2L, 2L)) - matrix(c(9.0, 0.0, 0.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 0.0, 0.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 0.0, 0.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 0.0, 0.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 0.0, 0.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, 1.0, 1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, 1.0, 1.0, 4.0), 2L, 2L) %*% solve(matrix(c(10.0, 1.0, 1.0, 4.0), 2L, 2L), c(-2.0, 4.0))) - c(-2.0, 4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, 1.0, 1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(10.0, 1.0, 1.0, 4.0), 2L, 2L)) - matrix(c(10.0, 1.0, 1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, 1.0, 1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, 1.0, 1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, 1.0, 1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, 1.0, 1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, -1.0, -1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, -1.0, -1.0, 5.0), 2L, 2L) %*% solve(matrix(c(4.0, -1.0, -1.0, 5.0), 2L, 2L), c(-1.0, -4.0))) - c(-1.0, -4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, -1.0, -1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(4.0, -1.0, -1.0, 5.0), 2L, 2L)) - matrix(c(4.0, -1.0, -1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, -1.0, -1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, -1.0, -1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(9.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, -1.0, -1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, -1.0, -1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 0.0, 0.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 25
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 0.0, 0.0, 5.0), 2L, 2L) %*% solve(matrix(c(5.0, 0.0, 0.0, 5.0), 2L, 2L), c(0.0, -1.0))) - c(0.0, -1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 0.0, 0.0, 5.0), 2L, 2L))) %*% chol(matrix(c(5.0, 0.0, 0.0, 5.0), 2L, 2L)) - matrix(c(5.0, 0.0, 0.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 0.0, 0.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 0.0, 0.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(10.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 0.0, 0.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 0.0, 0.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 1.0, 1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 29
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 1.0, 1.0, 5.0), 2L, 2L) %*% solve(matrix(c(6.0, 1.0, 1.0, 5.0), 2L, 2L), c(1.0, 2.0))) - c(1.0, 2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 1.0, 1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(6.0, 1.0, 1.0, 5.0), 2L, 2L)) - matrix(c(6.0, 1.0, 1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 1.0, 1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 1.0, 1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 1.0, 1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 1.0, 1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, -1.0, -1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 41
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, -1.0, -1.0, 6.0), 2L, 2L) %*% solve(matrix(c(7.0, -1.0, -1.0, 6.0), 2L, 2L), c(2.0, 5.0))) - c(2.0, 5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, -1.0, -1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(7.0, -1.0, -1.0, 6.0), 2L, 2L)) - matrix(c(7.0, -1.0, -1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, -1.0, -1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, -1.0, -1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, -1.0, -1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, -1.0, -1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 0.0, 0.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 0.0, 0.0, 6.0), 2L, 2L) %*% solve(matrix(c(8.0, 0.0, 0.0, 6.0), 2L, 2L), c(3.0, -3.0))) - c(3.0, -3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 0.0, 0.0, 6.0), 2L, 2L))) %*% chol(matrix(c(8.0, 0.0, 0.0, 6.0), 2L, 2L)) - matrix(c(8.0, 0.0, 0.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 0.0, 0.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 0.0, 0.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 0.0, 0.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 0.0, 0.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 1.0, 1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 53
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 1.0, 1.0, 6.0), 2L, 2L) %*% solve(matrix(c(9.0, 1.0, 1.0, 6.0), 2L, 2L), c(4.0, 0.0))) - c(4.0, 0.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 1.0, 1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(9.0, 1.0, 1.0, 6.0), 2L, 2L)) - matrix(c(9.0, 1.0, 1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 1.0, 1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 1.0, 1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 1.0, 1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 1.0, 1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, -1.0, -1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 69
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, -1.0, -1.0, 7.0), 2L, 2L) %*% solve(matrix(c(10.0, -1.0, -1.0, 7.0), 2L, 2L), c(-4.0, 3.0))) - c(-4.0, 3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, -1.0, -1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(10.0, -1.0, -1.0, 7.0), 2L, 2L)) - matrix(c(10.0, -1.0, -1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, -1.0, -1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, -1.0, -1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(17.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, -1.0, -1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, -1.0, -1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 0.0, 0.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 28
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 0.0, 0.0, 7.0), 2L, 2L) %*% solve(matrix(c(4.0, 0.0, 0.0, 7.0), 2L, 2L), c(-3.0, -5.0))) - c(-3.0, -5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 0.0, 0.0, 7.0), 2L, 2L))) %*% chol(matrix(c(4.0, 0.0, 0.0, 7.0), 2L, 2L)) - matrix(c(4.0, 0.0, 0.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 0.0, 0.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 0.0, 0.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 0.0, 0.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 0.0, 0.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 1.0, 1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 34
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 1.0, 1.0, 7.0), 2L, 2L) %*% solve(matrix(c(5.0, 1.0, 1.0, 7.0), 2L, 2L), c(-2.0, -2.0))) - c(-2.0, -2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 1.0, 1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(5.0, 1.0, 1.0, 7.0), 2L, 2L)) - matrix(c(5.0, 1.0, 1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 1.0, 1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 1.0, 1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 1.0, 1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 1.0, 1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, -1.0, -1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 47
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, -1.0, -1.0, 8.0), 2L, 2L) %*% solve(matrix(c(6.0, -1.0, -1.0, 8.0), 2L, 2L), c(-1.0, 1.0))) - c(-1.0, 1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, -1.0, -1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(6.0, -1.0, -1.0, 8.0), 2L, 2L)) - matrix(c(6.0, -1.0, -1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, -1.0, -1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, -1.0, -1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, -1.0, -1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, -1.0, -1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, 0.0, 0.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 56
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, 0.0, 0.0, 8.0), 2L, 2L) %*% solve(matrix(c(7.0, 0.0, 0.0, 8.0), 2L, 2L), c(0.0, 4.0))) - c(0.0, 4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, 0.0, 0.0, 8.0), 2L, 2L))) %*% chol(matrix(c(7.0, 0.0, 0.0, 8.0), 2L, 2L)) - matrix(c(7.0, 0.0, 0.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, 0.0, 0.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, 0.0, 0.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, 0.0, 0.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, 0.0, 0.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 1.0, 1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 63
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 1.0, 1.0, 8.0), 2L, 2L) %*% solve(matrix(c(8.0, 1.0, 1.0, 8.0), 2L, 2L), c(1.0, -4.0))) - c(1.0, -4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 1.0, 1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(8.0, 1.0, 1.0, 8.0), 2L, 2L)) - matrix(c(8.0, 1.0, 1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 1.0, 1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 1.0, 1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 1.0, 1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 1.0, 1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, -1.0, -1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 80
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, -1.0, -1.0, 9.0), 2L, 2L) %*% solve(matrix(c(9.0, -1.0, -1.0, 9.0), 2L, 2L), c(2.0, -1.0))) - c(2.0, -1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, -1.0, -1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(9.0, -1.0, -1.0, 9.0), 2L, 2L)) - matrix(c(9.0, -1.0, -1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, -1.0, -1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, -1.0, -1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(18.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, -1.0, -1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, -1.0, -1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, 0.0, 0.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 90
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, 0.0, 0.0, 9.0), 2L, 2L) %*% solve(matrix(c(10.0, 0.0, 0.0, 9.0), 2L, 2L), c(3.0, 2.0))) - c(3.0, 2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, 0.0, 0.0, 9.0), 2L, 2L))) %*% chol(matrix(c(10.0, 0.0, 0.0, 9.0), 2L, 2L)) - matrix(c(10.0, 0.0, 0.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, 0.0, 0.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, 0.0, 0.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(19.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, 0.0, 0.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, 0.0, 0.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 1.0, 1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 1.0, 1.0, 9.0), 2L, 2L) %*% solve(matrix(c(4.0, 1.0, 1.0, 9.0), 2L, 2L), c(4.0, 5.0))) - c(4.0, 5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 1.0, 1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(4.0, 1.0, 1.0, 9.0), 2L, 2L)) - matrix(c(4.0, 1.0, 1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 1.0, 1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 1.0, 1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 1.0, 1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 1.0, 1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, -1.0, -1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, -1.0, -1.0, 4.0), 2L, 2L) %*% solve(matrix(c(5.0, -1.0, -1.0, 4.0), 2L, 2L), c(-4.0, -3.0))) - c(-4.0, -3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, -1.0, -1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(5.0, -1.0, -1.0, 4.0), 2L, 2L)) - matrix(c(5.0, -1.0, -1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, -1.0, -1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, -1.0, -1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(9.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, -1.0, -1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, -1.0, -1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 0.0, 0.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 0.0, 0.0, 4.0), 2L, 2L) %*% solve(matrix(c(6.0, 0.0, 0.0, 4.0), 2L, 2L), c(-3.0, 0.0))) - c(-3.0, 0.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 0.0, 0.0, 4.0), 2L, 2L))) %*% chol(matrix(c(6.0, 0.0, 0.0, 4.0), 2L, 2L)) - matrix(c(6.0, 0.0, 0.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 0.0, 0.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 0.0, 0.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(10.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 0.0, 0.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 0.0, 0.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, 1.0, 1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, 1.0, 1.0, 4.0), 2L, 2L) %*% solve(matrix(c(7.0, 1.0, 1.0, 4.0), 2L, 2L), c(-2.0, 3.0))) - c(-2.0, 3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, 1.0, 1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(7.0, 1.0, 1.0, 4.0), 2L, 2L)) - matrix(c(7.0, 1.0, 1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, 1.0, 1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, 1.0, 1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, 1.0, 1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, 1.0, 1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, -1.0, -1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, -1.0, -1.0, 5.0), 2L, 2L) %*% solve(matrix(c(8.0, -1.0, -1.0, 5.0), 2L, 2L), c(-1.0, -5.0))) - c(-1.0, -5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, -1.0, -1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(8.0, -1.0, -1.0, 5.0), 2L, 2L)) - matrix(c(8.0, -1.0, -1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, -1.0, -1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, -1.0, -1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, -1.0, -1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, -1.0, -1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 0.0, 0.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 45
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 0.0, 0.0, 5.0), 2L, 2L) %*% solve(matrix(c(9.0, 0.0, 0.0, 5.0), 2L, 2L), c(0.0, -2.0))) - c(0.0, -2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 0.0, 0.0, 5.0), 2L, 2L))) %*% chol(matrix(c(9.0, 0.0, 0.0, 5.0), 2L, 2L)) - matrix(c(9.0, 0.0, 0.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 0.0, 0.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 0.0, 0.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 0.0, 0.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 0.0, 0.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, 1.0, 1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, 1.0, 1.0, 5.0), 2L, 2L) %*% solve(matrix(c(10.0, 1.0, 1.0, 5.0), 2L, 2L), c(1.0, 1.0))) - c(1.0, 1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, 1.0, 1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(10.0, 1.0, 1.0, 5.0), 2L, 2L)) - matrix(c(10.0, 1.0, 1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, 1.0, 1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, 1.0, 1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, 1.0, 1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, 1.0, 1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, -1.0, -1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, -1.0, -1.0, 6.0), 2L, 2L) %*% solve(matrix(c(4.0, -1.0, -1.0, 6.0), 2L, 2L), c(2.0, 4.0))) - c(2.0, 4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, -1.0, -1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(4.0, -1.0, -1.0, 6.0), 2L, 2L)) - matrix(c(4.0, -1.0, -1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, -1.0, -1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, -1.0, -1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(10.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, -1.0, -1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, -1.0, -1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 0.0, 0.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 0.0, 0.0, 6.0), 2L, 2L) %*% solve(matrix(c(5.0, 0.0, 0.0, 6.0), 2L, 2L), c(3.0, -4.0))) - c(3.0, -4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 0.0, 0.0, 6.0), 2L, 2L))) %*% chol(matrix(c(5.0, 0.0, 0.0, 6.0), 2L, 2L)) - matrix(c(5.0, 0.0, 0.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 0.0, 0.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 0.0, 0.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 0.0, 0.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 0.0, 0.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 1.0, 1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 1.0, 1.0, 6.0), 2L, 2L) %*% solve(matrix(c(6.0, 1.0, 1.0, 6.0), 2L, 2L), c(4.0, -1.0))) - c(4.0, -1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 1.0, 1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(6.0, 1.0, 1.0, 6.0), 2L, 2L)) - matrix(c(6.0, 1.0, 1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 1.0, 1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 1.0, 1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 1.0, 1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 1.0, 1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, -1.0, -1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, -1.0, -1.0, 7.0), 2L, 2L) %*% solve(matrix(c(7.0, -1.0, -1.0, 7.0), 2L, 2L), c(-4.0, 2.0))) - c(-4.0, 2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, -1.0, -1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(7.0, -1.0, -1.0, 7.0), 2L, 2L)) - matrix(c(7.0, -1.0, -1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, -1.0, -1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, -1.0, -1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, -1.0, -1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, -1.0, -1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 0.0, 0.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 56
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 0.0, 0.0, 7.0), 2L, 2L) %*% solve(matrix(c(8.0, 0.0, 0.0, 7.0), 2L, 2L), c(-3.0, 5.0))) - c(-3.0, 5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 0.0, 0.0, 7.0), 2L, 2L))) %*% chol(matrix(c(8.0, 0.0, 0.0, 7.0), 2L, 2L)) - matrix(c(8.0, 0.0, 0.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 0.0, 0.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 0.0, 0.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 0.0, 0.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 0.0, 0.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 1.0, 1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 62
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 1.0, 1.0, 7.0), 2L, 2L) %*% solve(matrix(c(9.0, 1.0, 1.0, 7.0), 2L, 2L), c(-2.0, -3.0))) - c(-2.0, -3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 1.0, 1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(9.0, 1.0, 1.0, 7.0), 2L, 2L)) - matrix(c(9.0, 1.0, 1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 1.0, 1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 1.0, 1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 1.0, 1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 1.0, 1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, -1.0, -1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 79
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, -1.0, -1.0, 8.0), 2L, 2L) %*% solve(matrix(c(10.0, -1.0, -1.0, 8.0), 2L, 2L), c(-1.0, 0.0))) - c(-1.0, 0.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, -1.0, -1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(10.0, -1.0, -1.0, 8.0), 2L, 2L)) - matrix(c(10.0, -1.0, -1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, -1.0, -1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, -1.0, -1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(18.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, -1.0, -1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, -1.0, -1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 0.0, 0.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 32
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 0.0, 0.0, 8.0), 2L, 2L) %*% solve(matrix(c(4.0, 0.0, 0.0, 8.0), 2L, 2L), c(0.0, 3.0))) - c(0.0, 3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 0.0, 0.0, 8.0), 2L, 2L))) %*% chol(matrix(c(4.0, 0.0, 0.0, 8.0), 2L, 2L)) - matrix(c(4.0, 0.0, 0.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 0.0, 0.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 0.0, 0.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 0.0, 0.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 0.0, 0.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 1.0, 1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 1.0, 1.0, 8.0), 2L, 2L) %*% solve(matrix(c(5.0, 1.0, 1.0, 8.0), 2L, 2L), c(1.0, -5.0))) - c(1.0, -5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 1.0, 1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(5.0, 1.0, 1.0, 8.0), 2L, 2L)) - matrix(c(5.0, 1.0, 1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 1.0, 1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 1.0, 1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 1.0, 1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 1.0, 1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, -1.0, -1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 53
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, -1.0, -1.0, 9.0), 2L, 2L) %*% solve(matrix(c(6.0, -1.0, -1.0, 9.0), 2L, 2L), c(2.0, -2.0))) - c(2.0, -2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, -1.0, -1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(6.0, -1.0, -1.0, 9.0), 2L, 2L)) - matrix(c(6.0, -1.0, -1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, -1.0, -1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, -1.0, -1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, -1.0, -1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, -1.0, -1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, 0.0, 0.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 63
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, 0.0, 0.0, 9.0), 2L, 2L) %*% solve(matrix(c(7.0, 0.0, 0.0, 9.0), 2L, 2L), c(3.0, 1.0))) - c(3.0, 1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, 0.0, 0.0, 9.0), 2L, 2L))) %*% chol(matrix(c(7.0, 0.0, 0.0, 9.0), 2L, 2L)) - matrix(c(7.0, 0.0, 0.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, 0.0, 0.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, 0.0, 0.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, 0.0, 0.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, 0.0, 0.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 1.0, 1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 71
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 1.0, 1.0, 9.0), 2L, 2L) %*% solve(matrix(c(8.0, 1.0, 1.0, 9.0), 2L, 2L), c(4.0, 4.0))) - c(4.0, 4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 1.0, 1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(8.0, 1.0, 1.0, 9.0), 2L, 2L)) - matrix(c(8.0, 1.0, 1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 1.0, 1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 1.0, 1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(17.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 1.0, 1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 1.0, 1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, -1.0, -1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, -1.0, -1.0, 4.0), 2L, 2L) %*% solve(matrix(c(9.0, -1.0, -1.0, 4.0), 2L, 2L), c(-4.0, -4.0))) - c(-4.0, -4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, -1.0, -1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(9.0, -1.0, -1.0, 4.0), 2L, 2L)) - matrix(c(9.0, -1.0, -1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, -1.0, -1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, -1.0, -1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, -1.0, -1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, -1.0, -1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, 0.0, 0.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, 0.0, 0.0, 4.0), 2L, 2L) %*% solve(matrix(c(10.0, 0.0, 0.0, 4.0), 2L, 2L), c(-3.0, -1.0))) - c(-3.0, -1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, 0.0, 0.0, 4.0), 2L, 2L))) %*% chol(matrix(c(10.0, 0.0, 0.0, 4.0), 2L, 2L)) - matrix(c(10.0, 0.0, 0.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, 0.0, 0.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, 0.0, 0.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, 0.0, 0.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, 0.0, 0.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 1.0, 1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 15
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 1.0, 1.0, 4.0), 2L, 2L) %*% solve(matrix(c(4.0, 1.0, 1.0, 4.0), 2L, 2L), c(-2.0, 2.0))) - c(-2.0, 2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 1.0, 1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(4.0, 1.0, 1.0, 4.0), 2L, 2L)) - matrix(c(4.0, 1.0, 1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 1.0, 1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 1.0, 1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(8.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 1.0, 1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 1.0, 1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, -1.0, -1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, -1.0, -1.0, 5.0), 2L, 2L) %*% solve(matrix(c(5.0, -1.0, -1.0, 5.0), 2L, 2L), c(-1.0, 5.0))) - c(-1.0, 5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, -1.0, -1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(5.0, -1.0, -1.0, 5.0), 2L, 2L)) - matrix(c(5.0, -1.0, -1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, -1.0, -1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, -1.0, -1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(10.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, -1.0, -1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, -1.0, -1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 0.0, 0.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 0.0, 0.0, 5.0), 2L, 2L) %*% solve(matrix(c(6.0, 0.0, 0.0, 5.0), 2L, 2L), c(0.0, -3.0))) - c(0.0, -3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 0.0, 0.0, 5.0), 2L, 2L))) %*% chol(matrix(c(6.0, 0.0, 0.0, 5.0), 2L, 2L)) - matrix(c(6.0, 0.0, 0.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 0.0, 0.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 0.0, 0.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 0.0, 0.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 0.0, 0.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, 1.0, 1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 34
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, 1.0, 1.0, 5.0), 2L, 2L) %*% solve(matrix(c(7.0, 1.0, 1.0, 5.0), 2L, 2L), c(1.0, 0.0))) - c(1.0, 0.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, 1.0, 1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(7.0, 1.0, 1.0, 5.0), 2L, 2L)) - matrix(c(7.0, 1.0, 1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, 1.0, 1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, 1.0, 1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, 1.0, 1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, 1.0, 1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, -1.0, -1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 47
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, -1.0, -1.0, 6.0), 2L, 2L) %*% solve(matrix(c(8.0, -1.0, -1.0, 6.0), 2L, 2L), c(2.0, 3.0))) - c(2.0, 3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, -1.0, -1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(8.0, -1.0, -1.0, 6.0), 2L, 2L)) - matrix(c(8.0, -1.0, -1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, -1.0, -1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, -1.0, -1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, -1.0, -1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, -1.0, -1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 0.0, 0.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 54
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 0.0, 0.0, 6.0), 2L, 2L) %*% solve(matrix(c(9.0, 0.0, 0.0, 6.0), 2L, 2L), c(3.0, -5.0))) - c(3.0, -5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 0.0, 0.0, 6.0), 2L, 2L))) %*% chol(matrix(c(9.0, 0.0, 0.0, 6.0), 2L, 2L)) - matrix(c(9.0, 0.0, 0.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 0.0, 0.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 0.0, 0.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 0.0, 0.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 0.0, 0.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, 1.0, 1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 59
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, 1.0, 1.0, 6.0), 2L, 2L) %*% solve(matrix(c(10.0, 1.0, 1.0, 6.0), 2L, 2L), c(4.0, -2.0))) - c(4.0, -2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, 1.0, 1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(10.0, 1.0, 1.0, 6.0), 2L, 2L)) - matrix(c(10.0, 1.0, 1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, 1.0, 1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, 1.0, 1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, 1.0, 1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, 1.0, 1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, -1.0, -1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, -1.0, -1.0, 7.0), 2L, 2L) %*% solve(matrix(c(4.0, -1.0, -1.0, 7.0), 2L, 2L), c(-4.0, 1.0))) - c(-4.0, 1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, -1.0, -1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(4.0, -1.0, -1.0, 7.0), 2L, 2L)) - matrix(c(4.0, -1.0, -1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, -1.0, -1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, -1.0, -1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, -1.0, -1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, -1.0, -1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 0.0, 0.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 0.0, 0.0, 7.0), 2L, 2L) %*% solve(matrix(c(5.0, 0.0, 0.0, 7.0), 2L, 2L), c(-3.0, 4.0))) - c(-3.0, 4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 0.0, 0.0, 7.0), 2L, 2L))) %*% chol(matrix(c(5.0, 0.0, 0.0, 7.0), 2L, 2L)) - matrix(c(5.0, 0.0, 0.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 0.0, 0.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 0.0, 0.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 0.0, 0.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 0.0, 0.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 1.0, 1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 41
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 1.0, 1.0, 7.0), 2L, 2L) %*% solve(matrix(c(6.0, 1.0, 1.0, 7.0), 2L, 2L), c(-2.0, -4.0))) - c(-2.0, -4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 1.0, 1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(6.0, 1.0, 1.0, 7.0), 2L, 2L)) - matrix(c(6.0, 1.0, 1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 1.0, 1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 1.0, 1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 1.0, 1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 1.0, 1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, -1.0, -1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 55
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, -1.0, -1.0, 8.0), 2L, 2L) %*% solve(matrix(c(7.0, -1.0, -1.0, 8.0), 2L, 2L), c(-1.0, -1.0))) - c(-1.0, -1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, -1.0, -1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(7.0, -1.0, -1.0, 8.0), 2L, 2L)) - matrix(c(7.0, -1.0, -1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, -1.0, -1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, -1.0, -1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, -1.0, -1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, -1.0, -1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 0.0, 0.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 64
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 0.0, 0.0, 8.0), 2L, 2L) %*% solve(matrix(c(8.0, 0.0, 0.0, 8.0), 2L, 2L), c(0.0, 2.0))) - c(0.0, 2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 0.0, 0.0, 8.0), 2L, 2L))) %*% chol(matrix(c(8.0, 0.0, 0.0, 8.0), 2L, 2L)) - matrix(c(8.0, 0.0, 0.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 0.0, 0.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 0.0, 0.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 0.0, 0.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 0.0, 0.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 1.0, 1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 71
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 1.0, 1.0, 8.0), 2L, 2L) %*% solve(matrix(c(9.0, 1.0, 1.0, 8.0), 2L, 2L), c(1.0, 5.0))) - c(1.0, 5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 1.0, 1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(9.0, 1.0, 1.0, 8.0), 2L, 2L)) - matrix(c(9.0, 1.0, 1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 1.0, 1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 1.0, 1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(17.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 1.0, 1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 1.0, 1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, -1.0, -1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 89
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, -1.0, -1.0, 9.0), 2L, 2L) %*% solve(matrix(c(10.0, -1.0, -1.0, 9.0), 2L, 2L), c(2.0, -3.0))) - c(2.0, -3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, -1.0, -1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(10.0, -1.0, -1.0, 9.0), 2L, 2L)) - matrix(c(10.0, -1.0, -1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, -1.0, -1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, -1.0, -1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(19.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, -1.0, -1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, -1.0, -1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 0.0, 0.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 0.0, 0.0, 9.0), 2L, 2L) %*% solve(matrix(c(4.0, 0.0, 0.0, 9.0), 2L, 2L), c(3.0, 0.0))) - c(3.0, 0.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 0.0, 0.0, 9.0), 2L, 2L))) %*% chol(matrix(c(4.0, 0.0, 0.0, 9.0), 2L, 2L)) - matrix(c(4.0, 0.0, 0.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 0.0, 0.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 0.0, 0.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 0.0, 0.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 0.0, 0.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 1.0, 1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 1.0, 1.0, 9.0), 2L, 2L) %*% solve(matrix(c(5.0, 1.0, 1.0, 9.0), 2L, 2L), c(4.0, 3.0))) - c(4.0, 3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 1.0, 1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(5.0, 1.0, 1.0, 9.0), 2L, 2L)) - matrix(c(5.0, 1.0, 1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 1.0, 1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 1.0, 1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 1.0, 1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 1.0, 1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, -1.0, -1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, -1.0, -1.0, 4.0), 2L, 2L) %*% solve(matrix(c(6.0, -1.0, -1.0, 4.0), 2L, 2L), c(-4.0, -5.0))) - c(-4.0, -5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, -1.0, -1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(6.0, -1.0, -1.0, 4.0), 2L, 2L)) - matrix(c(6.0, -1.0, -1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, -1.0, -1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, -1.0, -1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(10.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, -1.0, -1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, -1.0, -1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, 0.0, 0.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 28
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, 0.0, 0.0, 4.0), 2L, 2L) %*% solve(matrix(c(7.0, 0.0, 0.0, 4.0), 2L, 2L), c(-3.0, -2.0))) - c(-3.0, -2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, 0.0, 0.0, 4.0), 2L, 2L))) %*% chol(matrix(c(7.0, 0.0, 0.0, 4.0), 2L, 2L)) - matrix(c(7.0, 0.0, 0.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, 0.0, 0.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, 0.0, 0.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, 0.0, 0.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, 0.0, 0.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 1.0, 1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 31
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 1.0, 1.0, 4.0), 2L, 2L) %*% solve(matrix(c(8.0, 1.0, 1.0, 4.0), 2L, 2L), c(-2.0, 1.0))) - c(-2.0, 1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 1.0, 1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(8.0, 1.0, 1.0, 4.0), 2L, 2L)) - matrix(c(8.0, 1.0, 1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 1.0, 1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 1.0, 1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 1.0, 1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 1.0, 1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, -1.0, -1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, -1.0, -1.0, 5.0), 2L, 2L) %*% solve(matrix(c(9.0, -1.0, -1.0, 5.0), 2L, 2L), c(-1.0, 4.0))) - c(-1.0, 4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, -1.0, -1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(9.0, -1.0, -1.0, 5.0), 2L, 2L)) - matrix(c(9.0, -1.0, -1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, -1.0, -1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, -1.0, -1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, -1.0, -1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, -1.0, -1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, 0.0, 0.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 50
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, 0.0, 0.0, 5.0), 2L, 2L) %*% solve(matrix(c(10.0, 0.0, 0.0, 5.0), 2L, 2L), c(0.0, -4.0))) - c(0.0, -4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, 0.0, 0.0, 5.0), 2L, 2L))) %*% chol(matrix(c(10.0, 0.0, 0.0, 5.0), 2L, 2L)) - matrix(c(10.0, 0.0, 0.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, 0.0, 0.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, 0.0, 0.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, 0.0, 0.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, 0.0, 0.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 1.0, 1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 1.0, 1.0, 5.0), 2L, 2L) %*% solve(matrix(c(4.0, 1.0, 1.0, 5.0), 2L, 2L), c(1.0, -1.0))) - c(1.0, -1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 1.0, 1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(4.0, 1.0, 1.0, 5.0), 2L, 2L)) - matrix(c(4.0, 1.0, 1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 1.0, 1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 1.0, 1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(9.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 1.0, 1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 1.0, 1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, -1.0, -1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 29
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, -1.0, -1.0, 6.0), 2L, 2L) %*% solve(matrix(c(5.0, -1.0, -1.0, 6.0), 2L, 2L), c(2.0, 2.0))) - c(2.0, 2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, -1.0, -1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(5.0, -1.0, -1.0, 6.0), 2L, 2L)) - matrix(c(5.0, -1.0, -1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, -1.0, -1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, -1.0, -1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, -1.0, -1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, -1.0, -1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 0.0, 0.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 0.0, 0.0, 6.0), 2L, 2L) %*% solve(matrix(c(6.0, 0.0, 0.0, 6.0), 2L, 2L), c(3.0, 5.0))) - c(3.0, 5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 0.0, 0.0, 6.0), 2L, 2L))) %*% chol(matrix(c(6.0, 0.0, 0.0, 6.0), 2L, 2L)) - matrix(c(6.0, 0.0, 0.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 0.0, 0.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 0.0, 0.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 0.0, 0.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 0.0, 0.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, 1.0, 1.0, 6.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 41
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, 1.0, 1.0, 6.0), 2L, 2L) %*% solve(matrix(c(7.0, 1.0, 1.0, 6.0), 2L, 2L), c(4.0, -3.0))) - c(4.0, -3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, 1.0, 1.0, 6.0), 2L, 2L))) %*% chol(matrix(c(7.0, 1.0, 1.0, 6.0), 2L, 2L)) - matrix(c(7.0, 1.0, 1.0, 6.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, 1.0, 1.0, 6.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, 1.0, 1.0, 6.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, 1.0, 1.0, 6.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, 1.0, 1.0, 6.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, -1.0, -1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 55
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, -1.0, -1.0, 7.0), 2L, 2L) %*% solve(matrix(c(8.0, -1.0, -1.0, 7.0), 2L, 2L), c(-4.0, 0.0))) - c(-4.0, 0.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, -1.0, -1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(8.0, -1.0, -1.0, 7.0), 2L, 2L)) - matrix(c(8.0, -1.0, -1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, -1.0, -1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, -1.0, -1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(15.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, -1.0, -1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, -1.0, -1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 0.0, 0.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 63
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 0.0, 0.0, 7.0), 2L, 2L) %*% solve(matrix(c(9.0, 0.0, 0.0, 7.0), 2L, 2L), c(-3.0, 3.0))) - c(-3.0, 3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 0.0, 0.0, 7.0), 2L, 2L))) %*% chol(matrix(c(9.0, 0.0, 0.0, 7.0), 2L, 2L)) - matrix(c(9.0, 0.0, 0.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 0.0, 0.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 0.0, 0.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 0.0, 0.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 0.0, 0.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, 1.0, 1.0, 7.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 69
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, 1.0, 1.0, 7.0), 2L, 2L) %*% solve(matrix(c(10.0, 1.0, 1.0, 7.0), 2L, 2L), c(-2.0, -5.0))) - c(-2.0, -5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, 1.0, 1.0, 7.0), 2L, 2L))) %*% chol(matrix(c(10.0, 1.0, 1.0, 7.0), 2L, 2L)) - matrix(c(10.0, 1.0, 1.0, 7.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, 1.0, 1.0, 7.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, 1.0, 1.0, 7.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(17.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, 1.0, 1.0, 7.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, 1.0, 1.0, 7.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, -1.0, -1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 31
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, -1.0, -1.0, 8.0), 2L, 2L) %*% solve(matrix(c(4.0, -1.0, -1.0, 8.0), 2L, 2L), c(-1.0, -2.0))) - c(-1.0, -2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, -1.0, -1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(4.0, -1.0, -1.0, 8.0), 2L, 2L)) - matrix(c(4.0, -1.0, -1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, -1.0, -1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, -1.0, -1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(12.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, -1.0, -1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, -1.0, -1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 0.0, 0.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 0.0, 0.0, 8.0), 2L, 2L) %*% solve(matrix(c(5.0, 0.0, 0.0, 8.0), 2L, 2L), c(0.0, 1.0))) - c(0.0, 1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 0.0, 0.0, 8.0), 2L, 2L))) %*% chol(matrix(c(5.0, 0.0, 0.0, 8.0), 2L, 2L)) - matrix(c(5.0, 0.0, 0.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 0.0, 0.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 0.0, 0.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(13.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 0.0, 0.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 0.0, 0.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, 1.0, 1.0, 8.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 47
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, 1.0, 1.0, 8.0), 2L, 2L) %*% solve(matrix(c(6.0, 1.0, 1.0, 8.0), 2L, 2L), c(1.0, 4.0))) - c(1.0, 4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, 1.0, 1.0, 8.0), 2L, 2L))) %*% chol(matrix(c(6.0, 1.0, 1.0, 8.0), 2L, 2L)) - matrix(c(6.0, 1.0, 1.0, 8.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, 1.0, 1.0, 8.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, 1.0, 1.0, 8.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, 1.0, 1.0, 8.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, 1.0, 1.0, 8.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(7.0, -1.0, -1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 62
print(suppressWarnings(max(abs(as.numeric(matrix(c(7.0, -1.0, -1.0, 9.0), 2L, 2L) %*% solve(matrix(c(7.0, -1.0, -1.0, 9.0), 2L, 2L), c(2.0, -4.0))) - c(2.0, -4.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(7.0, -1.0, -1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(7.0, -1.0, -1.0, 9.0), 2L, 2L)) - matrix(c(7.0, -1.0, -1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(7.0, -1.0, -1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(7.0, -1.0, -1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(16.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(7.0, -1.0, -1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(7.0, -1.0, -1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(8.0, 0.0, 0.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 72
print(suppressWarnings(max(abs(as.numeric(matrix(c(8.0, 0.0, 0.0, 9.0), 2L, 2L) %*% solve(matrix(c(8.0, 0.0, 0.0, 9.0), 2L, 2L), c(3.0, -1.0))) - c(3.0, -1.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(8.0, 0.0, 0.0, 9.0), 2L, 2L))) %*% chol(matrix(c(8.0, 0.0, 0.0, 9.0), 2L, 2L)) - matrix(c(8.0, 0.0, 0.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(8.0, 0.0, 0.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(8.0, 0.0, 0.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(17.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(8.0, 0.0, 0.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(8.0, 0.0, 0.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(9.0, 1.0, 1.0, 9.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 80
print(suppressWarnings(max(abs(as.numeric(matrix(c(9.0, 1.0, 1.0, 9.0), 2L, 2L) %*% solve(matrix(c(9.0, 1.0, 1.0, 9.0), 2L, 2L), c(4.0, 2.0))) - c(4.0, 2.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(9.0, 1.0, 1.0, 9.0), 2L, 2L))) %*% chol(matrix(c(9.0, 1.0, 1.0, 9.0), 2L, 2L)) - matrix(c(9.0, 1.0, 1.0, 9.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(9.0, 1.0, 1.0, 9.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(9.0, 1.0, 1.0, 9.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(18.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(9.0, 1.0, 1.0, 9.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(9.0, 1.0, 1.0, 9.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(10.0, -1.0, -1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(max(abs(as.numeric(matrix(c(10.0, -1.0, -1.0, 4.0), 2L, 2L) %*% solve(matrix(c(10.0, -1.0, -1.0, 4.0), 2L, 2L), c(-4.0, 5.0))) - c(-4.0, 5.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(10.0, -1.0, -1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(10.0, -1.0, -1.0, 4.0), 2L, 2L)) - matrix(c(10.0, -1.0, -1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(10.0, -1.0, -1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(10.0, -1.0, -1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(14.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(10.0, -1.0, -1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(10.0, -1.0, -1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(4.0, 0.0, 0.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(max(abs(as.numeric(matrix(c(4.0, 0.0, 0.0, 4.0), 2L, 2L) %*% solve(matrix(c(4.0, 0.0, 0.0, 4.0), 2L, 2L), c(-3.0, -3.0))) - c(-3.0, -3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(4.0, 0.0, 0.0, 4.0), 2L, 2L))) %*% chol(matrix(c(4.0, 0.0, 0.0, 4.0), 2L, 2L)) - matrix(c(4.0, 0.0, 0.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(4.0, 0.0, 0.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(4.0, 0.0, 0.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(8.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(4.0, 0.0, 0.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(4.0, 0.0, 0.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(5.0, 1.0, 1.0, 4.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(max(abs(as.numeric(matrix(c(5.0, 1.0, 1.0, 4.0), 2L, 2L) %*% solve(matrix(c(5.0, 1.0, 1.0, 4.0), 2L, 2L), c(-2.0, 0.0))) - c(-2.0, 0.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(5.0, 1.0, 1.0, 4.0), 2L, 2L))) %*% chol(matrix(c(5.0, 1.0, 1.0, 4.0), 2L, 2L)) - matrix(c(5.0, 1.0, 1.0, 4.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(5.0, 1.0, 1.0, 4.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(5.0, 1.0, 1.0, 4.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(9.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(5.0, 1.0, 1.0, 4.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(5.0, 1.0, 1.0, 4.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(det(matrix(c(6.0, -1.0, -1.0, 5.0), 2L, 2L)), 8L)))
# CHECK-NEXT: [1] 29
print(suppressWarnings(max(abs(as.numeric(matrix(c(6.0, -1.0, -1.0, 5.0), 2L, 2L) %*% solve(matrix(c(6.0, -1.0, -1.0, 5.0), 2L, 2L), c(-1.0, 3.0))) - c(-1.0, 3.0))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(max(abs(t(chol(matrix(c(6.0, -1.0, -1.0, 5.0), 2L, 2L))) %*% chol(matrix(c(6.0, -1.0, -1.0, 5.0), 2L, 2L)) - matrix(c(6.0, -1.0, -1.0, 5.0), 2L, 2L))) < 1e-9))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(qr(matrix(c(6.0, -1.0, -1.0, 5.0), 2L, 2L))$rank))
# CHECK-NEXT: [1] 2
print(suppressWarnings(round(sum(eigen(matrix(c(6.0, -1.0, -1.0, 5.0), 2L, 2L), symmetric = TRUE)$values), 8L) == round(11.0, 8L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(round(prod(svd(matrix(c(6.0, -1.0, -1.0, 5.0), 2L, 2L))$d), 6L) == round(abs(det(matrix(c(6.0, -1.0, -1.0, 5.0), 2L, 2L))), 6L)))
# CHECK-NEXT: [1] TRUE
