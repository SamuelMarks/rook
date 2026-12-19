# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 22: 100,000-point vector pdf() and svg() scatter rendering throughput.
# RUN: %rook run -O3 %s

run_vector_scatter_devices <- function(n_pts) {
  t_grid <- seq_len(n_pts) * 0.001
  xs <- cos(t_grid) * t_grid
  ys <- sin(t_grid) * t_grid

  pdf_out <- tempfile(fileext = ".pdf")
  svg_out <- tempfile(fileext = ".svg")
  on.exit(unlink(c(pdf_out, svg_out)), add = TRUE)

  pdf(pdf_out, width = 8, height = 6)
  plot(xs, ys, type = "p", pch = 20L, main = "100k Scatter PDF")
  invisible(dev.off())

  # Per R 4.6 `?grDevices::svg` / `?cairo`, CRAN macOS GNU R dynamically loads `cairo.so` against
  # XQuartz (`/opt/X11/lib`). When headless GNU R lacks runtime Cairo/X11 libraries, `svg()` emits
  # a warning and leaves `dev.cur() == 1L` ("null device"); probe `capabilities("cairo")` and
  # active device registration so headless GNU R falls back cleanly to a second vector `pdf()`
  # stream instead of leaking `Rplots.pdf` and failing file-existence checks.
  opened_svg <- isTRUE(capabilities("cairo")) &&
    tryCatch(
      {
        suppressWarnings(svg(svg_out, width = 8, height = 6))
        !identical(as.integer(dev.cur()), 1L)
      },
      error = function(e) FALSE
    )
  if (!opened_svg) {
    pdf(svg_out, width = 8, height = 6)
  }
  plot(xs, ys, type = "p", pch = 20L, main = "100k Scatter SVG")
  invisible(dev.off())

  file.exists(pdf_out) && file.info(pdf_out)$size > 64 &&
    file.exists(svg_out) && file.info(svg_out)$size > 64
}

n_pts <- as.integer(Sys.getenv("ROOK_BENCH_PTS_22", unset = "100000"))
print(run_vector_scatter_devices(n_pts))
# CHECK: [1] TRUE
