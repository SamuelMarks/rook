# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 19: 250,000-string grepl, gsub, & regmatches across fixed and perl = TRUE.
# RUN: %rook run -O3 %s

run_regex_workload <- function(n) {
  base_tokens <- c(
    "sensor_alpha_id=1042_ok",
    "sensor_beta_id=2084_warn",
    "sensor_gamma_id=3126_ok",
    "sensor_delta_id=4168_err"
  )
  corpus <- rep_len(base_tokens, n)
  fixed_hits <- grepl("_ok", corpus, fixed = TRUE)
  perl_hits <- grepl("sensor_[a-z]+_id=(?=[0-9]{4})[0-9]+_(?:ok|warn)", corpus, perl = TRUE)
  rewritten <- gsub("id=([0-9]+)", "code:\\1", corpus[seq_len(min(n, 25000L))], perl = TRUE)
  sample_s <- corpus[seq_len(min(n, 10000L))]
  ext <- regmatches(sample_s, regexpr("[0-9]+", sample_s, perl = TRUE))

  sum(fixed_hits) * 2L == n && sum(perl_hits) >= sum(fixed_hits) && length(rewritten) >= 1L && length(ext) == length(sample_s)
}

n_strs <- as.integer(Sys.getenv("ROOK_BENCH_STRS_19", unset = "250000"))
print(run_regex_workload(n_strs))
# CHECK: [1] TRUE
