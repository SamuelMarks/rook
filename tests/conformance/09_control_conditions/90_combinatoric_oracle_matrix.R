# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 09 Combinatoric Control Flow, on.exit & Condition Matrix
# RUN: %rook run %s

run_loop_case <- function(n, skip_mod, stop_at) {
  acc <- 0L
  on.exit(acc <- acc + 1000L, add = TRUE)
  for (i in seq_len(n)) {
    if (i %% skip_mod == 0L) next
    if (i == stop_at) break
    acc <- acc + i
  }
  acc
}
safe_div_restart <- function(a, b) {
  withCallingHandlers(
    withRestarts(if (b == 0L) stop('div0') else a %/% b, fallback = function(v) v),
    error = function(e) invokeRestart('fallback', -999L)
  )
}

print(suppressWarnings(run_loop_case(1L, 2L, 4L)))
# CHECK: [1] 1
print(suppressWarnings(run_loop_case(1L, 2L, 8L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(run_loop_case(1L, 2L, 15L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(run_loop_case(1L, 2L, 30L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(run_loop_case(1L, 3L, 4L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(run_loop_case(1L, 3L, 8L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(run_loop_case(1L, 3L, 15L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(run_loop_case(1L, 3L, 30L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(run_loop_case(1L, 4L, 4L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(run_loop_case(1L, 4L, 8L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(run_loop_case(1L, 4L, 15L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(run_loop_case(1L, 4L, 30L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(run_loop_case(1L, 5L, 4L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(run_loop_case(1L, 5L, 8L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(run_loop_case(1L, 5L, 15L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(run_loop_case(1L, 5L, 30L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(run_loop_case(2L, 2L, 4L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(run_loop_case(2L, 2L, 8L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(run_loop_case(2L, 2L, 15L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(run_loop_case(2L, 2L, 30L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(run_loop_case(2L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(2L, 3L, 8L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(2L, 3L, 15L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(2L, 3L, 30L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(2L, 4L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(2L, 4L, 8L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(2L, 4L, 15L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(2L, 4L, 30L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(2L, 5L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(2L, 5L, 8L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(2L, 5L, 15L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(2L, 5L, 30L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(3L, 2L, 4L)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(run_loop_case(3L, 2L, 8L)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(run_loop_case(3L, 2L, 15L)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(run_loop_case(3L, 2L, 30L)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(run_loop_case(3L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(3L, 3L, 8L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(3L, 3L, 15L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(3L, 3L, 30L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(3L, 4L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(3L, 4L, 8L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(3L, 4L, 15L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(3L, 4L, 30L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(3L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(3L, 5L, 8L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(3L, 5L, 15L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(3L, 5L, 30L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(4L, 2L, 4L)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(run_loop_case(4L, 2L, 8L)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(run_loop_case(4L, 2L, 15L)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(run_loop_case(4L, 2L, 30L)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(run_loop_case(4L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(4L, 3L, 8L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings(run_loop_case(4L, 3L, 15L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings(run_loop_case(4L, 3L, 30L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings(run_loop_case(4L, 4L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(4L, 4L, 8L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(4L, 4L, 15L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(4L, 4L, 30L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(4L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(4L, 5L, 8L)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(run_loop_case(4L, 5L, 15L)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(run_loop_case(4L, 5L, 30L)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(run_loop_case(5L, 2L, 4L)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(run_loop_case(5L, 2L, 8L)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(run_loop_case(5L, 2L, 15L)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(run_loop_case(5L, 2L, 30L)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(run_loop_case(5L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(5L, 3L, 8L)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(run_loop_case(5L, 3L, 15L)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(run_loop_case(5L, 3L, 30L)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(run_loop_case(5L, 4L, 4L)))
# CHECK-NEXT: [1] 11
print(suppressWarnings(run_loop_case(5L, 4L, 8L)))
# CHECK-NEXT: [1] 11
print(suppressWarnings(run_loop_case(5L, 4L, 15L)))
# CHECK-NEXT: [1] 11
print(suppressWarnings(run_loop_case(5L, 4L, 30L)))
# CHECK-NEXT: [1] 11
print(suppressWarnings(run_loop_case(5L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(5L, 5L, 8L)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(run_loop_case(5L, 5L, 15L)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(run_loop_case(5L, 5L, 30L)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(run_loop_case(6L, 2L, 4L)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(run_loop_case(6L, 2L, 8L)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(run_loop_case(6L, 2L, 15L)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(run_loop_case(6L, 2L, 30L)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(run_loop_case(6L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(6L, 3L, 8L)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(run_loop_case(6L, 3L, 15L)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(run_loop_case(6L, 3L, 30L)))
# CHECK-NEXT: [1] 12
print(suppressWarnings(run_loop_case(6L, 4L, 4L)))
# CHECK-NEXT: [1] 17
print(suppressWarnings(run_loop_case(6L, 4L, 8L)))
# CHECK-NEXT: [1] 17
print(suppressWarnings(run_loop_case(6L, 4L, 15L)))
# CHECK-NEXT: [1] 17
print(suppressWarnings(run_loop_case(6L, 4L, 30L)))
# CHECK-NEXT: [1] 17
print(suppressWarnings(run_loop_case(6L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(6L, 5L, 8L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(run_loop_case(6L, 5L, 15L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(run_loop_case(6L, 5L, 30L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(run_loop_case(7L, 2L, 4L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(run_loop_case(7L, 2L, 8L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(run_loop_case(7L, 2L, 15L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(run_loop_case(7L, 2L, 30L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(run_loop_case(7L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(7L, 3L, 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(7L, 3L, 15L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(7L, 3L, 30L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(7L, 4L, 4L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(run_loop_case(7L, 4L, 8L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(run_loop_case(7L, 4L, 15L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(run_loop_case(7L, 4L, 30L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(run_loop_case(7L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(7L, 5L, 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(7L, 5L, 15L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(7L, 5L, 30L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(8L, 2L, 4L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(run_loop_case(8L, 2L, 8L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(run_loop_case(8L, 2L, 15L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(run_loop_case(8L, 2L, 30L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(run_loop_case(8L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(8L, 3L, 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(8L, 3L, 15L)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(run_loop_case(8L, 3L, 30L)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(run_loop_case(8L, 4L, 4L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(run_loop_case(8L, 4L, 8L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(run_loop_case(8L, 4L, 15L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(run_loop_case(8L, 4L, 30L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(run_loop_case(8L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(8L, 5L, 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(8L, 5L, 15L)))
# CHECK-NEXT: [1] 31
print(suppressWarnings(run_loop_case(8L, 5L, 30L)))
# CHECK-NEXT: [1] 31
print(suppressWarnings(run_loop_case(9L, 2L, 4L)))
# CHECK-NEXT: [1] 25
print(suppressWarnings(run_loop_case(9L, 2L, 8L)))
# CHECK-NEXT: [1] 25
print(suppressWarnings(run_loop_case(9L, 2L, 15L)))
# CHECK-NEXT: [1] 25
print(suppressWarnings(run_loop_case(9L, 2L, 30L)))
# CHECK-NEXT: [1] 25
print(suppressWarnings(run_loop_case(9L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(9L, 3L, 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(9L, 3L, 15L)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(run_loop_case(9L, 3L, 30L)))
# CHECK-NEXT: [1] 27
print(suppressWarnings(run_loop_case(9L, 4L, 4L)))
# CHECK-NEXT: [1] 33
print(suppressWarnings(run_loop_case(9L, 4L, 8L)))
# CHECK-NEXT: [1] 33
print(suppressWarnings(run_loop_case(9L, 4L, 15L)))
# CHECK-NEXT: [1] 33
print(suppressWarnings(run_loop_case(9L, 4L, 30L)))
# CHECK-NEXT: [1] 33
print(suppressWarnings(run_loop_case(9L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(9L, 5L, 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(9L, 5L, 15L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(run_loop_case(9L, 5L, 30L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(run_loop_case(10L, 2L, 4L)))
# CHECK-NEXT: [1] 25
print(suppressWarnings(run_loop_case(10L, 2L, 8L)))
# CHECK-NEXT: [1] 25
print(suppressWarnings(run_loop_case(10L, 2L, 15L)))
# CHECK-NEXT: [1] 25
print(suppressWarnings(run_loop_case(10L, 2L, 30L)))
# CHECK-NEXT: [1] 25
print(suppressWarnings(run_loop_case(10L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(10L, 3L, 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(10L, 3L, 15L)))
# CHECK-NEXT: [1] 37
print(suppressWarnings(run_loop_case(10L, 3L, 30L)))
# CHECK-NEXT: [1] 37
print(suppressWarnings(run_loop_case(10L, 4L, 4L)))
# CHECK-NEXT: [1] 43
print(suppressWarnings(run_loop_case(10L, 4L, 8L)))
# CHECK-NEXT: [1] 43
print(suppressWarnings(run_loop_case(10L, 4L, 15L)))
# CHECK-NEXT: [1] 43
print(suppressWarnings(run_loop_case(10L, 4L, 30L)))
# CHECK-NEXT: [1] 43
print(suppressWarnings(run_loop_case(10L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(10L, 5L, 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(10L, 5L, 15L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(run_loop_case(10L, 5L, 30L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(run_loop_case(11L, 2L, 4L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(run_loop_case(11L, 2L, 8L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(run_loop_case(11L, 2L, 15L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(run_loop_case(11L, 2L, 30L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(run_loop_case(11L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(11L, 3L, 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(11L, 3L, 15L)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(run_loop_case(11L, 3L, 30L)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(run_loop_case(11L, 4L, 4L)))
# CHECK-NEXT: [1] 54
print(suppressWarnings(run_loop_case(11L, 4L, 8L)))
# CHECK-NEXT: [1] 54
print(suppressWarnings(run_loop_case(11L, 4L, 15L)))
# CHECK-NEXT: [1] 54
print(suppressWarnings(run_loop_case(11L, 4L, 30L)))
# CHECK-NEXT: [1] 54
print(suppressWarnings(run_loop_case(11L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(11L, 5L, 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(11L, 5L, 15L)))
# CHECK-NEXT: [1] 51
print(suppressWarnings(run_loop_case(11L, 5L, 30L)))
# CHECK-NEXT: [1] 51
print(suppressWarnings(run_loop_case(12L, 2L, 4L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(run_loop_case(12L, 2L, 8L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(run_loop_case(12L, 2L, 15L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(run_loop_case(12L, 2L, 30L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(run_loop_case(12L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(12L, 3L, 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(12L, 3L, 15L)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(run_loop_case(12L, 3L, 30L)))
# CHECK-NEXT: [1] 48
print(suppressWarnings(run_loop_case(12L, 4L, 4L)))
# CHECK-NEXT: [1] 54
print(suppressWarnings(run_loop_case(12L, 4L, 8L)))
# CHECK-NEXT: [1] 54
print(suppressWarnings(run_loop_case(12L, 4L, 15L)))
# CHECK-NEXT: [1] 54
print(suppressWarnings(run_loop_case(12L, 4L, 30L)))
# CHECK-NEXT: [1] 54
print(suppressWarnings(run_loop_case(12L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(12L, 5L, 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(12L, 5L, 15L)))
# CHECK-NEXT: [1] 63
print(suppressWarnings(run_loop_case(12L, 5L, 30L)))
# CHECK-NEXT: [1] 63
print(suppressWarnings(run_loop_case(13L, 2L, 4L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(run_loop_case(13L, 2L, 8L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(run_loop_case(13L, 2L, 15L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(run_loop_case(13L, 2L, 30L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(run_loop_case(13L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(13L, 3L, 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(13L, 3L, 15L)))
# CHECK-NEXT: [1] 61
print(suppressWarnings(run_loop_case(13L, 3L, 30L)))
# CHECK-NEXT: [1] 61
print(suppressWarnings(run_loop_case(13L, 4L, 4L)))
# CHECK-NEXT: [1] 67
print(suppressWarnings(run_loop_case(13L, 4L, 8L)))
# CHECK-NEXT: [1] 67
print(suppressWarnings(run_loop_case(13L, 4L, 15L)))
# CHECK-NEXT: [1] 67
print(suppressWarnings(run_loop_case(13L, 4L, 30L)))
# CHECK-NEXT: [1] 67
print(suppressWarnings(run_loop_case(13L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(13L, 5L, 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(13L, 5L, 15L)))
# CHECK-NEXT: [1] 76
print(suppressWarnings(run_loop_case(13L, 5L, 30L)))
# CHECK-NEXT: [1] 76
print(suppressWarnings(run_loop_case(14L, 2L, 4L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(run_loop_case(14L, 2L, 8L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(run_loop_case(14L, 2L, 15L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(run_loop_case(14L, 2L, 30L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(run_loop_case(14L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(14L, 3L, 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(14L, 3L, 15L)))
# CHECK-NEXT: [1] 75
print(suppressWarnings(run_loop_case(14L, 3L, 30L)))
# CHECK-NEXT: [1] 75
print(suppressWarnings(run_loop_case(14L, 4L, 4L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(14L, 4L, 8L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(14L, 4L, 15L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(14L, 4L, 30L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(14L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(14L, 5L, 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(14L, 5L, 15L)))
# CHECK-NEXT: [1] 90
print(suppressWarnings(run_loop_case(14L, 5L, 30L)))
# CHECK-NEXT: [1] 90
print(suppressWarnings(run_loop_case(15L, 2L, 4L)))
# CHECK-NEXT: [1] 64
print(suppressWarnings(run_loop_case(15L, 2L, 8L)))
# CHECK-NEXT: [1] 64
print(suppressWarnings(run_loop_case(15L, 2L, 15L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(run_loop_case(15L, 2L, 30L)))
# CHECK-NEXT: [1] 64
print(suppressWarnings(run_loop_case(15L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(15L, 3L, 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(15L, 3L, 15L)))
# CHECK-NEXT: [1] 75
print(suppressWarnings(run_loop_case(15L, 3L, 30L)))
# CHECK-NEXT: [1] 75
print(suppressWarnings(run_loop_case(15L, 4L, 4L)))
# CHECK-NEXT: [1] 96
print(suppressWarnings(run_loop_case(15L, 4L, 8L)))
# CHECK-NEXT: [1] 96
print(suppressWarnings(run_loop_case(15L, 4L, 15L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(15L, 4L, 30L)))
# CHECK-NEXT: [1] 96
print(suppressWarnings(run_loop_case(15L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(15L, 5L, 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(15L, 5L, 15L)))
# CHECK-NEXT: [1] 90
print(suppressWarnings(run_loop_case(15L, 5L, 30L)))
# CHECK-NEXT: [1] 90
print(suppressWarnings(run_loop_case(16L, 2L, 4L)))
# CHECK-NEXT: [1] 64
print(suppressWarnings(run_loop_case(16L, 2L, 8L)))
# CHECK-NEXT: [1] 64
print(suppressWarnings(run_loop_case(16L, 2L, 15L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(run_loop_case(16L, 2L, 30L)))
# CHECK-NEXT: [1] 64
print(suppressWarnings(run_loop_case(16L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(16L, 3L, 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(16L, 3L, 15L)))
# CHECK-NEXT: [1] 91
print(suppressWarnings(run_loop_case(16L, 3L, 30L)))
# CHECK-NEXT: [1] 91
print(suppressWarnings(run_loop_case(16L, 4L, 4L)))
# CHECK-NEXT: [1] 96
print(suppressWarnings(run_loop_case(16L, 4L, 8L)))
# CHECK-NEXT: [1] 96
print(suppressWarnings(run_loop_case(16L, 4L, 15L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(16L, 4L, 30L)))
# CHECK-NEXT: [1] 96
print(suppressWarnings(run_loop_case(16L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(16L, 5L, 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(16L, 5L, 15L)))
# CHECK-NEXT: [1] 106
print(suppressWarnings(run_loop_case(16L, 5L, 30L)))
# CHECK-NEXT: [1] 106
print(suppressWarnings(run_loop_case(17L, 2L, 4L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(17L, 2L, 8L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(17L, 2L, 15L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(run_loop_case(17L, 2L, 30L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(17L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(17L, 3L, 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(17L, 3L, 15L)))
# CHECK-NEXT: [1] 108
print(suppressWarnings(run_loop_case(17L, 3L, 30L)))
# CHECK-NEXT: [1] 108
print(suppressWarnings(run_loop_case(17L, 4L, 4L)))
# CHECK-NEXT: [1] 113
print(suppressWarnings(run_loop_case(17L, 4L, 8L)))
# CHECK-NEXT: [1] 113
print(suppressWarnings(run_loop_case(17L, 4L, 15L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(17L, 4L, 30L)))
# CHECK-NEXT: [1] 113
print(suppressWarnings(run_loop_case(17L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(17L, 5L, 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(17L, 5L, 15L)))
# CHECK-NEXT: [1] 123
print(suppressWarnings(run_loop_case(17L, 5L, 30L)))
# CHECK-NEXT: [1] 123
print(suppressWarnings(run_loop_case(18L, 2L, 4L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(18L, 2L, 8L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(18L, 2L, 15L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(run_loop_case(18L, 2L, 30L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(18L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(18L, 3L, 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(18L, 3L, 15L)))
# CHECK-NEXT: [1] 108
print(suppressWarnings(run_loop_case(18L, 3L, 30L)))
# CHECK-NEXT: [1] 108
print(suppressWarnings(run_loop_case(18L, 4L, 4L)))
# CHECK-NEXT: [1] 131
print(suppressWarnings(run_loop_case(18L, 4L, 8L)))
# CHECK-NEXT: [1] 131
print(suppressWarnings(run_loop_case(18L, 4L, 15L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(18L, 4L, 30L)))
# CHECK-NEXT: [1] 131
print(suppressWarnings(run_loop_case(18L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(18L, 5L, 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(18L, 5L, 15L)))
# CHECK-NEXT: [1] 141
print(suppressWarnings(run_loop_case(18L, 5L, 30L)))
# CHECK-NEXT: [1] 141
print(suppressWarnings(run_loop_case(19L, 2L, 4L)))
# CHECK-NEXT: [1] 100
print(suppressWarnings(run_loop_case(19L, 2L, 8L)))
# CHECK-NEXT: [1] 100
print(suppressWarnings(run_loop_case(19L, 2L, 15L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(run_loop_case(19L, 2L, 30L)))
# CHECK-NEXT: [1] 100
print(suppressWarnings(run_loop_case(19L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(19L, 3L, 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(19L, 3L, 15L)))
# CHECK-NEXT: [1] 127
print(suppressWarnings(run_loop_case(19L, 3L, 30L)))
# CHECK-NEXT: [1] 127
print(suppressWarnings(run_loop_case(19L, 4L, 4L)))
# CHECK-NEXT: [1] 150
print(suppressWarnings(run_loop_case(19L, 4L, 8L)))
# CHECK-NEXT: [1] 150
print(suppressWarnings(run_loop_case(19L, 4L, 15L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(19L, 4L, 30L)))
# CHECK-NEXT: [1] 150
print(suppressWarnings(run_loop_case(19L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(19L, 5L, 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(19L, 5L, 15L)))
# CHECK-NEXT: [1] 160
print(suppressWarnings(run_loop_case(19L, 5L, 30L)))
# CHECK-NEXT: [1] 160
print(suppressWarnings(run_loop_case(20L, 2L, 4L)))
# CHECK-NEXT: [1] 100
print(suppressWarnings(run_loop_case(20L, 2L, 8L)))
# CHECK-NEXT: [1] 100
print(suppressWarnings(run_loop_case(20L, 2L, 15L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(run_loop_case(20L, 2L, 30L)))
# CHECK-NEXT: [1] 100
print(suppressWarnings(run_loop_case(20L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(20L, 3L, 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(20L, 3L, 15L)))
# CHECK-NEXT: [1] 147
print(suppressWarnings(run_loop_case(20L, 3L, 30L)))
# CHECK-NEXT: [1] 147
print(suppressWarnings(run_loop_case(20L, 4L, 4L)))
# CHECK-NEXT: [1] 150
print(suppressWarnings(run_loop_case(20L, 4L, 8L)))
# CHECK-NEXT: [1] 150
print(suppressWarnings(run_loop_case(20L, 4L, 15L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(20L, 4L, 30L)))
# CHECK-NEXT: [1] 150
print(suppressWarnings(run_loop_case(20L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(20L, 5L, 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(20L, 5L, 15L)))
# CHECK-NEXT: [1] 160
print(suppressWarnings(run_loop_case(20L, 5L, 30L)))
# CHECK-NEXT: [1] 160
print(suppressWarnings(run_loop_case(21L, 2L, 4L)))
# CHECK-NEXT: [1] 121
print(suppressWarnings(run_loop_case(21L, 2L, 8L)))
# CHECK-NEXT: [1] 121
print(suppressWarnings(run_loop_case(21L, 2L, 15L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(run_loop_case(21L, 2L, 30L)))
# CHECK-NEXT: [1] 121
print(suppressWarnings(run_loop_case(21L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(21L, 3L, 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(21L, 3L, 15L)))
# CHECK-NEXT: [1] 147
print(suppressWarnings(run_loop_case(21L, 3L, 30L)))
# CHECK-NEXT: [1] 147
print(suppressWarnings(run_loop_case(21L, 4L, 4L)))
# CHECK-NEXT: [1] 171
print(suppressWarnings(run_loop_case(21L, 4L, 8L)))
# CHECK-NEXT: [1] 171
print(suppressWarnings(run_loop_case(21L, 4L, 15L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(21L, 4L, 30L)))
# CHECK-NEXT: [1] 171
print(suppressWarnings(run_loop_case(21L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(21L, 5L, 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(21L, 5L, 15L)))
# CHECK-NEXT: [1] 181
print(suppressWarnings(run_loop_case(21L, 5L, 30L)))
# CHECK-NEXT: [1] 181
print(suppressWarnings(run_loop_case(22L, 2L, 4L)))
# CHECK-NEXT: [1] 121
print(suppressWarnings(run_loop_case(22L, 2L, 8L)))
# CHECK-NEXT: [1] 121
print(suppressWarnings(run_loop_case(22L, 2L, 15L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(run_loop_case(22L, 2L, 30L)))
# CHECK-NEXT: [1] 121
print(suppressWarnings(run_loop_case(22L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(22L, 3L, 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(22L, 3L, 15L)))
# CHECK-NEXT: [1] 169
print(suppressWarnings(run_loop_case(22L, 3L, 30L)))
# CHECK-NEXT: [1] 169
print(suppressWarnings(run_loop_case(22L, 4L, 4L)))
# CHECK-NEXT: [1] 193
print(suppressWarnings(run_loop_case(22L, 4L, 8L)))
# CHECK-NEXT: [1] 193
print(suppressWarnings(run_loop_case(22L, 4L, 15L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(22L, 4L, 30L)))
# CHECK-NEXT: [1] 193
print(suppressWarnings(run_loop_case(22L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(22L, 5L, 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(22L, 5L, 15L)))
# CHECK-NEXT: [1] 203
print(suppressWarnings(run_loop_case(22L, 5L, 30L)))
# CHECK-NEXT: [1] 203
print(suppressWarnings(run_loop_case(23L, 2L, 4L)))
# CHECK-NEXT: [1] 144
print(suppressWarnings(run_loop_case(23L, 2L, 8L)))
# CHECK-NEXT: [1] 144
print(suppressWarnings(run_loop_case(23L, 2L, 15L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(run_loop_case(23L, 2L, 30L)))
# CHECK-NEXT: [1] 144
print(suppressWarnings(run_loop_case(23L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(23L, 3L, 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(23L, 3L, 15L)))
# CHECK-NEXT: [1] 192
print(suppressWarnings(run_loop_case(23L, 3L, 30L)))
# CHECK-NEXT: [1] 192
print(suppressWarnings(run_loop_case(23L, 4L, 4L)))
# CHECK-NEXT: [1] 216
print(suppressWarnings(run_loop_case(23L, 4L, 8L)))
# CHECK-NEXT: [1] 216
print(suppressWarnings(run_loop_case(23L, 4L, 15L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(23L, 4L, 30L)))
# CHECK-NEXT: [1] 216
print(suppressWarnings(run_loop_case(23L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(23L, 5L, 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(23L, 5L, 15L)))
# CHECK-NEXT: [1] 226
print(suppressWarnings(run_loop_case(23L, 5L, 30L)))
# CHECK-NEXT: [1] 226
print(suppressWarnings(run_loop_case(24L, 2L, 4L)))
# CHECK-NEXT: [1] 144
print(suppressWarnings(run_loop_case(24L, 2L, 8L)))
# CHECK-NEXT: [1] 144
print(suppressWarnings(run_loop_case(24L, 2L, 15L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(run_loop_case(24L, 2L, 30L)))
# CHECK-NEXT: [1] 144
print(suppressWarnings(run_loop_case(24L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(24L, 3L, 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(24L, 3L, 15L)))
# CHECK-NEXT: [1] 192
print(suppressWarnings(run_loop_case(24L, 3L, 30L)))
# CHECK-NEXT: [1] 192
print(suppressWarnings(run_loop_case(24L, 4L, 4L)))
# CHECK-NEXT: [1] 216
print(suppressWarnings(run_loop_case(24L, 4L, 8L)))
# CHECK-NEXT: [1] 216
print(suppressWarnings(run_loop_case(24L, 4L, 15L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(24L, 4L, 30L)))
# CHECK-NEXT: [1] 216
print(suppressWarnings(run_loop_case(24L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(24L, 5L, 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(24L, 5L, 15L)))
# CHECK-NEXT: [1] 250
print(suppressWarnings(run_loop_case(24L, 5L, 30L)))
# CHECK-NEXT: [1] 250
print(suppressWarnings(run_loop_case(25L, 2L, 4L)))
# CHECK-NEXT: [1] 169
print(suppressWarnings(run_loop_case(25L, 2L, 8L)))
# CHECK-NEXT: [1] 169
print(suppressWarnings(run_loop_case(25L, 2L, 15L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(run_loop_case(25L, 2L, 30L)))
# CHECK-NEXT: [1] 169
print(suppressWarnings(run_loop_case(25L, 3L, 4L)))
# CHECK-NEXT: [1] 3
print(suppressWarnings(run_loop_case(25L, 3L, 8L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings(run_loop_case(25L, 3L, 15L)))
# CHECK-NEXT: [1] 217
print(suppressWarnings(run_loop_case(25L, 3L, 30L)))
# CHECK-NEXT: [1] 217
print(suppressWarnings(run_loop_case(25L, 4L, 4L)))
# CHECK-NEXT: [1] 241
print(suppressWarnings(run_loop_case(25L, 4L, 8L)))
# CHECK-NEXT: [1] 241
print(suppressWarnings(run_loop_case(25L, 4L, 15L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(run_loop_case(25L, 4L, 30L)))
# CHECK-NEXT: [1] 241
print(suppressWarnings(run_loop_case(25L, 5L, 4L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(run_loop_case(25L, 5L, 8L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings(run_loop_case(25L, 5L, 15L)))
# CHECK-NEXT: [1] 250
print(suppressWarnings(run_loop_case(25L, 5L, 30L)))
# CHECK-NEXT: [1] 250
print(suppressWarnings(switch("b", a = , b = 1L, c = 2L, d = 3L, -1L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings(safe_div_restart(7L, 1L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 1L, error = function(e) -77L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 1L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 1
print(suppressWarnings(switch("c", a = , b = 2L, c = 4L, d = 6L, -1L)))
# CHECK-NEXT: [1] 4
print(suppressWarnings(safe_div_restart(14L, 2L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 2L, error = function(e) -77L)))
# CHECK-NEXT: [1] 2
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 2L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 2
print(suppressWarnings(switch("d", a = , b = 3L, c = 6L, d = 9L, -1L)))
# CHECK-NEXT: [1] 9
print(suppressWarnings(safe_div_restart(21L, 3L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 3L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 3L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 3
print(suppressWarnings(switch("other", a = , b = 4L, c = 8L, d = 12L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(28L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 4L, error = function(e) -77L)))
# CHECK-NEXT: [1] 4
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 4L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 4
print(suppressWarnings(switch("a", a = , b = 5L, c = 10L, d = 15L, -1L)))
# CHECK-NEXT: [1] 5
print(suppressWarnings(safe_div_restart(35L, 1L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 5L, error = function(e) -77L)))
# CHECK-NEXT: [1] 5
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 5L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 5
print(suppressWarnings(switch("b", a = , b = 6L, c = 12L, d = 18L, -1L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings(safe_div_restart(42L, 2L)))
# CHECK-NEXT: [1] 21
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 6L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 6L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 6
print(suppressWarnings(switch("c", a = , b = 7L, c = 14L, d = 21L, -1L)))
# CHECK-NEXT: [1] 14
print(suppressWarnings(safe_div_restart(49L, 3L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 7L, error = function(e) -77L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 7L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 7
print(suppressWarnings(switch("d", a = , b = 8L, c = 16L, d = 24L, -1L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(safe_div_restart(56L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 8L, error = function(e) -77L)))
# CHECK-NEXT: [1] 8
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 8L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 8
print(suppressWarnings(switch("other", a = , b = 9L, c = 18L, d = 27L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(63L, 1L)))
# CHECK-NEXT: [1] 63
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 9L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 9L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 9
print(suppressWarnings(switch("a", a = , b = 10L, c = 20L, d = 30L, -1L)))
# CHECK-NEXT: [1] 10
print(suppressWarnings(safe_div_restart(70L, 2L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 10L, error = function(e) -77L)))
# CHECK-NEXT: [1] 10
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 10L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 10
print(suppressWarnings(switch("b", a = , b = 11L, c = 22L, d = 33L, -1L)))
# CHECK-NEXT: [1] 11
print(suppressWarnings(safe_div_restart(77L, 3L)))
# CHECK-NEXT: [1] 25
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 11L, error = function(e) -77L)))
# CHECK-NEXT: [1] 11
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 11L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 11
print(suppressWarnings(switch("c", a = , b = 12L, c = 24L, d = 36L, -1L)))
# CHECK-NEXT: [1] 24
print(suppressWarnings(safe_div_restart(84L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 12L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 12L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 12
print(suppressWarnings(switch("d", a = , b = 13L, c = 26L, d = 39L, -1L)))
# CHECK-NEXT: [1] 39
print(suppressWarnings(safe_div_restart(91L, 1L)))
# CHECK-NEXT: [1] 91
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 13L, error = function(e) -77L)))
# CHECK-NEXT: [1] 13
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 13L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 13
print(suppressWarnings(switch("other", a = , b = 14L, c = 28L, d = 42L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(98L, 2L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 14L, error = function(e) -77L)))
# CHECK-NEXT: [1] 14
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 14L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 14
print(suppressWarnings(switch("a", a = , b = 15L, c = 30L, d = 45L, -1L)))
# CHECK-NEXT: [1] 15
print(suppressWarnings(safe_div_restart(105L, 3L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 15L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 15L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 15
print(suppressWarnings(switch("b", a = , b = 16L, c = 32L, d = 48L, -1L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings(safe_div_restart(112L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 16L, error = function(e) -77L)))
# CHECK-NEXT: [1] 16
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 16L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 16
print(suppressWarnings(switch("c", a = , b = 17L, c = 34L, d = 51L, -1L)))
# CHECK-NEXT: [1] 34
print(suppressWarnings(safe_div_restart(119L, 1L)))
# CHECK-NEXT: [1] 119
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 17L, error = function(e) -77L)))
# CHECK-NEXT: [1] 17
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 17L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 17
print(suppressWarnings(switch("d", a = , b = 18L, c = 36L, d = 54L, -1L)))
# CHECK-NEXT: [1] 54
print(suppressWarnings(safe_div_restart(126L, 2L)))
# CHECK-NEXT: [1] 63
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 18L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 18L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 18
print(suppressWarnings(switch("other", a = , b = 19L, c = 38L, d = 57L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(133L, 3L)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 19L, error = function(e) -77L)))
# CHECK-NEXT: [1] 19
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 19L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 19
print(suppressWarnings(switch("a", a = , b = 20L, c = 40L, d = 60L, -1L)))
# CHECK-NEXT: [1] 20
print(suppressWarnings(safe_div_restart(140L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 20L, error = function(e) -77L)))
# CHECK-NEXT: [1] 20
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 20L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 20
print(suppressWarnings(switch("b", a = , b = 21L, c = 42L, d = 63L, -1L)))
# CHECK-NEXT: [1] 21
print(suppressWarnings(safe_div_restart(147L, 1L)))
# CHECK-NEXT: [1] 147
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 21L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 21L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 21
print(suppressWarnings(switch("c", a = , b = 22L, c = 44L, d = 66L, -1L)))
# CHECK-NEXT: [1] 44
print(suppressWarnings(safe_div_restart(154L, 2L)))
# CHECK-NEXT: [1] 77
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 22L, error = function(e) -77L)))
# CHECK-NEXT: [1] 22
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 22L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 22
print(suppressWarnings(switch("d", a = , b = 23L, c = 46L, d = 69L, -1L)))
# CHECK-NEXT: [1] 69
print(suppressWarnings(safe_div_restart(161L, 3L)))
# CHECK-NEXT: [1] 53
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 23L, error = function(e) -77L)))
# CHECK-NEXT: [1] 23
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 23L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 23
print(suppressWarnings(switch("other", a = , b = 24L, c = 48L, d = 72L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(168L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 24L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 24L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 24
print(suppressWarnings(switch("a", a = , b = 25L, c = 50L, d = 75L, -1L)))
# CHECK-NEXT: [1] 25
print(suppressWarnings(safe_div_restart(175L, 1L)))
# CHECK-NEXT: [1] 175
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 25L, error = function(e) -77L)))
# CHECK-NEXT: [1] 25
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 25L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 25
print(suppressWarnings(switch("b", a = , b = 26L, c = 52L, d = 78L, -1L)))
# CHECK-NEXT: [1] 26
print(suppressWarnings(safe_div_restart(182L, 2L)))
# CHECK-NEXT: [1] 91
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 26L, error = function(e) -77L)))
# CHECK-NEXT: [1] 26
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 26L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 26
print(suppressWarnings(switch("c", a = , b = 27L, c = 54L, d = 81L, -1L)))
# CHECK-NEXT: [1] 54
print(suppressWarnings(safe_div_restart(189L, 3L)))
# CHECK-NEXT: [1] 63
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 27L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 27L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 27
print(suppressWarnings(switch("d", a = , b = 28L, c = 56L, d = 84L, -1L)))
# CHECK-NEXT: [1] 84
print(suppressWarnings(safe_div_restart(196L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 28L, error = function(e) -77L)))
# CHECK-NEXT: [1] 28
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 28L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 28
print(suppressWarnings(switch("other", a = , b = 29L, c = 58L, d = 87L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(203L, 1L)))
# CHECK-NEXT: [1] 203
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 29L, error = function(e) -77L)))
# CHECK-NEXT: [1] 29
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 29L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 29
print(suppressWarnings(switch("a", a = , b = 30L, c = 60L, d = 90L, -1L)))
# CHECK-NEXT: [1] 30
print(suppressWarnings(safe_div_restart(210L, 2L)))
# CHECK-NEXT: [1] 105
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 30L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 30L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 30
print(suppressWarnings(switch("b", a = , b = 31L, c = 62L, d = 93L, -1L)))
# CHECK-NEXT: [1] 31
print(suppressWarnings(safe_div_restart(217L, 3L)))
# CHECK-NEXT: [1] 72
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 31L, error = function(e) -77L)))
# CHECK-NEXT: [1] 31
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 31L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 31
print(suppressWarnings(switch("c", a = , b = 32L, c = 64L, d = 96L, -1L)))
# CHECK-NEXT: [1] 64
print(suppressWarnings(safe_div_restart(224L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 32L, error = function(e) -77L)))
# CHECK-NEXT: [1] 32
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 32L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 32
print(suppressWarnings(switch("d", a = , b = 33L, c = 66L, d = 99L, -1L)))
# CHECK-NEXT: [1] 99
print(suppressWarnings(safe_div_restart(231L, 1L)))
# CHECK-NEXT: [1] 231
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 33L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 33L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 33
print(suppressWarnings(switch("other", a = , b = 34L, c = 68L, d = 102L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(238L, 2L)))
# CHECK-NEXT: [1] 119
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 34L, error = function(e) -77L)))
# CHECK-NEXT: [1] 34
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 34L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 34
print(suppressWarnings(switch("a", a = , b = 35L, c = 70L, d = 105L, -1L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings(safe_div_restart(245L, 3L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 35L, error = function(e) -77L)))
# CHECK-NEXT: [1] 35
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 35L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 35
print(suppressWarnings(switch("b", a = , b = 36L, c = 72L, d = 108L, -1L)))
# CHECK-NEXT: [1] 36
print(suppressWarnings(safe_div_restart(252L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 36L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 36L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 36
print(suppressWarnings(switch("c", a = , b = 37L, c = 74L, d = 111L, -1L)))
# CHECK-NEXT: [1] 74
print(suppressWarnings(safe_div_restart(259L, 1L)))
# CHECK-NEXT: [1] 259
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 37L, error = function(e) -77L)))
# CHECK-NEXT: [1] 37
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 37L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 37
print(suppressWarnings(switch("d", a = , b = 38L, c = 76L, d = 114L, -1L)))
# CHECK-NEXT: [1] 114
print(suppressWarnings(safe_div_restart(266L, 2L)))
# CHECK-NEXT: [1] 133
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 38L, error = function(e) -77L)))
# CHECK-NEXT: [1] 38
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 38L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 38
print(suppressWarnings(switch("other", a = , b = 39L, c = 78L, d = 117L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(273L, 3L)))
# CHECK-NEXT: [1] 91
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 39L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 39L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 39
print(suppressWarnings(switch("a", a = , b = 40L, c = 80L, d = 120L, -1L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings(safe_div_restart(280L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 40L, error = function(e) -77L)))
# CHECK-NEXT: [1] 40
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 40L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 40
print(suppressWarnings(switch("b", a = , b = 41L, c = 82L, d = 123L, -1L)))
# CHECK-NEXT: [1] 41
print(suppressWarnings(safe_div_restart(287L, 1L)))
# CHECK-NEXT: [1] 287
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 41L, error = function(e) -77L)))
# CHECK-NEXT: [1] 41
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 41L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 41
print(suppressWarnings(switch("c", a = , b = 42L, c = 84L, d = 126L, -1L)))
# CHECK-NEXT: [1] 84
print(suppressWarnings(safe_div_restart(294L, 2L)))
# CHECK-NEXT: [1] 147
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 42L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 42L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 42
print(suppressWarnings(switch("d", a = , b = 43L, c = 86L, d = 129L, -1L)))
# CHECK-NEXT: [1] 129
print(suppressWarnings(safe_div_restart(301L, 3L)))
# CHECK-NEXT: [1] 100
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 43L, error = function(e) -77L)))
# CHECK-NEXT: [1] 43
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 43L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 43
print(suppressWarnings(switch("other", a = , b = 44L, c = 88L, d = 132L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(308L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 44L, error = function(e) -77L)))
# CHECK-NEXT: [1] 44
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 44L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 44
print(suppressWarnings(switch("a", a = , b = 45L, c = 90L, d = 135L, -1L)))
# CHECK-NEXT: [1] 45
print(suppressWarnings(safe_div_restart(315L, 1L)))
# CHECK-NEXT: [1] 315
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 45L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 45L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 45
print(suppressWarnings(switch("b", a = , b = 46L, c = 92L, d = 138L, -1L)))
# CHECK-NEXT: [1] 46
print(suppressWarnings(safe_div_restart(322L, 2L)))
# CHECK-NEXT: [1] 161
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 46L, error = function(e) -77L)))
# CHECK-NEXT: [1] 46
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 46L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 46
print(suppressWarnings(switch("c", a = , b = 47L, c = 94L, d = 141L, -1L)))
# CHECK-NEXT: [1] 94
print(suppressWarnings(safe_div_restart(329L, 3L)))
# CHECK-NEXT: [1] 109
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 47L, error = function(e) -77L)))
# CHECK-NEXT: [1] 47
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 47L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 47
print(suppressWarnings(switch("d", a = , b = 48L, c = 96L, d = 144L, -1L)))
# CHECK-NEXT: [1] 144
print(suppressWarnings(safe_div_restart(336L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 48L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 48L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 48
print(suppressWarnings(switch("other", a = , b = 49L, c = 98L, d = 147L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(343L, 1L)))
# CHECK-NEXT: [1] 343
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 49L, error = function(e) -77L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 49L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 49
print(suppressWarnings(switch("a", a = , b = 50L, c = 100L, d = 150L, -1L)))
# CHECK-NEXT: [1] 50
print(suppressWarnings(safe_div_restart(350L, 2L)))
# CHECK-NEXT: [1] 175
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 50L, error = function(e) -77L)))
# CHECK-NEXT: [1] 50
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 50L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 50
print(suppressWarnings(switch("b", a = , b = 51L, c = 102L, d = 153L, -1L)))
# CHECK-NEXT: [1] 51
print(suppressWarnings(safe_div_restart(357L, 3L)))
# CHECK-NEXT: [1] 119
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 51L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 51L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 51
print(suppressWarnings(switch("c", a = , b = 52L, c = 104L, d = 156L, -1L)))
# CHECK-NEXT: [1] 104
print(suppressWarnings(safe_div_restart(364L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 52L, error = function(e) -77L)))
# CHECK-NEXT: [1] 52
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 52L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 52
print(suppressWarnings(switch("d", a = , b = 53L, c = 106L, d = 159L, -1L)))
# CHECK-NEXT: [1] 159
print(suppressWarnings(safe_div_restart(371L, 1L)))
# CHECK-NEXT: [1] 371
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 53L, error = function(e) -77L)))
# CHECK-NEXT: [1] 53
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 53L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 53
print(suppressWarnings(switch("other", a = , b = 54L, c = 108L, d = 162L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(378L, 2L)))
# CHECK-NEXT: [1] 189
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 54L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 54L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 54
print(suppressWarnings(switch("a", a = , b = 55L, c = 110L, d = 165L, -1L)))
# CHECK-NEXT: [1] 55
print(suppressWarnings(safe_div_restart(385L, 3L)))
# CHECK-NEXT: [1] 128
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 55L, error = function(e) -77L)))
# CHECK-NEXT: [1] 55
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 55L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 55
print(suppressWarnings(switch("b", a = , b = 56L, c = 112L, d = 168L, -1L)))
# CHECK-NEXT: [1] 56
print(suppressWarnings(safe_div_restart(392L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 56L, error = function(e) -77L)))
# CHECK-NEXT: [1] 56
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 56L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 56
print(suppressWarnings(switch("c", a = , b = 57L, c = 114L, d = 171L, -1L)))
# CHECK-NEXT: [1] 114
print(suppressWarnings(safe_div_restart(399L, 1L)))
# CHECK-NEXT: [1] 399
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 57L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 57L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 57
print(suppressWarnings(switch("d", a = , b = 58L, c = 116L, d = 174L, -1L)))
# CHECK-NEXT: [1] 174
print(suppressWarnings(safe_div_restart(406L, 2L)))
# CHECK-NEXT: [1] 203
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 58L, error = function(e) -77L)))
# CHECK-NEXT: [1] 58
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 58L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 58
print(suppressWarnings(switch("other", a = , b = 59L, c = 118L, d = 177L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(413L, 3L)))
# CHECK-NEXT: [1] 137
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 59L, error = function(e) -77L)))
# CHECK-NEXT: [1] 59
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 59L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 59
print(suppressWarnings(switch("a", a = , b = 60L, c = 120L, d = 180L, -1L)))
# CHECK-NEXT: [1] 60
print(suppressWarnings(safe_div_restart(420L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 60L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 60L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 60
print(suppressWarnings(switch("b", a = , b = 61L, c = 122L, d = 183L, -1L)))
# CHECK-NEXT: [1] 61
print(suppressWarnings(safe_div_restart(427L, 1L)))
# CHECK-NEXT: [1] 427
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 61L, error = function(e) -77L)))
# CHECK-NEXT: [1] 61
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 61L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 61
print(suppressWarnings(switch("c", a = , b = 62L, c = 124L, d = 186L, -1L)))
# CHECK-NEXT: [1] 124
print(suppressWarnings(safe_div_restart(434L, 2L)))
# CHECK-NEXT: [1] 217
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 62L, error = function(e) -77L)))
# CHECK-NEXT: [1] 62
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 62L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 62
print(suppressWarnings(switch("d", a = , b = 63L, c = 126L, d = 189L, -1L)))
# CHECK-NEXT: [1] 189
print(suppressWarnings(safe_div_restart(441L, 3L)))
# CHECK-NEXT: [1] 147
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 63L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 63L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 63
print(suppressWarnings(switch("other", a = , b = 64L, c = 128L, d = 192L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(448L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 64L, error = function(e) -77L)))
# CHECK-NEXT: [1] 64
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 64L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 64
print(suppressWarnings(switch("a", a = , b = 65L, c = 130L, d = 195L, -1L)))
# CHECK-NEXT: [1] 65
print(suppressWarnings(safe_div_restart(455L, 1L)))
# CHECK-NEXT: [1] 455
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 65L, error = function(e) -77L)))
# CHECK-NEXT: [1] 65
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 65L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 65
print(suppressWarnings(switch("b", a = , b = 66L, c = 132L, d = 198L, -1L)))
# CHECK-NEXT: [1] 66
print(suppressWarnings(safe_div_restart(462L, 2L)))
# CHECK-NEXT: [1] 231
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 66L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 66L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 66
print(suppressWarnings(switch("c", a = , b = 67L, c = 134L, d = 201L, -1L)))
# CHECK-NEXT: [1] 134
print(suppressWarnings(safe_div_restart(469L, 3L)))
# CHECK-NEXT: [1] 156
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 67L, error = function(e) -77L)))
# CHECK-NEXT: [1] 67
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 67L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 67
print(suppressWarnings(switch("d", a = , b = 68L, c = 136L, d = 204L, -1L)))
# CHECK-NEXT: [1] 204
print(suppressWarnings(safe_div_restart(476L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 68L, error = function(e) -77L)))
# CHECK-NEXT: [1] 68
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 68L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 68
print(suppressWarnings(switch("other", a = , b = 69L, c = 138L, d = 207L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(483L, 1L)))
# CHECK-NEXT: [1] 483
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 69L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 69L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 69
print(suppressWarnings(switch("a", a = , b = 70L, c = 140L, d = 210L, -1L)))
# CHECK-NEXT: [1] 70
print(suppressWarnings(safe_div_restart(490L, 2L)))
# CHECK-NEXT: [1] 245
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 70L, error = function(e) -77L)))
# CHECK-NEXT: [1] 70
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 70L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 70
print(suppressWarnings(switch("b", a = , b = 71L, c = 142L, d = 213L, -1L)))
# CHECK-NEXT: [1] 71
print(suppressWarnings(safe_div_restart(497L, 3L)))
# CHECK-NEXT: [1] 165
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 71L, error = function(e) -77L)))
# CHECK-NEXT: [1] 71
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 71L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 71
print(suppressWarnings(switch("c", a = , b = 72L, c = 144L, d = 216L, -1L)))
# CHECK-NEXT: [1] 144
print(suppressWarnings(safe_div_restart(504L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 72L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 72L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 72
print(suppressWarnings(switch("d", a = , b = 73L, c = 146L, d = 219L, -1L)))
# CHECK-NEXT: [1] 219
print(suppressWarnings(safe_div_restart(511L, 1L)))
# CHECK-NEXT: [1] 511
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 73L, error = function(e) -77L)))
# CHECK-NEXT: [1] 73
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 73L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 73
print(suppressWarnings(switch("other", a = , b = 74L, c = 148L, d = 222L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(518L, 2L)))
# CHECK-NEXT: [1] 259
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 74L, error = function(e) -77L)))
# CHECK-NEXT: [1] 74
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 74L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 74
print(suppressWarnings(switch("a", a = , b = 75L, c = 150L, d = 225L, -1L)))
# CHECK-NEXT: [1] 75
print(suppressWarnings(safe_div_restart(525L, 3L)))
# CHECK-NEXT: [1] 175
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 75L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 75L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 75
print(suppressWarnings(switch("b", a = , b = 76L, c = 152L, d = 228L, -1L)))
# CHECK-NEXT: [1] 76
print(suppressWarnings(safe_div_restart(532L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 76L, error = function(e) -77L)))
# CHECK-NEXT: [1] 76
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 76L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 76
print(suppressWarnings(switch("c", a = , b = 77L, c = 154L, d = 231L, -1L)))
# CHECK-NEXT: [1] 154
print(suppressWarnings(safe_div_restart(539L, 1L)))
# CHECK-NEXT: [1] 539
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 77L, error = function(e) -77L)))
# CHECK-NEXT: [1] 77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 77L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 77
print(suppressWarnings(switch("d", a = , b = 78L, c = 156L, d = 234L, -1L)))
# CHECK-NEXT: [1] 234
print(suppressWarnings(safe_div_restart(546L, 2L)))
# CHECK-NEXT: [1] 273
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 78L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 78L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 78
print(suppressWarnings(switch("other", a = , b = 79L, c = 158L, d = 237L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(553L, 3L)))
# CHECK-NEXT: [1] 184
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 79L, error = function(e) -77L)))
# CHECK-NEXT: [1] 79
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 79L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 79
print(suppressWarnings(switch("a", a = , b = 80L, c = 160L, d = 240L, -1L)))
# CHECK-NEXT: [1] 80
print(suppressWarnings(safe_div_restart(560L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 80L, error = function(e) -77L)))
# CHECK-NEXT: [1] 80
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 80L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 80
print(suppressWarnings(switch("b", a = , b = 81L, c = 162L, d = 243L, -1L)))
# CHECK-NEXT: [1] 81
print(suppressWarnings(safe_div_restart(567L, 1L)))
# CHECK-NEXT: [1] 567
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 81L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 81L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 81
print(suppressWarnings(switch("c", a = , b = 82L, c = 164L, d = 246L, -1L)))
# CHECK-NEXT: [1] 164
print(suppressWarnings(safe_div_restart(574L, 2L)))
# CHECK-NEXT: [1] 287
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 82L, error = function(e) -77L)))
# CHECK-NEXT: [1] 82
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 82L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 82
print(suppressWarnings(switch("d", a = , b = 83L, c = 166L, d = 249L, -1L)))
# CHECK-NEXT: [1] 249
print(suppressWarnings(safe_div_restart(581L, 3L)))
# CHECK-NEXT: [1] 193
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 83L, error = function(e) -77L)))
# CHECK-NEXT: [1] 83
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 83L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 83
print(suppressWarnings(switch("other", a = , b = 84L, c = 168L, d = 252L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(588L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 84L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 84L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 84
print(suppressWarnings(switch("a", a = , b = 85L, c = 170L, d = 255L, -1L)))
# CHECK-NEXT: [1] 85
print(suppressWarnings(safe_div_restart(595L, 1L)))
# CHECK-NEXT: [1] 595
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 85L, error = function(e) -77L)))
# CHECK-NEXT: [1] 85
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 85L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 85
print(suppressWarnings(switch("b", a = , b = 86L, c = 172L, d = 258L, -1L)))
# CHECK-NEXT: [1] 86
print(suppressWarnings(safe_div_restart(602L, 2L)))
# CHECK-NEXT: [1] 301
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 86L, error = function(e) -77L)))
# CHECK-NEXT: [1] 86
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 86L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 86
print(suppressWarnings(switch("c", a = , b = 87L, c = 174L, d = 261L, -1L)))
# CHECK-NEXT: [1] 174
print(suppressWarnings(safe_div_restart(609L, 3L)))
# CHECK-NEXT: [1] 203
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 87L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 87L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 87
print(suppressWarnings(switch("d", a = , b = 88L, c = 176L, d = 264L, -1L)))
# CHECK-NEXT: [1] 264
print(suppressWarnings(safe_div_restart(616L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 88L, error = function(e) -77L)))
# CHECK-NEXT: [1] 88
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 88L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 88
print(suppressWarnings(switch("other", a = , b = 89L, c = 178L, d = 267L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(623L, 1L)))
# CHECK-NEXT: [1] 623
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 89L, error = function(e) -77L)))
# CHECK-NEXT: [1] 89
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 89L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 89
print(suppressWarnings(switch("a", a = , b = 90L, c = 180L, d = 270L, -1L)))
# CHECK-NEXT: [1] 90
print(suppressWarnings(safe_div_restart(630L, 2L)))
# CHECK-NEXT: [1] 315
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 90L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 90L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 90
print(suppressWarnings(switch("b", a = , b = 91L, c = 182L, d = 273L, -1L)))
# CHECK-NEXT: [1] 91
print(suppressWarnings(safe_div_restart(637L, 3L)))
# CHECK-NEXT: [1] 212
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 91L, error = function(e) -77L)))
# CHECK-NEXT: [1] 91
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 91L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 91
print(suppressWarnings(switch("c", a = , b = 92L, c = 184L, d = 276L, -1L)))
# CHECK-NEXT: [1] 184
print(suppressWarnings(safe_div_restart(644L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 92L, error = function(e) -77L)))
# CHECK-NEXT: [1] 92
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 92L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 92
print(suppressWarnings(switch("d", a = , b = 93L, c = 186L, d = 279L, -1L)))
# CHECK-NEXT: [1] 279
print(suppressWarnings(safe_div_restart(651L, 1L)))
# CHECK-NEXT: [1] 651
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 93L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 93L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 93
print(suppressWarnings(switch("other", a = , b = 94L, c = 188L, d = 282L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(658L, 2L)))
# CHECK-NEXT: [1] 329
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 94L, error = function(e) -77L)))
# CHECK-NEXT: [1] 94
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 94L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 94
print(suppressWarnings(switch("a", a = , b = 95L, c = 190L, d = 285L, -1L)))
# CHECK-NEXT: [1] 95
print(suppressWarnings(safe_div_restart(665L, 3L)))
# CHECK-NEXT: [1] 221
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 95L, error = function(e) -77L)))
# CHECK-NEXT: [1] 95
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 95L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 95
print(suppressWarnings(switch("b", a = , b = 96L, c = 192L, d = 288L, -1L)))
# CHECK-NEXT: [1] 96
print(suppressWarnings(safe_div_restart(672L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 96L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 96L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 96
print(suppressWarnings(switch("c", a = , b = 97L, c = 194L, d = 291L, -1L)))
# CHECK-NEXT: [1] 194
print(suppressWarnings(safe_div_restart(679L, 1L)))
# CHECK-NEXT: [1] 679
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 97L, error = function(e) -77L)))
# CHECK-NEXT: [1] 97
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 97L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 97
print(suppressWarnings(switch("d", a = , b = 98L, c = 196L, d = 294L, -1L)))
# CHECK-NEXT: [1] 294
print(suppressWarnings(safe_div_restart(686L, 2L)))
# CHECK-NEXT: [1] 343
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 98L, error = function(e) -77L)))
# CHECK-NEXT: [1] 98
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 98L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 98
print(suppressWarnings(switch("other", a = , b = 99L, c = 198L, d = 297L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(693L, 3L)))
# CHECK-NEXT: [1] 231
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 99L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 99L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 99
print(suppressWarnings(switch("a", a = , b = 100L, c = 200L, d = 300L, -1L)))
# CHECK-NEXT: [1] 100
print(suppressWarnings(safe_div_restart(700L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 100L, error = function(e) -77L)))
# CHECK-NEXT: [1] 100
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 100L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 100
print(suppressWarnings(switch("b", a = , b = 101L, c = 202L, d = 303L, -1L)))
# CHECK-NEXT: [1] 101
print(suppressWarnings(safe_div_restart(707L, 1L)))
# CHECK-NEXT: [1] 707
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 101L, error = function(e) -77L)))
# CHECK-NEXT: [1] 101
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 101L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 101
print(suppressWarnings(switch("c", a = , b = 102L, c = 204L, d = 306L, -1L)))
# CHECK-NEXT: [1] 204
print(suppressWarnings(safe_div_restart(714L, 2L)))
# CHECK-NEXT: [1] 357
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 102L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 102L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 102
print(suppressWarnings(switch("d", a = , b = 103L, c = 206L, d = 309L, -1L)))
# CHECK-NEXT: [1] 309
print(suppressWarnings(safe_div_restart(721L, 3L)))
# CHECK-NEXT: [1] 240
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 103L, error = function(e) -77L)))
# CHECK-NEXT: [1] 103
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 103L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 103
print(suppressWarnings(switch("other", a = , b = 104L, c = 208L, d = 312L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(728L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 104L, error = function(e) -77L)))
# CHECK-NEXT: [1] 104
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 104L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 104
print(suppressWarnings(switch("a", a = , b = 105L, c = 210L, d = 315L, -1L)))
# CHECK-NEXT: [1] 105
print(suppressWarnings(safe_div_restart(735L, 1L)))
# CHECK-NEXT: [1] 735
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 105L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 105L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 105
print(suppressWarnings(switch("b", a = , b = 106L, c = 212L, d = 318L, -1L)))
# CHECK-NEXT: [1] 106
print(suppressWarnings(safe_div_restart(742L, 2L)))
# CHECK-NEXT: [1] 371
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 106L, error = function(e) -77L)))
# CHECK-NEXT: [1] 106
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 106L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 106
print(suppressWarnings(switch("c", a = , b = 107L, c = 214L, d = 321L, -1L)))
# CHECK-NEXT: [1] 214
print(suppressWarnings(safe_div_restart(749L, 3L)))
# CHECK-NEXT: [1] 249
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 107L, error = function(e) -77L)))
# CHECK-NEXT: [1] 107
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 107L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 107
print(suppressWarnings(switch("d", a = , b = 108L, c = 216L, d = 324L, -1L)))
# CHECK-NEXT: [1] 324
print(suppressWarnings(safe_div_restart(756L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 108L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 108L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 108
print(suppressWarnings(switch("other", a = , b = 109L, c = 218L, d = 327L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(763L, 1L)))
# CHECK-NEXT: [1] 763
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 109L, error = function(e) -77L)))
# CHECK-NEXT: [1] 109
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 109L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 109
print(suppressWarnings(switch("a", a = , b = 110L, c = 220L, d = 330L, -1L)))
# CHECK-NEXT: [1] 110
print(suppressWarnings(safe_div_restart(770L, 2L)))
# CHECK-NEXT: [1] 385
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 110L, error = function(e) -77L)))
# CHECK-NEXT: [1] 110
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 110L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 110
print(suppressWarnings(switch("b", a = , b = 111L, c = 222L, d = 333L, -1L)))
# CHECK-NEXT: [1] 111
print(suppressWarnings(safe_div_restart(777L, 3L)))
# CHECK-NEXT: [1] 259
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 111L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 111L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 111
print(suppressWarnings(switch("c", a = , b = 112L, c = 224L, d = 336L, -1L)))
# CHECK-NEXT: [1] 224
print(suppressWarnings(safe_div_restart(784L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 112L, error = function(e) -77L)))
# CHECK-NEXT: [1] 112
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 112L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 112
print(suppressWarnings(switch("d", a = , b = 113L, c = 226L, d = 339L, -1L)))
# CHECK-NEXT: [1] 339
print(suppressWarnings(safe_div_restart(791L, 1L)))
# CHECK-NEXT: [1] 791
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 113L, error = function(e) -77L)))
# CHECK-NEXT: [1] 113
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 113L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 113
print(suppressWarnings(switch("other", a = , b = 114L, c = 228L, d = 342L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(798L, 2L)))
# CHECK-NEXT: [1] 399
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 114L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 114L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 114
print(suppressWarnings(switch("a", a = , b = 115L, c = 230L, d = 345L, -1L)))
# CHECK-NEXT: [1] 115
print(suppressWarnings(safe_div_restart(805L, 3L)))
# CHECK-NEXT: [1] 268
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 115L, error = function(e) -77L)))
# CHECK-NEXT: [1] 115
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 115L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 115
print(suppressWarnings(switch("b", a = , b = 116L, c = 232L, d = 348L, -1L)))
# CHECK-NEXT: [1] 116
print(suppressWarnings(safe_div_restart(812L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 116L, error = function(e) -77L)))
# CHECK-NEXT: [1] 116
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 116L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 116
print(suppressWarnings(switch("c", a = , b = 117L, c = 234L, d = 351L, -1L)))
# CHECK-NEXT: [1] 234
print(suppressWarnings(safe_div_restart(819L, 1L)))
# CHECK-NEXT: [1] 819
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 117L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 117L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 117
print(suppressWarnings(switch("d", a = , b = 118L, c = 236L, d = 354L, -1L)))
# CHECK-NEXT: [1] 354
print(suppressWarnings(safe_div_restart(826L, 2L)))
# CHECK-NEXT: [1] 413
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 118L, error = function(e) -77L)))
# CHECK-NEXT: [1] 118
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 118L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 118
print(suppressWarnings(switch("other", a = , b = 119L, c = 238L, d = 357L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(833L, 3L)))
# CHECK-NEXT: [1] 277
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 119L, error = function(e) -77L)))
# CHECK-NEXT: [1] 119
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 119L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 119
print(suppressWarnings(switch("a", a = , b = 120L, c = 240L, d = 360L, -1L)))
# CHECK-NEXT: [1] 120
print(suppressWarnings(safe_div_restart(840L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 120L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 120L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 120
print(suppressWarnings(switch("b", a = , b = 121L, c = 242L, d = 363L, -1L)))
# CHECK-NEXT: [1] 121
print(suppressWarnings(safe_div_restart(847L, 1L)))
# CHECK-NEXT: [1] 847
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 121L, error = function(e) -77L)))
# CHECK-NEXT: [1] 121
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 121L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 121
print(suppressWarnings(switch("c", a = , b = 122L, c = 244L, d = 366L, -1L)))
# CHECK-NEXT: [1] 244
print(suppressWarnings(safe_div_restart(854L, 2L)))
# CHECK-NEXT: [1] 427
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 122L, error = function(e) -77L)))
# CHECK-NEXT: [1] 122
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 122L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 122
print(suppressWarnings(switch("d", a = , b = 123L, c = 246L, d = 369L, -1L)))
# CHECK-NEXT: [1] 369
print(suppressWarnings(safe_div_restart(861L, 3L)))
# CHECK-NEXT: [1] 287
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 123L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 123L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 123
print(suppressWarnings(switch("other", a = , b = 124L, c = 248L, d = 372L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(868L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 124L, error = function(e) -77L)))
# CHECK-NEXT: [1] 124
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 124L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 124
print(suppressWarnings(switch("a", a = , b = 125L, c = 250L, d = 375L, -1L)))
# CHECK-NEXT: [1] 125
print(suppressWarnings(safe_div_restart(875L, 1L)))
# CHECK-NEXT: [1] 875
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 125L, error = function(e) -77L)))
# CHECK-NEXT: [1] 125
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 125L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 125
print(suppressWarnings(switch("b", a = , b = 126L, c = 252L, d = 378L, -1L)))
# CHECK-NEXT: [1] 126
print(suppressWarnings(safe_div_restart(882L, 2L)))
# CHECK-NEXT: [1] 441
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 126L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 126L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 126
print(suppressWarnings(switch("c", a = , b = 127L, c = 254L, d = 381L, -1L)))
# CHECK-NEXT: [1] 254
print(suppressWarnings(safe_div_restart(889L, 3L)))
# CHECK-NEXT: [1] 296
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 127L, error = function(e) -77L)))
# CHECK-NEXT: [1] 127
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 127L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 127
print(suppressWarnings(switch("d", a = , b = 128L, c = 256L, d = 384L, -1L)))
# CHECK-NEXT: [1] 384
print(suppressWarnings(safe_div_restart(896L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 128L, error = function(e) -77L)))
# CHECK-NEXT: [1] 128
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 128L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 128
print(suppressWarnings(switch("other", a = , b = 129L, c = 258L, d = 387L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(903L, 1L)))
# CHECK-NEXT: [1] 903
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 129L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 129L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 129
print(suppressWarnings(switch("a", a = , b = 130L, c = 260L, d = 390L, -1L)))
# CHECK-NEXT: [1] 130
print(suppressWarnings(safe_div_restart(910L, 2L)))
# CHECK-NEXT: [1] 455
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 130L, error = function(e) -77L)))
# CHECK-NEXT: [1] 130
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 130L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 130
print(suppressWarnings(switch("b", a = , b = 131L, c = 262L, d = 393L, -1L)))
# CHECK-NEXT: [1] 131
print(suppressWarnings(safe_div_restart(917L, 3L)))
# CHECK-NEXT: [1] 305
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 131L, error = function(e) -77L)))
# CHECK-NEXT: [1] 131
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 131L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 131
print(suppressWarnings(switch("c", a = , b = 132L, c = 264L, d = 396L, -1L)))
# CHECK-NEXT: [1] 264
print(suppressWarnings(safe_div_restart(924L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 132L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 132L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 132
print(suppressWarnings(switch("d", a = , b = 133L, c = 266L, d = 399L, -1L)))
# CHECK-NEXT: [1] 399
print(suppressWarnings(safe_div_restart(931L, 1L)))
# CHECK-NEXT: [1] 931
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 133L, error = function(e) -77L)))
# CHECK-NEXT: [1] 133
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 133L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 133
print(suppressWarnings(switch("other", a = , b = 134L, c = 268L, d = 402L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(938L, 2L)))
# CHECK-NEXT: [1] 469
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 134L, error = function(e) -77L)))
# CHECK-NEXT: [1] 134
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 134L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 134
print(suppressWarnings(switch("a", a = , b = 135L, c = 270L, d = 405L, -1L)))
# CHECK-NEXT: [1] 135
print(suppressWarnings(safe_div_restart(945L, 3L)))
# CHECK-NEXT: [1] 315
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 135L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 135L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 135
print(suppressWarnings(switch("b", a = , b = 136L, c = 272L, d = 408L, -1L)))
# CHECK-NEXT: [1] 136
print(suppressWarnings(safe_div_restart(952L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 136L, error = function(e) -77L)))
# CHECK-NEXT: [1] 136
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 136L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 136
print(suppressWarnings(switch("c", a = , b = 137L, c = 274L, d = 411L, -1L)))
# CHECK-NEXT: [1] 274
print(suppressWarnings(safe_div_restart(959L, 1L)))
# CHECK-NEXT: [1] 959
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 137L, error = function(e) -77L)))
# CHECK-NEXT: [1] 137
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 137L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 137
print(suppressWarnings(switch("d", a = , b = 138L, c = 276L, d = 414L, -1L)))
# CHECK-NEXT: [1] 414
print(suppressWarnings(safe_div_restart(966L, 2L)))
# CHECK-NEXT: [1] 483
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 138L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 138L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 138
print(suppressWarnings(switch("other", a = , b = 139L, c = 278L, d = 417L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(973L, 3L)))
# CHECK-NEXT: [1] 324
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 139L, error = function(e) -77L)))
# CHECK-NEXT: [1] 139
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 139L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 139
print(suppressWarnings(switch("a", a = , b = 140L, c = 280L, d = 420L, -1L)))
# CHECK-NEXT: [1] 140
print(suppressWarnings(safe_div_restart(980L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 140L, error = function(e) -77L)))
# CHECK-NEXT: [1] 140
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 140L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 140
print(suppressWarnings(switch("b", a = , b = 141L, c = 282L, d = 423L, -1L)))
# CHECK-NEXT: [1] 141
print(suppressWarnings(safe_div_restart(987L, 1L)))
# CHECK-NEXT: [1] 987
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 141L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 141L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 141
print(suppressWarnings(switch("c", a = , b = 142L, c = 284L, d = 426L, -1L)))
# CHECK-NEXT: [1] 284
print(suppressWarnings(safe_div_restart(994L, 2L)))
# CHECK-NEXT: [1] 497
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 142L, error = function(e) -77L)))
# CHECK-NEXT: [1] 142
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 142L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 142
print(suppressWarnings(switch("d", a = , b = 143L, c = 286L, d = 429L, -1L)))
# CHECK-NEXT: [1] 429
print(suppressWarnings(safe_div_restart(1001L, 3L)))
# CHECK-NEXT: [1] 333
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 143L, error = function(e) -77L)))
# CHECK-NEXT: [1] 143
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 143L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 143
print(suppressWarnings(switch("other", a = , b = 144L, c = 288L, d = 432L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(1008L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 144L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 144L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 144
print(suppressWarnings(switch("a", a = , b = 145L, c = 290L, d = 435L, -1L)))
# CHECK-NEXT: [1] 145
print(suppressWarnings(safe_div_restart(1015L, 1L)))
# CHECK-NEXT: [1] 1015
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 145L, error = function(e) -77L)))
# CHECK-NEXT: [1] 145
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 145L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 145
print(suppressWarnings(switch("b", a = , b = 146L, c = 292L, d = 438L, -1L)))
# CHECK-NEXT: [1] 146
print(suppressWarnings(safe_div_restart(1022L, 2L)))
# CHECK-NEXT: [1] 511
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 146L, error = function(e) -77L)))
# CHECK-NEXT: [1] 146
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 146L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 146
print(suppressWarnings(switch("c", a = , b = 147L, c = 294L, d = 441L, -1L)))
# CHECK-NEXT: [1] 294
print(suppressWarnings(safe_div_restart(1029L, 3L)))
# CHECK-NEXT: [1] 343
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 147L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 147L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 147
print(suppressWarnings(switch("d", a = , b = 148L, c = 296L, d = 444L, -1L)))
# CHECK-NEXT: [1] 444
print(suppressWarnings(safe_div_restart(1036L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 148L, error = function(e) -77L)))
# CHECK-NEXT: [1] 148
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 148L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 148
print(suppressWarnings(switch("other", a = , b = 149L, c = 298L, d = 447L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(1043L, 1L)))
# CHECK-NEXT: [1] 1043
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 149L, error = function(e) -77L)))
# CHECK-NEXT: [1] 149
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 149L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 149
print(suppressWarnings(switch("a", a = , b = 150L, c = 300L, d = 450L, -1L)))
# CHECK-NEXT: [1] 150
print(suppressWarnings(safe_div_restart(1050L, 2L)))
# CHECK-NEXT: [1] 525
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 150L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 150L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 150
print(suppressWarnings(switch("b", a = , b = 151L, c = 302L, d = 453L, -1L)))
# CHECK-NEXT: [1] 151
print(suppressWarnings(safe_div_restart(1057L, 3L)))
# CHECK-NEXT: [1] 352
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 151L, error = function(e) -77L)))
# CHECK-NEXT: [1] 151
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 151L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 151
print(suppressWarnings(switch("c", a = , b = 152L, c = 304L, d = 456L, -1L)))
# CHECK-NEXT: [1] 304
print(suppressWarnings(safe_div_restart(1064L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 152L, error = function(e) -77L)))
# CHECK-NEXT: [1] 152
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 152L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 152
print(suppressWarnings(switch("d", a = , b = 153L, c = 306L, d = 459L, -1L)))
# CHECK-NEXT: [1] 459
print(suppressWarnings(safe_div_restart(1071L, 1L)))
# CHECK-NEXT: [1] 1071
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 153L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 153L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 153
print(suppressWarnings(switch("other", a = , b = 154L, c = 308L, d = 462L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(1078L, 2L)))
# CHECK-NEXT: [1] 539
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 154L, error = function(e) -77L)))
# CHECK-NEXT: [1] 154
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 154L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 154
print(suppressWarnings(switch("a", a = , b = 155L, c = 310L, d = 465L, -1L)))
# CHECK-NEXT: [1] 155
print(suppressWarnings(safe_div_restart(1085L, 3L)))
# CHECK-NEXT: [1] 361
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 155L, error = function(e) -77L)))
# CHECK-NEXT: [1] 155
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 155L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 155
print(suppressWarnings(switch("b", a = , b = 156L, c = 312L, d = 468L, -1L)))
# CHECK-NEXT: [1] 156
print(suppressWarnings(safe_div_restart(1092L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 156L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 156L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 156
print(suppressWarnings(switch("c", a = , b = 157L, c = 314L, d = 471L, -1L)))
# CHECK-NEXT: [1] 314
print(suppressWarnings(safe_div_restart(1099L, 1L)))
# CHECK-NEXT: [1] 1099
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 157L, error = function(e) -77L)))
# CHECK-NEXT: [1] 157
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 157L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 157
print(suppressWarnings(switch("d", a = , b = 158L, c = 316L, d = 474L, -1L)))
# CHECK-NEXT: [1] 474
print(suppressWarnings(safe_div_restart(1106L, 2L)))
# CHECK-NEXT: [1] 553
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 158L, error = function(e) -77L)))
# CHECK-NEXT: [1] 158
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 158L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 158
print(suppressWarnings(switch("other", a = , b = 159L, c = 318L, d = 477L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(1113L, 3L)))
# CHECK-NEXT: [1] 371
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 159L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 159L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 159
print(suppressWarnings(switch("a", a = , b = 160L, c = 320L, d = 480L, -1L)))
# CHECK-NEXT: [1] 160
print(suppressWarnings(safe_div_restart(1120L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 160L, error = function(e) -77L)))
# CHECK-NEXT: [1] 160
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 160L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 160
print(suppressWarnings(switch("b", a = , b = 161L, c = 322L, d = 483L, -1L)))
# CHECK-NEXT: [1] 161
print(suppressWarnings(safe_div_restart(1127L, 1L)))
# CHECK-NEXT: [1] 1127
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 161L, error = function(e) -77L)))
# CHECK-NEXT: [1] 161
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 161L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 161
print(suppressWarnings(switch("c", a = , b = 162L, c = 324L, d = 486L, -1L)))
# CHECK-NEXT: [1] 324
print(suppressWarnings(safe_div_restart(1134L, 2L)))
# CHECK-NEXT: [1] 567
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 162L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 162L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 162
print(suppressWarnings(switch("d", a = , b = 163L, c = 326L, d = 489L, -1L)))
# CHECK-NEXT: [1] 489
print(suppressWarnings(safe_div_restart(1141L, 3L)))
# CHECK-NEXT: [1] 380
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 163L, error = function(e) -77L)))
# CHECK-NEXT: [1] 163
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 163L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 163
print(suppressWarnings(switch("other", a = , b = 164L, c = 328L, d = 492L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(1148L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 164L, error = function(e) -77L)))
# CHECK-NEXT: [1] 164
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 164L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 164
print(suppressWarnings(switch("a", a = , b = 165L, c = 330L, d = 495L, -1L)))
# CHECK-NEXT: [1] 165
print(suppressWarnings(safe_div_restart(1155L, 1L)))
# CHECK-NEXT: [1] 1155
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 165L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 165L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 165
print(suppressWarnings(switch("b", a = , b = 166L, c = 332L, d = 498L, -1L)))
# CHECK-NEXT: [1] 166
print(suppressWarnings(safe_div_restart(1162L, 2L)))
# CHECK-NEXT: [1] 581
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 166L, error = function(e) -77L)))
# CHECK-NEXT: [1] 166
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 166L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 166
print(suppressWarnings(switch("c", a = , b = 167L, c = 334L, d = 501L, -1L)))
# CHECK-NEXT: [1] 334
print(suppressWarnings(safe_div_restart(1169L, 3L)))
# CHECK-NEXT: [1] 389
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 167L, error = function(e) -77L)))
# CHECK-NEXT: [1] 167
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 167L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 167
print(suppressWarnings(switch("d", a = , b = 168L, c = 336L, d = 504L, -1L)))
# CHECK-NEXT: [1] 504
print(suppressWarnings(safe_div_restart(1176L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 168L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 168L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 168
print(suppressWarnings(switch("other", a = , b = 169L, c = 338L, d = 507L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(1183L, 1L)))
# CHECK-NEXT: [1] 1183
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 169L, error = function(e) -77L)))
# CHECK-NEXT: [1] 169
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 169L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 169
print(suppressWarnings(switch("a", a = , b = 170L, c = 340L, d = 510L, -1L)))
# CHECK-NEXT: [1] 170
print(suppressWarnings(safe_div_restart(1190L, 2L)))
# CHECK-NEXT: [1] 595
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 170L, error = function(e) -77L)))
# CHECK-NEXT: [1] 170
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 170L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 170
print(suppressWarnings(switch("b", a = , b = 171L, c = 342L, d = 513L, -1L)))
# CHECK-NEXT: [1] 171
print(suppressWarnings(safe_div_restart(1197L, 3L)))
# CHECK-NEXT: [1] 399
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 171L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 171L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 171
print(suppressWarnings(switch("c", a = , b = 172L, c = 344L, d = 516L, -1L)))
# CHECK-NEXT: [1] 344
print(suppressWarnings(safe_div_restart(1204L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 172L, error = function(e) -77L)))
# CHECK-NEXT: [1] 172
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 172L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 172
print(suppressWarnings(switch("d", a = , b = 173L, c = 346L, d = 519L, -1L)))
# CHECK-NEXT: [1] 519
print(suppressWarnings(safe_div_restart(1211L, 1L)))
# CHECK-NEXT: [1] 1211
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 173L, error = function(e) -77L)))
# CHECK-NEXT: [1] 173
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 173L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 173
print(suppressWarnings(switch("other", a = , b = 174L, c = 348L, d = 522L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(1218L, 2L)))
# CHECK-NEXT: [1] 609
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 174L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 174L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 174
print(suppressWarnings(switch("a", a = , b = 175L, c = 350L, d = 525L, -1L)))
# CHECK-NEXT: [1] 175
print(suppressWarnings(safe_div_restart(1225L, 3L)))
# CHECK-NEXT: [1] 408
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 175L, error = function(e) -77L)))
# CHECK-NEXT: [1] 175
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 175L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 175
print(suppressWarnings(switch("b", a = , b = 176L, c = 352L, d = 528L, -1L)))
# CHECK-NEXT: [1] 176
print(suppressWarnings(safe_div_restart(1232L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 176L, error = function(e) -77L)))
# CHECK-NEXT: [1] 176
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 176L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 176
print(suppressWarnings(switch("c", a = , b = 177L, c = 354L, d = 531L, -1L)))
# CHECK-NEXT: [1] 354
print(suppressWarnings(safe_div_restart(1239L, 1L)))
# CHECK-NEXT: [1] 1239
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 177L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 177L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 177
print(suppressWarnings(switch("d", a = , b = 178L, c = 356L, d = 534L, -1L)))
# CHECK-NEXT: [1] 534
print(suppressWarnings(safe_div_restart(1246L, 2L)))
# CHECK-NEXT: [1] 623
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 178L, error = function(e) -77L)))
# CHECK-NEXT: [1] 178
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 178L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 178
print(suppressWarnings(switch("other", a = , b = 179L, c = 358L, d = 537L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(1253L, 3L)))
# CHECK-NEXT: [1] 417
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 179L, error = function(e) -77L)))
# CHECK-NEXT: [1] 179
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 179L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 179
print(suppressWarnings(switch("a", a = , b = 180L, c = 360L, d = 540L, -1L)))
# CHECK-NEXT: [1] 180
print(suppressWarnings(safe_div_restart(1260L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 180L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 180L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 180
print(suppressWarnings(switch("b", a = , b = 181L, c = 362L, d = 543L, -1L)))
# CHECK-NEXT: [1] 181
print(suppressWarnings(safe_div_restart(1267L, 1L)))
# CHECK-NEXT: [1] 1267
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 181L, error = function(e) -77L)))
# CHECK-NEXT: [1] 181
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 181L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 181
print(suppressWarnings(switch("c", a = , b = 182L, c = 364L, d = 546L, -1L)))
# CHECK-NEXT: [1] 364
print(suppressWarnings(safe_div_restart(1274L, 2L)))
# CHECK-NEXT: [1] 637
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 182L, error = function(e) -77L)))
# CHECK-NEXT: [1] 182
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 182L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 182
print(suppressWarnings(switch("d", a = , b = 183L, c = 366L, d = 549L, -1L)))
# CHECK-NEXT: [1] 549
print(suppressWarnings(safe_div_restart(1281L, 3L)))
# CHECK-NEXT: [1] 427
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 183L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 183L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 183
print(suppressWarnings(switch("other", a = , b = 184L, c = 368L, d = 552L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(1288L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 184L, error = function(e) -77L)))
# CHECK-NEXT: [1] 184
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 184L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 184
print(suppressWarnings(switch("a", a = , b = 185L, c = 370L, d = 555L, -1L)))
# CHECK-NEXT: [1] 185
print(suppressWarnings(safe_div_restart(1295L, 1L)))
# CHECK-NEXT: [1] 1295
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 185L, error = function(e) -77L)))
# CHECK-NEXT: [1] 185
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 185L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 185
print(suppressWarnings(switch("b", a = , b = 186L, c = 372L, d = 558L, -1L)))
# CHECK-NEXT: [1] 186
print(suppressWarnings(safe_div_restart(1302L, 2L)))
# CHECK-NEXT: [1] 651
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 186L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 186L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 186
print(suppressWarnings(switch("c", a = , b = 187L, c = 374L, d = 561L, -1L)))
# CHECK-NEXT: [1] 374
print(suppressWarnings(safe_div_restart(1309L, 3L)))
# CHECK-NEXT: [1] 436
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 187L, error = function(e) -77L)))
# CHECK-NEXT: [1] 187
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 187L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 187
print(suppressWarnings(switch("d", a = , b = 188L, c = 376L, d = 564L, -1L)))
# CHECK-NEXT: [1] 564
print(suppressWarnings(safe_div_restart(1316L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 188L, error = function(e) -77L)))
# CHECK-NEXT: [1] 188
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 188L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 188
print(suppressWarnings(switch("other", a = , b = 189L, c = 378L, d = 567L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(1323L, 1L)))
# CHECK-NEXT: [1] 1323
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 189L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 189L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 189
print(suppressWarnings(switch("a", a = , b = 190L, c = 380L, d = 570L, -1L)))
# CHECK-NEXT: [1] 190
print(suppressWarnings(safe_div_restart(1330L, 2L)))
# CHECK-NEXT: [1] 665
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 190L, error = function(e) -77L)))
# CHECK-NEXT: [1] 190
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 190L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 190
print(suppressWarnings(switch("b", a = , b = 191L, c = 382L, d = 573L, -1L)))
# CHECK-NEXT: [1] 191
print(suppressWarnings(safe_div_restart(1337L, 3L)))
# CHECK-NEXT: [1] 445
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 191L, error = function(e) -77L)))
# CHECK-NEXT: [1] 191
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 191L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 191
print(suppressWarnings(switch("c", a = , b = 192L, c = 384L, d = 576L, -1L)))
# CHECK-NEXT: [1] 384
print(suppressWarnings(safe_div_restart(1344L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 192L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 192L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 192
print(suppressWarnings(switch("d", a = , b = 193L, c = 386L, d = 579L, -1L)))
# CHECK-NEXT: [1] 579
print(suppressWarnings(safe_div_restart(1351L, 1L)))
# CHECK-NEXT: [1] 1351
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 193L, error = function(e) -77L)))
# CHECK-NEXT: [1] 193
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 193L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 193
print(suppressWarnings(switch("other", a = , b = 194L, c = 388L, d = 582L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(1358L, 2L)))
# CHECK-NEXT: [1] 679
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 194L, error = function(e) -77L)))
# CHECK-NEXT: [1] 194
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 194L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 194
print(suppressWarnings(switch("a", a = , b = 195L, c = 390L, d = 585L, -1L)))
# CHECK-NEXT: [1] 195
print(suppressWarnings(safe_div_restart(1365L, 3L)))
# CHECK-NEXT: [1] 455
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 195L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 195L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 195
print(suppressWarnings(switch("b", a = , b = 196L, c = 392L, d = 588L, -1L)))
# CHECK-NEXT: [1] 196
print(suppressWarnings(safe_div_restart(1372L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 196L, error = function(e) -77L)))
# CHECK-NEXT: [1] 196
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 196L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 196
print(suppressWarnings(switch("c", a = , b = 197L, c = 394L, d = 591L, -1L)))
# CHECK-NEXT: [1] 394
print(suppressWarnings(safe_div_restart(1379L, 1L)))
# CHECK-NEXT: [1] 1379
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 197L, error = function(e) -77L)))
# CHECK-NEXT: [1] 197
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 197L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 197
print(suppressWarnings(switch("d", a = , b = 198L, c = 396L, d = 594L, -1L)))
# CHECK-NEXT: [1] 594
print(suppressWarnings(safe_div_restart(1386L, 2L)))
# CHECK-NEXT: [1] 693
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 198L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 198L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 198
print(suppressWarnings(switch("other", a = , b = 199L, c = 398L, d = 597L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(1393L, 3L)))
# CHECK-NEXT: [1] 464
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 199L, error = function(e) -77L)))
# CHECK-NEXT: [1] 199
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 199L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 199
print(suppressWarnings(switch("a", a = , b = 200L, c = 400L, d = 600L, -1L)))
# CHECK-NEXT: [1] 200
print(suppressWarnings(safe_div_restart(1400L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 200L, error = function(e) -77L)))
# CHECK-NEXT: [1] 200
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 200L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 200
print(suppressWarnings(switch("b", a = , b = 201L, c = 402L, d = 603L, -1L)))
# CHECK-NEXT: [1] 201
print(suppressWarnings(safe_div_restart(1407L, 1L)))
# CHECK-NEXT: [1] 1407
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 201L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 201L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 201
print(suppressWarnings(switch("c", a = , b = 202L, c = 404L, d = 606L, -1L)))
# CHECK-NEXT: [1] 404
print(suppressWarnings(safe_div_restart(1414L, 2L)))
# CHECK-NEXT: [1] 707
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 202L, error = function(e) -77L)))
# CHECK-NEXT: [1] 202
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 202L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 202
print(suppressWarnings(switch("d", a = , b = 203L, c = 406L, d = 609L, -1L)))
# CHECK-NEXT: [1] 609
print(suppressWarnings(safe_div_restart(1421L, 3L)))
# CHECK-NEXT: [1] 473
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 203L, error = function(e) -77L)))
# CHECK-NEXT: [1] 203
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 203L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 203
print(suppressWarnings(switch("other", a = , b = 204L, c = 408L, d = 612L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(1428L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 204L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 204L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 204
print(suppressWarnings(switch("a", a = , b = 205L, c = 410L, d = 615L, -1L)))
# CHECK-NEXT: [1] 205
print(suppressWarnings(safe_div_restart(1435L, 1L)))
# CHECK-NEXT: [1] 1435
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 205L, error = function(e) -77L)))
# CHECK-NEXT: [1] 205
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 205L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 205
print(suppressWarnings(switch("b", a = , b = 206L, c = 412L, d = 618L, -1L)))
# CHECK-NEXT: [1] 206
print(suppressWarnings(safe_div_restart(1442L, 2L)))
# CHECK-NEXT: [1] 721
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 206L, error = function(e) -77L)))
# CHECK-NEXT: [1] 206
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 206L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 206
print(suppressWarnings(switch("c", a = , b = 207L, c = 414L, d = 621L, -1L)))
# CHECK-NEXT: [1] 414
print(suppressWarnings(safe_div_restart(1449L, 3L)))
# CHECK-NEXT: [1] 483
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 207L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 207L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 207
print(suppressWarnings(switch("d", a = , b = 208L, c = 416L, d = 624L, -1L)))
# CHECK-NEXT: [1] 624
print(suppressWarnings(safe_div_restart(1456L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 208L, error = function(e) -77L)))
# CHECK-NEXT: [1] 208
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 208L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 208
print(suppressWarnings(switch("other", a = , b = 209L, c = 418L, d = 627L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(1463L, 1L)))
# CHECK-NEXT: [1] 1463
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 209L, error = function(e) -77L)))
# CHECK-NEXT: [1] 209
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 209L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 209
print(suppressWarnings(switch("a", a = , b = 210L, c = 420L, d = 630L, -1L)))
# CHECK-NEXT: [1] 210
print(suppressWarnings(safe_div_restart(1470L, 2L)))
# CHECK-NEXT: [1] 735
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 210L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 210L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 210
print(suppressWarnings(switch("b", a = , b = 211L, c = 422L, d = 633L, -1L)))
# CHECK-NEXT: [1] 211
print(suppressWarnings(safe_div_restart(1477L, 3L)))
# CHECK-NEXT: [1] 492
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 211L, error = function(e) -77L)))
# CHECK-NEXT: [1] 211
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 211L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 211
print(suppressWarnings(switch("c", a = , b = 212L, c = 424L, d = 636L, -1L)))
# CHECK-NEXT: [1] 424
print(suppressWarnings(safe_div_restart(1484L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 212L, error = function(e) -77L)))
# CHECK-NEXT: [1] 212
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 212L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 212
print(suppressWarnings(switch("d", a = , b = 213L, c = 426L, d = 639L, -1L)))
# CHECK-NEXT: [1] 639
print(suppressWarnings(safe_div_restart(1491L, 1L)))
# CHECK-NEXT: [1] 1491
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 213L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 213L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 213
print(suppressWarnings(switch("other", a = , b = 214L, c = 428L, d = 642L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(1498L, 2L)))
# CHECK-NEXT: [1] 749
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 214L, error = function(e) -77L)))
# CHECK-NEXT: [1] 214
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 214L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 214
print(suppressWarnings(switch("a", a = , b = 215L, c = 430L, d = 645L, -1L)))
# CHECK-NEXT: [1] 215
print(suppressWarnings(safe_div_restart(1505L, 3L)))
# CHECK-NEXT: [1] 501
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 215L, error = function(e) -77L)))
# CHECK-NEXT: [1] 215
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 215L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 215
print(suppressWarnings(switch("b", a = , b = 216L, c = 432L, d = 648L, -1L)))
# CHECK-NEXT: [1] 216
print(suppressWarnings(safe_div_restart(1512L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 216L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 216L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 216
print(suppressWarnings(switch("c", a = , b = 217L, c = 434L, d = 651L, -1L)))
# CHECK-NEXT: [1] 434
print(suppressWarnings(safe_div_restart(1519L, 1L)))
# CHECK-NEXT: [1] 1519
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 217L, error = function(e) -77L)))
# CHECK-NEXT: [1] 217
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 217L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 217
print(suppressWarnings(switch("d", a = , b = 218L, c = 436L, d = 654L, -1L)))
# CHECK-NEXT: [1] 654
print(suppressWarnings(safe_div_restart(1526L, 2L)))
# CHECK-NEXT: [1] 763
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 218L, error = function(e) -77L)))
# CHECK-NEXT: [1] 218
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 218L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 218
print(suppressWarnings(switch("other", a = , b = 219L, c = 438L, d = 657L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(1533L, 3L)))
# CHECK-NEXT: [1] 511
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 219L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 219L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 219
print(suppressWarnings(switch("a", a = , b = 220L, c = 440L, d = 660L, -1L)))
# CHECK-NEXT: [1] 220
print(suppressWarnings(safe_div_restart(1540L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 220L, error = function(e) -77L)))
# CHECK-NEXT: [1] 220
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 220L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 220
print(suppressWarnings(switch("b", a = , b = 221L, c = 442L, d = 663L, -1L)))
# CHECK-NEXT: [1] 221
print(suppressWarnings(safe_div_restart(1547L, 1L)))
# CHECK-NEXT: [1] 1547
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 221L, error = function(e) -77L)))
# CHECK-NEXT: [1] 221
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 221L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 221
print(suppressWarnings(switch("c", a = , b = 222L, c = 444L, d = 666L, -1L)))
# CHECK-NEXT: [1] 444
print(suppressWarnings(safe_div_restart(1554L, 2L)))
# CHECK-NEXT: [1] 777
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 222L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 222L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 222
print(suppressWarnings(switch("d", a = , b = 223L, c = 446L, d = 669L, -1L)))
# CHECK-NEXT: [1] 669
print(suppressWarnings(safe_div_restart(1561L, 3L)))
# CHECK-NEXT: [1] 520
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 223L, error = function(e) -77L)))
# CHECK-NEXT: [1] 223
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 223L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 223
print(suppressWarnings(switch("other", a = , b = 224L, c = 448L, d = 672L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(1568L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 224L, error = function(e) -77L)))
# CHECK-NEXT: [1] 224
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 224L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 224
print(suppressWarnings(switch("a", a = , b = 225L, c = 450L, d = 675L, -1L)))
# CHECK-NEXT: [1] 225
print(suppressWarnings(safe_div_restart(1575L, 1L)))
# CHECK-NEXT: [1] 1575
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 225L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 225L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 225
print(suppressWarnings(switch("b", a = , b = 226L, c = 452L, d = 678L, -1L)))
# CHECK-NEXT: [1] 226
print(suppressWarnings(safe_div_restart(1582L, 2L)))
# CHECK-NEXT: [1] 791
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 226L, error = function(e) -77L)))
# CHECK-NEXT: [1] 226
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 226L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 226
print(suppressWarnings(switch("c", a = , b = 227L, c = 454L, d = 681L, -1L)))
# CHECK-NEXT: [1] 454
print(suppressWarnings(safe_div_restart(1589L, 3L)))
# CHECK-NEXT: [1] 529
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 227L, error = function(e) -77L)))
# CHECK-NEXT: [1] 227
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 227L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 227
print(suppressWarnings(switch("d", a = , b = 228L, c = 456L, d = 684L, -1L)))
# CHECK-NEXT: [1] 684
print(suppressWarnings(safe_div_restart(1596L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 228L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 228L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 228
print(suppressWarnings(switch("other", a = , b = 229L, c = 458L, d = 687L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(1603L, 1L)))
# CHECK-NEXT: [1] 1603
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 229L, error = function(e) -77L)))
# CHECK-NEXT: [1] 229
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 229L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 229
print(suppressWarnings(switch("a", a = , b = 230L, c = 460L, d = 690L, -1L)))
# CHECK-NEXT: [1] 230
print(suppressWarnings(safe_div_restart(1610L, 2L)))
# CHECK-NEXT: [1] 805
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 230L, error = function(e) -77L)))
# CHECK-NEXT: [1] 230
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 230L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 230
print(suppressWarnings(switch("b", a = , b = 231L, c = 462L, d = 693L, -1L)))
# CHECK-NEXT: [1] 231
print(suppressWarnings(safe_div_restart(1617L, 3L)))
# CHECK-NEXT: [1] 539
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 231L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 231L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 231
print(suppressWarnings(switch("c", a = , b = 232L, c = 464L, d = 696L, -1L)))
# CHECK-NEXT: [1] 464
print(suppressWarnings(safe_div_restart(1624L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 232L, error = function(e) -77L)))
# CHECK-NEXT: [1] 232
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 232L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 232
print(suppressWarnings(switch("d", a = , b = 233L, c = 466L, d = 699L, -1L)))
# CHECK-NEXT: [1] 699
print(suppressWarnings(safe_div_restart(1631L, 1L)))
# CHECK-NEXT: [1] 1631
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 233L, error = function(e) -77L)))
# CHECK-NEXT: [1] 233
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 233L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 233
print(suppressWarnings(switch("other", a = , b = 234L, c = 468L, d = 702L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(1638L, 2L)))
# CHECK-NEXT: [1] 819
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 234L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 234L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 234
print(suppressWarnings(switch("a", a = , b = 235L, c = 470L, d = 705L, -1L)))
# CHECK-NEXT: [1] 235
print(suppressWarnings(safe_div_restart(1645L, 3L)))
# CHECK-NEXT: [1] 548
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 235L, error = function(e) -77L)))
# CHECK-NEXT: [1] 235
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 235L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 235
print(suppressWarnings(switch("b", a = , b = 236L, c = 472L, d = 708L, -1L)))
# CHECK-NEXT: [1] 236
print(suppressWarnings(safe_div_restart(1652L, 0L)))
# CHECK-NEXT: [1] -999
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 236L, error = function(e) -77L)))
# CHECK-NEXT: [1] 236
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 236L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 236
print(suppressWarnings(switch("c", a = , b = 237L, c = 474L, d = 711L, -1L)))
# CHECK-NEXT: [1] 474
print(suppressWarnings(safe_div_restart(1659L, 1L)))
# CHECK-NEXT: [1] 1659
print(suppressWarnings(tryCatch(if (0L == 0L) stop("e") else 237L, error = function(e) -77L)))
# CHECK-NEXT: [1] -77
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 237L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 237
print(suppressWarnings(switch("d", a = , b = 238L, c = 476L, d = 714L, -1L)))
# CHECK-NEXT: [1] 714
print(suppressWarnings(safe_div_restart(1666L, 2L)))
# CHECK-NEXT: [1] 833
print(suppressWarnings(tryCatch(if (1L == 0L) stop("e") else 238L, error = function(e) -77L)))
# CHECK-NEXT: [1] 238
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 238L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 238
print(suppressWarnings(switch("other", a = , b = 239L, c = 478L, d = 717L, -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings(safe_div_restart(1673L, 3L)))
# CHECK-NEXT: [1] 557
print(suppressWarnings(tryCatch(if (2L == 0L) stop("e") else 239L, error = function(e) -77L)))
# CHECK-NEXT: [1] 239
print(suppressWarnings({ tag <- 0L; (function() { on.exit(tag <<- tag + 239L, add = TRUE); on.exit(tag <<- tag * 2L, add = TRUE, after = FALSE) })(); tag }))
# CHECK-NEXT: [1] 239
