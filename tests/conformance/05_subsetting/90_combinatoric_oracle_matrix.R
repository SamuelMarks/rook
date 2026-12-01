# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 05 Combinatoric Subsetting & Subassignment Matrix
# RUN: %rook run %s

v_int <- c(a = 10L, b = 20L, c = 30L, d = 40L, e = 50L)
v_dbl <- c(x = 1.5, y = NA_real_, z = 4.5, w = -2.0)
m_base <- matrix(1L:12L, nrow = 3L, ncol = 4L)

print(suppressWarnings(unname(v_int[1L])))
# CHECK: [1] 10
print(suppressWarnings(length(v_int[1L])))
# CHECK-NEXT: [1] 1
print(suppressWarnings(unname(v_dbl[1L])))
# CHECK-NEXT: [1] 1.5
print(suppressWarnings(length(v_dbl[1L])))
# CHECK-NEXT: [1] 1
print(suppressWarnings(unname(v_int[3L])))
# CHECK-NEXT: [1] 30
print(suppressWarnings(length(v_int[3L])))
# CHECK-NEXT: [1] 1
print(suppressWarnings(unname(v_dbl[3L])))
# CHECK-NEXT: [1] 4.5
print(suppressWarnings(length(v_dbl[3L])))
# CHECK-NEXT: [1] 1
print(suppressWarnings(unname(v_int[0L])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(length(v_int[0L])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(unname(v_dbl[0L])))
# CHECK-NEXT: numeric(0)
print(suppressWarnings(length(v_dbl[0L])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(unname(v_int[9L])))
# CHECK-NEXT: [1] NA
print(suppressWarnings(length(v_int[9L])))
# CHECK-NEXT: [1] 1
print(suppressWarnings(unname(v_dbl[9L])))
# CHECK-NEXT: [1] NA
print(suppressWarnings(length(v_dbl[9L])))
# CHECK-NEXT: [1] 1
print(suppressWarnings(unname(v_int[-1L])))
# CHECK-NEXT: [1] 20 30 40 50
print(suppressWarnings(length(v_int[-1L])))
# CHECK-NEXT: [1] 4
print(suppressWarnings(unname(v_dbl[-1L])))
# CHECK-NEXT: [1]   NA  4.5 -2.0
print(suppressWarnings(length(v_dbl[-1L])))
# CHECK-NEXT: [1] 3
print(suppressWarnings(unname(v_int[-3L])))
# CHECK-NEXT: [1] 10 20 40 50
print(suppressWarnings(length(v_int[-3L])))
# CHECK-NEXT: [1] 4
print(suppressWarnings(unname(v_dbl[-3L])))
# CHECK-NEXT: [1]  1.5   NA -2.0
print(suppressWarnings(length(v_dbl[-3L])))
# CHECK-NEXT: [1] 3
print(suppressWarnings(unname(v_int[c(2L, 4L)])))
# CHECK-NEXT: [1] 20 40
print(suppressWarnings(length(v_int[c(2L, 4L)])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(unname(v_dbl[c(2L, 4L)])))
# CHECK-NEXT: [1] NA -2
print(suppressWarnings(length(v_dbl[c(2L, 4L)])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(unname(v_int[c(5L, 1L, 0L)])))
# CHECK-NEXT: [1] 50 10
print(suppressWarnings(length(v_int[c(5L, 1L, 0L)])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(unname(v_dbl[c(5L, 1L, 0L)])))
# CHECK-NEXT: [1]  NA 1.5
print(suppressWarnings(length(v_dbl[c(5L, 1L, 0L)])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(unname(v_int[c(-2L, -4L)])))
# CHECK-NEXT: [1] 10 30 50
print(suppressWarnings(length(v_int[c(-2L, -4L)])))
# CHECK-NEXT: [1] 3
print(suppressWarnings(unname(v_dbl[c(-2L, -4L)])))
# CHECK-NEXT: [1] 1.5 4.5
print(suppressWarnings(length(v_dbl[c(-2L, -4L)])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(unname(v_int[c(1L, NA_integer_, 3L)])))
# CHECK-NEXT: [1] 10 NA 30
print(suppressWarnings(length(v_int[c(1L, NA_integer_, 3L)])))
# CHECK-NEXT: [1] 3
print(suppressWarnings(unname(v_dbl[c(1L, NA_integer_, 3L)])))
# CHECK-NEXT: [1] 1.5  NA 4.5
print(suppressWarnings(length(v_dbl[c(1L, NA_integer_, 3L)])))
# CHECK-NEXT: [1] 3
print(suppressWarnings(unname(v_int[TRUE])))
# CHECK-NEXT: [1] 10 20 30 40 50
print(suppressWarnings(length(v_int[TRUE])))
# CHECK-NEXT: [1] 5
print(suppressWarnings(unname(v_dbl[TRUE])))
# CHECK-NEXT: [1]  1.5   NA  4.5 -2.0
print(suppressWarnings(length(v_dbl[TRUE])))
# CHECK-NEXT: [1] 4
print(suppressWarnings(unname(v_int[FALSE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(length(v_int[FALSE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(unname(v_dbl[FALSE])))
# CHECK-NEXT: numeric(0)
print(suppressWarnings(length(v_dbl[FALSE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(unname(v_int[c(TRUE, FALSE)])))
# CHECK-NEXT: [1] 10 30 50
print(suppressWarnings(length(v_int[c(TRUE, FALSE)])))
# CHECK-NEXT: [1] 3
print(suppressWarnings(unname(v_dbl[c(TRUE, FALSE)])))
# CHECK-NEXT: [1] 1.5 4.5
print(suppressWarnings(length(v_dbl[c(TRUE, FALSE)])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(unname(v_int[c(FALSE, TRUE, NA)])))
# CHECK-NEXT: [1] 20 NA 50
print(suppressWarnings(length(v_int[c(FALSE, TRUE, NA)])))
# CHECK-NEXT: [1] 3
print(suppressWarnings(unname(v_dbl[c(FALSE, TRUE, NA)])))
# CHECK-NEXT: [1] NA NA
print(suppressWarnings(length(v_dbl[c(FALSE, TRUE, NA)])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(unname(v_int[c("c", "a")])))
# CHECK-NEXT: [1] 30 10
print(suppressWarnings(length(v_int[c("c", "a")])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(unname(v_dbl[c("c", "a")])))
# CHECK-NEXT: [1] NA NA
print(suppressWarnings(length(v_dbl[c("c", "a")])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(unname(v_int[c("b", "missing", NA_character_)])))
# CHECK-NEXT: [1] 20 NA NA
print(suppressWarnings(length(v_int[c("b", "missing", NA_character_)])))
# CHECK-NEXT: [1] 3
print(suppressWarnings(unname(v_dbl[c("b", "missing", NA_character_)])))
# CHECK-NEXT: [1] NA NA NA
print(suppressWarnings(length(v_dbl[c("b", "missing", NA_character_)])))
# CHECK-NEXT: [1] 3
print(suppressWarnings(unname(v_int[integer(0)])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(length(v_int[integer(0)])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(unname(v_dbl[integer(0)])))
# CHECK-NEXT: numeric(0)
print(suppressWarnings(length(v_dbl[integer(0)])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(unname(v_int[NULL])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(length(v_int[NULL])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(unname(v_dbl[NULL])))
# CHECK-NEXT: numeric(0)
print(suppressWarnings(length(v_dbl[NULL])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[1L, 1L, drop = TRUE])))
# CHECK-NEXT: [1] 1
print(suppressWarnings(dim(m_base[1L, 1L, drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(length(m_base[1L, 1L, drop = TRUE])))
# CHECK-NEXT: [1] 1
print(suppressWarnings(as.integer(m_base[1L, 1L, drop = FALSE])))
# CHECK-NEXT: [1] 1
print(suppressWarnings(dim(m_base[1L, 1L, drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[1L, 1L, drop = FALSE])))
# CHECK-NEXT: [1] 1
print(suppressWarnings(as.integer(m_base[1L, 4L, drop = TRUE])))
# CHECK-NEXT: [1] 10
print(suppressWarnings(dim(m_base[1L, 4L, drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(length(m_base[1L, 4L, drop = TRUE])))
# CHECK-NEXT: [1] 1
print(suppressWarnings(as.integer(m_base[1L, 4L, drop = FALSE])))
# CHECK-NEXT: [1] 10
print(suppressWarnings(dim(m_base[1L, 4L, drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[1L, 4L, drop = FALSE])))
# CHECK-NEXT: [1] 1
print(suppressWarnings(as.integer(m_base[1L, c(2L, 3L), drop = TRUE])))
# CHECK-NEXT: [1] 4 7
print(suppressWarnings(dim(m_base[1L, c(2L, 3L), drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(length(m_base[1L, c(2L, 3L), drop = TRUE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(as.integer(m_base[1L, c(2L, 3L), drop = FALSE])))
# CHECK-NEXT: [1] 4 7
print(suppressWarnings(dim(m_base[1L, c(2L, 3L), drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[1L, c(2L, 3L), drop = FALSE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(as.integer(m_base[1L, -1L, drop = TRUE])))
# CHECK-NEXT: [1]  4  7 10
print(suppressWarnings(dim(m_base[1L, -1L, drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(length(m_base[1L, -1L, drop = TRUE])))
# CHECK-NEXT: [1] 3
print(suppressWarnings(as.integer(m_base[1L, -1L, drop = FALSE])))
# CHECK-NEXT: [1]  4  7 10
print(suppressWarnings(dim(m_base[1L, -1L, drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[1L, -1L, drop = FALSE])))
# CHECK-NEXT: [1] 3
print(suppressWarnings(as.integer(m_base[1L, c(FALSE, TRUE, FALSE, TRUE), drop = TRUE])))
# CHECK-NEXT: [1]  4 10
print(suppressWarnings(dim(m_base[1L, c(FALSE, TRUE, FALSE, TRUE), drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(length(m_base[1L, c(FALSE, TRUE, FALSE, TRUE), drop = TRUE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(as.integer(m_base[1L, c(FALSE, TRUE, FALSE, TRUE), drop = FALSE])))
# CHECK-NEXT: [1]  4 10
print(suppressWarnings(dim(m_base[1L, c(FALSE, TRUE, FALSE, TRUE), drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[1L, c(FALSE, TRUE, FALSE, TRUE), drop = FALSE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(as.integer(m_base[1L, integer(0), drop = TRUE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[1L, integer(0), drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(length(m_base[1L, integer(0), drop = TRUE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[1L, integer(0), drop = FALSE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[1L, integer(0), drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[1L, integer(0), drop = FALSE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[2L, 1L, drop = TRUE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(dim(m_base[2L, 1L, drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(length(m_base[2L, 1L, drop = TRUE])))
# CHECK-NEXT: [1] 1
print(suppressWarnings(as.integer(m_base[2L, 1L, drop = FALSE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(dim(m_base[2L, 1L, drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[2L, 1L, drop = FALSE])))
# CHECK-NEXT: [1] 1
print(suppressWarnings(as.integer(m_base[2L, 4L, drop = TRUE])))
# CHECK-NEXT: [1] 11
print(suppressWarnings(dim(m_base[2L, 4L, drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(length(m_base[2L, 4L, drop = TRUE])))
# CHECK-NEXT: [1] 1
print(suppressWarnings(as.integer(m_base[2L, 4L, drop = FALSE])))
# CHECK-NEXT: [1] 11
print(suppressWarnings(dim(m_base[2L, 4L, drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[2L, 4L, drop = FALSE])))
# CHECK-NEXT: [1] 1
print(suppressWarnings(as.integer(m_base[2L, c(2L, 3L), drop = TRUE])))
# CHECK-NEXT: [1] 5 8
print(suppressWarnings(dim(m_base[2L, c(2L, 3L), drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(length(m_base[2L, c(2L, 3L), drop = TRUE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(as.integer(m_base[2L, c(2L, 3L), drop = FALSE])))
# CHECK-NEXT: [1] 5 8
print(suppressWarnings(dim(m_base[2L, c(2L, 3L), drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[2L, c(2L, 3L), drop = FALSE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(as.integer(m_base[2L, -1L, drop = TRUE])))
# CHECK-NEXT: [1]  5  8 11
print(suppressWarnings(dim(m_base[2L, -1L, drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(length(m_base[2L, -1L, drop = TRUE])))
# CHECK-NEXT: [1] 3
print(suppressWarnings(as.integer(m_base[2L, -1L, drop = FALSE])))
# CHECK-NEXT: [1]  5  8 11
print(suppressWarnings(dim(m_base[2L, -1L, drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[2L, -1L, drop = FALSE])))
# CHECK-NEXT: [1] 3
print(suppressWarnings(as.integer(m_base[2L, c(FALSE, TRUE, FALSE, TRUE), drop = TRUE])))
# CHECK-NEXT: [1]  5 11
print(suppressWarnings(dim(m_base[2L, c(FALSE, TRUE, FALSE, TRUE), drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(length(m_base[2L, c(FALSE, TRUE, FALSE, TRUE), drop = TRUE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(as.integer(m_base[2L, c(FALSE, TRUE, FALSE, TRUE), drop = FALSE])))
# CHECK-NEXT: [1]  5 11
print(suppressWarnings(dim(m_base[2L, c(FALSE, TRUE, FALSE, TRUE), drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[2L, c(FALSE, TRUE, FALSE, TRUE), drop = FALSE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(as.integer(m_base[2L, integer(0), drop = TRUE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[2L, integer(0), drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(length(m_base[2L, integer(0), drop = TRUE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[2L, integer(0), drop = FALSE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[2L, integer(0), drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[2L, integer(0), drop = FALSE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[c(1L, 3L), 1L, drop = TRUE])))
# CHECK-NEXT: [1] 1 3
print(suppressWarnings(dim(m_base[c(1L, 3L), 1L, drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(length(m_base[c(1L, 3L), 1L, drop = TRUE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(as.integer(m_base[c(1L, 3L), 1L, drop = FALSE])))
# CHECK-NEXT: [1] 1 3
print(suppressWarnings(dim(m_base[c(1L, 3L), 1L, drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[c(1L, 3L), 1L, drop = FALSE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(as.integer(m_base[c(1L, 3L), 4L, drop = TRUE])))
# CHECK-NEXT: [1] 10 12
print(suppressWarnings(dim(m_base[c(1L, 3L), 4L, drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(length(m_base[c(1L, 3L), 4L, drop = TRUE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(as.integer(m_base[c(1L, 3L), 4L, drop = FALSE])))
# CHECK-NEXT: [1] 10 12
print(suppressWarnings(dim(m_base[c(1L, 3L), 4L, drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[c(1L, 3L), 4L, drop = FALSE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(as.integer(m_base[c(1L, 3L), c(2L, 3L), drop = TRUE])))
# CHECK-NEXT: [1] 4 6 7 9
print(suppressWarnings(dim(m_base[c(1L, 3L), c(2L, 3L), drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[c(1L, 3L), c(2L, 3L), drop = TRUE])))
# CHECK-NEXT: [1] 4
print(suppressWarnings(as.integer(m_base[c(1L, 3L), c(2L, 3L), drop = FALSE])))
# CHECK-NEXT: [1] 4 6 7 9
print(suppressWarnings(dim(m_base[c(1L, 3L), c(2L, 3L), drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[c(1L, 3L), c(2L, 3L), drop = FALSE])))
# CHECK-NEXT: [1] 4
print(suppressWarnings(as.integer(m_base[c(1L, 3L), -1L, drop = TRUE])))
# CHECK-NEXT: [1]  4  6  7  9 10 12
print(suppressWarnings(dim(m_base[c(1L, 3L), -1L, drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[c(1L, 3L), -1L, drop = TRUE])))
# CHECK-NEXT: [1] 6
print(suppressWarnings(as.integer(m_base[c(1L, 3L), -1L, drop = FALSE])))
# CHECK-NEXT: [1]  4  6  7  9 10 12
print(suppressWarnings(dim(m_base[c(1L, 3L), -1L, drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[c(1L, 3L), -1L, drop = FALSE])))
# CHECK-NEXT: [1] 6
print(suppressWarnings(as.integer(m_base[c(1L, 3L), c(FALSE, TRUE, FALSE, TRUE), drop = TRUE])))
# CHECK-NEXT: [1]  4  6 10 12
print(suppressWarnings(dim(m_base[c(1L, 3L), c(FALSE, TRUE, FALSE, TRUE), drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[c(1L, 3L), c(FALSE, TRUE, FALSE, TRUE), drop = TRUE])))
# CHECK-NEXT: [1] 4
print(suppressWarnings(as.integer(m_base[c(1L, 3L), c(FALSE, TRUE, FALSE, TRUE), drop = FALSE])))
# CHECK-NEXT: [1]  4  6 10 12
print(suppressWarnings(dim(m_base[c(1L, 3L), c(FALSE, TRUE, FALSE, TRUE), drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[c(1L, 3L), c(FALSE, TRUE, FALSE, TRUE), drop = FALSE])))
# CHECK-NEXT: [1] 4
print(suppressWarnings(as.integer(m_base[c(1L, 3L), integer(0), drop = TRUE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[c(1L, 3L), integer(0), drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[c(1L, 3L), integer(0), drop = TRUE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[c(1L, 3L), integer(0), drop = FALSE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[c(1L, 3L), integer(0), drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[c(1L, 3L), integer(0), drop = FALSE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[-2L, 1L, drop = TRUE])))
# CHECK-NEXT: [1] 1 3
print(suppressWarnings(dim(m_base[-2L, 1L, drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(length(m_base[-2L, 1L, drop = TRUE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(as.integer(m_base[-2L, 1L, drop = FALSE])))
# CHECK-NEXT: [1] 1 3
print(suppressWarnings(dim(m_base[-2L, 1L, drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[-2L, 1L, drop = FALSE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(as.integer(m_base[-2L, 4L, drop = TRUE])))
# CHECK-NEXT: [1] 10 12
print(suppressWarnings(dim(m_base[-2L, 4L, drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(length(m_base[-2L, 4L, drop = TRUE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(as.integer(m_base[-2L, 4L, drop = FALSE])))
# CHECK-NEXT: [1] 10 12
print(suppressWarnings(dim(m_base[-2L, 4L, drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[-2L, 4L, drop = FALSE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(as.integer(m_base[-2L, c(2L, 3L), drop = TRUE])))
# CHECK-NEXT: [1] 4 6 7 9
print(suppressWarnings(dim(m_base[-2L, c(2L, 3L), drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[-2L, c(2L, 3L), drop = TRUE])))
# CHECK-NEXT: [1] 4
print(suppressWarnings(as.integer(m_base[-2L, c(2L, 3L), drop = FALSE])))
# CHECK-NEXT: [1] 4 6 7 9
print(suppressWarnings(dim(m_base[-2L, c(2L, 3L), drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[-2L, c(2L, 3L), drop = FALSE])))
# CHECK-NEXT: [1] 4
print(suppressWarnings(as.integer(m_base[-2L, -1L, drop = TRUE])))
# CHECK-NEXT: [1]  4  6  7  9 10 12
print(suppressWarnings(dim(m_base[-2L, -1L, drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[-2L, -1L, drop = TRUE])))
# CHECK-NEXT: [1] 6
print(suppressWarnings(as.integer(m_base[-2L, -1L, drop = FALSE])))
# CHECK-NEXT: [1]  4  6  7  9 10 12
print(suppressWarnings(dim(m_base[-2L, -1L, drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[-2L, -1L, drop = FALSE])))
# CHECK-NEXT: [1] 6
print(suppressWarnings(as.integer(m_base[-2L, c(FALSE, TRUE, FALSE, TRUE), drop = TRUE])))
# CHECK-NEXT: [1]  4  6 10 12
print(suppressWarnings(dim(m_base[-2L, c(FALSE, TRUE, FALSE, TRUE), drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[-2L, c(FALSE, TRUE, FALSE, TRUE), drop = TRUE])))
# CHECK-NEXT: [1] 4
print(suppressWarnings(as.integer(m_base[-2L, c(FALSE, TRUE, FALSE, TRUE), drop = FALSE])))
# CHECK-NEXT: [1]  4  6 10 12
print(suppressWarnings(dim(m_base[-2L, c(FALSE, TRUE, FALSE, TRUE), drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[-2L, c(FALSE, TRUE, FALSE, TRUE), drop = FALSE])))
# CHECK-NEXT: [1] 4
print(suppressWarnings(as.integer(m_base[-2L, integer(0), drop = TRUE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[-2L, integer(0), drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[-2L, integer(0), drop = TRUE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[-2L, integer(0), drop = FALSE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[-2L, integer(0), drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[-2L, integer(0), drop = FALSE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[c(TRUE, FALSE, TRUE), 1L, drop = TRUE])))
# CHECK-NEXT: [1] 1 3
print(suppressWarnings(dim(m_base[c(TRUE, FALSE, TRUE), 1L, drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(length(m_base[c(TRUE, FALSE, TRUE), 1L, drop = TRUE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(as.integer(m_base[c(TRUE, FALSE, TRUE), 1L, drop = FALSE])))
# CHECK-NEXT: [1] 1 3
print(suppressWarnings(dim(m_base[c(TRUE, FALSE, TRUE), 1L, drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[c(TRUE, FALSE, TRUE), 1L, drop = FALSE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(as.integer(m_base[c(TRUE, FALSE, TRUE), 4L, drop = TRUE])))
# CHECK-NEXT: [1] 10 12
print(suppressWarnings(dim(m_base[c(TRUE, FALSE, TRUE), 4L, drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(length(m_base[c(TRUE, FALSE, TRUE), 4L, drop = TRUE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(as.integer(m_base[c(TRUE, FALSE, TRUE), 4L, drop = FALSE])))
# CHECK-NEXT: [1] 10 12
print(suppressWarnings(dim(m_base[c(TRUE, FALSE, TRUE), 4L, drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[c(TRUE, FALSE, TRUE), 4L, drop = FALSE])))
# CHECK-NEXT: [1] 2
print(suppressWarnings(as.integer(m_base[c(TRUE, FALSE, TRUE), c(2L, 3L), drop = TRUE])))
# CHECK-NEXT: [1] 4 6 7 9
print(suppressWarnings(dim(m_base[c(TRUE, FALSE, TRUE), c(2L, 3L), drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[c(TRUE, FALSE, TRUE), c(2L, 3L), drop = TRUE])))
# CHECK-NEXT: [1] 4
print(suppressWarnings(as.integer(m_base[c(TRUE, FALSE, TRUE), c(2L, 3L), drop = FALSE])))
# CHECK-NEXT: [1] 4 6 7 9
print(suppressWarnings(dim(m_base[c(TRUE, FALSE, TRUE), c(2L, 3L), drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[c(TRUE, FALSE, TRUE), c(2L, 3L), drop = FALSE])))
# CHECK-NEXT: [1] 4
print(suppressWarnings(as.integer(m_base[c(TRUE, FALSE, TRUE), -1L, drop = TRUE])))
# CHECK-NEXT: [1]  4  6  7  9 10 12
print(suppressWarnings(dim(m_base[c(TRUE, FALSE, TRUE), -1L, drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[c(TRUE, FALSE, TRUE), -1L, drop = TRUE])))
# CHECK-NEXT: [1] 6
print(suppressWarnings(as.integer(m_base[c(TRUE, FALSE, TRUE), -1L, drop = FALSE])))
# CHECK-NEXT: [1]  4  6  7  9 10 12
print(suppressWarnings(dim(m_base[c(TRUE, FALSE, TRUE), -1L, drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[c(TRUE, FALSE, TRUE), -1L, drop = FALSE])))
# CHECK-NEXT: [1] 6
print(suppressWarnings(as.integer(m_base[c(TRUE, FALSE, TRUE), c(FALSE, TRUE, FALSE, TRUE), drop = TRUE])))
# CHECK-NEXT: [1]  4  6 10 12
print(suppressWarnings(dim(m_base[c(TRUE, FALSE, TRUE), c(FALSE, TRUE, FALSE, TRUE), drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[c(TRUE, FALSE, TRUE), c(FALSE, TRUE, FALSE, TRUE), drop = TRUE])))
# CHECK-NEXT: [1] 4
print(suppressWarnings(as.integer(m_base[c(TRUE, FALSE, TRUE), c(FALSE, TRUE, FALSE, TRUE), drop = FALSE])))
# CHECK-NEXT: [1]  4  6 10 12
print(suppressWarnings(dim(m_base[c(TRUE, FALSE, TRUE), c(FALSE, TRUE, FALSE, TRUE), drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[c(TRUE, FALSE, TRUE), c(FALSE, TRUE, FALSE, TRUE), drop = FALSE])))
# CHECK-NEXT: [1] 4
print(suppressWarnings(as.integer(m_base[c(TRUE, FALSE, TRUE), integer(0), drop = TRUE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[c(TRUE, FALSE, TRUE), integer(0), drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[c(TRUE, FALSE, TRUE), integer(0), drop = TRUE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[c(TRUE, FALSE, TRUE), integer(0), drop = FALSE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[c(TRUE, FALSE, TRUE), integer(0), drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[c(TRUE, FALSE, TRUE), integer(0), drop = FALSE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[integer(0), 1L, drop = TRUE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[integer(0), 1L, drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(length(m_base[integer(0), 1L, drop = TRUE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[integer(0), 1L, drop = FALSE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[integer(0), 1L, drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[integer(0), 1L, drop = FALSE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[integer(0), 4L, drop = TRUE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[integer(0), 4L, drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(length(m_base[integer(0), 4L, drop = TRUE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[integer(0), 4L, drop = FALSE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[integer(0), 4L, drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[integer(0), 4L, drop = FALSE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[integer(0), c(2L, 3L), drop = TRUE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[integer(0), c(2L, 3L), drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[integer(0), c(2L, 3L), drop = TRUE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[integer(0), c(2L, 3L), drop = FALSE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[integer(0), c(2L, 3L), drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[integer(0), c(2L, 3L), drop = FALSE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[integer(0), -1L, drop = TRUE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[integer(0), -1L, drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[integer(0), -1L, drop = TRUE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[integer(0), -1L, drop = FALSE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[integer(0), -1L, drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[integer(0), -1L, drop = FALSE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[integer(0), c(FALSE, TRUE, FALSE, TRUE), drop = TRUE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[integer(0), c(FALSE, TRUE, FALSE, TRUE), drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[integer(0), c(FALSE, TRUE, FALSE, TRUE), drop = TRUE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[integer(0), c(FALSE, TRUE, FALSE, TRUE), drop = FALSE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[integer(0), c(FALSE, TRUE, FALSE, TRUE), drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[integer(0), c(FALSE, TRUE, FALSE, TRUE), drop = FALSE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[integer(0), integer(0), drop = TRUE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[integer(0), integer(0), drop = TRUE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[integer(0), integer(0), drop = TRUE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings(as.integer(m_base[integer(0), integer(0), drop = FALSE])))
# CHECK-NEXT: integer(0)
print(suppressWarnings(dim(m_base[integer(0), integer(0), drop = FALSE]) |> is.null()))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(length(m_base[integer(0), integer(0), drop = FALSE])))
# CHECK-NEXT: [1] 0
print(suppressWarnings({ tmp <- v_int; tmp[1L] <- 99L; unname(tmp) }))
# CHECK-NEXT: [1] 99 20 30 40 50
print(suppressWarnings({ tmp <- v_int; tmp[1L] <- 99L; typeof(tmp) }))
# CHECK-NEXT: [1] "integer"
print(suppressWarnings({ tmp <- v_dbl; tmp[1L] <- 99L; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE  TRUE FALSE FALSE
print(suppressWarnings({ tmp <- v_int; tmp[1L] <- NA_integer_; unname(tmp) }))
# CHECK-NEXT: [1] NA 20 30 40 50
print(suppressWarnings({ tmp <- v_int; tmp[1L] <- NA_integer_; typeof(tmp) }))
# CHECK-NEXT: [1] "integer"
print(suppressWarnings({ tmp <- v_dbl; tmp[1L] <- NA_integer_; is.na(unname(tmp)) }))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE FALSE
print(suppressWarnings({ tmp <- v_int; tmp[1L] <- 2.5; unname(tmp) }))
# CHECK-NEXT: [1]  2.5 20.0 30.0 40.0 50.0
print(suppressWarnings({ tmp <- v_int; tmp[1L] <- 2.5; typeof(tmp) }))
# CHECK-NEXT: [1] "double"
print(suppressWarnings({ tmp <- v_dbl; tmp[1L] <- 2.5; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE  TRUE FALSE FALSE
print(suppressWarnings({ tmp <- v_int; tmp[1L] <- 0L; unname(tmp) }))
# CHECK-NEXT: [1]  0 20 30 40 50
print(suppressWarnings({ tmp <- v_int; tmp[1L] <- 0L; typeof(tmp) }))
# CHECK-NEXT: [1] "integer"
print(suppressWarnings({ tmp <- v_dbl; tmp[1L] <- 0L; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE  TRUE FALSE FALSE
print(suppressWarnings({ tmp <- v_int; tmp[3L] <- 99L; unname(tmp) }))
# CHECK-NEXT: [1] 10 20 99 40 50
print(suppressWarnings({ tmp <- v_int; tmp[3L] <- 99L; typeof(tmp) }))
# CHECK-NEXT: [1] "integer"
print(suppressWarnings({ tmp <- v_dbl; tmp[3L] <- 99L; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE  TRUE FALSE FALSE
print(suppressWarnings({ tmp <- v_int; tmp[3L] <- NA_integer_; unname(tmp) }))
# CHECK-NEXT: [1] 10 20 NA 40 50
print(suppressWarnings({ tmp <- v_int; tmp[3L] <- NA_integer_; typeof(tmp) }))
# CHECK-NEXT: [1] "integer"
print(suppressWarnings({ tmp <- v_dbl; tmp[3L] <- NA_integer_; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE  TRUE  TRUE FALSE
print(suppressWarnings({ tmp <- v_int; tmp[3L] <- 2.5; unname(tmp) }))
# CHECK-NEXT: [1] 10.0 20.0  2.5 40.0 50.0
print(suppressWarnings({ tmp <- v_int; tmp[3L] <- 2.5; typeof(tmp) }))
# CHECK-NEXT: [1] "double"
print(suppressWarnings({ tmp <- v_dbl; tmp[3L] <- 2.5; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE  TRUE FALSE FALSE
print(suppressWarnings({ tmp <- v_int; tmp[3L] <- 0L; unname(tmp) }))
# CHECK-NEXT: [1] 10 20  0 40 50
print(suppressWarnings({ tmp <- v_int; tmp[3L] <- 0L; typeof(tmp) }))
# CHECK-NEXT: [1] "integer"
print(suppressWarnings({ tmp <- v_dbl; tmp[3L] <- 0L; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE  TRUE FALSE FALSE
print(suppressWarnings({ tmp <- v_int; tmp[5L] <- 99L; unname(tmp) }))
# CHECK-NEXT: [1] 10 20 30 40 99
print(suppressWarnings({ tmp <- v_int; tmp[5L] <- 99L; typeof(tmp) }))
# CHECK-NEXT: [1] "integer"
print(suppressWarnings({ tmp <- v_dbl; tmp[5L] <- 99L; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE  TRUE FALSE FALSE FALSE
print(suppressWarnings({ tmp <- v_int; tmp[5L] <- NA_integer_; unname(tmp) }))
# CHECK-NEXT: [1] 10 20 30 40 NA
print(suppressWarnings({ tmp <- v_int; tmp[5L] <- NA_integer_; typeof(tmp) }))
# CHECK-NEXT: [1] "integer"
print(suppressWarnings({ tmp <- v_dbl; tmp[5L] <- NA_integer_; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE  TRUE FALSE FALSE  TRUE
print(suppressWarnings({ tmp <- v_int; tmp[5L] <- 2.5; unname(tmp) }))
# CHECK-NEXT: [1] 10.0 20.0 30.0 40.0  2.5
print(suppressWarnings({ tmp <- v_int; tmp[5L] <- 2.5; typeof(tmp) }))
# CHECK-NEXT: [1] "double"
print(suppressWarnings({ tmp <- v_dbl; tmp[5L] <- 2.5; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE  TRUE FALSE FALSE FALSE
print(suppressWarnings({ tmp <- v_int; tmp[5L] <- 0L; unname(tmp) }))
# CHECK-NEXT: [1] 10 20 30 40  0
print(suppressWarnings({ tmp <- v_int; tmp[5L] <- 0L; typeof(tmp) }))
# CHECK-NEXT: [1] "integer"
print(suppressWarnings({ tmp <- v_dbl; tmp[5L] <- 0L; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE  TRUE FALSE FALSE FALSE
print(suppressWarnings({ tmp <- v_int; tmp[7L] <- 99L; unname(tmp) }))
# CHECK-NEXT: [1] 10 20 30 40 50 NA 99
print(suppressWarnings({ tmp <- v_int; tmp[7L] <- 99L; typeof(tmp) }))
# CHECK-NEXT: [1] "integer"
print(suppressWarnings({ tmp <- v_dbl; tmp[7L] <- 99L; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE  TRUE FALSE FALSE  TRUE  TRUE FALSE
print(suppressWarnings({ tmp <- v_int; tmp[7L] <- NA_integer_; unname(tmp) }))
# CHECK-NEXT: [1] 10 20 30 40 50 NA NA
print(suppressWarnings({ tmp <- v_int; tmp[7L] <- NA_integer_; typeof(tmp) }))
# CHECK-NEXT: [1] "integer"
print(suppressWarnings({ tmp <- v_dbl; tmp[7L] <- NA_integer_; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE  TRUE FALSE FALSE  TRUE  TRUE  TRUE
print(suppressWarnings({ tmp <- v_int; tmp[7L] <- 2.5; unname(tmp) }))
# CHECK-NEXT: [1] 10.0 20.0 30.0 40.0 50.0   NA  2.5
print(suppressWarnings({ tmp <- v_int; tmp[7L] <- 2.5; typeof(tmp) }))
# CHECK-NEXT: [1] "double"
print(suppressWarnings({ tmp <- v_dbl; tmp[7L] <- 2.5; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE  TRUE FALSE FALSE  TRUE  TRUE FALSE
print(suppressWarnings({ tmp <- v_int; tmp[7L] <- 0L; unname(tmp) }))
# CHECK-NEXT: [1] 10 20 30 40 50 NA  0
print(suppressWarnings({ tmp <- v_int; tmp[7L] <- 0L; typeof(tmp) }))
# CHECK-NEXT: [1] "integer"
print(suppressWarnings({ tmp <- v_dbl; tmp[7L] <- 0L; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE  TRUE FALSE FALSE  TRUE  TRUE FALSE
print(suppressWarnings({ tmp <- v_int; tmp[c(2L, 4L)] <- 99L; unname(tmp) }))
# CHECK-NEXT: [1] 10 99 30 99 50
print(suppressWarnings({ tmp <- v_int; tmp[c(2L, 4L)] <- 99L; typeof(tmp) }))
# CHECK-NEXT: [1] "integer"
print(suppressWarnings({ tmp <- v_dbl; tmp[c(2L, 4L)] <- 99L; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE FALSE FALSE FALSE
print(suppressWarnings({ tmp <- v_int; tmp[c(2L, 4L)] <- NA_integer_; unname(tmp) }))
# CHECK-NEXT: [1] 10 NA 30 NA 50
print(suppressWarnings({ tmp <- v_int; tmp[c(2L, 4L)] <- NA_integer_; typeof(tmp) }))
# CHECK-NEXT: [1] "integer"
print(suppressWarnings({ tmp <- v_dbl; tmp[c(2L, 4L)] <- NA_integer_; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE  TRUE FALSE  TRUE
print(suppressWarnings({ tmp <- v_int; tmp[c(2L, 4L)] <- 2.5; unname(tmp) }))
# CHECK-NEXT: [1] 10.0  2.5 30.0  2.5 50.0
print(suppressWarnings({ tmp <- v_int; tmp[c(2L, 4L)] <- 2.5; typeof(tmp) }))
# CHECK-NEXT: [1] "double"
print(suppressWarnings({ tmp <- v_dbl; tmp[c(2L, 4L)] <- 2.5; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE FALSE FALSE FALSE
print(suppressWarnings({ tmp <- v_int; tmp[c(2L, 4L)] <- 0L; unname(tmp) }))
# CHECK-NEXT: [1] 10  0 30  0 50
print(suppressWarnings({ tmp <- v_int; tmp[c(2L, 4L)] <- 0L; typeof(tmp) }))
# CHECK-NEXT: [1] "integer"
print(suppressWarnings({ tmp <- v_dbl; tmp[c(2L, 4L)] <- 0L; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE FALSE FALSE FALSE
print(suppressWarnings({ tmp <- v_int; tmp[c(TRUE, FALSE, TRUE, FALSE, TRUE)] <- 99L; unname(tmp) }))
# CHECK-NEXT: [1] 99 20 99 40 99
print(suppressWarnings({ tmp <- v_int; tmp[c(TRUE, FALSE, TRUE, FALSE, TRUE)] <- 99L; typeof(tmp) }))
# CHECK-NEXT: [1] "integer"
print(suppressWarnings({ tmp <- v_dbl; tmp[c(TRUE, FALSE, TRUE, FALSE, TRUE)] <- 99L; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE  TRUE FALSE FALSE FALSE
print(suppressWarnings({ tmp <- v_int; tmp[c(TRUE, FALSE, TRUE, FALSE, TRUE)] <- NA_integer_; unname(tmp) }))
# CHECK-NEXT: [1] NA 20 NA 40 NA
print(suppressWarnings({ tmp <- v_int; tmp[c(TRUE, FALSE, TRUE, FALSE, TRUE)] <- NA_integer_; typeof(tmp) }))
# CHECK-NEXT: [1] "integer"
print(suppressWarnings({ tmp <- v_dbl; tmp[c(TRUE, FALSE, TRUE, FALSE, TRUE)] <- NA_integer_; is.na(unname(tmp)) }))
# CHECK-NEXT: [1]  TRUE  TRUE  TRUE FALSE  TRUE
print(suppressWarnings({ tmp <- v_int; tmp[c(TRUE, FALSE, TRUE, FALSE, TRUE)] <- 2.5; unname(tmp) }))
# CHECK-NEXT: [1]  2.5 20.0  2.5 40.0  2.5
print(suppressWarnings({ tmp <- v_int; tmp[c(TRUE, FALSE, TRUE, FALSE, TRUE)] <- 2.5; typeof(tmp) }))
# CHECK-NEXT: [1] "double"
print(suppressWarnings({ tmp <- v_dbl; tmp[c(TRUE, FALSE, TRUE, FALSE, TRUE)] <- 2.5; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE  TRUE FALSE FALSE FALSE
print(suppressWarnings({ tmp <- v_int; tmp[c(TRUE, FALSE, TRUE, FALSE, TRUE)] <- 0L; unname(tmp) }))
# CHECK-NEXT: [1]  0 20  0 40  0
print(suppressWarnings({ tmp <- v_int; tmp[c(TRUE, FALSE, TRUE, FALSE, TRUE)] <- 0L; typeof(tmp) }))
# CHECK-NEXT: [1] "integer"
print(suppressWarnings({ tmp <- v_dbl; tmp[c(TRUE, FALSE, TRUE, FALSE, TRUE)] <- 0L; is.na(unname(tmp)) }))
# CHECK-NEXT: [1] FALSE  TRUE FALSE FALSE FALSE
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 10L; sum(m) }))
# CHECK-NEXT: [1] 83
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 20L; sum(m) }))
# CHECK-NEXT: [1] 89
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 30L; sum(m) }))
# CHECK-NEXT: [1] 98
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 40L; sum(m) }))
# CHECK-NEXT: [1] 116
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 50L; sum(m) }))
# CHECK-NEXT: [1] 122
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 60L; sum(m) }))
# CHECK-NEXT: [1] 131
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 70L; sum(m) }))
# CHECK-NEXT: [1] 137
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 80L; sum(m) }))
# CHECK-NEXT: [1] 155
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 90L; sum(m) }))
# CHECK-NEXT: [1] 164
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 100L; sum(m) }))
# CHECK-NEXT: [1] 170
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 110L; sum(m) }))
# CHECK-NEXT: [1] 176
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 120L; sum(m) }))
# CHECK-NEXT: [1] 197
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 130L; sum(m) }))
# CHECK-NEXT: [1] 203
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 140L; sum(m) }))
# CHECK-NEXT: [1] 209
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 150L; sum(m) }))
# CHECK-NEXT: [1] 218
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 160L; sum(m) }))
# CHECK-NEXT: [1] 236
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 170L; sum(m) }))
# CHECK-NEXT: [1] 242
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 180L; sum(m) }))
# CHECK-NEXT: [1] 251
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 190L; sum(m) }))
# CHECK-NEXT: [1] 257
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 200L; sum(m) }))
# CHECK-NEXT: [1] 275
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 210L; sum(m) }))
# CHECK-NEXT: [1] 284
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 220L; sum(m) }))
# CHECK-NEXT: [1] 290
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 230L; sum(m) }))
# CHECK-NEXT: [1] 296
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 240L; sum(m) }))
# CHECK-NEXT: [1] 317
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 250L; sum(m) }))
# CHECK-NEXT: [1] 323
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 260L; sum(m) }))
# CHECK-NEXT: [1] 329
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 270L; sum(m) }))
# CHECK-NEXT: [1] 338
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 280L; sum(m) }))
# CHECK-NEXT: [1] 356
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 290L; sum(m) }))
# CHECK-NEXT: [1] 362
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 300L; sum(m) }))
# CHECK-NEXT: [1] 371
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 310L; sum(m) }))
# CHECK-NEXT: [1] 377
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 320L; sum(m) }))
# CHECK-NEXT: [1] 395
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 330L; sum(m) }))
# CHECK-NEXT: [1] 404
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 340L; sum(m) }))
# CHECK-NEXT: [1] 410
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 350L; sum(m) }))
# CHECK-NEXT: [1] 416
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 360L; sum(m) }))
# CHECK-NEXT: [1] 437
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 370L; sum(m) }))
# CHECK-NEXT: [1] 443
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 380L; sum(m) }))
# CHECK-NEXT: [1] 449
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 390L; sum(m) }))
# CHECK-NEXT: [1] 458
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 400L; sum(m) }))
# CHECK-NEXT: [1] 476
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 410L; sum(m) }))
# CHECK-NEXT: [1] 482
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 420L; sum(m) }))
# CHECK-NEXT: [1] 491
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 430L; sum(m) }))
# CHECK-NEXT: [1] 497
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 440L; sum(m) }))
# CHECK-NEXT: [1] 515
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 450L; sum(m) }))
# CHECK-NEXT: [1] 524
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 460L; sum(m) }))
# CHECK-NEXT: [1] 530
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 470L; sum(m) }))
# CHECK-NEXT: [1] 536
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 480L; sum(m) }))
# CHECK-NEXT: [1] 557
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 490L; sum(m) }))
# CHECK-NEXT: [1] 563
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 500L; sum(m) }))
# CHECK-NEXT: [1] 569
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 510L; sum(m) }))
# CHECK-NEXT: [1] 578
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 520L; sum(m) }))
# CHECK-NEXT: [1] 596
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 530L; sum(m) }))
# CHECK-NEXT: [1] 602
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 540L; sum(m) }))
# CHECK-NEXT: [1] 611
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 550L; sum(m) }))
# CHECK-NEXT: [1] 617
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 560L; sum(m) }))
# CHECK-NEXT: [1] 635
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 570L; sum(m) }))
# CHECK-NEXT: [1] 644
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 580L; sum(m) }))
# CHECK-NEXT: [1] 650
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 590L; sum(m) }))
# CHECK-NEXT: [1] 656
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 600L; sum(m) }))
# CHECK-NEXT: [1] 677
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 610L; sum(m) }))
# CHECK-NEXT: [1] 683
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 620L; sum(m) }))
# CHECK-NEXT: [1] 689
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 630L; sum(m) }))
# CHECK-NEXT: [1] 698
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 640L; sum(m) }))
# CHECK-NEXT: [1] 716
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 650L; sum(m) }))
# CHECK-NEXT: [1] 722
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 660L; sum(m) }))
# CHECK-NEXT: [1] 731
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 670L; sum(m) }))
# CHECK-NEXT: [1] 737
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 680L; sum(m) }))
# CHECK-NEXT: [1] 755
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 690L; sum(m) }))
# CHECK-NEXT: [1] 764
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 700L; sum(m) }))
# CHECK-NEXT: [1] 770
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 710L; sum(m) }))
# CHECK-NEXT: [1] 776
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 720L; sum(m) }))
# CHECK-NEXT: [1] 797
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 730L; sum(m) }))
# CHECK-NEXT: [1] 803
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 740L; sum(m) }))
# CHECK-NEXT: [1] 809
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 750L; sum(m) }))
# CHECK-NEXT: [1] 818
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 760L; sum(m) }))
# CHECK-NEXT: [1] 836
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 770L; sum(m) }))
# CHECK-NEXT: [1] 842
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 780L; sum(m) }))
# CHECK-NEXT: [1] 851
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 790L; sum(m) }))
# CHECK-NEXT: [1] 857
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 800L; sum(m) }))
# CHECK-NEXT: [1] 875
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 810L; sum(m) }))
# CHECK-NEXT: [1] 884
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 820L; sum(m) }))
# CHECK-NEXT: [1] 890
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 830L; sum(m) }))
# CHECK-NEXT: [1] 896
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 840L; sum(m) }))
# CHECK-NEXT: [1] 917
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 850L; sum(m) }))
# CHECK-NEXT: [1] 923
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 860L; sum(m) }))
# CHECK-NEXT: [1] 929
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 870L; sum(m) }))
# CHECK-NEXT: [1] 938
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 880L; sum(m) }))
# CHECK-NEXT: [1] 956
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 890L; sum(m) }))
# CHECK-NEXT: [1] 962
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 900L; sum(m) }))
# CHECK-NEXT: [1] 971
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 910L; sum(m) }))
# CHECK-NEXT: [1] 977
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 920L; sum(m) }))
# CHECK-NEXT: [1] 995
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 930L; sum(m) }))
# CHECK-NEXT: [1] 1004
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 940L; sum(m) }))
# CHECK-NEXT: [1] 1010
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 950L; sum(m) }))
# CHECK-NEXT: [1] 1016
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 960L; sum(m) }))
# CHECK-NEXT: [1] 1037
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 970L; sum(m) }))
# CHECK-NEXT: [1] 1043
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 980L; sum(m) }))
# CHECK-NEXT: [1] 1049
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 990L; sum(m) }))
# CHECK-NEXT: [1] 1058
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 1000L; sum(m) }))
# CHECK-NEXT: [1] 1076
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 1010L; sum(m) }))
# CHECK-NEXT: [1] 1082
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 1020L; sum(m) }))
# CHECK-NEXT: [1] 1091
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 1030L; sum(m) }))
# CHECK-NEXT: [1] 1097
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 1040L; sum(m) }))
# CHECK-NEXT: [1] 1115
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 1050L; sum(m) }))
# CHECK-NEXT: [1] 1124
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 1060L; sum(m) }))
# CHECK-NEXT: [1] 1130
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 1070L; sum(m) }))
# CHECK-NEXT: [1] 1136
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 1080L; sum(m) }))
# CHECK-NEXT: [1] 1157
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 1090L; sum(m) }))
# CHECK-NEXT: [1] 1163
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 1100L; sum(m) }))
# CHECK-NEXT: [1] 1169
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 1110L; sum(m) }))
# CHECK-NEXT: [1] 1178
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 1120L; sum(m) }))
# CHECK-NEXT: [1] 1196
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 1130L; sum(m) }))
# CHECK-NEXT: [1] 1202
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 1140L; sum(m) }))
# CHECK-NEXT: [1] 1211
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 1150L; sum(m) }))
# CHECK-NEXT: [1] 1217
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 1160L; sum(m) }))
# CHECK-NEXT: [1] 1235
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 1170L; sum(m) }))
# CHECK-NEXT: [1] 1244
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 1180L; sum(m) }))
# CHECK-NEXT: [1] 1250
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 1190L; sum(m) }))
# CHECK-NEXT: [1] 1256
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 1200L; sum(m) }))
# CHECK-NEXT: [1] 1277
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 1210L; sum(m) }))
# CHECK-NEXT: [1] 1283
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 1220L; sum(m) }))
# CHECK-NEXT: [1] 1289
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 1230L; sum(m) }))
# CHECK-NEXT: [1] 1298
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 1240L; sum(m) }))
# CHECK-NEXT: [1] 1316
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 1250L; sum(m) }))
# CHECK-NEXT: [1] 1322
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 1260L; sum(m) }))
# CHECK-NEXT: [1] 1331
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 1270L; sum(m) }))
# CHECK-NEXT: [1] 1337
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 1280L; sum(m) }))
# CHECK-NEXT: [1] 1355
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 1290L; sum(m) }))
# CHECK-NEXT: [1] 1364
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 1300L; sum(m) }))
# CHECK-NEXT: [1] 1370
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 1310L; sum(m) }))
# CHECK-NEXT: [1] 1376
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 1320L; sum(m) }))
# CHECK-NEXT: [1] 1397
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 1330L; sum(m) }))
# CHECK-NEXT: [1] 1403
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 1340L; sum(m) }))
# CHECK-NEXT: [1] 1409
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 1350L; sum(m) }))
# CHECK-NEXT: [1] 1418
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 1360L; sum(m) }))
# CHECK-NEXT: [1] 1436
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 1370L; sum(m) }))
# CHECK-NEXT: [1] 1442
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 1380L; sum(m) }))
# CHECK-NEXT: [1] 1451
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 1390L; sum(m) }))
# CHECK-NEXT: [1] 1457
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 1400L; sum(m) }))
# CHECK-NEXT: [1] 1475
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 1410L; sum(m) }))
# CHECK-NEXT: [1] 1484
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 1420L; sum(m) }))
# CHECK-NEXT: [1] 1490
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 1430L; sum(m) }))
# CHECK-NEXT: [1] 1496
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 1440L; sum(m) }))
# CHECK-NEXT: [1] 1517
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 1450L; sum(m) }))
# CHECK-NEXT: [1] 1523
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 1460L; sum(m) }))
# CHECK-NEXT: [1] 1529
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 1470L; sum(m) }))
# CHECK-NEXT: [1] 1538
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 1480L; sum(m) }))
# CHECK-NEXT: [1] 1556
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 1490L; sum(m) }))
# CHECK-NEXT: [1] 1562
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 1500L; sum(m) }))
# CHECK-NEXT: [1] 1571
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 1510L; sum(m) }))
# CHECK-NEXT: [1] 1577
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 1520L; sum(m) }))
# CHECK-NEXT: [1] 1595
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 1530L; sum(m) }))
# CHECK-NEXT: [1] 1604
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 1540L; sum(m) }))
# CHECK-NEXT: [1] 1610
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 1550L; sum(m) }))
# CHECK-NEXT: [1] 1616
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 1560L; sum(m) }))
# CHECK-NEXT: [1] 1637
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 1570L; sum(m) }))
# CHECK-NEXT: [1] 1643
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 1580L; sum(m) }))
# CHECK-NEXT: [1] 1649
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 1590L; sum(m) }))
# CHECK-NEXT: [1] 1658
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 1600L; sum(m) }))
# CHECK-NEXT: [1] 1676
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 1610L; sum(m) }))
# CHECK-NEXT: [1] 1682
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 1620L; sum(m) }))
# CHECK-NEXT: [1] 1691
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 1630L; sum(m) }))
# CHECK-NEXT: [1] 1697
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 1640L; sum(m) }))
# CHECK-NEXT: [1] 1715
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 1650L; sum(m) }))
# CHECK-NEXT: [1] 1724
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 1660L; sum(m) }))
# CHECK-NEXT: [1] 1730
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 1670L; sum(m) }))
# CHECK-NEXT: [1] 1736
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 1680L; sum(m) }))
# CHECK-NEXT: [1] 1757
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 1690L; sum(m) }))
# CHECK-NEXT: [1] 1763
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 1700L; sum(m) }))
# CHECK-NEXT: [1] 1769
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 1710L; sum(m) }))
# CHECK-NEXT: [1] 1778
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 1720L; sum(m) }))
# CHECK-NEXT: [1] 1796
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 1730L; sum(m) }))
# CHECK-NEXT: [1] 1802
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 1740L; sum(m) }))
# CHECK-NEXT: [1] 1811
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 1750L; sum(m) }))
# CHECK-NEXT: [1] 1817
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 1760L; sum(m) }))
# CHECK-NEXT: [1] 1835
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 1770L; sum(m) }))
# CHECK-NEXT: [1] 1844
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 1780L; sum(m) }))
# CHECK-NEXT: [1] 1850
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 1790L; sum(m) }))
# CHECK-NEXT: [1] 1856
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 1800L; sum(m) }))
# CHECK-NEXT: [1] 1877
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 1810L; sum(m) }))
# CHECK-NEXT: [1] 1883
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 1820L; sum(m) }))
# CHECK-NEXT: [1] 1889
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 1830L; sum(m) }))
# CHECK-NEXT: [1] 1898
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 1840L; sum(m) }))
# CHECK-NEXT: [1] 1916
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 1850L; sum(m) }))
# CHECK-NEXT: [1] 1922
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 1860L; sum(m) }))
# CHECK-NEXT: [1] 1931
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 1870L; sum(m) }))
# CHECK-NEXT: [1] 1937
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 1880L; sum(m) }))
# CHECK-NEXT: [1] 1955
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 1890L; sum(m) }))
# CHECK-NEXT: [1] 1964
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 1900L; sum(m) }))
# CHECK-NEXT: [1] 1970
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 1910L; sum(m) }))
# CHECK-NEXT: [1] 1976
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 1920L; sum(m) }))
# CHECK-NEXT: [1] 1997
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 1930L; sum(m) }))
# CHECK-NEXT: [1] 2003
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 1940L; sum(m) }))
# CHECK-NEXT: [1] 2009
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 1950L; sum(m) }))
# CHECK-NEXT: [1] 2018
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 1960L; sum(m) }))
# CHECK-NEXT: [1] 2036
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 1970L; sum(m) }))
# CHECK-NEXT: [1] 2042
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 1980L; sum(m) }))
# CHECK-NEXT: [1] 2051
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 1990L; sum(m) }))
# CHECK-NEXT: [1] 2057
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 2000L; sum(m) }))
# CHECK-NEXT: [1] 2075
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 2010L; sum(m) }))
# CHECK-NEXT: [1] 2084
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 2020L; sum(m) }))
# CHECK-NEXT: [1] 2090
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 2030L; sum(m) }))
# CHECK-NEXT: [1] 2096
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 2040L; sum(m) }))
# CHECK-NEXT: [1] 2117
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 2050L; sum(m) }))
# CHECK-NEXT: [1] 2123
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 2060L; sum(m) }))
# CHECK-NEXT: [1] 2129
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 2070L; sum(m) }))
# CHECK-NEXT: [1] 2138
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 2080L; sum(m) }))
# CHECK-NEXT: [1] 2156
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 2090L; sum(m) }))
# CHECK-NEXT: [1] 2162
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 2100L; sum(m) }))
# CHECK-NEXT: [1] 2171
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 2110L; sum(m) }))
# CHECK-NEXT: [1] 2177
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 2120L; sum(m) }))
# CHECK-NEXT: [1] 2195
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 2130L; sum(m) }))
# CHECK-NEXT: [1] 2204
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 2140L; sum(m) }))
# CHECK-NEXT: [1] 2210
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 2150L; sum(m) }))
# CHECK-NEXT: [1] 2216
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 2160L; sum(m) }))
# CHECK-NEXT: [1] 2237
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 2170L; sum(m) }))
# CHECK-NEXT: [1] 2243
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 2180L; sum(m) }))
# CHECK-NEXT: [1] 2249
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 2190L; sum(m) }))
# CHECK-NEXT: [1] 2258
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 2200L; sum(m) }))
# CHECK-NEXT: [1] 2276
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 2210L; sum(m) }))
# CHECK-NEXT: [1] 2282
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 2220L; sum(m) }))
# CHECK-NEXT: [1] 2291
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 2230L; sum(m) }))
# CHECK-NEXT: [1] 2297
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 2240L; sum(m) }))
# CHECK-NEXT: [1] 2315
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 2250L; sum(m) }))
# CHECK-NEXT: [1] 2324
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 2260L; sum(m) }))
# CHECK-NEXT: [1] 2330
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 2270L; sum(m) }))
# CHECK-NEXT: [1] 2336
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 2280L; sum(m) }))
# CHECK-NEXT: [1] 2357
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 2290L; sum(m) }))
# CHECK-NEXT: [1] 2363
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 2300L; sum(m) }))
# CHECK-NEXT: [1] 2369
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 2310L; sum(m) }))
# CHECK-NEXT: [1] 2378
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 2320L; sum(m) }))
# CHECK-NEXT: [1] 2396
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 2330L; sum(m) }))
# CHECK-NEXT: [1] 2402
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 2340L; sum(m) }))
# CHECK-NEXT: [1] 2411
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 2350L; sum(m) }))
# CHECK-NEXT: [1] 2417
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 2360L; sum(m) }))
# CHECK-NEXT: [1] 2435
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 2370L; sum(m) }))
# CHECK-NEXT: [1] 2444
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 2380L; sum(m) }))
# CHECK-NEXT: [1] 2450
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 2390L; sum(m) }))
# CHECK-NEXT: [1] 2456
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 2400L; sum(m) }))
# CHECK-NEXT: [1] 2477
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 2410L; sum(m) }))
# CHECK-NEXT: [1] 2483
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 2420L; sum(m) }))
# CHECK-NEXT: [1] 2489
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 2430L; sum(m) }))
# CHECK-NEXT: [1] 2498
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 2440L; sum(m) }))
# CHECK-NEXT: [1] 2516
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 2450L; sum(m) }))
# CHECK-NEXT: [1] 2522
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 2460L; sum(m) }))
# CHECK-NEXT: [1] 2531
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 2470L; sum(m) }))
# CHECK-NEXT: [1] 2537
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 2480L; sum(m) }))
# CHECK-NEXT: [1] 2555
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 2490L; sum(m) }))
# CHECK-NEXT: [1] 2564
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 2500L; sum(m) }))
# CHECK-NEXT: [1] 2570
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 2510L; sum(m) }))
# CHECK-NEXT: [1] 2576
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 2520L; sum(m) }))
# CHECK-NEXT: [1] 2597
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 2530L; sum(m) }))
# CHECK-NEXT: [1] 2603
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 2540L; sum(m) }))
# CHECK-NEXT: [1] 2609
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 2550L; sum(m) }))
# CHECK-NEXT: [1] 2618
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 2560L; sum(m) }))
# CHECK-NEXT: [1] 2636
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 2570L; sum(m) }))
# CHECK-NEXT: [1] 2642
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 2580L; sum(m) }))
# CHECK-NEXT: [1] 2651
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 2590L; sum(m) }))
# CHECK-NEXT: [1] 2657
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 2600L; sum(m) }))
# CHECK-NEXT: [1] 2675
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 2610L; sum(m) }))
# CHECK-NEXT: [1] 2684
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 2620L; sum(m) }))
# CHECK-NEXT: [1] 2690
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 2630L; sum(m) }))
# CHECK-NEXT: [1] 2696
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 2640L; sum(m) }))
# CHECK-NEXT: [1] 2717
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 2650L; sum(m) }))
# CHECK-NEXT: [1] 2723
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 2660L; sum(m) }))
# CHECK-NEXT: [1] 2729
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 2670L; sum(m) }))
# CHECK-NEXT: [1] 2738
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 2680L; sum(m) }))
# CHECK-NEXT: [1] 2756
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 2690L; sum(m) }))
# CHECK-NEXT: [1] 2762
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 2700L; sum(m) }))
# CHECK-NEXT: [1] 2771
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 2710L; sum(m) }))
# CHECK-NEXT: [1] 2777
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 2720L; sum(m) }))
# CHECK-NEXT: [1] 2795
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 2730L; sum(m) }))
# CHECK-NEXT: [1] 2804
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 2740L; sum(m) }))
# CHECK-NEXT: [1] 2810
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 2750L; sum(m) }))
# CHECK-NEXT: [1] 2816
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 2760L; sum(m) }))
# CHECK-NEXT: [1] 2837
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 2770L; sum(m) }))
# CHECK-NEXT: [1] 2843
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 2780L; sum(m) }))
# CHECK-NEXT: [1] 2849
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 2790L; sum(m) }))
# CHECK-NEXT: [1] 2858
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 2800L; sum(m) }))
# CHECK-NEXT: [1] 2876
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 2810L; sum(m) }))
# CHECK-NEXT: [1] 2882
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 2820L; sum(m) }))
# CHECK-NEXT: [1] 2891
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 2830L; sum(m) }))
# CHECK-NEXT: [1] 2897
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 2840L; sum(m) }))
# CHECK-NEXT: [1] 2915
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 2850L; sum(m) }))
# CHECK-NEXT: [1] 2924
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 2860L; sum(m) }))
# CHECK-NEXT: [1] 2930
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 2870L; sum(m) }))
# CHECK-NEXT: [1] 2936
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
print(suppressWarnings({ m <- m_base; m[1L, 1L] <- 2880L; sum(m) }))
# CHECK-NEXT: [1] 2957
print(suppressWarnings(m_base[cbind(1L, 1L)]))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ m <- m_base; m[2L, 2L] <- 2890L; sum(m) }))
# CHECK-NEXT: [1] 2963
print(suppressWarnings(m_base[cbind(2L, 2L)]))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ m <- m_base; m[3L, 3L] <- 2900L; sum(m) }))
# CHECK-NEXT: [1] 2969
print(suppressWarnings(m_base[cbind(3L, 3L)]))
# CHECK-NEXT: [1] 9
print(suppressWarnings({ m <- m_base; m[1L, 4L] <- 2910L; sum(m) }))
# CHECK-NEXT: [1] 2978
print(suppressWarnings(m_base[cbind(1L, 4L)]))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ m <- m_base; m[2L, 1L] <- 2920L; sum(m) }))
# CHECK-NEXT: [1] 2996
print(suppressWarnings(m_base[cbind(2L, 1L)]))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ m <- m_base; m[3L, 2L] <- 2930L; sum(m) }))
# CHECK-NEXT: [1] 3002
print(suppressWarnings(m_base[cbind(3L, 2L)]))
# CHECK-NEXT: [1] 6
print(suppressWarnings({ m <- m_base; m[1L, 3L] <- 2940L; sum(m) }))
# CHECK-NEXT: [1] 3011
print(suppressWarnings(m_base[cbind(1L, 3L)]))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ m <- m_base; m[2L, 4L] <- 2950L; sum(m) }))
# CHECK-NEXT: [1] 3017
print(suppressWarnings(m_base[cbind(2L, 4L)]))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ m <- m_base; m[3L, 1L] <- 2960L; sum(m) }))
# CHECK-NEXT: [1] 3035
print(suppressWarnings(m_base[cbind(3L, 1L)]))
# CHECK-NEXT: [1] 3
print(suppressWarnings({ m <- m_base; m[1L, 2L] <- 2970L; sum(m) }))
# CHECK-NEXT: [1] 3044
print(suppressWarnings(m_base[cbind(1L, 2L)]))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ m <- m_base; m[2L, 3L] <- 2980L; sum(m) }))
# CHECK-NEXT: [1] 3050
print(suppressWarnings(m_base[cbind(2L, 3L)]))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ m <- m_base; m[3L, 4L] <- 2990L; sum(m) }))
# CHECK-NEXT: [1] 3056
print(suppressWarnings(m_base[cbind(3L, 4L)]))
# CHECK-NEXT: [1] 12
