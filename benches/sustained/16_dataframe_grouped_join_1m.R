# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 16: 1,000,000-row data.frame grouped reduction & hash merge join.
# RUN: %rook run -O3 %s

run_df_grouped_join <- function(n) {
  ids <- seq_len(n)
  grp <- ((ids - 1L) %% 256L) + 1L
  vals <- as.double((ids * 17L) %% 1024L) * 0.25
  facts <- data.frame(key = grp, metric = vals)
  dim_tbl <- data.frame(key = 1L:256L, weight = as.double(1L:256L) * 0.5)
  agg_sums <- as.double(tapply(facts$metric, facts$key, sum))
  agg_df <- data.frame(key = 1L:256L, total = agg_sums)
  joined <- merge(agg_df, dim_tbl, by = "key")
  nrow(facts) == n && nrow(joined) == 256L && sum(joined$total * joined$weight) > 0.0
}

n_rows <- as.integer(Sys.getenv("ROOK_BENCH_ROWS_16", unset = "1000000"))
print(run_df_grouped_join(n_rows))
# CHECK: [1] TRUE
