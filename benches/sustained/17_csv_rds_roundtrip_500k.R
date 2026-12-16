# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 17: 500,000-row CSV & RDS v3 serialization round-trip throughput.
# RUN: %rook run -O3 %s

run_csv_rds_roundtrip <- function(n) {
  idx <- seq_len(n)
  df <- data.frame(
    id = idx,
    bucket = ((idx - 1L) %% 64L) + 1L,
    score = as.double((idx * 31L) %% 4096L) * 0.125
  )
  csv_file <- tempfile(fileext = ".csv")
  rds_file <- tempfile(fileext = ".rds")
  on.exit(unlink(c(csv_file, rds_file)), add = TRUE)

  write.csv(df, csv_file, row.names = FALSE)
  df_csv <- read.csv(csv_file)
  saveRDS(df, rds_file)
  df_rds <- readRDS(rds_file)

  nrow(df_csv) == n && nrow(df_rds) == n && abs(sum(df_csv$score) - sum(df_rds$score)) < 1e-6
}

n_rows <- as.integer(Sys.getenv("ROOK_BENCH_ROWS_17", unset = "500000"))
print(run_csv_rds_roundtrip(n_rows))
# CHECK: [1] TRUE
