# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 12: Sustained 600x600x120 vectorized Mandelbrot kernel (43.2M element steps).
# RUN: %rook run -O3 %s

mandelbrot_count <- function(nx, ny, max_iter) {
  xs <- seq(-1.5, 0.5, length.out = nx)
  ys <- seq(-1.0, 1.0, length.out = ny)
  cr <- rep(xs, times = ny)
  ci <- rep(ys, each = nx)
  zr <- numeric(nx * ny)
  zi <- numeric(nx * ny)
  for (step in 1L:max_iter) {
    zr2 <- zr * zr
    zi2 <- zi * zi
    zi <- 2.0 * zr * zi + ci
    zr <- zr2 - zi2 + cr
  }
  mag2 <- zr * zr + zi * zi
  sum(!is.na(mag2) & !is.nan(mag2) & mag2 <= 4.0)
}

inside <- mandelbrot_count(600L, 600L, 120L)
print(inside > 80000L)
# CHECK: [1] TRUE
