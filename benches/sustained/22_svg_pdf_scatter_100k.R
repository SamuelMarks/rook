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

  svg(svg_out, width = 8, height = 6)
  plot(xs, ys, type = "p", pch = 20L, main = "100k Scatter SVG")
  invisible(dev.off())

  file.exists(pdf_out) && file.info(pdf_out)$size > 64 &&
    file.exists(svg_out) && file.info(svg_out)$size > 64
}

n_pts <- as.integer(Sys.getenv("ROOK_BENCH_PTS_22", unset = "100000"))
print(run_vector_scatter_devices(n_pts))
# CHECK: [1] TRUE
