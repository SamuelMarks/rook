# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 08 Combinatoric NSE, Language Objects, bquote & Frame Matrix
# RUN: %rook run %s

sub_fn <- function(expr_arg) deparse(substitute(expr_arg))
frame_depth_fn <- function(n) if (n <= 0L) sys.nframe() else frame_depth_fn(n - 1L)
caller_val_fn <- function() { local_k <- 999L; eval(quote(local_k), envir = parent.frame()) }

print(suppressWarnings(eval(call("*", 1L, 1L))))
# CHECK: [1] 1
print(suppressWarnings(eval(bquote(.(1L) * .(1L)))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(sub_fn(x_1 * 1L)))
# CHECK-NEXT: [1] "x_1 * 1L"
print(suppressWarnings(do.call("*", list(1L, 1L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(call("^", 1L, 2L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(bquote(.(1L) ^ .(2L)))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(sub_fn(x_1 ^ 2L)))
# CHECK-NEXT: [1] "x_1^2L"
print(suppressWarnings(do.call("^", list(1L, 2L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(call("+", 1L, 3L))))
# CHECK-NEXT: [1] 4
print(suppressWarnings(eval(bquote(.(1L) + .(3L)))))
# CHECK-NEXT: [1] 4
print(suppressWarnings(sub_fn(x_1 + 3L)))
# CHECK-NEXT: [1] "x_1 + 3L"
print(suppressWarnings(do.call("+", list(1L, 3L))))
# CHECK-NEXT: [1] 4
print(suppressWarnings(eval(call("-", 1L, 4L))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(eval(bquote(.(1L) - .(4L)))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(sub_fn(x_1 - 4L)))
# CHECK-NEXT: [1] "x_1 - 4L"
print(suppressWarnings(do.call("-", list(1L, 4L))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(eval(call("*", 1L, 5L))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(eval(bquote(.(1L) * .(5L)))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(sub_fn(x_1 * 5L)))
# CHECK-NEXT: [1] "x_1 * 5L"
print(suppressWarnings(do.call("*", list(1L, 5L))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(eval(call("^", 1L, 6L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(bquote(.(1L) ^ .(6L)))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(sub_fn(x_1 ^ 6L)))
# CHECK-NEXT: [1] "x_1^6L"
print(suppressWarnings(do.call("^", list(1L, 6L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(call("+", 1L, 7L))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(eval(bquote(.(1L) + .(7L)))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(sub_fn(x_1 + 7L)))
# CHECK-NEXT: [1] "x_1 + 7L"
print(suppressWarnings(do.call("+", list(1L, 7L))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(eval(call("-", 1L, 8L))))
# CHECK-NEXT: [1] -7
print(suppressWarnings(eval(bquote(.(1L) - .(8L)))))
# CHECK-NEXT: [1] -7
print(suppressWarnings(sub_fn(x_1 - 8L)))
# CHECK-NEXT: [1] "x_1 - 8L"
print(suppressWarnings(do.call("-", list(1L, 8L))))
# CHECK-NEXT: [1] -7
print(suppressWarnings(eval(call("*", 1L, 9L))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(eval(bquote(.(1L) * .(9L)))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(sub_fn(x_1 * 9L)))
# CHECK-NEXT: [1] "x_1 * 9L"
print(suppressWarnings(do.call("*", list(1L, 9L))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(eval(call("^", 1L, 10L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(bquote(.(1L) ^ .(10L)))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(sub_fn(x_1 ^ 10L)))
# CHECK-NEXT: [1] "x_1^10L"
print(suppressWarnings(do.call("^", list(1L, 10L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(call("+", 1L, 11L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(bquote(.(1L) + .(11L)))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(sub_fn(x_1 + 11L)))
# CHECK-NEXT: [1] "x_1 + 11L"
print(suppressWarnings(do.call("+", list(1L, 11L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(call("-", 1L, 12L))))
# CHECK-NEXT: [1] -11
print(suppressWarnings(eval(bquote(.(1L) - .(12L)))))
# CHECK-NEXT: [1] -11
print(suppressWarnings(sub_fn(x_1 - 12L)))
# CHECK-NEXT: [1] "x_1 - 12L"
print(suppressWarnings(do.call("-", list(1L, 12L))))
# CHECK-NEXT: [1] -11
print(suppressWarnings(eval(call("*", 1L, 13L))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(eval(bquote(.(1L) * .(13L)))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(sub_fn(x_1 * 13L)))
# CHECK-NEXT: [1] "x_1 * 13L"
print(suppressWarnings(do.call("*", list(1L, 13L))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(eval(call("^", 1L, 14L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(bquote(.(1L) ^ .(14L)))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(sub_fn(x_1 ^ 14L)))
# CHECK-NEXT: [1] "x_1^14L"
print(suppressWarnings(do.call("^", list(1L, 14L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(call("+", 1L, 15L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(bquote(.(1L) + .(15L)))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(sub_fn(x_1 + 15L)))
# CHECK-NEXT: [1] "x_1 + 15L"
print(suppressWarnings(do.call("+", list(1L, 15L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(call("-", 1L, 16L))))
# CHECK-NEXT: [1] -15
print(suppressWarnings(eval(bquote(.(1L) - .(16L)))))
# CHECK-NEXT: [1] -15
print(suppressWarnings(sub_fn(x_1 - 16L)))
# CHECK-NEXT: [1] "x_1 - 16L"
print(suppressWarnings(do.call("-", list(1L, 16L))))
# CHECK-NEXT: [1] -15
print(suppressWarnings(eval(call("*", 1L, 17L))))
# CHECK-NEXT: [1] 17
print(suppressWarnings(eval(bquote(.(1L) * .(17L)))))
# CHECK-NEXT: [1] 17
print(suppressWarnings(sub_fn(x_1 * 17L)))
# CHECK-NEXT: [1] "x_1 * 17L"
print(suppressWarnings(do.call("*", list(1L, 17L))))
# CHECK-NEXT: [1] 17
print(suppressWarnings(eval(call("^", 2L, 1L))))
# CHECK-NEXT: [1] 2
print(suppressWarnings(eval(bquote(.(2L) ^ .(1L)))))
# CHECK-NEXT: [1] 2
print(suppressWarnings(sub_fn(x_2 ^ 1L)))
# CHECK-NEXT: [1] "x_2^1L"
print(suppressWarnings(do.call("^", list(2L, 1L))))
# CHECK-NEXT: [1] 2
print(suppressWarnings(eval(call("+", 2L, 2L))))
# CHECK-NEXT: [1] 4
print(suppressWarnings(eval(bquote(.(2L) + .(2L)))))
# CHECK-NEXT: [1] 4
print(suppressWarnings(sub_fn(x_2 + 2L)))
# CHECK-NEXT: [1] "x_2 + 2L"
print(suppressWarnings(do.call("+", list(2L, 2L))))
# CHECK-NEXT: [1] 4
print(suppressWarnings(eval(call("-", 2L, 3L))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(eval(bquote(.(2L) - .(3L)))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(sub_fn(x_2 - 3L)))
# CHECK-NEXT: [1] "x_2 - 3L"
print(suppressWarnings(do.call("-", list(2L, 3L))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(eval(call("*", 2L, 4L))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(eval(bquote(.(2L) * .(4L)))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(sub_fn(x_2 * 4L)))
# CHECK-NEXT: [1] "x_2 * 4L"
print(suppressWarnings(do.call("*", list(2L, 4L))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(eval(call("^", 2L, 5L))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(eval(bquote(.(2L) ^ .(5L)))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(sub_fn(x_2 ^ 5L)))
# CHECK-NEXT: [1] "x_2^5L"
print(suppressWarnings(do.call("^", list(2L, 5L))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(eval(call("+", 2L, 6L))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(eval(bquote(.(2L) + .(6L)))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(sub_fn(x_2 + 6L)))
# CHECK-NEXT: [1] "x_2 + 6L"
print(suppressWarnings(do.call("+", list(2L, 6L))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(eval(call("-", 2L, 7L))))
# CHECK-NEXT: [1] -5
print(suppressWarnings(eval(bquote(.(2L) - .(7L)))))
# CHECK-NEXT: [1] -5
print(suppressWarnings(sub_fn(x_2 - 7L)))
# CHECK-NEXT: [1] "x_2 - 7L"
print(suppressWarnings(do.call("-", list(2L, 7L))))
# CHECK-NEXT: [1] -5
print(suppressWarnings(eval(call("*", 2L, 8L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(bquote(.(2L) * .(8L)))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(sub_fn(x_2 * 8L)))
# CHECK-NEXT: [1] "x_2 * 8L"
print(suppressWarnings(do.call("*", list(2L, 8L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(call("^", 2L, 9L))))
# CHECK-NEXT: [1] 512
print(suppressWarnings(eval(bquote(.(2L) ^ .(9L)))))
# CHECK-NEXT: [1] 512
print(suppressWarnings(sub_fn(x_2 ^ 9L)))
# CHECK-NEXT: [1] "x_2^9L"
print(suppressWarnings(do.call("^", list(2L, 9L))))
# CHECK-NEXT: [1] 512
print(suppressWarnings(eval(call("+", 2L, 10L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(bquote(.(2L) + .(10L)))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(sub_fn(x_2 + 10L)))
# CHECK-NEXT: [1] "x_2 + 10L"
print(suppressWarnings(do.call("+", list(2L, 10L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(call("-", 2L, 11L))))
# CHECK-NEXT: [1] -9
print(suppressWarnings(eval(bquote(.(2L) - .(11L)))))
# CHECK-NEXT: [1] -9
print(suppressWarnings(sub_fn(x_2 - 11L)))
# CHECK-NEXT: [1] "x_2 - 11L"
print(suppressWarnings(do.call("-", list(2L, 11L))))
# CHECK-NEXT: [1] -9
print(suppressWarnings(eval(call("*", 2L, 12L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(bquote(.(2L) * .(12L)))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(sub_fn(x_2 * 12L)))
# CHECK-NEXT: [1] "x_2 * 12L"
print(suppressWarnings(do.call("*", list(2L, 12L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(call("^", 2L, 13L))))
# CHECK-NEXT: [1] 8192
print(suppressWarnings(eval(bquote(.(2L) ^ .(13L)))))
# CHECK-NEXT: [1] 8192
print(suppressWarnings(sub_fn(x_2 ^ 13L)))
# CHECK-NEXT: [1] "x_2^13L"
print(suppressWarnings(do.call("^", list(2L, 13L))))
# CHECK-NEXT: [1] 8192
print(suppressWarnings(eval(call("+", 2L, 14L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(bquote(.(2L) + .(14L)))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(sub_fn(x_2 + 14L)))
# CHECK-NEXT: [1] "x_2 + 14L"
print(suppressWarnings(do.call("+", list(2L, 14L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(call("-", 2L, 15L))))
# CHECK-NEXT: [1] -13
print(suppressWarnings(eval(bquote(.(2L) - .(15L)))))
# CHECK-NEXT: [1] -13
print(suppressWarnings(sub_fn(x_2 - 15L)))
# CHECK-NEXT: [1] "x_2 - 15L"
print(suppressWarnings(do.call("-", list(2L, 15L))))
# CHECK-NEXT: [1] -13
print(suppressWarnings(eval(call("*", 2L, 16L))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(eval(bquote(.(2L) * .(16L)))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(sub_fn(x_2 * 16L)))
# CHECK-NEXT: [1] "x_2 * 16L"
print(suppressWarnings(do.call("*", list(2L, 16L))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(eval(call("^", 2L, 17L))))
# CHECK-NEXT: [1] 131072
print(suppressWarnings(eval(bquote(.(2L) ^ .(17L)))))
# CHECK-NEXT: [1] 131072
print(suppressWarnings(sub_fn(x_2 ^ 17L)))
# CHECK-NEXT: [1] "x_2^17L"
print(suppressWarnings(do.call("^", list(2L, 17L))))
# CHECK-NEXT: [1] 131072
print(suppressWarnings(eval(call("+", 3L, 1L))))
# CHECK-NEXT: [1] 4
print(suppressWarnings(eval(bquote(.(3L) + .(1L)))))
# CHECK-NEXT: [1] 4
print(suppressWarnings(sub_fn(x_3 + 1L)))
# CHECK-NEXT: [1] "x_3 + 1L"
print(suppressWarnings(do.call("+", list(3L, 1L))))
# CHECK-NEXT: [1] 4
print(suppressWarnings(eval(call("-", 3L, 2L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(bquote(.(3L) - .(2L)))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(sub_fn(x_3 - 2L)))
# CHECK-NEXT: [1] "x_3 - 2L"
print(suppressWarnings(do.call("-", list(3L, 2L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(call("*", 3L, 3L))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(eval(bquote(.(3L) * .(3L)))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(sub_fn(x_3 * 3L)))
# CHECK-NEXT: [1] "x_3 * 3L"
print(suppressWarnings(do.call("*", list(3L, 3L))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(eval(call("^", 3L, 4L))))
# CHECK-NEXT: [1] 81
print(suppressWarnings(eval(bquote(.(3L) ^ .(4L)))))
# CHECK-NEXT: [1] 81
print(suppressWarnings(sub_fn(x_3 ^ 4L)))
# CHECK-NEXT: [1] "x_3^4L"
print(suppressWarnings(do.call("^", list(3L, 4L))))
# CHECK-NEXT: [1] 81
print(suppressWarnings(eval(call("+", 3L, 5L))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(eval(bquote(.(3L) + .(5L)))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(sub_fn(x_3 + 5L)))
# CHECK-NEXT: [1] "x_3 + 5L"
print(suppressWarnings(do.call("+", list(3L, 5L))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(eval(call("-", 3L, 6L))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(eval(bquote(.(3L) - .(6L)))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(sub_fn(x_3 - 6L)))
# CHECK-NEXT: [1] "x_3 - 6L"
print(suppressWarnings(do.call("-", list(3L, 6L))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(eval(call("*", 3L, 7L))))
# CHECK-NEXT: [1] 21
print(suppressWarnings(eval(bquote(.(3L) * .(7L)))))
# CHECK-NEXT: [1] 21
print(suppressWarnings(sub_fn(x_3 * 7L)))
# CHECK-NEXT: [1] "x_3 * 7L"
print(suppressWarnings(do.call("*", list(3L, 7L))))
# CHECK-NEXT: [1] 21
print(suppressWarnings(eval(call("^", 3L, 8L))))
# CHECK-NEXT: [1] 6561
print(suppressWarnings(eval(bquote(.(3L) ^ .(8L)))))
# CHECK-NEXT: [1] 6561
print(suppressWarnings(sub_fn(x_3 ^ 8L)))
# CHECK-NEXT: [1] "x_3^8L"
print(suppressWarnings(do.call("^", list(3L, 8L))))
# CHECK-NEXT: [1] 6561
print(suppressWarnings(eval(call("+", 3L, 9L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(bquote(.(3L) + .(9L)))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(sub_fn(x_3 + 9L)))
# CHECK-NEXT: [1] "x_3 + 9L"
print(suppressWarnings(do.call("+", list(3L, 9L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(call("-", 3L, 10L))))
# CHECK-NEXT: [1] -7
print(suppressWarnings(eval(bquote(.(3L) - .(10L)))))
# CHECK-NEXT: [1] -7
print(suppressWarnings(sub_fn(x_3 - 10L)))
# CHECK-NEXT: [1] "x_3 - 10L"
print(suppressWarnings(do.call("-", list(3L, 10L))))
# CHECK-NEXT: [1] -7
print(suppressWarnings(eval(call("*", 3L, 11L))))
# CHECK-NEXT: [1] 33
print(suppressWarnings(eval(bquote(.(3L) * .(11L)))))
# CHECK-NEXT: [1] 33
print(suppressWarnings(sub_fn(x_3 * 11L)))
# CHECK-NEXT: [1] "x_3 * 11L"
print(suppressWarnings(do.call("*", list(3L, 11L))))
# CHECK-NEXT: [1] 33
print(suppressWarnings(eval(call("^", 3L, 12L))))
# CHECK-NEXT: [1] 531441
print(suppressWarnings(eval(bquote(.(3L) ^ .(12L)))))
# CHECK-NEXT: [1] 531441
print(suppressWarnings(sub_fn(x_3 ^ 12L)))
# CHECK-NEXT: [1] "x_3^12L"
print(suppressWarnings(do.call("^", list(3L, 12L))))
# CHECK-NEXT: [1] 531441
print(suppressWarnings(eval(call("+", 3L, 13L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(bquote(.(3L) + .(13L)))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(sub_fn(x_3 + 13L)))
# CHECK-NEXT: [1] "x_3 + 13L"
print(suppressWarnings(do.call("+", list(3L, 13L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(call("-", 3L, 14L))))
# CHECK-NEXT: [1] -11
print(suppressWarnings(eval(bquote(.(3L) - .(14L)))))
# CHECK-NEXT: [1] -11
print(suppressWarnings(sub_fn(x_3 - 14L)))
# CHECK-NEXT: [1] "x_3 - 14L"
print(suppressWarnings(do.call("-", list(3L, 14L))))
# CHECK-NEXT: [1] -11
print(suppressWarnings(eval(call("*", 3L, 15L))))
# CHECK-NEXT: [1] 45
print(suppressWarnings(eval(bquote(.(3L) * .(15L)))))
# CHECK-NEXT: [1] 45
print(suppressWarnings(sub_fn(x_3 * 15L)))
# CHECK-NEXT: [1] "x_3 * 15L"
print(suppressWarnings(do.call("*", list(3L, 15L))))
# CHECK-NEXT: [1] 45
print(suppressWarnings(eval(call("^", 3L, 16L))))
# CHECK-NEXT: [1] 43046721
print(suppressWarnings(eval(bquote(.(3L) ^ .(16L)))))
# CHECK-NEXT: [1] 43046721
print(suppressWarnings(sub_fn(x_3 ^ 16L)))
# CHECK-NEXT: [1] "x_3^16L"
print(suppressWarnings(do.call("^", list(3L, 16L))))
# CHECK-NEXT: [1] 43046721
print(suppressWarnings(eval(call("+", 3L, 17L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(bquote(.(3L) + .(17L)))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(sub_fn(x_3 + 17L)))
# CHECK-NEXT: [1] "x_3 + 17L"
print(suppressWarnings(do.call("+", list(3L, 17L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(call("-", 4L, 1L))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(eval(bquote(.(4L) - .(1L)))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(sub_fn(x_4 - 1L)))
# CHECK-NEXT: [1] "x_4 - 1L"
print(suppressWarnings(do.call("-", list(4L, 1L))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(eval(call("*", 4L, 2L))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(eval(bquote(.(4L) * .(2L)))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(sub_fn(x_4 * 2L)))
# CHECK-NEXT: [1] "x_4 * 2L"
print(suppressWarnings(do.call("*", list(4L, 2L))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(eval(call("^", 4L, 3L))))
# CHECK-NEXT: [1] 64
print(suppressWarnings(eval(bquote(.(4L) ^ .(3L)))))
# CHECK-NEXT: [1] 64
print(suppressWarnings(sub_fn(x_4 ^ 3L)))
# CHECK-NEXT: [1] "x_4^3L"
print(suppressWarnings(do.call("^", list(4L, 3L))))
# CHECK-NEXT: [1] 64
print(suppressWarnings(eval(call("+", 4L, 4L))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(eval(bquote(.(4L) + .(4L)))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(sub_fn(x_4 + 4L)))
# CHECK-NEXT: [1] "x_4 + 4L"
print(suppressWarnings(do.call("+", list(4L, 4L))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(eval(call("-", 4L, 5L))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(eval(bquote(.(4L) - .(5L)))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(sub_fn(x_4 - 5L)))
# CHECK-NEXT: [1] "x_4 - 5L"
print(suppressWarnings(do.call("-", list(4L, 5L))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(eval(call("*", 4L, 6L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(bquote(.(4L) * .(6L)))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(sub_fn(x_4 * 6L)))
# CHECK-NEXT: [1] "x_4 * 6L"
print(suppressWarnings(do.call("*", list(4L, 6L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(call("^", 4L, 7L))))
# CHECK-NEXT: [1] 16384
print(suppressWarnings(eval(bquote(.(4L) ^ .(7L)))))
# CHECK-NEXT: [1] 16384
print(suppressWarnings(sub_fn(x_4 ^ 7L)))
# CHECK-NEXT: [1] "x_4^7L"
print(suppressWarnings(do.call("^", list(4L, 7L))))
# CHECK-NEXT: [1] 16384
print(suppressWarnings(eval(call("+", 4L, 8L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(bquote(.(4L) + .(8L)))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(sub_fn(x_4 + 8L)))
# CHECK-NEXT: [1] "x_4 + 8L"
print(suppressWarnings(do.call("+", list(4L, 8L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(call("-", 4L, 9L))))
# CHECK-NEXT: [1] -5
print(suppressWarnings(eval(bquote(.(4L) - .(9L)))))
# CHECK-NEXT: [1] -5
print(suppressWarnings(sub_fn(x_4 - 9L)))
# CHECK-NEXT: [1] "x_4 - 9L"
print(suppressWarnings(do.call("-", list(4L, 9L))))
# CHECK-NEXT: [1] -5
print(suppressWarnings(eval(call("*", 4L, 10L))))
# CHECK-NEXT: [1] 40
print(suppressWarnings(eval(bquote(.(4L) * .(10L)))))
# CHECK-NEXT: [1] 40
print(suppressWarnings(sub_fn(x_4 * 10L)))
# CHECK-NEXT: [1] "x_4 * 10L"
print(suppressWarnings(do.call("*", list(4L, 10L))))
# CHECK-NEXT: [1] 40
print(suppressWarnings(eval(call("^", 4L, 11L))))
# CHECK-NEXT: [1] 4194304
print(suppressWarnings(eval(bquote(.(4L) ^ .(11L)))))
# CHECK-NEXT: [1] 4194304
print(suppressWarnings(sub_fn(x_4 ^ 11L)))
# CHECK-NEXT: [1] "x_4^11L"
print(suppressWarnings(do.call("^", list(4L, 11L))))
# CHECK-NEXT: [1] 4194304
print(suppressWarnings(eval(call("+", 4L, 12L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(bquote(.(4L) + .(12L)))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(sub_fn(x_4 + 12L)))
# CHECK-NEXT: [1] "x_4 + 12L"
print(suppressWarnings(do.call("+", list(4L, 12L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(call("-", 4L, 13L))))
# CHECK-NEXT: [1] -9
print(suppressWarnings(eval(bquote(.(4L) - .(13L)))))
# CHECK-NEXT: [1] -9
print(suppressWarnings(sub_fn(x_4 - 13L)))
# CHECK-NEXT: [1] "x_4 - 13L"
print(suppressWarnings(do.call("-", list(4L, 13L))))
# CHECK-NEXT: [1] -9
print(suppressWarnings(eval(call("*", 4L, 14L))))
# CHECK-NEXT: [1] 56
print(suppressWarnings(eval(bquote(.(4L) * .(14L)))))
# CHECK-NEXT: [1] 56
print(suppressWarnings(sub_fn(x_4 * 14L)))
# CHECK-NEXT: [1] "x_4 * 14L"
print(suppressWarnings(do.call("*", list(4L, 14L))))
# CHECK-NEXT: [1] 56
print(suppressWarnings(eval(call("^", 4L, 15L))))
# CHECK-NEXT: [1] 1073741824
print(suppressWarnings(eval(bquote(.(4L) ^ .(15L)))))
# CHECK-NEXT: [1] 1073741824
print(suppressWarnings(sub_fn(x_4 ^ 15L)))
# CHECK-NEXT: [1] "x_4^15L"
print(suppressWarnings(do.call("^", list(4L, 15L))))
# CHECK-NEXT: [1] 1073741824
print(suppressWarnings(eval(call("+", 4L, 16L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(bquote(.(4L) + .(16L)))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(sub_fn(x_4 + 16L)))
# CHECK-NEXT: [1] "x_4 + 16L"
print(suppressWarnings(do.call("+", list(4L, 16L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(call("-", 4L, 17L))))
# CHECK-NEXT: [1] -13
print(suppressWarnings(eval(bquote(.(4L) - .(17L)))))
# CHECK-NEXT: [1] -13
print(suppressWarnings(sub_fn(x_4 - 17L)))
# CHECK-NEXT: [1] "x_4 - 17L"
print(suppressWarnings(do.call("-", list(4L, 17L))))
# CHECK-NEXT: [1] -13
print(suppressWarnings(eval(call("*", 5L, 1L))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(eval(bquote(.(5L) * .(1L)))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(sub_fn(x_5 * 1L)))
# CHECK-NEXT: [1] "x_5 * 1L"
print(suppressWarnings(do.call("*", list(5L, 1L))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(eval(call("^", 5L, 2L))))
# CHECK-NEXT: [1] 25
print(suppressWarnings(eval(bquote(.(5L) ^ .(2L)))))
# CHECK-NEXT: [1] 25
print(suppressWarnings(sub_fn(x_5 ^ 2L)))
# CHECK-NEXT: [1] "x_5^2L"
print(suppressWarnings(do.call("^", list(5L, 2L))))
# CHECK-NEXT: [1] 25
print(suppressWarnings(eval(call("+", 5L, 3L))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(eval(bquote(.(5L) + .(3L)))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(sub_fn(x_5 + 3L)))
# CHECK-NEXT: [1] "x_5 + 3L"
print(suppressWarnings(do.call("+", list(5L, 3L))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(eval(call("-", 5L, 4L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(bquote(.(5L) - .(4L)))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(sub_fn(x_5 - 4L)))
# CHECK-NEXT: [1] "x_5 - 4L"
print(suppressWarnings(do.call("-", list(5L, 4L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(call("*", 5L, 5L))))
# CHECK-NEXT: [1] 25
print(suppressWarnings(eval(bquote(.(5L) * .(5L)))))
# CHECK-NEXT: [1] 25
print(suppressWarnings(sub_fn(x_5 * 5L)))
# CHECK-NEXT: [1] "x_5 * 5L"
print(suppressWarnings(do.call("*", list(5L, 5L))))
# CHECK-NEXT: [1] 25
print(suppressWarnings(eval(call("^", 5L, 6L))))
# CHECK-NEXT: [1] 15625
print(suppressWarnings(eval(bquote(.(5L) ^ .(6L)))))
# CHECK-NEXT: [1] 15625
print(suppressWarnings(sub_fn(x_5 ^ 6L)))
# CHECK-NEXT: [1] "x_5^6L"
print(suppressWarnings(do.call("^", list(5L, 6L))))
# CHECK-NEXT: [1] 15625
print(suppressWarnings(eval(call("+", 5L, 7L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(bquote(.(5L) + .(7L)))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(sub_fn(x_5 + 7L)))
# CHECK-NEXT: [1] "x_5 + 7L"
print(suppressWarnings(do.call("+", list(5L, 7L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(call("-", 5L, 8L))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(eval(bquote(.(5L) - .(8L)))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(sub_fn(x_5 - 8L)))
# CHECK-NEXT: [1] "x_5 - 8L"
print(suppressWarnings(do.call("-", list(5L, 8L))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(eval(call("*", 5L, 9L))))
# CHECK-NEXT: [1] 45
print(suppressWarnings(eval(bquote(.(5L) * .(9L)))))
# CHECK-NEXT: [1] 45
print(suppressWarnings(sub_fn(x_5 * 9L)))
# CHECK-NEXT: [1] "x_5 * 9L"
print(suppressWarnings(do.call("*", list(5L, 9L))))
# CHECK-NEXT: [1] 45
print(suppressWarnings(eval(call("^", 5L, 10L))))
# CHECK-NEXT: [1] 9765625
print(suppressWarnings(eval(bquote(.(5L) ^ .(10L)))))
# CHECK-NEXT: [1] 9765625
print(suppressWarnings(sub_fn(x_5 ^ 10L)))
# CHECK-NEXT: [1] "x_5^10L"
print(suppressWarnings(do.call("^", list(5L, 10L))))
# CHECK-NEXT: [1] 9765625
print(suppressWarnings(eval(call("+", 5L, 11L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(bquote(.(5L) + .(11L)))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(sub_fn(x_5 + 11L)))
# CHECK-NEXT: [1] "x_5 + 11L"
print(suppressWarnings(do.call("+", list(5L, 11L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(call("-", 5L, 12L))))
# CHECK-NEXT: [1] -7
print(suppressWarnings(eval(bquote(.(5L) - .(12L)))))
# CHECK-NEXT: [1] -7
print(suppressWarnings(sub_fn(x_5 - 12L)))
# CHECK-NEXT: [1] "x_5 - 12L"
print(suppressWarnings(do.call("-", list(5L, 12L))))
# CHECK-NEXT: [1] -7
print(suppressWarnings(eval(call("*", 5L, 13L))))
# CHECK-NEXT: [1] 65
print(suppressWarnings(eval(bquote(.(5L) * .(13L)))))
# CHECK-NEXT: [1] 65
print(suppressWarnings(sub_fn(x_5 * 13L)))
# CHECK-NEXT: [1] "x_5 * 13L"
print(suppressWarnings(do.call("*", list(5L, 13L))))
# CHECK-NEXT: [1] 65
print(suppressWarnings(eval(call("^", 5L, 14L))))
# CHECK-NEXT: [1] 6103515625
print(suppressWarnings(eval(bquote(.(5L) ^ .(14L)))))
# CHECK-NEXT: [1] 6103515625
print(suppressWarnings(sub_fn(x_5 ^ 14L)))
# CHECK-NEXT: [1] "x_5^14L"
print(suppressWarnings(do.call("^", list(5L, 14L))))
# CHECK-NEXT: [1] 6103515625
print(suppressWarnings(eval(call("+", 5L, 15L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(bquote(.(5L) + .(15L)))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(sub_fn(x_5 + 15L)))
# CHECK-NEXT: [1] "x_5 + 15L"
print(suppressWarnings(do.call("+", list(5L, 15L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(call("-", 5L, 16L))))
# CHECK-NEXT: [1] -11
print(suppressWarnings(eval(bquote(.(5L) - .(16L)))))
# CHECK-NEXT: [1] -11
print(suppressWarnings(sub_fn(x_5 - 16L)))
# CHECK-NEXT: [1] "x_5 - 16L"
print(suppressWarnings(do.call("-", list(5L, 16L))))
# CHECK-NEXT: [1] -11
print(suppressWarnings(eval(call("*", 5L, 17L))))
# CHECK-NEXT: [1] 85
print(suppressWarnings(eval(bquote(.(5L) * .(17L)))))
# CHECK-NEXT: [1] 85
print(suppressWarnings(sub_fn(x_5 * 17L)))
# CHECK-NEXT: [1] "x_5 * 17L"
print(suppressWarnings(do.call("*", list(5L, 17L))))
# CHECK-NEXT: [1] 85
print(suppressWarnings(eval(call("^", 6L, 1L))))
# CHECK-NEXT: [1] 6
print(suppressWarnings(eval(bquote(.(6L) ^ .(1L)))))
# CHECK-NEXT: [1] 6
print(suppressWarnings(sub_fn(x_6 ^ 1L)))
# CHECK-NEXT: [1] "x_6^1L"
print(suppressWarnings(do.call("^", list(6L, 1L))))
# CHECK-NEXT: [1] 6
print(suppressWarnings(eval(call("+", 6L, 2L))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(eval(bquote(.(6L) + .(2L)))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(sub_fn(x_6 + 2L)))
# CHECK-NEXT: [1] "x_6 + 2L"
print(suppressWarnings(do.call("+", list(6L, 2L))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(eval(call("-", 6L, 3L))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(eval(bquote(.(6L) - .(3L)))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(sub_fn(x_6 - 3L)))
# CHECK-NEXT: [1] "x_6 - 3L"
print(suppressWarnings(do.call("-", list(6L, 3L))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(eval(call("*", 6L, 4L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(bquote(.(6L) * .(4L)))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(sub_fn(x_6 * 4L)))
# CHECK-NEXT: [1] "x_6 * 4L"
print(suppressWarnings(do.call("*", list(6L, 4L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(call("^", 6L, 5L))))
# CHECK-NEXT: [1] 7776
print(suppressWarnings(eval(bquote(.(6L) ^ .(5L)))))
# CHECK-NEXT: [1] 7776
print(suppressWarnings(sub_fn(x_6 ^ 5L)))
# CHECK-NEXT: [1] "x_6^5L"
print(suppressWarnings(do.call("^", list(6L, 5L))))
# CHECK-NEXT: [1] 7776
print(suppressWarnings(eval(call("+", 6L, 6L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(bquote(.(6L) + .(6L)))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(sub_fn(x_6 + 6L)))
# CHECK-NEXT: [1] "x_6 + 6L"
print(suppressWarnings(do.call("+", list(6L, 6L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(call("-", 6L, 7L))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(eval(bquote(.(6L) - .(7L)))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(sub_fn(x_6 - 7L)))
# CHECK-NEXT: [1] "x_6 - 7L"
print(suppressWarnings(do.call("-", list(6L, 7L))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(eval(call("*", 6L, 8L))))
# CHECK-NEXT: [1] 48
print(suppressWarnings(eval(bquote(.(6L) * .(8L)))))
# CHECK-NEXT: [1] 48
print(suppressWarnings(sub_fn(x_6 * 8L)))
# CHECK-NEXT: [1] "x_6 * 8L"
print(suppressWarnings(do.call("*", list(6L, 8L))))
# CHECK-NEXT: [1] 48
print(suppressWarnings(eval(call("^", 6L, 9L))))
# CHECK-NEXT: [1] 10077696
print(suppressWarnings(eval(bquote(.(6L) ^ .(9L)))))
# CHECK-NEXT: [1] 10077696
print(suppressWarnings(sub_fn(x_6 ^ 9L)))
# CHECK-NEXT: [1] "x_6^9L"
print(suppressWarnings(do.call("^", list(6L, 9L))))
# CHECK-NEXT: [1] 10077696
print(suppressWarnings(eval(call("+", 6L, 10L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(bquote(.(6L) + .(10L)))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(sub_fn(x_6 + 10L)))
# CHECK-NEXT: [1] "x_6 + 10L"
print(suppressWarnings(do.call("+", list(6L, 10L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(call("-", 6L, 11L))))
# CHECK-NEXT: [1] -5
print(suppressWarnings(eval(bquote(.(6L) - .(11L)))))
# CHECK-NEXT: [1] -5
print(suppressWarnings(sub_fn(x_6 - 11L)))
# CHECK-NEXT: [1] "x_6 - 11L"
print(suppressWarnings(do.call("-", list(6L, 11L))))
# CHECK-NEXT: [1] -5
print(suppressWarnings(eval(call("*", 6L, 12L))))
# CHECK-NEXT: [1] 72
print(suppressWarnings(eval(bquote(.(6L) * .(12L)))))
# CHECK-NEXT: [1] 72
print(suppressWarnings(sub_fn(x_6 * 12L)))
# CHECK-NEXT: [1] "x_6 * 12L"
print(suppressWarnings(do.call("*", list(6L, 12L))))
# CHECK-NEXT: [1] 72
print(suppressWarnings(eval(call("^", 6L, 13L))))
# CHECK-NEXT: [1] 13060694016
print(suppressWarnings(eval(bquote(.(6L) ^ .(13L)))))
# CHECK-NEXT: [1] 13060694016
print(suppressWarnings(sub_fn(x_6 ^ 13L)))
# CHECK-NEXT: [1] "x_6^13L"
print(suppressWarnings(do.call("^", list(6L, 13L))))
# CHECK-NEXT: [1] 13060694016
print(suppressWarnings(eval(call("+", 6L, 14L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(bquote(.(6L) + .(14L)))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(sub_fn(x_6 + 14L)))
# CHECK-NEXT: [1] "x_6 + 14L"
print(suppressWarnings(do.call("+", list(6L, 14L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(call("-", 6L, 15L))))
# CHECK-NEXT: [1] -9
print(suppressWarnings(eval(bquote(.(6L) - .(15L)))))
# CHECK-NEXT: [1] -9
print(suppressWarnings(sub_fn(x_6 - 15L)))
# CHECK-NEXT: [1] "x_6 - 15L"
print(suppressWarnings(do.call("-", list(6L, 15L))))
# CHECK-NEXT: [1] -9
print(suppressWarnings(eval(call("*", 6L, 16L))))
# CHECK-NEXT: [1] 96
print(suppressWarnings(eval(bquote(.(6L) * .(16L)))))
# CHECK-NEXT: [1] 96
print(suppressWarnings(sub_fn(x_6 * 16L)))
# CHECK-NEXT: [1] "x_6 * 16L"
print(suppressWarnings(do.call("*", list(6L, 16L))))
# CHECK-NEXT: [1] 96
print(suppressWarnings(eval(call("^", 6L, 17L))))
# CHECK-NEXT: [1] 1.692666e+13
print(suppressWarnings(eval(bquote(.(6L) ^ .(17L)))))
# CHECK-NEXT: [1] 1.692666e+13
print(suppressWarnings(sub_fn(x_6 ^ 17L)))
# CHECK-NEXT: [1] "x_6^17L"
print(suppressWarnings(do.call("^", list(6L, 17L))))
# CHECK-NEXT: [1] 1.692666e+13
print(suppressWarnings(eval(call("+", 7L, 1L))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(eval(bquote(.(7L) + .(1L)))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(sub_fn(x_7 + 1L)))
# CHECK-NEXT: [1] "x_7 + 1L"
print(suppressWarnings(do.call("+", list(7L, 1L))))
# CHECK-NEXT: [1] 8
print(suppressWarnings(eval(call("-", 7L, 2L))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(eval(bquote(.(7L) - .(2L)))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(sub_fn(x_7 - 2L)))
# CHECK-NEXT: [1] "x_7 - 2L"
print(suppressWarnings(do.call("-", list(7L, 2L))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(eval(call("*", 7L, 3L))))
# CHECK-NEXT: [1] 21
print(suppressWarnings(eval(bquote(.(7L) * .(3L)))))
# CHECK-NEXT: [1] 21
print(suppressWarnings(sub_fn(x_7 * 3L)))
# CHECK-NEXT: [1] "x_7 * 3L"
print(suppressWarnings(do.call("*", list(7L, 3L))))
# CHECK-NEXT: [1] 21
print(suppressWarnings(eval(call("^", 7L, 4L))))
# CHECK-NEXT: [1] 2401
print(suppressWarnings(eval(bquote(.(7L) ^ .(4L)))))
# CHECK-NEXT: [1] 2401
print(suppressWarnings(sub_fn(x_7 ^ 4L)))
# CHECK-NEXT: [1] "x_7^4L"
print(suppressWarnings(do.call("^", list(7L, 4L))))
# CHECK-NEXT: [1] 2401
print(suppressWarnings(eval(call("+", 7L, 5L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(bquote(.(7L) + .(5L)))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(sub_fn(x_7 + 5L)))
# CHECK-NEXT: [1] "x_7 + 5L"
print(suppressWarnings(do.call("+", list(7L, 5L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(call("-", 7L, 6L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(bquote(.(7L) - .(6L)))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(sub_fn(x_7 - 6L)))
# CHECK-NEXT: [1] "x_7 - 6L"
print(suppressWarnings(do.call("-", list(7L, 6L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(call("*", 7L, 7L))))
# CHECK-NEXT: [1] 49
print(suppressWarnings(eval(bquote(.(7L) * .(7L)))))
# CHECK-NEXT: [1] 49
print(suppressWarnings(sub_fn(x_7 * 7L)))
# CHECK-NEXT: [1] "x_7 * 7L"
print(suppressWarnings(do.call("*", list(7L, 7L))))
# CHECK-NEXT: [1] 49
print(suppressWarnings(eval(call("^", 7L, 8L))))
# CHECK-NEXT: [1] 5764801
print(suppressWarnings(eval(bquote(.(7L) ^ .(8L)))))
# CHECK-NEXT: [1] 5764801
print(suppressWarnings(sub_fn(x_7 ^ 8L)))
# CHECK-NEXT: [1] "x_7^8L"
print(suppressWarnings(do.call("^", list(7L, 8L))))
# CHECK-NEXT: [1] 5764801
print(suppressWarnings(eval(call("+", 7L, 9L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(bquote(.(7L) + .(9L)))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(sub_fn(x_7 + 9L)))
# CHECK-NEXT: [1] "x_7 + 9L"
print(suppressWarnings(do.call("+", list(7L, 9L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(call("-", 7L, 10L))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(eval(bquote(.(7L) - .(10L)))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(sub_fn(x_7 - 10L)))
# CHECK-NEXT: [1] "x_7 - 10L"
print(suppressWarnings(do.call("-", list(7L, 10L))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(eval(call("*", 7L, 11L))))
# CHECK-NEXT: [1] 77
print(suppressWarnings(eval(bquote(.(7L) * .(11L)))))
# CHECK-NEXT: [1] 77
print(suppressWarnings(sub_fn(x_7 * 11L)))
# CHECK-NEXT: [1] "x_7 * 11L"
print(suppressWarnings(do.call("*", list(7L, 11L))))
# CHECK-NEXT: [1] 77
print(suppressWarnings(eval(call("^", 7L, 12L))))
# CHECK-NEXT: [1] 13841287201
print(suppressWarnings(eval(bquote(.(7L) ^ .(12L)))))
# CHECK-NEXT: [1] 13841287201
print(suppressWarnings(sub_fn(x_7 ^ 12L)))
# CHECK-NEXT: [1] "x_7^12L"
print(suppressWarnings(do.call("^", list(7L, 12L))))
# CHECK-NEXT: [1] 13841287201
print(suppressWarnings(eval(call("+", 7L, 13L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(bquote(.(7L) + .(13L)))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(sub_fn(x_7 + 13L)))
# CHECK-NEXT: [1] "x_7 + 13L"
print(suppressWarnings(do.call("+", list(7L, 13L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(call("-", 7L, 14L))))
# CHECK-NEXT: [1] -7
print(suppressWarnings(eval(bquote(.(7L) - .(14L)))))
# CHECK-NEXT: [1] -7
print(suppressWarnings(sub_fn(x_7 - 14L)))
# CHECK-NEXT: [1] "x_7 - 14L"
print(suppressWarnings(do.call("-", list(7L, 14L))))
# CHECK-NEXT: [1] -7
print(suppressWarnings(eval(call("*", 7L, 15L))))
# CHECK-NEXT: [1] 105
print(suppressWarnings(eval(bquote(.(7L) * .(15L)))))
# CHECK-NEXT: [1] 105
print(suppressWarnings(sub_fn(x_7 * 15L)))
# CHECK-NEXT: [1] "x_7 * 15L"
print(suppressWarnings(do.call("*", list(7L, 15L))))
# CHECK-NEXT: [1] 105
print(suppressWarnings(eval(call("^", 7L, 16L))))
# CHECK-NEXT: [1] 3.323293e+13
print(suppressWarnings(eval(bquote(.(7L) ^ .(16L)))))
# CHECK-NEXT: [1] 3.323293e+13
print(suppressWarnings(sub_fn(x_7 ^ 16L)))
# CHECK-NEXT: [1] "x_7^16L"
print(suppressWarnings(do.call("^", list(7L, 16L))))
# CHECK-NEXT: [1] 3.323293e+13
print(suppressWarnings(eval(call("+", 7L, 17L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(bquote(.(7L) + .(17L)))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(sub_fn(x_7 + 17L)))
# CHECK-NEXT: [1] "x_7 + 17L"
print(suppressWarnings(do.call("+", list(7L, 17L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(call("-", 8L, 1L))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(eval(bquote(.(8L) - .(1L)))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(sub_fn(x_8 - 1L)))
# CHECK-NEXT: [1] "x_8 - 1L"
print(suppressWarnings(do.call("-", list(8L, 1L))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(eval(call("*", 8L, 2L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(bquote(.(8L) * .(2L)))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(sub_fn(x_8 * 2L)))
# CHECK-NEXT: [1] "x_8 * 2L"
print(suppressWarnings(do.call("*", list(8L, 2L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(call("^", 8L, 3L))))
# CHECK-NEXT: [1] 512
print(suppressWarnings(eval(bquote(.(8L) ^ .(3L)))))
# CHECK-NEXT: [1] 512
print(suppressWarnings(sub_fn(x_8 ^ 3L)))
# CHECK-NEXT: [1] "x_8^3L"
print(suppressWarnings(do.call("^", list(8L, 3L))))
# CHECK-NEXT: [1] 512
print(suppressWarnings(eval(call("+", 8L, 4L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(bquote(.(8L) + .(4L)))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(sub_fn(x_8 + 4L)))
# CHECK-NEXT: [1] "x_8 + 4L"
print(suppressWarnings(do.call("+", list(8L, 4L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(call("-", 8L, 5L))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(eval(bquote(.(8L) - .(5L)))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(sub_fn(x_8 - 5L)))
# CHECK-NEXT: [1] "x_8 - 5L"
print(suppressWarnings(do.call("-", list(8L, 5L))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(eval(call("*", 8L, 6L))))
# CHECK-NEXT: [1] 48
print(suppressWarnings(eval(bquote(.(8L) * .(6L)))))
# CHECK-NEXT: [1] 48
print(suppressWarnings(sub_fn(x_8 * 6L)))
# CHECK-NEXT: [1] "x_8 * 6L"
print(suppressWarnings(do.call("*", list(8L, 6L))))
# CHECK-NEXT: [1] 48
print(suppressWarnings(eval(call("^", 8L, 7L))))
# CHECK-NEXT: [1] 2097152
print(suppressWarnings(eval(bquote(.(8L) ^ .(7L)))))
# CHECK-NEXT: [1] 2097152
print(suppressWarnings(sub_fn(x_8 ^ 7L)))
# CHECK-NEXT: [1] "x_8^7L"
print(suppressWarnings(do.call("^", list(8L, 7L))))
# CHECK-NEXT: [1] 2097152
print(suppressWarnings(eval(call("+", 8L, 8L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(bquote(.(8L) + .(8L)))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(sub_fn(x_8 + 8L)))
# CHECK-NEXT: [1] "x_8 + 8L"
print(suppressWarnings(do.call("+", list(8L, 8L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(call("-", 8L, 9L))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(eval(bquote(.(8L) - .(9L)))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(sub_fn(x_8 - 9L)))
# CHECK-NEXT: [1] "x_8 - 9L"
print(suppressWarnings(do.call("-", list(8L, 9L))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(eval(call("*", 8L, 10L))))
# CHECK-NEXT: [1] 80
print(suppressWarnings(eval(bquote(.(8L) * .(10L)))))
# CHECK-NEXT: [1] 80
print(suppressWarnings(sub_fn(x_8 * 10L)))
# CHECK-NEXT: [1] "x_8 * 10L"
print(suppressWarnings(do.call("*", list(8L, 10L))))
# CHECK-NEXT: [1] 80
print(suppressWarnings(eval(call("^", 8L, 11L))))
# CHECK-NEXT: [1] 8589934592
print(suppressWarnings(eval(bquote(.(8L) ^ .(11L)))))
# CHECK-NEXT: [1] 8589934592
print(suppressWarnings(sub_fn(x_8 ^ 11L)))
# CHECK-NEXT: [1] "x_8^11L"
print(suppressWarnings(do.call("^", list(8L, 11L))))
# CHECK-NEXT: [1] 8589934592
print(suppressWarnings(eval(call("+", 8L, 12L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(bquote(.(8L) + .(12L)))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(sub_fn(x_8 + 12L)))
# CHECK-NEXT: [1] "x_8 + 12L"
print(suppressWarnings(do.call("+", list(8L, 12L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(call("-", 8L, 13L))))
# CHECK-NEXT: [1] -5
print(suppressWarnings(eval(bquote(.(8L) - .(13L)))))
# CHECK-NEXT: [1] -5
print(suppressWarnings(sub_fn(x_8 - 13L)))
# CHECK-NEXT: [1] "x_8 - 13L"
print(suppressWarnings(do.call("-", list(8L, 13L))))
# CHECK-NEXT: [1] -5
print(suppressWarnings(eval(call("*", 8L, 14L))))
# CHECK-NEXT: [1] 112
print(suppressWarnings(eval(bquote(.(8L) * .(14L)))))
# CHECK-NEXT: [1] 112
print(suppressWarnings(sub_fn(x_8 * 14L)))
# CHECK-NEXT: [1] "x_8 * 14L"
print(suppressWarnings(do.call("*", list(8L, 14L))))
# CHECK-NEXT: [1] 112
print(suppressWarnings(eval(call("^", 8L, 15L))))
# CHECK-NEXT: [1] 3.518437e+13
print(suppressWarnings(eval(bquote(.(8L) ^ .(15L)))))
# CHECK-NEXT: [1] 3.518437e+13
print(suppressWarnings(sub_fn(x_8 ^ 15L)))
# CHECK-NEXT: [1] "x_8^15L"
print(suppressWarnings(do.call("^", list(8L, 15L))))
# CHECK-NEXT: [1] 3.518437e+13
print(suppressWarnings(eval(call("+", 8L, 16L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(bquote(.(8L) + .(16L)))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(sub_fn(x_8 + 16L)))
# CHECK-NEXT: [1] "x_8 + 16L"
print(suppressWarnings(do.call("+", list(8L, 16L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(call("-", 8L, 17L))))
# CHECK-NEXT: [1] -9
print(suppressWarnings(eval(bquote(.(8L) - .(17L)))))
# CHECK-NEXT: [1] -9
print(suppressWarnings(sub_fn(x_8 - 17L)))
# CHECK-NEXT: [1] "x_8 - 17L"
print(suppressWarnings(do.call("-", list(8L, 17L))))
# CHECK-NEXT: [1] -9
print(suppressWarnings(eval(call("*", 9L, 1L))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(eval(bquote(.(9L) * .(1L)))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(sub_fn(x_9 * 1L)))
# CHECK-NEXT: [1] "x_9 * 1L"
print(suppressWarnings(do.call("*", list(9L, 1L))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(eval(call("^", 9L, 2L))))
# CHECK-NEXT: [1] 81
print(suppressWarnings(eval(bquote(.(9L) ^ .(2L)))))
# CHECK-NEXT: [1] 81
print(suppressWarnings(sub_fn(x_9 ^ 2L)))
# CHECK-NEXT: [1] "x_9^2L"
print(suppressWarnings(do.call("^", list(9L, 2L))))
# CHECK-NEXT: [1] 81
print(suppressWarnings(eval(call("+", 9L, 3L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(bquote(.(9L) + .(3L)))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(sub_fn(x_9 + 3L)))
# CHECK-NEXT: [1] "x_9 + 3L"
print(suppressWarnings(do.call("+", list(9L, 3L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(call("-", 9L, 4L))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(eval(bquote(.(9L) - .(4L)))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(sub_fn(x_9 - 4L)))
# CHECK-NEXT: [1] "x_9 - 4L"
print(suppressWarnings(do.call("-", list(9L, 4L))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(eval(call("*", 9L, 5L))))
# CHECK-NEXT: [1] 45
print(suppressWarnings(eval(bquote(.(9L) * .(5L)))))
# CHECK-NEXT: [1] 45
print(suppressWarnings(sub_fn(x_9 * 5L)))
# CHECK-NEXT: [1] "x_9 * 5L"
print(suppressWarnings(do.call("*", list(9L, 5L))))
# CHECK-NEXT: [1] 45
print(suppressWarnings(eval(call("^", 9L, 6L))))
# CHECK-NEXT: [1] 531441
print(suppressWarnings(eval(bquote(.(9L) ^ .(6L)))))
# CHECK-NEXT: [1] 531441
print(suppressWarnings(sub_fn(x_9 ^ 6L)))
# CHECK-NEXT: [1] "x_9^6L"
print(suppressWarnings(do.call("^", list(9L, 6L))))
# CHECK-NEXT: [1] 531441
print(suppressWarnings(eval(call("+", 9L, 7L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(bquote(.(9L) + .(7L)))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(sub_fn(x_9 + 7L)))
# CHECK-NEXT: [1] "x_9 + 7L"
print(suppressWarnings(do.call("+", list(9L, 7L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(call("-", 9L, 8L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(bquote(.(9L) - .(8L)))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(sub_fn(x_9 - 8L)))
# CHECK-NEXT: [1] "x_9 - 8L"
print(suppressWarnings(do.call("-", list(9L, 8L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(call("*", 9L, 9L))))
# CHECK-NEXT: [1] 81
print(suppressWarnings(eval(bquote(.(9L) * .(9L)))))
# CHECK-NEXT: [1] 81
print(suppressWarnings(sub_fn(x_9 * 9L)))
# CHECK-NEXT: [1] "x_9 * 9L"
print(suppressWarnings(do.call("*", list(9L, 9L))))
# CHECK-NEXT: [1] 81
print(suppressWarnings(eval(call("^", 9L, 10L))))
# CHECK-NEXT: [1] 3486784401
print(suppressWarnings(eval(bquote(.(9L) ^ .(10L)))))
# CHECK-NEXT: [1] 3486784401
print(suppressWarnings(sub_fn(x_9 ^ 10L)))
# CHECK-NEXT: [1] "x_9^10L"
print(suppressWarnings(do.call("^", list(9L, 10L))))
# CHECK-NEXT: [1] 3486784401
print(suppressWarnings(eval(call("+", 9L, 11L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(bquote(.(9L) + .(11L)))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(sub_fn(x_9 + 11L)))
# CHECK-NEXT: [1] "x_9 + 11L"
print(suppressWarnings(do.call("+", list(9L, 11L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(call("-", 9L, 12L))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(eval(bquote(.(9L) - .(12L)))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(sub_fn(x_9 - 12L)))
# CHECK-NEXT: [1] "x_9 - 12L"
print(suppressWarnings(do.call("-", list(9L, 12L))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(eval(call("*", 9L, 13L))))
# CHECK-NEXT: [1] 117
print(suppressWarnings(eval(bquote(.(9L) * .(13L)))))
# CHECK-NEXT: [1] 117
print(suppressWarnings(sub_fn(x_9 * 13L)))
# CHECK-NEXT: [1] "x_9 * 13L"
print(suppressWarnings(do.call("*", list(9L, 13L))))
# CHECK-NEXT: [1] 117
print(suppressWarnings(eval(call("^", 9L, 14L))))
# CHECK-NEXT: [1] 2.287679e+13
print(suppressWarnings(eval(bquote(.(9L) ^ .(14L)))))
# CHECK-NEXT: [1] 2.287679e+13
print(suppressWarnings(sub_fn(x_9 ^ 14L)))
# CHECK-NEXT: [1] "x_9^14L"
print(suppressWarnings(do.call("^", list(9L, 14L))))
# CHECK-NEXT: [1] 2.287679e+13
print(suppressWarnings(eval(call("+", 9L, 15L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(bquote(.(9L) + .(15L)))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(sub_fn(x_9 + 15L)))
# CHECK-NEXT: [1] "x_9 + 15L"
print(suppressWarnings(do.call("+", list(9L, 15L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(call("-", 9L, 16L))))
# CHECK-NEXT: [1] -7
print(suppressWarnings(eval(bquote(.(9L) - .(16L)))))
# CHECK-NEXT: [1] -7
print(suppressWarnings(sub_fn(x_9 - 16L)))
# CHECK-NEXT: [1] "x_9 - 16L"
print(suppressWarnings(do.call("-", list(9L, 16L))))
# CHECK-NEXT: [1] -7
print(suppressWarnings(eval(call("*", 9L, 17L))))
# CHECK-NEXT: [1] 153
print(suppressWarnings(eval(bquote(.(9L) * .(17L)))))
# CHECK-NEXT: [1] 153
print(suppressWarnings(sub_fn(x_9 * 17L)))
# CHECK-NEXT: [1] "x_9 * 17L"
print(suppressWarnings(do.call("*", list(9L, 17L))))
# CHECK-NEXT: [1] 153
print(suppressWarnings(eval(call("^", 10L, 1L))))
# CHECK-NEXT: [1] 10
print(suppressWarnings(eval(bquote(.(10L) ^ .(1L)))))
# CHECK-NEXT: [1] 10
print(suppressWarnings(sub_fn(x_10 ^ 1L)))
# CHECK-NEXT: [1] "x_10^1L"
print(suppressWarnings(do.call("^", list(10L, 1L))))
# CHECK-NEXT: [1] 10
print(suppressWarnings(eval(call("+", 10L, 2L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(bquote(.(10L) + .(2L)))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(sub_fn(x_10 + 2L)))
# CHECK-NEXT: [1] "x_10 + 2L"
print(suppressWarnings(do.call("+", list(10L, 2L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(call("-", 10L, 3L))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(eval(bquote(.(10L) - .(3L)))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(sub_fn(x_10 - 3L)))
# CHECK-NEXT: [1] "x_10 - 3L"
print(suppressWarnings(do.call("-", list(10L, 3L))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(eval(call("*", 10L, 4L))))
# CHECK-NEXT: [1] 40
print(suppressWarnings(eval(bquote(.(10L) * .(4L)))))
# CHECK-NEXT: [1] 40
print(suppressWarnings(sub_fn(x_10 * 4L)))
# CHECK-NEXT: [1] "x_10 * 4L"
print(suppressWarnings(do.call("*", list(10L, 4L))))
# CHECK-NEXT: [1] 40
print(suppressWarnings(eval(call("^", 10L, 5L))))
# CHECK-NEXT: [1] 1e+05
print(suppressWarnings(eval(bquote(.(10L) ^ .(5L)))))
# CHECK-NEXT: [1] 1e+05
print(suppressWarnings(sub_fn(x_10 ^ 5L)))
# CHECK-NEXT: [1] "x_10^5L"
print(suppressWarnings(do.call("^", list(10L, 5L))))
# CHECK-NEXT: [1] 1e+05
print(suppressWarnings(eval(call("+", 10L, 6L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(bquote(.(10L) + .(6L)))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(sub_fn(x_10 + 6L)))
# CHECK-NEXT: [1] "x_10 + 6L"
print(suppressWarnings(do.call("+", list(10L, 6L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(call("-", 10L, 7L))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(eval(bquote(.(10L) - .(7L)))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(sub_fn(x_10 - 7L)))
# CHECK-NEXT: [1] "x_10 - 7L"
print(suppressWarnings(do.call("-", list(10L, 7L))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(eval(call("*", 10L, 8L))))
# CHECK-NEXT: [1] 80
print(suppressWarnings(eval(bquote(.(10L) * .(8L)))))
# CHECK-NEXT: [1] 80
print(suppressWarnings(sub_fn(x_10 * 8L)))
# CHECK-NEXT: [1] "x_10 * 8L"
print(suppressWarnings(do.call("*", list(10L, 8L))))
# CHECK-NEXT: [1] 80
print(suppressWarnings(eval(call("^", 10L, 9L))))
# CHECK-NEXT: [1] 1e+09
print(suppressWarnings(eval(bquote(.(10L) ^ .(9L)))))
# CHECK-NEXT: [1] 1e+09
print(suppressWarnings(sub_fn(x_10 ^ 9L)))
# CHECK-NEXT: [1] "x_10^9L"
print(suppressWarnings(do.call("^", list(10L, 9L))))
# CHECK-NEXT: [1] 1e+09
print(suppressWarnings(eval(call("+", 10L, 10L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(bquote(.(10L) + .(10L)))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(sub_fn(x_10 + 10L)))
# CHECK-NEXT: [1] "x_10 + 10L"
print(suppressWarnings(do.call("+", list(10L, 10L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(call("-", 10L, 11L))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(eval(bquote(.(10L) - .(11L)))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(sub_fn(x_10 - 11L)))
# CHECK-NEXT: [1] "x_10 - 11L"
print(suppressWarnings(do.call("-", list(10L, 11L))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(eval(call("*", 10L, 12L))))
# CHECK-NEXT: [1] 120
print(suppressWarnings(eval(bquote(.(10L) * .(12L)))))
# CHECK-NEXT: [1] 120
print(suppressWarnings(sub_fn(x_10 * 12L)))
# CHECK-NEXT: [1] "x_10 * 12L"
print(suppressWarnings(do.call("*", list(10L, 12L))))
# CHECK-NEXT: [1] 120
print(suppressWarnings(eval(call("^", 10L, 13L))))
# CHECK-NEXT: [1] 1e+13
print(suppressWarnings(eval(bquote(.(10L) ^ .(13L)))))
# CHECK-NEXT: [1] 1e+13
print(suppressWarnings(sub_fn(x_10 ^ 13L)))
# CHECK-NEXT: [1] "x_10^13L"
print(suppressWarnings(do.call("^", list(10L, 13L))))
# CHECK-NEXT: [1] 1e+13
print(suppressWarnings(eval(call("+", 10L, 14L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(bquote(.(10L) + .(14L)))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(sub_fn(x_10 + 14L)))
# CHECK-NEXT: [1] "x_10 + 14L"
print(suppressWarnings(do.call("+", list(10L, 14L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(call("-", 10L, 15L))))
# CHECK-NEXT: [1] -5
print(suppressWarnings(eval(bquote(.(10L) - .(15L)))))
# CHECK-NEXT: [1] -5
print(suppressWarnings(sub_fn(x_10 - 15L)))
# CHECK-NEXT: [1] "x_10 - 15L"
print(suppressWarnings(do.call("-", list(10L, 15L))))
# CHECK-NEXT: [1] -5
print(suppressWarnings(eval(call("*", 10L, 16L))))
# CHECK-NEXT: [1] 160
print(suppressWarnings(eval(bquote(.(10L) * .(16L)))))
# CHECK-NEXT: [1] 160
print(suppressWarnings(sub_fn(x_10 * 16L)))
# CHECK-NEXT: [1] "x_10 * 16L"
print(suppressWarnings(do.call("*", list(10L, 16L))))
# CHECK-NEXT: [1] 160
print(suppressWarnings(eval(call("^", 10L, 17L))))
# CHECK-NEXT: [1] 1e+17
print(suppressWarnings(eval(bquote(.(10L) ^ .(17L)))))
# CHECK-NEXT: [1] 1e+17
print(suppressWarnings(sub_fn(x_10 ^ 17L)))
# CHECK-NEXT: [1] "x_10^17L"
print(suppressWarnings(do.call("^", list(10L, 17L))))
# CHECK-NEXT: [1] 1e+17
print(suppressWarnings(eval(call("+", 11L, 1L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(bquote(.(11L) + .(1L)))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(sub_fn(x_11 + 1L)))
# CHECK-NEXT: [1] "x_11 + 1L"
print(suppressWarnings(do.call("+", list(11L, 1L))))
# CHECK-NEXT: [1] 12
print(suppressWarnings(eval(call("-", 11L, 2L))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(eval(bquote(.(11L) - .(2L)))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(sub_fn(x_11 - 2L)))
# CHECK-NEXT: [1] "x_11 - 2L"
print(suppressWarnings(do.call("-", list(11L, 2L))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(eval(call("*", 11L, 3L))))
# CHECK-NEXT: [1] 33
print(suppressWarnings(eval(bquote(.(11L) * .(3L)))))
# CHECK-NEXT: [1] 33
print(suppressWarnings(sub_fn(x_11 * 3L)))
# CHECK-NEXT: [1] "x_11 * 3L"
print(suppressWarnings(do.call("*", list(11L, 3L))))
# CHECK-NEXT: [1] 33
print(suppressWarnings(eval(call("^", 11L, 4L))))
# CHECK-NEXT: [1] 14641
print(suppressWarnings(eval(bquote(.(11L) ^ .(4L)))))
# CHECK-NEXT: [1] 14641
print(suppressWarnings(sub_fn(x_11 ^ 4L)))
# CHECK-NEXT: [1] "x_11^4L"
print(suppressWarnings(do.call("^", list(11L, 4L))))
# CHECK-NEXT: [1] 14641
print(suppressWarnings(eval(call("+", 11L, 5L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(bquote(.(11L) + .(5L)))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(sub_fn(x_11 + 5L)))
# CHECK-NEXT: [1] "x_11 + 5L"
print(suppressWarnings(do.call("+", list(11L, 5L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(call("-", 11L, 6L))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(eval(bquote(.(11L) - .(6L)))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(sub_fn(x_11 - 6L)))
# CHECK-NEXT: [1] "x_11 - 6L"
print(suppressWarnings(do.call("-", list(11L, 6L))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(eval(call("*", 11L, 7L))))
# CHECK-NEXT: [1] 77
print(suppressWarnings(eval(bquote(.(11L) * .(7L)))))
# CHECK-NEXT: [1] 77
print(suppressWarnings(sub_fn(x_11 * 7L)))
# CHECK-NEXT: [1] "x_11 * 7L"
print(suppressWarnings(do.call("*", list(11L, 7L))))
# CHECK-NEXT: [1] 77
print(suppressWarnings(eval(call("^", 11L, 8L))))
# CHECK-NEXT: [1] 214358881
print(suppressWarnings(eval(bquote(.(11L) ^ .(8L)))))
# CHECK-NEXT: [1] 214358881
print(suppressWarnings(sub_fn(x_11 ^ 8L)))
# CHECK-NEXT: [1] "x_11^8L"
print(suppressWarnings(do.call("^", list(11L, 8L))))
# CHECK-NEXT: [1] 214358881
print(suppressWarnings(eval(call("+", 11L, 9L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(bquote(.(11L) + .(9L)))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(sub_fn(x_11 + 9L)))
# CHECK-NEXT: [1] "x_11 + 9L"
print(suppressWarnings(do.call("+", list(11L, 9L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(call("-", 11L, 10L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(bquote(.(11L) - .(10L)))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(sub_fn(x_11 - 10L)))
# CHECK-NEXT: [1] "x_11 - 10L"
print(suppressWarnings(do.call("-", list(11L, 10L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(call("*", 11L, 11L))))
# CHECK-NEXT: [1] 121
print(suppressWarnings(eval(bquote(.(11L) * .(11L)))))
# CHECK-NEXT: [1] 121
print(suppressWarnings(sub_fn(x_11 * 11L)))
# CHECK-NEXT: [1] "x_11 * 11L"
print(suppressWarnings(do.call("*", list(11L, 11L))))
# CHECK-NEXT: [1] 121
print(suppressWarnings(eval(call("^", 11L, 12L))))
# CHECK-NEXT: [1] 3.138428e+12
print(suppressWarnings(eval(bquote(.(11L) ^ .(12L)))))
# CHECK-NEXT: [1] 3.138428e+12
print(suppressWarnings(sub_fn(x_11 ^ 12L)))
# CHECK-NEXT: [1] "x_11^12L"
print(suppressWarnings(do.call("^", list(11L, 12L))))
# CHECK-NEXT: [1] 3.138428e+12
print(suppressWarnings(eval(call("+", 11L, 13L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(bquote(.(11L) + .(13L)))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(sub_fn(x_11 + 13L)))
# CHECK-NEXT: [1] "x_11 + 13L"
print(suppressWarnings(do.call("+", list(11L, 13L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(call("-", 11L, 14L))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(eval(bquote(.(11L) - .(14L)))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(sub_fn(x_11 - 14L)))
# CHECK-NEXT: [1] "x_11 - 14L"
print(suppressWarnings(do.call("-", list(11L, 14L))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(eval(call("*", 11L, 15L))))
# CHECK-NEXT: [1] 165
print(suppressWarnings(eval(bquote(.(11L) * .(15L)))))
# CHECK-NEXT: [1] 165
print(suppressWarnings(sub_fn(x_11 * 15L)))
# CHECK-NEXT: [1] "x_11 * 15L"
print(suppressWarnings(do.call("*", list(11L, 15L))))
# CHECK-NEXT: [1] 165
print(suppressWarnings(eval(call("^", 11L, 16L))))
# CHECK-NEXT: [1] 4.594973e+16
print(suppressWarnings(eval(bquote(.(11L) ^ .(16L)))))
# CHECK-NEXT: [1] 4.594973e+16
print(suppressWarnings(sub_fn(x_11 ^ 16L)))
# CHECK-NEXT: [1] "x_11^16L"
print(suppressWarnings(do.call("^", list(11L, 16L))))
# CHECK-NEXT: [1] 4.594973e+16
print(suppressWarnings(eval(call("+", 11L, 17L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(bquote(.(11L) + .(17L)))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(sub_fn(x_11 + 17L)))
# CHECK-NEXT: [1] "x_11 + 17L"
print(suppressWarnings(do.call("+", list(11L, 17L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(call("-", 12L, 1L))))
# CHECK-NEXT: [1] 11
print(suppressWarnings(eval(bquote(.(12L) - .(1L)))))
# CHECK-NEXT: [1] 11
print(suppressWarnings(sub_fn(x_12 - 1L)))
# CHECK-NEXT: [1] "x_12 - 1L"
print(suppressWarnings(do.call("-", list(12L, 1L))))
# CHECK-NEXT: [1] 11
print(suppressWarnings(eval(call("*", 12L, 2L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(bquote(.(12L) * .(2L)))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(sub_fn(x_12 * 2L)))
# CHECK-NEXT: [1] "x_12 * 2L"
print(suppressWarnings(do.call("*", list(12L, 2L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(call("^", 12L, 3L))))
# CHECK-NEXT: [1] 1728
print(suppressWarnings(eval(bquote(.(12L) ^ .(3L)))))
# CHECK-NEXT: [1] 1728
print(suppressWarnings(sub_fn(x_12 ^ 3L)))
# CHECK-NEXT: [1] "x_12^3L"
print(suppressWarnings(do.call("^", list(12L, 3L))))
# CHECK-NEXT: [1] 1728
print(suppressWarnings(eval(call("+", 12L, 4L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(bquote(.(12L) + .(4L)))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(sub_fn(x_12 + 4L)))
# CHECK-NEXT: [1] "x_12 + 4L"
print(suppressWarnings(do.call("+", list(12L, 4L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(call("-", 12L, 5L))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(eval(bquote(.(12L) - .(5L)))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(sub_fn(x_12 - 5L)))
# CHECK-NEXT: [1] "x_12 - 5L"
print(suppressWarnings(do.call("-", list(12L, 5L))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(eval(call("*", 12L, 6L))))
# CHECK-NEXT: [1] 72
print(suppressWarnings(eval(bquote(.(12L) * .(6L)))))
# CHECK-NEXT: [1] 72
print(suppressWarnings(sub_fn(x_12 * 6L)))
# CHECK-NEXT: [1] "x_12 * 6L"
print(suppressWarnings(do.call("*", list(12L, 6L))))
# CHECK-NEXT: [1] 72
print(suppressWarnings(eval(call("^", 12L, 7L))))
# CHECK-NEXT: [1] 35831808
print(suppressWarnings(eval(bquote(.(12L) ^ .(7L)))))
# CHECK-NEXT: [1] 35831808
print(suppressWarnings(sub_fn(x_12 ^ 7L)))
# CHECK-NEXT: [1] "x_12^7L"
print(suppressWarnings(do.call("^", list(12L, 7L))))
# CHECK-NEXT: [1] 35831808
print(suppressWarnings(eval(call("+", 12L, 8L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(bquote(.(12L) + .(8L)))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(sub_fn(x_12 + 8L)))
# CHECK-NEXT: [1] "x_12 + 8L"
print(suppressWarnings(do.call("+", list(12L, 8L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(call("-", 12L, 9L))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(eval(bquote(.(12L) - .(9L)))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(sub_fn(x_12 - 9L)))
# CHECK-NEXT: [1] "x_12 - 9L"
print(suppressWarnings(do.call("-", list(12L, 9L))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(eval(call("*", 12L, 10L))))
# CHECK-NEXT: [1] 120
print(suppressWarnings(eval(bquote(.(12L) * .(10L)))))
# CHECK-NEXT: [1] 120
print(suppressWarnings(sub_fn(x_12 * 10L)))
# CHECK-NEXT: [1] "x_12 * 10L"
print(suppressWarnings(do.call("*", list(12L, 10L))))
# CHECK-NEXT: [1] 120
print(suppressWarnings(eval(call("^", 12L, 11L))))
# CHECK-NEXT: [1] 743008370688
print(suppressWarnings(eval(bquote(.(12L) ^ .(11L)))))
# CHECK-NEXT: [1] 743008370688
print(suppressWarnings(sub_fn(x_12 ^ 11L)))
# CHECK-NEXT: [1] "x_12^11L"
print(suppressWarnings(do.call("^", list(12L, 11L))))
# CHECK-NEXT: [1] 743008370688
print(suppressWarnings(eval(call("+", 12L, 12L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(bquote(.(12L) + .(12L)))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(sub_fn(x_12 + 12L)))
# CHECK-NEXT: [1] "x_12 + 12L"
print(suppressWarnings(do.call("+", list(12L, 12L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(call("-", 12L, 13L))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(eval(bquote(.(12L) - .(13L)))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(sub_fn(x_12 - 13L)))
# CHECK-NEXT: [1] "x_12 - 13L"
print(suppressWarnings(do.call("-", list(12L, 13L))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(eval(call("*", 12L, 14L))))
# CHECK-NEXT: [1] 168
print(suppressWarnings(eval(bquote(.(12L) * .(14L)))))
# CHECK-NEXT: [1] 168
print(suppressWarnings(sub_fn(x_12 * 14L)))
# CHECK-NEXT: [1] "x_12 * 14L"
print(suppressWarnings(do.call("*", list(12L, 14L))))
# CHECK-NEXT: [1] 168
print(suppressWarnings(eval(call("^", 12L, 15L))))
# CHECK-NEXT: [1] 1.540702e+16
print(suppressWarnings(eval(bquote(.(12L) ^ .(15L)))))
# CHECK-NEXT: [1] 1.540702e+16
print(suppressWarnings(sub_fn(x_12 ^ 15L)))
# CHECK-NEXT: [1] "x_12^15L"
print(suppressWarnings(do.call("^", list(12L, 15L))))
# CHECK-NEXT: [1] 1.540702e+16
print(suppressWarnings(eval(call("+", 12L, 16L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(bquote(.(12L) + .(16L)))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(sub_fn(x_12 + 16L)))
# CHECK-NEXT: [1] "x_12 + 16L"
print(suppressWarnings(do.call("+", list(12L, 16L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(call("-", 12L, 17L))))
# CHECK-NEXT: [1] -5
print(suppressWarnings(eval(bquote(.(12L) - .(17L)))))
# CHECK-NEXT: [1] -5
print(suppressWarnings(sub_fn(x_12 - 17L)))
# CHECK-NEXT: [1] "x_12 - 17L"
print(suppressWarnings(do.call("-", list(12L, 17L))))
# CHECK-NEXT: [1] -5
print(suppressWarnings(eval(call("*", 13L, 1L))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(eval(bquote(.(13L) * .(1L)))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(sub_fn(x_13 * 1L)))
# CHECK-NEXT: [1] "x_13 * 1L"
print(suppressWarnings(do.call("*", list(13L, 1L))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(eval(call("^", 13L, 2L))))
# CHECK-NEXT: [1] 169
print(suppressWarnings(eval(bquote(.(13L) ^ .(2L)))))
# CHECK-NEXT: [1] 169
print(suppressWarnings(sub_fn(x_13 ^ 2L)))
# CHECK-NEXT: [1] "x_13^2L"
print(suppressWarnings(do.call("^", list(13L, 2L))))
# CHECK-NEXT: [1] 169
print(suppressWarnings(eval(call("+", 13L, 3L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(bquote(.(13L) + .(3L)))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(sub_fn(x_13 + 3L)))
# CHECK-NEXT: [1] "x_13 + 3L"
print(suppressWarnings(do.call("+", list(13L, 3L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(call("-", 13L, 4L))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(eval(bquote(.(13L) - .(4L)))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(sub_fn(x_13 - 4L)))
# CHECK-NEXT: [1] "x_13 - 4L"
print(suppressWarnings(do.call("-", list(13L, 4L))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(eval(call("*", 13L, 5L))))
# CHECK-NEXT: [1] 65
print(suppressWarnings(eval(bquote(.(13L) * .(5L)))))
# CHECK-NEXT: [1] 65
print(suppressWarnings(sub_fn(x_13 * 5L)))
# CHECK-NEXT: [1] "x_13 * 5L"
print(suppressWarnings(do.call("*", list(13L, 5L))))
# CHECK-NEXT: [1] 65
print(suppressWarnings(eval(call("^", 13L, 6L))))
# CHECK-NEXT: [1] 4826809
print(suppressWarnings(eval(bquote(.(13L) ^ .(6L)))))
# CHECK-NEXT: [1] 4826809
print(suppressWarnings(sub_fn(x_13 ^ 6L)))
# CHECK-NEXT: [1] "x_13^6L"
print(suppressWarnings(do.call("^", list(13L, 6L))))
# CHECK-NEXT: [1] 4826809
print(suppressWarnings(eval(call("+", 13L, 7L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(bquote(.(13L) + .(7L)))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(sub_fn(x_13 + 7L)))
# CHECK-NEXT: [1] "x_13 + 7L"
print(suppressWarnings(do.call("+", list(13L, 7L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(call("-", 13L, 8L))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(eval(bquote(.(13L) - .(8L)))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(sub_fn(x_13 - 8L)))
# CHECK-NEXT: [1] "x_13 - 8L"
print(suppressWarnings(do.call("-", list(13L, 8L))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(eval(call("*", 13L, 9L))))
# CHECK-NEXT: [1] 117
print(suppressWarnings(eval(bquote(.(13L) * .(9L)))))
# CHECK-NEXT: [1] 117
print(suppressWarnings(sub_fn(x_13 * 9L)))
# CHECK-NEXT: [1] "x_13 * 9L"
print(suppressWarnings(do.call("*", list(13L, 9L))))
# CHECK-NEXT: [1] 117
print(suppressWarnings(eval(call("^", 13L, 10L))))
# CHECK-NEXT: [1] 137858491849
print(suppressWarnings(eval(bquote(.(13L) ^ .(10L)))))
# CHECK-NEXT: [1] 137858491849
print(suppressWarnings(sub_fn(x_13 ^ 10L)))
# CHECK-NEXT: [1] "x_13^10L"
print(suppressWarnings(do.call("^", list(13L, 10L))))
# CHECK-NEXT: [1] 137858491849
print(suppressWarnings(eval(call("+", 13L, 11L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(bquote(.(13L) + .(11L)))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(sub_fn(x_13 + 11L)))
# CHECK-NEXT: [1] "x_13 + 11L"
print(suppressWarnings(do.call("+", list(13L, 11L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(call("-", 13L, 12L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(bquote(.(13L) - .(12L)))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(sub_fn(x_13 - 12L)))
# CHECK-NEXT: [1] "x_13 - 12L"
print(suppressWarnings(do.call("-", list(13L, 12L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(call("*", 13L, 13L))))
# CHECK-NEXT: [1] 169
print(suppressWarnings(eval(bquote(.(13L) * .(13L)))))
# CHECK-NEXT: [1] 169
print(suppressWarnings(sub_fn(x_13 * 13L)))
# CHECK-NEXT: [1] "x_13 * 13L"
print(suppressWarnings(do.call("*", list(13L, 13L))))
# CHECK-NEXT: [1] 169
print(suppressWarnings(eval(call("^", 13L, 14L))))
# CHECK-NEXT: [1] 3.937376e+15
print(suppressWarnings(eval(bquote(.(13L) ^ .(14L)))))
# CHECK-NEXT: [1] 3.937376e+15
print(suppressWarnings(sub_fn(x_13 ^ 14L)))
# CHECK-NEXT: [1] "x_13^14L"
print(suppressWarnings(do.call("^", list(13L, 14L))))
# CHECK-NEXT: [1] 3.937376e+15
print(suppressWarnings(eval(call("+", 13L, 15L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(bquote(.(13L) + .(15L)))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(sub_fn(x_13 + 15L)))
# CHECK-NEXT: [1] "x_13 + 15L"
print(suppressWarnings(do.call("+", list(13L, 15L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(call("-", 13L, 16L))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(eval(bquote(.(13L) - .(16L)))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(sub_fn(x_13 - 16L)))
# CHECK-NEXT: [1] "x_13 - 16L"
print(suppressWarnings(do.call("-", list(13L, 16L))))
# CHECK-NEXT: [1] -3
print(suppressWarnings(eval(call("*", 13L, 17L))))
# CHECK-NEXT: [1] 221
print(suppressWarnings(eval(bquote(.(13L) * .(17L)))))
# CHECK-NEXT: [1] 221
print(suppressWarnings(sub_fn(x_13 * 17L)))
# CHECK-NEXT: [1] "x_13 * 17L"
print(suppressWarnings(do.call("*", list(13L, 17L))))
# CHECK-NEXT: [1] 221
print(suppressWarnings(eval(call("^", 14L, 1L))))
# CHECK-NEXT: [1] 14
print(suppressWarnings(eval(bquote(.(14L) ^ .(1L)))))
# CHECK-NEXT: [1] 14
print(suppressWarnings(sub_fn(x_14 ^ 1L)))
# CHECK-NEXT: [1] "x_14^1L"
print(suppressWarnings(do.call("^", list(14L, 1L))))
# CHECK-NEXT: [1] 14
print(suppressWarnings(eval(call("+", 14L, 2L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(bquote(.(14L) + .(2L)))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(sub_fn(x_14 + 2L)))
# CHECK-NEXT: [1] "x_14 + 2L"
print(suppressWarnings(do.call("+", list(14L, 2L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(call("-", 14L, 3L))))
# CHECK-NEXT: [1] 11
print(suppressWarnings(eval(bquote(.(14L) - .(3L)))))
# CHECK-NEXT: [1] 11
print(suppressWarnings(sub_fn(x_14 - 3L)))
# CHECK-NEXT: [1] "x_14 - 3L"
print(suppressWarnings(do.call("-", list(14L, 3L))))
# CHECK-NEXT: [1] 11
print(suppressWarnings(eval(call("*", 14L, 4L))))
# CHECK-NEXT: [1] 56
print(suppressWarnings(eval(bquote(.(14L) * .(4L)))))
# CHECK-NEXT: [1] 56
print(suppressWarnings(sub_fn(x_14 * 4L)))
# CHECK-NEXT: [1] "x_14 * 4L"
print(suppressWarnings(do.call("*", list(14L, 4L))))
# CHECK-NEXT: [1] 56
print(suppressWarnings(eval(call("^", 14L, 5L))))
# CHECK-NEXT: [1] 537824
print(suppressWarnings(eval(bquote(.(14L) ^ .(5L)))))
# CHECK-NEXT: [1] 537824
print(suppressWarnings(sub_fn(x_14 ^ 5L)))
# CHECK-NEXT: [1] "x_14^5L"
print(suppressWarnings(do.call("^", list(14L, 5L))))
# CHECK-NEXT: [1] 537824
print(suppressWarnings(eval(call("+", 14L, 6L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(bquote(.(14L) + .(6L)))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(sub_fn(x_14 + 6L)))
# CHECK-NEXT: [1] "x_14 + 6L"
print(suppressWarnings(do.call("+", list(14L, 6L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(call("-", 14L, 7L))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(eval(bquote(.(14L) - .(7L)))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(sub_fn(x_14 - 7L)))
# CHECK-NEXT: [1] "x_14 - 7L"
print(suppressWarnings(do.call("-", list(14L, 7L))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(eval(call("*", 14L, 8L))))
# CHECK-NEXT: [1] 112
print(suppressWarnings(eval(bquote(.(14L) * .(8L)))))
# CHECK-NEXT: [1] 112
print(suppressWarnings(sub_fn(x_14 * 8L)))
# CHECK-NEXT: [1] "x_14 * 8L"
print(suppressWarnings(do.call("*", list(14L, 8L))))
# CHECK-NEXT: [1] 112
print(suppressWarnings(eval(call("^", 14L, 9L))))
# CHECK-NEXT: [1] 20661046784
print(suppressWarnings(eval(bquote(.(14L) ^ .(9L)))))
# CHECK-NEXT: [1] 20661046784
print(suppressWarnings(sub_fn(x_14 ^ 9L)))
# CHECK-NEXT: [1] "x_14^9L"
print(suppressWarnings(do.call("^", list(14L, 9L))))
# CHECK-NEXT: [1] 20661046784
print(suppressWarnings(eval(call("+", 14L, 10L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(bquote(.(14L) + .(10L)))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(sub_fn(x_14 + 10L)))
# CHECK-NEXT: [1] "x_14 + 10L"
print(suppressWarnings(do.call("+", list(14L, 10L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(call("-", 14L, 11L))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(eval(bquote(.(14L) - .(11L)))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(sub_fn(x_14 - 11L)))
# CHECK-NEXT: [1] "x_14 - 11L"
print(suppressWarnings(do.call("-", list(14L, 11L))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(eval(call("*", 14L, 12L))))
# CHECK-NEXT: [1] 168
print(suppressWarnings(eval(bquote(.(14L) * .(12L)))))
# CHECK-NEXT: [1] 168
print(suppressWarnings(sub_fn(x_14 * 12L)))
# CHECK-NEXT: [1] "x_14 * 12L"
print(suppressWarnings(do.call("*", list(14L, 12L))))
# CHECK-NEXT: [1] 168
print(suppressWarnings(eval(call("^", 14L, 13L))))
# CHECK-NEXT: [1] 7.937148e+14
print(suppressWarnings(eval(bquote(.(14L) ^ .(13L)))))
# CHECK-NEXT: [1] 7.937148e+14
print(suppressWarnings(sub_fn(x_14 ^ 13L)))
# CHECK-NEXT: [1] "x_14^13L"
print(suppressWarnings(do.call("^", list(14L, 13L))))
# CHECK-NEXT: [1] 7.937148e+14
print(suppressWarnings(eval(call("+", 14L, 14L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(bquote(.(14L) + .(14L)))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(sub_fn(x_14 + 14L)))
# CHECK-NEXT: [1] "x_14 + 14L"
print(suppressWarnings(do.call("+", list(14L, 14L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(call("-", 14L, 15L))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(eval(bquote(.(14L) - .(15L)))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(sub_fn(x_14 - 15L)))
# CHECK-NEXT: [1] "x_14 - 15L"
print(suppressWarnings(do.call("-", list(14L, 15L))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(eval(call("*", 14L, 16L))))
# CHECK-NEXT: [1] 224
print(suppressWarnings(eval(bquote(.(14L) * .(16L)))))
# CHECK-NEXT: [1] 224
print(suppressWarnings(sub_fn(x_14 * 16L)))
# CHECK-NEXT: [1] "x_14 * 16L"
print(suppressWarnings(do.call("*", list(14L, 16L))))
# CHECK-NEXT: [1] 224
print(suppressWarnings(eval(call("^", 14L, 17L))))
# CHECK-NEXT: [1] 3.049135e+19
print(suppressWarnings(eval(bquote(.(14L) ^ .(17L)))))
# CHECK-NEXT: [1] 3.049135e+19
print(suppressWarnings(sub_fn(x_14 ^ 17L)))
# CHECK-NEXT: [1] "x_14^17L"
print(suppressWarnings(do.call("^", list(14L, 17L))))
# CHECK-NEXT: [1] 3.049135e+19
print(suppressWarnings(eval(call("+", 15L, 1L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(bquote(.(15L) + .(1L)))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(sub_fn(x_15 + 1L)))
# CHECK-NEXT: [1] "x_15 + 1L"
print(suppressWarnings(do.call("+", list(15L, 1L))))
# CHECK-NEXT: [1] 16
print(suppressWarnings(eval(call("-", 15L, 2L))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(eval(bquote(.(15L) - .(2L)))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(sub_fn(x_15 - 2L)))
# CHECK-NEXT: [1] "x_15 - 2L"
print(suppressWarnings(do.call("-", list(15L, 2L))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(eval(call("*", 15L, 3L))))
# CHECK-NEXT: [1] 45
print(suppressWarnings(eval(bquote(.(15L) * .(3L)))))
# CHECK-NEXT: [1] 45
print(suppressWarnings(sub_fn(x_15 * 3L)))
# CHECK-NEXT: [1] "x_15 * 3L"
print(suppressWarnings(do.call("*", list(15L, 3L))))
# CHECK-NEXT: [1] 45
print(suppressWarnings(eval(call("^", 15L, 4L))))
# CHECK-NEXT: [1] 50625
print(suppressWarnings(eval(bquote(.(15L) ^ .(4L)))))
# CHECK-NEXT: [1] 50625
print(suppressWarnings(sub_fn(x_15 ^ 4L)))
# CHECK-NEXT: [1] "x_15^4L"
print(suppressWarnings(do.call("^", list(15L, 4L))))
# CHECK-NEXT: [1] 50625
print(suppressWarnings(eval(call("+", 15L, 5L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(bquote(.(15L) + .(5L)))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(sub_fn(x_15 + 5L)))
# CHECK-NEXT: [1] "x_15 + 5L"
print(suppressWarnings(do.call("+", list(15L, 5L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(call("-", 15L, 6L))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(eval(bquote(.(15L) - .(6L)))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(sub_fn(x_15 - 6L)))
# CHECK-NEXT: [1] "x_15 - 6L"
print(suppressWarnings(do.call("-", list(15L, 6L))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(eval(call("*", 15L, 7L))))
# CHECK-NEXT: [1] 105
print(suppressWarnings(eval(bquote(.(15L) * .(7L)))))
# CHECK-NEXT: [1] 105
print(suppressWarnings(sub_fn(x_15 * 7L)))
# CHECK-NEXT: [1] "x_15 * 7L"
print(suppressWarnings(do.call("*", list(15L, 7L))))
# CHECK-NEXT: [1] 105
print(suppressWarnings(eval(call("^", 15L, 8L))))
# CHECK-NEXT: [1] 2562890625
print(suppressWarnings(eval(bquote(.(15L) ^ .(8L)))))
# CHECK-NEXT: [1] 2562890625
print(suppressWarnings(sub_fn(x_15 ^ 8L)))
# CHECK-NEXT: [1] "x_15^8L"
print(suppressWarnings(do.call("^", list(15L, 8L))))
# CHECK-NEXT: [1] 2562890625
print(suppressWarnings(eval(call("+", 15L, 9L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(bquote(.(15L) + .(9L)))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(sub_fn(x_15 + 9L)))
# CHECK-NEXT: [1] "x_15 + 9L"
print(suppressWarnings(do.call("+", list(15L, 9L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(call("-", 15L, 10L))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(eval(bquote(.(15L) - .(10L)))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(sub_fn(x_15 - 10L)))
# CHECK-NEXT: [1] "x_15 - 10L"
print(suppressWarnings(do.call("-", list(15L, 10L))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(eval(call("*", 15L, 11L))))
# CHECK-NEXT: [1] 165
print(suppressWarnings(eval(bquote(.(15L) * .(11L)))))
# CHECK-NEXT: [1] 165
print(suppressWarnings(sub_fn(x_15 * 11L)))
# CHECK-NEXT: [1] "x_15 * 11L"
print(suppressWarnings(do.call("*", list(15L, 11L))))
# CHECK-NEXT: [1] 165
print(suppressWarnings(eval(call("^", 15L, 12L))))
# CHECK-NEXT: [1] 1.297463e+14
print(suppressWarnings(eval(bquote(.(15L) ^ .(12L)))))
# CHECK-NEXT: [1] 1.297463e+14
print(suppressWarnings(sub_fn(x_15 ^ 12L)))
# CHECK-NEXT: [1] "x_15^12L"
print(suppressWarnings(do.call("^", list(15L, 12L))))
# CHECK-NEXT: [1] 1.297463e+14
print(suppressWarnings(eval(call("+", 15L, 13L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(bquote(.(15L) + .(13L)))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(sub_fn(x_15 + 13L)))
# CHECK-NEXT: [1] "x_15 + 13L"
print(suppressWarnings(do.call("+", list(15L, 13L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(call("-", 15L, 14L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(bquote(.(15L) - .(14L)))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(sub_fn(x_15 - 14L)))
# CHECK-NEXT: [1] "x_15 - 14L"
print(suppressWarnings(do.call("-", list(15L, 14L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(call("*", 15L, 15L))))
# CHECK-NEXT: [1] 225
print(suppressWarnings(eval(bquote(.(15L) * .(15L)))))
# CHECK-NEXT: [1] 225
print(suppressWarnings(sub_fn(x_15 * 15L)))
# CHECK-NEXT: [1] "x_15 * 15L"
print(suppressWarnings(do.call("*", list(15L, 15L))))
# CHECK-NEXT: [1] 225
print(suppressWarnings(eval(call("^", 15L, 16L))))
# CHECK-NEXT: [1] 6.568408e+18
print(suppressWarnings(eval(bquote(.(15L) ^ .(16L)))))
# CHECK-NEXT: [1] 6.568408e+18
print(suppressWarnings(sub_fn(x_15 ^ 16L)))
# CHECK-NEXT: [1] "x_15^16L"
print(suppressWarnings(do.call("^", list(15L, 16L))))
# CHECK-NEXT: [1] 6.568408e+18
print(suppressWarnings(eval(call("+", 15L, 17L))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(eval(bquote(.(15L) + .(17L)))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(sub_fn(x_15 + 17L)))
# CHECK-NEXT: [1] "x_15 + 17L"
print(suppressWarnings(do.call("+", list(15L, 17L))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(eval(call("-", 16L, 1L))))
# CHECK-NEXT: [1] 15
print(suppressWarnings(eval(bquote(.(16L) - .(1L)))))
# CHECK-NEXT: [1] 15
print(suppressWarnings(sub_fn(x_16 - 1L)))
# CHECK-NEXT: [1] "x_16 - 1L"
print(suppressWarnings(do.call("-", list(16L, 1L))))
# CHECK-NEXT: [1] 15
print(suppressWarnings(eval(call("*", 16L, 2L))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(eval(bquote(.(16L) * .(2L)))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(sub_fn(x_16 * 2L)))
# CHECK-NEXT: [1] "x_16 * 2L"
print(suppressWarnings(do.call("*", list(16L, 2L))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(eval(call("^", 16L, 3L))))
# CHECK-NEXT: [1] 4096
print(suppressWarnings(eval(bquote(.(16L) ^ .(3L)))))
# CHECK-NEXT: [1] 4096
print(suppressWarnings(sub_fn(x_16 ^ 3L)))
# CHECK-NEXT: [1] "x_16^3L"
print(suppressWarnings(do.call("^", list(16L, 3L))))
# CHECK-NEXT: [1] 4096
print(suppressWarnings(eval(call("+", 16L, 4L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(bquote(.(16L) + .(4L)))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(sub_fn(x_16 + 4L)))
# CHECK-NEXT: [1] "x_16 + 4L"
print(suppressWarnings(do.call("+", list(16L, 4L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(call("-", 16L, 5L))))
# CHECK-NEXT: [1] 11
print(suppressWarnings(eval(bquote(.(16L) - .(5L)))))
# CHECK-NEXT: [1] 11
print(suppressWarnings(sub_fn(x_16 - 5L)))
# CHECK-NEXT: [1] "x_16 - 5L"
print(suppressWarnings(do.call("-", list(16L, 5L))))
# CHECK-NEXT: [1] 11
print(suppressWarnings(eval(call("*", 16L, 6L))))
# CHECK-NEXT: [1] 96
print(suppressWarnings(eval(bquote(.(16L) * .(6L)))))
# CHECK-NEXT: [1] 96
print(suppressWarnings(sub_fn(x_16 * 6L)))
# CHECK-NEXT: [1] "x_16 * 6L"
print(suppressWarnings(do.call("*", list(16L, 6L))))
# CHECK-NEXT: [1] 96
print(suppressWarnings(eval(call("^", 16L, 7L))))
# CHECK-NEXT: [1] 268435456
print(suppressWarnings(eval(bquote(.(16L) ^ .(7L)))))
# CHECK-NEXT: [1] 268435456
print(suppressWarnings(sub_fn(x_16 ^ 7L)))
# CHECK-NEXT: [1] "x_16^7L"
print(suppressWarnings(do.call("^", list(16L, 7L))))
# CHECK-NEXT: [1] 268435456
print(suppressWarnings(eval(call("+", 16L, 8L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(bquote(.(16L) + .(8L)))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(sub_fn(x_16 + 8L)))
# CHECK-NEXT: [1] "x_16 + 8L"
print(suppressWarnings(do.call("+", list(16L, 8L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(call("-", 16L, 9L))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(eval(bquote(.(16L) - .(9L)))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(sub_fn(x_16 - 9L)))
# CHECK-NEXT: [1] "x_16 - 9L"
print(suppressWarnings(do.call("-", list(16L, 9L))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(eval(call("*", 16L, 10L))))
# CHECK-NEXT: [1] 160
print(suppressWarnings(eval(bquote(.(16L) * .(10L)))))
# CHECK-NEXT: [1] 160
print(suppressWarnings(sub_fn(x_16 * 10L)))
# CHECK-NEXT: [1] "x_16 * 10L"
print(suppressWarnings(do.call("*", list(16L, 10L))))
# CHECK-NEXT: [1] 160
print(suppressWarnings(eval(call("^", 16L, 11L))))
# CHECK-NEXT: [1] 1.759219e+13
print(suppressWarnings(eval(bquote(.(16L) ^ .(11L)))))
# CHECK-NEXT: [1] 1.759219e+13
print(suppressWarnings(sub_fn(x_16 ^ 11L)))
# CHECK-NEXT: [1] "x_16^11L"
print(suppressWarnings(do.call("^", list(16L, 11L))))
# CHECK-NEXT: [1] 1.759219e+13
print(suppressWarnings(eval(call("+", 16L, 12L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(bquote(.(16L) + .(12L)))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(sub_fn(x_16 + 12L)))
# CHECK-NEXT: [1] "x_16 + 12L"
print(suppressWarnings(do.call("+", list(16L, 12L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(call("-", 16L, 13L))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(eval(bquote(.(16L) - .(13L)))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(sub_fn(x_16 - 13L)))
# CHECK-NEXT: [1] "x_16 - 13L"
print(suppressWarnings(do.call("-", list(16L, 13L))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(eval(call("*", 16L, 14L))))
# CHECK-NEXT: [1] 224
print(suppressWarnings(eval(bquote(.(16L) * .(14L)))))
# CHECK-NEXT: [1] 224
print(suppressWarnings(sub_fn(x_16 * 14L)))
# CHECK-NEXT: [1] "x_16 * 14L"
print(suppressWarnings(do.call("*", list(16L, 14L))))
# CHECK-NEXT: [1] 224
print(suppressWarnings(eval(call("^", 16L, 15L))))
# CHECK-NEXT: [1] 1.152922e+18
print(suppressWarnings(eval(bquote(.(16L) ^ .(15L)))))
# CHECK-NEXT: [1] 1.152922e+18
print(suppressWarnings(sub_fn(x_16 ^ 15L)))
# CHECK-NEXT: [1] "x_16^15L"
print(suppressWarnings(do.call("^", list(16L, 15L))))
# CHECK-NEXT: [1] 1.152922e+18
print(suppressWarnings(eval(call("+", 16L, 16L))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(eval(bquote(.(16L) + .(16L)))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(sub_fn(x_16 + 16L)))
# CHECK-NEXT: [1] "x_16 + 16L"
print(suppressWarnings(do.call("+", list(16L, 16L))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(eval(call("-", 16L, 17L))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(eval(bquote(.(16L) - .(17L)))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(sub_fn(x_16 - 17L)))
# CHECK-NEXT: [1] "x_16 - 17L"
print(suppressWarnings(do.call("-", list(16L, 17L))))
# CHECK-NEXT: [1] -1
print(suppressWarnings(eval(call("*", 17L, 1L))))
# CHECK-NEXT: [1] 17
print(suppressWarnings(eval(bquote(.(17L) * .(1L)))))
# CHECK-NEXT: [1] 17
print(suppressWarnings(sub_fn(x_17 * 1L)))
# CHECK-NEXT: [1] "x_17 * 1L"
print(suppressWarnings(do.call("*", list(17L, 1L))))
# CHECK-NEXT: [1] 17
print(suppressWarnings(eval(call("^", 17L, 2L))))
# CHECK-NEXT: [1] 289
print(suppressWarnings(eval(bquote(.(17L) ^ .(2L)))))
# CHECK-NEXT: [1] 289
print(suppressWarnings(sub_fn(x_17 ^ 2L)))
# CHECK-NEXT: [1] "x_17^2L"
print(suppressWarnings(do.call("^", list(17L, 2L))))
# CHECK-NEXT: [1] 289
print(suppressWarnings(eval(call("+", 17L, 3L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(bquote(.(17L) + .(3L)))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(sub_fn(x_17 + 3L)))
# CHECK-NEXT: [1] "x_17 + 3L"
print(suppressWarnings(do.call("+", list(17L, 3L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(call("-", 17L, 4L))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(eval(bquote(.(17L) - .(4L)))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(sub_fn(x_17 - 4L)))
# CHECK-NEXT: [1] "x_17 - 4L"
print(suppressWarnings(do.call("-", list(17L, 4L))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(eval(call("*", 17L, 5L))))
# CHECK-NEXT: [1] 85
print(suppressWarnings(eval(bquote(.(17L) * .(5L)))))
# CHECK-NEXT: [1] 85
print(suppressWarnings(sub_fn(x_17 * 5L)))
# CHECK-NEXT: [1] "x_17 * 5L"
print(suppressWarnings(do.call("*", list(17L, 5L))))
# CHECK-NEXT: [1] 85
print(suppressWarnings(eval(call("^", 17L, 6L))))
# CHECK-NEXT: [1] 24137569
print(suppressWarnings(eval(bquote(.(17L) ^ .(6L)))))
# CHECK-NEXT: [1] 24137569
print(suppressWarnings(sub_fn(x_17 ^ 6L)))
# CHECK-NEXT: [1] "x_17^6L"
print(suppressWarnings(do.call("^", list(17L, 6L))))
# CHECK-NEXT: [1] 24137569
print(suppressWarnings(eval(call("+", 17L, 7L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(bquote(.(17L) + .(7L)))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(sub_fn(x_17 + 7L)))
# CHECK-NEXT: [1] "x_17 + 7L"
print(suppressWarnings(do.call("+", list(17L, 7L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(call("-", 17L, 8L))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(eval(bquote(.(17L) - .(8L)))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(sub_fn(x_17 - 8L)))
# CHECK-NEXT: [1] "x_17 - 8L"
print(suppressWarnings(do.call("-", list(17L, 8L))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(eval(call("*", 17L, 9L))))
# CHECK-NEXT: [1] 153
print(suppressWarnings(eval(bquote(.(17L) * .(9L)))))
# CHECK-NEXT: [1] 153
print(suppressWarnings(sub_fn(x_17 * 9L)))
# CHECK-NEXT: [1] "x_17 * 9L"
print(suppressWarnings(do.call("*", list(17L, 9L))))
# CHECK-NEXT: [1] 153
print(suppressWarnings(eval(call("^", 17L, 10L))))
# CHECK-NEXT: [1] 2.015994e+12
print(suppressWarnings(eval(bquote(.(17L) ^ .(10L)))))
# CHECK-NEXT: [1] 2.015994e+12
print(suppressWarnings(sub_fn(x_17 ^ 10L)))
# CHECK-NEXT: [1] "x_17^10L"
print(suppressWarnings(do.call("^", list(17L, 10L))))
# CHECK-NEXT: [1] 2.015994e+12
print(suppressWarnings(eval(call("+", 17L, 11L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(bquote(.(17L) + .(11L)))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(sub_fn(x_17 + 11L)))
# CHECK-NEXT: [1] "x_17 + 11L"
print(suppressWarnings(do.call("+", list(17L, 11L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(call("-", 17L, 12L))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(eval(bquote(.(17L) - .(12L)))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(sub_fn(x_17 - 12L)))
# CHECK-NEXT: [1] "x_17 - 12L"
print(suppressWarnings(do.call("-", list(17L, 12L))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(eval(call("*", 17L, 13L))))
# CHECK-NEXT: [1] 221
print(suppressWarnings(eval(bquote(.(17L) * .(13L)))))
# CHECK-NEXT: [1] 221
print(suppressWarnings(sub_fn(x_17 * 13L)))
# CHECK-NEXT: [1] "x_17 * 13L"
print(suppressWarnings(do.call("*", list(17L, 13L))))
# CHECK-NEXT: [1] 221
print(suppressWarnings(eval(call("^", 17L, 14L))))
# CHECK-NEXT: [1] 1.683778e+17
print(suppressWarnings(eval(bquote(.(17L) ^ .(14L)))))
# CHECK-NEXT: [1] 1.683778e+17
print(suppressWarnings(sub_fn(x_17 ^ 14L)))
# CHECK-NEXT: [1] "x_17^14L"
print(suppressWarnings(do.call("^", list(17L, 14L))))
# CHECK-NEXT: [1] 1.683778e+17
print(suppressWarnings(eval(call("+", 17L, 15L))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(eval(bquote(.(17L) + .(15L)))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(sub_fn(x_17 + 15L)))
# CHECK-NEXT: [1] "x_17 + 15L"
print(suppressWarnings(do.call("+", list(17L, 15L))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(eval(call("-", 17L, 16L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(bquote(.(17L) - .(16L)))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(sub_fn(x_17 - 16L)))
# CHECK-NEXT: [1] "x_17 - 16L"
print(suppressWarnings(do.call("-", list(17L, 16L))))
# CHECK-NEXT: [1] 1
print(suppressWarnings(eval(call("*", 17L, 17L))))
# CHECK-NEXT: [1] 289
print(suppressWarnings(eval(bquote(.(17L) * .(17L)))))
# CHECK-NEXT: [1] 289
print(suppressWarnings(sub_fn(x_17 * 17L)))
# CHECK-NEXT: [1] "x_17 * 17L"
print(suppressWarnings(do.call("*", list(17L, 17L))))
# CHECK-NEXT: [1] 289
print(suppressWarnings(eval(call("^", 18L, 1L))))
# CHECK-NEXT: [1] 18
print(suppressWarnings(eval(bquote(.(18L) ^ .(1L)))))
# CHECK-NEXT: [1] 18
print(suppressWarnings(sub_fn(x_18 ^ 1L)))
# CHECK-NEXT: [1] "x_18^1L"
print(suppressWarnings(do.call("^", list(18L, 1L))))
# CHECK-NEXT: [1] 18
print(suppressWarnings(eval(call("+", 18L, 2L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(bquote(.(18L) + .(2L)))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(sub_fn(x_18 + 2L)))
# CHECK-NEXT: [1] "x_18 + 2L"
print(suppressWarnings(do.call("+", list(18L, 2L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(call("-", 18L, 3L))))
# CHECK-NEXT: [1] 15
print(suppressWarnings(eval(bquote(.(18L) - .(3L)))))
# CHECK-NEXT: [1] 15
print(suppressWarnings(sub_fn(x_18 - 3L)))
# CHECK-NEXT: [1] "x_18 - 3L"
print(suppressWarnings(do.call("-", list(18L, 3L))))
# CHECK-NEXT: [1] 15
print(suppressWarnings(eval(call("*", 18L, 4L))))
# CHECK-NEXT: [1] 72
print(suppressWarnings(eval(bquote(.(18L) * .(4L)))))
# CHECK-NEXT: [1] 72
print(suppressWarnings(sub_fn(x_18 * 4L)))
# CHECK-NEXT: [1] "x_18 * 4L"
print(suppressWarnings(do.call("*", list(18L, 4L))))
# CHECK-NEXT: [1] 72
print(suppressWarnings(eval(call("^", 18L, 5L))))
# CHECK-NEXT: [1] 1889568
print(suppressWarnings(eval(bquote(.(18L) ^ .(5L)))))
# CHECK-NEXT: [1] 1889568
print(suppressWarnings(sub_fn(x_18 ^ 5L)))
# CHECK-NEXT: [1] "x_18^5L"
print(suppressWarnings(do.call("^", list(18L, 5L))))
# CHECK-NEXT: [1] 1889568
print(suppressWarnings(eval(call("+", 18L, 6L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(bquote(.(18L) + .(6L)))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(sub_fn(x_18 + 6L)))
# CHECK-NEXT: [1] "x_18 + 6L"
print(suppressWarnings(do.call("+", list(18L, 6L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(call("-", 18L, 7L))))
# CHECK-NEXT: [1] 11
print(suppressWarnings(eval(bquote(.(18L) - .(7L)))))
# CHECK-NEXT: [1] 11
print(suppressWarnings(sub_fn(x_18 - 7L)))
# CHECK-NEXT: [1] "x_18 - 7L"
print(suppressWarnings(do.call("-", list(18L, 7L))))
# CHECK-NEXT: [1] 11
print(suppressWarnings(eval(call("*", 18L, 8L))))
# CHECK-NEXT: [1] 144
print(suppressWarnings(eval(bquote(.(18L) * .(8L)))))
# CHECK-NEXT: [1] 144
print(suppressWarnings(sub_fn(x_18 * 8L)))
# CHECK-NEXT: [1] "x_18 * 8L"
print(suppressWarnings(do.call("*", list(18L, 8L))))
# CHECK-NEXT: [1] 144
print(suppressWarnings(eval(call("^", 18L, 9L))))
# CHECK-NEXT: [1] 198359290368
print(suppressWarnings(eval(bquote(.(18L) ^ .(9L)))))
# CHECK-NEXT: [1] 198359290368
print(suppressWarnings(sub_fn(x_18 ^ 9L)))
# CHECK-NEXT: [1] "x_18^9L"
print(suppressWarnings(do.call("^", list(18L, 9L))))
# CHECK-NEXT: [1] 198359290368
print(suppressWarnings(eval(call("+", 18L, 10L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(bquote(.(18L) + .(10L)))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(sub_fn(x_18 + 10L)))
# CHECK-NEXT: [1] "x_18 + 10L"
print(suppressWarnings(do.call("+", list(18L, 10L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(call("-", 18L, 11L))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(eval(bquote(.(18L) - .(11L)))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(sub_fn(x_18 - 11L)))
# CHECK-NEXT: [1] "x_18 - 11L"
print(suppressWarnings(do.call("-", list(18L, 11L))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(eval(call("*", 18L, 12L))))
# CHECK-NEXT: [1] 216
print(suppressWarnings(eval(bquote(.(18L) * .(12L)))))
# CHECK-NEXT: [1] 216
print(suppressWarnings(sub_fn(x_18 * 12L)))
# CHECK-NEXT: [1] "x_18 * 12L"
print(suppressWarnings(do.call("*", list(18L, 12L))))
# CHECK-NEXT: [1] 216
print(suppressWarnings(eval(call("^", 18L, 13L))))
# CHECK-NEXT: [1] 2.082296e+16
print(suppressWarnings(eval(bquote(.(18L) ^ .(13L)))))
# CHECK-NEXT: [1] 2.082296e+16
print(suppressWarnings(sub_fn(x_18 ^ 13L)))
# CHECK-NEXT: [1] "x_18^13L"
print(suppressWarnings(do.call("^", list(18L, 13L))))
# CHECK-NEXT: [1] 2.082296e+16
print(suppressWarnings(eval(call("+", 18L, 14L))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(eval(bquote(.(18L) + .(14L)))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(sub_fn(x_18 + 14L)))
# CHECK-NEXT: [1] "x_18 + 14L"
print(suppressWarnings(do.call("+", list(18L, 14L))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(eval(call("-", 18L, 15L))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(eval(bquote(.(18L) - .(15L)))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(sub_fn(x_18 - 15L)))
# CHECK-NEXT: [1] "x_18 - 15L"
print(suppressWarnings(do.call("-", list(18L, 15L))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(eval(call("*", 18L, 16L))))
# CHECK-NEXT: [1] 288
print(suppressWarnings(eval(bquote(.(18L) * .(16L)))))
# CHECK-NEXT: [1] 288
print(suppressWarnings(sub_fn(x_18 * 16L)))
# CHECK-NEXT: [1] "x_18 * 16L"
print(suppressWarnings(do.call("*", list(18L, 16L))))
# CHECK-NEXT: [1] 288
print(suppressWarnings(eval(call("^", 18L, 17L))))
# CHECK-NEXT: [1] 2.185912e+21
print(suppressWarnings(eval(bquote(.(18L) ^ .(17L)))))
# CHECK-NEXT: [1] 2.185912e+21
print(suppressWarnings(sub_fn(x_18 ^ 17L)))
# CHECK-NEXT: [1] "x_18^17L"
print(suppressWarnings(do.call("^", list(18L, 17L))))
# CHECK-NEXT: [1] 2.185912e+21
print(suppressWarnings(eval(call("+", 19L, 1L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(bquote(.(19L) + .(1L)))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(sub_fn(x_19 + 1L)))
# CHECK-NEXT: [1] "x_19 + 1L"
print(suppressWarnings(do.call("+", list(19L, 1L))))
# CHECK-NEXT: [1] 20
print(suppressWarnings(eval(call("-", 19L, 2L))))
# CHECK-NEXT: [1] 17
print(suppressWarnings(eval(bquote(.(19L) - .(2L)))))
# CHECK-NEXT: [1] 17
print(suppressWarnings(sub_fn(x_19 - 2L)))
# CHECK-NEXT: [1] "x_19 - 2L"
print(suppressWarnings(do.call("-", list(19L, 2L))))
# CHECK-NEXT: [1] 17
print(suppressWarnings(eval(call("*", 19L, 3L))))
# CHECK-NEXT: [1] 57
print(suppressWarnings(eval(bquote(.(19L) * .(3L)))))
# CHECK-NEXT: [1] 57
print(suppressWarnings(sub_fn(x_19 * 3L)))
# CHECK-NEXT: [1] "x_19 * 3L"
print(suppressWarnings(do.call("*", list(19L, 3L))))
# CHECK-NEXT: [1] 57
print(suppressWarnings(eval(call("^", 19L, 4L))))
# CHECK-NEXT: [1] 130321
print(suppressWarnings(eval(bquote(.(19L) ^ .(4L)))))
# CHECK-NEXT: [1] 130321
print(suppressWarnings(sub_fn(x_19 ^ 4L)))
# CHECK-NEXT: [1] "x_19^4L"
print(suppressWarnings(do.call("^", list(19L, 4L))))
# CHECK-NEXT: [1] 130321
print(suppressWarnings(eval(call("+", 19L, 5L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(bquote(.(19L) + .(5L)))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(sub_fn(x_19 + 5L)))
# CHECK-NEXT: [1] "x_19 + 5L"
print(suppressWarnings(do.call("+", list(19L, 5L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(call("-", 19L, 6L))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(eval(bquote(.(19L) - .(6L)))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(sub_fn(x_19 - 6L)))
# CHECK-NEXT: [1] "x_19 - 6L"
print(suppressWarnings(do.call("-", list(19L, 6L))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(eval(call("*", 19L, 7L))))
# CHECK-NEXT: [1] 133
print(suppressWarnings(eval(bquote(.(19L) * .(7L)))))
# CHECK-NEXT: [1] 133
print(suppressWarnings(sub_fn(x_19 * 7L)))
# CHECK-NEXT: [1] "x_19 * 7L"
print(suppressWarnings(do.call("*", list(19L, 7L))))
# CHECK-NEXT: [1] 133
print(suppressWarnings(eval(call("^", 19L, 8L))))
# CHECK-NEXT: [1] 16983563041
print(suppressWarnings(eval(bquote(.(19L) ^ .(8L)))))
# CHECK-NEXT: [1] 16983563041
print(suppressWarnings(sub_fn(x_19 ^ 8L)))
# CHECK-NEXT: [1] "x_19^8L"
print(suppressWarnings(do.call("^", list(19L, 8L))))
# CHECK-NEXT: [1] 16983563041
print(suppressWarnings(eval(call("+", 19L, 9L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(bquote(.(19L) + .(9L)))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(sub_fn(x_19 + 9L)))
# CHECK-NEXT: [1] "x_19 + 9L"
print(suppressWarnings(do.call("+", list(19L, 9L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(call("-", 19L, 10L))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(eval(bquote(.(19L) - .(10L)))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(sub_fn(x_19 - 10L)))
# CHECK-NEXT: [1] "x_19 - 10L"
print(suppressWarnings(do.call("-", list(19L, 10L))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(eval(call("*", 19L, 11L))))
# CHECK-NEXT: [1] 209
print(suppressWarnings(eval(bquote(.(19L) * .(11L)))))
# CHECK-NEXT: [1] 209
print(suppressWarnings(sub_fn(x_19 * 11L)))
# CHECK-NEXT: [1] "x_19 * 11L"
print(suppressWarnings(do.call("*", list(19L, 11L))))
# CHECK-NEXT: [1] 209
print(suppressWarnings(eval(call("^", 19L, 12L))))
# CHECK-NEXT: [1] 2.213315e+15
print(suppressWarnings(eval(bquote(.(19L) ^ .(12L)))))
# CHECK-NEXT: [1] 2.213315e+15
print(suppressWarnings(sub_fn(x_19 ^ 12L)))
# CHECK-NEXT: [1] "x_19^12L"
print(suppressWarnings(do.call("^", list(19L, 12L))))
# CHECK-NEXT: [1] 2.213315e+15
print(suppressWarnings(eval(call("+", 19L, 13L))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(eval(bquote(.(19L) + .(13L)))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(sub_fn(x_19 + 13L)))
# CHECK-NEXT: [1] "x_19 + 13L"
print(suppressWarnings(do.call("+", list(19L, 13L))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(eval(call("-", 19L, 14L))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(eval(bquote(.(19L) - .(14L)))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(sub_fn(x_19 - 14L)))
# CHECK-NEXT: [1] "x_19 - 14L"
print(suppressWarnings(do.call("-", list(19L, 14L))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(eval(call("*", 19L, 15L))))
# CHECK-NEXT: [1] 285
print(suppressWarnings(eval(bquote(.(19L) * .(15L)))))
# CHECK-NEXT: [1] 285
print(suppressWarnings(sub_fn(x_19 * 15L)))
# CHECK-NEXT: [1] "x_19 * 15L"
print(suppressWarnings(do.call("*", list(19L, 15L))))
# CHECK-NEXT: [1] 285
print(suppressWarnings(eval(call("^", 19L, 16L))))
# CHECK-NEXT: [1] 2.884414e+20
print(suppressWarnings(eval(bquote(.(19L) ^ .(16L)))))
# CHECK-NEXT: [1] 2.884414e+20
print(suppressWarnings(sub_fn(x_19 ^ 16L)))
# CHECK-NEXT: [1] "x_19^16L"
print(suppressWarnings(do.call("^", list(19L, 16L))))
# CHECK-NEXT: [1] 2.884414e+20
print(suppressWarnings(eval(call("+", 19L, 17L))))
# CHECK-NEXT: [1] 36
print(suppressWarnings(eval(bquote(.(19L) + .(17L)))))
# CHECK-NEXT: [1] 36
print(suppressWarnings(sub_fn(x_19 + 17L)))
# CHECK-NEXT: [1] "x_19 + 17L"
print(suppressWarnings(do.call("+", list(19L, 17L))))
# CHECK-NEXT: [1] 36
print(suppressWarnings(eval(call("-", 20L, 1L))))
# CHECK-NEXT: [1] 19
print(suppressWarnings(eval(bquote(.(20L) - .(1L)))))
# CHECK-NEXT: [1] 19
print(suppressWarnings(sub_fn(x_20 - 1L)))
# CHECK-NEXT: [1] "x_20 - 1L"
print(suppressWarnings(do.call("-", list(20L, 1L))))
# CHECK-NEXT: [1] 19
print(suppressWarnings(eval(call("*", 20L, 2L))))
# CHECK-NEXT: [1] 40
print(suppressWarnings(eval(bquote(.(20L) * .(2L)))))
# CHECK-NEXT: [1] 40
print(suppressWarnings(sub_fn(x_20 * 2L)))
# CHECK-NEXT: [1] "x_20 * 2L"
print(suppressWarnings(do.call("*", list(20L, 2L))))
# CHECK-NEXT: [1] 40
print(suppressWarnings(eval(call("^", 20L, 3L))))
# CHECK-NEXT: [1] 8000
print(suppressWarnings(eval(bquote(.(20L) ^ .(3L)))))
# CHECK-NEXT: [1] 8000
print(suppressWarnings(sub_fn(x_20 ^ 3L)))
# CHECK-NEXT: [1] "x_20^3L"
print(suppressWarnings(do.call("^", list(20L, 3L))))
# CHECK-NEXT: [1] 8000
print(suppressWarnings(eval(call("+", 20L, 4L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(bquote(.(20L) + .(4L)))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(sub_fn(x_20 + 4L)))
# CHECK-NEXT: [1] "x_20 + 4L"
print(suppressWarnings(do.call("+", list(20L, 4L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(call("-", 20L, 5L))))
# CHECK-NEXT: [1] 15
print(suppressWarnings(eval(bquote(.(20L) - .(5L)))))
# CHECK-NEXT: [1] 15
print(suppressWarnings(sub_fn(x_20 - 5L)))
# CHECK-NEXT: [1] "x_20 - 5L"
print(suppressWarnings(do.call("-", list(20L, 5L))))
# CHECK-NEXT: [1] 15
print(suppressWarnings(eval(call("*", 20L, 6L))))
# CHECK-NEXT: [1] 120
print(suppressWarnings(eval(bquote(.(20L) * .(6L)))))
# CHECK-NEXT: [1] 120
print(suppressWarnings(sub_fn(x_20 * 6L)))
# CHECK-NEXT: [1] "x_20 * 6L"
print(suppressWarnings(do.call("*", list(20L, 6L))))
# CHECK-NEXT: [1] 120
print(suppressWarnings(eval(call("^", 20L, 7L))))
# CHECK-NEXT: [1] 1.28e+09
print(suppressWarnings(eval(bquote(.(20L) ^ .(7L)))))
# CHECK-NEXT: [1] 1.28e+09
print(suppressWarnings(sub_fn(x_20 ^ 7L)))
# CHECK-NEXT: [1] "x_20^7L"
print(suppressWarnings(do.call("^", list(20L, 7L))))
# CHECK-NEXT: [1] 1.28e+09
print(suppressWarnings(eval(call("+", 20L, 8L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(bquote(.(20L) + .(8L)))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(sub_fn(x_20 + 8L)))
# CHECK-NEXT: [1] "x_20 + 8L"
print(suppressWarnings(do.call("+", list(20L, 8L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(call("-", 20L, 9L))))
# CHECK-NEXT: [1] 11
print(suppressWarnings(eval(bquote(.(20L) - .(9L)))))
# CHECK-NEXT: [1] 11
print(suppressWarnings(sub_fn(x_20 - 9L)))
# CHECK-NEXT: [1] "x_20 - 9L"
print(suppressWarnings(do.call("-", list(20L, 9L))))
# CHECK-NEXT: [1] 11
print(suppressWarnings(eval(call("*", 20L, 10L))))
# CHECK-NEXT: [1] 200
print(suppressWarnings(eval(bquote(.(20L) * .(10L)))))
# CHECK-NEXT: [1] 200
print(suppressWarnings(sub_fn(x_20 * 10L)))
# CHECK-NEXT: [1] "x_20 * 10L"
print(suppressWarnings(do.call("*", list(20L, 10L))))
# CHECK-NEXT: [1] 200
print(suppressWarnings(eval(call("^", 20L, 11L))))
# CHECK-NEXT: [1] 2.048e+14
print(suppressWarnings(eval(bquote(.(20L) ^ .(11L)))))
# CHECK-NEXT: [1] 2.048e+14
print(suppressWarnings(sub_fn(x_20 ^ 11L)))
# CHECK-NEXT: [1] "x_20^11L"
print(suppressWarnings(do.call("^", list(20L, 11L))))
# CHECK-NEXT: [1] 2.048e+14
print(suppressWarnings(eval(call("+", 20L, 12L))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(eval(bquote(.(20L) + .(12L)))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(sub_fn(x_20 + 12L)))
# CHECK-NEXT: [1] "x_20 + 12L"
print(suppressWarnings(do.call("+", list(20L, 12L))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(eval(call("-", 20L, 13L))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(eval(bquote(.(20L) - .(13L)))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(sub_fn(x_20 - 13L)))
# CHECK-NEXT: [1] "x_20 - 13L"
print(suppressWarnings(do.call("-", list(20L, 13L))))
# CHECK-NEXT: [1] 7
print(suppressWarnings(eval(call("*", 20L, 14L))))
# CHECK-NEXT: [1] 280
print(suppressWarnings(eval(bquote(.(20L) * .(14L)))))
# CHECK-NEXT: [1] 280
print(suppressWarnings(sub_fn(x_20 * 14L)))
# CHECK-NEXT: [1] "x_20 * 14L"
print(suppressWarnings(do.call("*", list(20L, 14L))))
# CHECK-NEXT: [1] 280
print(suppressWarnings(eval(call("^", 20L, 15L))))
# CHECK-NEXT: [1] 3.2768e+19
print(suppressWarnings(eval(bquote(.(20L) ^ .(15L)))))
# CHECK-NEXT: [1] 3.2768e+19
print(suppressWarnings(sub_fn(x_20 ^ 15L)))
# CHECK-NEXT: [1] "x_20^15L"
print(suppressWarnings(do.call("^", list(20L, 15L))))
# CHECK-NEXT: [1] 3.2768e+19
print(suppressWarnings(eval(call("+", 20L, 16L))))
# CHECK-NEXT: [1] 36
print(suppressWarnings(eval(bquote(.(20L) + .(16L)))))
# CHECK-NEXT: [1] 36
print(suppressWarnings(sub_fn(x_20 + 16L)))
# CHECK-NEXT: [1] "x_20 + 16L"
print(suppressWarnings(do.call("+", list(20L, 16L))))
# CHECK-NEXT: [1] 36
print(suppressWarnings(eval(call("-", 20L, 17L))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(eval(bquote(.(20L) - .(17L)))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(sub_fn(x_20 - 17L)))
# CHECK-NEXT: [1] "x_20 - 17L"
print(suppressWarnings(do.call("-", list(20L, 17L))))
# CHECK-NEXT: [1] 3
print(suppressWarnings(eval(call("*", 21L, 1L))))
# CHECK-NEXT: [1] 21
print(suppressWarnings(eval(bquote(.(21L) * .(1L)))))
# CHECK-NEXT: [1] 21
print(suppressWarnings(sub_fn(x_21 * 1L)))
# CHECK-NEXT: [1] "x_21 * 1L"
print(suppressWarnings(do.call("*", list(21L, 1L))))
# CHECK-NEXT: [1] 21
print(suppressWarnings(eval(call("^", 21L, 2L))))
# CHECK-NEXT: [1] 441
print(suppressWarnings(eval(bquote(.(21L) ^ .(2L)))))
# CHECK-NEXT: [1] 441
print(suppressWarnings(sub_fn(x_21 ^ 2L)))
# CHECK-NEXT: [1] "x_21^2L"
print(suppressWarnings(do.call("^", list(21L, 2L))))
# CHECK-NEXT: [1] 441
print(suppressWarnings(eval(call("+", 21L, 3L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(bquote(.(21L) + .(3L)))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(sub_fn(x_21 + 3L)))
# CHECK-NEXT: [1] "x_21 + 3L"
print(suppressWarnings(do.call("+", list(21L, 3L))))
# CHECK-NEXT: [1] 24
print(suppressWarnings(eval(call("-", 21L, 4L))))
# CHECK-NEXT: [1] 17
print(suppressWarnings(eval(bquote(.(21L) - .(4L)))))
# CHECK-NEXT: [1] 17
print(suppressWarnings(sub_fn(x_21 - 4L)))
# CHECK-NEXT: [1] "x_21 - 4L"
print(suppressWarnings(do.call("-", list(21L, 4L))))
# CHECK-NEXT: [1] 17
print(suppressWarnings(eval(call("*", 21L, 5L))))
# CHECK-NEXT: [1] 105
print(suppressWarnings(eval(bquote(.(21L) * .(5L)))))
# CHECK-NEXT: [1] 105
print(suppressWarnings(sub_fn(x_21 * 5L)))
# CHECK-NEXT: [1] "x_21 * 5L"
print(suppressWarnings(do.call("*", list(21L, 5L))))
# CHECK-NEXT: [1] 105
print(suppressWarnings(eval(call("^", 21L, 6L))))
# CHECK-NEXT: [1] 85766121
print(suppressWarnings(eval(bquote(.(21L) ^ .(6L)))))
# CHECK-NEXT: [1] 85766121
print(suppressWarnings(sub_fn(x_21 ^ 6L)))
# CHECK-NEXT: [1] "x_21^6L"
print(suppressWarnings(do.call("^", list(21L, 6L))))
# CHECK-NEXT: [1] 85766121
print(suppressWarnings(eval(call("+", 21L, 7L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(bquote(.(21L) + .(7L)))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(sub_fn(x_21 + 7L)))
# CHECK-NEXT: [1] "x_21 + 7L"
print(suppressWarnings(do.call("+", list(21L, 7L))))
# CHECK-NEXT: [1] 28
print(suppressWarnings(eval(call("-", 21L, 8L))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(eval(bquote(.(21L) - .(8L)))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(sub_fn(x_21 - 8L)))
# CHECK-NEXT: [1] "x_21 - 8L"
print(suppressWarnings(do.call("-", list(21L, 8L))))
# CHECK-NEXT: [1] 13
print(suppressWarnings(eval(call("*", 21L, 9L))))
# CHECK-NEXT: [1] 189
print(suppressWarnings(eval(bquote(.(21L) * .(9L)))))
# CHECK-NEXT: [1] 189
print(suppressWarnings(sub_fn(x_21 * 9L)))
# CHECK-NEXT: [1] "x_21 * 9L"
print(suppressWarnings(do.call("*", list(21L, 9L))))
# CHECK-NEXT: [1] 189
print(suppressWarnings(eval(call("^", 21L, 10L))))
# CHECK-NEXT: [1] 1.667988e+13
print(suppressWarnings(eval(bquote(.(21L) ^ .(10L)))))
# CHECK-NEXT: [1] 1.667988e+13
print(suppressWarnings(sub_fn(x_21 ^ 10L)))
# CHECK-NEXT: [1] "x_21^10L"
print(suppressWarnings(do.call("^", list(21L, 10L))))
# CHECK-NEXT: [1] 1.667988e+13
print(suppressWarnings(eval(call("+", 21L, 11L))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(eval(bquote(.(21L) + .(11L)))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(sub_fn(x_21 + 11L)))
# CHECK-NEXT: [1] "x_21 + 11L"
print(suppressWarnings(do.call("+", list(21L, 11L))))
# CHECK-NEXT: [1] 32
print(suppressWarnings(eval(call("-", 21L, 12L))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(eval(bquote(.(21L) - .(12L)))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(sub_fn(x_21 - 12L)))
# CHECK-NEXT: [1] "x_21 - 12L"
print(suppressWarnings(do.call("-", list(21L, 12L))))
# CHECK-NEXT: [1] 9
print(suppressWarnings(eval(call("*", 21L, 13L))))
# CHECK-NEXT: [1] 273
print(suppressWarnings(eval(bquote(.(21L) * .(13L)))))
# CHECK-NEXT: [1] 273
print(suppressWarnings(sub_fn(x_21 * 13L)))
# CHECK-NEXT: [1] "x_21 * 13L"
print(suppressWarnings(do.call("*", list(21L, 13L))))
# CHECK-NEXT: [1] 273
print(suppressWarnings(eval(call("^", 21L, 14L))))
# CHECK-NEXT: [1] 3.24392e+18
print(suppressWarnings(eval(bquote(.(21L) ^ .(14L)))))
# CHECK-NEXT: [1] 3.24392e+18
print(suppressWarnings(sub_fn(x_21 ^ 14L)))
# CHECK-NEXT: [1] "x_21^14L"
print(suppressWarnings(do.call("^", list(21L, 14L))))
# CHECK-NEXT: [1] 3.24392e+18
print(suppressWarnings(eval(call("+", 21L, 15L))))
# CHECK-NEXT: [1] 36
print(suppressWarnings(eval(bquote(.(21L) + .(15L)))))
# CHECK-NEXT: [1] 36
print(suppressWarnings(sub_fn(x_21 + 15L)))
# CHECK-NEXT: [1] "x_21 + 15L"
print(suppressWarnings(do.call("+", list(21L, 15L))))
# CHECK-NEXT: [1] 36
print(suppressWarnings(eval(call("-", 21L, 16L))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(eval(bquote(.(21L) - .(16L)))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(sub_fn(x_21 - 16L)))
# CHECK-NEXT: [1] "x_21 - 16L"
print(suppressWarnings(do.call("-", list(21L, 16L))))
# CHECK-NEXT: [1] 5
print(suppressWarnings(eval(call("*", 21L, 17L))))
# CHECK-NEXT: [1] 357
print(suppressWarnings(eval(bquote(.(21L) * .(17L)))))
# CHECK-NEXT: [1] 357
print(suppressWarnings(sub_fn(x_21 * 17L)))
# CHECK-NEXT: [1] "x_21 * 17L"
print(suppressWarnings(do.call("*", list(21L, 17L))))
# CHECK-NEXT: [1] 357
print(suppressWarnings({ local_k <- 3L; caller_val_fn() }))
# CHECK-NEXT: [1] 3
print(suppressWarnings(local({ tmp_v <- 1L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 1
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(1L))) && is.symbol(as.symbol("sym_1"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 6L; caller_val_fn() }))
# CHECK-NEXT: [1] 6
print(suppressWarnings(local({ tmp_v <- 2L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 4
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(2L))) && is.symbol(as.symbol("sym_2"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 9L; caller_val_fn() }))
# CHECK-NEXT: [1] 9
print(suppressWarnings(local({ tmp_v <- 3L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 9
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(3L))) && is.symbol(as.symbol("sym_3"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 12L; caller_val_fn() }))
# CHECK-NEXT: [1] 12
print(suppressWarnings(local({ tmp_v <- 4L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 16
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(4L))) && is.symbol(as.symbol("sym_4"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 15L; caller_val_fn() }))
# CHECK-NEXT: [1] 15
print(suppressWarnings(local({ tmp_v <- 5L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 25
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(5L))) && is.symbol(as.symbol("sym_5"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 18L; caller_val_fn() }))
# CHECK-NEXT: [1] 18
print(suppressWarnings(local({ tmp_v <- 6L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 36
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(6L))) && is.symbol(as.symbol("sym_6"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 21L; caller_val_fn() }))
# CHECK-NEXT: [1] 21
print(suppressWarnings(local({ tmp_v <- 7L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 49
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(7L))) && is.symbol(as.symbol("sym_7"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 24L; caller_val_fn() }))
# CHECK-NEXT: [1] 24
print(suppressWarnings(local({ tmp_v <- 8L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 64
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(8L))) && is.symbol(as.symbol("sym_8"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 27L; caller_val_fn() }))
# CHECK-NEXT: [1] 27
print(suppressWarnings(local({ tmp_v <- 9L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 81
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(9L))) && is.symbol(as.symbol("sym_9"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 30L; caller_val_fn() }))
# CHECK-NEXT: [1] 30
print(suppressWarnings(local({ tmp_v <- 10L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 100
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(10L))) && is.symbol(as.symbol("sym_10"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 33L; caller_val_fn() }))
# CHECK-NEXT: [1] 33
print(suppressWarnings(local({ tmp_v <- 11L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 121
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(11L))) && is.symbol(as.symbol("sym_11"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 36L; caller_val_fn() }))
# CHECK-NEXT: [1] 36
print(suppressWarnings(local({ tmp_v <- 12L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 144
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(12L))) && is.symbol(as.symbol("sym_12"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 39L; caller_val_fn() }))
# CHECK-NEXT: [1] 39
print(suppressWarnings(local({ tmp_v <- 13L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 169
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(13L))) && is.symbol(as.symbol("sym_13"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 42L; caller_val_fn() }))
# CHECK-NEXT: [1] 42
print(suppressWarnings(local({ tmp_v <- 14L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 196
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(14L))) && is.symbol(as.symbol("sym_14"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 45L; caller_val_fn() }))
# CHECK-NEXT: [1] 45
print(suppressWarnings(local({ tmp_v <- 15L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 225
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(15L))) && is.symbol(as.symbol("sym_15"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 48L; caller_val_fn() }))
# CHECK-NEXT: [1] 48
print(suppressWarnings(local({ tmp_v <- 16L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 256
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(16L))) && is.symbol(as.symbol("sym_16"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 51L; caller_val_fn() }))
# CHECK-NEXT: [1] 51
print(suppressWarnings(local({ tmp_v <- 17L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 289
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(17L))) && is.symbol(as.symbol("sym_17"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 54L; caller_val_fn() }))
# CHECK-NEXT: [1] 54
print(suppressWarnings(local({ tmp_v <- 18L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 324
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(18L))) && is.symbol(as.symbol("sym_18"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 57L; caller_val_fn() }))
# CHECK-NEXT: [1] 57
print(suppressWarnings(local({ tmp_v <- 19L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 361
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(19L))) && is.symbol(as.symbol("sym_19"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 60L; caller_val_fn() }))
# CHECK-NEXT: [1] 60
print(suppressWarnings(local({ tmp_v <- 20L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 400
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(20L))) && is.symbol(as.symbol("sym_20"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 63L; caller_val_fn() }))
# CHECK-NEXT: [1] 63
print(suppressWarnings(local({ tmp_v <- 21L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 441
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(21L))) && is.symbol(as.symbol("sym_21"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 66L; caller_val_fn() }))
# CHECK-NEXT: [1] 66
print(suppressWarnings(local({ tmp_v <- 22L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 484
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(22L))) && is.symbol(as.symbol("sym_22"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 69L; caller_val_fn() }))
# CHECK-NEXT: [1] 69
print(suppressWarnings(local({ tmp_v <- 23L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 529
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(23L))) && is.symbol(as.symbol("sym_23"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 72L; caller_val_fn() }))
# CHECK-NEXT: [1] 72
print(suppressWarnings(local({ tmp_v <- 24L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 576
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(24L))) && is.symbol(as.symbol("sym_24"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 75L; caller_val_fn() }))
# CHECK-NEXT: [1] 75
print(suppressWarnings(local({ tmp_v <- 25L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 625
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(25L))) && is.symbol(as.symbol("sym_25"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 78L; caller_val_fn() }))
# CHECK-NEXT: [1] 78
print(suppressWarnings(local({ tmp_v <- 26L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 676
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(26L))) && is.symbol(as.symbol("sym_26"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 81L; caller_val_fn() }))
# CHECK-NEXT: [1] 81
print(suppressWarnings(local({ tmp_v <- 27L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 729
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(27L))) && is.symbol(as.symbol("sym_27"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 84L; caller_val_fn() }))
# CHECK-NEXT: [1] 84
print(suppressWarnings(local({ tmp_v <- 28L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 784
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(28L))) && is.symbol(as.symbol("sym_28"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 87L; caller_val_fn() }))
# CHECK-NEXT: [1] 87
print(suppressWarnings(local({ tmp_v <- 29L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 841
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(29L))) && is.symbol(as.symbol("sym_29"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 90L; caller_val_fn() }))
# CHECK-NEXT: [1] 90
print(suppressWarnings(local({ tmp_v <- 30L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 900
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(30L))) && is.symbol(as.symbol("sym_30"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 93L; caller_val_fn() }))
# CHECK-NEXT: [1] 93
print(suppressWarnings(local({ tmp_v <- 31L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 961
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(31L))) && is.symbol(as.symbol("sym_31"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 96L; caller_val_fn() }))
# CHECK-NEXT: [1] 96
print(suppressWarnings(local({ tmp_v <- 32L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 1024
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(32L))) && is.symbol(as.symbol("sym_32"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 99L; caller_val_fn() }))
# CHECK-NEXT: [1] 99
print(suppressWarnings(local({ tmp_v <- 33L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 1089
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(33L))) && is.symbol(as.symbol("sym_33"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 102L; caller_val_fn() }))
# CHECK-NEXT: [1] 102
print(suppressWarnings(local({ tmp_v <- 34L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 1156
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(34L))) && is.symbol(as.symbol("sym_34"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 105L; caller_val_fn() }))
# CHECK-NEXT: [1] 105
print(suppressWarnings(local({ tmp_v <- 35L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 1225
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(35L))) && is.symbol(as.symbol("sym_35"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 108L; caller_val_fn() }))
# CHECK-NEXT: [1] 108
print(suppressWarnings(local({ tmp_v <- 36L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 1296
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(36L))) && is.symbol(as.symbol("sym_36"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 111L; caller_val_fn() }))
# CHECK-NEXT: [1] 111
print(suppressWarnings(local({ tmp_v <- 37L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 1369
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(37L))) && is.symbol(as.symbol("sym_37"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 114L; caller_val_fn() }))
# CHECK-NEXT: [1] 114
print(suppressWarnings(local({ tmp_v <- 38L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 1444
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(38L))) && is.symbol(as.symbol("sym_38"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 117L; caller_val_fn() }))
# CHECK-NEXT: [1] 117
print(suppressWarnings(local({ tmp_v <- 39L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 1521
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(39L))) && is.symbol(as.symbol("sym_39"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 120L; caller_val_fn() }))
# CHECK-NEXT: [1] 120
print(suppressWarnings(local({ tmp_v <- 40L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 1600
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(40L))) && is.symbol(as.symbol("sym_40"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 123L; caller_val_fn() }))
# CHECK-NEXT: [1] 123
print(suppressWarnings(local({ tmp_v <- 41L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 1681
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(41L))) && is.symbol(as.symbol("sym_41"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 126L; caller_val_fn() }))
# CHECK-NEXT: [1] 126
print(suppressWarnings(local({ tmp_v <- 42L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 1764
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(42L))) && is.symbol(as.symbol("sym_42"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 129L; caller_val_fn() }))
# CHECK-NEXT: [1] 129
print(suppressWarnings(local({ tmp_v <- 43L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 1849
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(43L))) && is.symbol(as.symbol("sym_43"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 132L; caller_val_fn() }))
# CHECK-NEXT: [1] 132
print(suppressWarnings(local({ tmp_v <- 44L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 1936
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(44L))) && is.symbol(as.symbol("sym_44"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 135L; caller_val_fn() }))
# CHECK-NEXT: [1] 135
print(suppressWarnings(local({ tmp_v <- 45L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 2025
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(45L))) && is.symbol(as.symbol("sym_45"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 138L; caller_val_fn() }))
# CHECK-NEXT: [1] 138
print(suppressWarnings(local({ tmp_v <- 46L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 2116
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(46L))) && is.symbol(as.symbol("sym_46"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 141L; caller_val_fn() }))
# CHECK-NEXT: [1] 141
print(suppressWarnings(local({ tmp_v <- 47L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 2209
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(47L))) && is.symbol(as.symbol("sym_47"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 144L; caller_val_fn() }))
# CHECK-NEXT: [1] 144
print(suppressWarnings(local({ tmp_v <- 48L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 2304
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(48L))) && is.symbol(as.symbol("sym_48"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 147L; caller_val_fn() }))
# CHECK-NEXT: [1] 147
print(suppressWarnings(local({ tmp_v <- 49L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 2401
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(49L))) && is.symbol(as.symbol("sym_49"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 150L; caller_val_fn() }))
# CHECK-NEXT: [1] 150
print(suppressWarnings(local({ tmp_v <- 50L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 2500
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(50L))) && is.symbol(as.symbol("sym_50"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 153L; caller_val_fn() }))
# CHECK-NEXT: [1] 153
print(suppressWarnings(local({ tmp_v <- 51L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 2601
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(51L))) && is.symbol(as.symbol("sym_51"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 156L; caller_val_fn() }))
# CHECK-NEXT: [1] 156
print(suppressWarnings(local({ tmp_v <- 52L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 2704
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(52L))) && is.symbol(as.symbol("sym_52"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 159L; caller_val_fn() }))
# CHECK-NEXT: [1] 159
print(suppressWarnings(local({ tmp_v <- 53L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 2809
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(53L))) && is.symbol(as.symbol("sym_53"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 162L; caller_val_fn() }))
# CHECK-NEXT: [1] 162
print(suppressWarnings(local({ tmp_v <- 54L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 2916
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(54L))) && is.symbol(as.symbol("sym_54"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 165L; caller_val_fn() }))
# CHECK-NEXT: [1] 165
print(suppressWarnings(local({ tmp_v <- 55L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 3025
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(55L))) && is.symbol(as.symbol("sym_55"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 168L; caller_val_fn() }))
# CHECK-NEXT: [1] 168
print(suppressWarnings(local({ tmp_v <- 56L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 3136
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(56L))) && is.symbol(as.symbol("sym_56"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 171L; caller_val_fn() }))
# CHECK-NEXT: [1] 171
print(suppressWarnings(local({ tmp_v <- 57L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 3249
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(57L))) && is.symbol(as.symbol("sym_57"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 174L; caller_val_fn() }))
# CHECK-NEXT: [1] 174
print(suppressWarnings(local({ tmp_v <- 58L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 3364
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(58L))) && is.symbol(as.symbol("sym_58"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 177L; caller_val_fn() }))
# CHECK-NEXT: [1] 177
print(suppressWarnings(local({ tmp_v <- 59L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 3481
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(59L))) && is.symbol(as.symbol("sym_59"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 180L; caller_val_fn() }))
# CHECK-NEXT: [1] 180
print(suppressWarnings(local({ tmp_v <- 60L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 3600
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(60L))) && is.symbol(as.symbol("sym_60"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 183L; caller_val_fn() }))
# CHECK-NEXT: [1] 183
print(suppressWarnings(local({ tmp_v <- 61L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 3721
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(61L))) && is.symbol(as.symbol("sym_61"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 186L; caller_val_fn() }))
# CHECK-NEXT: [1] 186
print(suppressWarnings(local({ tmp_v <- 62L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 3844
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(62L))) && is.symbol(as.symbol("sym_62"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 189L; caller_val_fn() }))
# CHECK-NEXT: [1] 189
print(suppressWarnings(local({ tmp_v <- 63L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 3969
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(63L))) && is.symbol(as.symbol("sym_63"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 192L; caller_val_fn() }))
# CHECK-NEXT: [1] 192
print(suppressWarnings(local({ tmp_v <- 64L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 4096
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(64L))) && is.symbol(as.symbol("sym_64"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 195L; caller_val_fn() }))
# CHECK-NEXT: [1] 195
print(suppressWarnings(local({ tmp_v <- 65L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 4225
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(65L))) && is.symbol(as.symbol("sym_65"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 198L; caller_val_fn() }))
# CHECK-NEXT: [1] 198
print(suppressWarnings(local({ tmp_v <- 66L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 4356
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(66L))) && is.symbol(as.symbol("sym_66"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 201L; caller_val_fn() }))
# CHECK-NEXT: [1] 201
print(suppressWarnings(local({ tmp_v <- 67L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 4489
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(67L))) && is.symbol(as.symbol("sym_67"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 204L; caller_val_fn() }))
# CHECK-NEXT: [1] 204
print(suppressWarnings(local({ tmp_v <- 68L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 4624
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(68L))) && is.symbol(as.symbol("sym_68"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 207L; caller_val_fn() }))
# CHECK-NEXT: [1] 207
print(suppressWarnings(local({ tmp_v <- 69L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 4761
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(69L))) && is.symbol(as.symbol("sym_69"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 210L; caller_val_fn() }))
# CHECK-NEXT: [1] 210
print(suppressWarnings(local({ tmp_v <- 70L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 4900
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(70L))) && is.symbol(as.symbol("sym_70"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 213L; caller_val_fn() }))
# CHECK-NEXT: [1] 213
print(suppressWarnings(local({ tmp_v <- 71L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 5041
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(71L))) && is.symbol(as.symbol("sym_71"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 216L; caller_val_fn() }))
# CHECK-NEXT: [1] 216
print(suppressWarnings(local({ tmp_v <- 72L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 5184
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(72L))) && is.symbol(as.symbol("sym_72"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 219L; caller_val_fn() }))
# CHECK-NEXT: [1] 219
print(suppressWarnings(local({ tmp_v <- 73L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 5329
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(73L))) && is.symbol(as.symbol("sym_73"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 222L; caller_val_fn() }))
# CHECK-NEXT: [1] 222
print(suppressWarnings(local({ tmp_v <- 74L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 5476
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(74L))) && is.symbol(as.symbol("sym_74"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 225L; caller_val_fn() }))
# CHECK-NEXT: [1] 225
print(suppressWarnings(local({ tmp_v <- 75L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 5625
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(75L))) && is.symbol(as.symbol("sym_75"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 228L; caller_val_fn() }))
# CHECK-NEXT: [1] 228
print(suppressWarnings(local({ tmp_v <- 76L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 5776
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(76L))) && is.symbol(as.symbol("sym_76"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 231L; caller_val_fn() }))
# CHECK-NEXT: [1] 231
print(suppressWarnings(local({ tmp_v <- 77L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 5929
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(77L))) && is.symbol(as.symbol("sym_77"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 234L; caller_val_fn() }))
# CHECK-NEXT: [1] 234
print(suppressWarnings(local({ tmp_v <- 78L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 6084
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(78L))) && is.symbol(as.symbol("sym_78"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 237L; caller_val_fn() }))
# CHECK-NEXT: [1] 237
print(suppressWarnings(local({ tmp_v <- 79L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 6241
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(79L))) && is.symbol(as.symbol("sym_79"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 240L; caller_val_fn() }))
# CHECK-NEXT: [1] 240
print(suppressWarnings(local({ tmp_v <- 80L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 6400
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(80L))) && is.symbol(as.symbol("sym_80"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 243L; caller_val_fn() }))
# CHECK-NEXT: [1] 243
print(suppressWarnings(local({ tmp_v <- 81L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 6561
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(81L))) && is.symbol(as.symbol("sym_81"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 246L; caller_val_fn() }))
# CHECK-NEXT: [1] 246
print(suppressWarnings(local({ tmp_v <- 82L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 6724
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(82L))) && is.symbol(as.symbol("sym_82"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 249L; caller_val_fn() }))
# CHECK-NEXT: [1] 249
print(suppressWarnings(local({ tmp_v <- 83L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 6889
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(83L))) && is.symbol(as.symbol("sym_83"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 252L; caller_val_fn() }))
# CHECK-NEXT: [1] 252
print(suppressWarnings(local({ tmp_v <- 84L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 7056
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(84L))) && is.symbol(as.symbol("sym_84"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 255L; caller_val_fn() }))
# CHECK-NEXT: [1] 255
print(suppressWarnings(local({ tmp_v <- 85L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 7225
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(85L))) && is.symbol(as.symbol("sym_85"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 258L; caller_val_fn() }))
# CHECK-NEXT: [1] 258
print(suppressWarnings(local({ tmp_v <- 86L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 7396
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(86L))) && is.symbol(as.symbol("sym_86"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 261L; caller_val_fn() }))
# CHECK-NEXT: [1] 261
print(suppressWarnings(local({ tmp_v <- 87L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 7569
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(87L))) && is.symbol(as.symbol("sym_87"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 264L; caller_val_fn() }))
# CHECK-NEXT: [1] 264
print(suppressWarnings(local({ tmp_v <- 88L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 7744
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(88L))) && is.symbol(as.symbol("sym_88"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 267L; caller_val_fn() }))
# CHECK-NEXT: [1] 267
print(suppressWarnings(local({ tmp_v <- 89L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 7921
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(89L))) && is.symbol(as.symbol("sym_89"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 270L; caller_val_fn() }))
# CHECK-NEXT: [1] 270
print(suppressWarnings(local({ tmp_v <- 90L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 8100
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(90L))) && is.symbol(as.symbol("sym_90"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 273L; caller_val_fn() }))
# CHECK-NEXT: [1] 273
print(suppressWarnings(local({ tmp_v <- 91L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 8281
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(91L))) && is.symbol(as.symbol("sym_91"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 276L; caller_val_fn() }))
# CHECK-NEXT: [1] 276
print(suppressWarnings(local({ tmp_v <- 92L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 8464
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(92L))) && is.symbol(as.symbol("sym_92"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 279L; caller_val_fn() }))
# CHECK-NEXT: [1] 279
print(suppressWarnings(local({ tmp_v <- 93L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 8649
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(93L))) && is.symbol(as.symbol("sym_93"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 282L; caller_val_fn() }))
# CHECK-NEXT: [1] 282
print(suppressWarnings(local({ tmp_v <- 94L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 8836
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(94L))) && is.symbol(as.symbol("sym_94"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 285L; caller_val_fn() }))
# CHECK-NEXT: [1] 285
print(suppressWarnings(local({ tmp_v <- 95L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 9025
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(95L))) && is.symbol(as.symbol("sym_95"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 288L; caller_val_fn() }))
# CHECK-NEXT: [1] 288
print(suppressWarnings(local({ tmp_v <- 96L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 9216
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(96L))) && is.symbol(as.symbol("sym_96"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 291L; caller_val_fn() }))
# CHECK-NEXT: [1] 291
print(suppressWarnings(local({ tmp_v <- 97L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 9409
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(97L))) && is.symbol(as.symbol("sym_97"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 294L; caller_val_fn() }))
# CHECK-NEXT: [1] 294
print(suppressWarnings(local({ tmp_v <- 98L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 9604
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(98L))) && is.symbol(as.symbol("sym_98"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 297L; caller_val_fn() }))
# CHECK-NEXT: [1] 297
print(suppressWarnings(local({ tmp_v <- 99L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 9801
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(99L))) && is.symbol(as.symbol("sym_99"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 300L; caller_val_fn() }))
# CHECK-NEXT: [1] 300
print(suppressWarnings(local({ tmp_v <- 100L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 10000
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(100L))) && is.symbol(as.symbol("sym_100"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 303L; caller_val_fn() }))
# CHECK-NEXT: [1] 303
print(suppressWarnings(local({ tmp_v <- 101L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 10201
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(101L))) && is.symbol(as.symbol("sym_101"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 306L; caller_val_fn() }))
# CHECK-NEXT: [1] 306
print(suppressWarnings(local({ tmp_v <- 102L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 10404
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(102L))) && is.symbol(as.symbol("sym_102"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 309L; caller_val_fn() }))
# CHECK-NEXT: [1] 309
print(suppressWarnings(local({ tmp_v <- 103L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 10609
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(103L))) && is.symbol(as.symbol("sym_103"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 312L; caller_val_fn() }))
# CHECK-NEXT: [1] 312
print(suppressWarnings(local({ tmp_v <- 104L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 10816
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(104L))) && is.symbol(as.symbol("sym_104"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 315L; caller_val_fn() }))
# CHECK-NEXT: [1] 315
print(suppressWarnings(local({ tmp_v <- 105L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 11025
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(105L))) && is.symbol(as.symbol("sym_105"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 318L; caller_val_fn() }))
# CHECK-NEXT: [1] 318
print(suppressWarnings(local({ tmp_v <- 106L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 11236
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(106L))) && is.symbol(as.symbol("sym_106"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 321L; caller_val_fn() }))
# CHECK-NEXT: [1] 321
print(suppressWarnings(local({ tmp_v <- 107L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 11449
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(107L))) && is.symbol(as.symbol("sym_107"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 324L; caller_val_fn() }))
# CHECK-NEXT: [1] 324
print(suppressWarnings(local({ tmp_v <- 108L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 11664
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(108L))) && is.symbol(as.symbol("sym_108"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 327L; caller_val_fn() }))
# CHECK-NEXT: [1] 327
print(suppressWarnings(local({ tmp_v <- 109L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 11881
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(109L))) && is.symbol(as.symbol("sym_109"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 330L; caller_val_fn() }))
# CHECK-NEXT: [1] 330
print(suppressWarnings(local({ tmp_v <- 110L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 12100
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(110L))) && is.symbol(as.symbol("sym_110"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 333L; caller_val_fn() }))
# CHECK-NEXT: [1] 333
print(suppressWarnings(local({ tmp_v <- 111L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 12321
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(111L))) && is.symbol(as.symbol("sym_111"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 336L; caller_val_fn() }))
# CHECK-NEXT: [1] 336
print(suppressWarnings(local({ tmp_v <- 112L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 12544
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(112L))) && is.symbol(as.symbol("sym_112"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 339L; caller_val_fn() }))
# CHECK-NEXT: [1] 339
print(suppressWarnings(local({ tmp_v <- 113L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 12769
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(113L))) && is.symbol(as.symbol("sym_113"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 342L; caller_val_fn() }))
# CHECK-NEXT: [1] 342
print(suppressWarnings(local({ tmp_v <- 114L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 12996
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(114L))) && is.symbol(as.symbol("sym_114"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 345L; caller_val_fn() }))
# CHECK-NEXT: [1] 345
print(suppressWarnings(local({ tmp_v <- 115L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 13225
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(115L))) && is.symbol(as.symbol("sym_115"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 348L; caller_val_fn() }))
# CHECK-NEXT: [1] 348
print(suppressWarnings(local({ tmp_v <- 116L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 13456
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(116L))) && is.symbol(as.symbol("sym_116"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 351L; caller_val_fn() }))
# CHECK-NEXT: [1] 351
print(suppressWarnings(local({ tmp_v <- 117L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 13689
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(117L))) && is.symbol(as.symbol("sym_117"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 354L; caller_val_fn() }))
# CHECK-NEXT: [1] 354
print(suppressWarnings(local({ tmp_v <- 118L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 13924
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(118L))) && is.symbol(as.symbol("sym_118"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 357L; caller_val_fn() }))
# CHECK-NEXT: [1] 357
print(suppressWarnings(local({ tmp_v <- 119L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 14161
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(119L))) && is.symbol(as.symbol("sym_119"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 360L; caller_val_fn() }))
# CHECK-NEXT: [1] 360
print(suppressWarnings(local({ tmp_v <- 120L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 14400
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(120L))) && is.symbol(as.symbol("sym_120"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 363L; caller_val_fn() }))
# CHECK-NEXT: [1] 363
print(suppressWarnings(local({ tmp_v <- 121L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 14641
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(121L))) && is.symbol(as.symbol("sym_121"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 366L; caller_val_fn() }))
# CHECK-NEXT: [1] 366
print(suppressWarnings(local({ tmp_v <- 122L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 14884
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(122L))) && is.symbol(as.symbol("sym_122"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 369L; caller_val_fn() }))
# CHECK-NEXT: [1] 369
print(suppressWarnings(local({ tmp_v <- 123L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 15129
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(123L))) && is.symbol(as.symbol("sym_123"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 372L; caller_val_fn() }))
# CHECK-NEXT: [1] 372
print(suppressWarnings(local({ tmp_v <- 124L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 15376
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(124L))) && is.symbol(as.symbol("sym_124"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 375L; caller_val_fn() }))
# CHECK-NEXT: [1] 375
print(suppressWarnings(local({ tmp_v <- 125L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 15625
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(125L))) && is.symbol(as.symbol("sym_125"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 378L; caller_val_fn() }))
# CHECK-NEXT: [1] 378
print(suppressWarnings(local({ tmp_v <- 126L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 15876
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(126L))) && is.symbol(as.symbol("sym_126"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 381L; caller_val_fn() }))
# CHECK-NEXT: [1] 381
print(suppressWarnings(local({ tmp_v <- 127L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 16129
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(127L))) && is.symbol(as.symbol("sym_127"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 384L; caller_val_fn() }))
# CHECK-NEXT: [1] 384
print(suppressWarnings(local({ tmp_v <- 128L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 16384
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(128L))) && is.symbol(as.symbol("sym_128"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 387L; caller_val_fn() }))
# CHECK-NEXT: [1] 387
print(suppressWarnings(local({ tmp_v <- 129L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 16641
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(129L))) && is.symbol(as.symbol("sym_129"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 390L; caller_val_fn() }))
# CHECK-NEXT: [1] 390
print(suppressWarnings(local({ tmp_v <- 130L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 16900
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(130L))) && is.symbol(as.symbol("sym_130"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 393L; caller_val_fn() }))
# CHECK-NEXT: [1] 393
print(suppressWarnings(local({ tmp_v <- 131L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 17161
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(131L))) && is.symbol(as.symbol("sym_131"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 396L; caller_val_fn() }))
# CHECK-NEXT: [1] 396
print(suppressWarnings(local({ tmp_v <- 132L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 17424
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(132L))) && is.symbol(as.symbol("sym_132"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 399L; caller_val_fn() }))
# CHECK-NEXT: [1] 399
print(suppressWarnings(local({ tmp_v <- 133L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 17689
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(133L))) && is.symbol(as.symbol("sym_133"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 402L; caller_val_fn() }))
# CHECK-NEXT: [1] 402
print(suppressWarnings(local({ tmp_v <- 134L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 17956
print(suppressWarnings(frame_depth_fn(2L) >= 2L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(134L))) && is.symbol(as.symbol("sym_134"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 405L; caller_val_fn() }))
# CHECK-NEXT: [1] 405
print(suppressWarnings(local({ tmp_v <- 135L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 18225
print(suppressWarnings(frame_depth_fn(3L) >= 3L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(135L))) && is.symbol(as.symbol("sym_135"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 408L; caller_val_fn() }))
# CHECK-NEXT: [1] 408
print(suppressWarnings(local({ tmp_v <- 136L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 18496
print(suppressWarnings(frame_depth_fn(4L) >= 4L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(136L))) && is.symbol(as.symbol("sym_136"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 411L; caller_val_fn() }))
# CHECK-NEXT: [1] 411
print(suppressWarnings(local({ tmp_v <- 137L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 18769
print(suppressWarnings(frame_depth_fn(5L) >= 5L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(137L))) && is.symbol(as.symbol("sym_137"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 414L; caller_val_fn() }))
# CHECK-NEXT: [1] 414
print(suppressWarnings(local({ tmp_v <- 138L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 19044
print(suppressWarnings(frame_depth_fn(0L) >= 0L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(138L))) && is.symbol(as.symbol("sym_138"))))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings({ local_k <- 417L; caller_val_fn() }))
# CHECK-NEXT: [1] 417
print(suppressWarnings(local({ tmp_v <- 139L; tmp_v * tmp_v })))
# CHECK-NEXT: [1] 19321
print(suppressWarnings(frame_depth_fn(1L) >= 1L))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(is.call(quote(f(139L))) && is.symbol(as.symbol("sym_139"))))
# CHECK-NEXT: [1] TRUE
