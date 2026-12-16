# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 21: 4-worker parallel bootstrap with reproducible L'Ecuyer-CMRG streams.
# RUN: %rook run -O3 %s

run_parallel_bootstrap <- function(n_obs, n_reps) {
  RNGkind("L'Ecuyer-CMRG")
  set.seed(202621L)
  sample_data <- rnorm(n_obs, mean = 5.0, sd = 1.5)
  workers <- if (identical(.Platform$OS.type, "windows")) 1L else 4L

  boot_means <- unlist(parallel::mclapply(
    seq_len(n_reps),
    function(b) {
      idx <- sample.int(n_obs, size = n_obs, replace = TRUE)
      mean(sample_data[idx])
    },
    mc.cores = workers,
    mc.set.seed = TRUE
  ))

  length(boot_means) == n_reps && abs(mean(boot_means) - 5.0) < 0.25
}

n_reps <- as.integer(Sys.getenv("ROOK_BENCH_REPS_21", unset = "1024"))
print(run_parallel_bootstrap(2048L, n_reps))
# CHECK: [1] TRUE
