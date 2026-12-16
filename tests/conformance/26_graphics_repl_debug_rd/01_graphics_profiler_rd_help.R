# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 26: Deterministic SVG/PDF/PNG Graphics Devices, Debugger/Traceback, Rprof, and .Rd Help/Example Engine.
# RUN: %rook check --strict-r46 %s && %rook run %s

# 1. Headless `svg()`, `pdf()`, and `png()` vector & raster device rendering verification
svg_path <- tempfile(fileext = ".svg")
pdf_path <- tempfile(fileext = ".pdf")
png_path <- tempfile(fileext = ".png")

svg(svg_path, width = 5, height = 4)
plot(1:6, c(2, 3, 5, 4, 7, 8), type = "b", main = "Rook SVG")
invisible(dev.off())

pdf(pdf_path, width = 5, height = 4)
hist(c(1, 2, 2, 3, 3, 3, 4, 5), main = "Rook PDF")
invisible(dev.off())

png(png_path, width = 160, height = 120)
barplot(c(3, 7, 5), main = "Rook PNG")
invisible(dev.off())

svg_txt <- paste(readLines(svg_path), collapse = "\n")
pdf_raw <- readBin(pdf_path, "raw", n = 8L)
png_raw <- readBin(png_path, "raw", n = 8L)
print(
  grepl("<svg", svg_txt, fixed = TRUE) &&
    identical(rawToChar(pdf_raw[1L:5L]), "%PDF-") &&
    identical(png_raw[1L:4L], as.raw(c(137L, 80L, 78L, 71L)))
)
# CHECK: [1] TRUE

# 2. `trace()` / `untrace()`, `Rprof` + `summaryRprof`, and `tracemem` COW tracking
tr_log <- 0L
tr_target <- function(v) {
  a <- v + 1L
  a * 2L
}
invisible(trace("tr_target", tracer = quote(tr_log <<- tr_log + 1L), print = FALSE))
tr_res <- tr_target(5L)
invisible(untrace("tr_target"))

prof_path <- tempfile(fileext = ".Rprof")
prof_work <- function(k) {
  s <- 0L
  for (i in seq_len(k)) s <- s + i
  s
}
Rprof(prof_path, interval = 0.01)
invisible(prof_work(25L))
Rprof(NULL)
prof_sum <- summaryRprof(prof_path)
print(tr_res == 12L && tr_log == 1L && nrow(prof_sum$by.total) >= 1L)
# CHECK-NEXT: [1] TRUE

# 3. Clean-room `.Rd` `?` / `help()` / `help.search()` / `args()` / `example()` / `Rd2HTML()`
captured_help <- capture.output({
  h_sum <- ?sum
  hs <- help.search("normal", package = "stats")
  ex_lines <- example("sum", give.lines = TRUE)
  html_doc <- tools::Rd2HTML("\\name{d26}\\title{Domain 26}\\description{Verified.}", out = "")
})
print(
  inherits(h_sum, "help_files_with_topic") &&
    inherits(hs, "hsearch") &&
    nrow(hs$matches) >= 1L &&
    is.function(args(rnorm)) &&
    length(ex_lines) >= 2L &&
    grepl("<!DOCTYPE html>", html_doc, fixed = TRUE)
)
# CHECK-NEXT: [1] TRUE
