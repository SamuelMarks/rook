# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 07 Combinatoric Closures, Promises, Missing & Dots Matrix
# RUN: %rook run %s

make_acc <- function(seed) { s <- seed; function(d = s * 2L) { s <<- s + d; s } }
lazy_sel <- function(take_first, a, b = a + 10L) if (take_first) a else b
miss_probe <- function(x, y = 5L, ...) c(missing(x), missing(y), ...length())
dots_sum <- function(scale = 1L, ...) scale * sum(unlist(list(...)))

print(suppressWarnings({ f <- make_acc(-20L); c(f(1L), f(), f(2L)) }))
# CHECK: [1] -19 -57 -55
print(suppressWarnings({ f <- make_acc(-20L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] -17 -51 -45
print(suppressWarnings({ f <- make_acc(-20L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] -22 -66 -70
print(suppressWarnings({ f <- make_acc(-19L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] -18 -54 -52
print(suppressWarnings({ f <- make_acc(-19L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] -16 -48 -42
print(suppressWarnings({ f <- make_acc(-19L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] -21 -63 -67
print(suppressWarnings({ f <- make_acc(-18L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] -17 -51 -49
print(suppressWarnings({ f <- make_acc(-18L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] -15 -45 -39
print(suppressWarnings({ f <- make_acc(-18L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] -20 -60 -64
print(suppressWarnings({ f <- make_acc(-17L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] -16 -48 -46
print(suppressWarnings({ f <- make_acc(-17L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] -14 -42 -36
print(suppressWarnings({ f <- make_acc(-17L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] -19 -57 -61
print(suppressWarnings({ f <- make_acc(-16L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] -15 -45 -43
print(suppressWarnings({ f <- make_acc(-16L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] -13 -39 -33
print(suppressWarnings({ f <- make_acc(-16L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] -18 -54 -58
print(suppressWarnings({ f <- make_acc(-15L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] -14 -42 -40
print(suppressWarnings({ f <- make_acc(-15L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] -12 -36 -30
print(suppressWarnings({ f <- make_acc(-15L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] -17 -51 -55
print(suppressWarnings({ f <- make_acc(-14L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] -13 -39 -37
print(suppressWarnings({ f <- make_acc(-14L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] -11 -33 -27
print(suppressWarnings({ f <- make_acc(-14L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] -16 -48 -52
print(suppressWarnings({ f <- make_acc(-13L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] -12 -36 -34
print(suppressWarnings({ f <- make_acc(-13L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] -10 -30 -24
print(suppressWarnings({ f <- make_acc(-13L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] -15 -45 -49
print(suppressWarnings({ f <- make_acc(-12L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] -11 -33 -31
print(suppressWarnings({ f <- make_acc(-12L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1]  -9 -27 -21
print(suppressWarnings({ f <- make_acc(-12L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] -14 -42 -46
print(suppressWarnings({ f <- make_acc(-11L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] -10 -30 -28
print(suppressWarnings({ f <- make_acc(-11L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1]  -8 -24 -18
print(suppressWarnings({ f <- make_acc(-11L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] -13 -39 -43
print(suppressWarnings({ f <- make_acc(-10L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1]  -9 -27 -25
print(suppressWarnings({ f <- make_acc(-10L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1]  -7 -21 -15
print(suppressWarnings({ f <- make_acc(-10L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] -12 -36 -40
print(suppressWarnings({ f <- make_acc(-9L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1]  -8 -24 -22
print(suppressWarnings({ f <- make_acc(-9L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1]  -6 -18 -12
print(suppressWarnings({ f <- make_acc(-9L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] -11 -33 -37
print(suppressWarnings({ f <- make_acc(-8L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1]  -7 -21 -19
print(suppressWarnings({ f <- make_acc(-8L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1]  -5 -15  -9
print(suppressWarnings({ f <- make_acc(-8L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] -10 -30 -34
print(suppressWarnings({ f <- make_acc(-7L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1]  -6 -18 -16
print(suppressWarnings({ f <- make_acc(-7L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1]  -4 -12  -6
print(suppressWarnings({ f <- make_acc(-7L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1]  -9 -27 -31
print(suppressWarnings({ f <- make_acc(-6L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1]  -5 -15 -13
print(suppressWarnings({ f <- make_acc(-6L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] -3 -9 -3
print(suppressWarnings({ f <- make_acc(-6L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1]  -8 -24 -28
print(suppressWarnings({ f <- make_acc(-5L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1]  -4 -12 -10
print(suppressWarnings({ f <- make_acc(-5L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] -2 -6  0
print(suppressWarnings({ f <- make_acc(-5L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1]  -7 -21 -25
print(suppressWarnings({ f <- make_acc(-4L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] -3 -9 -7
print(suppressWarnings({ f <- make_acc(-4L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] -1 -3  3
print(suppressWarnings({ f <- make_acc(-4L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1]  -6 -18 -22
print(suppressWarnings({ f <- make_acc(-3L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] -2 -6 -4
print(suppressWarnings({ f <- make_acc(-3L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] 0 0 6
print(suppressWarnings({ f <- make_acc(-3L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1]  -5 -15 -19
print(suppressWarnings({ f <- make_acc(-2L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] -1 -3 -1
print(suppressWarnings({ f <- make_acc(-2L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] 1 3 9
print(suppressWarnings({ f <- make_acc(-2L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1]  -4 -12 -16
print(suppressWarnings({ f <- make_acc(-1L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings({ f <- make_acc(-1L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1]  2  6 12
print(suppressWarnings({ f <- make_acc(-1L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1]  -3  -9 -13
print(suppressWarnings({ f <- make_acc(0L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] 1 3 5
print(suppressWarnings({ f <- make_acc(0L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1]  3  9 15
print(suppressWarnings({ f <- make_acc(0L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1]  -2  -6 -10
print(suppressWarnings({ f <- make_acc(1L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] 2 6 8
print(suppressWarnings({ f <- make_acc(1L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1]  4 12 18
print(suppressWarnings({ f <- make_acc(1L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] -1 -3 -7
print(suppressWarnings({ f <- make_acc(2L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1]  3  9 11
print(suppressWarnings({ f <- make_acc(2L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1]  5 15 21
print(suppressWarnings({ f <- make_acc(2L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1]  0  0 -4
print(suppressWarnings({ f <- make_acc(3L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1]  4 12 14
print(suppressWarnings({ f <- make_acc(3L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1]  6 18 24
print(suppressWarnings({ f <- make_acc(3L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1]  1  3 -1
print(suppressWarnings({ f <- make_acc(4L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1]  5 15 17
print(suppressWarnings({ f <- make_acc(4L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1]  7 21 27
print(suppressWarnings({ f <- make_acc(4L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] 2 6 2
print(suppressWarnings({ f <- make_acc(5L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1]  6 18 20
print(suppressWarnings({ f <- make_acc(5L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1]  8 24 30
print(suppressWarnings({ f <- make_acc(5L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] 3 9 5
print(suppressWarnings({ f <- make_acc(6L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1]  7 21 23
print(suppressWarnings({ f <- make_acc(6L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1]  9 27 33
print(suppressWarnings({ f <- make_acc(6L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1]  4 12  8
print(suppressWarnings({ f <- make_acc(7L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1]  8 24 26
print(suppressWarnings({ f <- make_acc(7L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] 10 30 36
print(suppressWarnings({ f <- make_acc(7L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1]  5 15 11
print(suppressWarnings({ f <- make_acc(8L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1]  9 27 29
print(suppressWarnings({ f <- make_acc(8L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] 11 33 39
print(suppressWarnings({ f <- make_acc(8L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1]  6 18 14
print(suppressWarnings({ f <- make_acc(9L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] 10 30 32
print(suppressWarnings({ f <- make_acc(9L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] 12 36 42
print(suppressWarnings({ f <- make_acc(9L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1]  7 21 17
print(suppressWarnings({ f <- make_acc(10L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] 11 33 35
print(suppressWarnings({ f <- make_acc(10L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] 13 39 45
print(suppressWarnings({ f <- make_acc(10L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1]  8 24 20
print(suppressWarnings({ f <- make_acc(11L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] 12 36 38
print(suppressWarnings({ f <- make_acc(11L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] 14 42 48
print(suppressWarnings({ f <- make_acc(11L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1]  9 27 23
print(suppressWarnings({ f <- make_acc(12L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] 13 39 41
print(suppressWarnings({ f <- make_acc(12L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] 15 45 51
print(suppressWarnings({ f <- make_acc(12L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] 10 30 26
print(suppressWarnings({ f <- make_acc(13L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] 14 42 44
print(suppressWarnings({ f <- make_acc(13L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] 16 48 54
print(suppressWarnings({ f <- make_acc(13L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] 11 33 29
print(suppressWarnings({ f <- make_acc(14L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] 15 45 47
print(suppressWarnings({ f <- make_acc(14L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] 17 51 57
print(suppressWarnings({ f <- make_acc(14L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] 12 36 32
print(suppressWarnings({ f <- make_acc(15L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] 16 48 50
print(suppressWarnings({ f <- make_acc(15L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] 18 54 60
print(suppressWarnings({ f <- make_acc(15L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] 13 39 35
print(suppressWarnings({ f <- make_acc(16L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] 17 51 53
print(suppressWarnings({ f <- make_acc(16L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] 19 57 63
print(suppressWarnings({ f <- make_acc(16L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] 14 42 38
print(suppressWarnings({ f <- make_acc(17L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] 18 54 56
print(suppressWarnings({ f <- make_acc(17L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] 20 60 66
print(suppressWarnings({ f <- make_acc(17L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] 15 45 41
print(suppressWarnings({ f <- make_acc(18L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] 19 57 59
print(suppressWarnings({ f <- make_acc(18L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] 21 63 69
print(suppressWarnings({ f <- make_acc(18L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] 16 48 44
print(suppressWarnings({ f <- make_acc(19L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] 20 60 62
print(suppressWarnings({ f <- make_acc(19L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] 22 66 72
print(suppressWarnings({ f <- make_acc(19L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] 17 51 47
print(suppressWarnings({ f <- make_acc(20L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] 21 63 65
print(suppressWarnings({ f <- make_acc(20L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] 23 69 75
print(suppressWarnings({ f <- make_acc(20L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] 18 54 50
print(suppressWarnings({ f <- make_acc(21L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] 22 66 68
print(suppressWarnings({ f <- make_acc(21L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] 24 72 78
print(suppressWarnings({ f <- make_acc(21L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] 19 57 53
print(suppressWarnings({ f <- make_acc(22L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] 23 69 71
print(suppressWarnings({ f <- make_acc(22L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] 25 75 81
print(suppressWarnings({ f <- make_acc(22L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] 20 60 56
print(suppressWarnings({ f <- make_acc(23L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] 24 72 74
print(suppressWarnings({ f <- make_acc(23L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] 26 78 84
print(suppressWarnings({ f <- make_acc(23L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] 21 63 59
print(suppressWarnings({ f <- make_acc(24L); c(f(1L), f(), f(2L)) }))
# CHECK-NEXT: [1] 25 75 77
print(suppressWarnings({ f <- make_acc(24L); c(f(3L), f(), f(6L)) }))
# CHECK-NEXT: [1] 27 81 87
print(suppressWarnings({ f <- make_acc(24L); c(f(-2L), f(), f(-4L)) }))
# CHECK-NEXT: [1] 22 66 62
print(suppressWarnings(lazy_sel(TRUE, -30L, stop("unused"))))
# CHECK-NEXT: [1] -30
print(suppressWarnings(lazy_sel(TRUE, -30L)))
# CHECK-NEXT: [1] -30
print(suppressWarnings(lazy_sel(TRUE, -29L, stop("unused"))))
# CHECK-NEXT: [1] -29
print(suppressWarnings(lazy_sel(TRUE, -29L)))
# CHECK-NEXT: [1] -29
print(suppressWarnings(lazy_sel(TRUE, -28L, stop("unused"))))
# CHECK-NEXT: [1] -28
print(suppressWarnings(lazy_sel(TRUE, -28L)))
# CHECK-NEXT: [1] -28
print(suppressWarnings(lazy_sel(TRUE, -27L, stop("unused"))))
# CHECK-NEXT: [1] -27
print(suppressWarnings(lazy_sel(TRUE, -27L)))
# CHECK-NEXT: [1] -27
print(suppressWarnings(lazy_sel(TRUE, -26L, stop("unused"))))
# CHECK-NEXT: [1] -26
print(suppressWarnings(lazy_sel(TRUE, -26L)))
# CHECK-NEXT: [1] -26
print(suppressWarnings(lazy_sel(TRUE, -25L, stop("unused"))))
# CHECK-NEXT: [1] -25
print(suppressWarnings(lazy_sel(TRUE, -25L)))
# CHECK-NEXT: [1] -25
print(suppressWarnings(lazy_sel(TRUE, -24L, stop("unused"))))
# CHECK-NEXT: [1] -24
print(suppressWarnings(lazy_sel(TRUE, -24L)))
# CHECK-NEXT: [1] -24
print(suppressWarnings(lazy_sel(TRUE, -23L, stop("unused"))))
# CHECK-NEXT: [1] -23
print(suppressWarnings(lazy_sel(TRUE, -23L)))
# CHECK-NEXT: [1] -23
print(suppressWarnings(lazy_sel(TRUE, -22L, stop("unused"))))
# CHECK-NEXT: [1] -22
print(suppressWarnings(lazy_sel(TRUE, -22L)))
# CHECK-NEXT: [1] -22
print(suppressWarnings(lazy_sel(TRUE, -21L, stop("unused"))))
# CHECK-NEXT: [1] -21
print(suppressWarnings(lazy_sel(TRUE, -21L)))
# CHECK-NEXT: [1] -21
print(suppressWarnings(lazy_sel(TRUE, -20L, stop("unused"))))
# CHECK-NEXT: [1] -20
print(suppressWarnings(lazy_sel(TRUE, -20L)))
# CHECK-NEXT: [1] -20
print(suppressWarnings(lazy_sel(TRUE, -19L, stop("unused"))))
# CHECK-NEXT: [1] -19
print(suppressWarnings(lazy_sel(TRUE, -19L)))
# CHECK-NEXT: [1] -19
print(suppressWarnings(lazy_sel(TRUE, -18L, stop("unused"))))
# CHECK-NEXT: [1] -18
print(suppressWarnings(lazy_sel(TRUE, -18L)))
# CHECK-NEXT: [1] -18
print(suppressWarnings(lazy_sel(TRUE, -17L, stop("unused"))))
# CHECK-NEXT: [1] -17
print(suppressWarnings(lazy_sel(TRUE, -17L)))
# CHECK-NEXT: [1] -17
print(suppressWarnings(lazy_sel(TRUE, -16L, stop("unused"))))
# CHECK-NEXT: [1] -16
print(suppressWarnings(lazy_sel(TRUE, -16L)))
# CHECK-NEXT: [1] -16
print(suppressWarnings(lazy_sel(TRUE, -15L, stop("unused"))))
# CHECK-NEXT: [1] -15
print(suppressWarnings(lazy_sel(TRUE, -15L)))
# CHECK-NEXT: [1] -15
print(suppressWarnings(lazy_sel(TRUE, -14L, stop("unused"))))
# CHECK-NEXT: [1] -14
print(suppressWarnings(lazy_sel(TRUE, -14L)))
# CHECK-NEXT: [1] -14
print(suppressWarnings(lazy_sel(TRUE, -13L, stop("unused"))))
# CHECK-NEXT: [1] -13
print(suppressWarnings(lazy_sel(TRUE, -13L)))
# CHECK-NEXT: [1] -13
print(suppressWarnings(lazy_sel(TRUE, -12L, stop("unused"))))
# CHECK-NEXT: [1] -12
print(suppressWarnings(lazy_sel(TRUE, -12L)))
# CHECK-NEXT: [1] -12
print(suppressWarnings(lazy_sel(TRUE, -11L, stop("unused"))))
# CHECK-NEXT: [1] -11
print(suppressWarnings(lazy_sel(TRUE, -11L)))
# CHECK-NEXT: [1] -11
print(suppressWarnings(lazy_sel(TRUE, -10L, stop("unused"))))
# CHECK-NEXT: [1] -10
print(suppressWarnings(lazy_sel(TRUE, -10L)))
# CHECK-NEXT: [1] -10
print(suppressWarnings(lazy_sel(TRUE, -9L, stop("unused"))))
# CHECK-NEXT: [1] -9
print(suppressWarnings(lazy_sel(TRUE, -9L)))
# CHECK-NEXT: [1] -9
print(suppressWarnings(lazy_sel(TRUE, -8L, stop("unused"))))
# CHECK-NEXT: [1] -8
print(suppressWarnings(lazy_sel(TRUE, -8L)))
# CHECK-NEXT: [1] -8
print(suppressWarnings(lazy_sel(TRUE, -7L, stop("unused"))))
# CHECK-NEXT: [1] -7
print(suppressWarnings(lazy_sel(TRUE, -7L)))
# CHECK-NEXT: [1] -7
print(suppressWarnings(lazy_sel(TRUE, -6L, stop("unused"))))
# CHECK-NEXT: [1] -6
print(suppressWarnings(lazy_sel(TRUE, -6L)))
# CHECK-NEXT: [1] -6
print(suppressWarnings(lazy_sel(TRUE, -5L, stop("unused"))))
# CHECK-NEXT: [1] -5
print(suppressWarnings(lazy_sel(TRUE, -5L)))
# CHECK-NEXT: [1] -5
print(suppressWarnings(lazy_sel(TRUE, -4L, stop("unused"))))
# CHECK-NEXT: [1] -4
print(suppressWarnings(lazy_sel(TRUE, -4L)))
# CHECK-NEXT: [1] -4
print(suppressWarnings(lazy_sel(TRUE, -3L, stop("unused"))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(lazy_sel(TRUE, -3L)))
# CHECK-NEXT: [1] -3
print(suppressWarnings(lazy_sel(TRUE, -2L, stop("unused"))))
# CHECK-NEXT: [1] -2
print(suppressWarnings(lazy_sel(TRUE, -2L)))
# CHECK-NEXT: [1] -2
print(suppressWarnings(lazy_sel(TRUE, -1L, stop("unused"))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(lazy_sel(TRUE, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(lazy_sel(TRUE, 0L, stop("unused"))))
# CHECK-NEXT: [1] 0
print(suppressWarnings(lazy_sel(TRUE, 0L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings(lazy_sel(TRUE, 1L, stop("unused"))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(lazy_sel(TRUE, 1L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(lazy_sel(TRUE, 2L, stop("unused"))))
# CHECK-NEXT: [1] 2
print(suppressWarnings(lazy_sel(TRUE, 2L)))
# CHECK-NEXT: [1] 2
print(suppressWarnings(lazy_sel(TRUE, 3L, stop("unused"))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(lazy_sel(TRUE, 3L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(lazy_sel(TRUE, 4L, stop("unused"))))
# CHECK-NEXT: [1] 4
print(suppressWarnings(lazy_sel(TRUE, 4L)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(lazy_sel(TRUE, 5L, stop("unused"))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(lazy_sel(TRUE, 5L)))
# CHECK-NEXT: [1] 5
print(suppressWarnings(lazy_sel(TRUE, 6L, stop("unused"))))
# CHECK-NEXT: [1] 6
print(suppressWarnings(lazy_sel(TRUE, 6L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(lazy_sel(TRUE, 7L, stop("unused"))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(lazy_sel(TRUE, 7L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings(lazy_sel(TRUE, 8L, stop("unused"))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(lazy_sel(TRUE, 8L)))
# CHECK-NEXT: [1] 8
print(suppressWarnings(lazy_sel(TRUE, 9L, stop("unused"))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(lazy_sel(TRUE, 9L)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(lazy_sel(TRUE, 10L, stop("unused"))))
# CHECK-NEXT: [1] 10
print(suppressWarnings(lazy_sel(TRUE, 10L)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(lazy_sel(TRUE, 11L, stop("unused"))))
# CHECK-NEXT: [1] 11
print(suppressWarnings(lazy_sel(TRUE, 11L)))
# CHECK-NEXT: [1] 11
print(suppressWarnings(lazy_sel(TRUE, 12L, stop("unused"))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(lazy_sel(TRUE, 12L)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(lazy_sel(TRUE, 13L, stop("unused"))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(lazy_sel(TRUE, 13L)))
# CHECK-NEXT: [1] 13
print(suppressWarnings(lazy_sel(TRUE, 14L, stop("unused"))))
# CHECK-NEXT: [1] 14
print(suppressWarnings(lazy_sel(TRUE, 14L)))
# CHECK-NEXT: [1] 14
print(suppressWarnings(lazy_sel(TRUE, 15L, stop("unused"))))
# CHECK-NEXT: [1] 15
print(suppressWarnings(lazy_sel(TRUE, 15L)))
# CHECK-NEXT: [1] 15
print(suppressWarnings(lazy_sel(TRUE, 16L, stop("unused"))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(lazy_sel(TRUE, 16L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(lazy_sel(TRUE, 17L, stop("unused"))))
# CHECK-NEXT: [1] 17
print(suppressWarnings(lazy_sel(TRUE, 17L)))
# CHECK-NEXT: [1] 17
print(suppressWarnings(lazy_sel(TRUE, 18L, stop("unused"))))
# CHECK-NEXT: [1] 18
print(suppressWarnings(lazy_sel(TRUE, 18L)))
# CHECK-NEXT: [1] 18
print(suppressWarnings(lazy_sel(TRUE, 19L, stop("unused"))))
# CHECK-NEXT: [1] 19
print(suppressWarnings(lazy_sel(TRUE, 19L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(lazy_sel(TRUE, 20L, stop("unused"))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(lazy_sel(TRUE, 20L)))
# CHECK-NEXT: [1] 20
print(suppressWarnings(lazy_sel(TRUE, 21L, stop("unused"))))
# CHECK-NEXT: [1] 21
print(suppressWarnings(lazy_sel(TRUE, 21L)))
# CHECK-NEXT: [1] 21
print(suppressWarnings(lazy_sel(TRUE, 22L, stop("unused"))))
# CHECK-NEXT: [1] 22
print(suppressWarnings(lazy_sel(TRUE, 22L)))
# CHECK-NEXT: [1] 22
print(suppressWarnings(lazy_sel(TRUE, 23L, stop("unused"))))
# CHECK-NEXT: [1] 23
print(suppressWarnings(lazy_sel(TRUE, 23L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(lazy_sel(TRUE, 24L, stop("unused"))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(lazy_sel(TRUE, 24L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(lazy_sel(TRUE, 25L, stop("unused"))))
# CHECK-NEXT: [1] 25
print(suppressWarnings(lazy_sel(TRUE, 25L)))
# CHECK-NEXT: [1] 25
print(suppressWarnings(lazy_sel(TRUE, 26L, stop("unused"))))
# CHECK-NEXT: [1] 26
print(suppressWarnings(lazy_sel(TRUE, 26L)))
# CHECK-NEXT: [1] 26
print(suppressWarnings(lazy_sel(TRUE, 27L, stop("unused"))))
# CHECK-NEXT: [1] 27
print(suppressWarnings(lazy_sel(TRUE, 27L)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(lazy_sel(TRUE, 28L, stop("unused"))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(lazy_sel(TRUE, 28L)))
# CHECK-NEXT: [1] 28
print(suppressWarnings(lazy_sel(TRUE, 29L, stop("unused"))))
# CHECK-NEXT: [1] 29
print(suppressWarnings(lazy_sel(TRUE, 29L)))
# CHECK-NEXT: [1] 29
print(suppressWarnings(lazy_sel(TRUE, 30L, stop("unused"))))
# CHECK-NEXT: [1] 30
print(suppressWarnings(lazy_sel(TRUE, 30L)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(lazy_sel(TRUE, 31L, stop("unused"))))
# CHECK-NEXT: [1] 31
print(suppressWarnings(lazy_sel(TRUE, 31L)))
# CHECK-NEXT: [1] 31
print(suppressWarnings(lazy_sel(TRUE, 32L, stop("unused"))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(lazy_sel(TRUE, 32L)))
# CHECK-NEXT: [1] 32
print(suppressWarnings(lazy_sel(TRUE, 33L, stop("unused"))))
# CHECK-NEXT: [1] 33
print(suppressWarnings(lazy_sel(TRUE, 33L)))
# CHECK-NEXT: [1] 33
print(suppressWarnings(lazy_sel(TRUE, 34L, stop("unused"))))
# CHECK-NEXT: [1] 34
print(suppressWarnings(lazy_sel(TRUE, 34L)))
# CHECK-NEXT: [1] 34
print(suppressWarnings(lazy_sel(FALSE, -30L, -90L)))
# CHECK-NEXT: [1] -90
print(suppressWarnings(lazy_sel(FALSE, -30L)))
# CHECK-NEXT: [1] -20
print(suppressWarnings(lazy_sel(FALSE, -29L, -87L)))
# CHECK-NEXT: [1] -87
print(suppressWarnings(lazy_sel(FALSE, -29L)))
# CHECK-NEXT: [1] -19
print(suppressWarnings(lazy_sel(FALSE, -28L, -84L)))
# CHECK-NEXT: [1] -84
print(suppressWarnings(lazy_sel(FALSE, -28L)))
# CHECK-NEXT: [1] -18
print(suppressWarnings(lazy_sel(FALSE, -27L, -81L)))
# CHECK-NEXT: [1] -81
print(suppressWarnings(lazy_sel(FALSE, -27L)))
# CHECK-NEXT: [1] -17
print(suppressWarnings(lazy_sel(FALSE, -26L, -78L)))
# CHECK-NEXT: [1] -78
print(suppressWarnings(lazy_sel(FALSE, -26L)))
# CHECK-NEXT: [1] -16
print(suppressWarnings(lazy_sel(FALSE, -25L, -75L)))
# CHECK-NEXT: [1] -75
print(suppressWarnings(lazy_sel(FALSE, -25L)))
# CHECK-NEXT: [1] -15
print(suppressWarnings(lazy_sel(FALSE, -24L, -72L)))
# CHECK-NEXT: [1] -72
print(suppressWarnings(lazy_sel(FALSE, -24L)))
# CHECK-NEXT: [1] -14
print(suppressWarnings(lazy_sel(FALSE, -23L, -69L)))
# CHECK-NEXT: [1] -69
print(suppressWarnings(lazy_sel(FALSE, -23L)))
# CHECK-NEXT: [1] -13
print(suppressWarnings(lazy_sel(FALSE, -22L, -66L)))
# CHECK-NEXT: [1] -66
print(suppressWarnings(lazy_sel(FALSE, -22L)))
# CHECK-NEXT: [1] -12
print(suppressWarnings(lazy_sel(FALSE, -21L, -63L)))
# CHECK-NEXT: [1] -63
print(suppressWarnings(lazy_sel(FALSE, -21L)))
# CHECK-NEXT: [1] -11
print(suppressWarnings(lazy_sel(FALSE, -20L, -60L)))
# CHECK-NEXT: [1] -60
print(suppressWarnings(lazy_sel(FALSE, -20L)))
# CHECK-NEXT: [1] -10
print(suppressWarnings(lazy_sel(FALSE, -19L, -57L)))
# CHECK-NEXT: [1] -57
print(suppressWarnings(lazy_sel(FALSE, -19L)))
# CHECK-NEXT: [1] -9
print(suppressWarnings(lazy_sel(FALSE, -18L, -54L)))
# CHECK-NEXT: [1] -54
print(suppressWarnings(lazy_sel(FALSE, -18L)))
# CHECK-NEXT: [1] -8
print(suppressWarnings(lazy_sel(FALSE, -17L, -51L)))
# CHECK-NEXT: [1] -51
print(suppressWarnings(lazy_sel(FALSE, -17L)))
# CHECK-NEXT: [1] -7
print(suppressWarnings(lazy_sel(FALSE, -16L, -48L)))
# CHECK-NEXT: [1] -48
print(suppressWarnings(lazy_sel(FALSE, -16L)))
# CHECK-NEXT: [1] -6
print(suppressWarnings(lazy_sel(FALSE, -15L, -45L)))
# CHECK-NEXT: [1] -45
print(suppressWarnings(lazy_sel(FALSE, -15L)))
# CHECK-NEXT: [1] -5
print(suppressWarnings(lazy_sel(FALSE, -14L, -42L)))
# CHECK-NEXT: [1] -42
print(suppressWarnings(lazy_sel(FALSE, -14L)))
# CHECK-NEXT: [1] -4
print(suppressWarnings(lazy_sel(FALSE, -13L, -39L)))
# CHECK-NEXT: [1] -39
print(suppressWarnings(lazy_sel(FALSE, -13L)))
# CHECK-NEXT: [1] -3
print(suppressWarnings(lazy_sel(FALSE, -12L, -36L)))
# CHECK-NEXT: [1] -36
print(suppressWarnings(lazy_sel(FALSE, -12L)))
# CHECK-NEXT: [1] -2
print(suppressWarnings(lazy_sel(FALSE, -11L, -33L)))
# CHECK-NEXT: [1] -33
print(suppressWarnings(lazy_sel(FALSE, -11L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(lazy_sel(FALSE, -10L, -30L)))
# CHECK-NEXT: [1] -30
print(suppressWarnings(lazy_sel(FALSE, -10L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings(lazy_sel(FALSE, -9L, -27L)))
# CHECK-NEXT: [1] -27
print(suppressWarnings(lazy_sel(FALSE, -9L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(lazy_sel(FALSE, -8L, -24L)))
# CHECK-NEXT: [1] -24
print(suppressWarnings(lazy_sel(FALSE, -8L)))
# CHECK-NEXT: [1] 2
print(suppressWarnings(lazy_sel(FALSE, -7L, -21L)))
# CHECK-NEXT: [1] -21
print(suppressWarnings(lazy_sel(FALSE, -7L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(lazy_sel(FALSE, -6L, -18L)))
# CHECK-NEXT: [1] -18
print(suppressWarnings(lazy_sel(FALSE, -6L)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(lazy_sel(FALSE, -5L, -15L)))
# CHECK-NEXT: [1] -15
print(suppressWarnings(lazy_sel(FALSE, -5L)))
# CHECK-NEXT: [1] 5
print(suppressWarnings(lazy_sel(FALSE, -4L, -12L)))
# CHECK-NEXT: [1] -12
print(suppressWarnings(lazy_sel(FALSE, -4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(lazy_sel(FALSE, -3L, -9L)))
# CHECK-NEXT: [1] -9
print(suppressWarnings(lazy_sel(FALSE, -3L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings(lazy_sel(FALSE, -2L, -6L)))
# CHECK-NEXT: [1] -6
print(suppressWarnings(lazy_sel(FALSE, -2L)))
# CHECK-NEXT: [1] 8
print(suppressWarnings(lazy_sel(FALSE, -1L, -3L)))
# CHECK-NEXT: [1] -3
print(suppressWarnings(lazy_sel(FALSE, -1L)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(lazy_sel(FALSE, 0L, 0L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings(lazy_sel(FALSE, 0L)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(lazy_sel(FALSE, 1L, 3L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(lazy_sel(FALSE, 1L)))
# CHECK-NEXT: [1] 11
print(suppressWarnings(lazy_sel(FALSE, 2L, 6L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(lazy_sel(FALSE, 2L)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(lazy_sel(FALSE, 3L, 9L)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(lazy_sel(FALSE, 3L)))
# CHECK-NEXT: [1] 13
print(suppressWarnings(lazy_sel(FALSE, 4L, 12L)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(lazy_sel(FALSE, 4L)))
# CHECK-NEXT: [1] 14
print(suppressWarnings(lazy_sel(FALSE, 5L, 15L)))
# CHECK-NEXT: [1] 15
print(suppressWarnings(lazy_sel(FALSE, 5L)))
# CHECK-NEXT: [1] 15
print(suppressWarnings(lazy_sel(FALSE, 6L, 18L)))
# CHECK-NEXT: [1] 18
print(suppressWarnings(lazy_sel(FALSE, 6L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(lazy_sel(FALSE, 7L, 21L)))
# CHECK-NEXT: [1] 21
print(suppressWarnings(lazy_sel(FALSE, 7L)))
# CHECK-NEXT: [1] 17
print(suppressWarnings(lazy_sel(FALSE, 8L, 24L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(lazy_sel(FALSE, 8L)))
# CHECK-NEXT: [1] 18
print(suppressWarnings(lazy_sel(FALSE, 9L, 27L)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(lazy_sel(FALSE, 9L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(lazy_sel(FALSE, 10L, 30L)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(lazy_sel(FALSE, 10L)))
# CHECK-NEXT: [1] 20
print(suppressWarnings(lazy_sel(FALSE, 11L, 33L)))
# CHECK-NEXT: [1] 33
print(suppressWarnings(lazy_sel(FALSE, 11L)))
# CHECK-NEXT: [1] 21
print(suppressWarnings(lazy_sel(FALSE, 12L, 36L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(lazy_sel(FALSE, 12L)))
# CHECK-NEXT: [1] 22
print(suppressWarnings(lazy_sel(FALSE, 13L, 39L)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(lazy_sel(FALSE, 13L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(lazy_sel(FALSE, 14L, 42L)))
# CHECK-NEXT: [1] 42
print(suppressWarnings(lazy_sel(FALSE, 14L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(lazy_sel(FALSE, 15L, 45L)))
# CHECK-NEXT: [1] 45
print(suppressWarnings(lazy_sel(FALSE, 15L)))
# CHECK-NEXT: [1] 25
print(suppressWarnings(lazy_sel(FALSE, 16L, 48L)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(lazy_sel(FALSE, 16L)))
# CHECK-NEXT: [1] 26
print(suppressWarnings(lazy_sel(FALSE, 17L, 51L)))
# CHECK-NEXT: [1] 51
print(suppressWarnings(lazy_sel(FALSE, 17L)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(lazy_sel(FALSE, 18L, 54L)))
# CHECK-NEXT: [1] 54
print(suppressWarnings(lazy_sel(FALSE, 18L)))
# CHECK-NEXT: [1] 28
print(suppressWarnings(lazy_sel(FALSE, 19L, 57L)))
# CHECK-NEXT: [1] 57
print(suppressWarnings(lazy_sel(FALSE, 19L)))
# CHECK-NEXT: [1] 29
print(suppressWarnings(lazy_sel(FALSE, 20L, 60L)))
# CHECK-NEXT: [1] 60
print(suppressWarnings(lazy_sel(FALSE, 20L)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(lazy_sel(FALSE, 21L, 63L)))
# CHECK-NEXT: [1] 63
print(suppressWarnings(lazy_sel(FALSE, 21L)))
# CHECK-NEXT: [1] 31
print(suppressWarnings(lazy_sel(FALSE, 22L, 66L)))
# CHECK-NEXT: [1] 66
print(suppressWarnings(lazy_sel(FALSE, 22L)))
# CHECK-NEXT: [1] 32
print(suppressWarnings(lazy_sel(FALSE, 23L, 69L)))
# CHECK-NEXT: [1] 69
print(suppressWarnings(lazy_sel(FALSE, 23L)))
# CHECK-NEXT: [1] 33
print(suppressWarnings(lazy_sel(FALSE, 24L, 72L)))
# CHECK-NEXT: [1] 72
print(suppressWarnings(lazy_sel(FALSE, 24L)))
# CHECK-NEXT: [1] 34
print(suppressWarnings(lazy_sel(FALSE, 25L, 75L)))
# CHECK-NEXT: [1] 75
print(suppressWarnings(lazy_sel(FALSE, 25L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(lazy_sel(FALSE, 26L, 78L)))
# CHECK-NEXT: [1] 78
print(suppressWarnings(lazy_sel(FALSE, 26L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(lazy_sel(FALSE, 27L, 81L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(lazy_sel(FALSE, 27L)))
# CHECK-NEXT: [1] 37
print(suppressWarnings(lazy_sel(FALSE, 28L, 84L)))
# CHECK-NEXT: [1] 84
print(suppressWarnings(lazy_sel(FALSE, 28L)))
# CHECK-NEXT: [1] 38
print(suppressWarnings(lazy_sel(FALSE, 29L, 87L)))
# CHECK-NEXT: [1] 87
print(suppressWarnings(lazy_sel(FALSE, 29L)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(lazy_sel(FALSE, 30L, 90L)))
# CHECK-NEXT: [1] 90
print(suppressWarnings(lazy_sel(FALSE, 30L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(lazy_sel(FALSE, 31L, 93L)))
# CHECK-NEXT: [1] 93
print(suppressWarnings(lazy_sel(FALSE, 31L)))
# CHECK-NEXT: [1] 41
print(suppressWarnings(lazy_sel(FALSE, 32L, 96L)))
# CHECK-NEXT: [1] 96
print(suppressWarnings(lazy_sel(FALSE, 32L)))
# CHECK-NEXT: [1] 42
print(suppressWarnings(lazy_sel(FALSE, 33L, 99L)))
# CHECK-NEXT: [1] 99
print(suppressWarnings(lazy_sel(FALSE, 33L)))
# CHECK-NEXT: [1] 43
print(suppressWarnings(lazy_sel(FALSE, 34L, 102L)))
# CHECK-NEXT: [1] 102
print(suppressWarnings(lazy_sel(FALSE, 34L)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(miss_probe(1L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 1L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(1L, 2L, 3L, 4L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 1L, -1L, 2L)))
# CHECK-NEXT: [1] 4
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(1L, 10L, 100L)))
# CHECK-NEXT: [1]  3  1 10
print(suppressWarnings(miss_probe(2L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 2L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(2L, 3L, 4L, 5L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 2L, -2L, 4L)))
# CHECK-NEXT: [1] 12
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(2L, 20L, 200L)))
# CHECK-NEXT: [1]  3  2 20
print(suppressWarnings(miss_probe(3L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 3L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(3L, 4L, 5L, 6L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 3L, -3L, 6L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(3L, 30L, 300L)))
# CHECK-NEXT: [1]  3  3 30
print(suppressWarnings(miss_probe(4L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 4L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(4L, 5L, 6L, 7L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 4L, -4L, 8L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(4L, 40L, 400L)))
# CHECK-NEXT: [1]  3  4 40
print(suppressWarnings(miss_probe(5L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 5L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(5L, 6L, 7L, 8L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 5L, -5L, 10L)))
# CHECK-NEXT: [1] 10
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(5L, 50L, 500L)))
# CHECK-NEXT: [1]  3  5 50
print(suppressWarnings(miss_probe(6L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 6L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(6L, 7L, 8L, 9L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 6L, -6L, 1L)))
# CHECK-NEXT: [1] 2
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(6L, 60L, 600L)))
# CHECK-NEXT: [1]  3  6 60
print(suppressWarnings(miss_probe(7L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 7L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(7L, 8L, 9L, 10L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 7L, -0L, 3L)))
# CHECK-NEXT: [1] 30
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(7L, 70L, 700L)))
# CHECK-NEXT: [1]  3  7 70
print(suppressWarnings(miss_probe(8L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 8L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(8L, 9L, 10L, 11L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 8L, -1L, 5L)))
# CHECK-NEXT: [1] 48
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(8L, 80L, 800L)))
# CHECK-NEXT: [1]  3  8 80
print(suppressWarnings(miss_probe(9L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 9L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(9L, 10L, 11L, 12L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 9L, -2L, 7L)))
# CHECK-NEXT: [1] 70
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(9L, 90L, 900L)))
# CHECK-NEXT: [1]  3  9 90
print(suppressWarnings(miss_probe(10L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 10L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(10L, 11L, 12L, 13L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 10L, -3L, 9L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(10L, 100L, 1000L)))
# CHECK-NEXT: [1]   3  10 100
print(suppressWarnings(miss_probe(11L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 11L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(11L, 12L, 13L, 14L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 11L, -4L, 0L)))
# CHECK-NEXT: [1] 14
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(11L, 110L, 1100L)))
# CHECK-NEXT: [1]   3  11 110
print(suppressWarnings(miss_probe(12L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 12L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(12L, 13L, 14L, 15L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 12L, -5L, 2L)))
# CHECK-NEXT: [1] 27
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(12L, 120L, 1200L)))
# CHECK-NEXT: [1]   3  12 120
print(suppressWarnings(miss_probe(13L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 13L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(13L, 14L, 15L, 16L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 13L, -6L, 4L)))
# CHECK-NEXT: [1] 44
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(13L, 130L, 1300L)))
# CHECK-NEXT: [1]   3  13 130
print(suppressWarnings(miss_probe(14L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 14L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(14L, 15L, 16L, 17L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 14L, -0L, 6L)))
# CHECK-NEXT: [1] 100
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(14L, 140L, 1400L)))
# CHECK-NEXT: [1]   3  14 140
print(suppressWarnings(miss_probe(15L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 15L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(15L, 16L, 17L, 18L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 15L, -1L, 8L)))
# CHECK-NEXT: [1] 22
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(15L, 150L, 1500L)))
# CHECK-NEXT: [1]   3  15 150
print(suppressWarnings(miss_probe(16L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 16L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(16L, 17L, 18L, 19L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 16L, -2L, 10L)))
# CHECK-NEXT: [1] 48
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(16L, 160L, 1600L)))
# CHECK-NEXT: [1]   3  16 160
print(suppressWarnings(miss_probe(17L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 17L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(17L, 18L, 19L, 20L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 17L, -3L, 1L)))
# CHECK-NEXT: [1] 45
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(17L, 170L, 1700L)))
# CHECK-NEXT: [1]   3  17 170
print(suppressWarnings(miss_probe(18L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 18L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(18L, 19L, 20L, 21L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 18L, -4L, 3L)))
# CHECK-NEXT: [1] 68
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(18L, 180L, 1800L)))
# CHECK-NEXT: [1]   3  18 180
print(suppressWarnings(miss_probe(19L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 19L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(19L, 20L, 21L, 22L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 19L, -5L, 5L)))
# CHECK-NEXT: [1] 95
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(19L, 190L, 1900L)))
# CHECK-NEXT: [1]   3  19 190
print(suppressWarnings(miss_probe(20L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 20L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(20L, 21L, 22L, 23L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 20L, -6L, 7L)))
# CHECK-NEXT: [1] 21
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(20L, 200L, 2000L)))
# CHECK-NEXT: [1]   3  20 200
print(suppressWarnings(miss_probe(21L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 21L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(21L, 22L, 23L, 24L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 21L, -0L, 9L)))
# CHECK-NEXT: [1] 60
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(21L, 210L, 2100L)))
# CHECK-NEXT: [1]   3  21 210
print(suppressWarnings(miss_probe(22L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 22L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(22L, 23L, 24L, 25L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 22L, -1L, 0L)))
# CHECK-NEXT: [1] 63
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(22L, 220L, 2200L)))
# CHECK-NEXT: [1]   3  22 220
print(suppressWarnings(miss_probe(23L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 23L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(23L, 24L, 25L, 26L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 23L, -2L, 2L)))
# CHECK-NEXT: [1] 92
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(23L, 230L, 2300L)))
# CHECK-NEXT: [1]   3  23 230
print(suppressWarnings(miss_probe(24L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 24L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(24L, 25L, 26L, 27L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 24L, -3L, 4L)))
# CHECK-NEXT: [1] 125
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(24L, 240L, 2400L)))
# CHECK-NEXT: [1]   3  24 240
print(suppressWarnings(miss_probe(25L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 25L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(25L, 26L, 27L, 28L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 25L, -4L, 6L)))
# CHECK-NEXT: [1] 27
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(25L, 250L, 2500L)))
# CHECK-NEXT: [1]   3  25 250
print(suppressWarnings(miss_probe(26L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 26L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(26L, 27L, 28L, 29L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 26L, -5L, 8L)))
# CHECK-NEXT: [1] 58
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(26L, 260L, 2600L)))
# CHECK-NEXT: [1]   3  26 260
print(suppressWarnings(miss_probe(27L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 27L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(27L, 28L, 29L, 30L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 27L, -6L, 10L)))
# CHECK-NEXT: [1] 93
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(27L, 270L, 2700L)))
# CHECK-NEXT: [1]   3  27 270
print(suppressWarnings(miss_probe(28L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 28L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(28L, 29L, 30L, 31L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 28L, -0L, 1L)))
# CHECK-NEXT: [1] 116
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(28L, 280L, 2800L)))
# CHECK-NEXT: [1]   3  28 280
print(suppressWarnings(miss_probe(29L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 29L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(29L, 30L, 31L, 32L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 29L, -1L, 3L)))
# CHECK-NEXT: [1] 155
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(29L, 290L, 2900L)))
# CHECK-NEXT: [1]   3  29 290
print(suppressWarnings(miss_probe(30L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 30L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(30L, 31L, 32L, 33L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 30L, -2L, 5L)))
# CHECK-NEXT: [1] 33
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(30L, 300L, 3000L)))
# CHECK-NEXT: [1]   3  30 300
print(suppressWarnings(miss_probe(31L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 31L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(31L, 32L, 33L, 34L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 31L, -3L, 7L)))
# CHECK-NEXT: [1] 70
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(31L, 310L, 3100L)))
# CHECK-NEXT: [1]   3  31 310
print(suppressWarnings(miss_probe(32L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 32L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(32L, 33L, 34L, 35L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 32L, -4L, 9L)))
# CHECK-NEXT: [1] 111
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(32L, 320L, 3200L)))
# CHECK-NEXT: [1]   3  32 320
print(suppressWarnings(miss_probe(33L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 33L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(33L, 34L, 35L, 36L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 33L, -5L, 0L)))
# CHECK-NEXT: [1] 112
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(33L, 330L, 3300L)))
# CHECK-NEXT: [1]   3  33 330
print(suppressWarnings(miss_probe(34L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 34L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(34L, 35L, 36L, 37L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 34L, -6L, 2L)))
# CHECK-NEXT: [1] 150
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(34L, 340L, 3400L)))
# CHECK-NEXT: [1]   3  34 340
print(suppressWarnings(miss_probe(35L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 35L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(35L, 36L, 37L, 38L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 35L, -0L, 4L)))
# CHECK-NEXT: [1] 39
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(35L, 350L, 3500L)))
# CHECK-NEXT: [1]   3  35 350
print(suppressWarnings(miss_probe(36L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 36L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(36L, 37L, 38L, 39L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 36L, -1L, 6L)))
# CHECK-NEXT: [1] 82
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(36L, 360L, 3600L)))
# CHECK-NEXT: [1]   3  36 360
print(suppressWarnings(miss_probe(37L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 37L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(37L, 38L, 39L, 40L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 37L, -2L, 8L)))
# CHECK-NEXT: [1] 129
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(37L, 370L, 3700L)))
# CHECK-NEXT: [1]   3  37 370
print(suppressWarnings(miss_probe(38L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 38L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(38L, 39L, 40L, 41L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 38L, -3L, 10L)))
# CHECK-NEXT: [1] 180
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(38L, 380L, 3800L)))
# CHECK-NEXT: [1]   3  38 380
print(suppressWarnings(miss_probe(39L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 39L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(39L, 40L, 41L, 42L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 39L, -4L, 1L)))
# CHECK-NEXT: [1] 180
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(39L, 390L, 3900L)))
# CHECK-NEXT: [1]   3  39 390
print(suppressWarnings(miss_probe(40L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 40L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(40L, 41L, 42L, 43L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 40L, -5L, 3L)))
# CHECK-NEXT: [1] 38
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(40L, 400L, 4000L)))
# CHECK-NEXT: [1]   3  40 400
print(suppressWarnings(miss_probe(41L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 41L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(41L, 42L, 43L, 44L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 41L, -6L, 5L)))
# CHECK-NEXT: [1] 80
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(41L, 410L, 4100L)))
# CHECK-NEXT: [1]   3  41 410
print(suppressWarnings(miss_probe(42L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 42L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(42L, 43L, 44L, 45L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 42L, -0L, 7L)))
# CHECK-NEXT: [1] 147
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(42L, 420L, 4200L)))
# CHECK-NEXT: [1]   3  42 420
print(suppressWarnings(miss_probe(43L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 43L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(43L, 44L, 45L, 46L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 43L, -1L, 9L)))
# CHECK-NEXT: [1] 204
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(43L, 430L, 4300L)))
# CHECK-NEXT: [1]   3  43 430
print(suppressWarnings(miss_probe(44L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 44L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(44L, 45L, 46L, 47L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 44L, -2L, 0L)))
# CHECK-NEXT: [1] 210
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(44L, 440L, 4400L)))
# CHECK-NEXT: [1]   3  44 440
print(suppressWarnings(miss_probe(45L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 45L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(45L, 46L, 47L, 48L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 45L, -3L, 2L)))
# CHECK-NEXT: [1] 44
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(45L, 450L, 4500L)))
# CHECK-NEXT: [1]   3  45 450
print(suppressWarnings(miss_probe(46L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 46L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(46L, 47L, 48L, 49L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 46L, -4L, 4L)))
# CHECK-NEXT: [1] 92
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(46L, 460L, 4600L)))
# CHECK-NEXT: [1]   3  46 460
print(suppressWarnings(miss_probe(47L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 47L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(47L, 48L, 49L, 50L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 47L, -5L, 6L)))
# CHECK-NEXT: [1] 144
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(47L, 470L, 4700L)))
# CHECK-NEXT: [1]   3  47 470
print(suppressWarnings(miss_probe(48L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 48L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(48L, 49L, 50L, 51L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 48L, -6L, 8L)))
# CHECK-NEXT: [1] 200
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(48L, 480L, 4800L)))
# CHECK-NEXT: [1]   3  48 480
print(suppressWarnings(miss_probe(49L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 49L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(49L, 50L, 51L, 52L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 49L, -0L, 10L)))
# CHECK-NEXT: [1] 295
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(49L, 490L, 4900L)))
# CHECK-NEXT: [1]   3  49 490
print(suppressWarnings(miss_probe(50L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 50L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(50L, 51L, 52L, 53L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 50L, -1L, 1L)))
# CHECK-NEXT: [1] 50
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(50L, 500L, 5000L)))
# CHECK-NEXT: [1]   3  50 500
print(suppressWarnings(miss_probe(51L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 51L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(51L, 52L, 53L, 54L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 51L, -2L, 3L)))
# CHECK-NEXT: [1] 104
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(51L, 510L, 5100L)))
# CHECK-NEXT: [1]   3  51 510
print(suppressWarnings(miss_probe(52L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 52L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(52L, 53L, 54L, 55L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 52L, -3L, 5L)))
# CHECK-NEXT: [1] 162
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(52L, 520L, 5200L)))
# CHECK-NEXT: [1]   3  52 520
print(suppressWarnings(miss_probe(53L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 53L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(53L, 54L, 55L, 56L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 53L, -4L, 7L)))
# CHECK-NEXT: [1] 224
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(53L, 530L, 5300L)))
# CHECK-NEXT: [1]   3  53 530
print(suppressWarnings(miss_probe(54L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 54L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(54L, 55L, 56L, 57L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 54L, -5L, 9L)))
# CHECK-NEXT: [1] 290
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(54L, 540L, 5400L)))
# CHECK-NEXT: [1]   3  54 540
print(suppressWarnings(miss_probe(55L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 55L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(55L, 56L, 57L, 58L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 55L, -6L, 0L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(55L, 550L, 5500L)))
# CHECK-NEXT: [1]   3  55 550
print(suppressWarnings(miss_probe(56L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 56L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(56L, 57L, 58L, 59L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 56L, -0L, 2L)))
# CHECK-NEXT: [1] 116
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(56L, 560L, 5600L)))
# CHECK-NEXT: [1]   3  56 560
print(suppressWarnings(miss_probe(57L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 57L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(57L, 58L, 59L, 60L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 57L, -1L, 4L)))
# CHECK-NEXT: [1] 180
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(57L, 570L, 5700L)))
# CHECK-NEXT: [1]   3  57 570
print(suppressWarnings(miss_probe(58L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 58L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(58L, 59L, 60L, 61L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 58L, -2L, 6L)))
# CHECK-NEXT: [1] 248
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(58L, 580L, 5800L)))
# CHECK-NEXT: [1]   3  58 580
print(suppressWarnings(miss_probe(59L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 59L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(59L, 60L, 61L, 62L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 59L, -3L, 8L)))
# CHECK-NEXT: [1] 320
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(59L, 590L, 5900L)))
# CHECK-NEXT: [1]   3  59 590
print(suppressWarnings(miss_probe(60L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 60L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(60L, 61L, 62L, 63L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 60L, -4L, 10L)))
# CHECK-NEXT: [1] 66
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(60L, 600L, 6000L)))
# CHECK-NEXT: [1]   3  60 600
print(suppressWarnings(miss_probe(61L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 61L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(61L, 62L, 63L, 64L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 61L, -5L, 1L)))
# CHECK-NEXT: [1] 114
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(61L, 610L, 6100L)))
# CHECK-NEXT: [1]   3  61 610
print(suppressWarnings(miss_probe(62L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 62L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(62L, 63L, 64L, 65L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 62L, -6L, 3L)))
# CHECK-NEXT: [1] 177
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(62L, 620L, 6200L)))
# CHECK-NEXT: [1]   3  62 620
print(suppressWarnings(miss_probe(63L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 63L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(63L, 64L, 65L, 66L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 63L, -0L, 5L)))
# CHECK-NEXT: [1] 272
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(63L, 630L, 6300L)))
# CHECK-NEXT: [1]   3  63 630
print(suppressWarnings(miss_probe(64L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 64L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(64L, 65L, 66L, 67L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 64L, -1L, 7L)))
# CHECK-NEXT: [1] 350
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(64L, 640L, 6400L)))
# CHECK-NEXT: [1]   3  64 640
print(suppressWarnings(miss_probe(65L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 65L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(65L, 66L, 67L, 68L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 65L, -2L, 9L)))
# CHECK-NEXT: [1] 72
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(65L, 650L, 6500L)))
# CHECK-NEXT: [1]   3  65 650
print(suppressWarnings(miss_probe(66L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 66L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(66L, 67L, 68L, 69L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 66L, -3L, 0L)))
# CHECK-NEXT: [1] 126
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(66L, 660L, 6600L)))
# CHECK-NEXT: [1]   3  66 660
print(suppressWarnings(miss_probe(67L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 67L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(67L, 68L, 69L, 70L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 67L, -4L, 2L)))
# CHECK-NEXT: [1] 195
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(67L, 670L, 6700L)))
# CHECK-NEXT: [1]   3  67 670
print(suppressWarnings(miss_probe(68L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 68L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(68L, 69L, 70L, 71L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 68L, -5L, 4L)))
# CHECK-NEXT: [1] 268
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(68L, 680L, 6800L)))
# CHECK-NEXT: [1]   3  68 680
print(suppressWarnings(miss_probe(69L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 69L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(69L, 70L, 71L, 72L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 69L, -6L, 6L)))
# CHECK-NEXT: [1] 345
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(69L, 690L, 6900L)))
# CHECK-NEXT: [1]   3  69 690
print(suppressWarnings(miss_probe(70L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 70L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(70L, 71L, 72L, 73L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 70L, -0L, 8L)))
# CHECK-NEXT: [1] 78
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(70L, 700L, 7000L)))
# CHECK-NEXT: [1]   3  70 700
print(suppressWarnings(miss_probe(71L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 71L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(71L, 72L, 73L, 74L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 71L, -1L, 10L)))
# CHECK-NEXT: [1] 160
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(71L, 710L, 7100L)))
# CHECK-NEXT: [1]   3  71 710
print(suppressWarnings(miss_probe(72L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 72L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(72L, 73L, 74L, 75L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 72L, -2L, 1L)))
# CHECK-NEXT: [1] 213
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(72L, 720L, 7200L)))
# CHECK-NEXT: [1]   3  72 720
print(suppressWarnings(miss_probe(73L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 73L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(73L, 74L, 75L, 76L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 73L, -3L, 3L)))
# CHECK-NEXT: [1] 292
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(73L, 730L, 7300L)))
# CHECK-NEXT: [1]   3  73 730
print(suppressWarnings(miss_probe(74L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 74L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(74L, 75L, 76L, 77L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 74L, -4L, 5L)))
# CHECK-NEXT: [1] 375
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(74L, 740L, 7400L)))
# CHECK-NEXT: [1]   3  74 740
print(suppressWarnings(miss_probe(75L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 75L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(75L, 76L, 77L, 78L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 75L, -5L, 7L)))
# CHECK-NEXT: [1] 77
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(75L, 750L, 7500L)))
# CHECK-NEXT: [1]   3  75 750
print(suppressWarnings(miss_probe(76L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 76L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(76L, 77L, 78L, 79L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 76L, -6L, 9L)))
# CHECK-NEXT: [1] 158
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(76L, 760L, 7600L)))
# CHECK-NEXT: [1]   3  76 760
print(suppressWarnings(miss_probe(77L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 77L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(77L, 78L, 79L, 80L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 77L, -0L, 0L)))
# CHECK-NEXT: [1] 231
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(77L, 770L, 7700L)))
# CHECK-NEXT: [1]   3  77 770
print(suppressWarnings(miss_probe(78L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 78L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(78L, 79L, 80L, 81L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 78L, -1L, 2L)))
# CHECK-NEXT: [1] 316
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(78L, 780L, 7800L)))
# CHECK-NEXT: [1]   3  78 780
print(suppressWarnings(miss_probe(79L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 79L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(79L, 80L, 81L, 82L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 79L, -2L, 4L)))
# CHECK-NEXT: [1] 405
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(79L, 790L, 7900L)))
# CHECK-NEXT: [1]   3  79 790
print(suppressWarnings(miss_probe(80L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 80L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(80L, 81L, 82L, 83L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 80L, -3L, 6L)))
# CHECK-NEXT: [1] 83
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(80L, 800L, 8000L)))
# CHECK-NEXT: [1]   3  80 800
print(suppressWarnings(miss_probe(81L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 81L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(81L, 82L, 83L, 84L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 81L, -4L, 8L)))
# CHECK-NEXT: [1] 170
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(81L, 810L, 8100L)))
# CHECK-NEXT: [1]   3  81 810
print(suppressWarnings(miss_probe(82L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 82L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(82L, 83L, 84L, 85L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 82L, -5L, 10L)))
# CHECK-NEXT: [1] 261
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(82L, 820L, 8200L)))
# CHECK-NEXT: [1]   3  82 820
print(suppressWarnings(miss_probe(83L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 83L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(83L, 84L, 85L, 86L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 83L, -6L, 1L)))
# CHECK-NEXT: [1] 312
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(83L, 830L, 8300L)))
# CHECK-NEXT: [1]   3  83 830
print(suppressWarnings(miss_probe(84L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 84L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(84L, 85L, 86L, 87L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 84L, -0L, 3L)))
# CHECK-NEXT: [1] 435
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(84L, 840L, 8400L)))
# CHECK-NEXT: [1]   3  84 840
print(suppressWarnings(miss_probe(85L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 85L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(85L, 86L, 87L, 88L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 85L, -1L, 5L)))
# CHECK-NEXT: [1] 89
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(85L, 850L, 8500L)))
# CHECK-NEXT: [1]   3  85 850
print(suppressWarnings(miss_probe(86L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 86L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(86L, 87L, 88L, 89L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 86L, -2L, 7L)))
# CHECK-NEXT: [1] 182
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(86L, 860L, 8600L)))
# CHECK-NEXT: [1]   3  86 860
print(suppressWarnings(miss_probe(87L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 87L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(87L, 88L, 89L, 90L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 87L, -3L, 9L)))
# CHECK-NEXT: [1] 279
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(87L, 870L, 8700L)))
# CHECK-NEXT: [1]   3  87 870
print(suppressWarnings(miss_probe(88L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 88L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(88L, 89L, 90L, 91L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 88L, -4L, 0L)))
# CHECK-NEXT: [1] 336
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(88L, 880L, 8800L)))
# CHECK-NEXT: [1]   3  88 880
print(suppressWarnings(miss_probe(89L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 89L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(89L, 90L, 91L, 92L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 89L, -5L, 2L)))
# CHECK-NEXT: [1] 430
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(89L, 890L, 8900L)))
# CHECK-NEXT: [1]   3  89 890
print(suppressWarnings(miss_probe(90L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 90L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(90L, 91L, 92L, 93L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 90L, -6L, 4L)))
# CHECK-NEXT: [1] 88
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(90L, 900L, 9000L)))
# CHECK-NEXT: [1]   3  90 900
print(suppressWarnings(miss_probe(91L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 91L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(91L, 92L, 93L, 94L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 91L, -0L, 6L)))
# CHECK-NEXT: [1] 194
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(91L, 910L, 9100L)))
# CHECK-NEXT: [1]   3  91 910
print(suppressWarnings(miss_probe(92L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 92L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(92L, 93L, 94L, 95L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 92L, -1L, 8L)))
# CHECK-NEXT: [1] 297
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(92L, 920L, 9200L)))
# CHECK-NEXT: [1]   3  92 920
print(suppressWarnings(miss_probe(93L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 93L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(93L, 94L, 95L, 96L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 93L, -2L, 10L)))
# CHECK-NEXT: [1] 404
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(93L, 930L, 9300L)))
# CHECK-NEXT: [1]   3  93 930
print(suppressWarnings(miss_probe(94L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 94L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(94L, 95L, 96L, 97L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 94L, -3L, 1L)))
# CHECK-NEXT: [1] 460
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(94L, 940L, 9400L)))
# CHECK-NEXT: [1]   3  94 940
print(suppressWarnings(miss_probe(95L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 95L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(95L, 96L, 97L, 98L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 95L, -4L, 3L)))
# CHECK-NEXT: [1] 94
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(95L, 950L, 9500L)))
# CHECK-NEXT: [1]   3  95 950
print(suppressWarnings(miss_probe(96L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 96L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(96L, 97L, 98L, 99L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 96L, -5L, 5L)))
# CHECK-NEXT: [1] 192
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(96L, 960L, 9600L)))
# CHECK-NEXT: [1]   3  96 960
print(suppressWarnings(miss_probe(97L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 97L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(97L, 98L, 99L, 100L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 97L, -6L, 7L)))
# CHECK-NEXT: [1] 294
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(97L, 970L, 9700L)))
# CHECK-NEXT: [1]   3  97 970
print(suppressWarnings(miss_probe(98L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 98L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(98L, 99L, 100L, 101L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 98L, -0L, 9L)))
# CHECK-NEXT: [1] 428
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(98L, 980L, 9800L)))
# CHECK-NEXT: [1]   3  98 980
print(suppressWarnings(miss_probe(99L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 99L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(99L, 100L, 101L, 102L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 99L, -1L, 0L)))
# CHECK-NEXT: [1] 490
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(99L, 990L, 9900L)))
# CHECK-NEXT: [1]   3  99 990
print(suppressWarnings(miss_probe(100L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 100L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(100L, 101L, 102L, 103L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 100L, -2L, 2L)))
# CHECK-NEXT: [1] 100
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(100L, 1000L, 10000L)))
# CHECK-NEXT: [1]    3  100 1000
print(suppressWarnings(miss_probe(101L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 101L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(101L, 102L, 103L, 104L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 101L, -3L, 4L)))
# CHECK-NEXT: [1] 204
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(101L, 1010L, 10100L)))
# CHECK-NEXT: [1]    3  101 1010
print(suppressWarnings(miss_probe(102L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 102L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(102L, 103L, 104L, 105L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 102L, -4L, 6L)))
# CHECK-NEXT: [1] 312
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(102L, 1020L, 10200L)))
# CHECK-NEXT: [1]    3  102 1020
print(suppressWarnings(miss_probe(103L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 103L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(103L, 104L, 105L, 106L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 103L, -5L, 8L)))
# CHECK-NEXT: [1] 424
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(103L, 1030L, 10300L)))
# CHECK-NEXT: [1]    3  103 1030
print(suppressWarnings(miss_probe(104L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 104L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(104L, 105L, 106L, 107L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 104L, -6L, 10L)))
# CHECK-NEXT: [1] 540
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(104L, 1040L, 10400L)))
# CHECK-NEXT: [1]    3  104 1040
print(suppressWarnings(miss_probe(105L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 105L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(105L, 106L, 107L, 108L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 105L, -0L, 1L)))
# CHECK-NEXT: [1] 106
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(105L, 1050L, 10500L)))
# CHECK-NEXT: [1]    3  105 1050
print(suppressWarnings(miss_probe(106L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 106L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(106L, 107L, 108L, 109L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 106L, -1L, 3L)))
# CHECK-NEXT: [1] 216
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(106L, 1060L, 10600L)))
# CHECK-NEXT: [1]    3  106 1060
print(suppressWarnings(miss_probe(107L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 107L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(107L, 108L, 109L, 110L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 107L, -2L, 5L)))
# CHECK-NEXT: [1] 330
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(107L, 1070L, 10700L)))
# CHECK-NEXT: [1]    3  107 1070
print(suppressWarnings(miss_probe(108L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 108L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(108L, 109L, 110L, 111L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 108L, -3L, 7L)))
# CHECK-NEXT: [1] 448
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(108L, 1080L, 10800L)))
# CHECK-NEXT: [1]    3  108 1080
print(suppressWarnings(miss_probe(109L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 109L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(109L, 110L, 111L, 112L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 109L, -4L, 9L)))
# CHECK-NEXT: [1] 570
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(109L, 1090L, 10900L)))
# CHECK-NEXT: [1]    3  109 1090
print(suppressWarnings(miss_probe(110L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 110L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(110L, 111L, 112L, 113L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 110L, -5L, 0L)))
# CHECK-NEXT: [1] 105
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(110L, 1100L, 11000L)))
# CHECK-NEXT: [1]    3  110 1100
print(suppressWarnings(miss_probe(111L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 111L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(111L, 112L, 113L, 114L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 111L, -6L, 2L)))
# CHECK-NEXT: [1] 214
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(111L, 1110L, 11100L)))
# CHECK-NEXT: [1]    3  111 1110
print(suppressWarnings(miss_probe(112L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 112L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(112L, 113L, 114L, 115L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 112L, -0L, 4L)))
# CHECK-NEXT: [1] 348
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(112L, 1120L, 11200L)))
# CHECK-NEXT: [1]    3  112 1120
print(suppressWarnings(miss_probe(113L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 113L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(113L, 114L, 115L, 116L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 113L, -1L, 6L)))
# CHECK-NEXT: [1] 472
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(113L, 1130L, 11300L)))
# CHECK-NEXT: [1]    3  113 1130
print(suppressWarnings(miss_probe(114L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 114L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(114L, 115L, 116L, 117L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 114L, -2L, 8L)))
# CHECK-NEXT: [1] 600
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(114L, 1140L, 11400L)))
# CHECK-NEXT: [1]    3  114 1140
print(suppressWarnings(miss_probe(115L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 115L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(115L, 116L, 117L, 118L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 115L, -3L, 10L)))
# CHECK-NEXT: [1] 122
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(115L, 1150L, 11500L)))
# CHECK-NEXT: [1]    3  115 1150
print(suppressWarnings(miss_probe(116L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 116L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(116L, 117L, 118L, 119L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 116L, -4L, 1L)))
# CHECK-NEXT: [1] 226
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(116L, 1160L, 11600L)))
# CHECK-NEXT: [1]    3  116 1160
print(suppressWarnings(miss_probe(117L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 117L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(117L, 118L, 119L, 120L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 117L, -5L, 3L)))
# CHECK-NEXT: [1] 345
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(117L, 1170L, 11700L)))
# CHECK-NEXT: [1]    3  117 1170
print(suppressWarnings(miss_probe(118L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 118L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(118L, 119L, 120L, 121L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 118L, -6L, 5L)))
# CHECK-NEXT: [1] 468
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(118L, 1180L, 11800L)))
# CHECK-NEXT: [1]    3  118 1180
print(suppressWarnings(miss_probe(119L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 119L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(119L, 120L, 121L, 122L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 119L, -0L, 7L)))
# CHECK-NEXT: [1] 630
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(119L, 1190L, 11900L)))
# CHECK-NEXT: [1]    3  119 1190
print(suppressWarnings(miss_probe(120L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 120L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(120L, 121L, 122L, 123L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 120L, -1L, 9L)))
# CHECK-NEXT: [1] 128
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(120L, 1200L, 12000L)))
# CHECK-NEXT: [1]    3  120 1200
print(suppressWarnings(miss_probe(121L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 121L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(121L, 122L, 123L, 124L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 121L, -2L, 0L)))
# CHECK-NEXT: [1] 238
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(121L, 1210L, 12100L)))
# CHECK-NEXT: [1]    3  121 1210
print(suppressWarnings(miss_probe(122L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 122L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(122L, 123L, 124L, 125L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 122L, -3L, 2L)))
# CHECK-NEXT: [1] 363
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(122L, 1220L, 12200L)))
# CHECK-NEXT: [1]    3  122 1220
print(suppressWarnings(miss_probe(123L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 123L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(123L, 124L, 125L, 126L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 123L, -4L, 4L)))
# CHECK-NEXT: [1] 492
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(123L, 1230L, 12300L)))
# CHECK-NEXT: [1]    3  123 1230
print(suppressWarnings(miss_probe(124L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 124L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(124L, 125L, 126L, 127L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 124L, -5L, 6L)))
# CHECK-NEXT: [1] 625
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(124L, 1240L, 12400L)))
# CHECK-NEXT: [1]    3  124 1240
print(suppressWarnings(miss_probe(125L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 125L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(125L, 126L, 127L, 128L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 125L, -6L, 8L)))
# CHECK-NEXT: [1] 127
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(125L, 1250L, 12500L)))
# CHECK-NEXT: [1]    3  125 1250
print(suppressWarnings(miss_probe(126L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 126L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(126L, 127L, 128L, 129L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 126L, -0L, 10L)))
# CHECK-NEXT: [1] 272
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(126L, 1260L, 12600L)))
# CHECK-NEXT: [1]    3  126 1260
print(suppressWarnings(miss_probe(127L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 127L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(127L, 128L, 129L, 130L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 127L, -1L, 1L)))
# CHECK-NEXT: [1] 381
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(127L, 1270L, 12700L)))
# CHECK-NEXT: [1]    3  127 1270
print(suppressWarnings(miss_probe(128L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 128L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(128L, 129L, 130L, 131L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 128L, -2L, 3L)))
# CHECK-NEXT: [1] 516
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(128L, 1280L, 12800L)))
# CHECK-NEXT: [1]    3  128 1280
print(suppressWarnings(miss_probe(129L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 129L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(129L, 130L, 131L, 132L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 129L, -3L, 5L)))
# CHECK-NEXT: [1] 655
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(129L, 1290L, 12900L)))
# CHECK-NEXT: [1]    3  129 1290
print(suppressWarnings(miss_probe(130L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 130L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(130L, 131L, 132L, 133L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 130L, -4L, 7L)))
# CHECK-NEXT: [1] 133
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(130L, 1300L, 13000L)))
# CHECK-NEXT: [1]    3  130 1300
print(suppressWarnings(miss_probe(131L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 131L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(131L, 132L, 133L, 134L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 131L, -5L, 9L)))
# CHECK-NEXT: [1] 270
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(131L, 1310L, 13100L)))
# CHECK-NEXT: [1]    3  131 1310
print(suppressWarnings(miss_probe(132L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 132L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(132L, 133L, 134L, 135L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 132L, -6L, 0L)))
# CHECK-NEXT: [1] 378
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(132L, 1320L, 13200L)))
# CHECK-NEXT: [1]    3  132 1320
print(suppressWarnings(miss_probe(133L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 133L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(133L, 134L, 135L, 136L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 133L, -0L, 2L)))
# CHECK-NEXT: [1] 540
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(133L, 1330L, 13300L)))
# CHECK-NEXT: [1]    3  133 1330
print(suppressWarnings(miss_probe(134L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 134L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(134L, 135L, 136L, 137L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 134L, -1L, 4L)))
# CHECK-NEXT: [1] 685
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(134L, 1340L, 13400L)))
# CHECK-NEXT: [1]    3  134 1340
print(suppressWarnings(miss_probe(135L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 135L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(135L, 136L, 137L, 138L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 135L, -2L, 6L)))
# CHECK-NEXT: [1] 139
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(135L, 1350L, 13500L)))
# CHECK-NEXT: [1]    3  135 1350
print(suppressWarnings(miss_probe(136L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 136L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(136L, 137L, 138L, 139L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 136L, -3L, 8L)))
# CHECK-NEXT: [1] 282
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(136L, 1360L, 13600L)))
# CHECK-NEXT: [1]    3  136 1360
print(suppressWarnings(miss_probe(137L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 137L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(137L, 138L, 139L, 140L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 137L, -4L, 10L)))
# CHECK-NEXT: [1] 429
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(137L, 1370L, 13700L)))
# CHECK-NEXT: [1]    3  137 1370
print(suppressWarnings(miss_probe(138L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 138L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(138L, 139L, 140L, 141L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 138L, -5L, 1L)))
# CHECK-NEXT: [1] 536
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(138L, 1380L, 13800L)))
# CHECK-NEXT: [1]    3  138 1380
print(suppressWarnings(miss_probe(139L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 139L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(139L, 140L, 141L, 142L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 139L, -6L, 3L)))
# CHECK-NEXT: [1] 680
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(139L, 1390L, 13900L)))
# CHECK-NEXT: [1]    3  139 1390
print(suppressWarnings(miss_probe(140L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 140L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(140L, 141L, 142L, 143L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 140L, -0L, 5L)))
# CHECK-NEXT: [1] 145
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(140L, 1400L, 14000L)))
# CHECK-NEXT: [1]    3  140 1400
print(suppressWarnings(miss_probe(141L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 141L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(141L, 142L, 143L, 144L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 141L, -1L, 7L)))
# CHECK-NEXT: [1] 294
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(141L, 1410L, 14100L)))
# CHECK-NEXT: [1]    3  141 1410
print(suppressWarnings(miss_probe(142L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 142L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(142L, 143L, 144L, 145L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 142L, -2L, 9L)))
# CHECK-NEXT: [1] 447
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(142L, 1420L, 14200L)))
# CHECK-NEXT: [1]    3  142 1420
print(suppressWarnings(miss_probe(143L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 143L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(143L, 144L, 145L, 146L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 143L, -3L, 0L)))
# CHECK-NEXT: [1] 560
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(143L, 1430L, 14300L)))
# CHECK-NEXT: [1]    3  143 1430
print(suppressWarnings(miss_probe(144L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 144L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(144L, 145L, 146L, 147L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 144L, -4L, 2L)))
# CHECK-NEXT: [1] 710
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(144L, 1440L, 14400L)))
# CHECK-NEXT: [1]    3  144 1440
print(suppressWarnings(miss_probe(145L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 145L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(145L, 146L, 147L, 148L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 145L, -5L, 4L)))
# CHECK-NEXT: [1] 144
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(145L, 1450L, 14500L)))
# CHECK-NEXT: [1]    3  145 1450
print(suppressWarnings(miss_probe(146L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 146L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(146L, 147L, 148L, 149L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 146L, -6L, 6L)))
# CHECK-NEXT: [1] 292
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(146L, 1460L, 14600L)))
# CHECK-NEXT: [1]    3  146 1460
print(suppressWarnings(miss_probe(147L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 147L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(147L, 148L, 149L, 150L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 147L, -0L, 8L)))
# CHECK-NEXT: [1] 465
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(147L, 1470L, 14700L)))
# CHECK-NEXT: [1]    3  147 1470
print(suppressWarnings(miss_probe(148L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 148L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(148L, 149L, 150L, 151L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 148L, -1L, 10L)))
# CHECK-NEXT: [1] 628
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(148L, 1480L, 14800L)))
# CHECK-NEXT: [1]    3  148 1480
print(suppressWarnings(miss_probe(149L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 149L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(149L, 150L, 151L, 152L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 149L, -2L, 1L)))
# CHECK-NEXT: [1] 740
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(149L, 1490L, 14900L)))
# CHECK-NEXT: [1]    3  149 1490
print(suppressWarnings(miss_probe(150L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 150L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(150L, 151L, 152L, 153L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 150L, -3L, 3L)))
# CHECK-NEXT: [1] 150
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(150L, 1500L, 15000L)))
# CHECK-NEXT: [1]    3  150 1500
print(suppressWarnings(miss_probe(151L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 151L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(151L, 152L, 153L, 154L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 151L, -4L, 5L)))
# CHECK-NEXT: [1] 304
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(151L, 1510L, 15100L)))
# CHECK-NEXT: [1]    3  151 1510
print(suppressWarnings(miss_probe(152L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 152L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(152L, 153L, 154L, 155L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 152L, -5L, 7L)))
# CHECK-NEXT: [1] 462
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(152L, 1520L, 15200L)))
# CHECK-NEXT: [1]    3  152 1520
print(suppressWarnings(miss_probe(153L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 153L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(153L, 154L, 155L, 156L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 153L, -6L, 9L)))
# CHECK-NEXT: [1] 624
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(153L, 1530L, 15300L)))
# CHECK-NEXT: [1]    3  153 1530
print(suppressWarnings(miss_probe(154L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 154L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(154L, 155L, 156L, 157L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 154L, -0L, 0L)))
# CHECK-NEXT: [1] 770
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(154L, 1540L, 15400L)))
# CHECK-NEXT: [1]    3  154 1540
print(suppressWarnings(miss_probe(155L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 155L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(155L, 156L, 157L, 158L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 155L, -1L, 2L)))
# CHECK-NEXT: [1] 156
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(155L, 1550L, 15500L)))
# CHECK-NEXT: [1]    3  155 1550
print(suppressWarnings(miss_probe(156L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 156L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(156L, 157L, 158L, 159L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 156L, -2L, 4L)))
# CHECK-NEXT: [1] 316
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(156L, 1560L, 15600L)))
# CHECK-NEXT: [1]    3  156 1560
print(suppressWarnings(miss_probe(157L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 157L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(157L, 158L, 159L, 160L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 157L, -3L, 6L)))
# CHECK-NEXT: [1] 480
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(157L, 1570L, 15700L)))
# CHECK-NEXT: [1]    3  157 1570
print(suppressWarnings(miss_probe(158L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 158L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(158L, 159L, 160L, 161L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 158L, -4L, 8L)))
# CHECK-NEXT: [1] 648
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(158L, 1580L, 15800L)))
# CHECK-NEXT: [1]    3  158 1580
print(suppressWarnings(miss_probe(159L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 159L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(159L, 160L, 161L, 162L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 159L, -5L, 10L)))
# CHECK-NEXT: [1] 820
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(159L, 1590L, 15900L)))
# CHECK-NEXT: [1]    3  159 1590
print(suppressWarnings(miss_probe(160L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 160L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(160L, 161L, 162L, 163L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 160L, -6L, 1L)))
# CHECK-NEXT: [1] 155
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(160L, 1600L, 16000L)))
# CHECK-NEXT: [1]    3  160 1600
print(suppressWarnings(miss_probe(161L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 161L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(161L, 162L, 163L, 164L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 161L, -0L, 3L)))
# CHECK-NEXT: [1] 328
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(161L, 1610L, 16100L)))
# CHECK-NEXT: [1]    3  161 1610
print(suppressWarnings(miss_probe(162L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 162L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(162L, 163L, 164L, 165L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 162L, -1L, 5L)))
# CHECK-NEXT: [1] 498
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(162L, 1620L, 16200L)))
# CHECK-NEXT: [1]    3  162 1620
print(suppressWarnings(miss_probe(163L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 163L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(163L, 164L, 165L, 166L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 163L, -2L, 7L)))
# CHECK-NEXT: [1] 672
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(163L, 1630L, 16300L)))
# CHECK-NEXT: [1]    3  163 1630
print(suppressWarnings(miss_probe(164L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 164L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(164L, 165L, 166L, 167L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 164L, -3L, 9L)))
# CHECK-NEXT: [1] 850
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(164L, 1640L, 16400L)))
# CHECK-NEXT: [1]    3  164 1640
print(suppressWarnings(miss_probe(165L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 165L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(165L, 166L, 167L, 168L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 165L, -4L, 0L)))
# CHECK-NEXT: [1] 161
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(165L, 1650L, 16500L)))
# CHECK-NEXT: [1]    3  165 1650
print(suppressWarnings(miss_probe(166L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 166L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(166L, 167L, 168L, 169L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 166L, -5L, 2L)))
# CHECK-NEXT: [1] 326
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(166L, 1660L, 16600L)))
# CHECK-NEXT: [1]    3  166 1660
print(suppressWarnings(miss_probe(167L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 167L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(167L, 168L, 169L, 170L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 167L, -6L, 4L)))
# CHECK-NEXT: [1] 495
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(167L, 1670L, 16700L)))
# CHECK-NEXT: [1]    3  167 1670
print(suppressWarnings(miss_probe(168L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 168L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(168L, 169L, 170L, 171L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 168L, -0L, 6L)))
# CHECK-NEXT: [1] 696
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(168L, 1680L, 16800L)))
# CHECK-NEXT: [1]    3  168 1680
print(suppressWarnings(miss_probe(169L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 169L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(169L, 170L, 171L, 172L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 169L, -1L, 8L)))
# CHECK-NEXT: [1] 880
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(169L, 1690L, 16900L)))
# CHECK-NEXT: [1]    3  169 1690
print(suppressWarnings(miss_probe(170L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 170L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(170L, 171L, 172L, 173L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 170L, -2L, 10L)))
# CHECK-NEXT: [1] 178
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(170L, 1700L, 17000L)))
# CHECK-NEXT: [1]    3  170 1700
print(suppressWarnings(miss_probe(171L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 171L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(171L, 172L, 173L, 174L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 171L, -3L, 1L)))
# CHECK-NEXT: [1] 338
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(171L, 1710L, 17100L)))
# CHECK-NEXT: [1]    3  171 1710
print(suppressWarnings(miss_probe(172L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 172L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(172L, 173L, 174L, 175L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 172L, -4L, 3L)))
# CHECK-NEXT: [1] 513
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(172L, 1720L, 17200L)))
# CHECK-NEXT: [1]    3  172 1720
print(suppressWarnings(miss_probe(173L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 173L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(173L, 174L, 175L, 176L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 173L, -5L, 5L)))
# CHECK-NEXT: [1] 692
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(173L, 1730L, 17300L)))
# CHECK-NEXT: [1]    3  173 1730
print(suppressWarnings(miss_probe(174L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 174L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(174L, 175L, 176L, 177L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 174L, -6L, 7L)))
# CHECK-NEXT: [1] 875
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(174L, 1740L, 17400L)))
# CHECK-NEXT: [1]    3  174 1740
print(suppressWarnings(miss_probe(175L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 175L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(175L, 176L, 177L, 178L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 175L, -0L, 9L)))
# CHECK-NEXT: [1] 184
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(175L, 1750L, 17500L)))
# CHECK-NEXT: [1]    3  175 1750
print(suppressWarnings(miss_probe(176L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 176L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(176L, 177L, 178L, 179L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 176L, -1L, 0L)))
# CHECK-NEXT: [1] 350
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(176L, 1760L, 17600L)))
# CHECK-NEXT: [1]    3  176 1760
print(suppressWarnings(miss_probe(177L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 177L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(177L, 178L, 179L, 180L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 177L, -2L, 2L)))
# CHECK-NEXT: [1] 531
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(177L, 1770L, 17700L)))
# CHECK-NEXT: [1]    3  177 1770
print(suppressWarnings(miss_probe(178L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 178L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(178L, 179L, 180L, 181L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 178L, -3L, 4L)))
# CHECK-NEXT: [1] 716
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(178L, 1780L, 17800L)))
# CHECK-NEXT: [1]    3  178 1780
print(suppressWarnings(miss_probe(179L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 179L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(179L, 180L, 181L, 182L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 179L, -4L, 6L)))
# CHECK-NEXT: [1] 905
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(179L, 1790L, 17900L)))
# CHECK-NEXT: [1]    3  179 1790
print(suppressWarnings(miss_probe(180L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 180L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(180L, 181L, 182L, 183L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 180L, -5L, 8L)))
# CHECK-NEXT: [1] 183
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(180L, 1800L, 18000L)))
# CHECK-NEXT: [1]    3  180 1800
print(suppressWarnings(miss_probe(181L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 181L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(181L, 182L, 183L, 184L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 181L, -6L, 10L)))
# CHECK-NEXT: [1] 370
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(181L, 1810L, 18100L)))
# CHECK-NEXT: [1]    3  181 1810
print(suppressWarnings(miss_probe(182L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 182L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(182L, 183L, 184L, 185L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 182L, -0L, 1L)))
# CHECK-NEXT: [1] 549
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(182L, 1820L, 18200L)))
# CHECK-NEXT: [1]    3  182 1820
print(suppressWarnings(miss_probe(183L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 183L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(183L, 184L, 185L, 186L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 183L, -1L, 3L)))
# CHECK-NEXT: [1] 740
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(183L, 1830L, 18300L)))
# CHECK-NEXT: [1]    3  183 1830
print(suppressWarnings(miss_probe(184L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 184L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(184L, 185L, 186L, 187L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 184L, -2L, 5L)))
# CHECK-NEXT: [1] 935
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(184L, 1840L, 18400L)))
# CHECK-NEXT: [1]    3  184 1840
print(suppressWarnings(miss_probe(185L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 185L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(185L, 186L, 187L, 188L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 185L, -3L, 7L)))
# CHECK-NEXT: [1] 189
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(185L, 1850L, 18500L)))
# CHECK-NEXT: [1]    3  185 1850
print(suppressWarnings(miss_probe(186L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 186L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(186L, 187L, 188L, 189L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 186L, -4L, 9L)))
# CHECK-NEXT: [1] 382
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(186L, 1860L, 18600L)))
# CHECK-NEXT: [1]    3  186 1860
print(suppressWarnings(miss_probe(187L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 187L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(187L, 188L, 189L, 190L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 187L, -5L, 0L)))
# CHECK-NEXT: [1] 546
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(187L, 1870L, 18700L)))
# CHECK-NEXT: [1]    3  187 1870
print(suppressWarnings(miss_probe(188L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 188L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(188L, 189L, 190L, 191L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 188L, -6L, 2L)))
# CHECK-NEXT: [1] 736
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(188L, 1880L, 18800L)))
# CHECK-NEXT: [1]    3  188 1880
print(suppressWarnings(miss_probe(189L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 189L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(189L, 190L, 191L, 192L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 189L, -0L, 4L)))
# CHECK-NEXT: [1] 965
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(189L, 1890L, 18900L)))
# CHECK-NEXT: [1]    3  189 1890
print(suppressWarnings(miss_probe(190L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 190L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(190L, 191L, 192L, 193L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 190L, -1L, 6L)))
# CHECK-NEXT: [1] 195
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(190L, 1900L, 19000L)))
# CHECK-NEXT: [1]    3  190 1900
print(suppressWarnings(miss_probe(191L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 191L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(191L, 192L, 193L, 194L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 191L, -2L, 8L)))
# CHECK-NEXT: [1] 394
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(191L, 1910L, 19100L)))
# CHECK-NEXT: [1]    3  191 1910
print(suppressWarnings(miss_probe(192L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 192L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(192L, 193L, 194L, 195L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 192L, -3L, 10L)))
# CHECK-NEXT: [1] 597
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(192L, 1920L, 19200L)))
# CHECK-NEXT: [1]    3  192 1920
print(suppressWarnings(miss_probe(193L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 193L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(193L, 194L, 195L, 196L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 193L, -4L, 1L)))
# CHECK-NEXT: [1] 760
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(193L, 1930L, 19300L)))
# CHECK-NEXT: [1]    3  193 1930
print(suppressWarnings(miss_probe(194L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 194L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(194L, 195L, 196L, 197L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 194L, -5L, 3L)))
# CHECK-NEXT: [1] 960
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(194L, 1940L, 19400L)))
# CHECK-NEXT: [1]    3  194 1940
print(suppressWarnings(miss_probe(195L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 195L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(195L, 196L, 197L, 198L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 195L, -6L, 5L)))
# CHECK-NEXT: [1] 194
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(195L, 1950L, 19500L)))
# CHECK-NEXT: [1]    3  195 1950
print(suppressWarnings(miss_probe(196L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 196L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(196L, 197L, 198L, 199L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 196L, -0L, 7L)))
# CHECK-NEXT: [1] 406
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(196L, 1960L, 19600L)))
# CHECK-NEXT: [1]    3  196 1960
print(suppressWarnings(miss_probe(197L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 197L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(197L, 198L, 199L, 200L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 197L, -1L, 9L)))
# CHECK-NEXT: [1] 615
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(197L, 1970L, 19700L)))
# CHECK-NEXT: [1]    3  197 1970
print(suppressWarnings(miss_probe(198L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 198L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(198L, 199L, 200L, 201L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 198L, -2L, 0L)))
# CHECK-NEXT: [1] 784
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(198L, 1980L, 19800L)))
# CHECK-NEXT: [1]    3  198 1980
print(suppressWarnings(miss_probe(199L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 199L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(199L, 200L, 201L, 202L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 199L, -3L, 2L)))
# CHECK-NEXT: [1] 990
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(199L, 1990L, 19900L)))
# CHECK-NEXT: [1]    3  199 1990
print(suppressWarnings(miss_probe(200L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 200L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(200L, 201L, 202L, 203L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 200L, -4L, 4L)))
# CHECK-NEXT: [1] 200
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(200L, 2000L, 20000L)))
# CHECK-NEXT: [1]    3  200 2000
print(suppressWarnings(miss_probe(201L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 201L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(201L, 202L, 203L, 204L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 201L, -5L, 6L)))
# CHECK-NEXT: [1] 404
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(201L, 2010L, 20100L)))
# CHECK-NEXT: [1]    3  201 2010
print(suppressWarnings(miss_probe(202L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 202L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(202L, 203L, 204L, 205L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 202L, -6L, 8L)))
# CHECK-NEXT: [1] 612
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(202L, 2020L, 20200L)))
# CHECK-NEXT: [1]    3  202 2020
print(suppressWarnings(miss_probe(203L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 203L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(203L, 204L, 205L, 206L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 203L, -0L, 10L)))
# CHECK-NEXT: [1] 852
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(203L, 2030L, 20300L)))
# CHECK-NEXT: [1]    3  203 2030
print(suppressWarnings(miss_probe(204L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 204L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(204L, 205L, 206L, 207L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 204L, -1L, 1L)))
# CHECK-NEXT: [1] 1020
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(204L, 2040L, 20400L)))
# CHECK-NEXT: [1]    3  204 2040
print(suppressWarnings(miss_probe(205L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 205L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(205L, 206L, 207L, 208L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 205L, -2L, 3L)))
# CHECK-NEXT: [1] 206
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(205L, 2050L, 20500L)))
# CHECK-NEXT: [1]    3  205 2050
print(suppressWarnings(miss_probe(206L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 206L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(206L, 207L, 208L, 209L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 206L, -3L, 5L)))
# CHECK-NEXT: [1] 416
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(206L, 2060L, 20600L)))
# CHECK-NEXT: [1]    3  206 2060
print(suppressWarnings(miss_probe(207L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 207L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(207L, 208L, 209L, 210L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 207L, -4L, 7L)))
# CHECK-NEXT: [1] 630
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(207L, 2070L, 20700L)))
# CHECK-NEXT: [1]    3  207 2070
print(suppressWarnings(miss_probe(208L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 208L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(208L, 209L, 210L, 211L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 208L, -5L, 9L)))
# CHECK-NEXT: [1] 848
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(208L, 2080L, 20800L)))
# CHECK-NEXT: [1]    3  208 2080
print(suppressWarnings(miss_probe(209L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 209L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(209L, 210L, 211L, 212L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 209L, -6L, 0L)))
# CHECK-NEXT: [1] 1015
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(209L, 2090L, 20900L)))
# CHECK-NEXT: [1]    3  209 2090
print(suppressWarnings(miss_probe(210L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 210L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(210L, 211L, 212L, 213L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 210L, -0L, 2L)))
# CHECK-NEXT: [1] 212
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(210L, 2100L, 21000L)))
# CHECK-NEXT: [1]    3  210 2100
print(suppressWarnings(miss_probe(211L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 211L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(211L, 212L, 213L, 214L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 211L, -1L, 4L)))
# CHECK-NEXT: [1] 428
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(211L, 2110L, 21100L)))
# CHECK-NEXT: [1]    3  211 2110
print(suppressWarnings(miss_probe(212L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 212L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(212L, 213L, 214L, 215L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 212L, -2L, 6L)))
# CHECK-NEXT: [1] 648
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(212L, 2120L, 21200L)))
# CHECK-NEXT: [1]    3  212 2120
print(suppressWarnings(miss_probe(213L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 213L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(213L, 214L, 215L, 216L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 213L, -3L, 8L)))
# CHECK-NEXT: [1] 872
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(213L, 2130L, 21300L)))
# CHECK-NEXT: [1]    3  213 2130
print(suppressWarnings(miss_probe(214L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 214L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(214L, 215L, 216L, 217L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 214L, -4L, 10L)))
# CHECK-NEXT: [1] 1100
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(214L, 2140L, 21400L)))
# CHECK-NEXT: [1]    3  214 2140
print(suppressWarnings(miss_probe(215L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 215L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(215L, 216L, 217L, 218L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 215L, -5L, 1L)))
# CHECK-NEXT: [1] 211
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(215L, 2150L, 21500L)))
# CHECK-NEXT: [1]    3  215 2150
print(suppressWarnings(miss_probe(216L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 216L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(216L, 217L, 218L, 219L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 216L, -6L, 3L)))
# CHECK-NEXT: [1] 426
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(216L, 2160L, 21600L)))
# CHECK-NEXT: [1]    3  216 2160
print(suppressWarnings(miss_probe(217L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 217L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(217L, 218L, 219L, 220L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 217L, -0L, 5L)))
# CHECK-NEXT: [1] 666
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(217L, 2170L, 21700L)))
# CHECK-NEXT: [1]    3  217 2170
print(suppressWarnings(miss_probe(218L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 218L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(218L, 219L, 220L, 221L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 218L, -1L, 7L)))
# CHECK-NEXT: [1] 896
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(218L, 2180L, 21800L)))
# CHECK-NEXT: [1]    3  218 2180
print(suppressWarnings(miss_probe(219L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 219L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(219L, 220L, 221L, 222L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 219L, -2L, 9L)))
# CHECK-NEXT: [1] 1130
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(219L, 2190L, 21900L)))
# CHECK-NEXT: [1]    3  219 2190
print(suppressWarnings(miss_probe(220L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 220L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(220L, 221L, 222L, 223L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 220L, -3L, 0L)))
# CHECK-NEXT: [1] 217
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(220L, 2200L, 22000L)))
# CHECK-NEXT: [1]    3  220 2200
print(suppressWarnings(miss_probe(221L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 221L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(221L, 222L, 223L, 224L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 221L, -4L, 2L)))
# CHECK-NEXT: [1] 438
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(221L, 2210L, 22100L)))
# CHECK-NEXT: [1]    3  221 2210
print(suppressWarnings(miss_probe(222L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 222L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(222L, 223L, 224L, 225L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 222L, -5L, 4L)))
# CHECK-NEXT: [1] 663
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(222L, 2220L, 22200L)))
# CHECK-NEXT: [1]    3  222 2220
print(suppressWarnings(miss_probe(223L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 223L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(223L, 224L, 225L, 226L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 223L, -6L, 6L)))
# CHECK-NEXT: [1] 892
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(223L, 2230L, 22300L)))
# CHECK-NEXT: [1]    3  223 2230
print(suppressWarnings(miss_probe(224L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 224L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(224L, 225L, 226L, 227L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 224L, -0L, 8L)))
# CHECK-NEXT: [1] 1160
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(224L, 2240L, 22400L)))
# CHECK-NEXT: [1]    3  224 2240
print(suppressWarnings(miss_probe(225L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 225L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(225L, 226L, 227L, 228L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 225L, -1L, 10L)))
# CHECK-NEXT: [1] 234
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(225L, 2250L, 22500L)))
# CHECK-NEXT: [1]    3  225 2250
print(suppressWarnings(miss_probe(226L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 226L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(226L, 227L, 228L, 229L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 226L, -2L, 1L)))
# CHECK-NEXT: [1] 450
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(226L, 2260L, 22600L)))
# CHECK-NEXT: [1]    3  226 2260
print(suppressWarnings(miss_probe(227L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 227L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(227L, 228L, 229L, 230L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 227L, -3L, 3L)))
# CHECK-NEXT: [1] 681
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(227L, 2270L, 22700L)))
# CHECK-NEXT: [1]    3  227 2270
print(suppressWarnings(miss_probe(228L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 228L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(228L, 229L, 230L, 231L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 228L, -4L, 5L)))
# CHECK-NEXT: [1] 916
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(228L, 2280L, 22800L)))
# CHECK-NEXT: [1]    3  228 2280
print(suppressWarnings(miss_probe(229L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 229L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(229L, 230L, 231L, 232L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 229L, -5L, 7L)))
# CHECK-NEXT: [1] 1155
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(229L, 2290L, 22900L)))
# CHECK-NEXT: [1]    3  229 2290
print(suppressWarnings(miss_probe(230L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 230L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(230L, 231L, 232L, 233L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 230L, -6L, 9L)))
# CHECK-NEXT: [1] 233
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(230L, 2300L, 23000L)))
# CHECK-NEXT: [1]    3  230 2300
print(suppressWarnings(miss_probe(231L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 231L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(231L, 232L, 233L, 234L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 231L, -0L, 0L)))
# CHECK-NEXT: [1] 462
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(231L, 2310L, 23100L)))
# CHECK-NEXT: [1]    3  231 2310
print(suppressWarnings(miss_probe(232L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 232L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(232L, 233L, 234L, 235L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 232L, -1L, 2L)))
# CHECK-NEXT: [1] 699
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(232L, 2320L, 23200L)))
# CHECK-NEXT: [1]    3  232 2320
print(suppressWarnings(miss_probe(233L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 233L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(233L, 234L, 235L, 236L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 233L, -2L, 4L)))
# CHECK-NEXT: [1] 940
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(233L, 2330L, 23300L)))
# CHECK-NEXT: [1]    3  233 2330
print(suppressWarnings(miss_probe(234L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 234L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(234L, 235L, 236L, 237L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 234L, -3L, 6L)))
# CHECK-NEXT: [1] 1185
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(234L, 2340L, 23400L)))
# CHECK-NEXT: [1]    3  234 2340
print(suppressWarnings(miss_probe(235L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 235L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(235L, 236L, 237L, 238L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 235L, -4L, 8L)))
# CHECK-NEXT: [1] 239
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(235L, 2350L, 23500L)))
# CHECK-NEXT: [1]    3  235 2350
print(suppressWarnings(miss_probe(236L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 236L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(236L, 237L, 238L, 239L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 236L, -5L, 10L)))
# CHECK-NEXT: [1] 482
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(236L, 2360L, 23600L)))
# CHECK-NEXT: [1]    3  236 2360
print(suppressWarnings(miss_probe(237L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 237L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(237L, 238L, 239L, 240L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 237L, -6L, 1L)))
# CHECK-NEXT: [1] 696
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(237L, 2370L, 23700L)))
# CHECK-NEXT: [1]    3  237 2370
print(suppressWarnings(miss_probe(238L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 238L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(238L, 239L, 240L, 241L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 238L, -0L, 3L)))
# CHECK-NEXT: [1] 964
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(238L, 2380L, 23800L)))
# CHECK-NEXT: [1]    3  238 2380
print(suppressWarnings(miss_probe(239L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 239L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(239L, 240L, 241L, 242L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 239L, -1L, 5L)))
# CHECK-NEXT: [1] 1215
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(239L, 2390L, 23900L)))
# CHECK-NEXT: [1]    3  239 2390
print(suppressWarnings(miss_probe(240L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 240L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(240L, 241L, 242L, 243L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 240L, -2L, 7L)))
# CHECK-NEXT: [1] 245
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(240L, 2400L, 24000L)))
# CHECK-NEXT: [1]    3  240 2400
print(suppressWarnings(miss_probe(241L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 241L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(241L, 242L, 243L, 244L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 241L, -3L, 9L)))
# CHECK-NEXT: [1] 494
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(241L, 2410L, 24100L)))
# CHECK-NEXT: [1]    3  241 2410
print(suppressWarnings(miss_probe(242L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 242L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(242L, 243L, 244L, 245L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 242L, -4L, 0L)))
# CHECK-NEXT: [1] 714
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(242L, 2420L, 24200L)))
# CHECK-NEXT: [1]    3  242 2420
print(suppressWarnings(miss_probe(243L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 243L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(243L, 244L, 245L, 246L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 243L, -5L, 2L)))
# CHECK-NEXT: [1] 960
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(243L, 2430L, 24300L)))
# CHECK-NEXT: [1]    3  243 2430
print(suppressWarnings(miss_probe(244L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 244L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(244L, 245L, 246L, 247L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 244L, -6L, 4L)))
# CHECK-NEXT: [1] 1210
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(244L, 2440L, 24400L)))
# CHECK-NEXT: [1]    3  244 2440
print(suppressWarnings(miss_probe(245L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 245L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(245L, 246L, 247L, 248L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 245L, -0L, 6L)))
# CHECK-NEXT: [1] 251
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(245L, 2450L, 24500L)))
# CHECK-NEXT: [1]    3  245 2450
print(suppressWarnings(miss_probe(246L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 246L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(246L, 247L, 248L, 249L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 246L, -1L, 8L)))
# CHECK-NEXT: [1] 506
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(246L, 2460L, 24600L)))
# CHECK-NEXT: [1]    3  246 2460
print(suppressWarnings(miss_probe(247L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 247L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(247L, 248L, 249L, 250L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 247L, -2L, 10L)))
# CHECK-NEXT: [1] 765
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(247L, 2470L, 24700L)))
# CHECK-NEXT: [1]    3  247 2470
print(suppressWarnings(miss_probe(248L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 248L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(248L, 249L, 250L, 251L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 248L, -3L, 1L)))
# CHECK-NEXT: [1] 984
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(248L, 2480L, 24800L)))
# CHECK-NEXT: [1]    3  248 2480
print(suppressWarnings(miss_probe(249L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 249L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(249L, 250L, 251L, 252L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 249L, -4L, 3L)))
# CHECK-NEXT: [1] 1240
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(249L, 2490L, 24900L)))
# CHECK-NEXT: [1]    3  249 2490
print(suppressWarnings(miss_probe(250L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 250L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(250L, 251L, 252L, 253L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 250L, -5L, 5L)))
# CHECK-NEXT: [1] 250
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(250L, 2500L, 25000L)))
# CHECK-NEXT: [1]    3  250 2500
print(suppressWarnings(miss_probe(251L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 251L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(251L, 252L, 253L, 254L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 251L, -6L, 7L)))
# CHECK-NEXT: [1] 504
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(251L, 2510L, 25100L)))
# CHECK-NEXT: [1]    3  251 2510
print(suppressWarnings(miss_probe(252L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 252L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(252L, 253L, 254L, 255L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 252L, -0L, 9L)))
# CHECK-NEXT: [1] 783
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(252L, 2520L, 25200L)))
# CHECK-NEXT: [1]    3  252 2520
print(suppressWarnings(miss_probe(253L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 253L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(253L, 254L, 255L, 256L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 253L, -1L, 0L)))
# CHECK-NEXT: [1] 1008
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(253L, 2530L, 25300L)))
# CHECK-NEXT: [1]    3  253 2530
print(suppressWarnings(miss_probe(254L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 254L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(254L, 255L, 256L, 257L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 254L, -2L, 2L)))
# CHECK-NEXT: [1] 1270
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(254L, 2540L, 25400L)))
# CHECK-NEXT: [1]    3  254 2540
print(suppressWarnings(miss_probe(255L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 255L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(255L, 256L, 257L, 258L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(1L, 255L, -3L, 4L)))
# CHECK-NEXT: [1] 256
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(255L, 2550L, 25500L)))
# CHECK-NEXT: [1]    3  255 2550
print(suppressWarnings(miss_probe(256L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 256L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(256L, 257L, 258L, 259L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(2L, 256L, -4L, 6L)))
# CHECK-NEXT: [1] 516
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(256L, 2560L, 25600L)))
# CHECK-NEXT: [1]    3  256 2560
print(suppressWarnings(miss_probe(257L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 257L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(257L, 258L, 259L, 260L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(3L, 257L, -5L, 8L)))
# CHECK-NEXT: [1] 780
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(257L, 2570L, 25700L)))
# CHECK-NEXT: [1]    3  257 2570
print(suppressWarnings(miss_probe(258L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 258L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(258L, 259L, 260L, 261L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(4L, 258L, -6L, 10L)))
# CHECK-NEXT: [1] 1048
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(258L, 2580L, 25800L)))
# CHECK-NEXT: [1]    3  258 2580
print(suppressWarnings(miss_probe(259L)))
# CHECK-NEXT: [1] 0 1 0
print(suppressWarnings(miss_probe(, 259L)))
# CHECK-NEXT: [1] 1 0 0
print(suppressWarnings(miss_probe(259L, 260L, 261L, 262L)))
# CHECK-NEXT: [1] 0 0 2
print(suppressWarnings(dots_sum(5L, 259L, -0L, 1L)))
# CHECK-NEXT: [1] 1300
print(suppressWarnings((function(...) c(...length(), ..1, ..2))(259L, 2590L, 25900L)))
# CHECK-NEXT: [1]    3  259 2590
