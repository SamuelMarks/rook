# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 20: Connections, CSV/Binary I/O (NA_real_ 1954), source(), and RDS v3 Round-Trip.
# RUN: %rook check --strict-r46 %s && %rook run %s

# 1. `file`, `gzfile`, `textConnection`, `rawConnection`, `read.csv` / `write.csv`, and `source()`
tmp_csv <- tempfile(fileext = ".csv")
tmp_gz <- tempfile(fileext = ".txt.gz")
tmp_src <- tempfile(fileext = ".R")
df_in <- data.frame(code = c("A", "B"), metric = c(1.25, 4.5))
write.csv(df_in, tmp_csv, row.names = FALSE)
df_out <- read.csv(tmp_csv)

gz_w <- gzfile(tmp_gz, "wb")
writeLines(c("line_one", "line_two"), gz_w)
close(gz_w)
gz_r <- gzfile(tmp_gz, "rb")
gz_lines <- readLines(gz_r)
close(gz_r)

rc_w <- rawConnection(raw(0L), "wb")
writeBin(c(10L, 20L), rc_w, size = 4L, endian = "little")
raw_payload <- rawConnectionValue(rc_w)
close(rc_w)

writeLines("sourced_fn <- function(z) z * 3L", tmp_src)
src_env <- new.env(parent = globalenv())
source(tmp_src, local = src_env)

print(
  identical(df_out$code, c("A", "B")) &&
    identical(df_out$metric, c(1.25, 4.5)) &&
    identical(gz_lines, c("line_one", "line_two")) &&
    length(raw_payload) == 8L &&
    src_env$sourced_fn(7L) == 21L
)
# CHECK: [1] TRUE

# 2. `readBin` / `writeBin` IEEE-754 `NA_real_` payload `1954` vs quiet `NaN` + RDS v3 round-trip
qnan <- 0.0 / 0.0
bin_dbl <- writeBin(c(NA_real_, qnan, -42.5), raw(), size = 8L, endian = "big")
dec_dbl <- readBin(bin_dbl, "double", n = 3L, size = 8L, endian = "big")

setClass("RdsNode", slots = c(tag = "character", vec = "numeric"))
rds_env <- new.env(parent = emptyenv())
rds_env$secret <- 99L
rds_bundle <- list(
  cl = local({ bias <- 8L; function(v) v + bias }),
  env = rds_env,
  s4 = new("RdsNode", tag = "ok", vec = c(1.0, NA_real_)),
  alt = .rook_constant_rep(3.0, 25L)
)
tmp_rds <- tempfile(fileext = ".rds")
saveRDS(rds_bundle, tmp_rds)
restored <- readRDS(tmp_rds)

print(
  is.na(dec_dbl[1L]) && !is.nan(dec_dbl[1L]) &&
    is.nan(dec_dbl[2L]) &&
    dec_dbl[3L] == -42.5 &&
    restored$cl(34L) == 42L &&
    restored$env$secret == 99L &&
    isS4(restored$s4) &&
    restored$s4@tag == "ok" &&
    sum(restored$alt) == 75.0
)
# CHECK-NEXT: [1] TRUE
